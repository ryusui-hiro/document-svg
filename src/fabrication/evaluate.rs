//! Replay the operations of a fabrication document on its outline: scale
//! and place the contours in the part frame, check them, nest them into
//! material and holes, and cut the requested holes. The source file is not
//! read.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::geometry::{self, Bounds, Point};
use super::{
    Check, Contour, FabricationDocument, HoleSummary, ModelSummary, Num, Operation, ScaleRule,
    ScaleStatus, Severity, SourceRef, Unit,
};

/// A contour or hole in the part frame: its id, points, and its circle
/// (centre and radius) when it is round.
type Ring = (String, Vec<Point>, Option<(Point, f64)>);

/// Most findings of one kind listed; the rest are counted.
const MAX_FINDINGS: usize = 10;

/// One piece of material: an outer ring (counter-clockwise) and its holes
/// (clockwise), in the part frame before placement.
#[derive(Clone, Debug)]
pub struct Region {
    pub outer: Vec<Point>,
    pub outer_from: String,
    pub holes: Vec<Vec<Point>>,
    pub hole_from: Vec<String>,
}

/// A hole of the part.
#[derive(Clone, Debug)]
pub struct HoleFeature {
    /// The contour or hole operation it comes from.
    pub from: String,
    pub center: Point,
    /// Set for round holes.
    pub diameter: Option<f64>,
}

/// The part the operations describe.
#[derive(Clone, Debug)]
pub struct Model {
    pub unit: Unit,
    pub scale: f64,
    pub thickness: f64,
    pub tolerance: f64,
    pub regions: Vec<Region>,
    pub holes: Vec<HoleFeature>,
    pub bounds: Bounds,
    pub rotate_deg: f64,
    pub translate: [f64; 3],
}

impl Model {
    #[must_use]
    pub fn area(&self) -> f64 {
        self.regions
            .iter()
            .map(|region| {
                geometry::signed_area(&region.outer).abs()
                    - region
                        .holes
                        .iter()
                        .map(|hole| geometry::signed_area(hole).abs())
                        .sum::<f64>()
            })
            .sum()
    }

    /// A point of the part frame where the placement puts it.
    #[must_use]
    pub fn place(&self, p: [f64; 3]) -> [f64; 3] {
        let (sin, cos) = self.rotate_deg.to_radians().sin_cos();
        [
            p[0] * cos - p[1] * sin + self.translate[0],
            p[0] * sin + p[1] * cos + self.translate[1],
            p[2] + self.translate[2],
        ]
    }

    /// A placed point back in the part frame.
    #[must_use]
    pub fn unplace(&self, p: [f64; 3]) -> [f64; 3] {
        let (sin, cos) = self.rotate_deg.to_radians().sin_cos();
        let (x, y) = (p[0] - self.translate[0], p[1] - self.translate[1]);
        [
            x * cos + y * sin,
            -x * sin + y * cos,
            p[2] - self.translate[2],
        ]
    }

    #[must_use]
    pub fn summary(&self) -> ModelSummary {
        let area = self.area();
        ModelSummary {
            unit: self.unit,
            scale: self.scale,
            min: self.bounds.min,
            max: self.bounds.max,
            width: self.bounds.width(),
            depth: self.bounds.height(),
            thickness: self.thickness,
            area,
            volume: area * self.thickness,
            bodies: self.regions.len(),
            holes: self
                .holes
                .iter()
                .map(|hole| HoleSummary {
                    from: hole.from.clone(),
                    center: hole.center,
                    diameter: hole.diameter,
                })
                .collect(),
            rotate_deg: self.rotate_deg,
            translate: self.translate,
        }
    }
}

/// The model, if the checks allow one, and every finding.
#[derive(Clone, Debug)]
pub struct Evaluation {
    pub model: Option<Model>,
    pub checks: Vec<Check>,
}

/// A source reference in words, for messages.
pub(super) fn describe_source(source: &SourceRef) -> String {
    let mut text = match source.kind.as_str() {
        "svg-path" => format!("SVG path #{}", source.index),
        "svg-element" => format!("SVG <{}>", source.entity.as_deref().unwrap_or("element")),
        "dxf-entity" => format!(
            "DXF {} #{}",
            source.entity.as_deref().unwrap_or("entity"),
            source.index
        ),
        "dxf-chain" => format!("DXF entities {:?} joined end to end", source.entities),
        other => other.to_string(),
    };
    if let Some(id) = &source.element_id {
        text.push_str(&format!(" id=\"{id}\""));
    }
    if let Some(subpath) = source.subpath.filter(|s| *s > 0) {
        text.push_str(&format!(" subpath {subpath}"));
    }
    if let Some(layer) = &source.layer {
        text.push_str(&format!(" on layer {layer:?}"));
    }
    text
}

struct Resolver<'a> {
    parameters: &'a BTreeMap<String, f64>,
    checks: Vec<Check>,
}

impl Resolver<'_> {
    fn get(&mut self, value: &Num, what: &str, subject: &str) -> Option<f64> {
        match value.resolve(self.parameters) {
            Ok(number) if number.is_finite() => Some(number),
            Ok(_) => {
                self.checks.push(
                    Check::error(
                        "invalid-parameter",
                        format!("{what} is not a finite number"),
                    )
                    .about(subject),
                );
                None
            }
            Err(problem) => {
                self.checks.push(
                    Check::error("unknown-parameter", format!("{what}: {problem}")).about(subject),
                );
                None
            }
        }
    }
}

/// Replay the operations and check the result.
#[must_use]
pub fn evaluate(document: &FabricationDocument) -> Evaluation {
    let frame = &document.frame;
    let tolerance = frame.tolerance;
    let min_feature = frame.min_feature;
    let mut resolver = Resolver {
        parameters: &document.parameters,
        checks: Vec::new(),
    };

    for item in &document.outline.ignored {
        let place = describe_source(&item.source);
        if item.accepted {
            resolver.checks.push(Check::new(
                "ignored",
                Severity::Info,
                format!("{place}: {}", item.reason),
            ));
        } else {
            resolver.checks.push(Check::error(
                "unsupported-geometry",
                format!(
                    "{place}: {}; or leave such geometry out explicitly (--skip-unusable)",
                    item.reason
                ),
            ));
        }
    }

    // The operations: one profile, one extrusion, holes and a placement.
    let mut ids = HashSet::new();
    let mut profiles = Vec::new();
    let mut extrudes = Vec::new();
    let mut holes = Vec::new();
    let mut placements = Vec::new();
    for operation in &document.operations {
        if !ids.insert(operation.id().to_string()) {
            resolver.checks.push(
                Check::error("duplicate-operation-id", "two operations share this id")
                    .about(operation.id()),
            );
        }
        match operation {
            Operation::Profile(op) => profiles.push(op),
            Operation::Extrude(op) => extrudes.push(op),
            Operation::Hole(op) => holes.push(op),
            Operation::Placement(op) => placements.push(op),
        }
    }
    let one = |count: usize, what: &str, checks: &mut Vec<Check>| {
        if count != 1 {
            checks.push(Check::error(
                "unsupported-operation",
                format!("a plan has exactly one {what} operation in this version; it has {count}"),
            ));
        }
    };
    one(profiles.len(), "profile", &mut resolver.checks);
    one(extrudes.len(), "extrude", &mut resolver.checks);
    if placements.len() > 1 {
        resolver.checks.push(Check::error(
            "unsupported-operation",
            "a plan has at most one placement operation in this version",
        ));
    }
    let (Some(profile), Some(extrude)) = (profiles.first(), extrudes.first()) else {
        return Evaluation {
            model: None,
            checks: resolver.checks,
        };
    };
    if extrude.profile != profile.id {
        resolver.checks.push(
            Check::error(
                "unknown-reference",
                format!(
                    "extrude names profile {:?}, which is not an operation",
                    extrude.profile
                ),
            )
            .about(&extrude.id),
        );
    }
    for hole in &holes {
        if hole.target != extrude.id {
            resolver.checks.push(
                Check::error(
                    "unknown-reference",
                    format!(
                        "hole targets {:?}, not the extrusion {:?}",
                        hole.target, extrude.id
                    ),
                )
                .about(&hole.id),
            );
        }
    }
    for placement in &placements {
        if placement.target != extrude.id {
            resolver.checks.push(
                Check::error(
                    "unknown-reference",
                    format!(
                        "placement targets {:?}, not the extrusion {:?}",
                        placement.target, extrude.id
                    ),
                )
                .about(&placement.id),
            );
        }
    }

    let thickness = resolver.get(&extrude.distance, "the extrusion distance", &extrude.id);
    if let Some(t) = thickness {
        if t <= 0.0 {
            resolver.checks.push(
                Check::error("invalid-parameter", "the thickness must be more than 0")
                    .about(&extrude.id),
            );
        } else if t < min_feature {
            resolver.checks.push(
                Check::new(
                    "thin-plate",
                    Severity::Warning,
                    format!(
                        "the plate is {t} {} thick, less than the minimum feature {min_feature}",
                        frame.unit.name()
                    ),
                )
                .about(&extrude.id),
            );
        }
    }

    // The contours of the profile.
    let by_id: HashMap<&str, &Contour> = document
        .outline
        .contours
        .iter()
        .map(|contour| (contour.id.as_str(), contour))
        .collect();
    let mut selected: Vec<&Contour> = Vec::new();
    for id in &profile.contours {
        match by_id.get(id.as_str()) {
            Some(contour) => selected.push(contour),
            None => resolver.checks.push(
                Check::error(
                    "unknown-contour",
                    format!("the outline has no contour {id:?}"),
                )
                .about(&profile.id),
            ),
        }
    }
    if selected.is_empty() {
        resolver.checks.push(
            Check::error(
                "empty-profile",
                "the profile has no contours: nothing to make",
            )
            .about(&profile.id),
        );
    }
    for contour in &selected {
        if !contour.closed {
            let ends = (contour.points.first(), contour.points.last());
            let gap = match ends {
                (Some(a), Some(b)) => geometry::distance(*a, *b),
                _ => 0.0,
            };
            resolver.checks.push(
                Check::error(
                    "open-contour",
                    format!(
                        "{} is open: its ends are {} source units apart, more than the tolerance; close it in the drawing or leave it out (--skip-unusable)",
                        describe_source(&contour.source),
                        round(gap)
                    ),
                )
                .about(&contour.id),
            );
        } else if let Some(gap) = contour.gap_closed {
            resolver.checks.push(
                Check::new(
                    "gap-closed",
                    Severity::Repaired,
                    format!(
                        "{} was not closed; its ends were {} source units apart, within the tolerance, and were joined",
                        describe_source(&contour.source),
                        round(gap)
                    ),
                )
                .about(&contour.id),
            );
        }
    }

    // Scale.
    let source_bounds = Bounds::of(selected.iter().map(|c| c.points.as_slice()));
    let scale = match &frame.scale {
        ScaleRule::Factor { factor } => {
            if frame.scale_status == ScaleStatus::Required
                && factor.resolve(&document.parameters).is_err()
            {
                resolver.checks.push(Check::error(
                    "scale-required",
                    format!(
                        "the physical size is unknown ({}): give a scale (--scale) or a width (--width), or with an SVG drawn at screen size --assume-css-units",
                        document.source.unit_evidence
                    ),
                ));
                None
            } else {
                resolver.get(factor, "the scale", "frame")
            }
        }
        ScaleRule::FitWidth { width } => resolver.get(width, "the width", "frame").and_then(|w| {
            if source_bounds.is_valid() && source_bounds.width() > 0.0 {
                Some(w / source_bounds.width())
            } else {
                resolver.checks.push(Check::error(
                    "empty-profile",
                    "the profile has no width to fit",
                ));
                None
            }
        }),
    };
    if let Some(s) = scale
        && (s <= 0.0 || !s.is_finite())
    {
        resolver.checks.push(Check::error(
            "invalid-parameter",
            "the scale and the width must be more than 0",
        ));
    }
    if frame.scale_status == ScaleStatus::Estimated {
        resolver.checks.push(Check::new(
            "scale-estimated",
            Severity::Warning,
            format!(
                "the size is an estimate, not a measurement: {}",
                frame.scale_basis
            ),
        ));
    }
    if let Some(s) = scale
        && document.outline.flatten_tolerance * s > tolerance * 1.000_001
    {
        resolver.checks.push(Check::new(
            "coarse-outline",
            Severity::Warning,
            format!(
                "curves were flattened for a smaller part: chords may stray {} {} from them, more than the tolerance; extract the outline again for this size",
                round(document.outline.flatten_tolerance * s),
                frame.unit.name()
            ),
        ));
    }
    let mut checks = resolver.checks;
    let blocked = |checks: &[Check]| checks.iter().any(|c| c.severity == Severity::Error);
    let (Some(scale), Some(thickness)) = (scale, thickness) else {
        return Evaluation {
            model: None,
            checks,
        };
    };
    if blocked(&checks) {
        return Evaluation {
            model: None,
            checks,
        };
    }

    // Into the part frame.
    let to_part = |p: &[f64; 2]| -> Point {
        [
            p[0] * scale,
            if frame.flip_y { -p[1] } else { p[1] } * scale,
        ]
    };
    let mut rings: Vec<Ring> = Vec::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    let epsilon = tolerance * 1e-3;
    let mut removed_vertices = 0usize;
    for contour in &selected {
        let mut points: Vec<Point> = contour.points.iter().map(to_part).collect();
        let before = points.len();
        points.dedup_by(|b, a| geometry::distance(*a, *b) <= epsilon);
        while points.len() > 1 && geometry::distance(points[0], points[points.len() - 1]) <= epsilon
        {
            points.pop();
        }
        removed_vertices += before - points.len();
        if points.len() < 3 || collinear(&points, epsilon) {
            checks.push(
                Check::new(
                    "degenerate-contour",
                    Severity::Warning,
                    format!(
                        "{} encloses no area and was left out",
                        describe_source(&contour.source)
                    ),
                )
                .about(&contour.id),
            );
            continue;
        }
        let circle = contour
            .circle
            .as_ref()
            .map(|circle| (to_part(&circle.center), circle.radius * scale));
        // A circle is cut as a circle at this part's tolerance, not as the
        // chords it was flattened to for a possibly different size.
        if let Some((center, radius)) = circle {
            points = geometry::circle_ring(center, radius, tolerance);
        }
        labels.insert(
            contour.id.clone(),
            format!("{} ({})", contour.id, describe_source(&contour.source)),
        );
        rings.push((contour.id.clone(), points, circle));
    }
    if removed_vertices > 0 {
        checks.push(Check::new(
            "duplicate-vertex",
            Severity::Repaired,
            format!("{removed_vertices} repeated vertices were merged"),
        ));
    }

    // Origin.
    let bounds = Bounds::of(rings.iter().map(|r| r.1.as_slice()));
    if !bounds.is_valid() {
        checks.push(Check::error("empty-profile", "nothing encloses any area"));
        return Evaluation {
            model: None,
            checks,
        };
    }
    let shift = match frame.origin {
        super::Origin::BboxMin => bounds.min,
        super::Origin::BboxCenter => [
            (bounds.min[0] + bounds.max[0]) / 2.0,
            (bounds.min[1] + bounds.max[1]) / 2.0,
        ],
        super::Origin::Source => [0.0, 0.0],
    };
    for (_, points, circle) in &mut rings {
        for p in points.iter_mut() {
            p[0] -= shift[0];
            p[1] -= shift[1];
        }
        if let Some((center, _)) = circle {
            center[0] -= shift[0];
            center[1] -= shift[1];
        }
    }
    let bounds = Bounds::of(rings.iter().map(|r| r.1.as_slice()));

    // Duplicate contours: the same ring drawn twice.
    let mut duplicate = vec![false; rings.len()];
    let signature: Vec<(f64, Point, Bounds)> = rings
        .iter()
        .map(|(_, points, _)| {
            (
                geometry::signed_area(points).abs(),
                geometry::centroid(points),
                Bounds::of([points.as_slice()]),
            )
        })
        .collect();
    let mut order: Vec<usize> = (0..rings.len()).collect();
    order.sort_by(|a, b| signature[*a].0.total_cmp(&signature[*b].0));
    for (k, &i) in order.iter().enumerate() {
        if duplicate[i] {
            continue;
        }
        for &j in &order[k + 1..] {
            let slack = tolerance * geometry::perimeter(&rings[i].1).max(1.0);
            if signature[j].0 - signature[i].0 > slack {
                break;
            }
            let (a, b) = (&signature[i], &signature[j]);
            if !duplicate[j]
                && geometry::distance(a.1, b.1) <= tolerance
                && geometry::distance(a.2.min, b.2.min) <= tolerance
                && geometry::distance(a.2.max, b.2.max) <= tolerance
            {
                let (keep, drop) = if i < j { (i, j) } else { (j, i) };
                duplicate[drop] = true;
                checks.push(
                    Check::new(
                        "duplicate-contour",
                        Severity::Repaired,
                        format!(
                            "{} repeats {} and was used once",
                            rings[drop].0, rings[keep].0
                        ),
                    )
                    .about(&rings[drop].0),
                );
            }
        }
    }
    let mut kept = Vec::new();
    for (index, ring) in rings.into_iter().enumerate() {
        if !duplicate[index] {
            kept.push(ring);
        }
    }
    let mut rings = kept;

    let total: usize = rings.iter().map(|r| r.1.len()).sum();
    if total > super::MAX_PROFILE_VERTICES {
        checks.push(Check::error(
            "too-complex",
            format!(
                "the profile has {total} vertices; the most handled is {}: raise the tolerance",
                super::MAX_PROFILE_VERTICES
            ),
        ));
        return Evaluation {
            model: None,
            checks,
        };
    }

    // Self-intersections and contours that cross or touch.
    crossings(
        &rings
            .iter()
            .map(|r| (r.0.as_str(), label(&labels, &r.0), r.1.as_slice()))
            .collect::<Vec<_>>(),
        &mut checks,
    );
    if blocked(&checks) {
        return Evaluation {
            model: None,
            checks,
        };
    }

    // Nesting: even depth is material, odd depth is a hole.
    let areas: Vec<f64> = rings
        .iter()
        .map(|r| geometry::signed_area(&r.1).abs())
        .collect();
    let mut parent: Vec<Option<usize>> = vec![None; rings.len()];
    let mut depth = vec![0usize; rings.len()];
    for i in 0..rings.len() {
        let probe = rings[i].1[0];
        for j in 0..rings.len() {
            if i != j && areas[j] > areas[i] && geometry::point_in_ring(probe, &rings[j].1) {
                depth[i] += 1;
                if parent[i].is_none_or(|p| areas[j] < areas[p]) {
                    parent[i] = Some(j);
                }
            }
        }
    }
    let mut regions: Vec<Region> = Vec::new();
    let mut region_of: HashMap<usize, usize> = HashMap::new();
    for i in 0..rings.len() {
        if depth[i] % 2 == 0 {
            let mut outer = rings[i].1.clone();
            if geometry::signed_area(&outer) < 0.0 {
                outer.reverse();
            }
            region_of.insert(i, regions.len());
            regions.push(Region {
                outer,
                outer_from: rings[i].0.clone(),
                holes: Vec::new(),
                hole_from: Vec::new(),
            });
        }
    }
    let mut features = Vec::new();
    for i in 0..rings.len() {
        if depth[i] % 2 == 1 {
            let Some(region) = parent[i].and_then(|p| region_of.get(&p)) else {
                continue;
            };
            let mut hole = rings[i].1.clone();
            if geometry::signed_area(&hole) > 0.0 {
                hole.reverse();
            }
            features.push(match rings[i].2 {
                Some((center, radius)) => HoleFeature {
                    from: rings[i].0.clone(),
                    center,
                    diameter: Some(radius * 2.0),
                },
                None => HoleFeature {
                    from: rings[i].0.clone(),
                    center: geometry::centroid(&hole),
                    diameter: None,
                },
            });
            regions[*region].holes.push(hole);
            regions[*region].hole_from.push(rings[i].0.clone());
        }
    }

    // Hole operations.
    let mut resolver = Resolver {
        parameters: &document.parameters,
        checks: Vec::new(),
    };
    let mut cut = Vec::new();
    for hole in &holes {
        let x = resolver.get(&hole.center[0], "the hole's x", &hole.id);
        let y = resolver.get(&hole.center[1], "the hole's y", &hole.id);
        let diameter = resolver.get(&hole.diameter, "the hole's diameter", &hole.id);
        let (Some(x), Some(y), Some(diameter)) = (x, y, diameter) else {
            continue;
        };
        let center = [x, y];
        if diameter <= 0.0 {
            resolver.checks.push(
                Check::error(
                    "invalid-parameter",
                    "the hole's diameter must be more than 0",
                )
                .about(&hole.id),
            );
            continue;
        }
        if diameter < min_feature {
            resolver.checks.push(
                Check::error(
                    "feature-too-small",
                    format!(
                        "a {diameter} {} hole is smaller than the minimum feature {min_feature}",
                        frame.unit.name()
                    ),
                )
                .about(&hole.id)
                .at(center),
            );
            continue;
        }
        let inside = regions.iter().position(|region| {
            geometry::point_in_ring(center, &region.outer)
                && !region
                    .holes
                    .iter()
                    .any(|h| geometry::point_in_ring(center, h))
        });
        let Some(region) = inside else {
            resolver.checks.push(
                Check::error(
                    "hole-outside-material",
                    format!(
                        "the hole's centre ({}, {}) is not on the material",
                        round(x),
                        round(y)
                    ),
                )
                .about(&hole.id)
                .at(center),
            );
            continue;
        };
        let radius = diameter / 2.0;
        let swallowed = rings.iter().find(|(_, points, _)| {
            points
                .iter()
                .all(|p| geometry::distance(*p, center) < radius)
        });
        if let Some((id, _, _)) = swallowed {
            resolver.checks.push(
                Check::error(
                    "hole-overlaps",
                    format!("the hole contains all of contour {id}"),
                )
                .about(&hole.id)
                .at(center),
            );
            continue;
        }
        let mut ring = geometry::circle_ring(center, radius, tolerance);
        ring.reverse();
        cut.push((hole.id.clone(), region, ring, center, diameter));
    }
    checks.extend(resolver.checks);
    // Holes against the contours and each other.
    {
        let mut all: Vec<(&str, String, &[Point])> = rings
            .iter()
            .map(|r| (r.0.as_str(), label(&labels, &r.0), r.1.as_slice()))
            .collect();
        for (id, _, ring, _, _) in &cut {
            all.push((id.as_str(), format!("hole {id}"), ring.as_slice()));
        }
        crossings(&all, &mut checks);
    }
    if blocked(&checks) {
        return Evaluation {
            model: None,
            checks,
        };
    }
    for (id, region, ring, center, diameter) in cut {
        regions[region].holes.push(ring.clone());
        regions[region].hole_from.push(id.clone());
        labels.insert(id.clone(), format!("hole {id}"));
        rings.push((id.clone(), ring, Some((center, diameter / 2.0))));
        features.push(HoleFeature {
            from: id,
            center,
            diameter: Some(diameter),
        });
    }

    // Walls, gaps and holes narrower than the minimum feature.
    if min_feature > 0.0 {
        thinness(
            &rings
                .iter()
                .map(|r| (r.0.as_str(), label(&labels, &r.0), r.1.as_slice()))
                .collect::<Vec<_>>(),
            min_feature,
            frame.unit,
            &mut checks,
        );
    }

    // Placement.
    let mut resolver = Resolver {
        parameters: &document.parameters,
        checks: Vec::new(),
    };
    let (mut rotate_deg, mut translate) = (0.0, [0.0; 3]);
    if let Some(placement) = placements.first() {
        rotate_deg = resolver
            .get(&placement.rotate_deg, "the rotation", &placement.id)
            .unwrap_or(0.0);
        for (k, value) in placement.translate.iter().enumerate() {
            translate[k] = resolver
                .get(value, "the translation", &placement.id)
                .unwrap_or(0.0);
        }
    }
    checks.extend(resolver.checks);
    if blocked(&checks) {
        return Evaluation {
            model: None,
            checks,
        };
    }
    Evaluation {
        model: Some(Model {
            unit: frame.unit,
            scale,
            thickness,
            tolerance,
            regions,
            holes: features,
            bounds,
            rotate_deg,
            translate,
        }),
        checks,
    }
}

fn round(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

fn label(labels: &HashMap<String, String>, id: &str) -> String {
    labels.get(id).cloned().unwrap_or_else(|| id.to_string())
}

/// Whether every point lies within `epsilon` of one line: a ring that
/// encloses nothing. A figure eight, whose signed area may be zero, is not
/// collinear and is caught as a self-intersection instead.
fn collinear(points: &[Point], epsilon: f64) -> bool {
    let a = points[0];
    let Some(b) = points
        .iter()
        .copied()
        .max_by(|p, q| geometry::distance(a, *p).total_cmp(&geometry::distance(a, *q)))
    else {
        return true;
    };
    if geometry::distance(a, b) <= epsilon {
        return true;
    }
    points
        .iter()
        .all(|p| geometry::point_segment_distance(*p, a, b) <= epsilon)
}

/// Report rings that cross themselves, and rings that cross or touch
/// each other.
fn crossings(rings: &[(&str, String, &[Point])], checks: &mut Vec<Check>) {
    let slices: Vec<&[Point]> = rings.iter().map(|r| r.2).collect();
    let edges = geometry::edges(&slices);
    let mut found: Vec<(usize, usize, Point)> = Vec::new();
    let complete = geometry::near_pairs(&edges, 0.0, |i, j| {
        let (p, q) = (&edges[i], &edges[j]);
        if p.ring == q.ring {
            let n = slices[p.ring].len();
            let adjacent = (p.index + 1) % n == q.index || (q.index + 1) % n == p.index;
            if adjacent {
                // Neighbours share a vertex; they cross only if they fold
                // back over each other.
                let shared = if (p.index + 1) % n == q.index {
                    p.b
                } else {
                    p.a
                };
                let (u, v) = if (p.index + 1) % n == q.index {
                    (p.a, q.b)
                } else {
                    (q.a, p.b)
                };
                let cross = (u[0] - shared[0]) * (v[1] - shared[1])
                    - (u[1] - shared[1]) * (v[0] - shared[0]);
                let dot = (u[0] - shared[0]) * (v[0] - shared[0])
                    + (u[1] - shared[1]) * (v[1] - shared[1]);
                if cross == 0.0 && dot > 0.0 {
                    found.push((i, j, shared));
                }
                return;
            }
        }
        if geometry::segments_intersect(p.a, p.b, q.a, q.b) {
            let at = geometry::intersection_point(p.a, p.b, q.a, q.b).unwrap_or(p.a);
            found.push((i, j, at));
        }
    });
    if !complete {
        checks.push(Check::error(
            "too-complex",
            "the outline is too dense to check for crossings: raise the tolerance",
        ));
    }
    let mut self_count = 0;
    let mut cross_count = 0;
    let mut reported: HashSet<(usize, usize)> = HashSet::new();
    for (i, j, at) in found {
        let (p, q) = (&edges[i], &edges[j]);
        if p.ring == q.ring {
            self_count += 1;
            if self_count <= MAX_FINDINGS {
                checks.push(
                    Check::error(
                        "self-intersection",
                        format!(
                            "{} crosses or touches itself; a solid cannot be made from it",
                            rings[p.ring].1
                        ),
                    )
                    .about(rings[p.ring].0)
                    .at(at),
                );
            }
        } else {
            let pair = (p.ring.min(q.ring), p.ring.max(q.ring));
            if !reported.insert(pair) {
                continue;
            }
            cross_count += 1;
            if cross_count <= MAX_FINDINGS {
                checks.push(
                    Check::error(
                        "contours-cross",
                        format!(
                            "{} and {} cross or touch; contours must nest without meeting",
                            rings[pair.0].1, rings[pair.1].1
                        ),
                    )
                    .about(rings[pair.1].0)
                    .at(at),
                );
            }
        }
    }
    for (count, code) in [
        (self_count, "self-intersection"),
        (cross_count, "contours-cross"),
    ] {
        if count > MAX_FINDINGS {
            checks.push(Check::error(
                code,
                format!("{} more like this", count - MAX_FINDINGS),
            ));
        }
    }
}

/// Report material or gaps narrower than `min_feature`: two different
/// rings closer than that, or two stretches of one ring that are far apart
/// along it but close across.
fn thinness(
    rings: &[(&str, String, &[Point])],
    min_feature: f64,
    unit: Unit,
    checks: &mut Vec<Check>,
) {
    let slices: Vec<&[Point]> = rings.iter().map(|r| r.2).collect();
    let edges = geometry::edges(&slices);
    // Position of each edge's start along its ring, and ring lengths.
    let mut along = vec![0.0; edges.len()];
    let mut lengths = vec![0.0; rings.len()];
    for (k, edge) in edges.iter().enumerate() {
        along[k] = lengths[edge.ring];
        lengths[edge.ring] += geometry::distance(edge.a, edge.b);
    }
    let mut worst: BTreeMap<(usize, usize), (f64, Point)> = BTreeMap::new();
    let complete = geometry::near_pairs(&edges, min_feature, |i, j| {
        let (p, q) = (&edges[i], &edges[j]);
        if p.ring == q.ring {
            let n = slices[p.ring].len();
            if (p.index + 1) % n == q.index || (q.index + 1) % n == p.index {
                return;
            }
            let apart = (along[i] - along[j]).abs();
            let apart = apart.min(lengths[p.ring] - apart);
            if apart <= 2.5 * min_feature {
                return;
            }
        }
        let d = geometry::segment_distance(p.a, p.b, q.a, q.b);
        if d < min_feature {
            let key = (p.ring.min(q.ring), p.ring.max(q.ring));
            let at = [(p.a[0] + q.a[0]) / 2.0, (p.a[1] + q.a[1]) / 2.0];
            let entry = worst.entry(key).or_insert((d, at));
            if d < entry.0 {
                *entry = (d, at);
            }
        }
    });
    if !complete {
        checks.push(Check::error(
            "too-complex",
            "the outline is too dense to check wall thickness: raise the tolerance",
        ));
    }
    let count = worst.len();
    for ((a, b), (d, at)) in worst.into_iter().take(MAX_FINDINGS) {
        let message = if a == b {
            format!(
                "{} is {} {} across somewhere, narrower than the minimum feature {min_feature}",
                rings[a].1,
                round(d),
                unit.name()
            )
        } else {
            format!(
                "{} and {} are {} {} apart, less than the minimum feature {min_feature}",
                rings[a].1,
                rings[b].1,
                round(d),
                unit.name()
            )
        };
        checks.push(Check::error("too-thin", message).about(rings[b].0).at(at));
    }
    if count > MAX_FINDINGS {
        checks.push(Check::error(
            "too-thin",
            format!("{} more like this", count - MAX_FINDINGS),
        ));
    }
}
