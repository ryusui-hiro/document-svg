//! DXF document conversion to Page IR.
//!
//! [`reader`] reads the file, [`entities`] its entity records. `collect`
//! expands the block references and settles the color, line type and weight
//! of everything; `sheet` draws the result on a page.

mod acis;
mod beside;
pub(crate) mod binary;
mod collect;
mod curve;
mod entities;
pub mod geometry;
mod hatch;
mod linetype;
mod objects;
mod order;
pub mod plot_style;
pub(crate) mod polyline;
mod proxy;
pub mod reader;
pub mod shape_file;
mod sheet;
mod text;
pub mod types;
pub mod writer;

use std::io::BufRead;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::Result;
use crate::ir::{ClipPath, IDENTITY, Matrix, Node, Page, SourceMeta, SourceSpace, compose};

use self::collect::{Collector, Findings, Item, MAX_BLOCK_EXPANSIONS, MAX_BLOCK_RECURSION};
use self::geometry::BBox;
use self::sheet::{Painter, Scale, layer_groups, rectangle_path};
use self::types::{DxfDocument, Entity, Layout, Viewport};

const TARGET_PAGE_LONG_EDGE: f64 = 1200.0;
const MIN_PAGE_DIMENSION: f64 = 400.0;
/// In millimetres.
const A3_LONG_EDGE: f64 = 420.0;
const POINTS_PER_MILLIMETRE: f64 = 72.0 / 25.4;
/// The size of a point marker against the height of the page, for a drawing
/// that leaves it to AutoCAD.
const POINT_MARKER_SHARE: f64 = 0.05;

pub(crate) fn convert<R: BufRead>(
    reader: R,
    folder: Option<&Path>,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    let mut doc = reader::parse_with_warnings(reader, &mut warnings)?;
    if let Some(folder) = folder {
        beside::load(&mut doc, folder, options.max_input_bytes, &mut warnings);
    }
    beside::fill_shapes(&mut doc);

    sink.consume(render_dxf_to_page(&doc, &mut warnings)?)?;
    let mut number = 1;
    for layout in &doc.layouts {
        if let Some(page) = render_layout(&doc, layout, number + 1, &mut warnings) {
            number += 1;
            sink.consume(page)?;
        }
    }

    Ok(warnings)
}

/// Renders a parsed DXF document into an IR [`Page`]: its model space, seen
/// from above and fitted to the page.
pub fn render_dxf_to_page(doc: &DxfDocument, warnings: &mut Vec<String>) -> Result<Page> {
    let mut collector = Collector::new(doc, doc.plot_style.as_deref());
    collector.collect(&doc.entities);
    let items = std::mem::take(&mut collector.items);

    let mut bbox = bounds(&items);
    if !bbox.is_valid() {
        // Fallback bounding box if document has no visible geometry
        bbox.min_x = 0.0;
        bbox.min_y = 0.0;
        bbox.max_x = 800.0;
        bbox.max_y = 600.0;
        warnings.push(
            "DXF document contains no valid 2D visible bounds; using default viewport".into(),
        );
    }

    let raw_w = bbox.width();
    let raw_h = bbox.height();
    // Add 5% margin around content
    let long = raw_w.max(raw_h);
    let margin = if long > 0.0 { long * 0.05 } else { 10.0 };
    let content_w = raw_w + 2.0 * margin;
    let content_h = raw_h + 2.0 * margin;

    // Normalize to target page dimension (preserving aspect ratio)
    let scale = TARGET_PAGE_LONG_EDGE / content_w.max(content_h);
    let page_w = (content_w * scale).max(MIN_PAGE_DIMENSION);
    let page_h = (content_h * scale).max(MIN_PAGE_DIMENSION);

    let mut page = Page::new(1, page_w, page_h, "dxf");
    page.title = "CAD Drawing".into();
    // Model x to the right, model y up, onto page points with y down.
    let to_page = [
        scale,
        0.0,
        0.0,
        -scale,
        (margin - bbox.min_x) * scale,
        (bbox.max_y + margin) * scale,
    ];
    page.source_space = Some(SourceSpace {
        name: "dxf-model-space".into(),
        unit: "drawing-unit".into(),
        to_page,
        visible_box: Some([
            bbox.min_x - margin,
            bbox.max_y + margin - page_h / scale,
            bbox.min_x - margin + page_w / scale,
            bbox.max_y + margin,
        ]),
        rotation: 0,
    });

    // Line weights are millimetres of paper. The drawing stands for a sheet
    // of the paper it is plotted on, or of the size of its border, or of A3
    // where nothing tells.
    let paper = doc
        .plot_paper
        .or_else(|| drawn_paper(raw_w, raw_h))
        .unwrap_or(A3_LONG_EDGE);
    let weight = ((TARGET_PAGE_LONG_EDGE - 2.0 * margin * scale) / paper).clamp(0.5, 12.0);
    let scale = Scale {
        matrix: to_page,
        pattern: scale * doc.linetype_scale,
        weight,
        point_mode: doc.point_mode,
        point_size: point_size(doc, scale, page_h),
        frame: [0.0, 0.0, page_w, page_h],
    };
    let mut painter = Painter::new(doc, &mut collector.fonts);
    page.nodes = layer_groups(&items, &scale, "", &mut painter);
    page.clips.append(&mut painter.clips);
    let unknown_shapes = painter.unknown_shapes;
    report(doc, &collector, unknown_shapes, warnings);
    Ok(page)
}

/// The longer edge of the ISO sheet whose edges are drawn around the
/// drawing, at one of the usual scales: 42000 by 29700 is an A3 at 1:100.
/// `None` where two sheets fit, as an A4 at 1:100 and an A2 at 1:50 do.
fn drawn_paper(width: f64, height: f64) -> Option<f64> {
    const SHEETS: [(f64, f64); 5] = [
        (1189.0, 841.0),
        (841.0, 594.0),
        (594.0, 420.0),
        (420.0, 297.0),
        (297.0, 210.0),
    ];
    let (long, short) = (width.max(height), width.min(height));
    let is_near = |drawn: f64, sheet: f64| (drawn / sheet - 1.0).abs() < 5e-4;
    let mut fitting = SHEETS.iter().filter(|(sheet_long, sheet_short)| {
        (0..4)
            .flat_map(|power| [1.0, 2.0, 2.5, 3.0, 5.0].map(|step| step * 10_f64.powi(power)))
            .any(|scale| is_near(long, sheet_long * scale) && is_near(short, sheet_short * scale))
    });
    match (fitting.next(), fitting.next()) {
        (Some((long, _)), None) => Some(*long),
        _ => None,
    }
}

fn point_size(doc: &DxfDocument, scale: f64, page_height: f64) -> f64 {
    if doc.point_size > 0.0 {
        doc.point_size * scale
    } else if doc.point_size < 0.0 {
        page_height * (-doc.point_size / 100.0).min(1.0)
    } else {
        page_height * POINT_MARKER_SHARE
    }
}

fn bounds(items: &[Item]) -> BBox {
    let mut bbox = BBox::new();
    for item in items {
        item.add_to(&mut bbox);
    }
    bbox
}

/// Renders a paper space sheet at the size of its paper, with what its
/// viewports show of model space. `None` for a sheet with nothing of its
/// own: AutoCAD puts empty ones in every drawing.
fn render_layout(
    doc: &DxfDocument,
    layout: &Layout,
    number: usize,
    warnings: &mut Vec<String>,
) -> Option<Page> {
    let has_own = layout
        .entities
        .iter()
        .any(|entity| !matches!(entity, Entity::Viewport { .. }));
    if !has_own {
        return None;
    }
    let mut collector = Collector::new(doc, layout.plot_style.as_deref());
    collector.collect(&layout.entities);
    let items = std::mem::take(&mut collector.items);
    let bbox = bounds(&items);
    if !bbox.is_valid() {
        return None;
    }
    let units = if layout.inches {
        72.0
    } else {
        POINTS_PER_MILLIMETRE
    };
    // The paper, unless the file does not say how large it is or the sheet
    // is drawn at another scale than its paper.
    let on_paper = layout.limits.filter(|[x0, y0, x1, y1]| {
        let (w, h) = (x1 - x0, y1 - y0);
        bbox.min_x >= x0 - w * 0.1
            && bbox.min_y >= y0 - h * 0.1
            && bbox.max_x <= x1 + w * 0.1
            && bbox.max_y <= y1 + h * 0.1
            && (100.0..=20_000.0).contains(&(w.max(h) * units))
    });
    let (area, scale) = match on_paper {
        Some(area) => (area, units),
        None => {
            let long = bbox.width().max(bbox.height());
            let margin = if long > 0.0 { long * 0.02 } else { 10.0 };
            (
                [
                    bbox.min_x - margin,
                    bbox.min_y - margin,
                    bbox.max_x + margin,
                    bbox.max_y + margin,
                ],
                TARGET_PAGE_LONG_EDGE / (long + 2.0 * margin),
            )
        }
    };
    let (page_w, page_h) = ((area[2] - area[0]) * scale, (area[3] - area[1]) * scale);
    let mut page = Page::new(number, page_w, page_h, "dxf");
    page.title.clone_from(&layout.name);
    let to_page = [scale, 0.0, 0.0, -scale, -area[0] * scale, area[3] * scale];
    page.source_space = Some(SourceSpace {
        name: "dxf-paper-space".into(),
        unit: "drawing-unit".into(),
        to_page,
        visible_box: Some(area),
        rotation: 0,
    });
    let weight = if on_paper.is_some() {
        POINTS_PER_MILLIMETRE
    } else {
        TARGET_PAGE_LONG_EDGE / A3_LONG_EDGE
    };
    let paper = Scale {
        matrix: to_page,
        pattern: scale * doc.linetype_scale,
        weight,
        point_mode: doc.point_mode,
        point_size: point_size(doc, scale, page_h),
        frame: [0.0, 0.0, page_w, page_h],
    };

    let mut unknown_shapes = false;
    let mut tilted = false;
    let windows = layout.entities.iter().filter_map(|entity| match entity {
        Entity::Viewport { window, .. } => Some(window),
        _ => None,
    });
    for (index, window) in windows.enumerate() {
        if window.is_tilted {
            tilted = true;
            continue;
        }
        if window.view_height <= 0.0 || window.width <= 0.0 || window.height <= 0.0 {
            continue;
        }
        let shown = collector.collect_for(window);
        let view = view_matrix(window);
        let zoom = window.height / window.view_height;
        let inside = Scale {
            matrix: compose(to_page, view),
            pattern: if doc.paper_linetype_scaling {
                paper.pattern
            } else {
                paper.pattern * zoom
            },
            weight,
            point_mode: doc.point_mode,
            point_size: point_size(doc, scale * zoom, page_h),
            frame: [0.0, 0.0, page_w, page_h],
        };
        let mut painter = Painter::new(doc, &mut collector.fonts);
        let name = format!("viewport-{}", index + 1);
        let nodes = layer_groups(&shown, &inside, &format!("{name}-"), &mut painter);
        page.clips.append(&mut painter.clips);
        unknown_shapes |= painter.unknown_shapes;
        if nodes.is_empty() {
            continue;
        }
        let (x, y) = crate::ir::transform_point(to_page, window.center.0, window.center.1);
        let (w, h) = (window.width * scale / 2.0, window.height * scale / 2.0);
        let clip_id = format!("clip-{name}");
        page.clips.push(ClipPath {
            id: clip_id.clone(),
            d: rectangle_path([x - w, y - h, x + w, y + h]),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        page.nodes.push(Node::Group {
            id: name,
            nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: Some(clip_id),
            meta: SourceMeta {
                semantic_role: "cad:viewport".into(),
                ..Default::default()
            },
        });
    }
    if tilted {
        push_once(
            warnings,
            format!(
                "DXF layout '{}': a viewport that does not look from above is left empty",
                layout.name
            ),
        );
    }
    let mut painter = Painter::new(doc, &mut collector.fonts);
    page.nodes
        .extend(layer_groups(&items, &paper, "", &mut painter));
    page.clips.append(&mut painter.clips);
    let unknown_shapes = unknown_shapes | painter.unknown_shapes;
    report(doc, &collector, unknown_shapes, warnings);
    Some(page)
}

/// From model space to the paper, for one viewport.
fn view_matrix(window: &Viewport) -> Matrix {
    let zoom = window.height / window.view_height;
    let (sin, cos) = geometry::deg_to_rad(window.twist_deg).sin_cos();
    compose(
        [
            zoom * cos,
            zoom * sin,
            -zoom * sin,
            zoom * cos,
            window.center.0,
            window.center.1,
        ],
        [
            1.0,
            0.0,
            0.0,
            1.0,
            -window.view_center.0,
            -window.view_center.1,
        ],
    )
}

fn push_once(warnings: &mut Vec<String>, message: String) {
    if !warnings.contains(&message) {
        warnings.push(message);
    }
}

fn listed<'a>(names: impl IntoIterator<Item = &'a String>) -> String {
    const MOST: usize = 8;
    let names: Vec<&str> = names.into_iter().map(String::as_str).collect();
    let mut text = names[..names.len().min(MOST)].join(", ");
    if names.len() > MOST {
        text.push_str(&format!(" and {} more", names.len() - MOST));
    }
    text
}

/// Says where the page differs from what AutoCAD shows.
fn report(
    doc: &DxfDocument,
    collector: &Collector<'_>,
    unknown_shapes: bool,
    warnings: &mut Vec<String>,
) {
    let Findings {
        nested_too_deep,
        out_of_budget,
        dense_hatches,
        undefined_hatches,
        bare_dimensions,
        external_blocks,
        missing_pictures,
        unplotted_layers,
        gradients,
        malformed_stack,
    } = &collector.findings;
    let mut say = |applies: bool, message: String| {
        if applies {
            push_once(warnings, message);
        }
    };
    say(
        *nested_too_deep,
        format!(
            "DXF blocks are nested more than {MAX_BLOCK_RECURSION} levels deep; deeper block contents are omitted"
        ),
    );
    say(
        *out_of_budget,
        format!(
            "DXF block references expand to more than {MAX_BLOCK_EXPANSIONS} entities; later block contents are omitted"
        ),
    );
    say(
        *malformed_stack,
        "DXF malformed text stack was left as literal text".into(),
    );
    if !doc.not_drawn.is_empty() {
        let kinds: Vec<String> = doc
            .not_drawn
            .iter()
            .map(|(kind, count)| format!("{kind} ({count})"))
            .collect();
        say(
            !kinds.is_empty(),
            format!(
                "DXF entities of these types are not drawn: {}",
                listed(&kinds)
            ),
        );
    }
    say(
        !missing_pictures.is_empty(),
        format!(
            "DXF pictures were not found beside the drawing, or are of a kind that is not read, and are left out: {}",
            listed(missing_pictures)
        ),
    );
    say(
        !collector.fonts.replaced.is_empty(),
        format!(
            "AutoCAD shape fonts ({}) are replaced by a sans-serif font of the same height and width; the letters look different",
            listed(&collector.fonts.replaced)
        ),
    );
    say(
        *dense_hatches > 0,
        format!(
            "DXF hatch patterns too dense to draw are shown as a lighter fill: {dense_hatches}"
        ),
    );
    say(
        !undefined_hatches.is_empty(),
        format!(
            "DXF hatch patterns the file does not define are not drawn: {}",
            listed(undefined_hatches)
        ),
    );
    say(
        *gradients,
        "DXF gradient fills are approximated; the light may fall differently".into(),
    );
    say(
        *bare_dimensions > 0,
        format!(
            "DXF dimensions without their drawn block show at most their text: {bare_dimensions}"
        ),
    );
    say(
        !external_blocks.is_empty(),
        format!(
            "DXF external references were not found beside the drawing as DXF files and are missing: {}",
            listed(external_blocks)
        ),
    );
    say(
        !unplotted_layers.is_empty(),
        format!(
            "DXF layers set not to be plotted are left out: {}",
            listed(unplotted_layers)
        ),
    );
    let unknown_tables = doc
        .plot_tables
        .iter()
        .filter(|(_, table)| table.is_none())
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    say(
        !unknown_tables.is_empty(),
        format!(
            "DXF drawing is plotted with plot styles that were not found beside it as .ctb files ({}); the colors and line weights are those of the drawing",
            listed(unknown_tables.iter().copied())
        ),
    );
    say(
        unknown_shapes,
        "DXF line types repeat shapes from a shape file that is not read; their lines are drawn without the shapes".into(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;
    use std::io::Cursor;

    struct DummySink(pub Vec<Page>);
    impl PageConsumer for DummySink {
        fn consume(&mut self, page: Page) -> Result<()> {
            self.0.push(page);
            Ok(())
        }
    }

    #[test]
    fn converts_simple_dxf_to_page() {
        let dxf_content = r#"  0
SECTION
  2
ENTITIES
  0
LINE
  8
Walls
 10
0.0
 20
0.0
 11
500.0
 21
300.0
  0
CIRCLE
  8
Columns
 10
250.0
 20
150.0
 40
50.0
  0
ENDSEC
  0
EOF
"#;
        let options = ConvertOptions::default();
        let mut sink = DummySink(Vec::new());
        let warnings =
            convert(Cursor::new(dxf_content), None, &options, &mut sink).expect("convert DXF");
        assert!(warnings.is_empty() || warnings.iter().all(|w| !w.is_empty()));
        assert_eq!(sink.0.len(), 1);
        let page = &sink.0[0];
        assert!(page.width >= 400.0);
        assert!(page.height >= 400.0);
        // Groups for layer "Walls" and "Columns"
        assert!(!page.nodes.is_empty());
    }

    /// Converts an unframed drawing holding only `entities` and returns the
    /// page with the extent, in page points, of everything its paths draw.
    /// The extent is worked out from the SVG path data alone (arc radii and
    /// flags), not from the DXF bulges, so it checks what a viewer shows.
    fn drawn_extent(entities: &str) -> (Page, [f64; 4]) {
        let source = format!("0\nSECTION\n2\nENTITIES\n{entities}0\nENDSEC\n0\nEOF\n");
        let mut sink = DummySink(Vec::new());
        let warnings = convert(
            Cursor::new(source),
            None,
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let page = sink.0.pop().unwrap();
        let mut extent = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let mut grow = |x: f64, y: f64| {
            extent = [
                extent[0].min(x),
                extent[1].min(y),
                extent[2].max(x),
                extent[3].max(y),
            ];
        };
        let mut paths = 0;
        for group in &page.nodes {
            let Node::Group { nodes, .. } = group else {
                panic!("expected one group per layer")
            };
            for node in nodes {
                let Node::Path { d, .. } = node else {
                    panic!("expected a path")
                };
                paths += 1;
                let tokens: Vec<&str> = d.split_whitespace().collect();
                let number = |i: usize| tokens[i].parse::<f64>().unwrap();
                let (mut i, mut current, mut first) = (0, (0.0, 0.0), (0.0, 0.0));
                while i < tokens.len() {
                    match tokens[i] {
                        "M" | "L" => {
                            current = (number(i + 1), number(i + 2));
                            if tokens[i] == "M" {
                                first = current;
                            }
                            grow(current.0, current.1);
                            i += 3;
                        }
                        "A" => {
                            let r = number(i + 1);
                            assert_eq!(number(i + 2), r);
                            let (large, sweep) = (tokens[i + 4] == "1", tokens[i + 5] == "1");
                            let end = (number(i + 6), number(i + 7));
                            // SVG arc centre (implementation notes F.6.5)
                            // for a circle: on the left of the chord when
                            // exactly one of the two flags is set.
                            let (dx, dy) = (end.0 - current.0, end.1 - current.1);
                            let half = dx.hypot(dy) / 2.0;
                            let h = (r * r - half * half).max(0.0).sqrt();
                            let side = if large == sweep { 1.0 } else { -1.0 };
                            let cx = (current.0 + end.0) / 2.0 + side * h * dy / (2.0 * half);
                            let cy = (current.1 + end.1) / 2.0 - side * h * dx / (2.0 * half);
                            let a0 = (current.1 - cy).atan2(current.0 - cx);
                            let a1 = (end.1 - cy).atan2(end.0 - cx);
                            // Sweep 1 turns towards growing angles.
                            let turn = if sweep {
                                (a1 - a0).rem_euclid(2.0 * PI)
                            } else {
                                -(a0 - a1).rem_euclid(2.0 * PI)
                            };
                            for step in 0..=3600 {
                                let a = a0 + turn * f64::from(step) / 3600.0;
                                grow(cx + r * a.cos(), cy + r * a.sin());
                            }
                            current = end;
                            i += 8;
                        }
                        "Z" => {
                            current = first;
                            i += 1;
                        }
                        other => panic!("unexpected path token {other} in {d}"),
                    }
                }
            }
        }
        assert!(paths > 0);
        (page, extent)
    }

    fn lwpolyline(flags: u8, vertices: &[(f64, f64, f64)]) -> String {
        let mut entity = format!("0\nLWPOLYLINE\n90\n{}\n70\n{flags}\n", vertices.len());
        for (x, y, bulge) in vertices {
            entity.push_str(&format!("10\n{x}\n20\n{y}\n42\n{bulge}\n"));
        }
        entity
    }

    /// The drawn extent must lie inside the page, and inside the visible box
    /// the manifest reports, with the usual margin left on every side.
    fn assert_drawing_fits(entities: &str) -> (Page, [f64; 4]) {
        let (page, extent) = drawn_extent(entities);
        let margin = TARGET_PAGE_LONG_EDGE * 0.05 / 1.1 - 1e-3;
        assert!(
            extent[0] >= margin
                && extent[1] >= margin
                && extent[2] <= page.width - margin
                && extent[3] <= page.height - margin,
            "drawn extent {extent:?} leaves the {}x{} page for {entities:?}",
            page.width,
            page.height
        );
        (page, extent)
    }

    #[test]
    fn unframed_bulge_arcs_stay_inside_the_page() {
        for bulge in [1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 5.0, -5.0] {
            for (start, end) in [
                ((0.0, 0.0), (100.0, 0.0)),
                // Reversed and mirrored chords.
                ((100.0, 0.0), (0.0, 0.0)),
                ((0.0, 0.0), (-100.0, 0.0)),
                ((20.0, -30.0), (20.0, 70.0)),
                ((-3.0, 4.0), (57.0, 84.0)),
            ] {
                let open = lwpolyline(0, &[(start.0, start.1, bulge), (end.0, end.1, 0.0)]);
                let (page, extent) = assert_drawing_fits(&open);
                // The box is tight, not merely large: the same margin is
                // left on every side (a side padded up to the minimum page
                // size may have more).
                let gap = extent[0];
                assert!(gap > 0.0 && (extent[1] - gap).abs() < 0.1, "{extent:?}");
                for (size, far) in [(page.width, extent[2]), (page.height, extent[3])] {
                    assert!(
                        size == MIN_PAGE_DIMENSION || (size - far - gap).abs() < 0.1,
                        "bounds are not tight around {extent:?} on {size}"
                    );
                }
                // The same arc as the closing edge of a closed polyline.
                let closed = lwpolyline(1, &[(end.0, end.1, 0.0), (start.0, start.1, bulge)]);
                assert_drawing_fits(&closed);
            }
        }
    }

    #[test]
    fn isolated_semicircle_page_covers_the_side_it_bends_to() {
        // The case from the report: one open LWPOLYLINE, (0,0) to (100,0).
        // A positive bulge reaches y = -50 in the drawing, a negative one
        // y = +50; the chord itself has no height at all.
        for (bulge, low, high) in [(1.0, -50.0, 0.0), (-1.0, 0.0, 50.0)] {
            let (page, _) =
                assert_drawing_fits(&lwpolyline(0, &[(0.0, 0.0, bulge), (100.0, 0.0, 0.0)]));
            let visible = page.source_space.as_ref().unwrap().visible_box.unwrap();
            assert!(visible[0] <= 0.0 && visible[2] >= 100.0);
            assert!(visible[1] <= low && visible[3] >= high, "{visible:?}");
        }
    }

    #[test]
    fn open_polyline_does_not_measure_a_closing_arc() {
        // The last vertex of an open polyline may carry a bulge; no segment
        // leaves it, so it must not enlarge the page.
        let plain = lwpolyline(0, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 0.0)]);
        let dangling = lwpolyline(0, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 1.0)]);
        let (a, a_extent) = drawn_extent(&plain);
        let (b, b_extent) = drawn_extent(&dangling);
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_eq!(a.source_space, b.source_space);
        assert_eq!(a_extent, b_extent);
        // Closing it does draw, and measure, that arc.
        let closed = lwpolyline(1, &[(0.0, 0.0, 0.0), (100.0, 0.0, 0.0), (100.0, 40.0, 1.0)]);
        let (c, _) = assert_drawing_fits(&closed);
        assert_ne!(c.source_space, a.source_space);
    }

    #[test]
    fn straight_and_degenerate_polylines_keep_their_frame() {
        let straight = lwpolyline(
            1,
            &[(0.0, 0.0, 0.0), (500.0, 0.0, 0.0), (500.0, 300.0, 0.0)],
        );
        let (page, _) = assert_drawing_fits(&straight);
        let space = page.source_space.as_ref().unwrap();
        // 500 x 300 plus the 5 % margin (25) on each side.
        let visible = space.visible_box.unwrap();
        assert!((visible[0] + 25.0).abs() < 1e-9 && (visible[3] - 325.0).abs() < 1e-9);
        assert!((space.to_page[0] - TARGET_PAGE_LONG_EDGE / 550.0).abs() < 1e-9);
        // Bulges too small to draw, and one on a zero-length segment, leave
        // the frame exactly as it was.
        let tiny = lwpolyline(
            1,
            &[
                (0.0, 0.0, 1e-12),
                (500.0, 0.0, 3.0),
                (500.0, 0.0, 0.0),
                (500.0, 300.0, 0.0),
            ],
        );
        let mut sink = DummySink(Vec::new());
        let source = format!("0\nSECTION\n2\nENTITIES\n{tiny}0\nENDSEC\n0\nEOF\n");
        convert(
            Cursor::new(source),
            None,
            &ConvertOptions::default(),
            &mut sink,
        )
        .unwrap();
        assert_eq!(sink.0[0].source_space, page.source_space);
    }
}
