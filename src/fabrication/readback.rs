//! The read-back check: each written file is read again from disk, with a
//! reader that shares no code with the writer (the crate's STL and DXF
//! readers, and a separate OBJ reader here), measured, and compared with
//! the specified part within the tolerance.
//!
//! A mesh is measured by its bounding box (width, depth, thickness), its
//! volume, whether every edge joins exactly two triangles wound the same
//! way, and a cross-section at half the thickness, whose loops give the
//! number of bodies and holes, each hole's centre and each round hole's
//! diameter. A DXF profile is measured by its unit, its extent, its rings
//! and its circles.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::evaluate::Model;
use super::geometry::{self, Bounds, Point};
use super::{FabricationDocument, Num, Operation, ScaleRule, Unit};

/// What the part should measure, from the document's parameters where it
/// names them and from the model otherwise.
#[derive(Clone, Debug)]
pub struct Expected {
    pub unit: Unit,
    pub tolerance: f64,
    pub width: f64,
    pub depth: f64,
    pub thickness: f64,
    pub volume: f64,
    /// Total length of every ring, for the volume's allowance.
    pub perimeter: f64,
    pub bodies: usize,
    pub holes: Vec<ExpectedHole>,
    pub min: Point,
    rotate_deg: f64,
    translate: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct ExpectedHole {
    pub from: String,
    pub center: Point,
    pub diameter: Option<f64>,
}

impl Expected {
    #[must_use]
    pub fn from_document(document: &FabricationDocument, model: &Model) -> Self {
        let parameters = &document.parameters;
        let value = |num: &Num, fallback: f64| num.resolve(parameters).unwrap_or(fallback);
        let width = match &document.frame.scale {
            ScaleRule::FitWidth { width } => value(width, model.bounds.width()),
            ScaleRule::Factor { .. } => model.bounds.width(),
        };
        let mut thickness = model.thickness;
        let mut holes: Vec<ExpectedHole> = Vec::new();
        for operation in &document.operations {
            match operation {
                Operation::Extrude(op) => thickness = value(&op.distance, thickness),
                Operation::Hole(op) => {
                    if let (Ok(x), Ok(y), Ok(d)) = (
                        op.center[0].resolve(parameters),
                        op.center[1].resolve(parameters),
                        op.diameter.resolve(parameters),
                    ) {
                        holes.push(ExpectedHole {
                            from: op.id.clone(),
                            center: [x, y],
                            diameter: Some(d),
                        });
                    }
                }
                _ => {}
            }
        }
        for hole in &model.holes {
            if !holes.iter().any(|h| h.from == hole.from) {
                holes.push(ExpectedHole {
                    from: hole.from.clone(),
                    center: hole.center,
                    diameter: hole.diameter,
                });
            }
        }
        let perimeter = model
            .regions
            .iter()
            .map(|region| {
                geometry::perimeter(&region.outer)
                    + region
                        .holes
                        .iter()
                        .map(|h| geometry::perimeter(h))
                        .sum::<f64>()
            })
            .sum();
        Self {
            unit: model.unit,
            tolerance: model.tolerance,
            width,
            depth: model.bounds.height(),
            thickness,
            volume: model.area() * thickness,
            perimeter,
            bodies: model.regions.len(),
            holes,
            min: model.bounds.min,
            rotate_deg: model.rotate_deg,
            translate: model.translate,
        }
    }

    fn unplace(&self, p: [f64; 3]) -> [f64; 3] {
        let (sin, cos) = self.rotate_deg.to_radians().sin_cos();
        let (x, y) = (p[0] - self.translate[0], p[1] - self.translate[1]);
        [
            x * cos + y * sin,
            -x * sin + y * cos,
            p[2] - self.translate[2],
        ]
    }
}

/// One measured quantity against its specified value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub quantity: String,
    pub expected: f64,
    pub measured: f64,
    /// The largest difference accepted.
    pub allowed: f64,
    pub within_tolerance: bool,
}

/// The read-back check of one file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Readback {
    pub passed: bool,
    /// The reader used.
    pub reader: String,
    pub tolerance: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triangles: Option<usize>,
    /// Every edge joins exactly two triangles, wound the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watertight: Option<bool>,
    pub comparisons: Vec<Comparison>,
    pub problems: Vec<String>,
}

struct Report {
    tolerance: f64,
    comparisons: Vec<Comparison>,
    problems: Vec<String>,
}

impl Report {
    fn compare(&mut self, quantity: &str, expected: f64, measured: f64, allowed: f64) {
        let within = (expected - measured).abs() <= allowed;
        if !within {
            self.problems.push(format!(
                "{quantity} is {measured}, expected {expected} within {allowed}"
            ));
        }
        self.comparisons.push(Comparison {
            quantity: quantity.to_string(),
            expected,
            measured,
            allowed,
            within_tolerance: within,
        });
    }

    fn count(&mut self, quantity: &str, expected: usize, measured: usize) {
        self.compare(quantity, expected as f64, measured as f64, 0.0);
    }

    fn finish(self, reader: &str, triangles: Option<usize>, watertight: Option<bool>) -> Readback {
        Readback {
            passed: self.problems.is_empty(),
            reader: reader.to_string(),
            tolerance: self.tolerance,
            triangles,
            watertight,
            comparisons: self.comparisons,
            problems: self.problems,
        }
    }
}

/// Triangles of an OBJ file: `v` and `f` records, polygons fanned.
fn read_obj(text: &str) -> Result<Vec<[[f64; 3]; 3]>, String> {
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut triangles = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("v") => {
                let values: Vec<f64> = fields
                    .take(3)
                    .map(|f| f.parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("line {}: bad vertex", number + 1))?;
                if values.len() != 3 {
                    return Err(format!("line {}: a vertex needs x, y and z", number + 1));
                }
                vertices.push([values[0], values[1], values[2]]);
            }
            Some("f") => {
                let mut corners = Vec::new();
                for field in fields {
                    let index: i64 = field
                        .split('/')
                        .next()
                        .unwrap_or("")
                        .parse()
                        .map_err(|_| format!("line {}: bad face index", number + 1))?;
                    let resolved = if index < 0 {
                        vertices.len() as i64 + index
                    } else {
                        index - 1
                    };
                    let vertex = usize::try_from(resolved)
                        .ok()
                        .and_then(|i| vertices.get(i))
                        .ok_or_else(|| format!("line {}: face index out of range", number + 1))?;
                    corners.push(*vertex);
                }
                for k in 1..corners.len().saturating_sub(1) {
                    triangles.push([corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
    }
    Ok(triangles)
}

type Key3 = (u64, u64, u64);

fn key3(p: [f64; 3]) -> Key3 {
    (p[0].to_bits(), p[1].to_bits(), p[2].to_bits())
}

/// Read a written mesh back and compare it with the part.
#[must_use]
pub fn check_mesh_file(path: &Path, expected: &Expected) -> Readback {
    let mut report = Report {
        tolerance: expected.tolerance,
        comparisons: Vec::new(),
        problems: Vec::new(),
    };
    let is_obj = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("obj"));
    let is_glb = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("glb"));
    let is_3mf = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("3mf"));
    let reader = if is_3mf {
        "document_svg 3MF reader (build items, unit declared on the model)"
    } else if is_glb {
        "document_svg glTF reader (single placed mesh, metres)"
    } else if is_obj {
        "OBJ reader of the read-back check"
    } else {
        "document_svg STL reader (ASCII and binary)"
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(problem) => {
            report
                .problems
                .push(format!("cannot read the file: {problem}"));
            return report.finish(reader, None, None);
        }
    };
    let triangles = if is_3mf {
        // The reader gives millimetres; the part is in the frame's unit.
        let per_unit = expected.unit.millimetres();
        crate::cad::threemf::fabrication_triangles(&bytes)
            .map(|mut triangles| {
                for v in triangles.iter_mut().flatten() {
                    *v = v.map(|value| value / per_unit);
                }
                triangles
            })
            .map_err(|e| e.to_string())
    } else if is_glb {
        let frame = super::glb::GltfFrame::new(expected.unit);
        crate::cad::gltf::fabrication_triangles(&bytes)
            .map(|mut triangles| {
                for v in triangles.iter_mut().flatten() {
                    *v = frame.gltf_to_placed(*v);
                }
                triangles
            })
            .map_err(|e| e.to_string())
    } else if is_obj {
        read_obj(&String::from_utf8_lossy(&bytes))
    } else {
        crate::cad::stl::read_triangles(&bytes).map_err(|problem| problem.to_string())
    };
    let triangles = match triangles {
        Ok(triangles) if !triangles.is_empty() => triangles,
        Ok(_) => {
            report.problems.push("the file has no triangles".into());
            return report.finish(reader, Some(0), None);
        }
        Err(problem) => {
            report.problems.push(problem);
            return report.finish(reader, None, None);
        }
    };
    // Back into the part frame, so sizes and hole positions compare
    // directly whatever the placement.
    let triangles: Vec<[[f64; 3]; 3]> = triangles
        .iter()
        .map(|t| t.map(|v| expected.unplace(v)))
        .collect();

    // Watertight and consistently wound: every directed edge once, and
    // its reverse once.
    let mut directed: HashMap<(Key3, Key3), usize> = HashMap::new();
    for t in &triangles {
        for k in 0..3 {
            let (a, b) = (key3(t[k]), key3(t[(k + 1) % 3]));
            *directed.entry((a, b)).or_default() += 1;
        }
    }
    let watertight = directed
        .iter()
        .all(|((a, b), count)| *count == 1 && directed.get(&(*b, *a)) == Some(&1));
    if !watertight {
        report.problems.push(
            "the mesh is not closed: some edge does not join exactly two triangles wound the same way".into(),
        );
    }

    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut volume = 0.0;
    for t in &triangles {
        for v in t {
            for k in 0..3 {
                min[k] = min[k].min(v[k]);
                max[k] = max[k].max(v[k]);
            }
        }
        let [a, b, c] = *t;
        volume += (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]))
            / 6.0;
    }
    let tolerance = expected.tolerance;
    report.compare("width", expected.width, max[0] - min[0], tolerance);
    report.compare("depth", expected.depth, max[1] - min[1], tolerance);
    report.compare("thickness", expected.thickness, max[2] - min[2], tolerance);
    // Quantization may shift both ends equally without changing the span.
    report.compare("x_min", expected.min[0], min[0], tolerance);
    report.compare("y_min", expected.min[1], min[1], tolerance);
    report.compare("z_min", 0.0, min[2], tolerance);
    report.compare(
        "volume",
        expected.volume,
        volume,
        tolerance * expected.perimeter * expected.thickness + expected.volume * 1e-6,
    );

    // Cross-section at half the thickness.
    let h = (min[2] + max[2]) / 2.0;
    let mut neighbours: HashMap<(u64, u64), Vec<(u64, u64)>> = HashMap::new();
    let mut coordinates: HashMap<(u64, u64), Point> = HashMap::new();
    for t in &triangles {
        let mut hits = Vec::with_capacity(2);
        for k in 0..3 {
            let (mut p, mut q) = (t[k], t[(k + 1) % 3]);
            if (p[2] - h) * (q[2] - h) >= 0.0 {
                continue;
            }
            if (q[0], q[1], q[2]) < (p[0], p[1], p[2]) {
                std::mem::swap(&mut p, &mut q);
            }
            let s = (h - p[2]) / (q[2] - p[2]);
            let point = [p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1])];
            hits.push(point);
        }
        if hits.len() == 2 {
            let (a, b) = (
                (hits[0][0].to_bits(), hits[0][1].to_bits()),
                (hits[1][0].to_bits(), hits[1][1].to_bits()),
            );
            if a == b {
                continue;
            }
            coordinates.insert(a, hits[0]);
            coordinates.insert(b, hits[1]);
            neighbours.entry(a).or_default().push(b);
            neighbours.entry(b).or_default().push(a);
        }
    }
    let loops = match walk_loops(&neighbours, &coordinates) {
        Ok(loops) => loops,
        Err(problem) => {
            report.problems.push(problem);
            return report.finish(reader, Some(triangles.len()), Some(watertight));
        }
    };
    compare_rings(&mut report, expected, &loops, &[]);
    report.finish(reader, Some(triangles.len()), Some(watertight))
}

fn walk_loops(
    neighbours: &HashMap<(u64, u64), Vec<(u64, u64)>>,
    coordinates: &HashMap<(u64, u64), Point>,
) -> Result<Vec<Vec<Point>>, String> {
    if neighbours.values().any(|list| list.len() != 2) {
        return Err(
            "the cross-section at half the thickness is not a set of closed loops".to_string(),
        );
    }
    let mut keys: Vec<_> = neighbours.keys().copied().collect();
    keys.sort_unstable();
    let mut visited: HashSet<(u64, u64)> = HashSet::new();
    let mut loops = Vec::new();
    for start in keys {
        if visited.contains(&start) {
            continue;
        }
        let mut ring = Vec::new();
        let (mut previous, mut current) = (start, start);
        loop {
            visited.insert(current);
            ring.push(coordinates[&current]);
            let list = &neighbours[&current];
            let next = if list[0] != previous {
                list[0]
            } else {
                list[1]
            };
            previous = current;
            current = next;
            if current == start {
                break;
            }
            if visited.contains(&current) {
                return Err("the cross-section loops are tangled".to_string());
            }
        }
        loops.push(ring);
    }
    Ok(loops)
}

/// Compare rings (and circles) measured in a file with the part: bodies,
/// holes, each hole's centre and round holes' diameters.
fn compare_rings(
    report: &mut Report,
    expected: &Expected,
    rings: &[Vec<Point>],
    circles: &[(Point, f64)],
) {
    let tolerance = expected.tolerance;
    let areas: Vec<f64> = rings
        .iter()
        .map(|r| geometry::signed_area(r).abs())
        .collect();
    let mut depth = vec![0usize; rings.len()];
    for i in 0..rings.len() {
        for j in 0..rings.len() {
            if i != j && areas[j] > areas[i] && geometry::point_in_ring(rings[i][0], &rings[j]) {
                depth[i] += 1;
            }
        }
    }
    // A hole: a ring at odd depth, or a circle.
    struct Measured {
        center: Point,
        diameter: f64,
    }
    let mut measured: Vec<Measured> = rings
        .iter()
        .zip(&depth)
        .filter(|(_, d)| *d % 2 == 1)
        .map(|(ring, _)| {
            let center = geometry::centroid(ring);
            let radius = ring
                .iter()
                .map(|p| geometry::distance(*p, center))
                .fold(0.0, f64::max);
            Measured {
                center,
                diameter: radius * 2.0,
            }
        })
        .collect();
    measured.extend(circles.iter().map(|(center, radius)| Measured {
        center: *center,
        diameter: radius * 2.0,
    }));
    let bodies = depth.iter().filter(|d| *d % 2 == 0).count();
    report.count("bodies", expected.bodies, bodies);
    report.count("holes", expected.holes.len(), measured.len());
    for hole in &expected.holes {
        let nearest = measured.iter().min_by(|a, b| {
            geometry::distance(a.center, hole.center)
                .total_cmp(&geometry::distance(b.center, hole.center))
        });
        let Some(found) = nearest else {
            report
                .problems
                .push(format!("hole {} was not found", hole.from));
            continue;
        };
        report.compare(
            &format!("hole {} x", hole.from),
            hole.center[0],
            found.center[0],
            tolerance,
        );
        report.compare(
            &format!("hole {} y", hole.from),
            hole.center[1],
            found.center[1],
            tolerance,
        );
        if let Some(diameter) = hole.diameter {
            report.compare(
                &format!("hole {} diameter", hole.from),
                diameter,
                found.diameter,
                tolerance,
            );
        }
    }
}

/// Read a written DXF profile back with the crate's DXF reader and compare
/// it with the part, before placement.
#[must_use]
pub fn check_dxf_file(path: &Path, expected: &Expected) -> Readback {
    let mut report = Report {
        tolerance: expected.tolerance,
        comparisons: Vec::new(),
        problems: Vec::new(),
    };
    let reader = "document_svg DXF reader";
    let document = match std::fs::File::open(path)
        .map_err(crate::Error::from)
        .and_then(|file| crate::cad::dxf::reader::parse_dxf(std::io::BufReader::new(file)))
    {
        Ok(document) => document,
        Err(problem) => {
            report
                .problems
                .push(format!("cannot read the DXF: {problem}"));
            return report.finish(reader, None, None);
        }
    };
    report.count(
        "dxf $INSUNITS",
        usize::from(expected.unit.dxf_code()),
        usize::from(document.ins_units),
    );
    let mut rings = Vec::new();
    let mut circles = Vec::new();
    let mut bounds = Bounds::empty();
    for entity in &document.entities {
        use crate::cad::dxf::types::Entity;
        match entity {
            Entity::LwPolyline {
                vertices,
                is_closed,
                ..
            } => {
                if !is_closed {
                    report.problems.push("an open polyline".to_string());
                }
                let ring: Vec<Point> = vertices.iter().map(|v| [v.x, v.y]).collect();
                for p in &ring {
                    bounds.add(*p);
                }
                rings.push(ring);
            }
            Entity::Circle { center, radius, .. } => {
                bounds.add([center.0 - radius, center.1 - radius]);
                bounds.add([center.0 + radius, center.1 + radius]);
                circles.push(([center.0, center.1], *radius));
            }
            _ => report
                .problems
                .push("an entity other than a polyline or a circle".to_string()),
        }
    }
    let tolerance = expected.tolerance;
    report.compare("width", expected.width, bounds.width(), tolerance);
    report.compare("depth", expected.depth, bounds.height(), tolerance);
    report.compare("x_min", expected.min[0], bounds.min[0], tolerance);
    report.compare("y_min", expected.min[1], bounds.min[1], tolerance);
    compare_rings(&mut report, expected, &rings, &circles);
    report.finish(reader, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_faces_are_fanned_and_negative_indices_resolve() {
        let text = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\nf -4 -3 -2\n";
        let triangles = read_obj(text).unwrap();
        assert_eq!(triangles.len(), 3);
        assert_eq!(triangles[2][2], [1.0, 1.0, 0.0]);
    }
}
