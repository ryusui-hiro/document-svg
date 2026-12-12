//! Input cases: SVG drawings read into curves in the plan's unit, with the
//! reference geometry every output is compared with.

use crate::fabrication::geometry::{self, Point};
use crate::fabrication::{CurveSegment, CurveSubpath, svg_curves};
use crate::sdk::manifest::sha256_hex;

use super::model::{CaseInfo, CaseSpec, ElementInfo, Refusal};
use super::quality::{ring_self_intersects, signed_area_of};

/// Millimetres per plan unit, for the units a plan may use.
pub(crate) fn millimetres_per(unit: &str) -> Option<f64> {
    match unit {
        "mm" => Some(1.0),
        "cm" => Some(10.0),
        "m" => Some(1000.0),
        "in" => Some(25.4),
        _ => None,
    }
}

/// A case read from its SVG.
#[derive(Clone, Debug)]
pub struct LoadedCase {
    pub info: CaseInfo,
    pub bytes: Vec<u8>,
    /// Plan units per user unit.
    pub scale: f64,
    /// The root's map from user units to CSS px, `(sx, sy, tx, ty)`.
    pub root_map: (f64, f64, f64, f64),
    pub elements: Vec<CaseElement>,
}

/// One element of a case, in the plan's unit.
#[derive(Clone, Debug)]
pub struct CaseElement {
    pub name: String,
    pub index: usize,
    /// The subpaths with every coordinate in the plan's unit.
    pub subpaths: Vec<CurveSubpath>,
    /// The reference polyline of each subpath, in the plan's unit.
    pub reference: Vec<Vec<Point>>,
    /// Whether each closed reference ring crosses itself.
    pub reference_crosses: Vec<bool>,
    pub non_finite: u64,
}

impl CaseElement {
    pub(crate) fn closed(&self, subpath: usize) -> bool {
        self.subpaths[subpath].closed
    }
}

/// Reads `bytes` as the case `spec` describes, in plan units of
/// `millimetres_per_unit`, with the reference flattened within
/// `reference_tolerance` plan units.
pub(crate) fn load_case(
    spec: &CaseSpec,
    at: &str,
    bytes: Vec<u8>,
    plan_unit: &str,
    reference_tolerance: f64,
) -> Result<LoadedCase, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let sha256 = sha256_hex(&bytes);
    if let Some(expected) = &spec.sha256
        && !expected.eq_ignore_ascii_case(&sha256)
    {
        refusals.push(Refusal::new(
            "stale_case",
            format!("{at}.sha256"),
            format!(
                "case {:?} was written for SVG revision {expected}, but the file is {sha256}; review the case and pin the new revision",
                spec.id
            ),
        ));
        return Err(refusals);
    }
    let curves = match svg_curves(&bytes) {
        Ok(curves) => curves,
        Err(problem) => {
            return Err(vec![Refusal::new(
                "unreadable_case",
                at.to_string(),
                format!("case {:?}: {problem}", spec.id),
            )]);
        }
    };
    let mm_per_plan_unit = millimetres_per(plan_unit).unwrap_or(1.0);
    let declared = curves
        .declared_millimetres_per_unit
        .map(|mm| mm / mm_per_plan_unit);
    let specified = match &spec.scale {
        Some(scale) if scale.unit != plan_unit => {
            refusals.push(Refusal::new(
                "unit_mismatch",
                format!("{at}.scale.unit"),
                format!(
                    "the scale is in {:?} per user unit, but the plan is in {plan_unit:?}; lengths are not converted",
                    scale.unit
                ),
            ));
            None
        }
        Some(scale) if !(scale.value.is_finite() && scale.value > 0.0) => {
            refusals.push(Refusal::new(
                "invalid_plan",
                format!("{at}.scale.value"),
                "the scale must be a positive number",
            ));
            None
        }
        Some(scale) => Some(scale.value),
        None => None,
    };
    let (scale, scale_status) = match (declared, specified) {
        (Some(declared), Some(specified))
            if (declared - specified).abs() > 1e-9 * declared.abs().max(specified.abs()) =>
        {
            refusals.push(Refusal::new(
                "unit_mismatch",
                format!("{at}.scale"),
                format!(
                    "the drawing declares {declared} {plan_unit} per user unit ({}), the plan specifies {specified}",
                    curves.unit_evidence
                ),
            ));
            (declared, "declared")
        }
        (Some(declared), _) => (declared, "declared"),
        (None, Some(specified)) => (specified, "specified"),
        (None, None) => {
            refusals.push(Refusal::new(
                "unit_undeclared",
                format!("{at}.scale"),
                format!(
                    "case {:?} has no physical size ({}); give scale in {plan_unit} per user unit",
                    spec.id, curves.unit_evidence
                ),
            ));
            (1.0, "required")
        }
    };
    let mut elements = Vec::new();
    let mut non_finite_input = 0u64;
    let name_of = |id: &Option<String>, index: usize| {
        id.clone()
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("#{index}"))
    };
    let wanted = spec.elements.clone();
    if let Some(wanted) = &wanted {
        for (k, name) in wanted.iter().enumerate() {
            if !curves
                .paths
                .iter()
                .any(|path| name_of(&path.element_id, path.index) == *name)
            {
                refusals.push(Refusal::new(
                    "unknown_element",
                    format!("{at}.elements[{k}]"),
                    format!(
                        "case {:?} has no path {name:?} (elements without an id are named #N in document order)",
                        spec.id
                    ),
                ));
            }
        }
    }
    for path in &curves.paths {
        let name = name_of(&path.element_id, path.index);
        if wanted
            .as_ref()
            .is_some_and(|wanted| !wanted.contains(&name))
        {
            continue;
        }
        let mut non_finite = 0u64;
        let subpaths: Vec<CurveSubpath> = path
            .subpaths
            .iter()
            .map(|subpath| {
                let mut map = |p: Point| -> Point {
                    let q = [p[0] * scale, p[1] * scale];
                    non_finite += q.iter().filter(|v| !v.is_finite()).count() as u64;
                    q
                };
                CurveSubpath {
                    start: map(subpath.start),
                    closed: subpath.closed,
                    segments: subpath
                        .segments
                        .iter()
                        .map(|segment| match *segment {
                            CurveSegment::Line(p) => CurveSegment::Line(map(p)),
                            CurveSegment::Quad(c, p) => CurveSegment::Quad(map(c), map(p)),
                            CurveSegment::Cubic(a, b, p) => {
                                CurveSegment::Cubic(map(a), map(b), map(p))
                            }
                        })
                        .collect(),
                }
            })
            .collect();
        non_finite_input += non_finite;
        let reference: Vec<Vec<Point>> = subpaths
            .iter()
            .map(|subpath| reference_polyline(subpath, reference_tolerance))
            .collect();
        let reference_crosses = subpaths
            .iter()
            .zip(&reference)
            .map(|(subpath, ring)| {
                subpath.closed && non_finite == 0 && ring_self_intersects(ring).unwrap_or(false)
            })
            .collect();
        elements.push(CaseElement {
            name,
            index: path.index,
            subpaths,
            reference,
            reference_crosses,
            non_finite,
        });
    }
    if elements.is_empty() && refusals.is_empty() {
        refusals.push(Refusal::new(
            "invalid_plan",
            at.to_string(),
            format!("case {:?} has no path to evaluate", spec.id),
        ));
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let info = CaseInfo {
        id: spec.id.clone(),
        purpose: spec.purpose.clone(),
        source: spec.svg.clone().unwrap_or_else(|| "inline".into()),
        sha256,
        scale,
        scale_status: scale_status.into(),
        unit_evidence: curves.unit_evidence.clone(),
        elements: elements.iter().map(element_info).collect(),
        non_finite_input,
    };
    Ok(LoadedCase {
        info,
        bytes,
        scale,
        root_map: curves.root_map,
        elements,
    })
}

fn element_info(element: &CaseElement) -> ElementInfo {
    let (mut lines, mut curves) = (0, 0);
    let mut digest = Vec::new();
    for subpath in &element.subpaths {
        digest.push(if subpath.closed { b'Z' } else { b'M' });
        push_point(&mut digest, subpath.start);
        for segment in &subpath.segments {
            match *segment {
                CurveSegment::Line(p) => {
                    lines += 1;
                    digest.push(b'L');
                    push_point(&mut digest, p);
                }
                CurveSegment::Quad(c, p) => {
                    curves += 1;
                    digest.push(b'Q');
                    push_point(&mut digest, c);
                    push_point(&mut digest, p);
                }
                CurveSegment::Cubic(a, b, p) => {
                    curves += 1;
                    digest.push(b'C');
                    push_point(&mut digest, a);
                    push_point(&mut digest, b);
                    push_point(&mut digest, p);
                }
            }
        }
    }
    let mut length = 0.0;
    let mut area = 0.0;
    let mut crossing = false;
    for (k, polyline) in element.reference.iter().enumerate() {
        length += polyline_length(polyline, element.closed(k));
        if element.closed(k) {
            area += signed_area_of(polyline).abs();
            crossing |= element.reference_crosses[k];
        }
    }
    ElementInfo {
        element: element.name.clone(),
        index: element.index,
        subpaths: element.subpaths.len(),
        closed_subpaths: element.subpaths.iter().filter(|s| s.closed).count(),
        line_segments: lines,
        curve_segments: curves,
        geometry_sha256: sha256_hex(&digest),
        reference_points: element.reference.iter().map(Vec::len).sum(),
        reference_length: length,
        reference_area: area,
        reference_self_intersections: crossing,
    }
}

pub(crate) fn push_point(out: &mut Vec<u8>, p: Point) {
    out.extend_from_slice(&p[0].to_bits().to_le_bytes());
    out.extend_from_slice(&p[1].to_bits().to_le_bytes());
}

/// The length of a polyline, with its closing segment when `closed`.
pub(crate) fn polyline_length(points: &[Point], closed: bool) -> f64 {
    let mut length: f64 = points
        .windows(2)
        .map(|pair| geometry::distance(pair[0], pair[1]))
        .sum();
    if closed && points.len() > 2 {
        length += geometry::distance(points[points.len() - 1], points[0]);
    }
    length
}

/// The reference polyline of a subpath: every Bézier split in halves (de
/// Casteljau) until its control points lie within `tolerance` of the chord,
/// which keeps the curve itself within `tolerance` of the chords (the
/// convex hull property). This is deliberately not the code of any kernel
/// it judges. A closed subpath's polyline does not repeat its first point.
pub(crate) fn reference_polyline(subpath: &CurveSubpath, tolerance: f64) -> Vec<Point> {
    let mut out = vec![subpath.start];
    let mut current = subpath.start;
    for segment in &subpath.segments {
        match *segment {
            CurveSegment::Line(p) => {
                out.push(p);
                current = p;
            }
            CurveSegment::Quad(c, p) => {
                // The exact cubic of the quadratic.
                let a = [
                    current[0] + 2.0 / 3.0 * (c[0] - current[0]),
                    current[1] + 2.0 / 3.0 * (c[1] - current[1]),
                ];
                let b = [
                    p[0] + 2.0 / 3.0 * (c[0] - p[0]),
                    p[1] + 2.0 / 3.0 * (c[1] - p[1]),
                ];
                subdivide([current, a, b, p], tolerance, 0, &mut out);
                current = p;
            }
            CurveSegment::Cubic(a, b, p) => {
                subdivide([current, a, b, p], tolerance, 0, &mut out);
                current = p;
            }
        }
    }
    if subpath.closed && out.len() > 1 && out[out.len() - 1] == out[0] {
        out.pop();
    }
    out
}

const MAX_DEPTH: u32 = 24;

fn subdivide(curve: [Point; 4], tolerance: f64, depth: u32, out: &mut Vec<Point>) {
    let [p0, p1, p2, p3] = curve;
    let flat = geometry::point_segment_distance(p1, p0, p3)
        .max(geometry::point_segment_distance(p2, p0, p3));
    if flat.is_nan() || flat <= tolerance || depth >= MAX_DEPTH {
        out.push(p3);
        return;
    }
    let mid = |a: Point, b: Point| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let (a, b, c) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
    let (d, e) = (mid(a, b), mid(b, c));
    let m = mid(d, e);
    subdivide([p0, a, d, m], tolerance, depth + 1, out);
    subdivide([m, e, c, p3], tolerance, depth + 1, out);
}
