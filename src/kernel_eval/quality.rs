//! Output quality against the reference: Hausdorff distance, area and
//! length error, topology changes and raster IoU, in the plan's unit.

use crate::fabrication::geometry::{self, Bounds, Point};

/// Signed shoelace area of a ring.
pub(crate) fn signed_area_of(ring: &[Point]) -> f64 {
    geometry::signed_area(ring)
}

/// Whether two non-adjacent edges of a closed ring cross or touch. `None`
/// when there are too many candidate pairs to check.
pub(crate) fn ring_self_intersects(ring: &[Point]) -> Option<bool> {
    // Repeated vertices (within a billionth of the ring's size, as a
    // degenerate curve sampled in floating point leaves them) make tiny
    // edges that touch their neighbours' neighbours; they are not crossings.
    let mut bounds = Bounds::empty();
    for p in ring {
        bounds.add(*p);
    }
    let epsilon = 1e-9 * bounds.width().max(bounds.height());
    let mut ring: Vec<Point> = ring.to_vec();
    ring.dedup_by(|b, a| geometry::distance(*a, *b) <= epsilon);
    while ring.len() > 1 && geometry::distance(ring[0], ring[ring.len() - 1]) <= epsilon {
        ring.pop();
    }
    let n = ring.len();
    if n < 4 {
        return Some(false);
    }
    let edges = geometry::edges(&[&ring]);
    let mut found = false;
    let complete = geometry::near_pairs(&edges, 0.0, |i, j| {
        if found {
            return;
        }
        let (a, b) = (&edges[i], &edges[j]);
        let adjacent = a.index.abs_diff(b.index) == 1 || a.index.abs_diff(b.index) == n - 1;
        if !adjacent && geometry::segments_intersect(a.a, a.b, b.a, b.b) {
            found = true;
        }
    });
    if found {
        Some(true)
    } else if complete {
        Some(false)
    } else {
        None
    }
}

/// Segments of a polyline in a uniform grid, for nearest-distance queries
/// from points inside `bounds`.
struct SegmentGrid {
    segments: Vec<(Point, Point)>,
    min: Point,
    cell: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

const MAX_GRID_SIDE: usize = 512;

impl SegmentGrid {
    fn new(points: &[Point], closed: bool, bounds: &Bounds) -> Self {
        let mut segments: Vec<(Point, Point)> = points.windows(2).map(|w| (w[0], w[1])).collect();
        if closed && points.len() > 2 {
            segments.push((points[points.len() - 1], points[0]));
        }
        if segments.is_empty() && !points.is_empty() {
            segments.push((points[0], points[0]));
        }
        let (width, height) = (bounds.width(), bounds.height());
        let extent = width.max(height).max(f64::MIN_POSITIVE);
        let side = ((segments.len() as f64).sqrt().ceil() as usize).clamp(1, MAX_GRID_SIDE);
        let cell = (extent / side as f64)
            .max(extent * 1e-12)
            .max(f64::MIN_POSITIVE);
        let nx = ((width / cell).floor() as usize + 1).min(MAX_GRID_SIDE + 1);
        let ny = ((height / cell).floor() as usize + 1).min(MAX_GRID_SIDE + 1);
        let mut grid = Self {
            segments,
            min: bounds.min,
            cell,
            nx,
            ny,
            cells: vec![Vec::new(); nx * ny],
        };
        for (index, &(a, b)) in grid.segments.iter().enumerate() {
            let (x0, y0) = grid.key([a[0].min(b[0]), a[1].min(b[1])]);
            let (x1, y1) = grid.key([a[0].max(b[0]), a[1].max(b[1])]);
            for gy in y0..=y1 {
                for gx in x0..=x1 {
                    grid.cells[gy * nx + gx].push(index as u32);
                }
            }
        }
        grid
    }

    fn key(&self, p: Point) -> (usize, usize) {
        let gx = ((p[0] - self.min[0]) / self.cell).floor();
        let gy = ((p[1] - self.min[1]) / self.cell).floor();
        let clamp = |value: f64, count: usize| {
            if value.is_nan() || value < 0.0 {
                0
            } else {
                (value as usize).min(count - 1)
            }
        };
        (clamp(gx, self.nx), clamp(gy, self.ny))
    }

    /// The distance from `p` to the nearest segment.
    fn distance(&self, p: Point) -> f64 {
        if self.segments.is_empty() {
            return f64::INFINITY;
        }
        let (cx, cy) = self.key(p);
        let mut best = f64::INFINITY;
        let reach = self.nx.max(self.ny);
        for ring in 0..=reach {
            let (x0, x1) = (cx.saturating_sub(ring), (cx + ring).min(self.nx - 1));
            let (y0, y1) = (cy.saturating_sub(ring), (cy + ring).min(self.ny - 1));
            for gy in y0..=y1 {
                for gx in x0..=x1 {
                    if gx.abs_diff(cx).max(gy.abs_diff(cy)) != ring {
                        continue;
                    }
                    for &index in &self.cells[gy * self.nx + gx] {
                        let (a, b) = self.segments[index as usize];
                        best = best.min(geometry::point_segment_distance(p, a, b));
                    }
                }
            }
            if best <= ring as f64 * self.cell {
                break;
            }
        }
        best
    }
}

/// How one output subpath compares with its reference.
#[derive(Clone, Debug, Default)]
pub(crate) struct SubpathQuality {
    /// Largest distance from an output vertex to the reference.
    pub max_deviation: f64,
    /// Largest distance from a reference vertex to the output.
    pub coverage_gap: f64,
    pub reference_length: f64,
    pub output_length: f64,
    pub reference_area: Option<f64>,
    pub output_area: Option<f64>,
    pub topology: Vec<String>,
}

impl SubpathQuality {
    pub fn hausdorff(&self) -> f64 {
        self.max_deviation.max(self.coverage_gap)
    }
}

/// Compares an output polyline with the reference polyline of the same
/// subpath. Both are finite.
pub(crate) fn compare_subpath(
    output: &[Point],
    output_closed: bool,
    reference: &[Point],
    reference_closed: bool,
    reference_crosses: bool,
) -> SubpathQuality {
    let mut bounds = Bounds::empty();
    for p in output.iter().chain(reference) {
        bounds.add(*p);
    }
    let mut quality = SubpathQuality {
        reference_length: super::case::polyline_length(reference, reference_closed),
        output_length: super::case::polyline_length(output, output_closed),
        ..SubpathQuality::default()
    };
    if output.is_empty() {
        quality.max_deviation = f64::INFINITY;
        quality.coverage_gap = f64::INFINITY;
        quality.topology.push("subpath missing".into());
        return quality;
    }
    let to_reference = SegmentGrid::new(reference, reference_closed, &bounds);
    let to_output = SegmentGrid::new(output, output_closed, &bounds);
    quality.max_deviation = output
        .iter()
        .map(|p| to_reference.distance(*p))
        .fold(0.0, f64::max);
    quality.coverage_gap = reference
        .iter()
        .map(|p| to_output.distance(*p))
        .fold(0.0, f64::max);
    if output_closed != reference_closed {
        quality.topology.push(format!(
            "the output is {} where the reference is {}",
            if output_closed { "closed" } else { "open" },
            if reference_closed { "closed" } else { "open" }
        ));
    }
    if reference_closed {
        let reference_area = signed_area_of(reference);
        quality.reference_area = Some(reference_area);
        let output_area = if output.len() >= 3 {
            signed_area_of(output)
        } else {
            0.0
        };
        quality.output_area = Some(output_area);
        if output.len() < 3 || output_area == 0.0 {
            quality
                .topology
                .push("the ring collapsed (fewer than three points or no area)".into());
        } else if reference_area.is_finite()
            && output_area.is_finite()
            && reference_area != 0.0
            && reference_area.signum() != output_area.signum()
        {
            quality
                .topology
                .push("the ring's orientation flipped".into());
        }
        if output.len() >= 4
            && let Some(crosses) = ring_self_intersects(output)
            && crosses != reference_crosses
        {
            quality.topology.push(if crosses {
                "the ring crosses itself where the reference does not".into()
            } else {
                "the ring no longer crosses itself where the reference does".into()
            });
        }
    }
    quality
}

/// A coverage mask on a grid of square pixels of `pitch` plan units whose
/// first pixel's corner is at `origin`.
#[derive(Clone, Debug)]
pub(crate) struct Mask {
    pub origin: Point,
    pub pitch_x: f64,
    pub pitch_y: f64,
    pub width: usize,
    pub height: usize,
    pub covered: Vec<bool>,
}

impl Mask {
    /// Whether the pixel holding the point `p` is covered.
    pub fn at(&self, p: Point) -> bool {
        let x = ((p[0] - self.origin[0]) / self.pitch_x).floor();
        let y = ((p[1] - self.origin[1]) / self.pitch_y).floor();
        if !(x >= 0.0 && y >= 0.0) {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        x < self.width && y < self.height && self.covered[y * self.width + x]
    }
}

/// Largest raster, in pixels, a quality check draws.
pub(crate) const MAX_RASTER_PIXELS: u64 = 4_000_000;

/// Which pixel centres the rings cover under the nonzero rule.
pub(crate) fn rasterize(
    rings: &[&[Point]],
    origin: Point,
    pitch: f64,
    width: usize,
    height: usize,
) -> Mask {
    let mut crossings: Vec<Vec<(f64, i32)>> = vec![Vec::new(); height];
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for index in 0..n {
            let (a, b) = (ring[index], ring[(index + 1) % n]);
            if a[1] == b[1] {
                continue;
            }
            let (low, high, direction) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
            // Rows whose centre lies in [low, high).
            let first = ((low[1] - origin[1]) / pitch - 0.5).ceil().max(0.0);
            let last = ((high[1] - origin[1]) / pitch - 0.5)
                .ceil()
                .min(height as f64);
            let mut row = first;
            while row < last {
                let y = origin[1] + (row + 0.5) * pitch;
                let x = low[0] + (y - low[1]) / (high[1] - low[1]) * (high[0] - low[0]);
                crossings[row as usize].push((x, direction));
                row += 1.0;
            }
        }
    }
    let mut covered = vec![false; width * height];
    for (row, xs) in crossings.iter_mut().enumerate() {
        xs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut winding = 0;
        for pair in xs.windows(2) {
            winding += pair[0].1;
            if winding == 0 {
                continue;
            }
            let from =
                (((pair[0].0 - origin[0]) / pitch - 0.5).ceil().max(0.0) as usize).min(width);
            let to = (((pair[1].0 - origin[0]) / pitch - 0.5).ceil().max(0.0) as usize).min(width);
            if from < to {
                covered[row * width + from..row * width + to].fill(true);
            }
        }
    }
    Mask {
        origin,
        pitch_x: pitch,
        pitch_y: pitch,
        width,
        height,
        covered,
    }
}

/// Intersection and union pixel counts of the output and reference rings
/// on a grid of `pitch`, or `None` when the grid would be too large.
pub(crate) fn raster_overlap(
    output: &[&[Point]],
    reference: &[&[Point]],
    pitch: f64,
) -> Option<(u64, u64)> {
    let mut bounds = Bounds::empty();
    for p in output.iter().chain(reference).flat_map(|ring| ring.iter()) {
        bounds.add(*p);
    }
    if !bounds.is_valid() || pitch.is_nan() || pitch <= 0.0 {
        return None;
    }
    let origin = [
        (bounds.min[0] / pitch).floor() * pitch - pitch,
        (bounds.min[1] / pitch).floor() * pitch - pitch,
    ];
    let width = ((bounds.max[0] - origin[0]) / pitch).ceil() + 2.0;
    let height = ((bounds.max[1] - origin[1]) / pitch).ceil() + 2.0;
    if width.is_nan() || height.is_nan() || width * height > MAX_RASTER_PIXELS as f64 {
        return None;
    }
    let (width, height) = (width as usize, height as usize);
    let a = rasterize(output, origin, pitch, width, height);
    let b = rasterize(reference, origin, pitch, width, height);
    let mut intersection = 0u64;
    let mut union = 0u64;
    for (x, y) in a.covered.iter().zip(&b.covered) {
        intersection += u64::from(*x && *y);
        union += u64::from(*x || *y);
    }
    Some((intersection, union))
}

/// IoU of a candidate mask against a reference mask, sampling the
/// candidate at each reference pixel centre.
pub(crate) fn mask_iou(candidate: &Mask, reference: &Mask) -> Option<f64> {
    let mut intersection = 0u64;
    let mut union = 0u64;
    for y in 0..reference.height {
        for x in 0..reference.width {
            let r = reference.covered[y * reference.width + x];
            let centre = [
                reference.origin[0] + (x as f64 + 0.5) * reference.pitch_x,
                reference.origin[1] + (y as f64 + 0.5) * reference.pitch_y,
            ];
            let c = candidate.at(centre);
            intersection += u64::from(r && c);
            union += u64::from(r || c);
        }
    }
    (union > 0).then(|| intersection as f64 / union as f64)
}
