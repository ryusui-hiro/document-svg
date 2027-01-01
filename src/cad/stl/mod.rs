//! 3D STL (Stereolithography) cross-section slicer and isometric projection renderer.
//!
//! Parses both ASCII and binary STL files, calculates triangle-plane intersections
//! at specified or midpoint Z-elevations, and outputs clean 2D vector slice contours (Slice-to-SVG).

pub mod writer;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};

const TARGET_PAGE_LONG_EDGE: f64 = 1200.0;
const MIN_PAGE_DIMENSION: f64 = 400.0;
const MAX_STL_TRIANGLES: usize = 1_000_000;

#[derive(Clone, Copy, Debug)]
struct Vec3 {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Clone, Copy, Debug)]
struct Triangle {
    v1: Vec3,
    v2: Vec3,
    v3: Vec3,
}

/// Whether a mesh can print as a solid: the directed edges that do not meet
/// exactly one opposite edge (zero for a closed mesh wound one way), and the
/// signed volume it encloses (negative when its triangles face inward).
struct MeshHealth {
    unpaired_edges: usize,
    /// In cubic millimetres; meaningful only when no edge is unpaired.
    volume: f64,
}

impl MeshHealth {
    fn of(triangles: &[Triangle]) -> Self {
        let key = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
        let mut edges: std::collections::HashMap<([u64; 3], [u64; 3]), usize> =
            std::collections::HashMap::new();
        let mut volume = 0.0;
        for t in triangles {
            let (a, b, c) = (key(t.v1), key(t.v2), key(t.v3));
            if a == b || b == c || c == a {
                continue;
            }
            for edge in [(a, b), (b, c), (c, a)] {
                *edges.entry(edge).or_default() += 1;
            }
            volume += t.v1.x * (t.v2.y * t.v3.z - t.v2.z * t.v3.y)
                - t.v1.y * (t.v2.x * t.v3.z - t.v2.z * t.v3.x)
                + t.v1.z * (t.v2.x * t.v3.y - t.v2.y * t.v3.x);
        }
        let unpaired_edges = edges
            .iter()
            .filter(|((a, b), count)| **count != 1 || edges.get(&(*b, *a)) != Some(&1))
            .count();
        Self {
            unpaired_edges,
            volume: volume / 6.0,
        }
    }
}

pub(crate) fn convert<R: Read>(
    input: R,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let mut raw_bytes = Vec::new();
    Read::take(input, options.max_input_bytes.saturating_add(1)).read_to_end(&mut raw_bytes)?;

    if raw_bytes.len() as u64 > options.max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "STL file size exceeds maximum limit of {}",
            options.max_input_bytes
        )));
    }

    let triangles = parse_stl(&raw_bytes)?;
    if triangles.is_empty() {
        warnings.push("STL file contains no valid triangles".into());
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut max_z = f64::NEG_INFINITY;

    for tri in &triangles {
        for v in [tri.v1, tri.v2, tri.v3] {
            if v.x < min_x {
                min_x = v.x;
            }
            if v.x > max_x {
                max_x = v.x;
            }
            if v.y < min_y {
                min_y = v.y;
            }
            if v.y > max_y {
                max_y = v.y;
            }
            if v.z < min_z {
                min_z = v.z;
            }
            if v.z > max_z {
                max_z = v.z;
            }
        }
    }

    if min_x >= max_x || min_y >= max_y {
        min_x = 0.0;
        min_y = 0.0;
        max_x = 100.0;
        max_y = 100.0;
        min_z = 0.0;
        max_z = 10.0;
    }

    // Slice at midpoint Z plane
    let slice_z = (min_z + max_z) / 2.0;
    let segments = slice_mesh(&triangles, slice_z);
    let health = MeshHealth::of(&triangles);
    if health.unpaired_edges > 0 {
        warnings.push(format!(
            "STL mesh has {} triangle edge(s) without a matching opposite edge: the mesh is not closed or its triangles are not wound the same way, so it may not print as a solid",
            health.unpaired_edges
        ));
    } else if health.volume < 0.0 {
        warnings.push(
            "STL mesh is closed but its triangles face inward (it is inside out): slicers may refuse it or print it hollow"
                .into(),
        );
    }

    let raw_w = (max_x - min_x).max(1.0);
    let raw_h = (max_y - min_y).max(1.0);
    let margin = (raw_w.max(raw_h) * 0.1).max(10.0);
    let content_w = raw_w + 2.0 * margin;
    let content_h = raw_h + 2.0 * margin;

    let scale = (TARGET_PAGE_LONG_EDGE / content_w.max(content_h)).clamp(0.01, 100.0);
    let page_w = (content_w * scale).max(MIN_PAGE_DIMENSION);
    let page_h = (content_h * scale).max(MIN_PAGE_DIMENSION);

    let mut page = Page::new(1, page_w, page_h, "stl");
    page.title = format!("STL Cross-Section Slice (Z={:.2}mm)", slice_z);
    let size = if triangles.is_empty() {
        String::new()
    } else {
        let mut text = format!(
            " | Size: {:.2} x {:.2} x {:.2} mm",
            max_x - min_x,
            max_y - min_y,
            max_z - min_z
        );
        // Only a closed mesh encloses a volume.
        if health.unpaired_edges == 0 {
            text.push_str(&format!(
                " | Volume: {:.2} cm³",
                health.volume.abs() / 1000.0
            ));
        }
        text
    };

    let map_pt = |x: f64, y: f64| -> (f64, f64) {
        let sx = (x - min_x + margin) * scale;
        let sy = (max_y - y + margin) * scale; // Y inverted for SVG
        (sx, sy)
    };

    // Dark engineering blueprint background
    page.nodes.push(Node::Path {
        id: "slice-background".into(),
        d: format!(
            "M 0 0 L {} 0 L {} {} L 0 {} Z",
            fmt_coord(page_w),
            fmt_coord(page_w),
            fmt_coord(page_h),
            fmt_coord(page_h)
        ),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#0f172a"), // Slate 900
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            semantic_role: "stl:background".into(),
            ..Default::default()
        },
    });

    let contours = link_segments(segments);

    let stroke_slice = Stroke {
        paint: Paint::solid("#38bdf8"), // Sky blue
        width: 1.75,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        dash_array: Vec::new(),
        dash_offset: 0.0,
    };

    // Closed loops go into one path filled even-odd, so a loop inside
    // another (the hole of a tube, the inside of a hollow part) shows as a
    // hole. Chains that do not close mean the mesh is not closed at this
    // height; they are drawn as lines only and reported.
    let mut closed_d = String::new();
    let mut open_nodes = Vec::new();
    for poly in contours.iter().filter(|poly| poly.len() >= 2) {
        let closed = is_closed_loop(poly);
        let points = if closed {
            &poly[..poly.len() - 1]
        } else {
            &poly[..]
        };
        let mut d = String::new();
        for (idx, pt) in points.iter().enumerate() {
            let p = map_pt(pt.0, pt.1);
            if idx == 0 {
                d.push_str(&format!("M {} {}", fmt_coord(p.0), fmt_coord(p.1)));
            } else {
                d.push_str(&format!(" L {} {}", fmt_coord(p.0), fmt_coord(p.1)));
            }
        }
        if closed {
            d.push_str(" Z");
            if !closed_d.is_empty() {
                closed_d.push(' ');
            }
            closed_d.push_str(&d);
        } else {
            open_nodes.push(Node::Path {
                id: String::new(),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid("#f59e0b"), // Amber: not a closed outline
                    dash_array: vec![6.0, 4.0],
                    ..stroke_slice.clone()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            });
        }
    }

    if !closed_d.is_empty() {
        page.nodes.push(Node::Group {
            id: "slice-contours".into(),
            nodes: vec![Node::Path {
                id: String::new(),
                d: closed_d,
                fill_rule: "evenodd".into(),
                fill: Paint::solid("#0284c7"), // Cyan 600
                stroke: stroke_slice.clone(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta::default(),
            }],
            transform: IDENTITY,
            opacity: 0.85,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: "stl:slice".into(),
                ..Default::default()
            },
        });
    }

    if !open_nodes.is_empty() {
        warnings.push(format!(
            "STL cross-section at Z={slice_z:.2} has {} open outline(s): the mesh is not closed at this height, so they are drawn as dashed lines without fill",
            open_nodes.len()
        ));
        page.nodes.push(Node::Group {
            id: "slice-open-outlines".into(),
            nodes: open_nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                semantic_role: "stl:slice-open".into(),
                ..Default::default()
            },
        });
    }

    // Annotation text (Slice height & triangle count)
    page.nodes.push(Node::Text {
        id: "slice-label".into(),
        x: 20.0,
        y: page_h - 20.0,
        runs: vec![TextRun {
            text: format!(
                "STL Slicer | Z-Height: {:.2} mm | Triangles: {}{size}",
                slice_z,
                triangles.len()
            ),
            font_family: "monospace, monospace".into(),
            font_size: 14.0,
            bold: true,
            italic: false,
            fill: Paint::solid("#94a3b8"),
            baseline_shift: 0.0,
            glyph_x_offsets: Vec::new(),
            target_advance: None,
            underline: false,
            line_through: false,
            ..TextRun::default()
        }],
        anchor: TextAnchor::Start,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta::default(),
    });

    sink.consume(page)?;
    Ok(warnings)
}

/// The triangles of an ASCII or binary STL file as vertex triples, for
/// callers outside this module (the fabrication read-back check).
pub(crate) fn read_triangles(bytes: &[u8]) -> Result<Vec<[[f64; 3]; 3]>> {
    Ok(parse_stl(bytes)?
        .into_iter()
        .map(|t| [t.v1, t.v2, t.v3].map(|v| [v.x, v.y, v.z]))
        .collect())
}

fn parse_stl(bytes: &[u8]) -> Result<Vec<Triangle>> {
    let raw = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(rest) => rest,
        None => bytes,
    };

    // Check if exact binary STL: header of 80 bytes + 4-byte count + 50 bytes per triangle
    if raw.len() >= 84 {
        let count_bytes: [u8; 4] = raw[80..84].try_into().unwrap_or([0, 0, 0, 0]);
        let tri_count = u32::from_le_bytes(count_bytes) as usize;
        if raw.len() == 84 + tri_count * 50 {
            return parse_binary_stl(raw);
        }
    }

    let leading = raw
        .iter()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(16)
        .copied()
        .collect::<Vec<_>>();
    let starts_solid = leading.starts_with(b"solid") || leading.starts_with(b"SOLID");
    let has_facet = raw
        .windows(5)
        .take(4096)
        .any(|w| w.eq_ignore_ascii_case(b"facet"));

    if starts_solid && has_facet {
        parse_ascii_stl(raw)
    } else {
        parse_binary_stl(raw)
    }
}

fn parse_ascii_stl(bytes: &[u8]) -> Result<Vec<Triangle>> {
    let mut triangles = Vec::new();
    let mut reader = BufReader::new(bytes);
    let mut vertices = Vec::with_capacity(3);
    let mut line_buf = Vec::new();

    loop {
        line_buf.clear();
        let bytes_read = reader.read_until(b'\n', &mut line_buf)?;
        if bytes_read == 0 {
            break;
        }
        let line = match std::str::from_utf8(&line_buf) {
            Ok(s) => s.to_string(),
            Err(_) => line_buf.iter().map(|&b| b as char).collect::<String>(),
        };
        let trimmed = line.trim();
        if trimmed.starts_with("vertex") {
            let mut fields = trimmed.split_whitespace();
            let token = fields.next();
            if token != Some("vertex") {
                continue;
            }
            let parsed = (
                fields
                    .next()
                    .and_then(crate::cad::dxf::geometry::parse_cad_float),
                fields
                    .next()
                    .and_then(crate::cad::dxf::geometry::parse_cad_float),
                fields
                    .next()
                    .and_then(crate::cad::dxf::geometry::parse_cad_float),
            );
            if let (Some(x), Some(y), Some(z)) = parsed {
                vertices.push(Vec3 { x, y, z });
                if vertices.len() == 3 {
                    triangles.push(Triangle {
                        v1: vertices[0],
                        v2: vertices[1],
                        v3: vertices[2],
                    });
                    vertices.clear();
                    if triangles.len() >= MAX_STL_TRIANGLES {
                        break;
                    }
                }
            }
        }
    }

    Ok(triangles)
}

fn parse_binary_stl(bytes: &[u8]) -> Result<Vec<Triangle>> {
    if bytes.len() < 84 {
        return Ok(Vec::new());
    }

    let count_bytes: [u8; 4] = bytes[80..84].try_into().unwrap_or([0, 0, 0, 0]);
    let tri_count = (u32::from_le_bytes(count_bytes) as usize).min(MAX_STL_TRIANGLES);

    let mut triangles = Vec::with_capacity(tri_count.min(100_000));
    let mut offset = 84;

    for _ in 0..tri_count {
        if offset + 50 > bytes.len() {
            break;
        }

        let read_f32 = |pos: usize| -> f64 {
            let slice: [u8; 4] = bytes[pos..pos + 4].try_into().unwrap_or([0, 0, 0, 0]);
            f32::from_le_bytes(slice) as f64
        };

        // Skip normal (12 bytes)
        let v1 = Vec3 {
            x: read_f32(offset + 12),
            y: read_f32(offset + 16),
            z: read_f32(offset + 20),
        };
        let v2 = Vec3 {
            x: read_f32(offset + 24),
            y: read_f32(offset + 28),
            z: read_f32(offset + 32),
        };
        let v3 = Vec3 {
            x: read_f32(offset + 36),
            y: read_f32(offset + 40),
            z: read_f32(offset + 44),
        };

        triangles.push(Triangle { v1, v2, v3 });
        offset += 50;
    }

    Ok(triangles)
}

/// Slices a 3D triangle mesh with a horizontal plane Z = slice_z.
///
/// Each vertex is put on one side of the plane: below when `z < slice_z`,
/// above otherwise, so a vertex lying exactly on the plane counts as above.
/// An edge is cut only when its ends are on different sides, and its cut
/// point is computed from the lower end to the upper one, so the two
/// triangles that share an edge get the same point bit for bit. A triangle
/// therefore gives either no cut or exactly one segment, and an edge or a
/// face lying in the plane is not drawn twice by the triangles on both sides.
fn slice_mesh(triangles: &[Triangle], slice_z: f64) -> Vec<((f64, f64), (f64, f64))> {
    let mut segments = Vec::new();

    for tri in triangles {
        let edges = [(tri.v1, tri.v2), (tri.v2, tri.v3), (tri.v3, tri.v1)];
        let mut pts = Vec::with_capacity(2);

        for (a, b) in edges {
            let a_below = a.z < slice_z;
            let b_below = b.z < slice_z;
            if a_below == b_below {
                continue;
            }
            let (lo, hi) = if a_below { (a, b) } else { (b, a) };
            let t = (slice_z - lo.z) / (hi.z - lo.z);
            if !t.is_finite() {
                continue;
            }
            pts.push((lo.x + t * (hi.x - lo.x), lo.y + t * (hi.y - lo.y)));
        }

        if pts.len() == 2
            && ((pts[0].0 - pts[1].0).abs() > 1e-7 || (pts[0].1 - pts[1].1).abs() > 1e-7)
        {
            segments.push((pts[0], pts[1]));
        }
    }

    segments
}

/// Connects loose line segments into closed/continuous 2D polylines.
fn link_segments(segments: Vec<((f64, f64), (f64, f64))>) -> Vec<Vec<(f64, f64)>> {
    let mut polylines = Vec::new();
    const EPS: f64 = 1e-4;
    const EPS_SCALE: f64 = 1.0 / EPS;

    if segments.is_empty() {
        return polylines;
    }

    fn endpoint_key(p: (f64, f64)) -> (i64, i64) {
        if !p.0.is_finite() || !p.1.is_finite() {
            return (i64::MIN, i64::MIN);
        }
        (
            ((p.0 * EPS_SCALE).round() as i64),
            ((p.1 * EPS_SCALE).round() as i64),
        )
    }

    let mut point_to_segments: HashMap<(i64, i64), Vec<(usize, bool)>> =
        HashMap::with_capacity(segments.len() * 2);
    let mut used = vec![false; segments.len()];
    let mut remaining = segments.len();

    for (idx, &(p1, p2)) in segments.iter().enumerate() {
        point_to_segments
            .entry(endpoint_key(p1))
            .or_default()
            .push((idx, false));
        point_to_segments
            .entry(endpoint_key(p2))
            .or_default()
            .push((idx, true));
    }

    while remaining > 0 {
        let start_idx = used.iter().position(|&used| !used);
        let Some(start_idx) = start_idx else { break };

        let (p1, p2) = segments[start_idx];
        used[start_idx] = true;
        remaining -= 1;
        let mut poly = vec![p1, p2];

        let mut extended = true;
        while extended {
            extended = false;
            let last_pt = *poly.last().unwrap();
            let key = endpoint_key(last_pt);

            let Some(bucket) = point_to_segments.get_mut(&key) else {
                continue;
            };

            while let Some((seg_idx, reversed)) = bucket.pop() {
                if used[seg_idx] {
                    continue;
                }

                let (s1, s2) = segments[seg_idx];
                let next_pt = if reversed { s1 } else { s2 };
                poly.push(next_pt);
                used[seg_idx] = true;
                remaining -= 1;
                extended = true;
                break;
            }
        }

        // A chain that did not close may also continue before its first
        // point (the slice of an open mesh); follow it backwards too.
        if endpoint_key(poly[0]) != endpoint_key(*poly.last().unwrap()) {
            let mut front = Vec::new();
            let mut current = poly[0];
            loop {
                let Some(bucket) = point_to_segments.get_mut(&endpoint_key(current)) else {
                    break;
                };
                let mut next = None;
                while let Some((seg_idx, reversed)) = bucket.pop() {
                    if used[seg_idx] {
                        continue;
                    }
                    let (s1, s2) = segments[seg_idx];
                    used[seg_idx] = true;
                    remaining -= 1;
                    next = Some(if reversed { s1 } else { s2 });
                    break;
                }
                let Some(point) = next else { break };
                front.push(point);
                current = point;
            }
            if !front.is_empty() {
                front.reverse();
                front.extend(poly);
                poly = front;
            }
        }

        polylines.push(poly);
    }

    polylines
}

/// Whether a linked polyline comes back to where it started.
fn is_closed_loop(poly: &[(f64, f64)]) -> bool {
    poly.len() >= 4 && {
        let (a, b) = (poly[0], poly[poly.len() - 1]);
        (a.0 - b.0).abs() <= 1e-4 && (a.1 - b.1).abs() <= 1e-4
    }
}

fn fmt_coord(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let rounded = (v * 1000.0).round() / 1000.0;
    if rounded.fract().abs() < 1e-6 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct DummySink(pub Vec<Page>);
    impl PageConsumer for DummySink {
        fn consume(&mut self, page: Page) -> Result<()> {
            self.0.push(page);
            Ok(())
        }
    }

    #[test]
    fn parses_and_slices_ascii_stl() {
        let stl_text = r#"solid cube
  facet normal 0 0 1
    outer loop
      vertex 0 0 10
      vertex 50 0 10
      vertex 50 50 10
    endloop
  endfacet
  facet normal 0 0 1
    outer loop
      vertex 0 0 10
      vertex 50 50 10
      vertex 0 50 10
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 50 0 0
      vertex 50 0 10
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 50 0 10
      vertex 0 0 10
    endloop
  endfacet
endsolid cube
"#;
        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(stl_text), &options, &mut sink).expect("convert stl");
        // Only the top and one side: neither the mesh nor the cut through
        // the side is closed.
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("may not print as a solid"),
            "{warnings:?}"
        );
        assert!(warnings[1].contains("open outline"), "{warnings:?}");
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert_eq!(page.source_format, "stl");
        assert!(page.nodes.len() >= 2);
    }

    #[test]
    fn links_segments_without_front_remove_regression() {
        let segments = vec![
            ((0.0, 0.0), (1.0, 0.0)),
            ((1.0, 0.0), (1.0, 1.0)),
            ((1.0, 1.0), (0.0, 1.0)),
            ((0.0, 1.0), (0.0, 0.0)),
        ];
        let polylines = link_segments(segments);
        assert_eq!(polylines.len(), 1);
        assert_eq!(polylines[0].len(), 5);
        assert_eq!(polylines[0][0], polylines[0][4]);
    }

    #[test]
    fn links_disconnected_segments_in_batch() {
        let segments = vec![
            ((0.0, 0.0), (1.0, 0.0)),
            ((2.0, 0.0), (3.0, 0.0)),
            ((1.0, 0.0), (1.0, 1.0)),
            ((2.0, 1.0), (3.0, 1.0)),
        ];
        let polylines = link_segments(segments);
        assert_eq!(polylines.len(), 3);
        let mut lengths: Vec<_> = polylines.iter().map(|poly| poly.len()).collect();
        lengths.sort_unstable();
        assert_eq!(lengths, vec![2, 2, 3]);
    }

    #[test]
    fn parses_stl_with_bom_and_non_utf8_solid_name() {
        let mut stl_bytes = Vec::new();
        // UTF-8 BOM
        stl_bytes.extend_from_slice(b"\xEF\xBB\xBF");
        // solid name with non-UTF8 byte (0xE4 for German ä in Gehäuse)
        stl_bytes.extend_from_slice(b"solid Geh\xE4use\n");
        stl_bytes.extend_from_slice(b"  facet normal 0 0 1\n");
        stl_bytes.extend_from_slice(b"    outer loop\n");
        stl_bytes.extend_from_slice(b"      vertex 0 0 0\n");
        stl_bytes.extend_from_slice(b"      vertex 10 0 0\n");
        stl_bytes.extend_from_slice(b"      vertex 0 10 0\n");
        stl_bytes.extend_from_slice(b"    endloop\n");
        stl_bytes.extend_from_slice(b"  endfacet\n");
        stl_bytes.extend_from_slice(b"endsolid Geh\xE4use\n");

        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings = convert(Cursor::new(stl_bytes), &options, &mut sink).expect("convert stl");
        // One loose triangle: read, and reported as not closed.
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("may not print as a solid"),
            "{warnings:?}"
        );
        assert_eq!(sink.0.len(), 1);
    }

    #[test]
    fn parses_binary_stl_with_solid_header_text() {
        // Binary STL where 80-byte header starts with "solid " (very common from CAD tools)
        let mut bin_stl = vec![0u8; 84 + 50]; // 1 triangle
        let header = b"solid generated by CAD exporter";
        bin_stl[..header.len()].copy_from_slice(header);
        // triangle count = 1
        bin_stl[80..84].copy_from_slice(&1u32.to_le_bytes());
        // Normal = (0, 0, 1)
        bin_stl[92..96].copy_from_slice(&1.0f32.to_le_bytes()); // normal.z
        // Vertex 1: (0, 0, 5)
        bin_stl[104..108].copy_from_slice(&5.0f32.to_le_bytes());
        // Vertex 2: (10, 0, 5)
        bin_stl[108..112].copy_from_slice(&10.0f32.to_le_bytes());
        bin_stl[116..120].copy_from_slice(&5.0f32.to_le_bytes());
        // Vertex 3: (0, 10, 5)
        bin_stl[124..128].copy_from_slice(&10.0f32.to_le_bytes());
        bin_stl[128..132].copy_from_slice(&5.0f32.to_le_bytes());

        let mut sink = DummySink(Vec::new());
        let options = ConvertOptions::default();
        let warnings =
            convert(Cursor::new(bin_stl), &options, &mut sink).expect("convert binary stl");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("may not print as a solid"),
            "{warnings:?}"
        );
        assert_eq!(sink.0.len(), 1);
    }

    fn v(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3 { x, y, z }
    }

    /// The four walls of an axis-aligned box split at `z_mid`, so a ring of
    /// vertices lies exactly on the midpoint plane, plus top and bottom.
    fn box_split_at(x1: f64, y1: f64, z1: f64, z_mid: f64) -> Vec<Triangle> {
        let corners = [(0.0, 0.0), (x1, 0.0), (x1, y1), (0.0, y1)];
        let mut tris = Vec::new();
        for (a, b) in [(0.0, z_mid), (z_mid, z1)] {
            for i in 0..4 {
                let p = corners[i];
                let q = corners[(i + 1) % 4];
                tris.push(Triangle {
                    v1: v(p.0, p.1, a),
                    v2: v(q.0, q.1, a),
                    v3: v(q.0, q.1, b),
                });
                tris.push(Triangle {
                    v1: v(p.0, p.1, a),
                    v2: v(q.0, q.1, b),
                    v3: v(p.0, p.1, b),
                });
            }
        }
        // The top faces up and the bottom down: a closed box wound outward.
        for (z, up) in [(0.0, false), (z1, true)] {
            let (p, q) = if up {
                (v(x1, 0.0, z), v(0.0, y1, z))
            } else {
                (v(0.0, y1, z), v(x1, 0.0, z))
            };
            tris.push(Triangle {
                v1: v(0.0, 0.0, z),
                v2: p,
                v3: v(x1, y1, z),
            });
            tris.push(Triangle {
                v1: v(0.0, 0.0, z),
                v2: v(x1, y1, z),
                v3: q,
            });
        }
        tris
    }

    fn binary_stl(triangles: &[Triangle]) -> Vec<u8> {
        let mut out = vec![0u8; 80];
        out.extend_from_slice(&(triangles.len() as u32).to_le_bytes());
        for t in triangles {
            out.extend_from_slice(&[0u8; 12]);
            for p in [t.v1, t.v2, t.v3] {
                for c in [p.x, p.y, p.z] {
                    out.extend_from_slice(&(c as f32).to_le_bytes());
                }
            }
            out.extend_from_slice(&[0, 0]);
        }
        out
    }

    fn slice_path(page: &Page) -> Option<String> {
        page.nodes.iter().find_map(|node| match node {
            Node::Group { id, nodes, .. } if id == "slice-contours" => match &nodes[0] {
                Node::Path { d, fill_rule, .. } => {
                    assert_eq!(fill_rule, "evenodd");
                    Some(d.clone())
                }
                _ => None,
            },
            _ => None,
        })
    }

    fn label_of(page: &Page) -> String {
        page.nodes
            .iter()
            .find_map(|node| match node {
                Node::Text { id, runs, .. } if id == "slice-label" => {
                    Some(runs.iter().map(|run| run.text.as_str()).collect())
                }
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_closed_mesh_gives_its_volume_and_an_inside_out_one_is_reported() {
        let tris = box_split_at(30.0, 20.0, 10.0, 5.0);
        let health = MeshHealth::of(&tris);
        assert_eq!(health.unpaired_edges, 0);
        assert!((health.volume - 6000.0).abs() < 1e-6, "{}", health.volume);
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(binary_stl(&tris)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(label_of(&sink.0[0]).ends_with("| Volume: 6.00 cm³"));

        let inside_out: Vec<Triangle> = tris
            .iter()
            .map(|t| Triangle {
                v1: t.v1,
                v2: t.v3,
                v3: t.v2,
            })
            .collect();
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(binary_stl(&inside_out)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("inside out"), "{warnings:?}");

        let open = &tris[..tris.len() - 2];
        let mut sink = DummySink(Vec::new());
        convert(
            Cursor::new(binary_stl(open)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(!label_of(&sink.0[0]).contains("Volume"));
    }

    #[test]
    fn a_vertex_ring_on_the_slice_plane_gives_each_edge_once() {
        let tris = box_split_at(30.0, 20.0, 10.0, 5.0);
        let segments = slice_mesh(&tris, 5.0);
        assert_eq!(segments.len(), 4, "{segments:?}");
        let loops = link_segments(segments);
        assert_eq!(loops.len(), 1);
        assert!(is_closed_loop(&loops[0]));
        assert_eq!(loops[0].len(), 5);

        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(binary_stl(&tris)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let d = slice_path(&sink.0[0]).expect("a filled cross-section");
        // One outline, four corners, not walked twice (which even-odd would
        // leave unfilled).
        assert_eq!(d.matches('M').count(), 1, "{d}");
        assert_eq!(d.matches('L').count(), 3, "{d}");
    }

    #[test]
    fn a_tube_is_drawn_with_its_hole() {
        let mut tris = Vec::new();
        let n = 24;
        let ring = |r: f64, i: usize, z: f64| {
            let a = std::f64::consts::TAU * i as f64 / n as f64;
            v(r * a.cos(), r * a.sin(), z)
        };
        for i in 0..n {
            let j = (i + 1) % n;
            for (z0, z1) in [(0.0, 5.0), (5.0, 10.0)] {
                for (r, flip) in [(20.0, false), (12.0, true)] {
                    let (a0, b0, a1, b1) = (
                        ring(r, i, z0),
                        ring(r, j, z0),
                        ring(r, i, z1),
                        ring(r, j, z1),
                    );
                    let (p, q, pp, qq) = if flip {
                        (b0, a0, b1, a1)
                    } else {
                        (a0, b0, a1, b1)
                    };
                    tris.push(Triangle {
                        v1: p,
                        v2: q,
                        v3: qq,
                    });
                    tris.push(Triangle {
                        v1: p,
                        v2: qq,
                        v3: pp,
                    });
                }
            }
            // The top faces up and the bottom down, so the tube is closed
            // and wound outward.
            for (z, up) in [(0.0, false), (10.0, true)] {
                let (a, b, c, d) = (
                    ring(20.0, i, z),
                    ring(20.0, j, z),
                    ring(12.0, j, z),
                    ring(12.0, i, z),
                );
                let quad = if up { [a, b, c, d] } else { [a, d, c, b] };
                tris.push(Triangle {
                    v1: quad[0],
                    v2: quad[1],
                    v3: quad[2],
                });
                tris.push(Triangle {
                    v1: quad[0],
                    v2: quad[2],
                    v3: quad[3],
                });
            }
        }
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(binary_stl(&tris)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let page = &sink.0[0];
        let d = slice_path(page).expect("a filled cross-section");
        // Outer ring and hole in the same even-odd path.
        assert_eq!(d.matches('M').count(), 2, "{d}");
        assert_eq!(d.matches('Z').count(), 2, "{d}");
        let label = page
            .nodes
            .iter()
            .find_map(|node| match node {
                Node::Text { runs, .. } => Some(runs[0].text.clone()),
                _ => None,
            })
            .unwrap();
        assert!(label.contains("Size: 40.00 x 40.00 x 10.00 mm"), "{label}");
    }

    #[test]
    fn an_open_mesh_is_drawn_as_lines_and_reported() {
        // The box without one of its four walls.
        let tris: Vec<Triangle> = box_split_at(30.0, 20.0, 10.0, 7.0)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !matches!(i, 2 | 3 | 10 | 11))
            .map(|(_, t)| t)
            .collect();
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(binary_stl(&tris)),
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("may not print as a solid"),
            "{warnings:?}"
        );
        assert!(warnings[1].contains("1 open outline"), "{warnings:?}");
        let page = &sink.0[0];
        assert!(slice_path(page).is_none());
        let open = page
            .nodes
            .iter()
            .find_map(|node| match node {
                Node::Group { id, nodes, .. } if id == "slice-open-outlines" => Some(nodes),
                _ => None,
            })
            .expect("open outlines group");
        assert_eq!(open.len(), 1);
        match &open[0] {
            Node::Path { d, fill, .. } => {
                assert!(!d.contains('Z'), "{d}");
                assert!(matches!(fill, Paint::None));
                // Three walls of two triangles each: one chain of seven
                // points from one open end to the other.
                assert_eq!(d.matches('M').count(), 1, "{d}");
                assert_eq!(d.matches('L').count(), 6, "{d}");
            }
            other => panic!("{other:?}"),
        }
    }
}
