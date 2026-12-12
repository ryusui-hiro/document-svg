//! A diagnostic overlay, never a normal conversion. Keep the accepted list
//! deliberately small: unknown presentation can change what should be visible.
use super::inspect::{Inventory, Tokens, invalid, limit, reference};
use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, Paint, SourceMeta, SourceSpace, Stroke};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

const LABEL: &str = "LIMITED POLYLINE INSPECTION / NOT A DRAWING";
const MAX_VERTICES: usize = 100_000;
const MAX_LINES: usize = 4096;

#[derive(Default)]
pub(super) struct Geometry {
    points: HashMap<u64, [f64; 2]>,
    directions: HashMap<u64, [f64; 2]>,
    placements: HashMap<u64, (u64, u64)>,
    polylines: HashMap<u64, Vec<u64>>,
    vertices: usize,
    members: Option<Vec<u64>>,
    size: Option<(u64, u64)>,
    paper: Option<(u64, u64)>,
}

fn unsupported(reason: &str) -> Error {
    Error::Unsupported(format!(
        "limited P21 polyline inspection: {reason}; use inspect-p21 without --polyline-preview for inventory"
    ))
}

fn id(s: &str) -> Result<u64> {
    reference(s).ok_or_else(|| invalid("expected a reference"))
}

fn ids(tokens: Tokens<'_>) -> Result<Vec<u64>> {
    if tokens.len() % 2 != 1 || !tokens.iter().skip(1).step_by(2).all(|s| *s == ",") {
        return Err(invalid("expected a reference list"));
    }
    tokens.iter().step_by(2).map(|v| id(v)).collect()
}

fn number(s: &str) -> Result<f64> {
    s.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= 1e8)
        .ok_or_else(|| invalid("expected a bounded 2D coordinate"))
}

impl Geometry {
    pub(super) fn add(&mut self, key: u64, parts: &BTreeMap<String, Tokens<'_>>) -> Result<()> {
        for (name, &args) in parts {
            match (name.as_str(), args) {
                ("CARTESIAN_POINT" | "DIRECTION", [_, ",", "(", x, ",", y, ")"]) => {
                    let target = if name == "DIRECTION" {
                        &mut self.directions
                    } else {
                        &mut self.points
                    };
                    target.insert(key, [number(x)?, number(y)?]);
                }
                ("AXIS2_PLACEMENT_2D", [_, ",", origin, ",", axis]) => {
                    self.placements.insert(key, (id(origin)?, id(axis)?));
                }
                ("POLYLINE", [_, ",", "(", refs @ .., ")"]) => {
                    let vertices = ids(refs)?;
                    self.vertices += vertices.len();
                    if self.vertices > MAX_VERTICES || self.polylines.len() == MAX_LINES {
                        return Err(limit("polyline inspection geometry budget exceeded"));
                    }
                    self.polylines.insert(key, vertices);
                }
                ("DRAWING_SHEET_REVISION", [_, ",", "(", refs @ .., ")", ",", _, ",", _])
                    if self.members.is_none() =>
                {
                    self.members = Some(ids(refs)?);
                }
                ("PRESENTATION_SIZE", [sheet, ",", paper]) if self.size.is_none() => {
                    self.size = Some((id(sheet)?, id(paper)?));
                }
                ("PLANAR_BOX", [_, ",", _, ",", _, ",", placement]) if self.paper.is_none() => {
                    self.paper = Some((key, id(placement)?));
                }
                (
                    "GEOMETRIC_REPRESENTATION_CONTEXT"
                    | "GLOBAL_UNIT_ASSIGNED_CONTEXT"
                    | "REPRESENTATION_CONTEXT"
                    | "LENGTH_UNIT"
                    | "SI_UNIT"
                    | "NAMED_UNIT"
                    | "PLANE_ANGLE_UNIT"
                    | "PRESENTATION_LAYER_ASSIGNMENT"
                    | "PRESENTATION_LAYER_USAGE",
                    _,
                ) => {}
                _ => {
                    return Err(unsupported(&format!(
                        "unsupported record or form {name} at #{key}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn page(&self, report: &Inventory) -> Result<Page> {
        let [sheet] = report.sheets.as_slice() else {
            return Err(unsupported("expected one sheet"));
        };
        let k = match sheet.unit {
            Some("mm") => 72. / 25.4,
            Some("m") => 72000. / 25.4,
            _ => return Err(unsupported("unknown length unit")),
        };
        let [w, h] = sheet.extent.ok_or_else(|| unsupported("unresolved size"))?;
        let (width, height) = (w * k, h * k);
        if !(180.0..=12000.).contains(&width) || !(1.0..=12000.).contains(&height) {
            return Err(unsupported("sheet dimensions outside preview range"));
        }
        let (paper, placement) = self.paper.ok_or_else(|| unsupported("missing paper"))?;
        if self.size != Some((id(&sheet.id)?, paper)) {
            return Err(invalid("sheet/size mismatch"));
        }
        let (origin, axis) = self
            .placements
            .get(&placement)
            .ok_or_else(|| invalid("missing paper placement"))?;
        let &[x0, y0] = self
            .points
            .get(origin)
            .ok_or_else(|| invalid("missing paper origin"))?;
        let &[dx, dy] = self
            .directions
            .get(axis)
            .ok_or_else(|| invalid("missing paper axis"))?;
        let rotation = match (dx, dy) {
            (x, 0.) if x > 0. => 0,
            (0., y) if y > 0. => 90,
            (x, 0.) if x < 0. => 180,
            (0., y) if y < 0. => 270,
            _ => return Err(unsupported("expected an explicit nonzero orthogonal axis")),
        };
        let (u, v) = (dx / dx.hypot(dy), dy / dx.hypot(dy));
        // Inverse paper placement, followed by y-up to y-down. Add an
        // inspection strip below the sheet: it does not shift its coordinates.
        let matrix = [
            u * k,
            v * k,
            v * k,
            -u * k,
            -(u * x0 + v * y0) * k,
            height + (u * y0 - v * x0) * k,
        ];
        let stamp_height = 12. * width / (6. * LABEL.len() as f64 + 10.);
        let mut page = Page::new(1, width, height + stamp_height, "p21-polyline-inspection");
        page.title = LABEL.into();
        page.description =
            "Direct sheet polylines only. No scale, layer visibility, or style inference.".into();
        page.warnings.push(page.description.clone());
        page.source_space = Some(SourceSpace {
            name: "p21-sheet".into(),
            unit: sheet.unit.unwrap().into(),
            to_page: matrix,
            visible_box: None,
            rotation,
        });
        let members = self
            .members
            .as_ref()
            .ok_or_else(|| unsupported("missing sheet membership"))?;
        let mut visited = HashSet::new();
        for key in members {
            if !visited.insert(key) {
                return Err(invalid("duplicate sheet item"));
            }
            if *key == paper {
                continue;
            }
            let vertices = self
                .polylines
                .get(key)
                .ok_or_else(|| unsupported("sheet item is not a direct POLYLINE"))?;
            let mut d = String::new();
            let mut first = None;
            let mut has_length = false;
            for p in vertices {
                let &[x, y] = self
                    .points
                    .get(p)
                    .ok_or_else(|| invalid("missing polyline vertex"))?;
                let px = ((x - x0) * u + (y - y0) * v) * k;
                let py = height + ((x - x0) * v - (y - y0) * u) * k;
                if !(-1e-7..=width + 1e-7).contains(&px) || !(-1e-7..=height + 1e-7).contains(&py) {
                    return Err(unsupported("polyline leaves the sheet"));
                }
                let command = if first.is_none() { 'M' } else { 'L' };
                let (ax, ay) = *first.get_or_insert((px, py));
                has_length |= (px - ax).hypot(py - ay) > 1e-5;
                write!(d, "{command}{px:.6} {py:.6}").unwrap();
            }
            if !has_length {
                return Err(invalid("degenerate polyline"));
            }
            page.nodes.push(Node::Path {
                id: format!("p21-polyline-{key}"),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid("#18294b"),
                    width: 0.7,
                    ..Default::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "POLYLINE".into(),
                    source_id: format!("#{key}"),
                    semantic_role: "cad:inspection".into(),
                    ..Default::default()
                },
            });
        }
        if page.nodes.is_empty()
            || !visited.contains(&paper)
            || page.nodes.len() != self.polylines.len()
        {
            return Err(unsupported(
                "expected the paper and all polylines directly on one sheet",
            ));
        }
        page.nodes.push(inspection_stamp(width, height));
        Ok(page)
    }
}

// A warning is part of the diagnostic, not an optional font resource. A
// fontless SVG renderer can drop all <text> while reporting no errors.
// These original single-stroke paths cover only the fixed warning, never
// user text. A strip below the paper preserves the sheet transform.
fn inspection_stamp(width: f64, height: f64) -> Node {
    let scale = width / (6. * LABEL.len() as f64 + 10.);
    let mut nodes = Vec::new();
    for (i, c) in LABEL.chars().enumerate() {
        let d = match c {
            'A' => "M0 6L2 0L4 6M1 4H3",
            'C' => "M4 1L3 0H1L0 1V5L1 6H3L4 5",
            'D' => "M0 0H2L4 2V4L2 6H0Z",
            'E' => "M4 0H0V6H4M0 3H3",
            'G' => "M4 1L3 0H1L0 1V5L1 6H4V3H2",
            'I' => "M0 0H4M2 0V6M0 6H4",
            'L' => "M0 0V6H4",
            'M' => "M0 6V0L2 3L4 0V6",
            'N' => "M0 6V0L4 6V0",
            'O' => "M1 0H3L4 1V5L3 6H1L0 5V1Z",
            'P' => "M0 6V0H3L4 1V2L3 3H0",
            'R' => "M0 6V0H3L4 1V2L3 3H0M2 3L4 6",
            'S' => "M4 0H1L0 1V2L1 3H3L4 4V5L3 6H0",
            'T' => "M0 0H4M2 0V6",
            'W' => "M0 0V6L2 3L4 6V0",
            'Y' => "M0 0L2 3L4 0M2 3V6",
            '/' => "M0 6L4 0",
            ' ' => continue,
            _ => unreachable!("fixed inspection label"),
        };
        nodes.push(Node::Path {
            id: format!("p21-stamp-{i}"),
            d: d.into(),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#a22717"),
                width: 0.75,
                line_join: crate::ir::LineJoin::Round,
                ..Default::default()
            },
            transform: [1., 0., 0., 1., 6. + 6. * i as f64, 3.],
            clip_id: None,
            meta: Default::default(),
        });
    }
    Node::Group {
        id: "p21-inspection-label".into(),
        nodes,
        opacity: 1.,
        transform: [scale, 0., 0., scale, 0., height],
        clip_id: None,
        meta: SourceMeta {
            alt_text: LABEL.into(),
            semantic_role: "inspection-warning".into(),
            ..Default::default()
        },
    }
}

/// Explicit limited diagnostic, not an SXF conversion. Only a single,
/// unambiguous, orthogonally placed sheet with direct 2D polylines is accepted.
/// Returns the unmodified inventory and a visibly marked inspection page.
pub fn inspect_polylines(bytes: &[u8]) -> Result<(Inventory, Page)> {
    let mut geometry = Geometry::default();
    let report = super::inspect::read_p21(bytes, |id, parts| geometry.add(id, parts))?;
    let page = geometry.page(&report)?;
    Ok((report, page))
}
