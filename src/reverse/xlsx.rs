//! Editable XLSX: worksheet pages this converter drew from a workbook become
//! cells again; any other page stays a picture on a sheet of its own.
//!
//! A worksheet page records which cell every value came from (`cell-text-…`
//! with `data-source-id="Sheet!B4"`), with its fill, borders, font and the
//! column and row grid. That is enough to put each value back in its cell
//! with its look. What the drawing never held — formulas, number formats,
//! data validation, charts as charts — cannot come back: numbers are read
//! from the text as displayed, and anything else on the page is kept as a
//! picture over the cells.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Seek, Write};
use std::ops::Range;
use std::str::FromStr;

use resvg::usvg::{self, roxmltree};

use super::scene::{
    Bounds, Rgba, Segment, escape_attribute, escape_text, parse_color, path_segments, url_reference,
};
use super::{
    EMU_PER_POINT, EditableSummary, Package, SvgPage, points_to_emu,
    property_content_type_overrides, render_svg_fallback, root_relationships,
    write_common_properties,
};
use crate::error::Result;
use crate::ooxml::font_metrics::reach_of;
use crate::ooxml::xlsx::TextGaps;
use crate::ooxml::xlsx_print::{PRINTER_DOT, measure, screen_digit};

mod page;

use page::{Drawing, DrawingKind, PageSheet};

/// The note for a page rebuilt from its drawing rather than from cells.
const PAGE_SHEET_NOTE: &str = "a page that was not a worksheet became cells from its text, plain rectangles and rules, with everything else as drawings over them; columns and rows follow the drawing, not a table the source had";
const MIXED_RUNS_NOTE: &str =
    "text lines in more than one style became text boxes rather than cells";

/// Excel's default row height in points and column width in characters.
const DEFAULT_ROW_HEIGHT: f64 = 15.0;

pub(super) fn write_editable<W: Write + Seek>(
    package: &mut Package<W>,
    pages: &[SvgPage],
    render: &usvg::Options<'_>,
    summary: &mut EditableSummary,
) -> Result<()> {
    let mut sheets: Vec<Sheet> = Vec::new();
    let mut by_name = HashMap::<String, usize>::new();
    for (index, page) in pages.iter().enumerate() {
        let before = summary.pictures();
        match read_worksheet_page(&page.bytes, render)? {
            Some(worksheet) => {
                summary.pages_rebuilt += 1;
                let key = worksheet.name.to_lowercase();
                let sheet_index = *by_name.entry(key).or_insert_with(|| {
                    sheets.push(Sheet::cells(worksheet.name.clone()));
                    sheets.len() - 1
                });
                sheets[sheet_index].merge(worksheet, summary);
            }
            None => {
                let scene = super::scene::build_scene(
                    &page.bytes,
                    page.width_points,
                    page.height_points,
                    render,
                )?;
                summary.add_scene_notes(&scene);
                let built = match scene.whole_page {
                    Some(reason) => Err(reason),
                    None => page::page_sheet(&scene),
                };
                match built {
                    Ok(sheet) => {
                        summary.pages_rebuilt += 1;
                        summary.cells += sheet.counts.cells;
                        summary.text_boxes += sheet.counts.text_boxes;
                        summary.shapes += sheet.counts.shapes;
                        summary.connectors += sheet.counts.connectors;
                        summary.images += sheet.counts.images;
                        summary.element_pictures += sheet.counts.pictures;
                        if sheet.counts.mixed_runs > 0 {
                            *summary
                                .approximations
                                .entry(MIXED_RUNS_NOTE.into())
                                .or_default() += sheet.counts.mixed_runs;
                        }
                        if !sheet.drawings.is_empty() || sheet.counts.cells > 0 {
                            *summary
                                .approximations
                                .entry(PAGE_SHEET_NOTE.into())
                                .or_default() += 1;
                        }
                        sheets.push(Sheet {
                            name: format!("Page {}", index + 1),
                            kind: SheetKind::Page(Box::new(sheet)),
                        });
                    }
                    Err(reason) => {
                        summary.pages_kept_as_pictures += 1;
                        *summary.picture_reasons.entry(reason.into()).or_default() += 1;
                        sheets.push(Sheet::picture(index, page));
                    }
                }
            }
        }
        summary.mark_page(index + 1, before);
    }
    write_workbook(package, pages, &sheets, render)
}

#[derive(Clone, Debug, PartialEq)]
struct Font {
    family: String,
    size: f64,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: String,
}

#[derive(Clone, Debug, PartialEq)]
struct BorderSide {
    style: &'static str,
    color: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct CellStyle {
    font: Option<Font>,
    fill: Option<String>,
    borders: [Option<BorderSide>; 4],
    horizontal: Option<&'static str>,
    /// `top` or `center`; `None` is Excel's default, the bottom.
    vertical: Option<&'static str>,
    /// Indent levels.
    indent: u32,
    wrap: bool,
    number_format: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Cell {
    value: Option<CellValue>,
    style: CellStyle,
}

#[derive(Clone, Debug)]
enum CellValue {
    Number(f64),
    Text(String),
}

/// What one worksheet page holds.
struct WorksheetPage {
    name: String,
    cells: BTreeMap<(u32, u32), Cell>,
    column_widths: BTreeMap<u32, f64>,
    row_heights: BTreeMap<u32, f64>,
    merges: BTreeSet<(u32, u32, u32, u32)>,
    overlay: Option<Overlay>,
    print: Option<PrintSetup>,
    /// The rows printed at the top of every page, read from the copies the
    /// page repeats.
    title_rows: Option<(u32, u32)>,
    /// Whether the page shows the sheet's grid; docsvg leaves the grid
    /// unstroked for a sheet that hides it.
    grid_lines: bool,
    /// The page's printed header and footer, as a `<headerFooter>` element.
    header_footer: Option<String>,
}

/// How a worksheet page was laid out on paper, read back from where the
/// page put its cells, so the rebuilt sheet prints the same way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PrintSetup {
    /// Excel's `paperSize` code.
    paper: u32,
    landscape: bool,
    /// Percent.
    scale: u32,
    /// Margins in points.
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    centered: bool,
}

impl PrintSetup {
    /// Paper sizes the workbook reader knows, short side first, in points.
    const PAPERS: [(u32, f64, f64); 6] = [
        (1, 612.0, 792.0),
        (5, 612.0, 1_008.0),
        (8, 841.89, 1_190.55),
        (9, 595.28, 841.89),
        (11, 419.53, 595.28),
        (13, 612.0, 936.0),
    ];

    /// The setup that puts content `content_width` points wide, scaled by
    /// `scale`, at (`x`, `y`) on a page `width` by `height` points. `None`
    /// when the page is not a paper size Excel names, as for a sheet drawn
    /// without print settings, whose page is the size of its content.
    fn read(
        width: f64,
        height: f64,
        x: f64,
        y: f64,
        scale: f64,
        content_width: f64,
    ) -> Option<Self> {
        let (short, long) = (width.min(height), width.max(height));
        let paper = Self::PAPERS
            .iter()
            .find(|(_, a, b)| (a - short).abs() < 1.0 && (b - long).abs() < 1.0)?
            .0;
        if !(x.is_finite() && y.is_finite() && scale.is_finite() && scale > 0.0) {
            return None;
        }
        let right_gap = width - x - content_width * scale;
        // Centred content has equal gaps either side and more room than the
        // top margin; its true side margins are not on the page, and any
        // pair narrower than the gaps centres it in the same place.
        // Excel sets it 1.4 points further left, before it is scaled.
        let centered = (x + 2.8 * scale - right_gap).abs() < 1.0 && x > y + 1.0;
        let side = if centered { x.min(18.0) } else { x };
        Some(Self {
            paper,
            landscape: width > height,
            scale: (scale * 100.0).round().clamp(10.0, 400.0) as u32,
            left: side.clamp(0.0, width / 2.0),
            right: if centered {
                side
            } else {
                side.min(right_gap.max(0.0))
            }
            .clamp(0.0, width / 2.0),
            top: y.clamp(0.0, height / 2.0),
            bottom: y.clamp(0.0, height / 2.0),
            centered,
        })
    }

    fn xml(&self) -> String {
        let inches = |points: f64| (points / 72.0 * 1000.0).round() / 1000.0;
        let centered = if self.centered {
            r#"<printOptions horizontalCentered="1"/>"#
        } else {
            ""
        };
        let scale = if self.scale == 100 {
            String::new()
        } else {
            format!(r#" scale="{}""#, self.scale)
        };
        format!(
            r#"{centered}<pageMargins left="{}" right="{}" top="{}" bottom="{}" header="0.3" footer="0.3"/><pageSetup paperSize="{}"{scale} orientation="{}"/>"#,
            inches(self.left),
            inches(self.right),
            inches(self.top),
            inches(self.bottom),
            self.paper,
            if self.landscape {
                "landscape"
            } else {
                "portrait"
            }
        )
    }
}

/// Page content that is not part of the cell grid, as a picture positioned
/// relative to cell A1 of the region.
struct Overlay {
    svg: Vec<u8>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

enum SheetKind {
    Cells {
        cells: BTreeMap<(u32, u32), Cell>,
        column_widths: BTreeMap<u32, f64>,
        row_heights: BTreeMap<u32, f64>,
        merges: BTreeSet<(u32, u32, u32, u32)>,
        overlays: Vec<Overlay>,
        print: Option<PrintSetup>,
        title_rows: Option<(u32, u32)>,
        grid_lines: Option<bool>,
        header_footer: Option<String>,
    },
    /// A page rebuilt from its drawing.
    Page(Box<PageSheet>),
    Picture(usize),
}

struct Sheet {
    name: String,
    kind: SheetKind,
}

impl Sheet {
    fn cells(name: String) -> Self {
        Self {
            name,
            kind: SheetKind::Cells {
                cells: BTreeMap::new(),
                column_widths: BTreeMap::new(),
                row_heights: BTreeMap::new(),
                merges: BTreeSet::new(),
                overlays: Vec::new(),
                print: None,
                title_rows: None,
                grid_lines: None,
                header_footer: None,
            },
        }
    }

    fn picture(index: usize, _page: &SvgPage) -> Self {
        Self {
            name: format!("Page {}", index + 1),
            kind: SheetKind::Picture(index),
        }
    }

    /// Add a page of this sheet. A cell already read from an earlier page,
    /// such as a heading row repeated on every printed page, keeps its first
    /// reading.
    fn merge(&mut self, page: WorksheetPage, summary: &mut EditableSummary) {
        let SheetKind::Cells {
            cells,
            column_widths,
            row_heights,
            merges,
            overlays,
            print,
            title_rows,
            grid_lines,
            header_footer,
        } = &mut self.kind
        else {
            return;
        };
        if print.is_none() {
            *print = page.print;
        }
        grid_lines.get_or_insert(page.grid_lines);
        if header_footer.is_none() {
            *header_footer = page.header_footer;
        }
        if let Some((first, last)) = page.title_rows {
            *title_rows = Some(match *title_rows {
                Some((start, end)) => (start.min(first), end.max(last)),
                None => (first, last),
            });
        }
        for (address, cell) in page.cells {
            if cells.contains_key(&address) {
                continue;
            }
            if cell.value.is_some() {
                summary.cells += 1;
            }
            cells.insert(address, cell);
        }
        for (column, width) in page.column_widths {
            column_widths.entry(column).or_insert(width);
        }
        for (row, height) in page.row_heights {
            row_heights.entry(row).or_insert(height);
        }
        merges.extend(page.merges);
        if let Some(overlay) = page.overlay {
            summary.element_pictures += 1;
            *summary
                .picture_reasons
                .entry("worksheet content outside the cells, such as charts or images".into())
                .or_default() += 1;
            overlays.push(overlay);
        }
    }
}

const CELL_KINDS: &[&str] = &[
    "cell",
    "cell-text",
    "cell-border",
    "worksheet-region",
    "worksheet-cell-region",
];

fn read_worksheet_page(bytes: &[u8], render: &usvg::Options<'_>) -> Result<Option<WorksheetPage>> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    let Ok(document) = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 4_000_000,
            ..Default::default()
        },
    ) else {
        return Ok(None);
    };
    let root = document.root_element();
    if root.attribute("data-source-format") != Some("xlsx") {
        return Ok(None);
    }
    let elements = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>();
    let Some(region) = elements
        .iter()
        .find(|node| node.attribute("data-content-kind") == Some("worksheet-region"))
    else {
        return Ok(None);
    };
    let Some((name, range)) = region
        .attribute("data-source-id")
        .and_then(|value| value.rsplit_once('!'))
    else {
        return Ok(None);
    };
    let Some((_, start_column)) = range.split(':').next().and_then(parse_address) else {
        return Ok(None);
    };
    let ids = elements
        .iter()
        .filter_map(|node| node.attribute("id").map(|id| (id, *node)))
        .collect::<HashMap<_, _>>();
    let mut page = WorksheetPage {
        name: sheet_name(name),
        cells: BTreeMap::new(),
        column_widths: BTreeMap::new(),
        row_heights: BTreeMap::new(),
        merges: BTreeSet::new(),
        overlay: None,
        print: None,
        title_rows: None,
        grid_lines: true,
        header_footer: None,
    };
    let mut lead = String::new();
    let mut cell_ranges = Vec::<Range<usize>>::new();
    // The grid: vertical lines give the columns, horizontal ones the rows.
    let mut column_edges = Vec::new();
    let mut row_edges = Vec::new();
    if let Some(grid) = elements.iter().find(|node| {
        node.attribute("id")
            .is_some_and(|id| id.starts_with("sheet-grid"))
    }) {
        cell_ranges.push(grid.range());
        page.grid_lines = grid
            .attribute("stroke")
            .is_some_and(|stroke| stroke != "none");
        let (segments, _) = path_segments(grid.attribute("d").unwrap_or(""));
        for pair in segments.windows(2) {
            if let [Segment::Move(from), Segment::Line(to)] = pair {
                if (from.x - to.x).abs() < 1e-6 {
                    column_edges.push(from.x);
                } else if (from.y - to.y).abs() < 1e-6 {
                    row_edges.push(from.y);
                }
            }
        }
    }
    sort_dedup(&mut column_edges);
    sort_dedup(&mut row_edges);
    let view = root
        .attribute("viewBox")
        .and_then(|value| svgtypes::ViewBox::from_str(value).ok());
    let placed = region
        .attribute("transform")
        .and_then(|value| svgtypes::Transform::from_str(value).ok())
        .filter(|transform| transform.b.abs() < 1e-9 && transform.c.abs() < 1e-9)
        .unwrap_or_default();
    if let (Some(view), Some(first), Some(last)) = (view, column_edges.first(), column_edges.last())
    {
        page.print = PrintSetup::read(
            view.w,
            view.h,
            placed.e - view.x,
            placed.f - view.y,
            placed.a,
            last - first,
        );
    }
    // Rows drawn on the page from outside its own range are the print
    // titles repeated on it.
    let own_rows = {
        let mut ends = range.split(':').filter_map(parse_address);
        let first = ends.next().map_or(0, |(row, _)| row);
        let last = ends.next().map_or(first, |(row, _)| row);
        first..=last
    };
    for node in &elements {
        if node.attribute("data-content-kind") == Some("worksheet-cell-region")
            && let Some((row, _)) = node
                .attribute("data-source-id")
                .and_then(|value| value.rsplit('!').next())
                .and_then(parse_address)
            && !own_rows.contains(&row)
        {
            page.title_rows = Some(match page.title_rows {
                Some((first, last)) => (first.min(row), last.max(row)),
                None => (row, row),
            });
        }
    }
    // The printed header and footer go back into the sheet's page setup
    // rather than into the picture of what lies outside the cells, which
    // would otherwise reach the page's edge and print on pages of its own.
    let header_footer = elements
        .iter()
        .filter(|node| {
            node.tag_name().name() == "text"
                && matches!(
                    node.attribute("data-content-kind"),
                    Some("page-header" | "page-footer")
                )
        })
        .copied()
        .collect::<Vec<_>>();
    cell_ranges.extend(header_footer.iter().map(roxmltree::Node::range));
    page.header_footer = header_footer_xml(&header_footer, root);
    for (offset, pair) in column_edges.windows(2).enumerate() {
        page.column_widths
            .insert(start_column + offset as u32, pair[1] - pair[0]);
    }
    // Rows are matched to grid bands by where their cells start, so empty
    // rows between them still get their height.
    let mut row_tops = BTreeMap::<i64, u32>::new();
    let key = |value: f64| (value * 100.0).round() as i64;
    let mut rectangles = Vec::new();
    for node in &elements {
        let Some(id) = node.attribute("id") else {
            continue;
        };
        let inside_repeated = node.ancestors().any(|ancestor| {
            ancestor.attribute("data-content-kind") == Some("worksheet-cell-region")
        });
        if let Some(rest) = id.strip_prefix("cell-fill-") {
            cell_ranges.push(node.range());
            let Some((row, column)) = parse_pair(rest) else {
                continue;
            };
            let bounds = rectangle_of(node.attribute("d").unwrap_or(""));
            if let (Some(bounds), false) = (bounds, inside_repeated) {
                row_tops.insert(key(bounds.1), row);
                rectangles.push((row, bounds.3 - bounds.1));
            }
            let fill = node
                .attribute("fill")
                .and_then(parse_color)
                .filter(|color| color.a > 0.0)
                .map(|color| color.hex());
            page.cells.entry((row, column)).or_default().style.fill = fill;
        } else if let Some(rest) = id.strip_prefix("cell-border-") {
            cell_ranges.push(node.range());
            let mut parts = rest.split('-');
            let (Some(row), Some(column), Some(side)) = (
                parts.next().and_then(|v| v.parse::<u32>().ok()),
                parts.next().and_then(|v| v.parse::<u32>().ok()),
                parts.next().and_then(|v| v.parse::<usize>().ok()),
            ) else {
                continue;
            };
            if side > 3 {
                continue;
            }
            let color = node
                .attribute("stroke")
                .and_then(parse_color)
                .unwrap_or(Rgba {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 1.0,
                });
            let width = node
                .attribute("stroke-width")
                .and_then(|value| value.parse::<f64>().ok())
                .unwrap_or(1.0);
            let dashed = node
                .attribute("stroke-dasharray")
                .is_some_and(|value| value != "none");
            let style = match (dashed, width) {
                (true, width) if width <= 1.0 => "dashed",
                (true, _) => "mediumDashed",
                (false, width) if width <= 0.75 => "thin",
                (false, width) if width <= 1.5 => "medium",
                _ => "thick",
            };
            page.cells.entry((row, column)).or_default().style.borders[side] = Some(BorderSide {
                style,
                color: color.hex(),
            });
        } else if id.starts_with("cell-lead-") {
            // The left side of an accounting format; its cell comes next.
            cell_ranges.push(node.range());
            lead = cell_text(*node).0;
        } else if let Some(rest) = id.strip_prefix("cell-text-") {
            let Some((row, column)) = node
                .attribute("data-source-id")
                .and_then(|value| value.rsplit('!').next())
                .and_then(parse_address)
                .or_else(|| parse_pair(rest))
            else {
                continue;
            };
            // The text and the group that clips it to its cell.
            let wrapper = node
                .parent_element()
                .filter(|parent| parent.attribute("clip-path").is_some());
            cell_ranges.push(wrapper.map_or_else(|| node.range(), |parent| parent.range()));
            // The clip sits on the text itself, or on a group around it.
            let clip = node
                .attribute("clip-path")
                .or_else(|| wrapper.and_then(|parent| parent.attribute("clip-path")))
                .and_then(url_reference)
                .and_then(|id| ids.get(id.as_str()))
                .and_then(|clip| clip.children().find(roxmltree::Node::is_element))
                .and_then(|shape| rectangle_of(shape.attribute("d").unwrap_or("")));
            if let (Some(clip), false) = (clip, inside_repeated) {
                row_tops.insert(key(clip.1), row);
                rectangles.push((row, clip.3 - clip.1));
            }
            let (text, font, lines) = cell_text(*node);
            let text = std::mem::take(&mut lead) + &text;
            let anchor = node.attribute("text-anchor").unwrap_or("start");
            let number = parse_display_number(&text);
            // The clip covers the cell, a merged range from it, or the empty
            // neighbours that a line of text runs into. Text runs over only
            // as far as it needs, so a clip that reaches further is a merge.
            let own = column
                .checked_sub(start_column)
                .and_then(|offset| {
                    let offset = offset as usize;
                    Some((*column_edges.get(offset)?, *column_edges.get(offset + 1)?))
                })
                .filter(|(left, right)| right > left);
            let mut merge_end = None;
            let mut cell_box = None;
            if let (Some(clip), Some((left, right))) = (clip, own) {
                let mut box_right = right;
                if clip.0 >= left - 0.5 && clip.2 > right + 0.5 {
                    let size = font.as_ref().map_or(11.0, |font| font.size);
                    let needed = left
                        + 6.0
                        + text
                            .chars()
                            .map(|character| size * crate::ooxml::text_advance_factor(character))
                            .sum::<f64>();
                    let overflow_edge = column_edges
                        .iter()
                        .copied()
                        .find(|edge| *edge > right + 0.5 && *edge >= needed - 0.5);
                    let overflows = anchor != "end"
                        && number.is_none()
                        && lines == 1
                        && overflow_edge.is_some_and(|edge| clip.2 <= edge + 0.5);
                    if !overflows
                        && let Some(end) = span(&page.column_widths, column, clip.2 - left)
                        && end > column
                    {
                        merge_end = Some(end);
                        box_right = clip.2;
                    }
                }
                cell_box = Some((left, clip.1, box_right, clip.3));
            }
            let scale = page.print.as_ref();
            let scale = scale.map_or(1.0, |print| f64::from(print.scale) / 100.0);
            let (vertical, indent) = cell_box.map_or((None, 0), |cell_box| {
                cell_placement(*node, cell_box, anchor, font.as_ref(), lines, root, scale)
            });
            let cell = page.cells.entry((row, column)).or_default();
            cell.style.font = font;
            cell.style.vertical = vertical;
            cell.style.indent = indent;
            cell.style.wrap = lines > 1;
            cell.style.horizontal = match (anchor, number.is_some()) {
                ("middle", _) => Some("center"),
                ("end", false) => Some("right"),
                ("start", true) => Some("left"),
                _ => None,
            };
            match number {
                Some((value, format)) => {
                    cell.value = Some(CellValue::Number(value));
                    cell.style.number_format = format;
                }
                None if !text.is_empty() => cell.value = Some(CellValue::Text(text)),
                None => {}
            }
            if let Some(end) = merge_end {
                page.merges.insert((row, column, row, end));
            }
        } else if id.starts_with("cell-clip-") {
            cell_ranges.push(node.range());
        }
    }
    // Grid bands below a known row take the following row numbers.
    let titles = page
        .title_rows
        .map_or(0..0, |(first, last)| first..last + 1);
    let mut numbers = titles.chain(own_rows.clone()).collect::<Vec<_>>();
    // Not where a hidden row leaves no band.
    if numbers.len() + 1 != row_edges.len() {
        numbers.clear();
    }
    let mut current = None::<u32>;
    for (index, band) in row_edges.windows(2).enumerate() {
        let height = band[1] - band[0];
        let row = row_tops
            .get(&key(band[0]))
            .copied()
            .or(numbers.get(index).copied())
            .or(current.map(|row| row + 1));
        if let Some(row) = row {
            page.row_heights.entry(row).or_insert(height);
            current = Some(row);
        }
    }
    for (row, height) in rectangles {
        page.row_heights
            .entry(row)
            .and_modify(|current| *current = current.min(height))
            .or_insert(height);
    }
    if let Some(background) = elements
        .iter()
        .find(|node| node.attribute("data-role") == Some("page-background"))
    {
        cell_ranges.push(background.range());
    }
    page.overlay = overlay(text, &document, &cell_ranges, region, render)?;
    Ok(Some(page))
}

/// The `<headerFooter>` element that prints `items`, the header and footer
/// texts docsvg drew on a worksheet page. Each text's id ends in its
/// section (such as `LF`), line and item; its numbers stay as printed, except
/// that "n of N" for the page's own place in the sheet becomes the page
/// number and count fields.
fn header_footer_xml(
    items: &[roxmltree::Node<'_, '_>],
    root: roxmltree::Node<'_, '_>,
) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    // "Sheet (2/3)" titles the second of three pages; a sheet on one page
    // has no count.
    let title = root
        .children()
        .find(|node| node.tag_name().name() == "title")
        .and_then(|node| node.text())
        .unwrap_or("");
    let (number, count) = title
        .rsplit_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(n, total)| Some((n.parse::<u32>().ok()?, total.parse::<u32>().ok()?)))
        .unwrap_or((1, 1));
    let mut sections = BTreeMap::<(bool, u8, u32, u32), String>::new();
    for node in items {
        let header = node.attribute("data-content-kind") == Some("page-header");
        let id = node.attribute("id").unwrap_or("");
        let mut parts = id.rsplit('-');
        let item = parts.next().and_then(|part| part.parse::<u32>().ok());
        let line = parts.next().and_then(|part| part.parse::<u32>().ok());
        let position = parts.next().unwrap_or("");
        let (Some(item), Some(line), Some(section)) = (item, line, position.chars().next()) else {
            continue;
        };
        let order = match section {
            'L' => 0,
            'C' => 1,
            'R' => 2,
            _ => continue,
        };
        let mut text = String::new();
        for span in node
            .descendants()
            .filter(|child| child.tag_name().name() == "tspan")
        {
            if let Some(size) = span
                .attribute("font-size")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|size| size.is_finite() && *size >= 1.0)
            {
                text.push_str(&format!("&{}", size.round().min(409.0) as u32));
            }
            let bold = span.attribute("font-weight").is_some_and(|weight| {
                weight == "bold" || weight.parse::<f64>().is_ok_and(|w| w >= 600.0)
            });
            let italic = span.attribute("font-style") == Some("italic");
            let words = span
                .text()
                .unwrap_or("")
                .replace('&', "&&")
                .replace(&format!("{number} of {count}"), "&P of &N");
            // The font code ends in a quote, so text that starts with a
            // digit does not run on into the size before it.
            let style = match (bold, italic) {
                (true, true) => "Bold Italic",
                (true, false) => "Bold",
                (false, true) => "Italic",
                (false, false) => "Regular",
            };
            text.push_str(&format!("&\"-,{style}\"{words}"));
        }
        sections.insert((header, order, line, item), text);
    }
    let field = |header: bool| {
        let mut value = String::new();
        for code in 0..3u8 {
            let mut lines = BTreeMap::<u32, String>::new();
            for ((_, _, line, _), text) in sections
                .iter()
                .filter(|((is_header, order, _, _), _)| *is_header == header && *order == code)
            {
                lines.entry(*line).or_default().push_str(text);
            }
            if lines.is_empty() {
                continue;
            }
            value.push_str(["&L", "&C", "&R"][usize::from(code)]);
            value.push_str(&lines.into_values().collect::<Vec<_>>().join("\n"));
        }
        value
    };
    let (header, footer) = (field(true), field(false));
    let mut xml = String::from("<headerFooter>");
    if !header.is_empty() {
        xml.push_str(&format!("<oddHeader>{}</oddHeader>", escape_text(&header)));
    }
    if !footer.is_empty() {
        xml.push_str(&format!("<oddFooter>{}</oddFooter>", escape_text(&footer)));
    }
    xml.push_str("</headerFooter>");
    Some(xml)
}

/// The page with its cells removed, as a picture, when anything is left.
fn overlay(
    text: &str,
    document: &roxmltree::Document<'_>,
    removed: &[Range<usize>],
    region: &roxmltree::Node<'_, '_>,
    render: &usvg::Options<'_>,
) -> Result<Option<Overlay>> {
    let drawable = [
        "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "image", "use",
    ];
    let leftover = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .any(|node| {
            drawable.contains(&node.tag_name().name())
                && !removed
                    .iter()
                    .any(|range| range.start <= node.range().start && node.range().end <= range.end)
                && !node.ancestors().any(|ancestor| {
                    matches!(
                        ancestor.tag_name().name(),
                        "defs" | "clipPath" | "mask" | "pattern" | "marker" | "symbol"
                    )
                })
                && !node
                    .attribute("data-content-kind")
                    .is_some_and(|kind| CELL_KINDS.contains(&kind))
        });
    if !leftover {
        return Ok(None);
    }
    let art = super::scene::remove_ranges(text.as_bytes(), removed.to_vec());
    let Ok(tree) = usvg::Tree::from_data(&art, render) else {
        return Ok(None);
    };
    if !tree.root().has_children() {
        return Ok(None);
    }
    let layer = tree.root().abs_layer_bounding_box();
    let (natural_width, _) = super::svg_dimensions(&art)?;
    let scale = natural_width / f64::from(tree.size().width());
    let (region_x, region_y) = region
        .attribute("transform")
        .and_then(|value| svgtypes::Transform::from_str(value).ok())
        .map_or((0.0, 0.0), |transform| (transform.e, transform.f));
    let view_box = document
        .root_element()
        .attribute("viewBox")
        .and_then(|value| svgtypes::ViewBox::from_str(value).ok());
    let (view_x, view_y, unit) = view_box.map_or((0.0, 0.0, 0.75), |view| {
        (view.x, view.y, natural_width / view.w)
    });
    let x0 = f64::from(layer.x()) * scale / unit + view_x;
    let y0 = f64::from(layer.y()) * scale / unit + view_y;
    let width = f64::from(layer.width()) * scale / unit;
    let height = f64::from(layer.height()) * scale / unit;
    if !(width > 0.0 && height > 0.0) {
        return Ok(None);
    }
    let cropped = String::from_utf8_lossy(&art).replacen(
        "<svg ",
        &format!(
            r#"<svg viewBox="{x0} {y0} {width} {height}" width="{}pt" height="{}pt" "#,
            width * unit,
            height * unit
        ),
        1,
    );
    let cropped = strip_root_size(&cropped);
    Ok(Some(Overlay {
        svg: cropped.into_bytes(),
        x: (x0 - region_x) * unit,
        y: (y0 - region_y) * unit,
        width: width * unit,
        height: height * unit,
    }))
}

/// Drop the root's original size and viewBox, keeping the ones just added
/// in front of them.
fn strip_root_size(document: &str) -> String {
    let Some(start) = document.find("<svg ") else {
        return document.to_owned();
    };
    let end = document[start..]
        .find('>')
        .map_or(document.len(), |index| start + index);
    let tag = &document[start..end];
    let mut seen = HashMap::new();
    let mut rebuilt = String::new();
    let mut rest = tag;
    // Attributes are `name="value"`; keep the first of each name.
    while let Some(equals) = rest.find("=\"") {
        let name_start = rest[..equals].rfind(' ').map_or(0, |index| index + 1);
        let name = rest[name_start..equals].to_owned();
        let value_end = rest[equals + 2..]
            .find('"')
            .map_or(rest.len(), |index| equals + 2 + index);
        let piece = &rest[..=value_end.min(rest.len() - 1)];
        if seen.insert(name, ()).is_none() {
            rebuilt.push_str(piece);
        } else {
            rebuilt.push_str(piece[..name_start].trim_end());
        }
        rest = &rest[(value_end + 1).min(rest.len())..];
    }
    rebuilt.push_str(rest);
    format!("{}{}{}", &document[..start], rebuilt, &document[end..])
}

fn sort_dedup(values: &mut Vec<f64>) {
    values.sort_by(f64::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
}

/// The last column a box `width` wide starting at `column` reaches.
fn span(widths: &BTreeMap<u32, f64>, column: u32, width: f64) -> Option<u32> {
    let mut total = 0.0;
    let mut current = column;
    loop {
        total += *widths.get(&current)?;
        if total >= width - 0.5 {
            return Some(current);
        }
        current += 1;
        if current > column + 16_384 {
            return None;
        }
    }
}

/// `x0, y0, x1, y1` of a path that traces an axis-aligned rectangle.
fn rectangle_of(data: &str) -> Option<(f64, f64, f64, f64)> {
    let (segments, _) = path_segments(data);
    let mut points = Vec::new();
    for segment in &segments {
        match segment {
            Segment::Move(point) | Segment::Line(point) => points.push(*point),
            Segment::Cubic(..) => return None,
            Segment::Close => {}
        }
    }
    if points.len() < 4 {
        return None;
    }
    let x0 = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
    let y0 = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
    let x1 = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
    let y1 = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Where a cell's text sits in its cell `clip` (x0, y0, x1, y1), read back
/// as Excel's vertical alignment and indent level. docsvg sets a block of
/// lines at the top, middle or bottom of the cell with the gaps that Excel
/// leaves at a print `scale`, and indents by three spaces (0.28 em each) of
/// the sheet's normal font, which is the page's own font size.
fn cell_placement(
    node: roxmltree::Node<'_, '_>,
    clip: (f64, f64, f64, f64),
    anchor: &str,
    font: Option<&Font>,
    lines: usize,
    root: roxmltree::Node<'_, '_>,
    scale: f64,
) -> (Option<&'static str>, u32) {
    let number = |value: Option<&str>| value.and_then(|value| value.parse::<f64>().ok());
    let size = font.map_or(11.0, |font| font.size);
    let (x0, y0, x1, y1) = clip;
    let gaps = TextGaps::on_paper(scale);
    let vertical = number(node.attribute("y")).and_then(|baseline| {
        let family = font.map_or("", |font| font.family.as_str());
        let (above, below) = reach_of(family);
        let between = size * 1.3 * (lines.max(1) - 1) as f64;
        let (top, middle, bottom) = gaps.down.unwrap_or_default();
        let first = y0 + above * size;
        let spare = y1 - y0 - between - (above + below) * size;
        [
            (None, first + spare - bottom),
            (Some("center"), first + spare / 2.0 + middle),
            (Some("top"), first + top),
        ]
        .into_iter()
        .min_by(|a, b| (a.1 - baseline).abs().total_cmp(&(b.1 - baseline).abs()))
        .map(|(vertical, _)| vertical)
    });
    let step = number(root.attribute("font-size")).unwrap_or(11.0) * 3.0 * 0.28;
    let indent = number(node.attribute("x")).map_or(0, |x| {
        let offset = match anchor {
            "start" => x - x0 - gaps.across.0,
            "end" => x1 - gaps.across.2 - x,
            _ => 0.0,
        };
        let levels = (offset / step).round();
        if levels >= 1.0 && (offset - levels * step).abs() < 0.25 {
            levels.min(250.0) as u32
        } else {
            0
        }
    });
    (vertical.flatten(), indent)
}

/// A cell's displayed text, its font, and how many lines it had.
fn cell_text(node: roxmltree::Node<'_, '_>) -> (String, Option<Font>, usize) {
    let mut lines: Vec<String> = Vec::new();
    let mut last_y = None::<String>;
    let mut font = None;
    for span in node
        .descendants()
        .filter(|child| child.tag_name().name() == "tspan")
    {
        if font.is_none() {
            // The writer leaves out what the span shares with the page, so a
            // property may sit on the text or on the root instead.
            let inherited = |name: &str| span.ancestors().find_map(|node| node.attribute(name));
            let decoration = inherited("text-decoration").unwrap_or("");
            font = Some(Font {
                family: inherited("font-family").map_or("Calibri".into(), |family| {
                    family
                        .split(',')
                        .next()
                        .unwrap_or("Calibri")
                        .trim()
                        .trim_matches(['\'', '"'])
                        .to_owned()
                }),
                size: inherited("font-size")
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|size| size.is_finite() && *size > 0.0)
                    .unwrap_or(11.0),
                bold: inherited("font-weight").is_some_and(|weight| {
                    weight == "bold" || weight.parse::<f64>().is_ok_and(|w| w >= 600.0)
                }),
                italic: inherited("font-style").is_some_and(|style| style != "normal"),
                underline: decoration.contains("underline"),
                strike: decoration.contains("line-through"),
                color: inherited("fill")
                    .and_then(parse_color)
                    .map_or("000000".into(), |color| color.hex()),
            });
        }
        let y = span.attribute("y").map(str::to_owned);
        if y.is_some() && y != last_y && !lines.is_empty() && last_y.is_some() {
            lines.push(String::new());
        }
        if y.is_some() {
            last_y = y;
        }
        let own = span
            .children()
            .filter_map(|child| child.text())
            .collect::<String>();
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines.last_mut().expect("a line").push_str(&own);
    }
    if lines.is_empty() {
        lines.push(
            node.descendants()
                .filter_map(|child| child.text())
                .collect::<String>()
                .trim()
                .to_owned(),
        );
    }
    let count = lines.iter().filter(|line| !line.is_empty()).count();
    (lines.join("\n").trim_end().to_owned(), font, count.max(1))
}

/// `B4` as (row 4, column 2).
fn parse_address(address: &str) -> Option<(u32, u32)> {
    let address = address.trim().replace('$', "");
    let letters = address
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>();
    let digits = &address[letters.len()..];
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() {
        return None;
    }
    let mut column = 0u32;
    for letter in letters.chars() {
        column = column * 26 + (letter.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    let row = digits.parse::<u32>().ok()?;
    (row > 0 && row <= 1_048_576 && column <= 16_384).then_some((row, column))
}

fn parse_pair(value: &str) -> Option<(u32, u32)> {
    let mut parts = value.split('-');
    let row = parts.next()?.parse().ok()?;
    let column = parts.next()?.parse().ok()?;
    (row > 0 && column > 0).then_some((row, column))
}

fn column_name(mut column: u32) -> String {
    let mut name = Vec::new();
    while column > 0 {
        let remainder = (column - 1) % 26;
        name.push(char::from(b'A' + remainder as u8));
        column = (column - 1) / 26;
    }
    name.iter().rev().collect()
}

/// A sheet name Excel accepts: at most 31 characters, none of `[]:*?/\`.
fn sheet_name(name: &str) -> String {
    let cleaned = name
        .chars()
        .map(|character| {
            if "[]:*?/\\".contains(character) {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();
    let trimmed = cleaned.trim().trim_matches('\'');
    let name = trimmed.chars().take(31).collect::<String>();
    if name.is_empty() {
        "Sheet".into()
    } else {
        name
    }
}

/// A number read from a cell's displayed text, with the format that shows it
/// the same way: `1,234.5`, `(12)`, `-3`, `$9.99`, `18.2%`. Anything else,
/// including numbers with leading zeros, stays text.
fn parse_display_number(text: &str) -> Option<(f64, Option<String>)> {
    let mut body = text.trim();
    if body.is_empty() || body.len() > 40 {
        return None;
    }
    let mut parenthesised = false;
    if let Some(inner) = body
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    {
        parenthesised = true;
        body = inner.trim();
    }
    let mut negative = parenthesised;
    for minus in ["-", "\u{2212}"] {
        if let Some(rest) = body.strip_prefix(minus) {
            negative = !negative;
            body = rest.trim_start();
        }
    }
    let mut currency = None;
    for symbol in ['$', '€', '£', '¥'] {
        if let Some(rest) = body.strip_prefix(symbol) {
            currency = Some(symbol);
            body = rest.trim_start();
        }
    }
    let percent = body.ends_with('%');
    if percent {
        body = body[..body.len() - 1].trim_end();
    }
    let (integer, fraction) = match body.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (body, None),
    };
    if integer.is_empty()
        || fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let grouped = integer.contains(',');
    if grouped {
        let groups = integer.split(',').collect::<Vec<_>>();
        if groups[0].is_empty()
            || groups[0].len() > 3
            || groups[1..].iter().any(|group| group.len() != 3)
            || !groups
                .iter()
                .all(|group| group.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
    } else if !integer.bytes().all(|b| b.is_ascii_digit())
        || (integer.len() > 1 && integer.starts_with('0'))
        || integer.len() > 15
    {
        return None;
    }
    let digits = integer.replace(',', "");
    let mut value = format!("{digits}.{}", fraction.unwrap_or("0"))
        .parse::<f64>()
        .ok()?;
    if percent {
        value /= 100.0;
    }
    if negative {
        value = -value;
    }
    let decimals = fraction.map_or(0, str::len).min(10);
    let mut format = if grouped {
        "#,##0".to_owned()
    } else {
        "0".to_owned()
    };
    if decimals > 0 {
        format.push('.');
        format.push_str(&"0".repeat(decimals));
    }
    if percent {
        format.push('%');
    }
    if let Some(symbol) = currency {
        format = if symbol == '$' {
            format!("\"$\"{format}")
        } else {
            format!("[${symbol}]{format}")
        };
    }
    if parenthesised {
        format = format!("{format};({format})");
    }
    Some((value, (format != "0").then_some(format)))
}

/// The workbook's distinct fonts, fills, borders, formats and cell styles.
#[derive(Default)]
struct Styles {
    fonts: Vec<Font>,
    fills: Vec<String>,
    borders: Vec<[Option<BorderSide>; 4]>,
    formats: Vec<String>,
    cell_styles: Vec<CellStyle>,
}

impl Styles {
    fn index<T: PartialEq + Clone>(list: &mut Vec<T>, value: &T) -> usize {
        match list.iter().position(|item| item == value) {
            Some(index) => index,
            None => {
                list.push(value.clone());
                list.len() - 1
            }
        }
    }

    /// The `s` index of a cell style; 0 is the default.
    fn style(&mut self, style: &CellStyle) -> usize {
        if *style == CellStyle::default() {
            return 0;
        }
        Self::index(&mut self.cell_styles, style) + 1
    }

    fn xml(&mut self, normal: &NormalFont) -> String {
        let styles = self.cell_styles.clone();
        let mut xfs =
            String::from(r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#);
        for style in &styles {
            let font = style
                .font
                .as_ref()
                .map_or(0, |font| Self::index(&mut self.fonts, font) + 1);
            let fill = style
                .fill
                .as_ref()
                .map_or(0, |fill| Self::index(&mut self.fills, fill) + 2);
            let border = if style.borders.iter().all(Option::is_none) {
                0
            } else {
                Self::index(&mut self.borders, &style.borders) + 1
            };
            let format = style
                .number_format
                .as_ref()
                .map_or(0, |format| Self::index(&mut self.formats, format) + 164);
            let alignment = format!(
                r#"<alignment{}{}{}{}/>"#,
                style
                    .horizontal
                    .map_or_else(String::new, |value| format!(r#" horizontal="{value}""#)),
                style
                    .vertical
                    .map_or_else(String::new, |value| format!(r#" vertical="{value}""#)),
                if style.indent > 0 {
                    format!(r#" indent="{}""#, style.indent)
                } else {
                    String::new()
                },
                if style.wrap { r#" wrapText="1""# } else { "" }
            );
            xfs.push_str(&format!(
                r#"<xf numFmtId="{format}" fontId="{font}" fillId="{fill}" borderId="{border}" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1">{alignment}</xf>"#
            ));
        }
        let formats = self
            .formats
            .iter()
            .enumerate()
            .map(|(index, code)| {
                format!(
                    r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
                    index + 164,
                    escape_attribute(code)
                )
            })
            .collect::<String>();
        let fonts = self
            .fonts
            .iter()
            .map(|font| {
                format!(
                    r#"<font>{}{}{}{}<sz val="{}"/><color rgb="FF{}"/><name val="{}"/></font>"#,
                    if font.bold { "<b/>" } else { "" },
                    if font.italic { "<i/>" } else { "" },
                    if font.strike { "<strike/>" } else { "" },
                    if font.underline { "<u/>" } else { "" },
                    (font.size * 100.0).round() / 100.0,
                    font.color,
                    escape_attribute(&font.family)
                )
            })
            .collect::<String>();
        let fills = self
            .fills
            .iter()
            .map(|color| {
                format!(
                    r#"<fill><patternFill patternType="solid"><fgColor rgb="FF{color}"/><bgColor indexed="64"/></patternFill></fill>"#
                )
            })
            .collect::<String>();
        let borders = self
            .borders
            .iter()
            .map(|sides| {
                let side = |name: &str, side: &Option<BorderSide>| match side {
                    Some(side) => format!(
                        r#"<{name} style="{}"><color rgb="FF{}"/></{name}>"#,
                        side.style, side.color
                    ),
                    None => format!("<{name}/>"),
                };
                format!(
                    "<border>{}{}{}{}<diagonal/></border>",
                    side("left", &sides[0]),
                    side("right", &sides[1]),
                    side("top", &sides[2]),
                    side("bottom", &sides[3])
                )
            })
            .collect::<String>();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="{format_count}">{formats}</numFmts><fonts count="{font_count}"><font><sz val="{normal_size}"/><color theme="1"/><name val="{normal_family}"/></font>{fonts}</fonts><fills count="{fill_count}"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>{fills}</fills><borders count="{border_count}"><border><left/><right/><top/><bottom/><diagonal/></border>{borders}</borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{xf_count}">{xfs}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#,
            format_count = self.formats.len(),
            font_count = self.fonts.len() + 1,
            normal_size = normal.size,
            normal_family = escape_attribute(&normal.family),
            fill_count = self.fills.len() + 2,
            border_count = self.borders.len() + 1,
            xf_count = styles.len() + 1,
        )
        .replace(r#"<numFmts count="0"></numFmts>"#, "")
    }
}

fn write_workbook<W: Write + Seek>(
    package: &mut Package<W>,
    pages: &[SvgPage],
    sheets: &[Sheet],
    render: &usvg::Options<'_>,
) -> Result<()> {
    let mut names = Vec::<String>::new();
    for sheet in sheets {
        let mut name = sheet.name.clone();
        let mut suffix = 2;
        while names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&name))
        {
            let tail = format!(" ({suffix})");
            name = sheet.name.chars().take(31 - tail.len()).collect::<String>() + &tail;
            suffix += 1;
        }
        names.push(name);
    }
    let mut overrides = String::new();
    let mut sheet_list = String::new();
    let mut defined_names = String::new();
    let mut workbook_relationships = String::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let number = index + 1;
        overrides.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#));
        let has_drawing = match &sheet.kind {
            SheetKind::Picture(_) => true,
            SheetKind::Cells { overlays, .. } => !overlays.is_empty(),
            SheetKind::Page(page) => !page.drawings.is_empty(),
        };
        if has_drawing {
            overrides.push_str(&format!(r#"<Override PartName="/xl/drawings/drawing{number}.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/>"#));
        }
        sheet_list.push_str(&format!(
            r#"<sheet name="{}" sheetId="{number}" r:id="rId{number}"/>"#,
            escape_attribute(&names[index])
        ));
        if let SheetKind::Cells {
            title_rows: Some((first, last)),
            ..
        } = &sheet.kind
        {
            defined_names.push_str(&format!(
                r#"<definedName name="_xlnm.Print_Titles" localSheetId="{index}">'{}'!${first}:${last}</definedName>"#,
                escape_text(&names[index].replace('\'', "''"))
            ));
        }
        if let SheetKind::Page(page) = &sheet.kind {
            // The whole grid prints, so the page comes back the size it was.
            defined_names.push_str(&format!(
                r#"<definedName name="_xlnm.Print_Area" localSheetId="{index}">'{}'!$A$1:${}${}</definedName>"#,
                escape_text(&names[index].replace('\'', "''")),
                column_name(page.columns.len().saturating_sub(1).max(1) as u32),
                page.rows.len().saturating_sub(1).max(1)
            ));
        }
        workbook_relationships.push_str(&format!(r#"<Relationship Id="rId{number}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{number}.xml"/>"#));
    }
    workbook_relationships.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#, sheets.len() + 1));
    package.part("[Content_Types].xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="svg" ContentType="image/svg+xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/>{properties}<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>{overrides}</Types>"#,
        properties = property_content_type_overrides(),
    ))?;
    package.part(
        "_rels/.rels",
        root_relationships("xl/workbook.xml", "officeDocument"),
    )?;
    write_common_properties(package)?;
    package.part("xl/workbook.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheet_list}</sheets>{defined_names}</workbook>"#,
        defined_names = if defined_names.is_empty() {
            String::new()
        } else {
            format!("<definedNames>{defined_names}</definedNames>")
        }))?;
    package.part("xl/_rels/workbook.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{workbook_relationships}</Relationships>"#))?;
    let normal = NormalFont::of(pages);
    let mut styles = Styles::default();
    for (index, sheet) in sheets.iter().enumerate() {
        let number = index + 1;
        match &sheet.kind {
            SheetKind::Picture(page_index) => {
                let page = &pages[*page_index];
                let picture = Drawing {
                    bounds: Bounds {
                        x0: 0.0,
                        y0: 0.0,
                        x1: page.width_points,
                        y1: page.height_points,
                    },
                    kind: DrawingKind::Picture {
                        svg: page.bytes.clone(),
                        png: Some(page.fallback_png_bytes()?.into_owned()),
                        reason: None,
                    },
                };
                package.part(&format!("xl/worksheets/sheet{number}.xml"), r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><dimension ref="A1"/><sheetViews><sheetView showGridLines="0" workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="15"/><sheetData/><pageMargins left="0.25" right="0.25" top="0.25" bottom="0.25" header="0" footer="0"/><drawing r:id="rId1"/></worksheet>"#)?;
                write_drawing(package, number, &[picture], None, render)?;
            }
            SheetKind::Cells {
                cells,
                column_widths,
                row_heights,
                merges,
                overlays,
                print,
                grid_lines,
                header_footer,
                ..
            } => {
                let mut page_setup = print.map_or_else(
                    || r#"<pageMargins left="0.25" right="0.25" top="0.25" bottom="0.25" header="0" footer="0"/>"#.to_owned(),
                    |print| print.xml(),
                );
                if let Some(header_footer) = header_footer {
                    page_setup.push_str(header_footer);
                }
                // Pages laid out for paper have cells of the sizes Excel prints.
                let digit = screen_digit(&normal.family, normal.size);
                let (columns, rows, across, down) = if print.is_some() {
                    (
                        normal.printed_columns(column_widths),
                        normal.printed_rows(row_heights),
                        0.75 * digit / normal.printed_digit,
                        1.0 / normal.printed_row,
                    )
                } else {
                    (
                        normal.shown_columns(column_widths),
                        row_heights.clone(),
                        1.0,
                        1.0,
                    )
                };
                let xml = sheet_xml(
                    &mut styles,
                    cells,
                    &columns,
                    &rows,
                    merges,
                    "",
                    &page_setup,
                    !overlays.is_empty(),
                    grid_lines.unwrap_or(true),
                );
                package.part(&format!("xl/worksheets/sheet{number}.xml"), xml)?;
                if !overlays.is_empty() {
                    let pictures = overlays
                        .iter()
                        .map(|overlay| Drawing {
                            bounds: Bounds {
                                x0: overlay.x * across,
                                y0: overlay.y * down,
                                x1: (overlay.x + overlay.width) * across,
                                y1: (overlay.y + overlay.height) * down,
                            },
                            kind: DrawingKind::Picture {
                                svg: overlay.svg.clone(),
                                png: None,
                                reason: None,
                            },
                        })
                        .collect::<Vec<_>>();
                    write_drawing(package, number, &pictures, None, render)?;
                }
            }
            SheetKind::Page(page) => {
                let width = page.columns.last().copied().unwrap_or(0.0);
                let height = page.rows.last().copied().unwrap_or(0.0);
                // Whole pixels are exact in hundredths of a point.
                let measure = |points: f64| format!("{:.2}pt", points);
                // Paper the size of the page, no margins and fit to one
                // page: the sheet prints as the page it came from.
                let page_setup = format!(
                    r#"<pageMargins left="0" right="0" top="0" bottom="0" header="0" footer="0"/><pageSetup paperSize="{}" paperWidth="{}" paperHeight="{}" fitToWidth="1" fitToHeight="1" orientation="{}"/>"#,
                    PrintSetup::PAPERS
                        .iter()
                        .find(|(_, a, b)| {
                            (a - width.min(height)).abs() < 1.0
                                && (b - width.max(height)).abs() < 1.0
                        })
                        .map_or(1, |paper| paper.0),
                    // Paper is named upright; the orientation turns it.
                    measure(width.min(height)),
                    measure(width.max(height)),
                    if width > height {
                        "landscape"
                    } else {
                        "portrait"
                    },
                );
                let columns = PrintedGrid::columns(&page.columns, &normal);
                let rows = PrintedGrid::rows(&page.rows, &normal);
                let xml = sheet_xml(
                    &mut styles,
                    &page.cells,
                    &columns.sizes,
                    &rows.sizes,
                    &page.merges,
                    r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr>"#,
                    &page_setup,
                    !page.drawings.is_empty(),
                    // A drawing's sheet shows the drawing, not Excel's grid.
                    false,
                );
                package.part(&format!("xl/worksheets/sheet{number}.xml"), xml)?;
                if !page.drawings.is_empty() {
                    write_drawing(
                        package,
                        number,
                        &page.drawings,
                        Some((&columns, &rows)),
                        render,
                    )?;
                }
            }
        }
    }
    package.part("xl/styles.xml", styles.xml(&normal))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn sheet_xml(
    styles: &mut Styles,
    cells: &BTreeMap<(u32, u32), Cell>,
    column_widths: &BTreeMap<u32, f64>,
    row_heights: &BTreeMap<u32, f64>,
    merges: &BTreeSet<(u32, u32, u32, u32)>,
    properties: &str,
    page_setup: &str,
    has_drawing: bool,
    grid_lines: bool,
) -> String {
    let mut rows = BTreeMap::<u32, String>::new();
    let mut last_row = 1;
    let mut last_column = 1;
    for ((row, column), cell) in cells {
        if cell.value.is_none() && cell.style == CellStyle::default() {
            continue;
        }
        last_row = last_row.max(*row);
        last_column = last_column.max(*column);
        let reference = format!("{}{row}", column_name(*column));
        let style = styles.style(&cell.style);
        let style = if style > 0 {
            format!(r#" s="{style}""#)
        } else {
            String::new()
        };
        let xml = match &cell.value {
            Some(CellValue::Number(value)) => {
                format!(r#"<c r="{reference}"{style}><v>{value}</v></c>"#)
            }
            Some(CellValue::Text(text)) => format!(
                r#"<c r="{reference}"{style} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                escape_text(text)
            ),
            None => format!(r#"<c r="{reference}"{style}/>"#),
        };
        rows.entry(*row).or_default().push_str(&xml);
    }
    for row in row_heights.keys() {
        rows.entry(*row).or_default();
    }
    let columns = column_widths
        .iter()
        .map(|(column, width)| {
            format!(r#"<col min="{column}" max="{column}" width="{width:.4}" customWidth="1"/>"#)
        })
        .collect::<String>();
    let columns = if columns.is_empty() {
        String::new()
    } else {
        format!("<cols>{columns}</cols>")
    };
    let data = rows
        .iter()
        .map(|(row, cells)| {
            let height = row_heights.get(row).map_or_else(String::new, |height| {
                format!(r#" ht="{:.3}" customHeight="1""#, height.clamp(0.0, 409.0))
            });
            format!(r#"<row r="{row}"{height}>{cells}</row>"#)
        })
        .collect::<String>();
    let merge_cells = if merges.is_empty() {
        String::new()
    } else {
        format!(
            r#"<mergeCells count="{}">{}</mergeCells>"#,
            merges.len(),
            merges
                .iter()
                .map(|(r0, c0, r1, c1)| format!(
                    r#"<mergeCell ref="{}{r0}:{}{r1}"/>"#,
                    column_name(*c0),
                    column_name(*c1)
                ))
                .collect::<String>()
        )
    };
    let drawing = if has_drawing {
        r#"<drawing r:id="rId1"/>"#
    } else {
        ""
    };
    let dimension = format!("A1:{}{last_row}", column_name(last_column));
    let view = if grid_lines {
        ""
    } else {
        r#" showGridLines="0""#
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{properties}<dimension ref="{dimension}"/><sheetViews><sheetView{view} workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="{DEFAULT_ROW_HEIGHT}"/>{columns}<sheetData>{data}</sheetData>{merge_cells}{page_setup}{drawing}</worksheet>"#
    )
}

/// The font column widths are counted in, and what they and row heights come
/// to on paper.
struct NormalFont {
    family: String,
    size: f64,
    /// Points on paper to one digit of width.
    printed_digit: f64,
    /// Points on paper to one of height.
    printed_row: f64,
}

impl NormalFont {
    /// That of worksheets this converter drew, which name the font most of
    /// their text is in; Calibri at 11 points for any other page.
    fn of(pages: &[SvgPage]) -> Self {
        pages
            .iter()
            .find_map(|page| {
                let document =
                    roxmltree::Document::parse(std::str::from_utf8(&page.bytes).ok()?).ok()?;
                let root = document.root_element();
                let family = root
                    .attribute("font-family")
                    .filter(|_| root.attribute("data-source-format") == Some("xlsx"))?;
                let family = family.split(',').next()?.trim().trim_matches(['\'', '"']);
                let size = root.attribute("font-size")?.parse::<f64>().ok()?;
                (1.0..=72.0)
                    .contains(&size)
                    .then(|| Self::new(family, size))
            })
            .unwrap_or_else(|| Self::new("Calibri", 11.0))
    }

    fn new(family: &str, size: f64) -> Self {
        let printed = measure(
            family,
            size,
            DEFAULT_ROW_HEIGHT,
            std::iter::empty(),
            std::iter::empty(),
        );
        Self {
            family: family.to_owned(),
            size,
            printed_digit: printed.digit,
            printed_row: printed.rows.unwrap_or(1.0),
        }
    }

    /// The widths to write for columns that have these on paper, in points.
    fn printed_columns(&self, widths: &BTreeMap<u32, f64>) -> BTreeMap<u32, f64> {
        let digits = |width: &f64| width / self.printed_digit;
        widths
            .iter()
            .map(|(at, width)| (*at, digits(width)))
            .collect()
    }

    /// The heights to write for rows that have these on paper.
    fn printed_rows(&self, heights: &BTreeMap<u32, f64>) -> BTreeMap<u32, f64> {
        let written = |height: &f64| {
            if self.printed_row == 1.0 {
                return *height;
            }
            // Excel cuts a row to whole dots of the printer.
            ((height / PRINTER_DOT).round() + 0.01) * PRINTER_DOT / self.printed_row
        };
        heights
            .iter()
            .map(|(at, height)| (*at, written(height)))
            .collect()
    }

    /// The widths to write for columns that have these on the screen.
    fn shown_columns(&self, widths: &BTreeMap<u32, f64>) -> BTreeMap<u32, f64> {
        let digit = screen_digit(&self.family, self.size);
        let digits = |width: &f64| (width / 0.75).round().max(1.0) / digit;
        widths
            .iter()
            .map(|(at, width)| (*at, digits(width)))
            .collect()
    }
}

/// Columns or rows of whole pixels whose edges on paper are those of a page,
/// or as near as they come.
struct PrintedGrid {
    /// The width or height of each to write.
    sizes: BTreeMap<u32, f64>,
    /// The edges on paper, in points.
    edges: Vec<f64>,
    /// Points on the screen to a point on paper.
    stretch: f64,
}

impl PrintedGrid {
    fn columns(edges: &[f64], normal: &NormalFont) -> Self {
        let digit = screen_digit(&normal.family, normal.size);
        Self::new(edges, normal.printed_digit / digit, 1.0 / digit, f64::round)
    }

    fn rows(edges: &[f64], normal: &NormalFont) -> Self {
        // Excel cuts a row to whole dots, unless it is nearly one more.
        let cut = |dots: f64| (dots + 0.1).floor();
        Self::new(edges, 0.75 * normal.printed_row, 0.75, cut)
    }

    /// `printed` is what a pixel is on paper, `written` what it is in the file,
    /// and `whole` makes whole dots.
    fn new(edges: &[f64], printed: f64, written: f64, whole: fn(f64) -> f64) -> Self {
        let mut at = 0.0;
        let mut placed = vec![at];
        let mut sizes = BTreeMap::new();
        for (index, edge) in edges.iter().enumerate().skip(1) {
            let size = |pixels: f64| whole(pixels * printed / PRINTER_DOT) * PRINTER_DOT;
            let mut pixels = ((edge - at) / printed).round().max(1.0);
            // The last one stays on the page.
            if index + 1 == edges.len() && pixels > 1.0 && at + size(pixels) > edge + 1e-6 {
                pixels -= 1.0;
            }
            at += size(pixels);
            placed.push(at);
            sizes.insert(index as u32, pixels * written);
        }
        Self {
            sizes,
            edges: placed,
            stretch: 0.75 / printed,
        }
    }

    /// The marker of a point on the page.
    fn marker(&self, at: f64) -> (usize, i64) {
        let (index, offset) = marker(&self.edges, at);
        (index, (offset as f64 * self.stretch).round() as i64)
    }
}

/// Where a point falls on the grid: the 0-based column or row and the
/// offset into it, in EMU.
fn marker(edges: &[f64], at: f64) -> (usize, i64) {
    let last = edges.len().saturating_sub(2);
    let index = edges
        .windows(2)
        .position(|pair| at < pair[1])
        .unwrap_or(last)
        .min(last);
    let start = edges.get(index).copied().unwrap_or(0.0);
    (
        index,
        super::drawingml::emu((at - start).max(0.0) * EMU_PER_POINT),
    )
}

/// The sheet's drawing part. With a grid, each object is anchored to the
/// cells it covers and moves with them; without one, to the sheet's corner.
fn write_drawing<W: Write + Seek>(
    package: &mut Package<W>,
    number: usize,
    drawings: &[Drawing],
    grid: Option<(&PrintedGrid, &PrintedGrid)>,
    render: &usvg::Options<'_>,
) -> Result<()> {
    let mut anchors = String::new();
    let mut relationships = String::new();
    let mut media = 0usize;
    let mut add_media = |package: &mut Package<W>,
                         extension: &str,
                         bytes: &[u8]|
     -> Result<usize> {
        media += 1;
        relationships.push_str(&format!(r#"<Relationship Id="rId{media}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image{number}-{media}.{extension}"/>"#));
        package.part(
            &format!("xl/media/image{number}-{media}.{extension}"),
            bytes,
        )?;
        Ok(media)
    };
    for (index, drawing) in drawings.iter().enumerate() {
        let id = index + 2;
        let bounds = drawing.bounds;
        let x = super::drawingml::emu(bounds.x0 * EMU_PER_POINT);
        let y = super::drawingml::emu(bounds.y0 * EMU_PER_POINT);
        let cx = points_to_emu(bounds.width().max(0.0)).max(1);
        let cy = points_to_emu(bounds.height().max(0.0)).max(1);
        let content = match &drawing.kind {
            DrawingKind::Shape {
                name,
                text_box,
                body,
            } => format!(
                r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="{}"/><xdr:cNvSpPr{}/></xdr:nvSpPr>{body}</xdr:sp>"#,
                escape_attribute(name),
                if *text_box { r#" txBox="1""# } else { "" }
            ),
            DrawingKind::Image {
                data,
                extension,
                blip,
                crop,
                properties,
            } => {
                let image = add_media(package, extension, data)?;
                format!(
                    r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Image {id}"/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId{image}">{blip}</a:blip>{crop}<a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr>{properties}</xdr:spPr></xdr:pic>"#
                )
            }
            DrawingKind::Picture { svg, png, reason } => {
                let png = match png {
                    Some(png) => png.clone(),
                    None => render_svg_fallback(
                        svg,
                        bounds.width().max(0.1) * 2.0,
                        bounds.height().max(0.1) * 2.0,
                        render,
                    )?,
                };
                let fallback = add_media(package, "png", &png)?;
                let vector = add_media(package, "svg", svg)?;
                let description = reason.map_or_else(String::new, |reason| {
                    format!(
                        r#" descr="Kept as a picture: {}""#,
                        escape_attribute(reason)
                    )
                });
                format!(
                    r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Picture {id}"{description}/><xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId{fallback}"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="rId{vector}"/></a:ext></a:extLst></a:blip><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></xdr:spPr></xdr:pic>"#
                )
            }
        };
        match grid {
            Some((columns, rows)) => {
                let (from_column, from_column_offset) = columns.marker(bounds.x0);
                let (from_row, from_row_offset) = rows.marker(bounds.y0);
                let (to_column, to_column_offset) = columns.marker(bounds.x1);
                let (to_row, to_row_offset) = rows.marker(bounds.y1);
                anchors.push_str(&format!(r#"<xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>{from_column}</xdr:col><xdr:colOff>{from_column_offset}</xdr:colOff><xdr:row>{from_row}</xdr:row><xdr:rowOff>{from_row_offset}</xdr:rowOff></xdr:from><xdr:to><xdr:col>{to_column}</xdr:col><xdr:colOff>{to_column_offset}</xdr:colOff><xdr:row>{to_row}</xdr:row><xdr:rowOff>{to_row_offset}</xdr:rowOff></xdr:to>{content}<xdr:clientData/></xdr:twoCellAnchor>"#));
            }
            None => anchors.push_str(&format!(r#"<xdr:absoluteAnchor><xdr:pos x="{x}" y="{y}"/><xdr:ext cx="{cx}" cy="{cy}"/>{content}<xdr:clientData/></xdr:absoluteAnchor>"#)),
        }
    }
    package.part(&format!("xl/worksheets/_rels/sheet{number}.xml.rels"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing{number}.xml"/></Relationships>"#))?;
    package.part(&format!("xl/drawings/drawing{number}.xml"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main">{anchors}</xdr:wsDr>"#))?;
    package.part(&format!("xl/drawings/_rels/drawing{number}.xml.rels"), format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}</Relationships>"#))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_displayed_numbers_and_leaves_text_alone() {
        assert_eq!(
            parse_display_number("1,234.50").unwrap(),
            (1234.5, Some("#,##0.00".into()))
        );
        assert_eq!(
            parse_display_number("(12)").unwrap(),
            (-12.0, Some("0;(0)".into()))
        );
        assert_eq!(parse_display_number("18.2%").unwrap().0, 0.182);
        assert_eq!(
            parse_display_number("$9.99").unwrap().1.unwrap(),
            "\"$\"0.00"
        );
        assert_eq!(parse_display_number("42").unwrap(), (42.0, None));
        for text in ["007", "FY2026", "1,23", "12.", "", "Q1 FY26", "1.2.3"] {
            assert!(parse_display_number(text).is_none(), "{text}");
        }
    }

    #[test]
    fn reads_addresses_and_names_sheets() {
        assert_eq!(parse_address("B4"), Some((4, 2)));
        assert_eq!(parse_address("$AA$10"), Some((10, 27)));
        assert_eq!(parse_address("4B"), None);
        assert_eq!(column_name(27), "AA");
        assert_eq!(sheet_name("a/b:c"), "a_b_c");
        assert_eq!(sheet_name(&"x".repeat(40)).len(), 31);
    }

    #[test]
    fn keeps_the_first_of_repeated_root_attributes() {
        let document =
            r#"<svg viewBox="1 2 3 4" width="5" xmlns="x" viewBox="0 0 9 9" width="9"><g/></svg>"#;
        assert_eq!(
            strip_root_size(document),
            r#"<svg viewBox="1 2 3 4" width="5" xmlns="x"><g/></svg>"#
        );
    }
}
