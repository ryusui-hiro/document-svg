//! Laying a parsed Word document out on pages and drawing it: paragraphs,
//! line wrapping, tab stops, tables, floating images and text boxes, and
//! page and note fields.

use std::collections::HashMap;

use super::styles::{
    Frame, Numbering, NumberingCounters, ParagraphStyle, TabKind, TabLeader, TabStop,
};
use super::{
    Block, BorderLine, CELL_BORDER, CELL_MARGIN, CellAlign, DocumentModel, FloatingTextBox,
    InlineImage, LineSpacing, NOTE_FIELD_END, NOTE_FIELD_START, PAGE_BREAK_MARKER,
    PAGE_FIELD_MARKER, PageSetup, Paragraph, StoryReferences, Table, TableBorders, TableCell,
    TableRow, TextFlow, VerticalMerge, deduplicate, fmt, grid_metrics, line_font, line_metrics,
};
use crate::convert::PageConsumer;
use crate::error::{Error, Result};
use crate::ir::{
    IDENTITY, LineCap, Matrix, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::line_break::{breaks_between, hangs};
use crate::ooxml::text_advance_factor;
use crate::ooxml::vertical_text::{
    HORIZONTAL_IN_VERTICAL_START, settle_horizontal_in_vertical, turn_node,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct NoteReference {
    kind: char,
    id: String,
}

struct Layout<'a> {
    /// The page the body is laid out in: the section's page, or that page
    /// turned on its side for a vertical section.
    setup: PageSetup,
    /// The section's page as it is printed.
    physical: PageSetup,
    /// Nodes of the page already in place on the printed page, which a
    /// vertical section does not turn: headers, footers, pictures and text
    /// boxes.
    upright: Vec<std::ops::Range<usize>>,
    numbering: &'a Numbering,
    footnotes: &'a HashMap<String, Vec<Paragraph>>,
    endnotes: &'a HashMap<String, Vec<Paragraph>>,
    comments: &'a HashMap<String, Vec<Paragraph>>,
    stories: &'a HashMap<String, Vec<Block>>,
    story_references: StoryReferences,
    section_first_page: usize,
    sink: &'a mut dyn PageConsumer,
    max_pages: usize,
    page: Page,
    y: f64,
    warnings: Vec<String>,
    node_counter: usize,
    numbering_counters: NumberingCounters,
    pending_notes: Vec<NoteReference>,
    default_tab: f64,
    pages_emitted: usize,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_document(
    document: DocumentModel,
    numbering: &Numbering,
    footnotes: &HashMap<String, Vec<Paragraph>>,
    endnotes: &HashMap<String, Vec<Paragraph>>,
    comments: &HashMap<String, Vec<Paragraph>>,
    default_tab: f64,
    sink: &mut dyn PageConsumer,
    max_pages: usize,
) -> Result<Vec<String>> {
    let initial_story_references = document
        .section_ranges
        .first()
        .map(|section| section.stories.clone())
        .unwrap_or_default();
    let mut layout = Layout {
        setup: document.page.flow(),
        physical: document.page.clone(),
        upright: Vec::new(),
        numbering,
        footnotes,
        endnotes,
        comments,
        stories: &document.stories,
        story_references: initial_story_references,
        section_first_page: 1,
        sink,
        max_pages,
        page: Page::new(1, document.page.width, document.page.height, "docx"),
        y: document.page.flow().margin_top,
        warnings: document.warnings,
        node_counter: 0,
        numbering_counters: NumberingCounters::default(),
        pending_notes: Vec::new(),
        default_tab,
        pages_emitted: 0,
    };
    layout.page.description = "DOCX page approximated with deterministic Rust layout".into();
    layout.add_repeating_stories()?;
    let mut block_start = 0usize;
    for (section_index, section) in document.section_ranges.iter().enumerate() {
        if section_index > 0 {
            layout.switch_section(&section.setup, &section.stories)?;
        }
        let block_end = section
            .end_block
            .min(document.blocks.len())
            .max(block_start);
        for (index, block) in document.blocks[..block_end]
            .iter()
            .enumerate()
            .skip(block_start)
        {
            layout.keep_with_next(&document.blocks[index..block_end])?;
            match block {
                Block::Paragraph(paragraph) => layout.paragraph(paragraph)?,
                Block::Table(table) => layout.table(table)?,
            }
        }
        block_start = block_end;
    }
    for block in &document.blocks[block_start..] {
        match block {
            Block::Paragraph(paragraph) => layout.paragraph(paragraph)?,
            Block::Table(table) => layout.table(table)?,
        }
    }
    layout.finish_document()?;
    Ok(deduplicate(layout.warnings))
}

impl Layout<'_> {
    /// Headers and footers stay horizontal on the printed page, in a vertical
    /// section too, as in Word.
    fn add_repeating_stories(&mut self) -> Result<()> {
        let start = self.page.nodes.len();
        let flow = std::mem::replace(&mut self.setup, self.physical.clone());
        let result = self.add_page_stories();
        self.setup = flow;
        self.keep_upright(start);
        result
    }

    /// Leaves the nodes from `start` on, placed on the printed page already,
    /// where they are when a vertical section turns the page.
    fn keep_upright(&mut self, start: usize) {
        if self.physical.flow != TextFlow::Horizontal && start < self.page.nodes.len() {
            self.upright.push(start..self.page.nodes.len());
        }
    }

    /// A vertical section's page is laid out turned on its side; this turns
    /// it back, standing its kana and kanji upright.
    fn turn_page(&mut self) {
        let flow = self.physical.flow;
        if flow == TextFlow::Horizontal {
            return;
        }
        let matrix = if flow == TextFlow::Downward {
            self.physical.turn_matrix()
        } else {
            IDENTITY
        };
        let nodes = std::mem::take(&mut self.page.nodes);
        let mut turned = Vec::with_capacity(nodes.len());
        for (index, node) in nodes.into_iter().enumerate() {
            if self.upright.iter().any(|range| range.contains(&index)) {
                turned.push(node);
            } else {
                turned.extend(turn_node(node, matrix, true));
            }
        }
        self.page.nodes = turned;
        self.upright.clear();
    }

    /// Takes the marks of horizontal-in-vertical runs out of the page,
    /// turning those not set in vertical text a quarter back, as Word does.
    fn settle_horizontal_in_vertical(&mut self) {
        if !self.page.nodes.iter().any(|node| {
            matches!(node, Node::Text { runs, .. } if runs.iter().any(|run| run.text.contains(HORIZONTAL_IN_VERTICAL_START)))
        }) {
            return;
        }
        let nodes = std::mem::take(&mut self.page.nodes);
        self.page.nodes = nodes
            .into_iter()
            .flat_map(settle_horizontal_in_vertical)
            .collect();
    }

    /// Where a box laid out at (`x`, `y`) in the turned page of a vertical
    /// section, `along` long down its column and `across` wide, sits on the
    /// printed page: its left, top, width and height.
    fn upright_box(&self, x: f64, y: f64, along: f64, across: f64) -> (f64, f64, f64, f64) {
        (self.physical.width - y - across, x, across, along)
    }

    fn warn_once(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn add_page_stories(&mut self) -> Result<()> {
        let first_page = self.page.number == self.section_first_page;
        let even_page = self.page.number.is_multiple_of(2);
        let header_id = if first_page && self.story_references.title_page {
            self.story_references
                .header_first
                .as_ref()
                .or(self.story_references.header_default.as_ref())
        } else if even_page {
            self.story_references
                .header_even
                .as_ref()
                .or(self.story_references.header_default.as_ref())
        } else {
            self.story_references.header_default.as_ref()
        }
        .cloned();
        let footer_id = if first_page && self.story_references.title_page {
            self.story_references
                .footer_first
                .as_ref()
                .or(self.story_references.footer_default.as_ref())
        } else if even_page {
            self.story_references
                .footer_even
                .as_ref()
                .or(self.story_references.footer_default.as_ref())
        } else {
            self.story_references.footer_default.as_ref()
        }
        .cloned();
        let header = header_id
            .as_deref()
            .and_then(|id| self.stories.get(id))
            .map_or(&[][..], Vec::as_slice);
        let footer = footer_id
            .as_deref()
            .and_then(|id| self.stories.get(id))
            .map_or(&[][..], Vec::as_slice);
        self.add_story(header, false)?;
        self.add_story(footer, true)
    }

    fn add_story(&mut self, blocks: &[Block], footer: bool) -> Result<()> {
        if blocks.is_empty() {
            return Ok(());
        }
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let mut y = if footer {
            self.setup.height - self.setup.margin_bottom + 10.0
        } else {
            10.0
        };
        for block in blocks {
            match block {
                Block::Paragraph(paragraph) => {
                    let materialized = materialize_page_fields(&paragraph.runs, self.page.number);
                    let lines = wrap_runs(&materialized, &LineRoom::even(available));
                    for runs in lines {
                        let font_size = runs.iter().map(|run| run.font_size).fold(10.0, f64::max);
                        y += font_size;
                        let anchor = paragraph.style.anchor();
                        let x = match anchor {
                            TextAnchor::Start => self.setup.margin_left,
                            TextAnchor::Middle => self.setup.width / 2.0,
                            TextAnchor::End => self.setup.width - self.setup.margin_right,
                        };
                        let mut segments = place_tabbed_line(
                            runs,
                            x,
                            anchor,
                            self.setup.margin_left,
                            &paragraph.style.tabs,
                            None,
                            self.default_tab,
                        );
                        if paragraph.style.right_to_left() {
                            embed_right_to_left(&mut segments);
                        }
                        let kind = if footer { "footer" } else { "header" };
                        self.push_line_segments(
                            segments,
                            y,
                            &format!("docx-{kind}-{}", self.page.number),
                            &SourceMeta {
                                kind: kind.into(),
                                semantic_role: "repeating-story".into(),
                                ..SourceMeta::default()
                            },
                            None,
                        );
                        y += font_size * 0.15;
                    }
                    for image in &paragraph.images {
                        self.node_counter += 1;
                        self.page.nodes.push(Node::Image {
                            id: format!(
                                "docx-{}-image-{}-{}",
                                if footer { "footer" } else { "header" },
                                self.page.number,
                                self.node_counter
                            ),
                            href: image.href.clone(),
                            x: self.setup.margin_left,
                            y,
                            width: image.width.min(available),
                            height: image.height,
                            transform: IDENTITY,
                            opacity: 1.0,
                            clip_id: None,
                            meta: SourceMeta {
                                kind: if footer {
                                    "footer-image"
                                } else {
                                    "header-image"
                                }
                                .into(),
                                alt_text: image.alt_text.clone(),
                                ..SourceMeta::default()
                            },
                        });
                    }
                }
                Block::Table(table) => self.add_story_table(table, &mut y, footer),
            }
        }
        Ok(())
    }

    fn add_story_table(&mut self, table: &Table, y: &mut f64, footer: bool) {
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let column_count = table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.grid_span.max(1))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
            .max(table.grid_widths.len());
        if column_count == 0 {
            return;
        }
        let widths = if table.grid_widths.len() >= column_count {
            let total = table.grid_widths.iter().take(column_count).sum::<f64>();
            if total > 0.0 {
                table
                    .grid_widths
                    .iter()
                    .take(column_count)
                    .map(|width| width / total * available)
                    .collect::<Vec<_>>()
            } else {
                vec![available / column_count as f64; column_count]
            }
        } else {
            vec![available / column_count as f64; column_count]
        };
        // Headers and footers are laid out on the printed page, so their
        // cells take their own direction in a vertical section too.
        let room = CellRoom {
            vertical_section: false,
            longest_column: (self.setup.height - self.setup.margin_top - self.setup.margin_bottom)
                .max(12.0),
            default_tab: self.default_tab,
        };
        for (row_index, row) in table.rows.iter().enumerate() {
            let row_height = table_row_height(row, &widths, room);
            let mut x = self.setup.margin_left;
            let mut column_index = 0usize;
            for cell in &row.cells {
                if column_index >= widths.len() {
                    break;
                }
                let span = cell.grid_span.max(1).min(widths.len() - column_index);
                let width = widths[column_index..column_index + span]
                    .iter()
                    .sum::<f64>();
                self.node_counter += 1;
                self.page.nodes.push(Node::Path {
                    id: format!("docx-story-table-cell-{}", self.node_counter),
                    d: format!(
                        "M {} {} H {} V {} H {} Z",
                        fmt(x),
                        fmt(*y),
                        fmt(x + width),
                        fmt(*y + row_height),
                        fmt(x)
                    ),
                    fill_rule: "nonzero".into(),
                    fill: cell.fill.as_deref().map_or(Paint::None, Paint::solid),
                    stroke: Stroke::default(),
                    transform: IDENTITY,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: if footer {
                            "footer-table-cell"
                        } else {
                            "header-table-cell"
                        }
                        .into(),
                        source_id: format!("R{}C{}", row_index + 1, column_index + 1),
                        semantic_role: "repeating-story-cell".into(),
                        ..SourceMeta::default()
                    },
                });
                let edges = cell_edges(
                    &table.borders,
                    &cell.borders,
                    row_index == 0,
                    row_index + 1 == table.rows.len(),
                    column_index == 0,
                    column_index + span >= widths.len(),
                );
                self.push_cell_borders(
                    edges,
                    x,
                    *y,
                    width,
                    row_height,
                    if footer {
                        "footer-table-border"
                    } else {
                        "header-table-border"
                    },
                    &format!("R{}C{}", row_index + 1, column_index + 1),
                );
                let flow = cell.flow(room);
                let (origin_x, origin_y, frame_width, frame_height, inset_x, inset_y) =
                    if flow.turned() {
                        (0.0, 0.0, row_height, width, CELL_BORDER / 2.0, CELL_MARGIN)
                    } else {
                        (x, *y, width, row_height, CELL_MARGIN, CELL_BORDER / 2.0)
                    };
                let first_node = self.page.nodes.len();
                let mut cell_y = origin_y + inset_y;
                for paragraph in &cell.paragraphs {
                    let materialized = materialize_page_fields(&paragraph.runs, self.page.number);
                    let anchor = paragraph.style.anchor();
                    let text_x = match anchor {
                        TextAnchor::Start => origin_x + inset_x,
                        TextAnchor::Middle => origin_x + frame_width / 2.0,
                        TextAnchor::End => origin_x + frame_width - inset_x,
                    };
                    let spacing = paragraph
                        .style
                        .line_spacing
                        .unwrap_or(LineSpacing::Multiple(1.0));
                    cell_y += paragraph.style.space_before.unwrap_or(0.0);
                    for runs in wrap_runs(
                        &materialized,
                        &LineRoom::even((frame_width - 2.0 * inset_x).max(6.0)),
                    ) {
                        if runs.is_empty() {
                            continue;
                        }
                        let (font_size, family) = line_font(&runs);
                        let (line_height, ascent) =
                            line_metrics(spacing, font_size.max(1.0), family);
                        let baseline = line_baseline(
                            flow,
                            cell_y,
                            line_height,
                            ascent,
                            (origin_y, origin_y + frame_height),
                        );
                        cell_y += line_height;
                        let mut segments = place_tabbed_line(
                            runs,
                            text_x,
                            anchor,
                            origin_x + inset_x,
                            &paragraph.style.tabs,
                            None,
                            self.default_tab,
                        );
                        if paragraph.style.right_to_left() {
                            embed_right_to_left(&mut segments);
                        }
                        self.push_line_segments(
                            segments,
                            baseline,
                            "docx-story-table-text",
                            &SourceMeta {
                                kind: if footer {
                                    "footer-table-text"
                                } else {
                                    "header-table-text"
                                }
                                .into(),
                                semantic_role: "repeating-story-cell".into(),
                                ..SourceMeta::default()
                            },
                            None,
                        );
                    }
                    cell_y += paragraph.style.space_after.unwrap_or(0.0);
                }
                self.turn_laid_out_text(
                    first_node,
                    flow,
                    flow.cell_matrix(x, *y, width, row_height),
                );
                x += width;
                column_index += span;
            }
            *y += row_height;
        }
    }

    /// Turns the text of a vertical cell or frame, laid out from
    /// `first_node` on in its turned frame, onto the page, and turns its East
    /// Asian characters back where its direction asks for that.
    fn turn_laid_out_text(&mut self, first_node: usize, flow: TextFlow, matrix: Matrix) {
        if flow == TextFlow::Horizontal || first_node >= self.page.nodes.len() {
            return;
        }
        let laid_out = self.page.nodes.split_off(first_node);
        for node in laid_out {
            self.page
                .nodes
                .extend(turn_node(node, matrix, flow.turns_east_asian()));
        }
    }

    fn push_line_segments(
        &mut self,
        segments: Vec<LineSegment>,
        y: f64,
        id_prefix: &str,
        meta: &SourceMeta,
        clip_id: Option<&str>,
    ) {
        for segment in segments {
            if let Some((start, end, leader, paint)) = segment.leader {
                let (offset, dash_array, line_cap, width) = match leader {
                    TabLeader::Dot => (0.0, vec![0.01, 2.6], LineCap::Round, 0.9),
                    TabLeader::Hyphen => (-2.5, vec![3.0, 2.0], LineCap::Butt, 0.6),
                    _ => (1.5, Vec::new(), LineCap::Butt, 0.6),
                };
                self.node_counter += 1;
                self.page.nodes.push(Node::Path {
                    id: format!("{id_prefix}-leader-{}", self.node_counter),
                    d: format!(
                        "M {} {} H {}",
                        fmt(start + 1.0),
                        fmt(y + offset),
                        fmt(end - 1.0)
                    ),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: Stroke {
                        paint,
                        width,
                        line_cap,
                        miter_limit: 10.0,
                        dash_array,
                        ..Stroke::default()
                    },
                    transform: IDENTITY,
                    clip_id: clip_id.map(str::to_owned),
                    meta: SourceMeta {
                        kind: "tab-leader".into(),
                        ..meta.clone()
                    },
                });
            }
            if segment.runs.is_empty() {
                continue;
            }
            self.node_counter += 1;
            self.page.nodes.push(Node::Text {
                id: format!("{id_prefix}-{}", self.node_counter),
                x: segment.x,
                y,
                runs: segment.runs,
                anchor: segment.anchor,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: clip_id.map(str::to_owned),
                meta: meta.clone(),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_cell_borders(
        &mut self,
        edges: [Option<BorderLine>; 4],
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        kind: &str,
        source_id: &str,
    ) {
        let paths = [
            format!("M {} {} H {}", fmt(x), fmt(y), fmt(x + width)),
            format!("M {} {} V {}", fmt(x + width), fmt(y), fmt(y + height)),
            format!("M {} {} H {}", fmt(x), fmt(y + height), fmt(x + width)),
            format!("M {} {} V {}", fmt(x), fmt(y), fmt(y + height)),
        ];
        for (edge, d) in edges.into_iter().zip(paths) {
            let Some(line) = edge else {
                continue;
            };
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("docx-{kind}-{}", self.node_counter),
                d,
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: Stroke {
                    paint: Paint::solid(&line.color),
                    width: line.width,
                    line_cap: LineCap::Square,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: kind.into(),
                    source_id: source_id.into(),
                    semantic_role: "cell-border".into(),
                    ..SourceMeta::default()
                },
            });
        }
    }

    /// Starts a new page where a heading would otherwise stand alone at the
    /// foot of this one: `<w:keepNext>` paragraphs go with the first line of
    /// what follows them.
    fn keep_with_next(&mut self, blocks: &[Block]) -> Result<()> {
        let kept = blocks
            .iter()
            .take_while(|block| {
                matches!(block, Block::Paragraph(paragraph)
                    if paragraph.style.keep_next == Some(true)
                        && paragraph.style.frame.is_none()
                        && !paragraph.page_break_before)
            })
            .take(8)
            .count();
        if kept == 0 || kept == blocks.len() || self.page.nodes.is_empty() {
            return Ok(());
        }
        let mut height = 0.0;
        for (index, block) in blocks[..=kept].iter().enumerate() {
            let Block::Paragraph(paragraph) = block else {
                // The first row of a table: a line of it is enough.
                height += 14.0;
                continue;
            };
            if paragraph.page_break_before {
                return Ok(());
            }
            let lines = self.line_heights(paragraph);
            height += paragraph.style.space_before.unwrap_or(0.0);
            if index == kept {
                height += lines.first().copied().unwrap_or(0.0);
            } else {
                height += lines.iter().sum::<f64>() + paragraph.style.space_after.unwrap_or(8.0);
            }
        }
        if self.y + height > self.bottom() && height < self.bottom() - self.setup.margin_top {
            self.flush_page(true)?;
        }
        Ok(())
    }

    /// How tall a paragraph's lines will be, without its number.
    fn line_heights(&self, paragraph: &Paragraph) -> Vec<f64> {
        let style = &paragraph.style;
        let grid = self
            .setup
            .line_grid
            .filter(|_| style.snap_to_grid != Some(false));
        if paragraph.is_blank_line() {
            return vec![blank_line_height(paragraph, grid)];
        }
        let indents = style.left_indent.unwrap_or(0.0) + style.right_indent.unwrap_or(0.0);
        let width = self.setup.width - self.setup.margin_left - self.setup.margin_right - indents;
        let room = LineRoom::of(style, width.max(12.0), self.default_tab);
        let spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let images = paragraph
            .images
            .iter()
            .filter(|image| !image.floating)
            .map(|image| image.height);
        images
            .chain(
                wrap_runs(&paragraph.runs, &room)
                    .iter()
                    .filter(|runs| !runs.is_empty())
                    .map(|runs| {
                        let (size, family) = line_font(runs);
                        grid_metrics(spacing, size.max(1.0), family, grid).0
                    }),
            )
            .collect()
    }

    fn paragraph(&mut self, paragraph: &Paragraph) -> Result<()> {
        let Some(frame) = paragraph
            .style
            .frame
            .as_ref()
            .filter(|_| self.physical.vertical())
        else {
            return self.paragraph_in_flow(paragraph, None);
        };
        // A frame in a vertical section stands on the printed page, placed
        // from its margins, and its text runs the section's way unless the
        // paragraph names its own direction.
        if paragraph.page_break_before && !self.page.nodes.is_empty() {
            self.flush_page(true)?;
        }
        if !matches!(frame.vertical.as_str(), "page" | "margin") {
            self.warn_paragraph_anchor("paragraph");
        }
        let start = self.page.nodes.len();
        let turned = std::mem::replace(&mut self.setup, self.physical.clone());
        let section_flow = std::mem::take(&mut self.physical.flow);
        let flow_y = std::mem::replace(&mut self.y, self.setup.margin_top);
        let result = self.paragraph_in_flow(paragraph, Some(section_flow));
        self.y = flow_y;
        self.physical.flow = section_flow;
        self.setup = turned;
        if start < self.page.nodes.len() {
            self.upright.push(start..self.page.nodes.len());
        }
        result
    }

    /// Lays out a paragraph in the flow, or at its frame. `upright_frame` is
    /// the direction of a vertical section whose framed paragraph is being
    /// laid out on the printed page.
    fn paragraph_in_flow(
        &mut self,
        paragraph: &Paragraph,
        upright_frame: Option<TextFlow>,
    ) -> Result<()> {
        if upright_frame.is_none() && paragraph.page_break_before && !self.page.nodes.is_empty() {
            self.flush_page(true)?;
        }
        let style = &paragraph.style;
        let vertical = self.physical.vertical();
        // Word turns a paragraph's own text direction only in a frame.
        let frame_flow = style
            .frame
            .as_ref()
            .map(|_| {
                style
                    .text_direction
                    .unwrap_or(upright_frame.unwrap_or_default())
            })
            .unwrap_or_default();
        // A framed paragraph is laid out at its frame and leaves the flow
        // where it was.
        let frame = style.frame.as_ref().map(|frame| {
            let x = match frame.horizontal.as_str() {
                "page" => frame.x,
                _ => self.setup.margin_left + frame.x,
            };
            let y = match frame.vertical.as_str() {
                "page" => frame.y,
                "margin" => self.setup.margin_top + frame.y,
                _ => self.y + frame.y,
            };
            let width = if frame.width > 0.0 {
                frame.width
            } else {
                self.setup.width - self.setup.margin_right - x
            };
            (x, y, width)
        });
        let flow_y = self.y;
        if let Some((_, y, _)) = frame {
            self.y = y;
        }
        self.y += style.space_before.unwrap_or(0.0);
        let (left, available) = match frame {
            Some((x, _, width)) => (
                x + style.left_indent.unwrap_or(0.0),
                (width - style.left_indent.unwrap_or(0.0) - style.right_indent.unwrap_or(0.0))
                    .max(12.0),
            ),
            None => {
                let left = self.setup.margin_left + style.left_indent.unwrap_or(0.0);
                let right = self.setup.margin_right + style.right_indent.unwrap_or(0.0);
                (left, (self.setup.width - left - right).max(12.0))
            }
        };
        // Pictures behind the text come first, then text boxes, then the
        // other pictures, as Word stacks them.
        for image in paragraph
            .images
            .iter()
            .filter(|image| image.floating && image.behind)
        {
            self.place_image(image, left, available)?;
        }
        for text_box in &paragraph.text_boxes {
            if vertical {
                self.upright_text_box(text_box)?;
                continue;
            }
            if !text_box.floating && self.y + text_box.height > self.bottom() {
                self.flush_page(true)?;
            }
            let position = floating_text_box_position(text_box, &self.setup, self.y);
            self.floating_text_box(text_box, position);
            if !text_box.floating {
                self.y += text_box.height + 4.0;
            }
        }
        for image in paragraph
            .images
            .iter()
            .filter(|image| !(image.floating && image.behind))
        {
            self.place_image(image, left, available)?;
        }
        let numbered_runs = self.numbered_runs(paragraph);
        if let (Some((x, y, _)), Some(frame_style)) = (frame, style.frame.as_ref())
            && frame_flow.turned()
        {
            let runs = self.materialize_fields(&numbered_runs);
            self.turned_frame_text(&runs, style, (x, y), frame_style, frame_flow);
            self.y = flow_y;
            return Ok(());
        }
        let first_text_node = self.page.nodes.len();
        let mut band = Band {
            style,
            // A framed paragraph is left without its shading and borders.
            joined: paragraph.joined,
            first: true,
            node: first_text_node,
        };
        let mut band_top = if band.joined.0 {
            self.y - style.space_before.unwrap_or(0.0)
        } else {
            self.y
        };
        if frame.is_none() {
            self.y += band.room(0);
        }
        let line_spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let grid = self
            .setup
            .line_grid
            .filter(|_| frame.is_none() && style.snap_to_grid != Some(false));
        let page_segments = split_runs_on_page_breaks(&numbered_runs);
        let mut paragraph_line_index = 0usize;
        for (segment_index, segment) in page_segments.iter().enumerate() {
            let materialized = self.materialize_fields(segment);
            let room = if segment_index == 0 {
                LineRoom::of(style, available, self.default_tab)
            } else {
                LineRoom::even(available)
            };
            for runs in wrap_runs(&materialized, &room) {
                if runs.is_empty() {
                    continue;
                }
                let (font_size, family) = line_font(&runs);
                // How tall the line is, and how far below its top the
                // baseline sits.
                let (line_height, ascent) =
                    grid_metrics(line_spacing, font_size.max(1.0), family, grid);
                if frame.is_none() && self.y + line_height > self.bottom() {
                    self.decorate(&band, (band_top, self.y), false);
                    self.flush_page(true)?;
                    band_top = self.y;
                    band.start(self.page.nodes.len());
                }
                let baseline = self.y + ascent;
                let anchor = style.anchor();
                let first_indent = if paragraph_line_index == 0 {
                    style.first_line_indent.unwrap_or(0.0)
                } else {
                    0.0
                };
                // A right-to-left paragraph indents its first line from the
                // right.
                let x = match anchor {
                    TextAnchor::Start => left + first_indent,
                    TextAnchor::Middle => left + available / 2.0,
                    TextAnchor::End if style.right_to_left() => left + available - first_indent,
                    TextAnchor::End => left + available,
                };
                // A hanging indent is also a tab stop for the first line,
                // which is how a list number's tab reaches the text column.
                let hanging = (first_indent < 0.0).then_some(left);
                let mut segments = place_tabbed_line(
                    runs,
                    x,
                    anchor,
                    self.setup.margin_left,
                    &style.tabs,
                    hanging,
                    self.default_tab,
                );
                if style.right_to_left() {
                    embed_right_to_left(&mut segments);
                }
                self.push_line_segments(
                    segments,
                    baseline,
                    "docx-text",
                    &SourceMeta {
                        kind: "text".into(),
                        semantic_role: "paragraph".into(),
                        ..SourceMeta::default()
                    },
                    None,
                );
                self.y += line_height;
                paragraph_line_index += 1;
            }
            if segment_index + 1 < page_segments.len() {
                self.decorate(&band, (band_top, self.y), false);
                self.flush_page(true)?;
                band_top = self.y;
                band.start(self.page.nodes.len());
            }
        }
        if frame.is_some() {
            // `lrTbV`: the lines stay, their East Asian characters lie down.
            self.turn_laid_out_text(first_text_node, frame_flow, IDENTITY);
            self.y = flow_y;
            return Ok(());
        }
        if paragraph.is_blank_line() && page_segments.len() == 1 && paragraph_line_index == 0 {
            // An empty paragraph is a blank line, of its mark's size. One at
            // the end of a page is not carried onto the next.
            let height = blank_line_height(paragraph, grid);
            self.y = (self.y + height).min(self.bottom().max(self.y));
        }
        self.y += band.room(2);
        let text_end = self.y;
        self.y += style.space_after.unwrap_or(8.0);
        let band_end = if band.joined.1 { self.y } else { text_end };
        self.decorate(&band, (band_top, band_end), true);
        Ok(())
    }

    /// Draws a paragraph's shading and borders behind its text, from `top`
    /// to `bottom` on this page. `last` says the paragraph ends here.
    fn decorate(&mut self, band: &Band<'_>, (top, bottom): (f64, f64), last: bool) {
        if !band.style.decorated() || bottom <= top {
            return;
        }
        let sides = band.style.borders.sides();
        let space = |side: usize| sides[side].map_or(0.0, |(_, space)| space);
        let (left, right) = band.style.decorated_indents();
        let x = self.setup.margin_left + left - space(1);
        let end = self.setup.width - self.setup.margin_right - right + space(3);
        let (width, height) = ((end - x).max(1.0), bottom - top);
        let start = self.page.nodes.len();
        if let Some(Some(fill)) = &band.style.shading {
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("docx-paragraph-shading-{}", self.node_counter),
                d: format!(
                    "M {} {} H {} V {} H {} Z",
                    fmt(x),
                    fmt(top),
                    fmt(x + width),
                    fmt(bottom),
                    fmt(x)
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::solid(fill),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "paragraph-shading".into(),
                    semantic_role: "decoration".into(),
                    ..SourceMeta::default()
                },
            });
        }
        let line = |side: usize| sides[side].map(|(line, _)| line.clone());
        let edges = [
            line(0).filter(|_| band.first && !band.joined.0),
            line(3),
            line(2).filter(|_| last && !band.joined.1),
            line(1),
        ];
        self.push_cell_borders(edges, x, top, width, height, "paragraph-border", "");
        // Behind the text that is already laid out.
        let drawn = self.page.nodes.split_off(start);
        let at = band.node.min(start);
        self.page.nodes.splice(at..at, drawn);
    }

    fn place_image(&mut self, image: &InlineImage, left: f64, available: f64) -> Result<()> {
        let vertical = self.physical.vertical();
        // The picture's extent along the line, and the room it takes from
        // the flow. An anchored picture keeps its own extent; one in the
        // text flow is narrowed to the line. In a vertical section that line
        // is a column, down which the upright picture's height runs.
        let (along, across) = if image.floating {
            (
                image.width,
                image.height * (image.width / image.width.max(1.0)),
            )
        } else if vertical {
            let height = image.height.min(available);
            (height, image.width * (height / image.height.max(1.0)))
        } else {
            let width = image.width.min(available);
            (width, image.height * (width / image.width.max(1.0)))
        };
        if !image.floating && self.y + across > self.bottom() {
            self.flush_page(true)?;
        }
        let start = self.page.nodes.len();
        let (image_x, image_y, displayed_width, displayed_height) = if image.floating {
            let (x, y) = if vertical {
                self.warn_paragraph_anchor(&image.vertical_relative);
                floating_image_position(image, &self.physical, self.physical.margin_top)
            } else {
                floating_image_position(image, &self.setup, self.y)
            };
            (x, y, along, across)
        } else if vertical {
            self.upright_box(left, self.y, along, across)
        } else {
            (left, self.y, along, across)
        };
        self.node_counter += 1;
        if let Some(chart) = &image.chart {
            self.page.nodes.extend(crate::ooxml::chart::render_chart(
                chart,
                image_x,
                image_y,
                displayed_width,
                displayed_height,
                &format!("docx-chart-{}", self.node_counter),
            ));
        } else {
            self.page.nodes.push(Node::Image {
                id: format!("docx-image-{}", self.node_counter),
                href: image.href.clone(),
                x: image_x,
                y: image_y,
                width: displayed_width,
                height: displayed_height,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    kind: if image.floating {
                        "floating-image"
                    } else {
                        "image"
                    }
                    .into(),
                    alt_text: image.alt_text.clone(),
                    ..SourceMeta::default()
                },
            });
        }
        self.keep_upright(start);
        if !image.floating {
            self.y += across + 4.0;
        }
        Ok(())
    }

    /// Lays out the text of a frame whose direction turns it, in the frame
    /// turned on its side from (0, 0), and turns it onto the page at
    /// (`x`, `y`). Its lines are as long as the frame is tall, or as its
    /// longest line when the frame leaves its height to the text; the frame
    /// is as wide as its lines when it names no width.
    fn turned_frame_text(
        &mut self,
        runs: &[TextRun],
        style: &ParagraphStyle,
        (x, y): (f64, f64),
        frame: &Frame,
        flow: TextFlow,
    ) {
        let longest =
            (self.setup.height - self.setup.margin_top - self.setup.margin_bottom).max(12.0);
        let natural = wrap_runs(runs, &LineRoom::even(f64::INFINITY))
            .iter()
            .map(|line| runs_width(line))
            .fold(0.0, f64::max)
            .min(longest)
            + 0.01;
        let along = match frame.height {
            Some((height, true)) => height,
            Some((height, false)) => natural.max(height),
            None => natural,
        }
        .max(6.0);
        let spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
        let lines: Vec<_> = wrap_runs(runs, &LineRoom::even(along))
            .into_iter()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (font, family) = line_font(&line);
                let (height, ascent) = line_metrics(spacing, font.max(1.0), family);
                (line, height, ascent)
            })
            .collect();
        let across = if frame.width > 0.0 {
            frame.width
        } else {
            lines.iter().map(|(_, height, _)| height).sum()
        };
        let anchor = style.anchor();
        let line_x = match anchor {
            TextAnchor::Start => 0.0,
            TextAnchor::Middle => along / 2.0,
            TextAnchor::End => along,
        };
        let first_node = self.page.nodes.len();
        let mut top = 0.0;
        for (line, height, ascent) in lines {
            let baseline = line_baseline(flow, top, height, ascent, (0.0, across));
            top += height;
            let mut segments = place_tabbed_line(
                line,
                line_x,
                anchor,
                0.0,
                &style.tabs,
                None,
                self.default_tab,
            );
            if style.right_to_left() {
                embed_right_to_left(&mut segments);
            }
            self.push_line_segments(
                segments,
                baseline,
                "docx-frame-text",
                &SourceMeta {
                    kind: "text".into(),
                    semantic_role: "paragraph".into(),
                    ..SourceMeta::default()
                },
                None,
            );
        }
        self.turn_laid_out_text(first_node, flow, flow.cell_matrix(x, y, across, along));
    }

    /// A vertical section places Word's anchored pictures, text boxes and frames on
    /// the printed page, from its margins. One anchored to its paragraph
    /// would need the paragraph's column, which is not followed.
    fn warn_paragraph_anchor(&mut self, vertical_relative: &str) {
        if !matches!(
            vertical_relative,
            "page" | "margin" | "topMargin" | "bottomMargin"
        ) {
            self.warn_once(
                "DOCX picture, text box or frame anchored to a paragraph in a vertical tbRl section is placed from the top margin, not from its paragraph"
                    .into(),
            );
        }
    }

    /// A text box in a vertical section stays upright on the printed page,
    /// with its own text horizontal, as Word draws it. One in the text flow
    /// takes its width from the columns.
    fn upright_text_box(&mut self, text_box: &FloatingTextBox) -> Result<()> {
        if !text_box.floating && self.y + text_box.width > self.bottom() {
            self.flush_page(true)?;
        }
        let start = self.page.nodes.len();
        let position = if text_box.floating {
            self.warn_paragraph_anchor(&text_box.vertical_relative);
            floating_text_box_position(text_box, &self.physical, self.physical.margin_top)
        } else {
            let (x, y, _, _) = self.upright_box(
                self.setup.margin_left,
                self.y,
                text_box.height,
                text_box.width,
            );
            (x, y)
        };
        self.floating_text_box(text_box, position);
        self.keep_upright(start);
        if !text_box.floating {
            self.y += text_box.width + 4.0;
        }
        Ok(())
    }

    fn floating_text_box(&mut self, text_box: &FloatingTextBox, (x, y): (f64, f64)) {
        let width = text_box.width.max(1.0);
        let height = text_box.height.max(1.0);
        self.node_counter += 1;
        let clip_id = format!("docx-text-box-clip-{}", self.node_counter);
        // The clip is sized once the content is laid out. Word's default for a
        // text box is `noAutofit`, which lets text spill past the frame rather
        // than disappear, so a clip fixed to the declared height would hide
        // paragraphs the author can see.
        let clip_index = self.page.clips.len();
        self.page.clips.push(crate::ir::ClipPath {
            id: clip_id.clone(),
            d: String::new(),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        self.page.nodes.push(Node::Path {
            id: format!("docx-floating-text-box-{}", self.node_counter),
            d: format!(
                "M {} {} H {} V {} H {} Z",
                fmt(x),
                fmt(y),
                fmt(x + width),
                fmt(y + height),
                fmt(x)
            ),
            fill_rule: "nonzero".into(),
            fill: text_box.fill.clone(),
            stroke: text_box.stroke.clone(),
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "floating-text-box".into(),
                alt_text: text_box.alt_text.clone(),
                ..SourceMeta::default()
            },
        });
        // Without insets of its own, the box keeps 4 points all round.
        let [inset_left, inset_top, inset_right] = text_box.insets.unwrap_or([4.0; 3]);
        let mut text_y = y + inset_top;
        for paragraph in &text_box.paragraphs {
            for image in &paragraph.images {
                let image_width = image.width.min((width - 8.0).max(1.0));
                let image_height = image.height * (image_width / image.width.max(1.0));
                self.node_counter += 1;
                self.page.nodes.push(Node::Image {
                    id: format!("docx-text-box-image-{}", self.node_counter),
                    href: image.href.clone(),
                    x: x + 4.0,
                    y: text_y,
                    width: image_width,
                    height: image_height,
                    transform: IDENTITY,
                    opacity: 1.0,
                    clip_id: Some(clip_id.clone()),
                    meta: SourceMeta {
                        kind: "text-box-image".into(),
                        alt_text: image.alt_text.clone(),
                        ..SourceMeta::default()
                    },
                });
                text_y += image_height + 2.0;
            }
            let numbered = self.numbered_runs(paragraph);
            let materialized = self.materialize_fields(&numbered);
            let spacing = paragraph.style.line_spacing;
            for runs in wrap_runs(
                &materialized,
                &LineRoom::even((width - inset_left - inset_right).max(6.0)),
            ) {
                // A paragraph that names its line spacing is laid out as in
                // the body; otherwise one line per font size, as before.
                let advance = match spacing {
                    Some(spacing) => {
                        let (size, family) = line_font(&runs);
                        let (height, ascent) = line_metrics(spacing, size.max(1.0), family);
                        text_y += ascent;
                        height - ascent
                    }
                    None => {
                        let size = runs.iter().map(|run| run.font_size).fold(11.0, f64::max);
                        text_y += size;
                        size * 0.2
                    }
                };
                let anchor = paragraph.style.anchor();
                let text_x = match anchor {
                    TextAnchor::Start => x + inset_left,
                    TextAnchor::Middle => x + inset_left + (width - inset_left - inset_right) / 2.0,
                    TextAnchor::End => x + width - inset_right,
                };
                let mut segments = place_tabbed_line(
                    runs,
                    text_x,
                    anchor,
                    x + inset_left,
                    &paragraph.style.tabs,
                    None,
                    self.default_tab,
                );
                if paragraph.style.right_to_left() {
                    embed_right_to_left(&mut segments);
                }
                self.push_line_segments(
                    segments,
                    text_y,
                    "docx-text-box-text",
                    &SourceMeta {
                        kind: "text-box-text".into(),
                        semantic_role: "text-box".into(),
                        ..SourceMeta::default()
                    },
                    Some(&clip_id),
                );
                text_y += advance;
            }
        }
        // Clip to the frame or to the overflow, whichever is taller, and never
        // past the page so a runaway box cannot paint over everything.
        let clip_bottom = (text_y + 2.0).max(y + height).min(self.page.height);
        if let Some(clip) = self.page.clips.get_mut(clip_index) {
            clip.d = format!(
                "M {} {} H {} V {} H {} Z",
                fmt(x),
                fmt(y),
                fmt(x + width),
                fmt(clip_bottom),
                fmt(x)
            );
        }
    }

    fn numbered_runs(&mut self, paragraph: &Paragraph) -> Vec<TextRun> {
        if paragraph.numbering_id.is_empty() || paragraph.numbering_id == "0" {
            return paragraph.runs.clone();
        }
        let Some(marker) = self.numbering.marker(
            &paragraph.numbering_id,
            paragraph.numbering_level,
            &mut self.numbering_counters,
        ) else {
            return paragraph.runs.clone();
        };
        let mut marker_run = paragraph.runs.first().cloned().unwrap_or(TextRun {
            text: String::new(),
            font_family: "Calibri, Arial, sans-serif".into(),
            font_size: 11.0,
            fill: Paint::solid("#000000"),
            ..TextRun::default()
        });
        let suffix = self
            .numbering
            .level(&paragraph.numbering_id, paragraph.numbering_level)
            .map_or("\t", |level| level.suffix);
        marker_run.text = format!("{marker}{suffix}");
        std::iter::once(marker_run)
            .chain(paragraph.runs.iter().cloned())
            .collect()
    }

    fn materialize_fields(&mut self, runs: &[TextRun]) -> Vec<TextRun> {
        let (runs, references) = materialize_note_fields(runs, self.page.number);
        for reference in references {
            if !self.pending_notes.contains(&reference) {
                self.pending_notes.push(reference);
            }
        }
        runs
    }

    fn table(&mut self, table: &Table) -> Result<()> {
        let available = self.setup.width - self.setup.margin_left - self.setup.margin_right;
        let column_count = table
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| cell.grid_span.max(1))
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0)
            .max(table.grid_widths.len());
        if column_count == 0 {
            return Ok(());
        }
        let widths = if table.grid_widths.len() >= column_count {
            let total: f64 = table.grid_widths.iter().take(column_count).sum();
            if total > 0.0 {
                table
                    .grid_widths
                    .iter()
                    .take(column_count)
                    .map(|width| width / total * available)
                    .collect::<Vec<_>>()
            } else {
                vec![available / column_count as f64; column_count]
            }
        } else {
            vec![available / column_count as f64; column_count]
        };
        let room = CellRoom {
            vertical_section: self.physical.vertical(),
            longest_column: (self.setup.height - self.setup.margin_top - self.setup.margin_bottom)
                .max(12.0),
            default_tab: self.default_tab,
        };
        if room.vertical_section
            && let Some(direction) = table
                .rows
                .iter()
                .flat_map(|row| &row.cells)
                .filter_map(|cell| cell.direction)
                .find(|direction| !matches!(direction, TextFlow::Horizontal | TextFlow::Downward))
        {
            self.warn_once(format!(
                "DOCX table cell text direction {} in a vertical tbRl section is laid out top to bottom with the section",
                direction.value()
            ));
        }
        let row_spans = vertical_spans(table, &widths);
        let row_heights = table_row_heights(table, &widths, &row_spans, room);
        // `<w:tblHeader>` on the table's leading rows repeats them at the top
        // of every page the table continues on. Word repeats only the unbroken
        // run of flagged rows that starts the table; a flagged row after an
        // unflagged one is an ordinary row.
        let header_rows = table.rows.iter().take_while(|row| row.header).count();
        let header_height: f64 = row_heights[..header_rows].iter().sum();
        for row_index in 0..table.rows.len() {
            if self.y + row_heights[row_index] > self.bottom() {
                self.flush_page(true)?;
                // Header rows taller than the page are not repeated, as in
                // Word, so they cannot push every row off its page.
                if row_index >= header_rows
                    && header_rows > 0
                    && self.y + header_height <= self.bottom()
                {
                    for header_index in 0..header_rows {
                        self.table_row(
                            table,
                            &widths,
                            &row_spans,
                            &row_heights,
                            header_index,
                            header_rows,
                            room,
                        );
                    }
                }
            }
            self.table_row(
                table,
                &widths,
                &row_spans,
                &row_heights,
                row_index,
                table.rows.len(),
                room,
            );
        }
        // The paragraph after a table starts at its bottom border; its own
        // spacing before is the only gap.
        Ok(())
    }

    /// Draws one table row at `self.y` and moves below it. `drawn_rows` ends
    /// the run of rows drawn together: a merged block is cut off there, so a
    /// repeated header row does not reach into the data rows under it.
    #[allow(clippy::too_many_arguments)]
    fn table_row(
        &mut self,
        table: &Table,
        widths: &[f64],
        row_spans: &[Vec<usize>],
        row_heights: &[f64],
        row_index: usize,
        drawn_rows: usize,
        room: CellRoom,
    ) {
        let row = &table.rows[row_index];
        let row_height = row_heights[row_index];
        let mut x = self.setup.margin_left;
        let mut column_index = 0usize;
        for (cell_index, cell) in row.cells.iter().enumerate() {
            if column_index >= widths.len() {
                break;
            }
            let span = cell.grid_span.max(1).min(widths.len() - column_index);
            let width = widths[column_index..column_index + span]
                .iter()
                .sum::<f64>();
            let rows_covered = row_spans[row_index][cell_index];
            // Whether the row below continues this cell's merged block.
            let merged_below = row_index + 1 < drawn_rows
                && row_spans
                    .get(row_index + 1)
                    .zip(table.rows.get(row_index + 1))
                    .is_some_and(|(spans, below)| {
                        placed_cells(below, widths)
                            .iter()
                            .zip(spans)
                            .any(|(&(start, _, _), &covered)| start == column_index && covered == 0)
                    });
            self.node_counter += 1;
            self.page.nodes.push(Node::Path {
                id: format!("docx-table-cell-{}", self.node_counter),
                // A fill reaches a quarter point into the next cell and
                // row, which paint over it, so anti-aliasing leaves no
                // light seam between two shaded cells.
                d: format!(
                    "M {} {} H {} V {} H {} Z",
                    fmt(x),
                    fmt(self.y),
                    fmt(x
                        + width
                        + if column_index + span < widths.len() {
                            0.25
                        } else {
                            0.0
                        }),
                    fmt(self.y
                        + row_height
                        + if row_index + 1 < table.rows.len() {
                            0.25
                        } else {
                            0.0
                        }),
                    fmt(x)
                ),
                fill_rule: "nonzero".into(),
                fill: cell.fill.as_deref().map_or(Paint::None, Paint::solid),
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "table-cell".into(),
                    source_id: format!("R{}C{}", row_index + 1, column_index + 1),
                    semantic_role: "cell".into(),
                    ..SourceMeta::default()
                },
            });
            let mut edges = cell_edges(
                &table.borders,
                &cell.borders,
                row_index == 0,
                row_index + 1 == table.rows.len(),
                column_index == 0,
                column_index + span >= widths.len(),
            );
            // Cells merged down several rows draw no line between them.
            if rows_covered == 0 {
                edges[0] = None;
            }
            if merged_below {
                edges[2] = None;
            }
            self.push_cell_borders(
                edges,
                x,
                self.y,
                width,
                row_height,
                "table-border",
                &format!("R{}C{}", row_index + 1, column_index + 1),
            );
            if rows_covered == 0 {
                // Word shows nothing of a cell merged into the one above.
                x += width;
                column_index += span;
                continue;
            }
            // A merged block's text sits in the whole block when the
            // block fits on this page.
            let rows_covered = rows_covered.min(drawn_rows - row_index);
            let block_height = if rows_covered > 1 {
                let height: f64 = row_heights[row_index..row_index + rows_covered]
                    .iter()
                    .sum();
                if self.y + height <= self.bottom() {
                    height
                } else {
                    row_height
                }
            } else {
                row_height
            };
            // A vertical cell is laid out in its frame turned on its side,
            // from (0, 0), and turned onto the page afterwards: its lines
            // run along the cell's height and stack across its width.
            let flow = cell.flow(room);
            let (origin_x, origin_y, frame_width, frame_height, inset_x, inset_y) =
                if !flow.turned() {
                    (
                        x,
                        self.y,
                        width,
                        block_height,
                        CELL_MARGIN,
                        CELL_BORDER / 2.0,
                    )
                } else {
                    (
                        0.0,
                        0.0,
                        block_height,
                        width,
                        CELL_BORDER / 2.0,
                        CELL_MARGIN,
                    )
                };
            let first_node = self.page.nodes.len();
            let stack = cell_stack_height(
                cell,
                (frame_width - 2.0 * inset_x).max(6.0),
                self.default_tab,
            );
            let free = (frame_height - stack - 2.0 * inset_y).max(0.0);
            let mut cell_y = origin_y
                + inset_y
                + match cell.vertical_align {
                    CellAlign::Top => 0.0,
                    CellAlign::Center => free / 2.0,
                    CellAlign::Bottom => free,
                };
            for paragraph in &cell.paragraphs {
                let numbered_runs = self.numbered_runs(paragraph);
                let materialized = self.materialize_fields(&numbered_runs);
                let spacing = paragraph
                    .style
                    .line_spacing
                    .unwrap_or(LineSpacing::Multiple(1.0));
                cell_y += paragraph.style.space_before.unwrap_or(0.0);
                let left_indent = paragraph.style.left_indent.unwrap_or(0.0).max(0.0);
                let lines = wrap_runs(
                    &materialized,
                    &cell_line_room(
                        &paragraph.style,
                        frame_width - 2.0 * inset_x,
                        self.default_tab,
                    ),
                );
                // `w:jc` on a cell paragraph aligns it within the cell.
                let anchor = paragraph.style.anchor();
                for (line_index, runs) in lines.into_iter().enumerate() {
                    if runs.is_empty() {
                        if line_index == 0 && paragraph.is_blank_line() {
                            cell_y += blank_line_height(paragraph, None);
                        }
                        continue;
                    }
                    let first_indent = if line_index == 0 {
                        paragraph.style.first_line_indent.unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    let text_x = match anchor {
                        TextAnchor::Start => (origin_x + inset_x + left_indent + first_indent)
                            .max(origin_x + inset_x),
                        TextAnchor::Middle => origin_x + frame_width / 2.0,
                        TextAnchor::End => origin_x + frame_width - inset_x,
                    };
                    let (font, family) = line_font(&runs);
                    let (line_height, ascent) = line_metrics(spacing, font.max(1.0), family);
                    let baseline = line_baseline(
                        flow,
                        cell_y,
                        line_height,
                        ascent,
                        (origin_y, origin_y + frame_height),
                    );
                    cell_y += line_height;
                    let mut segments = place_tabbed_line(
                        runs,
                        text_x,
                        anchor,
                        origin_x + inset_x,
                        &paragraph.style.tabs,
                        (first_indent < 0.0).then_some(origin_x + inset_x + left_indent),
                        self.default_tab,
                    );
                    if paragraph.style.right_to_left() {
                        embed_right_to_left(&mut segments);
                    }
                    self.push_line_segments(
                        segments,
                        baseline,
                        "docx-table-text",
                        &SourceMeta {
                            kind: "table-text".into(),
                            semantic_role: "cell".into(),
                            ..SourceMeta::default()
                        },
                        None,
                    );
                }
                cell_y += paragraph.style.space_after.unwrap_or(0.0);
            }
            self.turn_laid_out_text(
                first_node,
                flow,
                flow.cell_matrix(x, self.y, width, block_height),
            );
            x += width;
            column_index += span;
        }
        self.y += row_height;
    }

    fn estimated_note_height(&self) -> f64 {
        if self.pending_notes.is_empty() {
            return 0.0;
        }
        let paragraph_count = self
            .pending_notes
            .iter()
            .map(|reference| {
                let notes = match reference.kind {
                    'E' => self.endnotes,
                    'C' => self.comments,
                    _ => self.footnotes,
                };
                notes
                    .get(&reference.id)
                    .map_or(1, |paragraphs| paragraphs.len().max(1))
            })
            .sum::<usize>();
        8.0 + paragraph_count as f64 * 11.0
    }

    fn add_page_notes(&mut self) {
        if self.pending_notes.is_empty() {
            return;
        }
        let references = std::mem::take(&mut self.pending_notes);
        let available =
            (self.setup.width - self.setup.margin_left - self.setup.margin_right).max(12.0);
        let mut rendered = Vec::<(NoteReference, Vec<Vec<TextRun>>)>::new();
        let mut total_height = 8.0;
        for reference in references {
            let notes = match reference.kind {
                'E' => self.endnotes,
                'C' => self.comments,
                _ => self.footnotes,
            };
            let Some(paragraphs) = notes.get(&reference.id) else {
                self.warnings.push(format!(
                    "DOCX {} {} is referenced but missing",
                    match reference.kind {
                        'E' => "endnote",
                        'C' => "comment",
                        _ => "footnote",
                    },
                    reference.id
                ));
                continue;
            };
            let mut lines = Vec::new();
            for (paragraph_index, paragraph) in paragraphs.iter().enumerate() {
                let mut runs = materialize_page_fields(&paragraph.runs, self.page.number);
                for run in &mut runs {
                    run.font_size = run.font_size.min(9.0);
                }
                if paragraph_index == 0 {
                    let mut marker = runs.first().cloned().unwrap_or(TextRun {
                        font_family: "Calibri, Arial, sans-serif".into(),
                        font_size: 9.0,
                        fill: Paint::solid("#000000"),
                        ..TextRun::default()
                    });
                    marker.text = format!("{} ", reference.id);
                    marker.baseline_shift = 2.0;
                    runs.insert(0, marker);
                }
                let wrapped = wrap_runs(&runs, &LineRoom::even(available));
                total_height += wrapped.len().max(1) as f64 * 10.5;
                lines.extend(wrapped);
            }
            rendered.push((reference, lines));
        }
        if rendered.is_empty() {
            return;
        }
        let mut y = (self.setup.height - self.setup.margin_bottom - total_height)
            .max(self.setup.margin_top);
        self.node_counter += 1;
        self.page.nodes.push(Node::Path {
            id: format!("docx-note-separator-{}", self.node_counter),
            d: format!(
                "M {} {} H {}",
                fmt(self.setup.margin_left),
                fmt(y),
                fmt(self.setup.margin_left + available.min(72.0))
            ),
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#606060"),
                width: 0.5,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "note-separator".into(),
                ..SourceMeta::default()
            },
        });
        y += 8.0;
        for (reference, lines) in rendered {
            for runs in lines {
                let font_size = runs.iter().map(|run| run.font_size).fold(9.0, f64::max);
                y += font_size;
                self.node_counter += 1;
                self.page.nodes.push(Node::Text {
                    id: format!("docx-note-{}-{}", reference.id, self.node_counter),
                    x: self.setup.margin_left,
                    y,
                    runs,
                    anchor: TextAnchor::Start,
                    transform: IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta {
                        kind: match reference.kind {
                            'E' => "endnote",
                            'C' => "comment",
                            _ => "footnote",
                        }
                        .into(),
                        semantic_role: "note".into(),
                        ..SourceMeta::default()
                    },
                });
                y += 10.5 - font_size;
            }
        }
    }

    fn bottom(&self) -> f64 {
        self.setup.height - self.setup.margin_bottom - self.estimated_note_height()
    }

    fn switch_section(
        &mut self,
        setup: &PageSetup,
        story_references: &StoryReferences,
    ) -> Result<()> {
        self.flush_page(false)?;
        let page_number = self.page.number;
        self.setup = setup.flow();
        self.physical = setup.clone();
        self.upright.clear();
        self.story_references.clone_from(story_references);
        self.section_first_page = page_number;
        self.page = Page::new(
            page_number,
            self.physical.width,
            self.physical.height,
            "docx",
        );
        self.page.description =
            "DOCX section page approximated with deterministic Rust layout".into();
        self.y = self.setup.margin_top;
        self.add_repeating_stories()
    }

    fn flush_page(&mut self, create_next: bool) -> Result<()> {
        if self.page.number > self.max_pages {
            return Err(Error::LimitExceeded(format!(
                "DOCX pagination exceeds {} pages",
                self.max_pages
            )));
        }
        if self.page.nodes.is_empty() && !create_next {
            return Ok(());
        }
        self.emit_page(create_next)
    }

    /// Word shows a document whose body is empty as one blank page. Dropping
    /// that page like any other empty trailing page left nothing to write, so
    /// a blank document failed with "input contains no renderable pages".
    fn finish_document(&mut self) -> Result<()> {
        if self.pages_emitted == 0 {
            return self.emit_page(false);
        }
        self.flush_page(false)
    }

    fn emit_page(&mut self, create_next: bool) -> Result<()> {
        self.add_page_notes();
        self.turn_page();
        self.settle_horizontal_in_vertical();
        self.page.warnings = self.warnings.clone();
        let next_number = self.page.number + 1;
        let finished = std::mem::replace(
            &mut self.page,
            Page::new(
                next_number,
                self.physical.width,
                self.physical.height,
                "docx",
            ),
        );
        self.upright.clear();
        self.sink.consume(finished)?;
        self.pages_emitted += 1;
        self.y = self.setup.margin_top;
        if create_next {
            self.add_repeating_stories()?;
        }
        Ok(())
    }
}

fn materialize_note_fields(
    runs: &[TextRun],
    page_number: usize,
) -> (Vec<TextRun>, Vec<NoteReference>) {
    let mut output = Vec::new();
    let mut references = Vec::new();
    for source in materialize_page_fields(runs, page_number) {
        let mut remaining = source.text.as_str();
        while let Some(start) = remaining.find(NOTE_FIELD_START) {
            if start > 0 {
                let mut run = source.clone();
                run.text = remaining[..start].to_owned();
                output.push(run);
            }
            let marker_start = start + NOTE_FIELD_START.len_utf8();
            let Some(relative_end) = remaining[marker_start..].find(NOTE_FIELD_END) else {
                let mut run = source.clone();
                run.text = remaining[start..].to_owned();
                output.push(run);
                remaining = "";
                break;
            };
            let marker_end = marker_start + relative_end;
            let marker = &remaining[marker_start..marker_end];
            if let Some(kind) = marker.chars().next() {
                let id = marker[kind.len_utf8()..].to_owned();
                if matches!(kind, 'F' | 'E' | 'C') && !id.is_empty() {
                    references.push(NoteReference {
                        kind,
                        id: id.clone(),
                    });
                    let mut run = source.clone();
                    run.text = id;
                    run.font_size *= 0.75;
                    run.baseline_shift += source.font_size * 0.35;
                    output.push(run);
                }
            }
            remaining = &remaining[marker_end + NOTE_FIELD_END.len_utf8()..];
        }
        if !remaining.is_empty() {
            let mut run = source.clone();
            run.text = remaining.to_owned();
            output.push(run);
        }
    }
    (output, references)
}

/// One piece of a line between tab characters, placed on the line.
struct LineSegment {
    x: f64,
    anchor: TextAnchor,
    runs: Vec<TextRun>,
    /// A tab leader running from `start` to `end` before this piece.
    leader: Option<(f64, f64, TabLeader, Paint)>,
}

/// Opens each piece of a right-to-left line with RIGHT-TO-LEFT EMBEDDING and
/// closes it with POP DIRECTIONAL FORMATTING. SVG text runs left to right
/// unless told otherwise, so without them the full stop of an Arabic
/// sentence, and the brackets around a Latin word in it, land on the wrong
/// side. The marks keep `text-anchor` on the physical side, which the SVG
/// `direction` property would turn around in browsers but not in resvg.
fn embed_right_to_left(segments: &mut [LineSegment]) {
    for segment in segments {
        if let Some(first) = segment.runs.first_mut() {
            first.text.insert(0, '\u{202b}');
        }
        if let Some(last) = segment.runs.last_mut() {
            last.text.push('\u{202c}');
        }
    }
}

fn runs_width(runs: &[TextRun]) -> f64 {
    runs.iter()
        .flat_map(|run| {
            run.text
                .chars()
                .map(move |character| run.font_size * text_advance_factor(character))
        })
        .sum()
}

fn split_runs_at_tabs(runs: Vec<TextRun>) -> Vec<Vec<TextRun>> {
    let mut pieces = vec![Vec::new()];
    for run in runs {
        let mut parts = run.text.split('\t').peekable();
        while let Some(part) = parts.next() {
            if !part.is_empty() {
                let mut piece = run.clone();
                part.clone_into(&mut piece.text);
                pieces.last_mut().expect("piece always exists").push(piece);
            }
            if parts.peek().is_some() {
                pieces.push(Vec::new());
            }
        }
    }
    pieces
}

/// The first tab stop after `cursor`: a custom stop, the implicit stop a
/// hanging indent gives the first line, or the next default stop past the
/// last custom one. Positions are absolute; `origin` is where `w:pos` and
/// the default stops are measured from.
fn next_tab_stop(
    cursor: f64,
    origin: f64,
    stops: &[TabStop],
    hanging: Option<f64>,
    default_tab: f64,
) -> (f64, TabKind, TabLeader) {
    const EPSILON: f64 = 0.5;
    let custom = stops.iter().filter(|stop| stop.kind != TabKind::Clear);
    let mut best = custom
        .clone()
        .map(|stop| (origin + stop.position, stop.kind, stop.leader))
        .filter(|(position, _, _)| *position > cursor + EPSILON)
        .min_by(|left, right| left.0.total_cmp(&right.0));
    if let Some(hanging) = hanging
        && hanging > cursor + EPSILON
        && best
            .as_ref()
            .is_none_or(|(position, _, _)| hanging < *position)
    {
        best = Some((hanging, TabKind::Left, TabLeader::None));
    }
    if let Some(best) = best {
        return best;
    }
    let last_custom = custom
        .map(|stop| origin + stop.position)
        .fold(origin, f64::max);
    let step = default_tab.max(1.0);
    let steps = ((cursor.max(last_custom) - origin) / step + EPSILON / step).floor() + 1.0;
    (origin + steps * step, TabKind::Left, TabLeader::None)
}

/// Lays out one wrapped line, moving each piece after a tab character to
/// its tab stop. Only start-aligned lines have tab stops; elsewhere a tab
/// reads as a space.
fn place_tabbed_line(
    runs: Vec<TextRun>,
    x: f64,
    anchor: TextAnchor,
    origin: f64,
    stops: &[TabStop],
    hanging: Option<f64>,
    default_tab: f64,
) -> Vec<LineSegment> {
    if !runs.iter().any(|run| run.text.contains('\t')) {
        return vec![LineSegment {
            x,
            anchor,
            runs,
            leader: None,
        }];
    }
    if anchor != TextAnchor::Start {
        let runs = runs
            .into_iter()
            .map(|mut run| {
                run.text = run.text.replace('\t', " ");
                run
            })
            .collect();
        return vec![LineSegment {
            x,
            anchor,
            runs,
            leader: None,
        }];
    }
    let mut pieces = split_runs_at_tabs(runs).into_iter();
    let mut segments = Vec::new();
    let mut cursor = x;
    let mut last_fill = Paint::solid("#000000");
    if let Some(first) = pieces.next()
        && !first.is_empty()
    {
        cursor += runs_width(&first);
        last_fill = first.last().map_or(last_fill, |run| run.fill.clone());
        segments.push(LineSegment {
            x,
            anchor: TextAnchor::Start,
            runs: first,
            leader: None,
        });
    }
    for piece in pieces {
        let (stop, kind, leader) = next_tab_stop(cursor, origin, stops, hanging, default_tab);
        let width = runs_width(&piece);
        // Where the piece ends if the stop can be honoured; a right, centre or
        // decimal stop the text would overrun falls back to the cursor.
        let end = match kind {
            TabKind::Right => stop,
            TabKind::Center => stop + width / 2.0,
            TabKind::Decimal => {
                let text = piece
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>();
                let fraction = text.find('.').map_or(0.0, |index| {
                    let size = piece.first().map_or(11.0, |run| run.font_size);
                    text[index..]
                        .chars()
                        .map(|character| size * text_advance_factor(character))
                        .sum()
                });
                stop + fraction
            }
            TabKind::Left | TabKind::Clear => stop + width,
        };
        // A stop that is honoured anchors the text there, so the renderer's
        // own glyph widths decide where it starts; the estimate only places
        // the leader and the cursor.
        let (end, x, anchor) = if end - width < cursor {
            (cursor + width, cursor, TextAnchor::Start)
        } else {
            match kind {
                TabKind::Right | TabKind::Decimal => (end, end, TextAnchor::End),
                TabKind::Center => (end, stop, TextAnchor::Middle),
                TabKind::Left | TabKind::Clear => (end, stop, TextAnchor::Start),
            }
        };
        let text_start = end - width;
        let leader = (leader != TabLeader::None && text_start - cursor > 2.0)
            .then(|| (cursor, text_start, leader, last_fill.clone()));
        if let Some(run) = piece.last() {
            last_fill = run.fill.clone();
        }
        if !piece.is_empty() || leader.is_some() {
            segments.push(LineSegment {
                x,
                anchor,
                runs: piece,
                leader,
            });
        }
        cursor = end;
    }
    segments
}

/// The edges a table cell draws: its own `tcBorders` first, then the
/// table's outer edge or inside line depending on where the cell sits.
fn cell_edges(
    table: &TableBorders,
    cell: &TableBorders,
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
) -> [Option<BorderLine>; 4] {
    let pick = |own: &Option<Option<BorderLine>>,
                outer: &Option<Option<BorderLine>>,
                inside: &Option<Option<BorderLine>>,
                at_edge: bool| {
        own.clone()
            .or_else(|| {
                if at_edge {
                    outer.clone()
                } else {
                    inside.clone()
                }
            })
            .flatten()
    };
    [
        pick(&cell.top, &table.top, &table.inside_horizontal, first_row),
        pick(
            &cell.right,
            &table.right,
            &table.inside_vertical,
            last_column,
        ),
        pick(
            &cell.bottom,
            &table.bottom,
            &table.inside_horizontal,
            last_row,
        ),
        pick(
            &cell.left,
            &table.left,
            &table.inside_vertical,
            first_column,
        ),
    ]
}

fn materialize_page_fields(runs: &[TextRun], page_number: usize) -> Vec<TextRun> {
    runs.iter()
        .cloned()
        .map(|mut run| {
            if run.text.contains(PAGE_FIELD_MARKER) {
                run.text = run
                    .text
                    .replace(PAGE_FIELD_MARKER, &page_number.to_string());
            }
            run
        })
        .collect()
}

fn floating_image_position(image: &InlineImage, setup: &PageSetup, paragraph_y: f64) -> (f64, f64) {
    let x = match image.horizontal_relative.as_str() {
        "page" => image.x,
        "margin" | "leftMargin" | "rightMargin" | "column" => setup.margin_left + image.x,
        _ => setup.margin_left + image.x,
    };
    let y = match image.vertical_relative.as_str() {
        "page" => image.y,
        "margin" | "topMargin" | "bottomMargin" => setup.margin_top + image.y,
        "paragraph" | "line" => paragraph_y + image.y,
        _ => paragraph_y + image.y,
    };
    (x, y)
}

fn floating_text_box_position(
    text_box: &FloatingTextBox,
    setup: &PageSetup,
    paragraph_y: f64,
) -> (f64, f64) {
    if !text_box.floating {
        return (setup.margin_left + text_box.x, paragraph_y + text_box.y);
    }
    let x = match text_box.horizontal_relative.as_str() {
        "page" => text_box.x,
        "margin" | "leftMargin" | "rightMargin" | "column" => setup.margin_left + text_box.x,
        _ => setup.margin_left + text_box.x,
    };
    let y = match text_box.vertical_relative.as_str() {
        "page" => text_box.y,
        "margin" | "topMargin" | "bottomMargin" => setup.margin_top + text_box.y,
        "paragraph" | "line" => paragraph_y + text_box.y,
        _ => paragraph_y + text_box.y,
    };
    (x, y)
}

fn split_runs_on_page_breaks(runs: &[TextRun]) -> Vec<Vec<TextRun>> {
    let mut segments = vec![Vec::<TextRun>::new()];
    for source in runs {
        let mut remaining = source.text.as_str();
        while let Some(index) = remaining.find(PAGE_BREAK_MARKER) {
            if index > 0 {
                let mut run = source.clone();
                run.text = remaining[..index].to_owned();
                segments
                    .last_mut()
                    .expect("segment always exists")
                    .push(run);
            }
            segments.push(Vec::new());
            remaining = &remaining[index + PAGE_BREAK_MARKER.len()..];
        }
        if !remaining.is_empty() {
            let mut run = source.clone();
            run.text = remaining.to_owned();
            segments
                .last_mut()
                .expect("segment always exists")
                .push(run);
        }
    }
    segments
}

/// Breaks runs into lines: at spaces, and between Japanese or Chinese
/// characters where a line may end.
fn wrap_runs(runs: &[TextRun], room: &LineRoom<'_>) -> Vec<Vec<TextRun>> {
    if runs.is_empty() {
        return vec![Vec::new()];
    }
    let cleaned_runs = runs
        .iter()
        .cloned()
        .map(|mut run| {
            if run.text.contains(PAGE_BREAK_MARKER) {
                run.text = run.text.replace(PAGE_BREAK_MARKER, " ");
            }
            run
        })
        .collect::<Vec<_>>();
    let runs = cleaned_runs.as_slice();
    let mut lines = vec![Vec::<TextRun>::new()];
    let mut line_width = 0.0;
    let mut pending_space = Vec::<DocxStyledCharacter>::new();
    let mut pending_space_width = 0.0;
    let mut word = Vec::<DocxStyledCharacter>::new();
    let mut word_width = 0.0;
    // Tabs that open a paragraph or follow a line break move the text to a
    // tab stop, so they are kept rather than trimmed like leading spaces.
    let mut line_opening = true;
    for run in runs {
        // Every character carries its run's style. Cloned with its text, a
        // run of n characters cost n copies of n bytes: a 100,000-character
        // word took gigabytes.
        let style = TextRun {
            text: String::new(),
            ..run.clone()
        };
        for character in run.text.chars() {
            if character == '\t' && line_opening && word.is_empty() && pending_space.is_empty() {
                let mut run = run.clone();
                run.text = String::new();
                append_docx_character(
                    &mut lines,
                    DocxStyledCharacter {
                        character,
                        run,
                        width: 0.0,
                    },
                );
                if lines.len() == 1 {
                    line_width += room.tab(line_width).unwrap_or(0.0);
                }
                continue;
            }
            line_opening = false;
            if character == '\n' {
                place_docx_word(
                    &mut lines,
                    &mut line_width,
                    &mut pending_space,
                    &mut pending_space_width,
                    &mut word,
                    &mut word_width,
                    room,
                );
                pending_space.clear();
                pending_space_width = 0.0;
                lines.push(Vec::new());
                line_width = 0.0;
                line_opening = true;
                continue;
            }
            let styled = DocxStyledCharacter {
                character,
                run: style.clone(),
                width: run.font_size * text_advance_factor(character),
            };
            if character.is_whitespace() {
                place_docx_word(
                    &mut lines,
                    &mut line_width,
                    &mut pending_space,
                    &mut pending_space_width,
                    &mut word,
                    &mut word_width,
                    room,
                );
                pending_space_width += if character == '\t' && lines.len() == 1 {
                    room.tab(line_width + pending_space_width)
                        .unwrap_or(styled.width)
                } else {
                    styled.width
                };
                pending_space.push(styled);
            } else {
                if word
                    .last()
                    .is_some_and(|last| breaks_between(last.character, character))
                {
                    place_docx_word(
                        &mut lines,
                        &mut line_width,
                        &mut pending_space,
                        &mut pending_space_width,
                        &mut word,
                        &mut word_width,
                        room,
                    );
                }
                word_width += styled.width;
                word.push(styled);
            }
        }
    }
    place_docx_word(
        &mut lines,
        &mut line_width,
        &mut pending_space,
        &mut pending_space_width,
        &mut word,
        &mut word_width,
        room,
    );
    lines
}

struct DocxStyledCharacter {
    character: char,
    run: TextRun,
    width: f64,
}

#[allow(clippy::too_many_arguments)]
fn place_docx_word(
    lines: &mut Vec<Vec<TextRun>>,
    line_width: &mut f64,
    pending_space: &mut Vec<DocxStyledCharacter>,
    pending_space_width: &mut f64,
    word: &mut Vec<DocxStyledCharacter>,
    word_width: &mut f64,
    room: &LineRoom<'_>,
) {
    if word.is_empty() {
        return;
    }
    let mut width = if lines.len() == 1 {
        room.first
    } else {
        room.rest
    };
    // A full stop or comma may stand past the end of a full line.
    let hanging = word
        .last()
        .filter(|last| hangs(last.character))
        .map_or(0.0, |last| last.width);
    // Rounding must not break a line that holds exactly its characters.
    let slack = hanging + 0.01;
    if *word_width <= width.max(room.rest) + slack {
        if *line_width > 0.0 && *line_width + *pending_space_width + *word_width > width + slack {
            lines.push(Vec::new());
            *line_width = 0.0;
        }
        if *line_width > 0.0 {
            for character in pending_space.drain(..) {
                append_docx_character(lines, character);
            }
            *line_width += *pending_space_width;
        }
        for character in word.drain(..) {
            append_docx_character(lines, character);
        }
        *line_width += *word_width;
    } else {
        if *line_width > 0.0 {
            lines.push(Vec::new());
            *line_width = 0.0;
            width = room.rest;
        }
        pending_space.clear();
        for character in word.drain(..) {
            if *line_width > 0.0 && *line_width + character.width > width {
                lines.push(Vec::new());
                *line_width = 0.0;
                width = room.rest;
            }
            *line_width += character.width;
            append_docx_character(lines, character);
        }
    }
    pending_space.clear();
    *pending_space_width = 0.0;
    *word_width = 0.0;
}

fn append_docx_character(lines: &mut [Vec<TextRun>], character: DocxStyledCharacter) {
    let line = lines.last_mut().expect("line always exists");
    if let Some(last) = line.last_mut()
        && same_run_style(last, &character.run)
    {
        last.text.push(character.character);
    } else {
        let mut run = character.run;
        run.text = character.character.to_string();
        line.push(run);
    }
}

fn same_run_style(left: &TextRun, right: &TextRun) -> bool {
    left.font_family == right.font_family
        && (left.font_size - right.font_size).abs() < 1e-9
        && left.bold == right.bold
        && left.italic == right.italic
        && left.underline == right.underline
        && left.line_through == right.line_through
        && left.fill == right.fill
        && (left.baseline_shift - right.baseline_shift).abs() < 1e-9
}

fn table_row_height(row: &TableRow, widths: &[f64], room: CellRoom) -> f64 {
    let content = placed_cells(row, widths)
        .iter()
        .zip(&row.cells)
        .map(|(&(_, _, width), cell)| cell_content_height(cell, width, room))
        .fold(CELL_BORDER + 1.0, f64::max);
    apply_row_height_rule(row, content)
}

/// The grid column, the number of columns and the width of each cell of a
/// row, in order. Cells past the last grid column are left out.
fn placed_cells(row: &TableRow, widths: &[f64]) -> Vec<(usize, usize, f64)> {
    let mut placed = Vec::with_capacity(row.cells.len());
    let mut column_index = 0usize;
    for cell in &row.cells {
        if column_index >= widths.len() {
            break;
        }
        let span = cell.grid_span.max(1).min(widths.len() - column_index);
        let width = widths[column_index..column_index + span].iter().sum();
        placed.push((column_index, span, width));
        column_index += span;
    }
    placed
}

fn apply_row_height_rule(row: &TableRow, content: f64) -> f64 {
    match row.height {
        Some((height, true)) => height,
        Some((height, false)) => content.max(height),
        None => content,
    }
}

/// Where the baseline of a line whose top is `top` sits in a frame from
/// `near` to `far` across its lines: below its top, or for lines that follow
/// one another the other way, in the band mirrored across the frame.
fn line_baseline(
    flow: TextFlow,
    top: f64,
    line_height: f64,
    ascent: f64,
    (near, far): (f64, f64),
) -> f64 {
    if flow.lines_reversed() {
        near + far - top - line_height + ascent
    } else {
        top + ascent
    }
}

/// A paragraph's shading and borders while its lines are laid out.
struct Band<'a> {
    style: &'a ParagraphStyle,
    /// See [`Paragraph::joined`].
    joined: (bool, bool),
    /// Whether the paragraph starts on this page.
    first: bool,
    /// Where the page's nodes stood before the text.
    node: usize,
}

impl Band<'_> {
    /// Goes on at the top of the next page.
    fn start(&mut self, node: usize) {
        self.first = false;
        self.node = node;
    }

    /// What the top (0) or bottom (2) border takes from the flow.
    fn room(&self, side: usize) -> f64 {
        let joined = if side == 0 {
            self.joined.0
        } else {
            self.joined.1
        };
        self.style.borders.sides()[side]
            .filter(|_| !joined)
            .map_or(0.0, |(line, space)| line.width + space)
    }
}

/// How long a paragraph's lines may be, and where its tabs stop.
struct LineRoom<'a> {
    /// The first line, which an indent narrows or a hanging one widens.
    first: f64,
    rest: f64,
    /// Where the first line starts, from where tab stops are measured.
    start: f64,
    /// The tab stops, the one of a hanging indent and the default step.
    /// `None` counts a tab as the width of a space.
    tabs: Option<(&'a [TabStop], Option<f64>, f64)>,
}

impl<'a> LineRoom<'a> {
    fn even(width: f64) -> Self {
        Self {
            first: width,
            rest: width,
            start: 0.0,
            tabs: None,
        }
    }

    /// Lines of `width` between the paragraph's indents.
    fn of(style: &'a ParagraphStyle, width: f64, default_tab: f64) -> Self {
        let left = style.left_indent.unwrap_or(0.0);
        let indent = style.first_line_indent.unwrap_or(0.0);
        let started = style.anchor() == TextAnchor::Start;
        Self {
            first: if started {
                (width - indent).max(6.0)
            } else {
                width
            },
            rest: width,
            start: left + indent,
            tabs: started.then_some((
                style.tabs.as_slice(),
                (indent < 0.0).then_some(left),
                default_tab,
            )),
        }
    }

    /// How wide a tab is after `width` points of the first line.
    fn tab(&self, width: f64) -> Option<f64> {
        let (stops, hanging, step) = self.tabs?;
        let cursor = self.start + width;
        let (stop, kind, _) = next_tab_stop(cursor, 0.0, stops, hanging, step);
        (kind == TabKind::Left && stop < self.start + self.first).then_some(stop - cursor)
    }
}

impl Paragraph {
    /// Whether the paragraph holds nothing but its mark, or what is anchored
    /// to it, and so reads as a blank line.
    fn is_blank_line(&self) -> bool {
        self.runs.iter().all(|run| run.text.is_empty())
            && self.images.iter().all(|image| image.floating)
            && self.text_boxes.iter().all(|text_box| text_box.floating)
            && self.style.hidden != Some(true)
    }
}

/// How tall an empty paragraph's line is.
fn blank_line_height(paragraph: &Paragraph, grid: Option<f64>) -> f64 {
    let style = &paragraph.style;
    let size = style.mark_size.or(style.font_size).unwrap_or(11.0).max(1.0);
    let spacing = style.line_spacing.unwrap_or(LineSpacing::Multiple(1.0));
    grid_metrics(
        spacing,
        size,
        style.font_family.as_deref().unwrap_or_default(),
        grid,
    )
    .0
}

/// What a table's cells are laid out against.
#[derive(Clone, Copy, Debug)]
struct CellRoom {
    /// The table is in a vertical section, whose turn its cells follow.
    vertical_section: bool,
    /// The longest a column of vertical cell text grows before it wraps:
    /// the height of the page's text area.
    longest_column: f64,
    default_tab: f64,
}

impl TableCell {
    /// Which way the cell's lines run within its table. A table in a
    /// vertical section is turned with the page, and its cells with it.
    fn flow(&self, room: CellRoom) -> TextFlow {
        if room.vertical_section {
            TextFlow::Horizontal
        } else {
            self.direction.unwrap_or_default()
        }
    }
}

/// How tall a cell's text is, with its paragraph spacing and borders. A
/// vertical cell is as tall as its longest paragraph set in one column, as
/// Word grows the row for it, up to the height of the page.
fn cell_content_height(cell: &TableCell, width: f64, room: CellRoom) -> f64 {
    if !cell.flow(room).turned() {
        return cell_stack_height(cell, (width - 2.0 * CELL_MARGIN).max(6.0), room.default_tab)
            + CELL_BORDER;
    }
    let longest = cell
        .paragraphs
        .iter()
        .map(|paragraph| {
            let indent = paragraph.style.left_indent.unwrap_or(0.0).max(0.0);
            let line = wrap_runs(&paragraph.runs, &LineRoom::even(f64::INFINITY))
                .iter()
                .map(|runs| runs_width(runs))
                .fold(0.0, f64::max);
            indent + line
        })
        .fold(0.0, f64::max);
    // A hundredth of a point over, so the column measured here is not
    // wrapped again by rounding when it is laid out.
    longest.min(room.longest_column) + CELL_BORDER + 0.01
}

/// The room of a cell paragraph's lines, inside its indents.
fn cell_line_room(style: &ParagraphStyle, line_length: f64, default_tab: f64) -> LineRoom<'_> {
    let indents =
        style.left_indent.unwrap_or(0.0).max(0.0) + style.right_indent.unwrap_or(0.0).max(0.0);
    LineRoom::of(style, (line_length - indents).max(6.0), default_tab)
}

/// How far a cell's lines and paragraph spacing reach across its lines,
/// each line `line_length` long.
fn cell_stack_height(cell: &TableCell, line_length: f64, default_tab: f64) -> f64 {
    cell.paragraphs
        .iter()
        .map(|paragraph| {
            let spacing = paragraph
                .style
                .line_spacing
                .unwrap_or(LineSpacing::Multiple(1.0));
            let mut room = cell_line_room(&paragraph.style, line_length, default_tab);
            if !paragraph.numbering_id.is_empty() && room.first > room.rest {
                // The hanging indent holds the number, which is not in the
                // runs yet.
                room.first = room.rest;
            }
            let lines = wrap_runs(&paragraph.runs, &room)
                .into_iter()
                .filter(|runs| !runs.is_empty())
                .map(|runs| {
                    let (font, family) = line_font(&runs);
                    line_metrics(spacing, font.max(1.0), family).0
                })
                .sum::<f64>();
            let blank = if lines == 0.0 && paragraph.is_blank_line() {
                blank_line_height(paragraph, None)
            } else {
                0.0
            };
            paragraph.style.space_before.unwrap_or(0.0)
                + lines
                + blank
                + paragraph.style.space_after.unwrap_or(0.0)
        })
        .sum::<f64>()
}

/// How many rows each cell covers: 1 for a plain cell, more for the top of
/// a `w:vMerge` block, and 0 for a cell merged into the one above it.
fn vertical_spans(table: &Table, widths: &[f64]) -> Vec<Vec<usize>> {
    let placed: Vec<_> = table
        .rows
        .iter()
        .map(|row| placed_cells(row, widths))
        .collect();
    let continues = |row_index: usize, column: usize| {
        table.rows.get(row_index).is_some_and(|row| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .any(|(&(start, _, _), cell)| {
                    start == column && cell.vertical_merge == Some(VerticalMerge::Continue)
                })
        })
    };
    table
        .rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            placed[row_index]
                .iter()
                .zip(&row.cells)
                .map(|(&(column, _, _), cell)| match cell.vertical_merge {
                    // A continuing cell with nothing above it to join stays
                    // a cell of its own.
                    Some(VerticalMerge::Continue)
                        if row_index > 0
                            && placed[row_index - 1]
                                .iter()
                                .any(|&(start, _, _)| start == column) =>
                    {
                        0
                    }
                    _ => {
                        let mut span = 1;
                        while continues(row_index + span, column) {
                            span += 1;
                        }
                        span
                    }
                })
                .collect()
        })
        .collect()
}

/// The height of each row of a table: its tallest cell, at least its
/// `w:trHeight`, and tall enough together for each merged block's text.
fn table_row_heights(
    table: &Table,
    widths: &[f64],
    spans: &[Vec<usize>],
    room: CellRoom,
) -> Vec<f64> {
    let placed: Vec<_> = table
        .rows
        .iter()
        .map(|row| placed_cells(row, widths))
        .collect();
    let mut heights: Vec<f64> = table
        .rows
        .iter()
        .enumerate()
        .map(|(row_index, row)| {
            let content = placed[row_index]
                .iter()
                .zip(&row.cells)
                .zip(&spans[row_index])
                .filter(|(_, span)| **span == 1)
                .map(|((&(_, _, width), cell), _)| cell_content_height(cell, width, room))
                .fold(CELL_BORDER + 1.0, f64::max);
            apply_row_height_rule(row, content)
        })
        .collect();
    for (row_index, row) in table.rows.iter().enumerate() {
        for ((&(_, _, width), cell), &span) in placed[row_index]
            .iter()
            .zip(&row.cells)
            .zip(&spans[row_index])
        {
            if span < 2 {
                continue;
            }
            let last = row_index + span - 1;
            let have: f64 = heights[row_index..=last].iter().sum();
            let need = cell_content_height(cell, width, room);
            // Word grows the block's last row to fit its text, unless that
            // row's height is exact.
            if need > have && !matches!(table.rows[last].height, Some((_, true))) {
                heights[last] += need - have;
            }
        }
    }
    heights
}
