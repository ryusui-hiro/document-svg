//! A photograph laid over the plan, and what its pixels say.

use std::collections::HashMap;

use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use super::{FEW, Measured, PHOTO_SCHEMA, SCHEMA_VERSION, invalid, traces};
use crate::Result;
use crate::condition::{concat, invert};
use crate::work_ir::{MotionRecipe, Operation};

type P = [f64; 2];

/// The longer side of the rectified photograph in pixels.
const LONG_SIDE: f64 = 1600.0;
/// How far a color has to be from the paper to be ink, 0 to 1.
const INK: f64 = 0.12;
/// The part of a line that has to be on the photograph to judge it.
const SEEN: f64 = 0.9;

/// Written by a person: how a photograph lies on the work surface.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Photo {
    pub schema: String,
    pub schema_version: String,
    /// Relative to this file.
    pub file: String,
    /// Marks measured on the surface and found in the photograph.
    pub marks: Vec<Mark>,
    /// The largest error of a mark that is accepted, in photo pixels.
    pub max_residual: f64,
    /// How far from its planned place a line may lie, in surface units.
    pub tolerance: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Mark {
    /// In the surface's units and axes, as the machine's calibration.
    pub surface: P,
    /// From the photograph's top left corner.
    pub pixel: P,
}

/// The photograph as if seen straight from above, over the plan's own page.
#[derive(Clone, Debug)]
pub struct Rectified {
    /// Transparent where the photograph does not reach.
    pub image: RgbaImage,
    /// Of the photograph as taken.
    pub photo_sha256: String,
    pub residual: f64,
    pub marks: usize,
    /// From the machine's coordinates to this picture's pixels.
    from_machine: [f64; 6],
    /// Pixels a line may be off its place.
    reach: f64,
}

/// The projective map that takes `from` to `to`, by least squares, as nine
/// numbers with the last 1. A photograph taken at an angle is one.
fn homography(pairs: &[(P, P)]) -> Option<[f64; 9]> {
    // Normal equations of the direct linear transform.
    let mut m = [[0.0f64; 9]; 8];
    for (from, to) in pairs {
        let [x, y] = *from;
        let [u, v] = *to;
        for row in [
            [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u],
            [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v],
        ] {
            for i in 0..8 {
                for j in 0..9 {
                    m[i][j] += row[i] * row[j];
                }
            }
        }
    }
    for column in 0..8 {
        let pivot =
            (column..8).max_by(|&a, &b| m[a][column].abs().total_cmp(&m[b][column].abs()))?;
        if m[pivot][column].abs() < 1e-10 {
            return None;
        }
        m.swap(column, pivot);
        let top = m[column];
        for (row, values) in m.iter_mut().enumerate() {
            if row != column {
                let factor = values[column] / top[column];
                for (value, above) in values.iter_mut().zip(top).skip(column) {
                    *value -= factor * above;
                }
            }
        }
    }
    let mut out = [1.0; 9];
    for (index, value) in out.iter_mut().enumerate().take(8) {
        *value = m[index][8] / m[index][index];
    }
    Some(out)
}

fn project(h: &[f64; 9], p: P) -> Option<P> {
    let w = h[6] * p[0] + h[7] * p[1] + h[8];
    (w > 1e-9).then(|| {
        [
            (h[0] * p[0] + h[1] * p[1] + h[2]) / w,
            (h[3] * p[0] + h[4] * p[1] + h[5]) / w,
        ]
    })
}

/// Moves and scales the points to about 1, which keeps the fit accurate.
fn normalized(points: &[P]) -> (Vec<P>, [f64; 3]) {
    let n = points.len() as f64;
    let mean = [0, 1].map(|axis| points.iter().map(|p| p[axis]).sum::<f64>() / n);
    let spread = points
        .iter()
        .map(|p| (p[0] - mean[0]).hypot(p[1] - mean[1]))
        .fold(1e-12, f64::max);
    (
        points
            .iter()
            .map(|p| [(p[0] - mean[0]) / spread, (p[1] - mean[1]) / spread])
            .collect(),
        [mean[0], mean[1], spread],
    )
}

fn apply(m: [f64; 6], p: P) -> P {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

/// Lays `photograph` over the page of `plan` by its marks.
///
/// # Errors
///
/// When there are fewer than four marks, they lie on a line or do not fit
/// together, or the plan places nothing.
pub fn rectify(plan: &MotionRecipe, photo: &Photo, photograph: &[u8]) -> Result<Rectified> {
    if (photo.schema.as_str(), photo.schema_version.as_str()) != (PHOTO_SCHEMA, SCHEMA_VERSION) {
        return Err(invalid(format!(
            "it is not {PHOTO_SCHEMA} {SCHEMA_VERSION}"
        )));
    }
    let numbers = photo
        .marks
        .iter()
        .flat_map(|m| m.surface.iter().chain(&m.pixel));
    if photo.marks.len() < 4 || !numbers.clone().all(|v| v.is_finite()) {
        return Err(invalid("a photograph needs four marks or more"));
    }
    if !(photo.max_residual > 0.0 && photo.tolerance > 0.0 && photo.tolerance.is_finite()) {
        return Err(invalid("max_residual and tolerance are above 0"));
    }
    let frames = plan
        .frames
        .as_ref()
        .filter(|_| traces(plan).next().is_some())
        .ok_or_else(|| invalid("the plan traces nothing"))?;
    let to_surface = frames
        .surface
        .matrix
        .ok_or_else(|| invalid("the plan does not say where its surface is"))?;
    let from_machine = invert(frames.document_to_machine)
        .ok_or_else(|| invalid("the plan's frames cannot be used"))?;

    let (surface, s) = normalized(&photo.marks.iter().map(|m| m.surface).collect::<Vec<_>>());
    let (pixels, q) = normalized(&photo.marks.iter().map(|m| m.pixel).collect::<Vec<_>>());
    let pairs: Vec<(P, P)> = surface.into_iter().zip(pixels).collect();
    let map = homography(&pairs)
        .ok_or_else(|| invalid("the marks lie on a line; spread them over the sheet"))?;
    let on_photo = |p: P| {
        project(&map, [(p[0] - s[0]) / s[2], (p[1] - s[1]) / s[2]])
            .map(|p| [p[0] * q[2] + q[0], p[1] * q[2] + q[1]])
    };
    let mut residual = 0.0f64;
    for mark in &photo.marks {
        let at =
            on_photo(mark.surface).ok_or_else(|| invalid("the marks do not fit one flat sheet"))?;
        residual = residual.max((at[0] - mark.pixel[0]).hypot(at[1] - mark.pixel[1]));
    }
    if residual > photo.max_residual {
        return Err(invalid(format!(
            "a mark is {residual:.1} pixels from where the others put it, more than {}: measure them again",
            photo.max_residual
        )));
    }

    // The page part to look at: the planned lines and a tenth around them.
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (op, _) in traces(plan) {
        for point in &op.path {
            let [x, y] = apply(from_machine, *point);
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x),
                bounds[3].max(y),
            ];
        }
    }
    let margin = 0.1 * (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]).max(1e-6);
    let (left, top) = (bounds[0] - margin, bounds[1] - margin);
    let (w, h) = (
        bounds[2] - bounds[0] + 2.0 * margin,
        bounds[3] - bounds[1] + 2.0 * margin,
    );
    let scale = LONG_SIDE / w.max(h);
    let page_to_pixel = [scale, 0.0, 0.0, scale, -left * scale, -top * scale];
    let (width, height) = (
        (w * scale).ceil().max(1.0) as u32,
        (h * scale).ceil().max(1.0) as u32,
    );
    // Pixels for a surface unit, from what a page unit is on both.
    let unit = (to_surface[0] * to_surface[3] - to_surface[1] * to_surface[2])
        .abs()
        .sqrt();
    let taken = crate::similarity::decode_reference(photograph).map_err(invalid)?;
    let image = RgbaImage::from_fn(width, height, |x, y| {
        let page = [
            left + (f64::from(x) + 0.5) / scale,
            top + (f64::from(y) + 0.5) / scale,
        ];
        on_photo(apply(to_surface, page))
            .and_then(|p| sample(&taken, p))
            .unwrap_or(Rgba([0, 0, 0, 0]))
    });
    Ok(Rectified {
        image,
        photo_sha256: crate::digest::sha256_hex(photograph),
        residual: (residual * 1e3).round() / 1e3,
        marks: photo.marks.len(),
        from_machine: concat(page_to_pixel, from_machine),
        reach: (photo.tolerance / unit * scale).max(1.5),
    })
}

/// The color between the four pixels around `p`; none outside.
fn sample(image: &RgbaImage, p: P) -> Option<Rgba<u8>> {
    let (x, y) = (p[0] - 0.5, p[1] - 0.5);
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    if !(p[0] >= 0.0 && p[1] >= 0.0 && p[0] < w && p[1] < h) {
        return None;
    }
    let at = |x: f64, y: f64| {
        image
            .get_pixel(x.clamp(0.0, w - 1.0) as u32, y.clamp(0.0, h - 1.0) as u32)
            .0
            .map(f64::from)
    };
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let corners = [
        (at(x0, y0), (1.0 - fx) * (1.0 - fy)),
        (at(x0 + 1.0, y0), fx * (1.0 - fy)),
        (at(x0, y0 + 1.0), (1.0 - fx) * fy),
        (at(x0 + 1.0, y0 + 1.0), fx * fy),
    ];
    let mut out = [255u8; 4];
    for (channel, value) in out.iter_mut().enumerate().take(3) {
        *value = corners
            .iter()
            .map(|(color, part)| color[channel] * part)
            .sum::<f64>()
            .round() as u8;
    }
    Some(Rgba(out))
}

fn apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    let sum: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
    sum.sqrt() / (255.0 * 3f64.sqrt())
}

/// Points of the planned lines by the cell they are in.
struct Planned {
    cell: f64,
    points: HashMap<(i64, i64), Vec<(usize, P)>>,
}

impl Planned {
    fn key(&self, p: P) -> (i64, i64) {
        (
            (p[0] / self.cell).floor() as i64,
            (p[1] / self.cell).floor() as i64,
        )
    }

    /// Whether a line other than `own` passes within a cell's size.
    fn near(&self, p: P, own: Option<usize>) -> bool {
        let (cx, cy) = self.key(p);
        (cx - 1..=cx + 1).any(|x| {
            (cy - 1..=cy + 1).any(|y| {
                self.points.get(&(x, y)).is_some_and(|list| {
                    list.iter().any(|(line, q)| {
                        Some(*line) != own && (p[0] - q[0]).hypot(p[1] - q[1]) < self.cell
                    })
                })
            })
        })
    }
}

impl Rectified {
    /// The operation's line in this picture's pixels.
    pub(super) fn path<'a>(&'a self, op: &'a Operation) -> impl Iterator<Item = P> + 'a {
        op.path.iter().map(|point| apply(self.from_machine, *point))
    }

    /// Points along the line, one a pixel.
    fn along(&self, op: &Operation) -> Vec<P> {
        let path: Vec<P> = self.path(op).collect();
        let mut out = Vec::new();
        for pair in path.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let steps = (b[0] - a[0]).hypot(b[1] - a[1]).ceil().max(1.0);
            for step in 0..steps as usize {
                let t = step as f64 / steps;
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            }
        }
        out.extend(path.last());
        out
    }

    fn planned(&self, lines: &[Vec<P>]) -> Planned {
        let mut planned = Planned {
            cell: 2.0 * self.reach + 2.0,
            points: HashMap::new(),
        };
        for (index, line) in lines.iter().enumerate() {
            for point in line {
                let key = planned.key(*point);
                planned.points.entry(key).or_default().push((index, *point));
            }
        }
        planned
    }

    fn color(&self, x: f64, y: f64) -> Option<[f64; 3]> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let pixel = self.image.get_pixel_checked(x as u32, y as u32)?;
        (pixel[3] > 0).then(|| [pixel[0], pixel[1], pixel[2]].map(f64::from))
    }

    /// The paper's color around `p`: the middle of two rings, which a line or
    /// two through them does not move.
    fn paper(&self, p: P) -> Option<[f64; 3]> {
        let mut colors = Vec::with_capacity(32);
        for (ring, radius) in [2.5 * self.reach + 4.0, 5.0 * self.reach + 8.0]
            .into_iter()
            .enumerate()
        {
            for step in 0..16 {
                let angle = (f64::from(step) + 0.5 * ring as f64) * std::f64::consts::TAU / 16.0;
                colors.extend(self.color(p[0] + radius * angle.cos(), p[1] + radius * angle.sin()));
            }
        }
        if colors.len() < 12 {
            return None;
        }
        Some([0, 1, 2].map(|channel| {
            let mut values: Vec<f64> = colors.iter().map(|c| c[channel]).collect();
            values.sort_by(f64::total_cmp);
            values[values.len() / 2]
        }))
    }

    /// The strongest color within reach of `p` against the paper around it.
    fn ink(&self, p: P) -> Option<f64> {
        let paper = self.paper(p)?;
        self.color(p[0], p[1])?;
        let reach = self.reach.ceil() as i32;
        let mut strongest = 0.0f64;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let (dx, dy) = (f64::from(dx), f64::from(dy));
                if dx.hypot(dy) <= self.reach
                    && let Some(color) = self.color(p[0] + dx, p[1] + dy)
                {
                    strongest = strongest.max(apart(color, paper));
                }
            }
        }
        Some(strongest)
    }

    /// Every planned line as the photograph shows it. Points another line
    /// passes by are left out: their ink may be the other's.
    pub(super) fn measure(&self, plan: &MotionRecipe) -> Vec<Measured> {
        let ops: Vec<(&Operation, String)> = traces(plan).collect();
        let lines: Vec<Vec<P>> = ops.iter().map(|(op, _)| self.along(op)).collect();
        let planned = self.planned(&lines);
        ops.iter()
            .zip(&lines)
            .enumerate()
            .map(|(index, ((op, element_id), line))| {
                // Enough points of a long line.
                let step = (line.len() / 2000).max(1);
                let own: Vec<P> = line
                    .iter()
                    .step_by(step)
                    .filter(|p| !planned.near(**p, Some(index)))
                    .copied()
                    .collect();
                let inks: Vec<f64> = own.iter().filter_map(|p| self.ink(*p)).collect();
                let mut drawn: Vec<f64> = inks.iter().copied().filter(|v| *v >= INK).collect();
                drawn.sort_by(f64::total_cmp);
                let round = |v: f64| (v * 1e3).round() / 1e3;
                let enough = inks.len() >= FEW && inks.len() as f64 >= SEEN * own.len() as f64;
                Measured {
                    operation_id: op.operation_id.clone(),
                    element_id: element_id.clone(),
                    points: inks.len(),
                    drawn: enough.then(|| round(drawn.len() as f64 / inks.len() as f64)),
                    contrast: (enough && !drawn.is_empty()).then(|| round(drawn[drawn.len() / 2])),
                }
            })
            .collect()
    }

    /// Whether the box has ink away from every planned line; none when it is
    /// not on the photograph.
    pub(super) fn ink_apart(&self, plan: &MotionRecipe, bbox: [f64; 4]) -> Option<bool> {
        let [x, y, w, h] = bbox;
        if !(bbox.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0) {
            return None;
        }
        let lines: Vec<Vec<P>> = traces(plan).map(|(op, _)| self.along(op)).collect();
        let planned = self.planned(&lines);
        let (right, bottom) = (
            (x + w).min(f64::from(self.image.width())),
            (y + h).min(f64::from(self.image.height())),
        );
        let (mut looked, mut ink) = (0usize, 0usize);
        let step = ((w * h).sqrt() / 200.0).max(1.0);
        let mut py = y.max(0.0) + 0.5;
        while py < bottom {
            let mut px = x.max(0.0) + 0.5;
            while px < right {
                let p = [px, py];
                if !planned.near(p, None)
                    && let (Some(color), Some(paper)) = (self.color(px, py), self.paper(p))
                {
                    looked += 1;
                    ink += usize::from(apart(color, paper) >= INK);
                }
                px += step;
            }
            py += step;
        }
        (looked >= FEW).then_some(ink >= 3)
    }

    /// The planned lines alone, in the photograph's place and size.
    #[must_use]
    pub fn plan_svg(&self, plan: &MotionRecipe) -> String {
        use std::fmt::Write;
        let (width, height) = self.image.dimensions();
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\"><rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/><g fill=\"none\" stroke=\"#000000\" stroke-width=\"3\">"
        );
        for (op, _) in traces(plan) {
            svg.push_str("<polyline points=\"");
            for [x, y] in self.path(op) {
                let _ = write!(svg, "{x:.1},{y:.1} ");
            }
            svg.push_str("\"/>");
        }
        svg.push_str("</g></svg>\n");
        svg
    }
}
