//! The kernel seam and the built-in reference kernels.
//!
//! Each built-in kernel calls the code the rest of docsvg runs. Where the
//! cost is counted in abstract instructions, an instrumented twin (a copy of
//! the kernel's arithmetic, expression for expression, that counts as it
//! goes) runs beside it and its output is compared with the kernel's bit for
//! bit on every run; the counts are reported only when they agree.

use std::collections::BTreeMap;

use resvg::tiny_skia;
use resvg::usvg;

use crate::fabrication::geometry::{self, Point};
use crate::fabrication::{CurveSegment, CurveSubpath, flatten_curve};
use crate::svg::geometry::{Point2D, sample_cubic_bezier, sample_quad_bezier};

use super::case::{CaseElement, LoadedCase, reference_polyline};
use super::model::{CostMetric, Counters, Objective, Ops, ParameterInfo, QualityMetric};
use super::quality::{MAX_RASTER_PIXELS, Mask};

/// What a kernel is: its identity, the code it runs and its parameters.
#[derive(Clone, Debug)]
pub struct KernelDescriptor {
    pub id: String,
    pub version: String,
    /// `flatten`, `simplify`, `compact` or `raster`: kernels of one family
    /// solve the same task and share a Pareto front.
    pub family: String,
    pub build_id: String,
    pub implementation: String,
    pub parameters: Vec<ParameterInfo>,
    /// `instrumented_twin` or `io_only`.
    pub counters: String,
    pub objective: Objective,
    pub notes: Vec<String>,
}

/// What a kernel gets: one case, and the reference settings in plan units.
pub struct KernelInput<'a> {
    pub case: &'a LoadedCase,
    pub reference_tolerance: f64,
    pub raster_pitch: f64,
}

/// What a kernel produced.
pub enum KernelOutput {
    /// Polylines per element of the case, in the case's element order and
    /// one per input subpath, in plan units.
    Geometry(Vec<ElementOutput>),
    /// A coverage mask of the whole drawing, with the reference mask it is
    /// judged against.
    Raster {
        output: RasterMask,
        reference: RasterMask,
    },
}

pub struct ElementOutput {
    pub subpaths: Vec<(Vec<Point>, bool)>,
    pub counters: Counters,
}

/// A coverage mask over the drawing's canvas.
#[derive(Clone, Debug)]
pub struct RasterMask {
    pub width: usize,
    pub height: usize,
    /// Plan units per pixel along x and y.
    pub pitch: (f64, f64),
    /// Where pixel (0, 0)'s corner is, in plan units.
    pub origin: Point,
    pub covered: Vec<bool>,
}

impl RasterMask {
    pub(crate) fn as_mask(&self) -> Mask {
        Mask {
            origin: self.origin,
            pitch_x: self.pitch.0,
            pitch_y: self.pitch.1,
            width: self.width,
            height: self.height,
            covered: self.covered.clone(),
        }
    }
}

/// One run of a kernel at one parameter point.
pub struct KernelRun {
    pub output: KernelOutput,
    /// Totals; for geometry kernels the sum of the elements' counters.
    pub counters: Counters,
    /// Whether the instrumented twin agreed with the kernel, when there is
    /// one.
    pub twin_verified: Option<bool>,
}

/// A kernel the evaluator can run. Implement it to evaluate a candidate
/// next to the built-in ones; it gets the same cases and the same
/// reference.
pub trait Kernel {
    fn descriptor(&self) -> KernelDescriptor;

    /// Runs the kernel on every element of a case.
    ///
    /// # Errors
    ///
    /// A message when the kernel cannot run at these parameters; the row is
    /// then `failed` with it, not left out.
    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String>;
}

/// The built-in kernels.
#[must_use]
pub fn builtin_kernels() -> Vec<Box<dyn Kernel>> {
    vec![
        Box::new(FlattenAdaptive),
        Box::new(FlattenUniform),
        Box::new(FlattenWorkIr),
        Box::new(SimplifyRdp),
        Box::new(CompactPathData),
        Box::new(RasterResvg),
    ]
}

/// The build id of the built-in kernels: the docsvg version they ship in.
#[must_use]
pub fn builtin_build_id() -> String {
    format!("docsvg-{}", env!("CARGO_PKG_VERSION"))
}

fn descriptor(
    id: &str,
    family: &str,
    implementation: &str,
    parameters: &[(&str, &str, &str)],
    counters: &str,
    objective: (QualityMetric, CostMetric),
    notes: &[&str],
) -> KernelDescriptor {
    KernelDescriptor {
        id: id.into(),
        version: "1".into(),
        family: family.into(),
        build_id: builtin_build_id(),
        implementation: implementation.into(),
        parameters: parameters
            .iter()
            .map(|(name, kind, description)| ParameterInfo {
                name: (*name).into(),
                kind: (*kind).into(),
                description: (*description).into(),
            })
            .collect(),
        counters: counters.into(),
        objective: Objective {
            quality: objective.0,
            cost: objective.1,
        },
        notes: notes.iter().map(|note| (*note).to_string()).collect(),
    }
}

fn parameter(parameters: &BTreeMap<String, f64>, name: &str) -> Result<f64, String> {
    parameters
        .get(name)
        .copied()
        .ok_or_else(|| format!("parameter {name:?} is missing"))
}

/// Counts as the twin goes.
#[derive(Default)]
struct Tally {
    ops: Ops,
    allocations: u64,
    allocated_bytes: u64,
}

impl Tally {
    fn push(&mut self, out: &mut Vec<Point>, p: Point) {
        let before = out.capacity();
        out.push(p);
        self.ops.store += 1;
        if out.capacity() != before {
            self.allocations += 1;
            self.allocated_bytes += (out.capacity() * std::mem::size_of::<Point>()) as u64;
        }
    }
}

fn same_bits(a: &[Point], b: &[Point]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(p, q)| p[0].to_bits() == q[0].to_bits() && p[1].to_bits() == q[1].to_bits())
}

fn segment_count(subpath: &CurveSubpath) -> u64 {
    subpath.segments.len() as u64
}

fn input_points(subpath: &CurveSubpath) -> u64 {
    1 + subpath
        .segments
        .iter()
        .map(|segment| match segment {
            CurveSegment::Line(_) => 1,
            CurveSegment::Quad(..) => 2,
            CurveSegment::Cubic(..) => 3,
        })
        .sum::<u64>()
}

fn output_segments(points: usize, closed: bool) -> u64 {
    match points {
        0 | 1 => 0,
        n if closed => n as u64,
        n => n as u64 - 1,
    }
}

/// Runs `real` and `twin` on every subpath of every element and keeps the
/// real output, with the twin's counts when every subpath agreed.
fn run_twinned(
    case: &LoadedCase,
    mut real: impl FnMut(&CaseElement, usize) -> Option<Vec<Point>>,
    mut twin: impl FnMut(&CaseElement, usize, &mut Tally) -> Option<Vec<Point>>,
) -> KernelRun {
    let mut elements = Vec::new();
    let mut verified = true;
    for element in &case.elements {
        let mut tally = Tally::default();
        let mut counters = Counters::default();
        let mut subpaths = Vec::new();
        for (k, subpath) in element.subpaths.iter().enumerate() {
            counters.points_in += input_points(subpath);
            counters.segments_in += segment_count(subpath);
            match real(element, k) {
                Some(points) => {
                    let counted = twin(element, k, &mut tally);
                    verified &= counted.is_some_and(|counted| same_bits(&counted, &points));
                    counters.points_out += points.len() as u64;
                    counters.segments_out += output_segments(points.len(), subpath.closed);
                    subpaths.push((points, subpath.closed));
                }
                None => {
                    // Not handled by this kernel: passed through unchanged.
                    let points = element.reference[k].clone();
                    counters.points_out += points.len() as u64;
                    counters.segments_out += output_segments(points.len(), subpath.closed);
                    subpaths.push((points, subpath.closed));
                }
            }
        }
        counters.bytes_out = counters.points_out * 16;
        counters.allocations = Some(tally.allocations);
        counters.allocated_bytes = Some(tally.allocated_bytes);
        counters.ops = Some(tally.ops.finish());
        elements.push(ElementOutput { subpaths, counters });
    }
    if !verified {
        for element in &mut elements {
            element.counters.ops = None;
            element.counters.allocations = None;
            element.counters.allocated_bytes = None;
            element.counters.ops_unavailable = Some(
                "the instrumented twin's output differed from the kernel's; its counts are not reported".into(),
            );
        }
    }
    let counters = sum_counters(elements.iter().map(|e| &e.counters));
    KernelRun {
        output: KernelOutput::Geometry(elements),
        counters,
        twin_verified: Some(verified),
    }
}

pub(crate) fn sum_counters<'a>(all: impl Iterator<Item = &'a Counters>) -> Counters {
    let mut total = Counters {
        allocations: Some(0),
        allocated_bytes: Some(0),
        ops: Some(Ops::default().finish()),
        ..Counters::default()
    };
    for counters in all {
        total.points_in += counters.points_in;
        total.segments_in += counters.segments_in;
        total.points_out += counters.points_out;
        total.segments_out += counters.segments_out;
        total.bytes_in += counters.bytes_in;
        total.bytes_out += counters.bytes_out;
        total.pixels += counters.pixels;
        total.allocations = total
            .allocations
            .zip(counters.allocations)
            .map(|(a, b)| a + b);
        total.allocated_bytes = total
            .allocated_bytes
            .zip(counters.allocated_bytes)
            .map(|(a, b)| a + b);
        total.ops = total.ops.zip(counters.ops).map(|(a, b)| a.plus(b));
        if total.ops_unavailable.is_none() {
            total.ops_unavailable.clone_from(&counters.ops_unavailable);
        }
    }
    total
}

// ---------------------------------------------------------------------------
// flatten.adaptive: the fabrication reader's tolerance-driven flattening.

/// `flatten.adaptive` 1: [`crate::fabrication::flatten_curve`], the chord
/// count from the curve's second differences and a tolerance.
pub struct FlattenAdaptive;

impl Kernel for FlattenAdaptive {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "flatten.adaptive",
            "flatten",
            "src/fabrication/extract.rs flatten_subpath (through fabrication::flatten_curve)",
            &[(
                "tolerance",
                "length",
                "Largest distance between a chord and the curve the kernel aims for",
            )],
            "instrumented_twin",
            (QualityMetric::Hausdorff, CostMetric::AbstractOps),
            &[
                "Chords per Bézier: ceil(sqrt(d / (4 tolerance))) for a quadratic, ceil(sqrt(3 d / (4 tolerance))) for a cubic, d the largest second difference of the control points, at most 4096.",
            ],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let tolerance = parameter(parameters, "tolerance")?;
        if !(tolerance.is_finite() && tolerance > 0.0) {
            return Err("tolerance must be a positive number".into());
        }
        Ok(run_twinned(
            input.case,
            |element, k| Some(flatten_curve(&element.subpaths[k], tolerance)),
            |element, k, tally| Some(adaptive_twin(&element.subpaths[k], tolerance, tally)),
        ))
    }
}

/// The arithmetic of `fabrication::extract::flatten_subpath` for lines and
/// Béziers, expression for expression, counting as it goes.
fn adaptive_twin(subpath: &CurveSubpath, tolerance: f64, tally: &mut Tally) -> Vec<Point> {
    let mut out = Vec::new();
    tally.push(&mut out, subpath.start);
    let mut current = subpath.start;
    let ops = |tally: &mut Tally, add: u64, mul: u64, div: u64, sqrt: u64, conv: u64, cmp: u64| {
        tally.ops.add += add;
        tally.ops.mul += mul;
        tally.ops.div += div;
        tally.ops.sqrt += sqrt;
        tally.ops.conv += conv;
        tally.ops.cmp += cmp;
    };
    for segment in &subpath.segments {
        match *segment {
            CurveSegment::Line(p) => {
                tally.push(&mut out, p);
                current = p;
            }
            CurveSegment::Quad(c, p) => {
                let d = geometry::distance(
                    [
                        current[0] - 2.0 * c[0] + p[0],
                        current[1] - 2.0 * c[1] + p[1],
                    ],
                    [0.0, 0.0],
                );
                // Second difference (2 mul, 4 add), distance (2 sub and a
                // hypot: 2 mul, 1 add, 1 sqrt), the count (1 mul, 1 div,
                // 1 sqrt, ceil and cast, clamp).
                ops(tally, 7, 5, 1, 2, 2, 2);
                let n = ((d / (4.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 4096);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    ops(tally, 5, 14, 1, 0, 2, 1);
                    tally.push(
                        &mut out,
                        [
                            u * u * current[0] + 2.0 * u * t * c[0] + t * t * p[0],
                            u * u * current[1] + 2.0 * u * t * c[1] + t * t * p[1],
                        ],
                    );
                }
                current = p;
            }
            CurveSegment::Cubic(a, b, p) => {
                let d1 = geometry::distance(
                    [
                        current[0] - 2.0 * a[0] + b[0],
                        current[1] - 2.0 * a[1] + b[1],
                    ],
                    [0.0, 0.0],
                );
                let d2 = geometry::distance(
                    [a[0] - 2.0 * b[0] + p[0], a[1] - 2.0 * b[1] + p[1]],
                    [0.0, 0.0],
                );
                let d = d1.max(d2);
                ops(tally, 14, 8, 0, 2, 0, 1);
                let n = ((3.0 * d / (4.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 4096);
                ops(tally, 0, 2, 1, 1, 2, 2);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    ops(tally, 7, 18, 1, 0, 2, 1);
                    tally.push(
                        &mut out,
                        [
                            w0 * current[0] + w1 * a[0] + w2 * b[0] + w3 * p[0],
                            w0 * current[1] + w1 * a[1] + w2 * b[1] + w3 * p[1],
                        ],
                    );
                }
                current = p;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// flatten.uniform: the SVG reader's fixed-step samplers.

/// `flatten.uniform` 1: [`sample_cubic_bezier`] and [`sample_quad_bezier`]
/// from `svg::geometry`, a fixed number of chords per Bézier.
pub struct FlattenUniform;

impl Kernel for FlattenUniform {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "flatten.uniform",
            "flatten",
            "src/svg/geometry.rs sample_cubic_bezier, sample_quad_bezier",
            &[("steps", "count", "Chords per Bézier segment, at least 1")],
            "instrumented_twin",
            (QualityMetric::Hausdorff, CostMetric::AbstractOps),
            &["The same number of chords for a short flat curve as for a long tight one."],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let steps = parameter(parameters, "steps")?;
        if !(steps.is_finite() && steps >= 1.0 && steps.fract() == 0.0 && steps <= 65_536.0) {
            return Err("steps must be a whole number from 1 to 65536".into());
        }
        let steps = steps as usize;
        Ok(run_twinned(
            input.case,
            |element, k| Some(uniform_real(&element.subpaths[k], steps)),
            |element, k, tally| Some(uniform_twin(&element.subpaths[k], steps, tally)),
        ))
    }
}

fn uniform_real(subpath: &CurveSubpath, steps: usize) -> Vec<Point> {
    let mut out = vec![subpath.start];
    let mut current = subpath.start;
    let point = |p: Point| Point2D::new(p[0], p[1]);
    for segment in &subpath.segments {
        match *segment {
            CurveSegment::Line(p) => {
                out.push(p);
                current = p;
            }
            CurveSegment::Quad(c, p) => {
                sample_quad_bezier(point(current), point(c), point(p), steps, |q| {
                    out.push([q.x, q.y]);
                });
                current = p;
            }
            CurveSegment::Cubic(a, b, p) => {
                sample_cubic_bezier(point(current), point(a), point(b), point(p), steps, |q| {
                    out.push([q.x, q.y]);
                });
                current = p;
            }
        }
    }
    out
}

fn uniform_twin(subpath: &CurveSubpath, steps: usize, tally: &mut Tally) -> Vec<Point> {
    let mut out = Vec::new();
    tally.push(&mut out, subpath.start);
    let mut current = subpath.start;
    for segment in &subpath.segments {
        match *segment {
            CurveSegment::Line(p) => {
                tally.push(&mut out, p);
                current = p;
            }
            CurveSegment::Quad(c, p) => {
                let n = steps.max(1);
                tally.ops.cmp += 1;
                for step in 1..=n {
                    let t = (step as f64) / (n as f64);
                    let u = 1.0 - t;
                    let x = u * u * current[0] + 2.0 * u * t * c[0] + t * t * p[0];
                    let y = u * u * current[1] + 2.0 * u * t * c[1] + t * t * p[1];
                    tally.ops.conv += 2;
                    tally.ops.div += 1;
                    tally.ops.add += 5;
                    tally.ops.mul += 14;
                    tally.ops.cmp += 1;
                    tally.push(&mut out, [x, y]);
                }
                current = p;
            }
            CurveSegment::Cubic(a, b, p) => {
                let n = steps.max(1);
                tally.ops.cmp += 1;
                for step in 1..=n {
                    let t = (step as f64) / (n as f64);
                    let u = 1.0 - t;
                    let x = u * u * u * current[0]
                        + 3.0 * u * u * t * a[0]
                        + 3.0 * u * t * t * b[0]
                        + t * t * t * p[0];
                    let y = u * u * u * current[1]
                        + 3.0 * u * u * t * a[1]
                        + 3.0 * u * t * t * b[1]
                        + t * t * t * p[1];
                    tally.ops.conv += 2;
                    tally.ops.div += 1;
                    tally.ops.add += 7;
                    tally.ops.mul += 28;
                    tally.ops.cmp += 1;
                    tally.push(&mut out, [x, y]);
                }
                current = p;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// flatten.work_ir: the work IR's flattening to a physical tolerance.

/// `flatten.work_ir` 1: the work IR's flattening (`work_ir::geometry::
/// flatten`), chords from the second-derivative bound, which also probes
/// its own chords for their deviation.
pub struct FlattenWorkIr;

impl Kernel for FlattenWorkIr {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "flatten.work_ir",
            "flatten",
            "src/work_ir/geometry.rs flatten",
            &[(
                "tolerance",
                "length",
                "Largest distance between a chord and the curve the kernel aims for",
            )],
            "io_only",
            (QualityMetric::Hausdorff, CostMetric::AbstractOps),
            &[
                "Not instrumented: points and segments are counted, abstract instructions are not, so it has no point on an abstract_ops front; give the flatten family the points_out cost objective to rank it with the others.",
                "The kernel also evaluates three probe points per chord to measure its own deviation; that work is part of its cost and not of the others'.",
            ],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        use crate::work_ir::source::{Seg, Subpath};
        let tolerance = parameter(parameters, "tolerance")?;
        if !(tolerance.is_finite() && tolerance > 0.0) {
            return Err("tolerance must be a positive number".into());
        }
        let mut elements = Vec::new();
        for element in &input.case.elements {
            let mut counters = Counters {
                ops_unavailable: Some("io_only: the work IR flattening is not instrumented".into()),
                ..Counters::default()
            };
            let mut subpaths = Vec::new();
            for subpath in &element.subpaths {
                counters.points_in += input_points(subpath);
                counters.segments_in += segment_count(subpath);
                let converted = Subpath {
                    start: subpath.start,
                    closed: subpath.closed,
                    segs: subpath
                        .segments
                        .iter()
                        .map(|segment| match *segment {
                            CurveSegment::Line(p) => Seg::Line(p),
                            CurveSegment::Quad(c, p) => Seg::Quad(c, p),
                            CurveSegment::Cubic(a, b, p) => Seg::Cubic(a, b, p),
                        })
                        .collect(),
                };
                if crate::work_ir::geometry::count_points(
                    &converted,
                    crate::ir::IDENTITY,
                    tolerance,
                    1_000_000,
                )
                .is_none()
                {
                    return Err(format!(
                        "{} needs more than 1000000 points at this tolerance",
                        element.name
                    ));
                }
                let flat =
                    crate::work_ir::geometry::flatten(&converted, crate::ir::IDENTITY, tolerance);
                counters.points_out += flat.points.len() as u64;
                counters.segments_out += output_segments(flat.points.len(), subpath.closed);
                subpaths.push((flat.points, subpath.closed));
            }
            counters.bytes_out = counters.points_out * 16;
            elements.push(ElementOutput { subpaths, counters });
        }
        let counters = sum_counters(elements.iter().map(|e| &e.counters));
        Ok(KernelRun {
            output: KernelOutput::Geometry(elements),
            counters,
            twin_verified: None,
        })
    }
}

// ---------------------------------------------------------------------------
// simplify.rdp: the raster tracer's Douglas-Peucker simplification.

/// `simplify.rdp` 1: `vectorize::contour::simplify_closed`, Douglas-Peucker
/// on closed rings, applied to the reference polyline of each closed
/// subpath.
pub struct SimplifyRdp;

impl Kernel for SimplifyRdp {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "simplify.rdp",
            "simplify",
            "src/vectorize/contour.rs simplify_closed",
            &[(
                "epsilon",
                "length",
                "Largest distance a dropped vertex may lie from the result",
            )],
            "instrumented_twin",
            (QualityMetric::Hausdorff, CostMetric::AbstractOps),
            &[
                "The input is the reference polyline of each closed subpath; open subpaths are passed through unchanged.",
            ],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let epsilon = parameter(parameters, "epsilon")?;
        if !(epsilon.is_finite() && epsilon >= 0.0) {
            return Err("epsilon must be a number of 0 or more".into());
        }
        let usable =
            |element: &CaseElement, k: usize| element.closed(k) && element.reference[k].len() >= 3;
        let mut run = run_twinned(
            input.case,
            |element, k| {
                usable(element, k).then(|| {
                    crate::vectorize::contour::simplify_closed(&element.reference[k], epsilon)
                })
            },
            |element, k, tally| {
                usable(element, k).then(|| rdp_twin(&element.reference[k], epsilon, tally))
            },
        );
        // The input is the reference polyline, not the curve segments.
        if let KernelOutput::Geometry(elements) = &mut run.output {
            for (element, output) in input.case.elements.iter().zip(elements.iter_mut()) {
                output.counters.points_in = element.reference.iter().map(|r| r.len() as u64).sum();
                output.counters.segments_in = element
                    .reference
                    .iter()
                    .enumerate()
                    .map(|(k, r)| output_segments(r.len(), element.closed(k)))
                    .sum();
            }
            run.counters = sum_counters(elements.iter().map(|e| &e.counters));
        }
        Ok(run)
    }
}

/// `simplify_closed`, expression for expression, counting as it goes.
fn rdp_twin(points: &[Point], tolerance: f64, tally: &mut Tally) -> Vec<Point> {
    fn sub(a: Point, b: Point) -> Point {
        [a[0] - b[0], a[1] - b[1]]
    }
    fn scale(a: Point, factor: f64) -> Point {
        [a[0] * factor, a[1] * factor]
    }
    fn dot(a: Point, b: Point) -> f64 {
        a[0] * b[0] + a[1] * b[1]
    }
    fn length(a: Point) -> f64 {
        dot(a, a).sqrt()
    }
    fn normalize(a: Point) -> Point {
        let len = length(a);
        if len > 1e-12 {
            scale(a, 1.0 / len)
        } else {
            [0.0, 0.0]
        }
    }
    let n = points.len();
    // Each length(sub(..)): 2 sub, 2 mul, 1 add, 1 sqrt; max_by: 1 cmp.
    let far = (1..n)
        .max_by(|&a, &b| {
            length(sub(points[a], points[0])).total_cmp(&length(sub(points[b], points[0])))
        })
        .unwrap_or(0);
    let steps = n.saturating_sub(2) as u64;
    tally.ops.add += steps * 6;
    tally.ops.mul += steps * 4;
    tally.ops.sqrt += steps * 2;
    tally.ops.cmp += steps;
    let mut keep = vec![false; n + 1];
    tally.allocations += 1;
    tally.allocated_bytes += (n + 1) as u64;
    keep[0] = true;
    keep[far] = true;
    keep[n] = true;
    let at = |index: usize| points[index % n];
    let mut pending = vec![(0usize, far), (far, n)];
    tally.allocations += 1;
    tally.allocated_bytes += (pending.capacity() * std::mem::size_of::<(usize, usize)>()) as u64;
    while let Some((start, end)) = pending.pop() {
        let (a, b) = (at(start), at(end));
        let chord = sub(b, a);
        let chord_length = length(chord);
        tally.ops.add += 3;
        tally.ops.mul += 2;
        tally.ops.sqrt += 1;
        let mut worst = (tolerance, None);
        for index in start + 1..end {
            let offset = sub(at(index), a);
            tally.ops.add += 2;
            tally.ops.cmp += 1;
            let distance = if chord_length < 1e-9 {
                tally.ops.add += 1;
                tally.ops.mul += 2;
                tally.ops.sqrt += 1;
                length(offset)
            } else {
                // dot, square, divide, clamp, scale, subtract, length.
                tally.ops.add += 1 + 2 + 1;
                tally.ops.mul += 2 + 1 + 2 + 2;
                tally.ops.div += 1;
                tally.ops.cmp += 2;
                tally.ops.sqrt += 1;
                let along = (dot(offset, chord) / (chord_length * chord_length)).clamp(0.0, 1.0);
                length(sub(offset, scale(chord, along)))
            };
            tally.ops.cmp += 1;
            if distance > worst.0 {
                worst = (distance, Some(index));
            }
        }
        if let Some(index) = worst.1 {
            keep[index] = true;
            let before = pending.capacity();
            pending.push((start, index));
            pending.push((index, end));
            if pending.capacity() != before {
                tally.allocations += 1;
                tally.allocated_bytes +=
                    (pending.capacity() * std::mem::size_of::<(usize, usize)>()) as u64;
            }
        }
    }
    let mut vertices: Vec<Point> = Vec::new();
    for (index, kept) in keep.iter().enumerate().take(n) {
        if *kept {
            tally.push(&mut vertices, at(index));
        }
    }
    if vertices.len() < 3 {
        let (a, b) = (points[0], points[far]);
        let chord = normalize(sub(b, a));
        tally.ops.add += 3;
        tally.ops.mul += 4;
        tally.ops.div += 1;
        tally.ops.sqrt += 1;
        tally.ops.cmp += 1;
        let third = (1..n)
            .filter(|&index| index != far)
            .max_by(|&i, &j| {
                let off = |k: usize| {
                    let offset = sub(points[k], a);
                    (offset[0] * chord[1] - offset[1] * chord[0]).abs()
                };
                off(i).total_cmp(&off(j))
            })
            .expect("a loop has at least three vertices");
        let compared = n.saturating_sub(3) as u64;
        tally.ops.add += compared * 6;
        tally.ops.mul += compared * 4;
        tally.ops.cmp += compared;
        vertices.clear();
        let chosen = if third < far {
            [a, points[third], b]
        } else {
            [a, b, points[third]]
        };
        for p in chosen {
            tally.push(&mut vertices, p);
        }
    }
    vertices
}

// ---------------------------------------------------------------------------
// compact.path_data: the SVG writer's path data compaction.

/// `compact.path_data` 1: `svg::compact::path_data`, the shortest spelling
/// of path data with coordinates rounded to `precision` decimals.
pub struct CompactPathData;

impl Kernel for CompactPathData {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "compact.path_data",
            "compact",
            "src/svg/compact.rs path_data",
            &[(
                "precision",
                "count",
                "Decimal places kept, 0 to 12, of coordinates in the plan's unit",
            )],
            "io_only",
            (QualityMetric::Hausdorff, CostMetric::BytesOut),
            &[
                "The input is each element's path data in the plan's unit at full precision; the output is read back and flattened at the reference tolerance to be judged.",
                "When the kernel declines (the result would be no shorter), the input stands as the output.",
            ],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let precision = parameter(parameters, "precision")?;
        if !(precision.is_finite() && (0.0..=12.0).contains(&precision) && precision.fract() == 0.0)
        {
            return Err("precision must be a whole number from 0 to 12".into());
        }
        let precision = precision as usize;
        let mut elements = Vec::new();
        for element in &input.case.elements {
            let d = path_data_of(&element.subpaths);
            let compacted = crate::svg::compact::path_data(&d, precision);
            let out = compacted.as_deref().unwrap_or(&d);
            let parsed = parse_path_data(out).ok_or_else(|| {
                format!("the kernel wrote path data that does not read back: {out:?}")
            })?;
            let mut counters = Counters {
                bytes_in: d.len() as u64,
                bytes_out: out.len() as u64,
                ops_unavailable: Some("io_only: path data compaction is not instrumented".into()),
                ..Counters::default()
            };
            for subpath in &element.subpaths {
                counters.points_in += input_points(subpath);
                counters.segments_in += segment_count(subpath);
            }
            let mut subpaths = Vec::new();
            for subpath in &parsed {
                counters.points_out += input_points(subpath);
                counters.segments_out += segment_count(subpath);
                subpaths.push((
                    reference_polyline(subpath, input.reference_tolerance),
                    subpath.closed,
                ));
            }
            elements.push(ElementOutput { subpaths, counters });
        }
        let counters = sum_counters(elements.iter().map(|e| &e.counters));
        Ok(KernelRun {
            output: KernelOutput::Geometry(elements),
            counters,
            twin_verified: None,
        })
    }
}

/// Absolute path data at full precision (shortest round-trip decimals).
pub(crate) fn path_data_of(subpaths: &[CurveSubpath]) -> String {
    let mut d = String::new();
    let put = |d: &mut String, letter: &str, points: &[Point]| {
        if !d.is_empty() {
            d.push(' ');
        }
        d.push_str(letter);
        for p in points {
            d.push_str(&format!(" {} {}", p[0], p[1]));
        }
    };
    for subpath in subpaths {
        put(&mut d, "M", &[subpath.start]);
        for segment in &subpath.segments {
            match *segment {
                CurveSegment::Line(p) => put(&mut d, "L", &[p]),
                CurveSegment::Quad(c, p) => put(&mut d, "Q", &[c, p]),
                CurveSegment::Cubic(a, b, p) => put(&mut d, "C", &[a, b, p]),
            }
        }
        if subpath.closed {
            put(&mut d, "Z", &[]);
        }
    }
    d
}

fn parse_path_data(d: &str) -> Option<Vec<CurveSubpath>> {
    use svgtypes::SimplePathSegment as S;
    let mut subpaths: Vec<CurveSubpath> = Vec::new();
    let mut open: Option<CurveSubpath> = None;
    let mut last_move = [0.0, 0.0];
    for segment in svgtypes::SimplifyingPathParser::from(d) {
        match segment.ok()? {
            S::MoveTo { x, y } => {
                if let Some(done) = open.take() {
                    subpaths.push(done);
                }
                last_move = [x, y];
                open = Some(CurveSubpath {
                    start: [x, y],
                    segments: Vec::new(),
                    closed: false,
                });
            }
            S::ClosePath => {
                if let Some(mut done) = open.take() {
                    done.closed = true;
                    subpaths.push(done);
                }
            }
            other => {
                let current = open.get_or_insert_with(|| CurveSubpath {
                    start: last_move,
                    segments: Vec::new(),
                    closed: false,
                });
                current.segments.push(match other {
                    S::LineTo { x, y } => CurveSegment::Line([x, y]),
                    S::Quadratic { x1, y1, x, y } => CurveSegment::Quad([x1, y1], [x, y]),
                    S::CurveTo {
                        x1,
                        y1,
                        x2,
                        y2,
                        x,
                        y,
                    } => CurveSegment::Cubic([x1, y1], [x2, y2], [x, y]),
                    S::MoveTo { .. } | S::ClosePath => return None,
                });
            }
        }
    }
    if let Some(done) = open.take() {
        subpaths.push(done);
    }
    Some(subpaths)
}

// ---------------------------------------------------------------------------
// raster.resvg: the renderer.

/// `raster.resvg` 1: the renderer docsvg draws PNG previews with
/// (`resvg::render`), at a pixel pitch, judged against its own render at
/// the reference pitch.
pub struct RasterResvg;

impl Kernel for RasterResvg {
    fn descriptor(&self) -> KernelDescriptor {
        descriptor(
            "raster.resvg",
            "raster",
            "resvg::render (the renderer behind docsvg render and check)",
            &[("pitch", "length", "The edge of one pixel")],
            "io_only",
            (QualityMetric::RasterIouLoss, CostMetric::Pixels),
            &[
                "The whole drawing is rendered, not only the case's elements; a pixel counts as covered at half opacity or more.",
                "The reference is the same renderer at the plan's reference pitch, sampled at its pixel centres.",
            ],
        )
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let pitch = parameter(parameters, "pitch")?;
        if !(pitch.is_finite() && pitch > 0.0) {
            return Err("pitch must be a positive length".into());
        }
        let tree = usvg::Tree::from_data(&input.case.bytes, &usvg::Options::default())
            .map_err(|problem| format!("the renderer cannot read the case: {problem}"))?;
        let output = render_mask(&tree, input.case, pitch)?;
        let reference = render_mask(&tree, input.case, input.raster_pitch)?;
        let pixels = (output.width * output.height) as u64;
        let counters = Counters {
            points_in: input
                .case
                .elements
                .iter()
                .flat_map(|e| e.subpaths.iter())
                .map(input_points)
                .sum(),
            segments_in: input
                .case
                .elements
                .iter()
                .flat_map(|e| e.subpaths.iter())
                .map(segment_count)
                .sum(),
            bytes_in: input.case.bytes.len() as u64,
            bytes_out: pixels * 4,
            pixels,
            ops_unavailable: Some(
                "io_only: the third-party renderer is not instrumented; pixels are counted".into(),
            ),
            ..Counters::default()
        };
        Ok(KernelRun {
            output: KernelOutput::Raster { output, reference },
            counters,
            twin_verified: None,
        })
    }
}

fn render_mask(tree: &usvg::Tree, case: &LoadedCase, pitch: f64) -> Result<RasterMask, String> {
    let (sx, sy, tx, ty) = case.root_map;
    if !(sx > 0.0 && sy > 0.0) {
        return Err("the drawing's canvas does not map to its user units".into());
    }
    // One canvas px is 1/sx user units, scale/sx plan units.
    let (kx, ky) = (case.scale / sx / pitch, case.scale / sy / pitch);
    let size = tree.size();
    let width = (f64::from(size.width()) * kx).ceil();
    let height = (f64::from(size.height()) * ky).ceil();
    if !(width >= 1.0 && height >= 1.0 && width * height <= MAX_RASTER_PIXELS as f64) {
        return Err(format!(
            "a {width} x {height} pixel raster is outside 1 to {MAX_RASTER_PIXELS} pixels"
        ));
    }
    let (width, height) = (width as u32, height as u32);
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or("the raster could not be allocated")?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(kx as f32, ky as f32),
        &mut pixmap.as_mut(),
    );
    let covered = pixmap
        .pixels()
        .iter()
        .map(|pixel| pixel.alpha() >= 128)
        .collect();
    Ok(RasterMask {
        width: width as usize,
        height: height as usize,
        pitch: (pitch, pitch),
        // Canvas px 0 is user unit -tx/sx.
        origin: [-tx / sx * case.scale, -ty / sy * case.scale],
        covered,
    })
}
