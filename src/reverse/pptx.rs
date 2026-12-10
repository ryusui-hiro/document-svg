//! Editable PPTX: each page's shapes, text, images and groups become
//! PowerPoint shapes, text boxes, pictures and groups.

use std::borrow::Cow;
use std::io::{Seek, Write};

use resvg::usvg;

use super::drawingml::{self, Placement, angle, custom_geometry};
use super::scene::{
    Anchor, Bounds, Group, ImageGeometry, ImageItem, Item, Paint, Picture, Shape, ShapeKind,
    TextBlock, TextLine, build_scene, escape_attribute, rotated_box_bounds,
};
use super::table::{self, Grid, GridCell};
use super::{
    EMU_PER_POINT, EditableSummary, IMAGE_RELATIONSHIP, Package, SlideParts, SvgPage, fit_rect,
    picture_slide, render_svg_fallback, write_pptx_package,
};
use crate::error::Result;

/// Where the first baseline sits below the top of a text box, as a fraction
/// of the font size, with single line spacing and no insets: LibreOffice's
/// layout, which docsvg's PPTX reader follows.
const BASELINE_OFFSET: f64 = 1.0;
/// The height of one single-spaced line, as a fraction of the font size.
const LINE_HEIGHT: f64 = 1.2;

pub(super) fn write_editable<W: Write + Seek>(
    package: &mut Package<W>,
    pages: &[SvgPage],
    render: &usvg::Options<'_>,
    summary: &mut EditableSummary,
) -> Result<()> {
    write_pptx_package(package, pages, |number, page, first| {
        let scene = build_scene(&page.bytes, page.width_points, page.height_points, render)?;
        let before = summary.pictures();
        summary.add_scene_notes(&scene);
        if scene.whole_page.is_some() {
            summary.pages_kept_as_pictures += 1;
            summary.mark_page(number, before);
            return picture_slide(number, page, first);
        }
        summary.pages_rebuilt += 1;
        let (x, y, cx, _) = fit_rect(
            page.width_points,
            page.height_points,
            first.width_points,
            first.height_points,
        );
        let placement = Placement {
            scale: cx as f64 / (page.width_points * EMU_PER_POINT),
            offset_x: x as f64,
            offset_y: y as f64,
        };
        let mut slide = Slide {
            number,
            placement,
            next_id: 2,
            shapes: String::new(),
            relationships: Vec::new(),
            media: Vec::new(),
            render,
            summary: &mut *summary,
        };
        let mut items = scene.items.as_slice();
        let mut background = None;
        if let Some(Item::Shape(shape)) = items.first()
            && let Some(color) = page_background(shape, scene.width, scene.height)
        {
            background = Some(format!(
                "<p:bg><p:bgPr><a:solidFill>{}</a:solidFill><a:effectLst/></p:bgPr></p:bg>",
                drawingml::color(&color)
            ));
            items = &items[1..];
        }
        slide.items(items)?;
        let parts = SlideParts {
            shapes: slide.shapes,
            background,
            relationships: slide.relationships,
            media: slide.media,
        };
        summary.mark_page(number, before);
        Ok(parts)
    })
}

/// The colour of a shape that only paints the page behind everything else.
pub(super) fn page_background(
    shape: &Shape,
    width: f64,
    height: f64,
) -> Option<super::scene::Rgba> {
    let Some(Paint::Solid(color)) = &shape.fill else {
        return None;
    };
    let covers = shape.kind == ShapeKind::Rect
        && shape.stroke.is_none()
        && shape.bounds.x0 <= 0.5
        && shape.bounds.y0 <= 0.5
        && shape.bounds.x1 >= width - 0.5
        && shape.bounds.y1 >= height - 0.5;
    (covers && color.a >= 0.999).then_some(*color)
}

struct Slide<'a, 'r> {
    number: usize,
    placement: Placement,
    next_id: usize,
    shapes: String,
    relationships: Vec<(&'static str, String)>,
    media: Vec<(String, Cow<'a, [u8]>)>,
    render: &'r usvg::Options<'r>,
    summary: &'r mut EditableSummary,
}

impl Slide<'_, '_> {
    fn id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The items in paint order, with each run of cells that tiles a grid
    /// written as one table.
    fn items(&mut self, items: &[Item]) -> Result<()> {
        let mut index = 0;
        while index < items.len() {
            if let Some(grid) = table::find(&items[index..]) {
                self.table(&grid);
                index += grid.items;
            } else {
                self.item(&items[index])?;
                index += 1;
            }
        }
        Ok(())
    }

    fn item(&mut self, item: &Item) -> Result<()> {
        match item {
            Item::Shape(shape) => self.shape(shape),
            Item::Text(text) => self.text(text),
            Item::Image(image) => self.image(image),
            Item::Picture(picture) => self.picture(picture)?,
            Item::Group(group) => self.group(group)?,
        }
        Ok(())
    }

    fn name(id: Option<&str>, fallback: &str, number: usize) -> String {
        escape_attribute(id.unwrap_or(&format!("{fallback} {number}")))
    }

    fn shape(&mut self, shape: &Shape) {
        let id = self.id();
        let name = Self::name(shape.id.as_deref(), "Shape", id);
        let placement = self.placement;
        if shape.kind == ShapeKind::Line {
            let (start, end) = match (shape.segments.first(), shape.segments.get(1)) {
                (
                    Some(super::scene::Segment::Move(start)),
                    Some(super::scene::Segment::Line(end)),
                ) => (*start, *end),
                _ => return,
            };
            let (x, y, cx, cy) = placement.rect(&shape.bounds);
            let flip_h = if end.x < start.x { r#" flipH="1""# } else { "" };
            let flip_v = if end.y < start.y { r#" flipV="1""# } else { "" };
            self.shapes.push_str(&format!(
                r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm{flip_h}{flip_v}><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom>{line}</p:spPr></p:cxnSp>"#,
                line = drawingml::line(shape.stroke.as_ref(), &placement),
            ));
            self.summary.connectors += 1;
            return;
        }
        let (x, y, cx, cy) = placement.rect(&shape.bounds);
        let geometry = match shape.kind {
            ShapeKind::Rect => drawingml::preset_geometry(ImageGeometry::Rect, cx, cy, &placement),
            ShapeKind::Ellipse => {
                drawingml::preset_geometry(ImageGeometry::Ellipse, cx, cy, &placement)
            }
            ShapeKind::RoundRect(radius) => {
                drawingml::preset_geometry(ImageGeometry::RoundRect(radius), cx, cy, &placement)
            }
            ShapeKind::Line | ShapeKind::Path => custom_geometry(
                &shape.segments,
                &shape.bounds,
                &placement,
                shape.fill.is_some(),
            ),
        };
        self.shapes.push_str(&format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>{geometry}{fill}{line}{shadow}</p:spPr></p:sp>"#,
            fill = drawingml::fill(shape.fill.as_ref()),
            line = drawingml::line(shape.stroke.as_ref(), &placement),
            shadow = drawingml::shadow(shape.shadow.as_ref(), &placement),
        ));
        self.summary.shapes += 1;
    }

    fn text(&mut self, text: &TextBlock) {
        if text.lines.len() > 1 && !forms_one_box(&text.lines, text.rotation) {
            // Lines that do not stack like one paragraph each keep their own
            // position, grouped so they still move together.
            let start = self.shapes.len();
            let group_id = self.id();
            let mut bounds = Bounds::EMPTY;
            for line in &text.lines {
                let single = TextBlock {
                    id: None,
                    lines: vec![line.clone()],
                    rotation: text.rotation,
                    source: text.source.clone(),
                };
                bounds.union(&self.text_box(&single));
            }
            let (x, y, cx, cy) = self.placement.rect(&bounds);
            let name = Self::name(text.id.as_deref(), "Text", group_id);
            self.shapes.insert_str(
                start,
                &format!(
                    r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{group_id}" name="{name}"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/><a:chOff x="{x}" y="{y}"/><a:chExt cx="{cx}" cy="{cy}"/></a:xfrm></p:grpSpPr>"#
                ),
            );
            self.shapes.push_str("</p:grpSp>");
            self.summary.groups += 1;
        } else {
            self.text_box(text);
        }
    }

    /// One text box for lines that share an anchor and stack evenly.
    fn text_box(&mut self, text: &TextBlock) -> Bounds {
        let id = self.id();
        let name = Self::name(text.id.as_deref(), "Text", id);
        let first = &text.lines[0];
        let size = text
            .lines
            .iter()
            .map(TextLine::max_size)
            .fold(0.0, f64::max)
            .max(1.0);
        let pitch = line_pitch(&text.lines);
        let width = text
            .lines
            .iter()
            .map(TextLine::estimated_width)
            .fold(0.0, f64::max)
            * 1.04
            + size * 0.2;
        let last_size = text.lines.last().map_or(size, TextLine::max_size);
        let height = pitch * (text.lines.len() - 1) as f64 + last_size * LINE_HEIGHT;
        let left = match first.anchor {
            Anchor::Start => 0.0,
            Anchor::Middle => -width / 2.0,
            Anchor::End => -width,
        };
        // An exact line spacing moves the first baseline with it: the
        // difference from a single line comes off the top of the line.
        let first_size = first.max_size();
        let top = if text.lines.len() > 1 {
            -(pitch - first_size * (LINE_HEIGHT - BASELINE_OFFSET))
        } else {
            -first_size * BASELINE_OFFSET
        };
        let (sin, cos) = text.rotation.to_radians().sin_cos();
        let local_center = (left + width / 2.0, top + height / 2.0);
        let center = super::scene::Point {
            x: first.origin.x + local_center.0 * cos - local_center.1 * sin,
            y: first.origin.y + local_center.0 * sin + local_center.1 * cos,
        };
        let placement = self.placement;
        let x = placement.x(center.x - width / 2.0);
        let y = placement.y(center.y - height / 2.0);
        let cx = placement.length(width).max(1);
        let cy = placement.length(height).max(1);
        let rotation = if text.rotation.abs() > 0.01 {
            format!(r#" rot="{}""#, angle(text.rotation))
        } else {
            String::new()
        };
        let alignment = match first.anchor {
            Anchor::Start => "l",
            Anchor::Middle => "ctr",
            Anchor::End => "r",
        };
        let spacing = if text.lines.len() > 1 {
            format!(
                r#"<a:lnSpc><a:spcPts val="{}"/></a:lnSpc>"#,
                (pitch * placement.scale * 100.0)
                    .round()
                    .clamp(0.0, 158_400.0) as i64
            )
        } else {
            String::new()
        };
        let paragraphs = text
            .lines
            .iter()
            .map(|line| {
                let runs = line
                    .runs
                    .iter()
                    .map(|run| drawingml::text_run(run, placement.scale))
                    .collect::<String>();
                format!(
                    r#"<a:p><a:pPr algn="{alignment}">{spacing}<a:spcBef><a:spcPts val="0"/></a:spcBef><a:spcAft><a:spcPts val="0"/></a:spcAft><a:buNone/></a:pPr>{runs}</a:p>"#
                )
            })
            .collect::<String>();
        self.shapes.push_str(&format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm{rotation}><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" rtlCol="0" anchor="t"><a:noAutofit/></a:bodyPr><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#
        ));
        self.summary.text_boxes += 1;
        rotated_box_bounds(center, width, height, text.rotation)
    }

    fn add_media(&mut self, extension: &str, bytes: Cow<'static, [u8]>) -> usize {
        let index = self.media.len() + 1;
        let name = format!("slide{}-image{index}.{extension}", self.number);
        self.media.push((format!("ppt/media/{name}"), bytes));
        self.relationships
            .push((IMAGE_RELATIONSHIP, format!("../media/{name}")));
        self.relationships.len() + 1
    }

    fn image(&mut self, image: &ImageItem) {
        let relationship = self.add_media(image.format.extension(), Cow::Owned(image.data.clone()));
        let id = self.id();
        let placement = self.placement;
        let x = placement.x(image.center.x - image.width / 2.0);
        let y = placement.y(image.center.y - image.height / 2.0);
        let cx = placement.length(image.width).max(1);
        let cy = placement.length(image.height).max(1);
        let rotation = if image.rotation.abs() > 0.01 {
            format!(r#" rot="{}""#, angle(image.rotation))
        } else {
            String::new()
        };
        let alpha = if image.opacity < 0.999 {
            format!(
                r#"<a:alphaModFix amt="{}"/>"#,
                (image.opacity * 100_000.0).round() as i64
            )
        } else {
            String::new()
        };
        let crop = image.crop.map_or_else(String::new, drawingml::source_rect);
        self.shapes.push_str(&format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Image {id}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{relationship}">{alpha}</a:blip>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm{rotation}><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>{geometry}{outline}{shadow}</p:spPr></p:pic>"#,
            geometry = drawingml::preset_geometry(image.geometry, cx, cy, &placement),
            outline = image
                .outline
                .as_deref()
                .map_or_else(String::new, |stroke| drawingml::line(Some(stroke), &placement)),
            shadow = drawingml::shadow(image.shadow.as_ref(), &placement),
        ));
        self.summary.images += 1;
    }

    fn picture(&mut self, picture: &Picture) -> Result<()> {
        let width = picture.bounds.width().max(0.1);
        let height = picture.bounds.height().max(0.1);
        // Twice the page resolution, so the stand-in stays sharp on a slide.
        let png = render_svg_fallback(&picture.svg, width * 2.0, height * 2.0, self.render)?;
        let svg = self.add_media("svg", Cow::Owned(picture.svg.clone()));
        let fallback = self.add_media("png", Cow::Owned(png));
        let id = self.id();
        let (x, y, cx, cy) = self.placement.rect(&picture.bounds);
        let reason = escape_attribute(picture.reason);
        self.shapes.push_str(&format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}" descr="Kept as a picture: {reason}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{fallback}"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rId{svg}"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
        ));
        self.summary.element_pictures += 1;
        Ok(())
    }

    /// A run of cells that tiles a grid, as one native table: its cells keep
    /// their fill, outline and text, and merged cells their span.
    fn table(&mut self, grid: &Grid) {
        let id = self.id();
        let name = Self::name(None, "Table", id);
        let placement = self.placement;
        let columns = grid
            .columns
            .iter()
            .map(|x| placement.x(*x))
            .collect::<Vec<_>>();
        let rows = grid
            .rows
            .iter()
            .map(|y| placement.y(*y))
            .collect::<Vec<_>>();
        let (width, height) = (columns.len() - 1, rows.len() - 1);
        let x = columns[0];
        let y = rows[0];
        let cx = (columns[width] - x).max(1);
        let cy = (rows[height] - y).max(1);
        let grid_columns = columns
            .windows(2)
            .map(|pair| format!(r#"<a:gridCol w="{}"/>"#, (pair[1] - pair[0]).max(1)))
            .collect::<String>();
        let mut owners = vec![0; width * height];
        for (index, cell) in grid.cells.iter().enumerate() {
            for row in cell.row..cell.row + cell.rows {
                for column in cell.column..cell.column + cell.columns {
                    owners[row * width + column] = index;
                }
            }
        }
        // An empty cell still holds one paragraph; at the size of the
        // table's text, and no taller than its row, it does not grow the row.
        let text_size = grid
            .cells
            .iter()
            .flat_map(|cell| cell.lines.iter().map(|line| line.max_size()))
            .fold(f64::INFINITY, f64::min);
        let text_size = if text_size.is_finite() {
            text_size
        } else {
            10.0
        };
        let mut body = String::new();
        for row in 0..height {
            let row_height = (rows[row + 1] - rows[row]).max(1);
            let row_points = grid.rows[row + 1] - grid.rows[row];
            let empty_size = text_size.min(row_points / LINE_HEIGHT);
            body.push_str(&format!(r#"<a:tr h="{row_height}">"#));
            for column in 0..width {
                let cell = &grid.cells[owners[row * width + column]];
                if cell.row == row && cell.column == column {
                    body.push_str(&self.table_cell(cell, empty_size));
                } else {
                    let horizontal = if column > cell.column {
                        r#" hMerge="1""#
                    } else {
                        ""
                    };
                    let vertical = if row > cell.row { r#" vMerge="1""# } else { "" };
                    body.push_str(&format!(
                        r#"<a:tc{horizontal}{vertical}><a:txBody><a:bodyPr/><a:lstStyle/>{}</a:txBody><a:tcPr/></a:tc>"#,
                        empty_paragraph(empty_size * placement.scale)
                    ));
                }
            }
            body.push_str("</a:tr>");
        }
        self.shapes.push_str(&format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="{name}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid>{grid_columns}</a:tblGrid>{body}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#
        ));
        self.summary.tables += 1;
        self.summary.cells += grid.cells.len();
    }

    /// One table cell: insets that put its first baseline and its text's
    /// left or right edge where they were drawn, its lines as paragraphs, and
    /// the rectangle's outline on all four sides.
    fn table_cell(&self, cell: &GridCell, empty_size: f64) -> String {
        let placement = self.placement;
        let bounds = cell.shape.bounds;
        let lines = &cell.lines;
        let (mut left, mut right, mut top) = (0.0_f64, 0.0_f64, 0.0_f64);
        let paragraphs = if lines.is_empty() {
            empty_paragraph(empty_size * placement.scale)
        } else {
            let starts = lines
                .iter()
                .filter(|line| line.anchor == Anchor::Start)
                .map(|line| line.origin.x - bounds.x0)
                .fold(f64::INFINITY, f64::min);
            let ends = lines
                .iter()
                .filter(|line| line.anchor == Anchor::End)
                .map(|line| bounds.x1 - line.origin.x)
                .fold(f64::INFINITY, f64::min);
            match (starts.is_finite(), ends.is_finite()) {
                (true, true) => (left, right) = (starts, ends),
                (true, false) => (left, right) = (starts, starts),
                (false, true) => (left, right) = (ends, ends),
                (false, false) => {
                    // Centred text only: shift the box its centre is in.
                    let offset = lines[0].origin.x - (bounds.x0 + bounds.x1) / 2.0;
                    (left, right) = (offset.max(0.0) * 2.0, (-offset).max(0.0) * 2.0);
                }
            }
            left = left.max(0.0);
            right = right.max(0.0);
            let first = lines[0];
            let first_size = first.max_size();
            let pitch = if lines.len() > 1 {
                (lines[lines.len() - 1].origin.y - first.origin.y) / (lines.len() - 1) as f64
            } else {
                first_size * LINE_HEIGHT
            };
            let above = if lines.len() > 1 {
                pitch - first_size * (LINE_HEIGHT - BASELINE_OFFSET)
            } else {
                first_size * BASELINE_OFFSET
            };
            top = (first.origin.y - bounds.y0 - above).max(0.0);
            let spacing = if lines.len() > 1 {
                format!(
                    r#"<a:lnSpc><a:spcPts val="{}"/></a:lnSpc>"#,
                    (pitch * placement.scale * 100.0)
                        .round()
                        .clamp(0.0, 158_400.0) as i64
                )
            } else {
                String::new()
            };
            lines
                .iter()
                .map(|line| {
                    let alignment = match line.anchor {
                        Anchor::Start => "l",
                        Anchor::Middle => "ctr",
                        Anchor::End => "r",
                    };
                    let runs = line
                        .runs
                        .iter()
                        .map(|run| drawingml::text_run(run, placement.scale))
                        .collect::<String>();
                    format!(
                        r#"<a:p><a:pPr algn="{alignment}">{spacing}<a:spcBef><a:spcPts val="0"/></a:spcBef><a:spcAft><a:spcPts val="0"/></a:spcAft><a:buNone/></a:pPr>{runs}</a:p>"#
                    )
                })
                .collect::<String>()
        };
        let spans = format!(
            "{}{}",
            if cell.columns > 1 {
                format!(r#" gridSpan="{}""#, cell.columns)
            } else {
                String::new()
            },
            if cell.rows > 1 {
                format!(r#" rowSpan="{}""#, cell.rows)
            } else {
                String::new()
            },
        );
        let line = drawingml::line(cell.shape.stroke.as_ref(), &placement);
        let borders = ["lnL", "lnR", "lnT", "lnB"]
            .iter()
            .map(|tag| {
                line.replacen("<a:ln", &format!("<a:{tag}"), 1)
                    .replace("</a:ln>", &format!("</a:{tag}>"))
            })
            .collect::<String>();
        format!(
            r#"<a:tc{spans}><a:txBody><a:bodyPr/><a:lstStyle/>{paragraphs}</a:txBody><a:tcPr marL="{}" marR="{}" marT="{}" marB="0" anchor="t">{borders}{}</a:tcPr></a:tc>"#,
            placement.length(left),
            placement.length(right),
            placement.length(top),
            drawingml::fill(cell.shape.fill.as_ref()),
        )
    }

    fn group(&mut self, group: &Group) -> Result<()> {
        let id = self.id();
        let start = self.shapes.len();
        self.items(&group.children)?;
        if self.shapes.len() == start {
            return Ok(());
        }
        let bounds = super::scene::Item::Group(group.clone()).bounds();
        let (x, y, cx, cy) = if bounds.is_valid() {
            self.placement.rect(&bounds)
        } else {
            (0, 0, 1, 1)
        };
        let name = Self::name(group.id.as_deref(), "Group", id);
        self.shapes.insert_str(
            start,
            &format!(
                r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/><a:chOff x="{x}" y="{y}"/><a:chExt cx="{cx}" cy="{cy}"/></a:xfrm></p:grpSpPr>"#
            ),
        );
        self.shapes.push_str("</p:grpSp>");
        self.summary.groups += 1;
        Ok(())
    }
}

/// The paragraph of an empty table cell, at `size` points.
fn empty_paragraph(size: f64) -> String {
    format!(
        r#"<a:p><a:endParaRPr lang="en-US" sz="{}" dirty="0"/></a:p>"#,
        (size * 100.0).round().clamp(100.0, 400_000.0) as i64
    )
}

/// The distance between successive baselines, or one line's height.
fn line_pitch(lines: &[TextLine]) -> f64 {
    if lines.len() < 2 {
        return lines.first().map_or(12.0, TextLine::max_size) * LINE_HEIGHT;
    }
    let first = lines[0].origin;
    let last = lines[lines.len() - 1].origin;
    (last.x - first.x).hypot(last.y - first.y) / (lines.len() - 1) as f64
}

/// Whether the lines of one `<text>` read as one paragraph block: the same
/// anchor and start, evenly spaced down the page in the text's own frame.
fn forms_one_box(lines: &[TextLine], rotation: f64) -> bool {
    let first = &lines[0];
    let pitch = line_pitch(lines);
    if pitch <= 0.0 || pitch > first.max_size() * 3.0 {
        return false;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    lines.windows(2).all(|pair| {
        let (a, b) = (&pair[0], &pair[1]);
        let dx = b.origin.x - a.origin.x;
        let dy = b.origin.y - a.origin.y;
        // Distance along the baseline, and down from it.
        let along = dx * cos + dy * sin;
        let down = -dx * sin + dy * cos;
        b.anchor == first.anchor && along.abs() < 0.75 && (down - pitch).abs() <= pitch * 0.1
    })
}
