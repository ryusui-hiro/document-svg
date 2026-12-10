//! Editable DOCX: each page's text becomes Word paragraphs in reading order,
//! its raster images become anchored pictures, and the rest of the drawing —
//! rules, fills, table borders, charts — stays one picture behind the text.
//!
//! Text is placed by measured spacing rather than by frames, so it can be
//! edited, searched and copied like ordinary document text. Lines keep the
//! breaks they had on the page: lines that stack like one paragraph are kept
//! together as one paragraph with line breaks between them, because joining
//! them into flowing text would move every line after the first.

use std::io::{Seek, Write};
use std::ops::Range;

use resvg::usvg;

use super::drawingml::{self, Placement};
use super::scene::{
    Anchor, ImageGeometry, ImageItem, Item, SHADOW_NOTE, Scene, Shift, TextRun, build_scene,
    escape_text,
};
use super::{
    EditableSummary, Package, SvgPage, points_to_emu, points_to_twips, render_svg_fallback,
    root_relationships, write_common_properties,
};
use crate::error::Result;

/// Word's line box for exact line spacing puts the text's descent at the
/// bottom, so the baseline sits this far, in ems, above the line's bottom.
const DESCENT: f64 = 0.212;
/// One single-spaced line, in ems.
const LINE_HEIGHT: f64 = 1.2;
const PLACED_TEXT_NOTE: &str = "text beside other text, which cannot follow in the flow, became text boxes at its place on the page";

pub(super) fn write_editable<W: Write + Seek>(
    package: &mut Package<W>,
    pages: &[SvgPage],
    render: &usvg::Options<'_>,
    summary: &mut EditableSummary,
) -> Result<()> {
    package.part(
        "[Content_Types].xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
    )?;
    package.part(
        "_rels/.rels",
        root_relationships("word/document.xml", "officeDocument"),
    )?;
    write_common_properties(package)?;
    let mut document = Document {
        body: String::new(),
        relationships: String::new(),
        next_relationship: 1,
        next_drawing: 1,
        media: 0,
    };
    for (index, page) in pages.iter().enumerate() {
        let last = index + 1 == pages.len();
        let scene = build_scene(&page.bytes, page.width_points, page.height_points, render)?;
        let before = summary.pictures();
        summary.add_scene_notes(&scene);
        // Shapes stay in the page picture here, drawn with their own filter;
        // only an image placed on its own carries a rebuilt shadow.
        if let Some(count) = scene.notes.get(SHADOW_NOTE)
            && let Some(total) = summary.approximations.get_mut(SHADOW_NOTE)
        {
            *total -= count;
            if *total == 0 {
                summary.approximations.remove(SHADOW_NOTE);
            }
        }
        let media = if scene.whole_page.is_some() {
            summary.pages_kept_as_pictures += 1;
            document.picture_page(package, page, last)?
        } else {
            summary.pages_rebuilt += 1;
            document.rebuilt_page(package, page, &scene, last, render, summary)?
        };
        summary.mark_page(index + 1, before);
        document.media += media;
    }
    let body = document.body;
    package.part(
        "word/document.xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>{body}</w:body></w:document>"#
        ),
    )?;
    package.part(
        "word/_rels/document.xml.rels",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
            document.relationships
        ),
    )?;
    Ok(())
}

struct Document {
    body: String,
    relationships: String,
    next_relationship: usize,
    next_drawing: usize,
    media: usize,
}

/// One line of text as it will be laid out: its baseline, where it is
/// anchored and how wide it is estimated to be.
#[derive(Clone)]
struct FlowLine {
    baseline: f64,
    anchor_x: f64,
    left: f64,
    width: f64,
    anchor: Anchor,
    size: f64,
    runs: Vec<TextRun>,
}

impl Document {
    fn add_media<W: Write + Seek>(
        &mut self,
        package: &mut Package<W>,
        extension: &str,
        bytes: &[u8],
    ) -> Result<String> {
        let id = format!("rId{}", self.next_relationship);
        self.next_relationship += 1;
        let name = format!("media/image{}.{extension}", self.next_relationship - 1);
        package.part(&format!("word/{name}"), bytes)?;
        self.relationships.push_str(&format!(
            r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="{name}"/>"#
        ));
        Ok(id)
    }

    fn drawing_id(&mut self) -> usize {
        let id = self.next_drawing;
        self.next_drawing += 1;
        id
    }

    /// A page Word cannot rebuild: one inline picture, as without
    /// `editable`.
    fn picture_page<W: Write + Seek>(
        &mut self,
        package: &mut Package<W>,
        page: &SvgPage,
        last: bool,
    ) -> Result<usize> {
        let png = self.add_media(package, "png", page.fallback_png_bytes()?.as_ref())?;
        let svg = self.add_media(package, "svg", &page.bytes)?;
        let id = self.drawing_id();
        let cx = points_to_emu(page.width_points);
        let cy = points_to_emu(page.height_points);
        let graphic = picture_graphic(id, "SVG page", &png, Some(&svg), cx, cy, None);
        let section = section_properties(page, 0.0, !last);
        let paragraph_section = if last { String::new() } else { section.clone() };
        self.body.push_str(&format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0"/>{paragraph_section}</w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{id}" name="SVG page {id}"/><wp:cNvGraphicFramePr/>{graphic}</wp:inline></w:drawing></w:r></w:p>"#
        ));
        if last {
            self.body.push_str(&section);
        }
        Ok(2)
    }

    fn rebuilt_page<W: Write + Seek>(
        &mut self,
        package: &mut Package<W>,
        page: &SvgPage,
        scene: &Scene,
        last: bool,
        render: &usvg::Options<'_>,
        summary: &mut EditableSummary,
    ) -> Result<usize> {
        let mut lines = Vec::new();
        let mut images = Vec::new();
        let mut removed = Vec::<Range<usize>>::new();
        let mut art_needed = false;
        let mut rotated = 0usize;
        let flat = scene.flatten();
        for (position, item) in flat.iter().enumerate() {
            match item {
                Item::Text(text) if is_upright(text.rotation) => {
                    removed.push(text.source.clone());
                    for line in &text.lines {
                        let width = line.estimated_width();
                        let left = match line.anchor {
                            Anchor::Start => line.origin.x,
                            Anchor::Middle => line.origin.x - width / 2.0,
                            Anchor::End => line.origin.x - width,
                        };
                        lines.push(FlowLine {
                            baseline: line.origin.y,
                            anchor_x: line.origin.x,
                            left,
                            width,
                            anchor: line.anchor,
                            size: line.max_size().max(1.0),
                            runs: line.runs.clone(),
                        });
                    }
                }
                Item::Image(image) if is_upright(image.rotation) => {
                    removed.push(image.source.clone());
                    images.push(*item);
                }
                Item::Text(_) => {
                    rotated += 1;
                    art_needed = true;
                }
                Item::Shape(shape)
                    if position == 0
                        && super::pptx::page_background(shape, scene.width, scene.height)
                            .is_some_and(|color| color.hex() == "FFFFFF") => {}
                _ => art_needed = true,
            }
        }
        if rotated > 0 {
            *summary
                .picture_reasons
                .entry("rotated text, kept in the page picture".into())
                .or_default() += rotated;
        }
        let mut drawings = String::new();
        let mut media = 0;
        if art_needed {
            let art = super::scene::remove_ranges(&page.bytes, removed);
            let png = render_svg_fallback(&art, page.width_points, page.height_points, render)?;
            let png_id = self.add_media(package, "png", &png)?;
            let svg_id = self.add_media(package, "svg", &art)?;
            media += 2;
            let id = self.drawing_id();
            drawings.push_str(&anchor(
                id,
                "Page drawing",
                &png_id,
                Some(&svg_id),
                0.0,
                0.0,
                page.width_points,
                page.height_points,
                true,
                None,
            ));
            summary.background_pictures += 1;
        }
        for item in images {
            let Item::Image(image) = item else { continue };
            let id_number = self.drawing_id();
            let relationship = self.add_media(package, image.format.extension(), &image.data)?;
            media += 1;
            drawings.push_str(&image_anchor(id_number, &relationship, image));
            if image.shadow.is_some() {
                *summary
                    .approximations
                    .entry(SHADOW_NOTE.into())
                    .or_default() += 1;
            }
            summary.images += 1;
        }
        let rows = into_rows(lines);
        let blocks = into_blocks(rows);
        // The page's top margin reaches the first line, but no further than
        // half the page, the most a reader keeps; the rest of the way is
        // space before the first paragraph.
        let half_page = (page.height_points * 10.0).floor() / 20.0;
        let first_top = blocks
            .first()
            .map_or(0.0, |block| block.top().max(0.0))
            .min(half_page.max(0.0));
        let page_width = page.width_points;
        let mut cursor = first_top;
        let mut paragraphs = Vec::new();
        let mut text_boxes = String::new();
        for block in &blocks {
            let top = block.top();
            // A block whose first line box starts above the end of the text
            // before it, such as labels beside a chart or a column next to
            // another, cannot follow in the flow without moving down. It
            // becomes a text box at its own place on the page instead.
            if top < cursor - 0.05 {
                for single in block.placed_blocks() {
                    let id = self.drawing_id();
                    text_boxes.push_str(&single.text_box(id));
                    summary.text_boxes += 1;
                }
                *summary
                    .approximations
                    .entry(PLACED_TEXT_NOTE.into())
                    .or_default() += 1;
                continue;
            }
            let before = (top - cursor).max(0.0);
            // Keep the cursor in whole twips, as Word does, so rounding never
            // adds up down the page.
            let before_twips = (before * 20.0).round();
            let line_twips = (block.line_height() * 20.0).round().max(1.0);
            cursor += before_twips / 20.0 + line_twips / 20.0 * block.rows.len() as f64;
            paragraphs.push(block.paragraph(before_twips as i64, line_twips as i64, page_width));
            summary.paragraphs += 1;
        }
        if paragraphs.is_empty() {
            paragraphs.push(String::from("<w:p><w:pPr></w:pPr></w:p>"));
        }
        drawings.push_str(&text_boxes);
        // The drawings ride on the page's first paragraph; the section's
        // properties close its last one.
        let first = paragraphs.remove(0);
        let first = first.replacen("</w:pPr>", &format!("</w:pPr>{drawings}"), 1);
        paragraphs.insert(0, first);
        let section = section_properties(page, first_top, !last);
        if !last {
            let index = paragraphs.len() - 1;
            let closing = paragraphs[index].replacen("</w:pPr>", &format!("{section}</w:pPr>"), 1);
            paragraphs[index] = closing;
        }
        for paragraph in paragraphs {
            self.body.push_str(&paragraph);
        }
        if last {
            self.body.push_str(&section);
        }
        Ok(media)
    }
}

fn is_upright(rotation: f64) -> bool {
    let rotation = rotation.rem_euclid(360.0);
    !(0.5..=359.5).contains(&rotation)
}

/// Lines sharing a baseline, left to right.
fn into_rows(mut lines: Vec<FlowLine>) -> Vec<Vec<FlowLine>> {
    lines.sort_by(|a, b| {
        a.baseline
            .total_cmp(&b.baseline)
            .then(a.left.total_cmp(&b.left))
    });
    let mut rows: Vec<Vec<FlowLine>> = Vec::new();
    for line in lines {
        if let Some(row) = rows.last_mut() {
            let size = row.iter().map(|line| line.size).fold(line.size, f64::max);
            if (line.baseline - row[0].baseline).abs() <= size * 0.35 {
                row.push(line);
                continue;
            }
        }
        rows.push(vec![line]);
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
    }
    rows
}

/// Rows that read as one paragraph: one line each, starting at the same
/// place, the same size and evenly spaced.
struct Block {
    rows: Vec<Vec<FlowLine>>,
    pitch: Option<f64>,
}

impl Block {
    fn size(&self) -> f64 {
        self.rows
            .iter()
            .flatten()
            .map(|line| line.size)
            .fold(1.0, f64::max)
    }

    fn line_height(&self) -> f64 {
        self.pitch.unwrap_or(self.size() * LINE_HEIGHT)
    }

    /// Where the block's first line box starts on the page.
    fn top(&self) -> f64 {
        self.rows[0][0].baseline - (self.line_height() - self.size() * DESCENT)
    }

    /// The block as blocks that each go in one text box: the whole block
    /// when it has one line per row, else each line of its rows.
    fn placed_blocks(&self) -> Vec<Block> {
        if self.rows.iter().all(|row| row.len() == 1) {
            return vec![Block {
                rows: self.rows.clone(),
                pitch: self.pitch,
            }];
        }
        self.rows
            .iter()
            .flatten()
            .map(|line| Block {
                rows: vec![vec![line.clone()]],
                pitch: None,
            })
            .collect()
    }

    /// A text box at the block's place on the page, without insets, whose
    /// lines sit on the page's baselines.
    fn text_box(&self, id: usize) -> String {
        let first = &self.rows[0][0];
        // Wide enough that no reader's own measure wraps the line.
        let width = self.rows.iter().map(|row| row[0].width).fold(0.0, f64::max) * 1.3 + 12.0;
        let (x, width, justification) = match first.anchor {
            Anchor::Start => (first.anchor_x, width, "left"),
            Anchor::Middle => {
                let half = (width / 2.0).min(first.anchor_x.max(1.0));
                (first.anchor_x - half, half * 2.0, "center")
            }
            Anchor::End => {
                let width = width.min(first.anchor_x.max(1.0));
                (first.anchor_x - width, width, "right")
            }
        };
        let line = (self.line_height() * 20.0).round().max(1.0) as i64;
        let height = line as f64 / 20.0 * self.rows.len() as f64;
        let (cx, cy) = (points_to_emu(width), points_to_emu(height));
        let x = super::drawingml::emu(x * super::EMU_PER_POINT);
        let y = super::drawingml::emu(self.top() * super::EMU_PER_POINT);
        let paragraph = format!(
            r#"<w:p><w:pPr><w:widowControl w:val="0"/><w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="exact"/><w:ind w:left="0" w:right="0"/><w:jc w:val="{justification}"/></w:pPr>{}</w:p>"#,
            self.runs()
        );
        format!(
            r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="{id}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{x}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{y}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="{id}" name="Text {id}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></wps:spPr><wps:txbx><w:txbxContent>{paragraph}</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback/></mc:AlternateContent></w:r>"#
        )
    }

    fn runs(&self) -> String {
        let mut runs = String::new();
        for (index, row) in self.rows.iter().enumerate() {
            if index > 0 {
                runs.push_str("<w:r><w:br/></w:r>");
            }
            let tabbed = row.len() > 1;
            for line in row {
                if tabbed {
                    // The tab takes the face and size of the text it leads
                    // to: Word sets a line's height and descent from every
                    // run on it, tabs included, and the document default
                    // would make the line deeper than the drawing's.
                    let lead = line.runs.first().map_or_else(String::new, |run| {
                        let face = super::scene::escape_attribute(&run.family);
                        let half_points = half_points(run.size);
                        format!(
                            r#"<w:rPr><w:rFonts w:ascii="{face}" w:hAnsi="{face}" w:eastAsia="{face}" w:cs="{face}"/><w:sz w:val="{half_points}"/><w:szCs w:val="{half_points}"/></w:rPr>"#
                        )
                    });
                    runs.push_str(&format!("<w:r>{lead}<w:tab/></w:r>"));
                }
                for run in &line.runs {
                    runs.push_str(&word_run(run));
                }
            }
        }
        runs
    }

    fn paragraph(&self, before: i64, line: i64, page_width: f64) -> String {
        let first_row = &self.rows[0];
        let page_twips = points_to_twips(page_width);
        let mut tabs = String::new();
        let (indent, justification) = if first_row.len() == 1 {
            let only = &first_row[0];
            let x = points_to_twips(only.anchor_x.max(0.0));
            match only.anchor {
                Anchor::Start => (format!(r#"<w:ind w:left="{x}" w:right="0"/>"#), "left"),
                Anchor::End => (
                    format!(
                        r#"<w:ind w:left="0" w:right="{}"/>"#,
                        (page_twips - x).max(0)
                    ),
                    "right",
                ),
                Anchor::Middle => (
                    format!(
                        r#"<w:ind w:left="{}" w:right="{}"/>"#,
                        (2 * x - page_twips).max(0),
                        (page_twips - 2 * x).max(0)
                    ),
                    "center",
                ),
            }
        } else {
            let mut stops = first_row
                .iter()
                .map(|line| {
                    let kind = match line.anchor {
                        Anchor::Start => "left",
                        Anchor::Middle => "center",
                        Anchor::End => "right",
                    };
                    (points_to_twips(line.anchor_x.max(0.0)), kind)
                })
                .collect::<Vec<_>>();
            stops.sort_by_key(|(position, _)| *position);
            stops.dedup_by_key(|(position, _)| *position);
            tabs = format!(
                "<w:tabs>{}</w:tabs>",
                stops
                    .iter()
                    .map(|(position, kind)| format!(
                        r#"<w:tab w:val="{kind}" w:pos="{position}"/>"#
                    ))
                    .collect::<String>()
            );
            (r#"<w:ind w:left="0" w:right="0"/>"#.to_owned(), "left")
        };
        let runs = self.runs();
        format!(
            r#"<w:p><w:pPr><w:widowControl w:val="0"/>{tabs}<w:spacing w:before="{before}" w:after="0" w:line="{line}" w:lineRule="exact"/>{indent}<w:jc w:val="{justification}"/></w:pPr>{runs}</w:p>"#
        )
    }
}

fn into_blocks(rows: Vec<Vec<FlowLine>>) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for row in rows {
        if let Some(block) = blocks.last_mut() {
            let previous = block.rows.last().expect("a row");
            if row.len() == 1 && previous.len() == 1 {
                let (a, b) = (&previous[0], &row[0]);
                let gap = b.baseline - a.baseline;
                let same_start = a.anchor == Anchor::Start
                    && b.anchor == Anchor::Start
                    && (a.anchor_x - b.anchor_x).abs() <= 1.0;
                let same_size = (a.size - b.size).abs() <= 0.5;
                let steady = match block.pitch {
                    Some(pitch) => (gap - pitch).abs() <= pitch * 0.1,
                    None => (1.0..=1.8).contains(&(gap / a.size)),
                };
                if same_start && same_size && steady {
                    block.pitch.get_or_insert(gap);
                    block.rows.push(row);
                    continue;
                }
            }
        }
        blocks.push(Block {
            rows: vec![row],
            pitch: None,
        });
    }
    blocks
}

/// A font size in Word's half points, inside the range Word accepts.
fn half_points(size: f64) -> i64 {
    (size * 2.0).round().clamp(2.0, 3276.0) as i64
}

fn word_run(run: &TextRun) -> String {
    let face = super::scene::escape_attribute(&run.family);
    let mut properties = format!(
        r#"<w:rFonts w:ascii="{face}" w:hAnsi="{face}" w:eastAsia="{face}" w:cs="{face}"/>"#
    );
    if run.bold {
        properties.push_str("<w:b/><w:bCs/>");
    }
    if run.italic {
        properties.push_str("<w:i/><w:iCs/>");
    }
    if run.strike {
        properties.push_str("<w:strike/>");
    }
    properties.push_str(&format!(r#"<w:color w:val="{}"/>"#, run.color.hex()));
    let half_points = half_points(run.size);
    properties.push_str(&format!(
        r#"<w:sz w:val="{half_points}"/><w:szCs w:val="{half_points}"/>"#
    ));
    if run.underline {
        properties.push_str(r#"<w:u w:val="single"/>"#);
    }
    match run.shift {
        Shift::Super => properties.push_str(r#"<w:vertAlign w:val="superscript"/>"#),
        Shift::Sub => properties.push_str(r#"<w:vertAlign w:val="subscript"/>"#),
        Shift::Baseline => {}
    }
    format!(
        r#"<w:r><w:rPr>{properties}</w:rPr><w:t xml:space="preserve">{}</w:t></w:r>"#,
        escape_text(&run.text)
    )
}

fn section_properties(page: &SvgPage, top: f64, section_break: bool) -> String {
    let width = points_to_twips(page.width_points);
    let height = points_to_twips(page.height_points);
    let orientation = if page.width_points > page.height_points {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let section_type = if section_break {
        r#"<w:type w:val="nextPage"/>"#
    } else {
        ""
    };
    let top = (top * 20.0).round().clamp(0.0, 31_680.0) as i64;
    format!(
        r#"<w:sectPr>{section_type}<w:pgSz w:w="{width}" w:h="{height}"{orientation}/><w:pgMar w:top="{top}" w:right="0" w:bottom="0" w:left="0" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr>"#
    )
}

fn picture_graphic(
    id: usize,
    name: &str,
    png: &str,
    svg: Option<&str>,
    cx: i64,
    cy: i64,
    image: Option<&ImageItem>,
) -> String {
    let svg = svg.map_or_else(String::new, |svg| {
        format!(
            r#"<a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="{svg}"/></a:ext></a:extLst>"#
        )
    });
    let alpha = image
        .map(|image| image.opacity)
        .filter(|alpha| *alpha < 0.999)
        .map_or_else(String::new, |alpha| {
            format!(
                r#"<a:alphaModFix amt="{}"/>"#,
                (alpha * 100_000.0).round() as i64
            )
        });
    let placement = Placement {
        scale: 1.0,
        offset_x: 0.0,
        offset_y: 0.0,
    };
    let crop = image
        .and_then(|image| image.crop)
        .map_or_else(String::new, drawingml::source_rect);
    let geometry = drawingml::preset_geometry(
        image.map_or(ImageGeometry::Rect, |image| image.geometry),
        cx,
        cy,
        &placement,
    );
    let line = drawingml::line(image.and_then(|image| image.outline.as_deref()), &placement);
    let shadow = drawingml::shadow(image.and_then(|image| image.shadow.as_ref()), &placement);
    format!(
        r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="{name} {id}"/><pic:cNvPicPr><a:picLocks noChangeAspect="1"/></pic:cNvPicPr></pic:nvPicPr><pic:blipFill><a:blip r:embed="{png}">{alpha}{svg}</a:blip>{crop}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>{geometry}<a:noFill/>{line}{shadow}</pic:spPr></pic:pic></a:graphicData></a:graphic>"#
    )
}

#[allow(clippy::too_many_arguments)]
fn anchor(
    id: usize,
    name: &str,
    png: &str,
    svg: Option<&str>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    behind: bool,
    image: Option<&ImageItem>,
) -> String {
    let cx = points_to_emu(width);
    let cy = points_to_emu(height);
    let x = super::drawingml::emu(x * super::EMU_PER_POINT);
    let y = super::drawingml::emu(y * super::EMU_PER_POINT);
    let graphic = picture_graphic(id, name, png, svg, cx, cy, image);
    let behind = u8::from(behind);
    format!(
        r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="{id}" behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{x}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{y}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="{id}" name="{name} {id}"/><wp:cNvGraphicFramePr/>{graphic}</wp:anchor></w:drawing></w:r>"#
    )
}

fn image_anchor(id: usize, relationship: &str, image: &ImageItem) -> String {
    anchor(
        id,
        "Image",
        relationship,
        None,
        image.center.x - image.width / 2.0,
        image.center.y - image.height / 2.0,
        image.width,
        image.height,
        false,
        Some(image),
    )
}
