//! The picture an object leaves in the file for programs that do not know
//! it.
//!
//! AutoCAD's verticals (walls, pipes, alignments) and other programs define
//! objects of their own. For everyone else such an object keeps its picture:
//! lines, arcs, faces and texts in a binary form, group code 310.

use super::entities::first;
use super::plot_style::{full_color, numbered_color};
use super::reader::DxfPair;
use super::types::{BY_BLOCK, Entity, HatchBoundary, LINE_WEIGHT_BY_BLOCK, LwVertex, TextFormat};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_PARTS: usize = 200_000;

type Point3 = [f64; 3];

/// What the picture refers to by number: the layers and the line types of
/// the drawing, in the order of their tables.
#[derive(Default)]
pub(super) struct Names {
    pub layers: Vec<String>,
    pub linetypes: Vec<String>,
}

/// The bytes of the picture in the record of an entity.
pub(super) fn picture(record: &[DxfPair]) -> Option<Vec<u8>> {
    let start = record
        .iter()
        .position(|pair| matches!(pair.code, 92 | 160))?;
    chunks(&record[start + 1..]).filter(|bytes| bytes.len() > 8)
}

/// The bytes in the pairs of group code 310 that a part of a record begins
/// with.
pub(super) fn chunks(record: &[DxfPair]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for pair in record.iter().take_while(|pair| pair.code == 310) {
        let digits: Vec<u8> = pair
            .value
            .trim()
            .chars()
            .map(|digit| digit.to_digit(16).map(|digit| digit as u8))
            .collect::<Option<_>>()?;
        bytes.extend(digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]));
        if bytes.len() > MAX_BYTES {
            return None;
        }
    }
    Some(bytes)
}

struct Bytes<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..)?.get(..count)?;
        self.at += count;
        Some(taken)
    }

    fn long(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn count(&mut self) -> Option<usize> {
        let count = self.long()? as usize;
        // Whatever is counted takes at least a byte.
        (count <= self.bytes.len()).then_some(count)
    }

    fn double(&mut self) -> Option<f64> {
        let bytes = self.take(8)?.try_into().ok()?;
        Some(f64::from_le_bytes(bytes)).filter(|value| value.is_finite())
    }

    fn point(&mut self) -> Option<Point3> {
        Some([self.double()?, self.double()?, self.double()?])
    }

    fn points(&mut self) -> Option<Vec<Point3>> {
        let count = self.count()?;
        (0..count).map(|_| self.point()).collect()
    }

    /// A text up to its zero, filled up to a multiple of four bytes.
    fn text(&mut self, is_unicode: bool) -> Option<String> {
        let rest = self.bytes.get(self.at..)?;
        let (text, length) = if is_unicode {
            let units: Vec<u16> = rest
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|unit| *unit != 0)
                .collect();
            (String::from_utf16_lossy(&units), units.len() * 2 + 2)
        } else {
            let end = rest.iter().position(|byte| *byte == 0)?;
            let bytes = &rest[..end];
            let text = match std::str::from_utf8(bytes) {
                Ok(text) => text.to_owned(),
                Err(_) => encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling_and_without_replacement(bytes)
                    .unwrap_or_else(|| encoding_rs::WINDOWS_1252.decode(bytes).0)
                    .into_owned(),
            };
            (text, end + 1)
        };
        self.at = (self.at + length).next_multiple_of(4);
        Some(text)
    }
}

/// The rows that give x and y, of a matrix from the parts to the drawing.
type Rows = [[f64; 4]; 3];

const STRAIGHT: Rows = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

fn compose(outer: &Rows, inner: &Rows) -> Rows {
    let mut result = [[0.0; 4]; 3];
    for (row, own) in result.iter_mut().zip(outer) {
        for (column, value) in row.iter_mut().enumerate() {
            *value = (0..3)
                .map(|index| own[index] * inner[index][column])
                .sum::<f64>()
                + if column == 3 { own[3] } else { 0.0 };
        }
    }
    result
}

/// Draws the parts of a picture with the properties set before each.
struct Painter<'a> {
    names: &'a Names,
    layer: String,
    color: Option<String>,
    line_weight: Option<f64>,
    linetype: Option<String>,
    linetype_scale: f64,
    is_filled: bool,
    matrices: Vec<Rows>,
    parts: Vec<Entity>,
}

/// The entities a picture consists of. `layer`, `color` and `line_weight`
/// are those of the object.
pub(super) fn decode(
    bytes: &[u8],
    names: &Names,
    layer: &str,
    color: &Option<String>,
    line_weight: Option<f64>,
) -> Vec<Entity> {
    let mut painter = Painter {
        names,
        layer: layer.to_owned(),
        color: color.clone(),
        line_weight,
        linetype: None,
        linetype_scale: 1.0,
        is_filled: false,
        matrices: Vec::new(),
        parts: Vec::new(),
    };
    let own_color = color.clone();
    // The length and the number of parts stand in front.
    let mut at = 8;
    while let Some(head) = bytes.get(at..).and_then(|rest| rest.get(..8)) {
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        if size < 8 || painter.parts.len() >= MAX_PARTS {
            break;
        }
        let Some(data) = bytes.get(at + 8..).and_then(|rest| rest.get(..size - 8)) else {
            break;
        };
        // A part that cannot be read is left out; the next one follows at a
        // known place.
        let _ = painter.part(kind, Bytes { bytes: data, at: 0 }, &own_color);
        at += size;
    }
    painter.parts
}

impl Painter<'_> {
    fn place(&self, [x, y, z]: Point3) -> (f64, f64) {
        let [a, b, _] = self.matrices.last().unwrap_or(&STRAIGHT);
        (
            a[0] * x + a[1] * y + a[2] * z + a[3],
            b[0] * x + b[1] * y + b[2] * z + b[3],
        )
    }

    fn turn(&self, [x, y, z]: Point3) -> (f64, f64) {
        let [a, b, _] = self.matrices.last().unwrap_or(&STRAIGHT);
        (
            a[0] * x + a[1] * y + a[2] * z,
            b[0] * x + b[1] * y + b[2] * z,
        )
    }

    fn polyline(&mut self, vertices: Vec<LwVertex>, is_closed: bool) {
        match vertices.len() {
            0 => {}
            1 => self.parts.push(Entity::Point {
                pt: (vertices[0].x, vertices[0].y),
                layer: self.layer.clone(),
                color: self.color.clone(),
            }),
            _ => self.parts.push(Entity::LwPolyline {
                vertices,
                is_closed,
                layer: self.layer.clone(),
                color: self.color.clone(),
                line_weight: self.line_weight,
                linetype: self.linetype.clone(),
                linetype_scale: self.linetype_scale,
                widths: Vec::new(),
                continuous_linetype: false,
            }),
        }
    }

    fn area(&mut self, vertices: Vec<LwVertex>) {
        self.parts.push(Entity::Hatch {
            boundaries: vec![HatchBoundary::Polyline {
                vertices,
                is_closed: true,
            }],
            is_solid: true,
            pattern_name: "SOLID".into(),
            layer: self.layer.clone(),
            color: self.color.clone(),
            lines: Vec::new(),
            style: 0,
            gradient: None,
        });
    }

    fn corners(&self, points: &[Point3]) -> Vec<LwVertex> {
        points
            .iter()
            .map(|point| {
                let (x, y) = self.place(*point);
                LwVertex { x, y, bulge: 0.0 }
            })
            .collect()
    }

    /// Part of an ellipse, by two half axes at right angles.
    fn arc(&mut self, center: Point3, u: Point3, v: Point3, from: f64, to: f64) {
        let center = self.place(center);
        let (u, v) = (self.turn(u), self.turn(v));
        let is_flat = (u.0 * v.1 - u.1 * v.0).abs() > 1e-9 * u.0.hypot(u.1) * v.0.hypot(v.1);
        let square = (u.0 * v.0 + u.1 * v.1).abs() < 1e-9 * u.0.hypot(u.1) * v.0.hypot(v.1);
        if is_flat && square {
            // Clockwise where the picture is seen from behind.
            let ratio = v.0.hypot(v.1) / u.0.hypot(u.1);
            let (start_param, end_param) = if u.0 * v.1 - u.1 * v.0 > 0.0 {
                (from, to)
            } else {
                (-to, -from)
            };
            self.parts.push(Entity::Ellipse {
                center,
                major_axis: u,
                axis_ratio: ratio,
                start_param,
                end_param,
                layer: self.layer.clone(),
                color: self.color.clone(),
                line_weight: self.line_weight,
                linetype: self.linetype.clone(),
                linetype_scale: self.linetype_scale,
            });
            return;
        }
        // Seen from the side.
        let steps = 64;
        let points = (0..=steps)
            .map(|step| {
                let angle = from + (to - from) * f64::from(step) / f64::from(steps);
                let (sin, cos) = angle.sin_cos();
                LwVertex {
                    x: center.0 + u.0 * cos + v.0 * sin,
                    y: center.1 + u.1 * cos + v.1 * sin,
                    bulge: 0.0,
                }
            })
            .collect();
        self.polyline(points, false);
    }

    fn part(&mut self, kind: u32, mut data: Bytes<'_>, own: &Option<String>) -> Option<()> {
        const TURN: f64 = std::f64::consts::TAU;
        match kind {
            2 => {
                let (center, radius) = (data.point()?, data.double()?);
                let (u, v) = plane(data.point()?);
                self.arc(center, scaled(u, radius), scaled(v, radius), 0.0, TURN);
            }
            3 | 5 => {
                let [a, b, c] = [data.point()?, data.point()?, data.point()?];
                let (center, u, v, sweep) = through(a, b, c)?;
                let sweep = if kind == 3 { TURN } else { sweep };
                self.arc(center, u, v, 0.0, sweep);
            }
            4 => {
                let (center, radius) = (data.point()?, data.double()?);
                let normal = data.point()?;
                let start = unit(data.point()?)?;
                let sweep = data.double()?;
                let side = cross(unit(normal)?, start);
                self.arc(
                    center,
                    scaled(start, radius),
                    scaled(side, radius),
                    0.0,
                    sweep,
                );
            }
            44 => {
                let (center, normal) = (data.point()?, data.point()?);
                let (long, short) = (data.double()?, data.double()?);
                let (from, to, angle) = (data.double()?, data.double()?, data.double()?);
                let (x, y) = plane(normal);
                let (sin, cos) = angle.sin_cos();
                let along = |a: f64, b: f64| [0, 1, 2].map(|index| x[index] * a + y[index] * b);
                let (u, v) = (along(cos, sin), along(-sin, cos));
                self.arc(center, scaled(u, long), scaled(v, short), from, to);
            }
            6 | 32 => {
                let points = data.points()?;
                let corners = self.corners(&points);
                self.polyline(corners, false);
            }
            7 => {
                let points = data.points()?;
                let corners = self.corners(&points);
                if self.is_filled {
                    self.area(corners);
                } else {
                    self.polyline(corners, true);
                }
                self.is_filled = false;
            }
            8 => {
                let (rows, columns) = (data.count()?, data.count()?);
                let count = rows.checked_mul(columns)?;
                let points: Vec<Point3> =
                    (0..count).map(|_| data.point()).collect::<Option<_>>()?;
                for row in points.chunks(columns.max(1)) {
                    let corners = self.corners(row);
                    self.polyline(corners, false);
                }
                for column in 0..columns {
                    let line: Vec<Point3> = points
                        .iter()
                        .skip(column)
                        .step_by(columns)
                        .copied()
                        .collect();
                    let corners = self.corners(&line);
                    self.polyline(corners, false);
                }
            }
            9 => self.shell(data)?,
            10 | 36 => {
                let (at, _, along) = (data.point()?, data.point()?, data.point()?);
                let (height, width, slant) = (data.double()?, data.double()?, data.double()?);
                let text = data.text(kind == 36)?;
                self.text(text, at, along, [height, width, slant]);
            }
            11 | 38 => {
                let (at, _, along) = (data.point()?, data.point()?, data.point()?);
                let text = data.text(kind == 38)?;
                data.take(8)?;
                let (height, width, slant) = (data.double()?, data.double()?, data.double()?);
                self.text(text, at, along, [height, width, slant]);
            }
            12 | 13 => {
                let (start, other) = (data.point()?, data.point()?);
                let (start, other) = (self.place(start), self.place(other));
                self.parts.push(Entity::Ray {
                    start,
                    direction: (other.0 - start.0, other.1 - start.1),
                    both_ways: kind == 12,
                    layer: self.layer.clone(),
                    color: self.color.clone(),
                    line_weight: self.line_weight,
                    linetype: self.linetype.clone(),
                });
            }
            14 => self.color = indexed(data.long()?, own),
            16 => {
                let index = data.long()? as usize;
                if let Some(name) = self.names.layers.get(index) {
                    self.layer.clone_from(name);
                }
            }
            18 => {
                let index = data.long()? as usize;
                self.linetype = match index {
                    32_766 => Some(BY_BLOCK.into()),
                    _ => self.names.linetypes.get(index).cloned(),
                };
            }
            20 => self.is_filled = data.long()? != 0,
            22 => {
                let value = data.long()?;
                self.color = match value >> 24 {
                    0xc2 => Some(full_color(value & 0x00ff_ffff)),
                    0xc3 => indexed(value & 0xff, own),
                    0xc1 => Some(BY_BLOCK.into()),
                    _ => own.clone(),
                };
            }
            23 => {
                self.line_weight = match data.long()? as i32 {
                    weight @ 0..=1_000 => Some(f64::from(weight) / 100.0),
                    -2 => Some(LINE_WEIGHT_BY_BLOCK),
                    _ => None,
                };
            }
            24 => {
                self.linetype_scale = Some(data.double()?)
                    .filter(|scale| *scale > 0.0)
                    .unwrap_or(1.0);
            }
            29 | 30 => {
                let mut rows = [[0.0; 4]; 3];
                for value in rows.iter_mut().flatten() {
                    *value = data.double()?;
                }
                let outer = self.matrices.last().unwrap_or(&STRAIGHT);
                self.matrices.push(compose(outer, &rows));
            }
            31 => {
                self.matrices.pop();
            }
            33 => self.light_polyline(data.bytes)?,
            _ => {}
        }
        Some(())
    }

    /// Faces, of which the edges are drawn, each once.
    fn shell(&mut self, mut data: Bytes<'_>) -> Option<()> {
        let points = data.points()?;
        let entries = data.count()?;
        let mut faces: Vec<Vec<usize>> = Vec::new();
        let mut edges = 0;
        let mut read = 0;
        while read < entries {
            let count = (data.long()? as i32).unsigned_abs() as usize;
            read += count + 1;
            edges += count;
            if read > entries {
                return None;
            }
            faces.push(
                (0..count)
                    .map(|_| data.long().map(|index| index as usize))
                    .collect::<Option<_>>()?,
            );
        }
        // Colors, layers, line types and markers of the edges may stand in
        // front of what tells which of them are hidden.
        let mut hidden = vec![false; edges];
        if let Some(flags) = data.long() {
            for bit in [1, 2, 4, 0x20] {
                if flags & bit != 0 {
                    data.take(edges * 4);
                }
            }
            if flags & 0x40 != 0 {
                for hidden in &mut hidden {
                    *hidden = data.long() == Some(0);
                }
            }
        }
        let mut hidden = hidden.into_iter();
        let mut drawn = std::collections::HashSet::new();
        for face in faces {
            for (index, from) in face.iter().enumerate() {
                let to = face[(index + 1) % face.len()];
                if hidden.next() == Some(true) || !drawn.insert((*from.min(&to), *from.max(&to))) {
                    continue;
                }
                let (Some(from), Some(to)) = (points.get(*from), points.get(to)) else {
                    continue;
                };
                let (start, end) = (self.place(*from), self.place(*to));
                if start != end {
                    self.parts.push(Entity::Line {
                        start,
                        end,
                        layer: self.layer.clone(),
                        color: self.color.clone(),
                        line_weight: self.line_weight,
                        linetype: self.linetype.clone(),
                        linetype_scale: self.linetype_scale,
                    });
                }
            }
        }
        Some(())
    }

    fn text(&mut self, text: String, at: Point3, along: Point3, look: [f64; 3]) {
        let [height, width_factor, oblique] = look;
        let direction = self.turn(along);
        let size = direction.0.hypot(direction.1);
        if text.trim().is_empty() || height <= 0.0 || size <= 0.0 {
            return;
        }
        let [a, b, _] = self.matrices.last().unwrap_or(&STRAIGHT);
        let scale = (a[0] * b[1] - a[1] * b[0]).abs().sqrt();
        self.parts.push(Entity::Text {
            text,
            insert: self.place(at),
            height: height * scale,
            rotation_deg: direction.1.atan2(direction.0).to_degrees(),
            layer: self.layer.clone(),
            color: self.color.clone(),
            h_align: 0,
            v_align: 0,
            format: TextFormat {
                width_factor: if width_factor > 0.0 {
                    width_factor
                } else {
                    1.0
                },
                oblique_deg: oblique.to_degrees(),
                ..TextFormat::default()
            },
            line_weight: self.line_weight,
        });
    }

    /// A polyline packed as in a DWG file, bit by bit.
    fn light_polyline(&mut self, bytes: &[u8]) -> Option<()> {
        let mut bits = Bits { bytes, at: 32 };
        let flags = bits.short()?;
        for (flag, count) in [(4, 1), (8, 1), (2, 1), (1, 3)] {
            if flags & flag != 0 {
                for _ in 0..count {
                    bits.double()?;
                }
            }
        }
        let count = bits.long()? as usize;
        let bulges = if flags & 16 != 0 { bits.long()? } else { 0 } as usize;
        if count == 0 || count.max(bulges) > bytes.len() * 8 {
            return None;
        }
        if flags & 1024 != 0 {
            bits.long()?;
        }
        if flags & 32 != 0 {
            bits.long()?;
        }
        let mut x = bits.raw_double()?;
        let mut y = bits.raw_double()?;
        let mut points = vec![[x, y, 0.0]];
        for _ in 1..count {
            x = bits.double_after(x)?;
            y = bits.double_after(y)?;
            points.push([x, y, 0.0]);
        }
        let mut corners = self.corners(&points);
        for corner in corners.iter_mut().take(bulges) {
            corner.bulge = bits.double()?;
        }
        self.polyline(corners, flags & 512 != 0);
        Some(())
    }
}

fn indexed(index: u32, own: &Option<String>) -> Option<String> {
    match index {
        0 => Some(BY_BLOCK.into()),
        1..=255 => Some(numbered_color(index as i16)),
        _ => own.clone(),
    }
}

fn scaled(point: Point3, by: f64) -> Point3 {
    point.map(|part| part * by)
}

fn dot(a: Point3, b: Point3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point3, b: Point3) -> Point3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(point: Point3) -> Option<Point3> {
    let length = dot(point, point).sqrt();
    (length > 0.0).then(|| scaled(point, 1.0 / length))
}

/// Two directions at right angles in the plane of a normal, chosen as
/// AutoCAD does.
fn plane(normal: Point3) -> (Point3, Point3) {
    let normal = unit(normal).unwrap_or([0.0, 0.0, 1.0]);
    let up = if normal[0].abs() < 1.0 / 64.0 && normal[1].abs() < 1.0 / 64.0 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let x = unit(cross(up, normal)).unwrap_or([1.0, 0.0, 0.0]);
    (x, cross(normal, x))
}

/// The arc from `a` over `b` to `c`: its center, the half axes from there to
/// `a` and square to it, and how far it turns.
fn through(a: Point3, b: Point3, c: Point3) -> Option<(Point3, Point3, Point3, f64)> {
    let minus = |p: Point3, q: Point3| [0, 1, 2].map(|index| p[index] - q[index]);
    let (ab, ac) = (minus(b, a), minus(c, a));
    let normal = cross(ab, ac);
    let size = dot(normal, normal);
    if size <= 1e-18 * dot(ab, ab) * dot(ac, ac) {
        return None;
    }
    let first = scaled(cross(normal, ab), dot(ac, ac));
    let second = scaled(cross(ac, normal), dot(ab, ab));
    let to_center = [0, 1, 2].map(|index| (first[index] + second[index]) / (2.0 * size));
    let center = [0, 1, 2].map(|index| a[index] + to_center[index]);
    let u = minus(a, center);
    let v = cross(unit(normal)?, u);
    let end = minus(c, center);
    let sweep = dot(end, v)
        .atan2(dot(end, u))
        .rem_euclid(std::f64::consts::TAU);
    Some((center, u, v, sweep))
}

/// Numbers packed bit by bit, as in a DWG file.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bits(&mut self, count: usize) -> Option<u64> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.at / 8)?;
            value = value << 1 | u64::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn little(&mut self, count: usize) -> Option<u64> {
        let mut value = 0;
        for index in 0..count {
            value |= self.bits(8)? << (8 * index);
        }
        Some(value)
    }

    fn short(&mut self) -> Option<u64> {
        match self.bits(2)? {
            0 => self.little(2),
            1 => self.little(1),
            2 => Some(0),
            _ => Some(256),
        }
    }

    fn long(&mut self) -> Option<u64> {
        match self.bits(2)? {
            0 => self.little(4),
            1 => self.little(1),
            2 => Some(0),
            _ => None,
        }
    }

    fn raw_double(&mut self) -> Option<f64> {
        self.little(8)
            .map(f64::from_bits)
            .filter(|value| value.is_finite())
    }

    fn double(&mut self) -> Option<f64> {
        match self.bits(2)? {
            0 => self.raw_double(),
            1 => Some(1.0),
            2 => Some(0.0),
            _ => None,
        }
    }

    /// A number that shares its first bytes with the one before.
    fn double_after(&mut self, before: f64) -> Option<f64> {
        let kept = before.to_bits();
        let value = match self.bits(2)? {
            0 => kept,
            1 => kept & 0xffff_ffff_0000_0000 | self.little(4)?,
            2 => {
                let middle = self.little(2)?;
                kept & 0xffff_0000_0000_0000 | middle << 32 | self.little(4)?
            }
            _ => self.little(8)?,
        };
        Some(f64::from_bits(value)).filter(|value| value.is_finite())
    }
}

/// The edges of a MESH, whose faces the file names by the numbers of their
/// corners. One that is to be smoothed is drawn as its cage.
pub(super) fn mesh_edges(record: &[DxfPair]) -> Vec<((f64, f64), (f64, f64))> {
    let count = first(record, 92).unwrap_or(0.0) as usize;
    let Some(start) = record.iter().position(|pair| pair.code == 93) else {
        return Vec::new();
    };
    let corners: Vec<(f64, f64)> = super::entities::points(&record[..start], 10)
        .into_iter()
        .take(count)
        .collect();
    let mut entries = record[start + 1..]
        .iter()
        .take_while(|pair| pair.code == 90)
        .map(|pair| pair.value.trim().parse::<usize>().unwrap_or(usize::MAX));
    let mut edges = std::collections::BTreeSet::new();
    while let Some(size) = entries.next() {
        let face: Vec<usize> = entries.by_ref().take(size.min(1_000)).collect();
        for (index, from) in face.iter().enumerate() {
            let to = face[(index + 1) % face.len()];
            edges.insert((*from.min(&to), *from.max(&to)));
        }
    }
    edges
        .into_iter()
        .filter_map(|(from, to)| Some((*corners.get(from)?, *corners.get(to)?)))
        .filter(|(from, to)| from != to)
        .collect()
}
