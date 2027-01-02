use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    GradientStop, IDENTITY, LinearGradient, Node, Page, Paint, SourceMeta, Stroke, TextAnchor,
    TextRun, TilingPatternDefinition,
};
use crate::ooxml::chart::{ChartData, ChartSeries};
use crate::ooxml::font_metrics::{FontMetrics, reach_of, with_fallback};
use crate::ooxml::line_break::breaks_between;
use crate::ooxml::pptx::Theme;
use crate::ooxml::xlsx_cell_look::{CellBorder, CellFill, GradientFill, settle_lines};
use crate::ooxml::xlsx_color::{DEFAULT_PALETTE, Palette, pattern_color};
use crate::ooxml::xlsx_comments::{CommentPaper, comment_pages, parse_comments};
use crate::ooxml::xlsx_drawing::{
    CellImage, DrawingContent, DrawingContext, DrawingObject, EmbeddedObjects, LoadedPicture,
    PictureCache, legacy_objects, parse_cell_images, parse_drawing, render_object,
};
use crate::ooxml::xlsx_icons::{icon_count, icon_nodes};
use crate::ooxml::xlsx_number::{
    FILL, Numerals, format_section, format_section_with_fill, format_text,
};
use crate::ooxml::xlsx_page::{
    HeaderFooter, HeaderFooterFields, HeaderPicture, PageMargins, parse_header_footer,
    parse_header_pictures, render_header_footer,
};
use crate::ooxml::xlsx_print::{
    PRINTER_DOT, is_fixed_ms_font, is_line_known, measure, paper_line, printed_size, screen_digit,
    screen_line,
};
use crate::ooxml::xlsx_rich::{
    CellRuns, RAISED_SIZE, RichRun, parse_rich_cells, parse_shared_rich_runs, raised_by,
    runs_of_lines,
};
use crate::ooxml::xlsx_sparkline::{SparklineGroup, parse_sparkline_groups, render_sparkline};
use crate::ooxml::xlsx_table_style::{Look, Table, TableStyles};
use crate::ooxml::xlsx_turned::{Crossings, Slant, TurnedText, Upright, slope};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, decode_xml_reference, local_name, parse_f64, parse_i64,
    text_advance_factor,
};

/// `SHIFTJIS_CHARSET`, which Excel notes on a font used for Japanese.
const SHIFT_JIS_CHARSET: i64 = 128;
const DEFAULT_COLUMN_POINTS: f64 = 48.0;
const DEFAULT_ROW_POINTS: f64 = 15.0;
/// `textRotation="255"`: letters stacked top to bottom.
const STACKED_TEXT: u16 = 255;
/// Spacing of stacked letters, as a multiple of the font size.
const STACKED_LINE_FACTOR: f64 = 1.1;

/// The counter-clockwise angle in degrees of a `textRotation`, or `None`
/// for horizontal or stacked text.
fn text_angle(rotation: u16) -> Option<f64> {
    match rotation {
        1..=90 => Some(f64::from(rotation)),
        91..=180 => Some(-f64::from(rotation - 90)),
        _ => None,
    }
}

/// Width and height of the axis-aligned bounds after rotation.
fn rotated_box(width: f64, height: f64, angle: f64) -> (f64, f64) {
    let (sin, cos) = angle.to_radians().sin_cos();
    (
        width * cos.abs() + height * sin.abs(),
        width * sin.abs() + height * cos.abs(),
    )
}

/// Turn by `angle` degrees counter-clockwise about `(cx, cy)` on a page
/// whose y axis points down.
fn rotation_about(angle: f64, cx: f64, cy: f64) -> [f64; 6] {
    let (sin, cos) = (-angle).to_radians().sin_cos();
    [
        cos,
        sin,
        -sin,
        cos,
        cx - cx * cos + cy * sin,
        cy - cx * sin - cy * cos,
    ]
}

/// What is left between the text of a cell and its sides, in points.
pub(crate) struct TextGaps {
    /// At the left, how far to the right of the middle centred text stands,
    /// and at the right.
    pub(crate) across: (f64, f64, f64),
    /// At the top, how far below the middle, and at the bottom.
    pub(crate) down: Option<(f64, f64, f64)>,
    /// How much wider than its room a wrapped line may be.
    pub(crate) slack: f64,
}

impl TextGaps {
    const ON_SCREEN: Self = Self {
        across: (3.0, 0.0, 3.0),
        down: None,
        slack: 0.0,
    };

    /// As measured in PDFs that Excel wrote at scales from 61% to 100%. Part
    /// of each gap is the same on paper at every scale.
    pub(crate) fn on_paper(scale: f64) -> Self {
        let scale = scale.max(0.01);
        Self {
            across: (1.05 + 1.3 / scale, 1.0, 1.0),
            down: Some((1.0 / scale, 0.35 / scale, 0.2 / scale)),
            slack: 0.2 / scale,
        }
    }
}

/// Finds the cells of a sheet that stand at an angle.
struct SheetSlants<'a> {
    sheet: &'a Sheet,
    styles: &'a Styles,
    index: &'a SheetIndex,
    columns: &'a [f64],
    rows: &'a [f64],
}

impl SheetSlants<'_> {
    /// Merged cells always stand upright.
    fn slope(&self, row: usize, column: usize) -> Option<f64> {
        let cell = self.sheet.cells.get(&(row, column))?;
        if self.index.merged(row, column) {
            return None;
        }
        slope(text_angle(self.styles.cell_style(cell.style_id).rotation))
    }

    /// Whether a cell has lines at its left, right, top and bottom.
    fn lines(&self, row: usize, column: usize) -> [bool; 4] {
        let Some(cell) = self.sheet.cells.get(&(row, column)) else {
            return [false; 4];
        };
        let style = self.styles.cell_style(cell.style_id);
        let own = self.styles.border(style.border_id).sides();
        let table = self.sheet.table_look(row, column).border;
        let table = table.map_or([false; 4], |border| border.sides());
        [0, 1, 2, 3].map(|side| own[side] || table[side])
    }

    /// The slope of the line before a column.
    fn slope_between(&self, row: usize, column: usize) -> Option<f64> {
        self.slope(row, column)
            .or_else(|| self.slope(row, column.checked_sub(1)?))
    }

    /// Whether the line before a column leans over merged cells, which hide it.
    fn over_merged(&self, row: usize, column: usize, slope: Option<f64>) -> bool {
        let under = match slope {
            Some(slope) if slope > 0.0 => Some(column),
            Some(_) => column.checked_sub(1),
            None => None,
        };
        under.is_some_and(|column| self.index.merged(row, column))
    }

    /// Where the slanted lines between the cells of a row start and end.
    fn slanted_lines(&self, row: usize) -> Vec<(f64, f64)> {
        let height = self.rows[row + 1] - self.rows[row];
        let mut found = Vec::new();
        for (&(_, column), _) in self.sheet.cells.range((row, 0)..=(row, usize::MAX)) {
            if self.slope(row, column).is_none() || column + 1 >= self.columns.len() {
                continue;
            }
            for before in [column, column + 1] {
                let line =
                    self.lines(row, before)[0] || before > 0 && self.lines(row, before - 1)[1];
                if let Some(slope) = self.slope_between(row, before).filter(|_| line)
                    && !self.over_merged(row, before, Some(slope))
                {
                    let x = self.columns[before];
                    found.push((x, x + slope * height));
                }
            }
        }
        found
    }

    /// How the edges of a cell stand, and whether the cell itself is slanted:
    /// it has turned text, and a line on one of its sides.
    fn of(
        &self,
        (row, column): (usize, usize),
        (end_row, end_column): (usize, usize),
        crossings: &mut Crossings,
    ) -> (Slant, bool) {
        let own = self.slope(row, column);
        let left = self.slope_between(row, column);
        let right = self.slope_between(row, end_column + 1);
        let bottom = self.slope(end_row + 1, column).and_then(|slope| {
            let end = self
                .index
                .merge_starts
                .get(&(end_row + 1, column))
                .map_or(end_row + 1, |range| range.end_row);
            Some(slope * (self.rows.get(end + 1)? - self.rows[end_row + 1]))
        });
        let mut crossed = |slope: Option<f64>, column: usize| {
            slope.is_none()
                && crossings.cross(row, self.columns[column], || self.slanted_lines(row))
        };
        let hidden = [
            crossed(left, column) || self.over_merged(row, column, left),
            crossed(right, end_column + 1) || self.over_merged(row, end_column + 1, right),
            false,
            false,
        ];
        let slant = Slant {
            hidden,
            slopes: [left, right, own, bottom],
        };
        let lined = own.is_some()
            && (self.lines(row, column) != [false; 4]
                || column > 0 && self.lines(row, column - 1)[1]
                || self.lines(row, end_column + 1)[0]
                || row > 0 && self.lines(row - 1, column)[3]
                || self.lines(end_row + 1, column)[2]);
        (slant, lined)
    }
}

/// Text cut to what a cell can hold, if it is longer.
fn cut_cell_text(text: &str) -> Option<&str> {
    if text.len() <= MAX_CELL_CHARACTERS {
        return None;
    }
    let (end, _) = text.char_indices().nth(MAX_CELL_CHARACTERS)?;
    Some(&text[..end])
}

const MAX_RENDERED_CELLS: usize = 200_000;
/// The empty cells of a table that are drawn in its style.
const MAX_TABLE_CELLS: usize = 200_000;
/// Merged cells with more cells along their edges take the lines of the first.
const MAX_MERGE_EDGE: usize = 4_096;
/// The merged cells looked through on a page for those that began on another.
const MAX_CONTINUED_CHECKS: usize = 20_000;
const MAX_CANVAS_POINTS: f64 = 200_000.0;
/// Excel's sheet size, the furthest a drawing can reach.
const MAX_DRAWING_COLUMNS: usize = 16_384;
const MAX_DRAWING_ROWS: usize = 1_048_576;
const MAX_POPULATED_CELLS: usize = 1_000_000;
/// The most characters Excel keeps in a cell.
const MAX_CELL_CHARACTERS: usize = 32_767;
/// Cells with the same text longer than this share it even when the file
/// repeats it in each cell.
const LONG_CELL_TEXT_BYTES: usize = 1024;
/// Lines and runs of one cell that are drawn as elements of their own. The
/// lines after these that lie outside the cell, and the runs after these, are
/// joined into one: a cell may have one of either per character.
const MAX_CELL_TEXT_PIECES: usize = 256;
/// The most text the formulas of a sheet may build. Formulas past it are
/// reported as not evaluated. Text a formula only reads is shared, not built.
const MAX_BUILT_TEXT_BYTES: usize = 256 << 20;
/// The tallest row Excel makes.
const MAX_ROW_POINTS: f64 = 409.5;
const MAX_SHEET_ROW: usize = 1_048_576;
const MAX_SHEET_COLUMN: usize = 16_384;
/// Cell positions examined to find which cells merged ranges cover. A range is
/// walked cell by cell only while it is smaller than the populated cells;
/// otherwise each populated cell is tested against it.
const MAX_MERGE_CHECKS: usize = 50_000_000;
/// See `Sheet::one_page_shrink`.
const MIN_ONE_PAGE_SHRINK: f64 = 0.88;
const AUTO_TILE_POINTS: f64 = 16_384.0;
const AUTO_TILE_CELLS: usize = 2_000;
/// The same bound for a sheet with a paper size, whose pages the paper
/// already limits: Japanese forms are drawn on grids of hundreds of narrow
/// columns, and a page of one holds thousands of cells.
const PRINT_PAGE_CELLS: usize = 40_000;

/// How one worksheet is split across output pages.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tiling {
    /// Emit the print area as a single page.
    None,
    /// Split until neither axis exceeds the given budget.
    Bounded {
        width_points: f64,
        height_points: f64,
    },
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::open(path, options.max_zip_entry_bytes)?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    convert_package(package, file_name, options, sink)
}

pub(crate) fn convert_bytes(
    bytes: &[u8],
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::from_bytes(bytes, options.max_zip_entry_bytes)?;
    convert_package(package, None, options, sink)
}

fn convert_package<R: Read + Seek>(
    mut package: ZipPackage<R>,
    file_name: Option<String>,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let workbook_part = "xl/workbook.xml";
    if !package.contains(workbook_part) {
        return Err(Error::InvalidInput(
            "XLSX is missing xl/workbook.xml".into(),
        ));
    }
    let workbook_xml = package.read(workbook_part)?;
    let workbook_relationships = package.relationships(workbook_part, options.max_xml_events)?;
    // Bound workbook metadata and potential cross-sheet lookups independently
    // of a small output budget. Keep the previous default sheet ceiling, and
    // continue to honor an explicitly larger budget.
    let max_sheets = options.max_pages.max(ConvertOptions::default().max_pages);
    let workbook = parse_workbook(&workbook_xml, options.max_xml_events, max_sheets)?;
    if workbook.sheets.is_empty() {
        return Err(Error::InvalidInput(
            "XLSX declares no worksheets; xl/workbook.xml has an empty sheets list".into(),
        ));
    }
    // Excel prints only the sheets that are not hidden. A workbook whose
    // every sheet is hidden (Excel will not save one, but other tools do)
    // prints them all rather than nothing.
    let visible = workbook
        .sheets
        .iter()
        .filter(|(name, _)| !workbook.sheet_states.contains_key(name))
        .count();
    let any_visible = visible != 0;
    let printed = if any_visible {
        visible
    } else {
        workbook.sheets.len()
    };
    // Each printed sheet needs at least one page. Actual pagination below
    // also accounts for print regions, chart sheets and comment pages.
    if printed > options.max_pages {
        return Err(Error::LimitExceeded(format!(
            "XLSX prints {printed} sheets; maximum is {}",
            options.max_pages
        )));
    }
    let shared_strings_xml = package.read_optional("xl/sharedStrings.xml")?;
    let mut shared_strings = shared_strings_xml
        .as_deref()
        .map(|xml| parse_shared_strings(xml, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let theme_part = workbook_relationships
        .ids_of_type("/theme")
        .find_map(|(id, _)| workbook_relationships.target(id, workbook_part))
        .unwrap_or_else(|| "xl/theme/theme1.xml".into());
    let theme_xml = package.read_optional(&theme_part)?;
    let mut shape_theme = match &theme_xml {
        Some(xml) => Theme::parse(xml, options.max_xml_events)?,
        None => Theme::default(),
    };
    let theme = shape_theme.colors().clone();
    let styles_xml = package.read_optional("xl/styles.xml")?;
    let palette = Palette::new(theme, styles_xml.as_deref(), options.max_xml_events)?;
    let rich_shared_strings = shared_strings_xml
        .as_deref()
        .map(|xml| parse_shared_rich_runs(xml, &palette, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let mut styles = styles_xml
        .map(|xml| Styles::parse(&xml, palette.clone(), options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    styles.date_1904 = workbook.date_1904;
    // Text in shapes and charts that names no East Asian font has the one
    // that the theme gives for the language of the workbook.
    if let Some(script) = styles.script() {
        shape_theme.use_east_asian_fonts(script);
    }
    let mut pictures = PictureCache::default();
    let cell_images = parse_cell_images(
        &mut package,
        &workbook_relationships,
        workbook_part,
        options.max_xml_events,
    )?;
    let mut warnings = Vec::new();
    let cut = shared_strings
        .iter_mut()
        .filter_map(|text| {
            let short = Arc::from(cut_cell_text(text)?);
            *text = short;
            Some(())
        })
        .count();
    if cut > 0 {
        warnings.push(format!(
            "{cut} shared string(s) were cut to the {MAX_CELL_CHARACTERS} characters a cell can hold"
        ));
    }
    let mut output_page_number = 0usize;
    // Excel numbers the pages of a workbook through, sheet after sheet.
    let mut next_page_number = 1i64;
    for (name, relationship_id) in &workbook.sheets {
        let is_chart_sheet = workbook_relationships
            .relationship_type(relationship_id)
            .is_some_and(|kind| kind.ends_with("/chartsheet"));
        if any_visible && let Some(state) = workbook.sheet_states.get(name) {
            warnings.push(format!(
                "{} {name} is {state} in the workbook and was not printed, as in Excel",
                if is_chart_sheet {
                    "chart sheet"
                } else {
                    "worksheet"
                }
            ));
            continue;
        }
        let Some(sheet_part) = workbook_relationships.target(relationship_id, workbook_part) else {
            return Err(Error::InvalidInput(format!(
                "worksheet relationship {relationship_id} for {name} is missing"
            )));
        };
        let xml = package.read(&sheet_part)?;
        let relationships = package.relationships(&sheet_part, options.max_xml_events)?;
        let mut sheet = parse_sheet(
            &xml,
            name,
            &shared_strings,
            &styles,
            &relationships,
            &sheet_part,
            workbook.print_areas.get(name).cloned().unwrap_or_default(),
            workbook.print_titles.get(name).copied().unwrap_or_default(),
            options.max_xml_events,
        )?;
        if !rich_shared_strings.is_empty()
            || xml
                .windows(b"inlineStr".len())
                .any(|window| window == b"inlineStr")
        {
            sheet.rich_text =
                parse_rich_cells(&xml, &rich_shared_strings, &palette, options.max_xml_events)?;
        }
        if xml
            .windows(b"sparklineGroup".len())
            .any(|window| window == b"sparklineGroup")
        {
            sheet.sparklines = parse_sparkline_groups(&xml, &palette, options.max_xml_events)?;
            // A sparkline in an otherwise empty cell still prints, as a
            // merged range does.
            for sparkline in sheet.sparklines.iter().flat_map(|group| &group.sparklines) {
                let (row, column) = sparkline.target;
                sheet.max_row = sheet.max_row.max(row);
                sheet.max_column = sheet.max_column.max(column);
            }
        }
        let table_parts = relationships
            .ids_of_type("/table")
            .filter_map(|(id, _)| relationships.target(id, &sheet_part))
            .collect::<Vec<_>>();
        for part in table_parts {
            if let Some(xml) = package.read_optional(&part)? {
                sheet.add_table(&xml, &styles, options.max_xml_events)?;
            }
        }
        let drawing_parts = relationships
            .ids_of_type("/drawing")
            .filter_map(|(id, _)| relationships.target(id, &sheet_part))
            .collect::<Vec<_>>();
        let mut drawing_objects = Vec::new();
        // Where the pictures that fill the shapes are.
        let mut object_parts = Vec::new();
        let mut drawings = Vec::new();
        for drawing_part in drawing_parts {
            let drawing_xml = package.read(&drawing_part)?;
            let drawing_relationships =
                package.relationships(&drawing_part, options.max_xml_events)?;
            drawings.push((drawing_part, drawing_xml, drawing_relationships));
        }
        let holds = |name: &[u8]| xml.windows(name.len()).any(|window| window == name);
        let legacy_part = relationships
            .ids_of_type("/vmlDrawing")
            .find(|(id, _)| *id != sheet.header_footer.picture_relationship)
            .and_then(|(id, _)| relationships.target(id, &sheet_part));
        if legacy_part.is_some() || holds(b"oleObject") || holds(b"control ") {
            let legacy = match &legacy_part {
                Some(part) => package
                    .read_optional(part)?
                    .map(|vml| legacy_objects(&vml, options.max_xml_events))
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let objects = EmbeddedObjects::read(&xml, legacy, options.max_xml_events)?;
            let ranges = objects.choices().map(str::to_owned).collect::<Vec<_>>();
            let cells = load_reference_cells(
                &ranges,
                Some(&sheet),
                &workbook,
                &workbook_relationships,
                workbook_part,
                &mut package,
                &shared_strings,
                &styles,
                options.max_xml_events,
            )?;
            let texts = ranges
                .into_iter()
                .filter_map(|range| {
                    let texts = read_reference(&cells, &range, Some(&sheet), false)?
                        .iter()
                        .map(|cell| cell.text.to_string())
                        .collect();
                    Some((range, texts))
                })
                .collect();
            let shown = objects.drawings(&texts);
            sheet.warnings.extend(shown.warnings);
            if let Some(drawing) = shown.of_sheet {
                drawings.push((sheet_part.clone(), drawing, relationships.clone()));
            }
            if let (Some(drawing), Some(part)) = (shown.of_legacy, legacy_part) {
                let relationships = package.relationships(&part, options.max_xml_events)?;
                drawings.push((part, drawing, relationships));
            }
        }
        for (drawing_part, drawing_xml, drawing_relationships) in drawings {
            let (mut objects, drawing_warnings) = parse_drawing(
                &drawing_xml,
                &drawing_relationships,
                &drawing_part,
                &mut DrawingContext {
                    package: &mut package,
                    pictures: &mut pictures,
                    theme: palette.theme(),
                    shape_theme: &shape_theme,
                    max_events: options.max_xml_events,
                },
            )?;
            let source = Rc::new((drawing_part, drawing_relationships));
            object_parts.extend(std::iter::repeat_n(source, objects.len()));
            drawing_objects.append(&mut objects);
            sheet.warnings.extend(drawing_warnings);
        }
        sheet.file_name.clone_from(&file_name);
        if let Some(state) = workbook.sheet_states.get(name) {
            sheet.warnings.push(format!(
                "{} {name} is {state} in the workbook, like every other sheet; all were printed",
                if is_chart_sheet {
                    "chart sheet"
                } else {
                    "worksheet"
                }
            ));
        }
        if is_chart_sheet {
            fill_chart_series_from_cells(
                &mut drawing_objects,
                None,
                &workbook,
                &workbook_relationships,
                workbook_part,
                &mut package,
                &shared_strings,
                &styles,
                options.max_xml_events,
            )?;
            load_sheet_pictures(
                &mut sheet,
                &relationships,
                &sheet_part,
                &cell_images,
                &mut package,
                &mut pictures,
                options.max_xml_events,
            )?;
            output_page_number += 1;
            if output_page_number > options.max_pages {
                return Err(Error::LimitExceeded(format!(
                    "XLSX pagination exceeds {} pages",
                    options.max_pages
                )));
            }
            if starts_print_job(&mut package, &relationships, &sheet_part) {
                next_page_number = 1;
            }
            next_page_number = sheet.number_pages(next_page_number) + 1;
            let page = sheet.render_chart_sheet(output_page_number, &styles, &drawing_objects);
            warnings.extend(page.warnings.iter().cloned());
            sink.consume(page)?;
            continue;
        }
        let formula_context = if sheet_needs_formula_resolver(&sheet, &workbook.defined_names) {
            build_formula_context(
                name,
                &sheet,
                &workbook,
                &workbook_relationships,
                workbook_part,
                &mut package,
                &shared_strings,
                &styles,
                options.max_xml_events,
            )?
        } else {
            FormulaContext {
                sheet_name: name.clone(),
                date_1904: workbook.date_1904,
                ..FormulaContext::default()
            }
        };
        evaluate_missing_formulas(&mut sheet, &styles, &formula_context);
        // After the formulas: a picture cell's `#VALUE!` text is cleared here,
        // and an empty formula result would otherwise be re-evaluated.
        load_sheet_pictures(
            &mut sheet,
            &relationships,
            &sheet_part,
            &cell_images,
            &mut package,
            &mut pictures,
            options.max_xml_events,
        )?;
        fit_row_heights(&mut sheet, &styles)?;
        sheet.measure_for_print(&styles, &mut drawing_objects);
        sheet.show_formats(&styles, &drawing_objects)?;
        fill_sparklines(
            &mut sheet,
            &workbook,
            &workbook_relationships,
            workbook_part,
            &mut package,
            &shared_strings,
            &styles,
            options.max_xml_events,
        )?;
        fill_chart_series_from_cells(
            &mut drawing_objects,
            Some(&sheet),
            &workbook,
            &workbook_relationships,
            workbook_part,
            &mut package,
            &shared_strings,
            &styles,
            options.max_xml_events,
        )?;
        let conditional_matches = resolve_conditional_matches(&mut sheet, &formula_context);
        let grid = sheet.build_grid(&drawing_objects);
        for (index, (object, source)) in drawing_objects.iter_mut().zip(&object_parts).enumerate() {
            let (part, relationships) = source.as_ref();
            let anchor = object
                .anchor
                .rectangle(&grid.column_positions, &grid.row_positions);
            let drawing_warnings = object.draw(
                anchor,
                &shape_theme,
                relationships,
                part,
                &mut package,
                options.max_xml_events,
                &format!("sheet-{}", index + 1),
            )?;
            sheet.warnings.extend(drawing_warnings);
        }
        // Count pages before rendering any: a sheet that spans the whole
        // grid tiles into millions of regions, and rendering the first
        // `max_pages` of them only to fail on the next one took seconds.
        let remaining_pages = options.max_pages.saturating_sub(output_page_number);
        let regions = sheet
            .render_regions(&drawing_objects, remaining_pages)
            .ok_or_else(|| {
                Error::LimitExceeded(format!(
                    "XLSX pagination exceeds {} pages",
                    options.max_pages
                ))
            })?;
        if starts_print_job(&mut package, &relationships, &sheet_part) {
            next_page_number = 1;
        }
        next_page_number = sheet.number_pages(next_page_number) + regions.len() as i64;
        // Built once per sheet: rebuilding it for every printed page made a
        // sheet of many merged ranges cost pages x merges.
        let index = SheetIndex::new(&sheet)?;
        let mut pending = HashMap::<usize, MergeContinuation>::new();
        let first_page = output_page_number + 1;
        for (region_index, planned) in regions.iter().enumerate() {
            output_page_number += 1;
            if output_page_number > options.max_pages {
                return Err(Error::LimitExceeded(format!(
                    "XLSX pagination exceeds {} pages",
                    options.max_pages
                )));
            }
            let mut continuation = pending.remove(&region_index).unwrap_or_default();
            let mut page = sheet.render_region(
                output_page_number,
                &styles,
                &drawing_objects,
                &grid,
                &index,
                &conditional_matches,
                planned.range,
                planned.scale,
                region_index + 1,
                regions.len(),
                planned.below.map(|i| (regions[i].range, first_page + i)),
                &mut continuation,
            )?;
            if region_index == 0 && regions.iter().any(|region| region.below.is_some()) {
                sheet.warn_of_unknown_rows(styles.font(0), &mut page);
            }
            if let Some(target) = planned.below
                && !continuation.text.is_empty()
            {
                pending.insert(target, continuation);
            }
            warnings.extend(page.warnings.iter().cloned());
            sink.consume(page)?;
        }
        if sheet.print_setup.comments_at_end {
            let mut comments = Vec::new();
            for part in relationships
                .ids_of_type("/comments")
                .filter_map(|(id, _)| relationships.target(id, &sheet_part))
                .collect::<Vec<_>>()
            {
                let xml = package.read(&part)?;
                comments.extend(parse_comments(
                    &xml,
                    parse_cell_reference,
                    options.max_xml_events,
                )?);
            }
            comments.sort_by_key(|comment| (comment.row, comment.column));
            let font = styles.font(0);
            let setup = &sheet.print_setup;
            let pages = comment_pages(
                name,
                &comments,
                &CommentPaper {
                    width: setup.paper_width,
                    height: setup.paper_height,
                    left: setup.margin_left,
                    right: setup.margin_right,
                    top: setup.margin_top,
                    bottom: setup.margin_bottom,
                    font_family: font.family.clone(),
                    font_size: font.size,
                },
                output_page_number + 1,
                |text, size, width| {
                    let metrics = FontMetrics::of(&font.family);
                    wrap_cell_text(text, |character| size * metrics.advance(character), width)
                },
            );
            for page in pages {
                output_page_number += 1;
                if output_page_number > options.max_pages {
                    return Err(Error::LimitExceeded(format!(
                        "XLSX pagination exceeds {} pages",
                        options.max_pages
                    )));
                }
                sink.consume(page)?;
            }
        }
    }
    Ok(deduplicate(warnings))
}

/// Break cell text into the lines Excel shows when the cell wraps: at the
/// line breaks in the text, then where the next character would run past
/// `width`: after a space or a hyphen, or between Japanese characters, but not
/// before a closing mark such as 。 or 」. A word longer than the whole width is broken
/// between characters.
fn wrap_cell_text(text: &str, advance: impl Fn(char) -> f64, width: f64) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let characters = paragraph.chars().collect::<Vec<_>>();

        let line = |range: std::ops::Range<usize>| characters[range].iter().collect::<String>();
        let (mut start, mut used) = (0usize, 0.0f64);
        let mut chance = None;
        for (index, &character) in characters.iter().enumerate() {
            if index > start {
                let before = characters[index - 1];
                // A hyphen in a word, as in C1-03, ends a line too.
                let hyphen = before == '-'
                    && character.is_alphanumeric()
                    && (index.checked_sub(2)).is_some_and(|at| characters[at].is_alphanumeric());
                if character != ' '
                    && (before == ' ' || hyphen || breaks_between(before, character))
                {
                    chance = Some(index);
                }
            }
            // Spaces at the end of a line may stand past its edge.
            while character != ' ' && index > start && used + advance(character) > width {
                let end = chance.take().unwrap_or(index);
                lines.push(line(start..end).trim_end_matches(' ').to_owned());
                start = end;
                used = characters[start..index].iter().copied().map(&advance).sum();
            }
            used += advance(character);
        }
        lines.push(line(start..characters.len()));
    }
    lines
}

/// Join each stretch of lines that do not show into its first line, so that a
/// cell of thousands of lines is not thousands of elements. The text is kept.
fn join_hidden_lines<P>(lines: &mut Vec<(usize, (String, P))>, visible: impl Fn(usize) -> bool) {
    lines.dedup_by(|(index, (next, _)), (first, (line, _))| {
        let hidden = !visible(*index) && !visible(*first);
        if hidden {
            line.push(' ');
            line.push_str(next);
        }
        hidden
    });
}

/// Give rows with no stored height the height their text needs, as Excel
/// does when it opens such a file: wrapped text gets a line per wrapped line
/// and a large font gets a taller line. Rows are never made shorter than the
/// default nor taller than Excel's tallest row, and merged cells do not count,
/// as in Excel.
fn fit_row_heights(sheet: &mut Sheet, styles: &Styles) -> Result<()> {
    // Excel stores every height that differs from the default, so in a sheet
    // it wrote a row without one has the default.
    if sheet.heights_are_stored {
        return Ok(());
    }
    let normal_size = styles.font(0).size;
    // Bounded like merged_hidden_cells: listing every position of a merge
    // such as A1:XFD1048576 would take 17 billion steps.
    let merged = merged_populated_cells(&sheet.merges, &sheet.cells, true)?;
    let mut needed = HashMap::<usize, f64>::new();
    for ((row, column), cell) in &sheet.cells {
        if cell.value.is_empty()
            || sheet.row_heights.contains_key(row)
            || sheet.hidden_rows.contains(row)
            || merged.contains(&(*row, *column))
        {
            continue;
        }
        let style = styles.cell_style(cell.style_id);
        let font = styles.font(style.font_id);
        let line_height = font.size * screen_line(&font.family, font.size);
        let height = if let Some(angle) = text_angle(style.rotation) {
            rotated_box(font.width(&cell.value), line_height, angle).1 + 4.0
        } else if style.rotation == STACKED_TEXT {
            font.size * STACKED_LINE_FACTOR * cell.value.chars().count() as f64 + 4.0
        } else if style.wrap_text {
            let indent = f64::from(style.indent) * 3.0 * font.size * text_advance_factor(' ');
            let width = (sheet.column_width(*column) - 6.0 - indent).max(font.size);
            line_height * wrap_cell_text(&cell.value, font.advances(None), width).len() as f64
        } else if font.size <= normal_size && !is_line_known(&font.family) {
            // The default height most likely has room for it.
            continue;
        } else {
            line_height
        };
        let entry = needed.entry(*row).or_insert(sheet.default_row_height);
        *entry = entry.max(height);
    }
    for (row, height) in needed {
        if height > sheet.default_row_height + 0.01 {
            sheet
                .row_heights
                .insert(row, ((height * 4.0).ceil() / 4.0).min(MAX_ROW_POINTS));
        }
    }
    Ok(())
}

/// The most cells one chart series is read from when the file carries no
/// cached values for it.
const MAX_CHART_REFERENCE_CELLS: usize = 100_000;

/// A cell as a chart sees it: its number, if it has one, and the text Excel
/// would show for it.
#[derive(Clone, Debug, Default)]
struct ChartCell {
    number: Option<f64>,
    text: Arc<str>,
}

/// The cells a set of references such as `'Q3 sales'!$B$2:$B$9` point at,
/// by sheet name.
type ReferenceCells = HashMap<String, HashMap<(usize, usize), ChartCell>>;

/// Read the cells behind `references`: from the current sheet when they are
/// on it, from the other sheets' XML otherwise. A reference without a sheet
/// name is on the current sheet.
#[allow(clippy::too_many_arguments)]
fn load_reference_cells(
    references: &[String],
    current: Option<&Sheet>,
    workbook: &WorkbookInfo,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    max_events: usize,
) -> Result<ReferenceCells> {
    let current_name = current.map(|sheet| sheet.name.as_str());
    let mut wanted = HashMap::<String, HashSet<(usize, usize)>>::new();
    let mut cell_count = 0usize;
    for reference in references {
        let Some((sheet_name, range)) = parse_series_reference(reference, current_name) else {
            continue;
        };
        let cells = (range.end_row - range.start_row + 1)
            .saturating_mul(range.end_column - range.start_column + 1);
        cell_count = cell_count.saturating_add(cells);
        if cell_count > MAX_CHART_REFERENCE_CELLS {
            return Err(Error::LimitExceeded(format!(
                "XLSX chart and sparkline references read more than {MAX_CHART_REFERENCE_CELLS} cells"
            )));
        }
        let positions = wanted.entry(sheet_name).or_default();
        for row in range.start_row..=range.end_row {
            for column in range.start_column..=range.end_column {
                positions.insert((row, column));
            }
        }
    }
    let mut cells = ReferenceCells::new();
    for (sheet_name, positions) in wanted {
        let values = match current {
            Some(sheet) if sheet.name == sheet_name => positions
                .iter()
                .filter_map(|position| {
                    let cell = sheet.cells.get(position)?;
                    let number = matches!(cell.data_type, "" | "n")
                        .then(|| cell.raw_value.parse::<f64>().ok())
                        .flatten()
                        .filter(|value| value.is_finite());
                    let text = if cell.value.is_empty() {
                        cell.raw_value.clone()
                    } else {
                        cell.value.clone()
                    };
                    Some((*position, ChartCell { number, text }))
                })
                .collect(),
            _ => {
                let Some(sheet_part) = workbook
                    .sheets
                    .iter()
                    .find(|(name, _)| *name == sheet_name)
                    .and_then(|(_, id)| workbook_relationships.target(id, workbook_part))
                else {
                    continue;
                };
                let xml = package.read(&sheet_part)?;
                read_selected_sheet_values(&xml, &positions, shared_strings, styles, max_events)?
                    .into_iter()
                    .map(|(position, value)| {
                        let cell = match value {
                            FormulaScalar::Number(number) => ChartCell {
                                number: Some(number).filter(|value| value.is_finite()),
                                text: format_chart_number(number).into(),
                            },
                            FormulaScalar::Text(text) | FormulaScalar::Error(text) => {
                                ChartCell { number: None, text }
                            }
                            FormulaScalar::Blank => ChartCell::default(),
                        };
                        (position, cell)
                    })
                    .collect()
            }
        };
        cells.insert(sheet_name, values);
    }
    Ok(cells)
}

/// The cells of one reference in reading order. With `visible_only`, rows
/// and columns hidden on the current sheet are left out; those of other
/// sheets are not known here.
fn read_reference<'a>(
    cells: &'a ReferenceCells,
    reference: &str,
    current: Option<&Sheet>,
    visible_only: bool,
) -> Option<Vec<Cow<'a, ChartCell>>> {
    let (sheet_name, range) =
        parse_series_reference(reference, current.map(|sheet| sheet.name.as_str()))?;
    let sheet_cells = cells.get(&sheet_name)?;
    let hidden = current.filter(|sheet| visible_only && sheet.name == sheet_name);
    let mut output = Vec::new();
    for row in range.start_row..=range.end_row {
        if hidden.is_some_and(|sheet| sheet.hidden_rows.contains(&row)) {
            continue;
        }
        for column in range.start_column..=range.end_column {
            if hidden.is_some_and(|sheet| sheet.hidden_columns.contains(&column)) {
                continue;
            }
            output.push(
                sheet_cells
                    .get(&(row, column))
                    .map_or_else(|| Cow::Owned(ChartCell::default()), Cow::Borrowed),
            );
        }
    }
    Some(output)
}

/// Fill chart series that name their cells (`c:f`) but carry no copy of the
/// values (`c:numCache`, `c:strCache`).
///
/// Excel always writes the copy, but openpyxl and several other generators
/// leave it out, and Excel rebuilds it from the cells when it opens the file.
/// Without this such a chart is an empty frame. Rows and columns hidden on the
/// chart's own sheet are left out when the chart plots visible cells only.
#[allow(clippy::too_many_arguments)]
fn fill_chart_series_from_cells(
    objects: &mut [DrawingObject],
    current: Option<&Sheet>,
    workbook: &WorkbookInfo,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    max_events: usize,
) -> Result<()> {
    for series in chart_data_mut(objects).flat_map(|chart| &mut chart.series) {
        let references = &mut series.references;
        for reference in [
            &mut references.name,
            &mut references.categories,
            &mut references.values,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(range) = workbook.chart_names.get(reference.as_str()) {
                reference.clone_from(range);
            }
        }
    }
    let references = chart_data_mut(objects)
        .flat_map(|chart| {
            chart
                .series
                .iter()
                .flat_map(|series| {
                    missing_series_references(series)
                        .into_iter()
                        .map(String::from)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    if references.is_empty() {
        return Ok(());
    }
    let cells = load_reference_cells(
        &references,
        current,
        workbook,
        workbook_relationships,
        workbook_part,
        package,
        shared_strings,
        styles,
        max_events,
    )?;
    for chart in chart_data_mut(objects) {
        let visible_only = chart.plot_visible_only;
        for series in &mut chart.series {
            let references = series.references.clone();
            let read = |reference: &Option<String>| {
                read_reference(&cells, reference.as_deref()?, current, visible_only)
            };
            if series.name.is_empty()
                && let Some(name) = read(&references.name)
            {
                series.name = name
                    .iter()
                    .map(|cell| chart_label(&cell.text))
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            if series.categories.iter().all(Option::is_none)
                && let Some(categories) = read(&references.categories)
            {
                series.categories = categories
                    .into_iter()
                    .map(|cell| {
                        Some(chart_label(&cell.text).to_string()).filter(|text| !text.is_empty())
                    })
                    .collect();
            }
            if series.x_values.iter().all(Option::is_none)
                && let Some(values) = read(&references.x_values)
            {
                series.x_values = values.into_iter().map(|cell| cell.number).collect();
            }
            if series.values.iter().all(Option::is_none)
                && let Some(values) = read(&references.values)
            {
                series.values = values.into_iter().map(|cell| cell.number).collect();
            }
        }
    }
    Ok(())
}

/// Do not infer a date axis by flattening a matrix or dropping hidden
/// cells. A date and its observation must stay paired by source index.
fn sparkline_range_len(reference: &str, sheet: &Sheet) -> Option<usize> {
    let (name, range) = parse_series_reference(reference, Some(&sheet.name))?;
    if name != sheet.name {
        return None;
    }
    let rows = range.end_row - range.start_row;
    let columns = range.end_column - range.start_column;
    (rows == 0 || columns == 0).then_some(rows.max(columns) + 1)
}

fn sparkline_days(
    reference: &str,
    cells: &ReferenceCells,
    sheet: &Sheet,
    visible_only: bool,
) -> Option<Vec<f64>> {
    let count = sparkline_range_len(reference, sheet)?;
    let dates = read_reference(cells, reference, Some(sheet), visible_only)?;
    if count < 2 || dates.len() != count {
        return None;
    }
    let first = dates[0].number?;
    let mut offsets = Vec::with_capacity(count);
    for date in dates {
        let day = date.number?;
        if day.fract() != 0.0
            || !(0.0..=2_958_465.0).contains(&day)
            || offsets.last().is_some_and(|last| day - first <= *last)
        {
            return None;
        }
        offsets.push(day - first);
    }
    Some(offsets)
}

/// Read the values of every sparkline of the sheet from its cells.
#[allow(clippy::too_many_arguments)]
fn fill_sparklines(
    sheet: &mut Sheet,
    workbook: &WorkbookInfo,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    max_events: usize,
) -> Result<()> {
    let references = sheet
        .sparklines
        .iter()
        .flat_map(|group| {
            group
                .sparklines
                .iter()
                .map(|sparkline| sparkline.reference.clone())
                // Count the date range once against the same reference budget.
                .chain(
                    group
                        .date_reference
                        .iter()
                        .filter(|r| sparkline_range_len(r, sheet).is_some())
                        .cloned(),
                )
        })
        .collect::<Vec<_>>();
    if references.is_empty() {
        return Ok(());
    }
    let cells = load_reference_cells(
        &references,
        Some(sheet),
        workbook,
        workbook_relationships,
        workbook_part,
        package,
        shared_strings,
        styles,
        max_events,
    )?;
    let values = sheet
        .sparklines
        .iter()
        .map(|group| {
            let days = group.date_reference.as_deref().and_then(|reference| {
                sparkline_days(reference, &cells, sheet, !group.display_hidden)
            });
            let members = group
                .sparklines
                .iter()
                .map(|sparkline| {
                    let values = read_reference(
                        &cells,
                        &sparkline.reference,
                        Some(sheet),
                        !group.display_hidden,
                    )
                    .unwrap_or_default()
                    .into_iter()
                    .map(|cell| cell.number)
                    .collect::<Vec<_>>();
                    let aligned = days.is_some()
                        && sparkline_range_len(&sparkline.reference, sheet) == Some(values.len());
                    (values, aligned)
                })
                .collect::<Vec<_>>();
            (days, members)
        })
        .collect::<Vec<_>>();
    for (group, (days, group_values)) in sheet.sparklines.iter_mut().zip(values) {
        group.day_offsets = days.unwrap_or_default();
        for (sparkline, (values, aligned)) in group.sparklines.iter_mut().zip(group_values) {
            sparkline.date_aligned = aligned;
            sparkline.values = values;
        }
    }
    Ok(())
}

/// The part of a cell's text a chart takes as a label. Many series may name
/// the same long cells, and a longer label cannot be drawn anyway.
fn chart_label(text: &str) -> &str {
    text.char_indices()
        .nth(1_000)
        .map_or(text, |(end, _)| &text[..end])
}

fn chart_data_mut(objects: &mut [DrawingObject]) -> impl Iterator<Item = &mut ChartData> {
    objects
        .iter_mut()
        .filter_map(|object| match &mut object.content {
            DrawingContent::Chart(chart) => Some(chart.as_mut()),
            _ => None,
        })
}

/// The references of the parts of a series that have no cached values.
fn missing_series_references(series: &ChartSeries) -> Vec<&str> {
    let references = &series.references;
    [
        (series.name.is_empty(), &references.name),
        (
            series.categories.iter().all(Option::is_none),
            &references.categories,
        ),
        (
            series.x_values.iter().all(Option::is_none),
            &references.x_values,
        ),
        (
            series.values.iter().all(Option::is_none),
            &references.values,
        ),
    ]
    .into_iter()
    .filter(|(missing, _)| *missing)
    .filter_map(|(_, reference)| reference.as_deref())
    .collect()
}

/// `'Q3 sales'!$B$2:$B$9` as a sheet name and a range. A reference without a
/// sheet is on the chart's own sheet. Lists of ranges and whole columns are
/// not read.
fn parse_series_reference(reference: &str, current: Option<&str>) -> Option<(String, MergeRange)> {
    let reference = reference.trim();
    if reference.contains(',') {
        return None;
    }
    let (sheet, range) = match reference.rsplit_once('!') {
        Some((sheet, range)) => (sheet.trim().trim_matches('\'').replace("''", "'"), range),
        None => (current?.to_string(), reference),
    };
    if sheet.is_empty() || sheet.starts_with('[') {
        return None;
    }
    Some((sheet, parse_merge_range(range.trim())?))
}

fn format_chart_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.10}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Resolve the pictures a sheet refers to outside its drawing: the sheet
/// background, the header and footer pictures and pictures placed in cells.
fn load_sheet_pictures(
    sheet: &mut Sheet,
    relationships: &Relationships,
    sheet_part: &str,
    cell_images: &HashMap<usize, CellImage>,
    package: &mut ZipPackage<impl Read + Seek>,
    pictures: &mut PictureCache,
    max_events: usize,
) -> Result<()> {
    if !sheet.background_relationship.is_empty() {
        match relationships.target(&sheet.background_relationship, sheet_part) {
            Some(part) => match pictures.load(package, &part)? {
                Ok(picture) => sheet.background = Some(picture),
                Err(warning) => sheet.warnings.push(format!("sheet background {warning}")),
            },
            None => sheet.warnings.push(format!(
                "sheet background relationship {} is missing",
                sheet.background_relationship
            )),
        }
    }
    let header_relationship = sheet.header_footer.picture_relationship.clone();
    if !header_relationship.is_empty() {
        if let Some(vml_part) = relationships.target(&header_relationship, sheet_part)
            && let Some(vml) = package.read_optional(&vml_part)?
        {
            let vml_relationships = package.relationships(&vml_part, max_events)?;
            let (found, warnings) = parse_header_pictures(
                &vml,
                &vml_relationships,
                &vml_part,
                package,
                pictures,
                max_events,
            )?;
            sheet.header_pictures = found;
            sheet.warnings.extend(warnings);
        } else {
            sheet.warnings.push(format!(
                "header/footer picture part {header_relationship} is missing"
            ));
        }
    }
    if cell_images.is_empty() {
        return Ok(());
    }
    for cell in sheet.cells.values_mut() {
        if cell.value_metadata == 0 {
            continue;
        }
        let reference = cell_reference(cell.row, cell.column);
        match cell_images.get(&cell.value_metadata) {
            Some(CellImage::Local { part, alt_text }) => match pictures.load(package, part)? {
                Ok(picture) => {
                    sheet
                        .cell_pictures
                        .insert((cell.row, cell.column), (picture, alt_text.clone()));
                    cell.value = Arc::default();
                }
                Err(warning) => sheet.warnings.push(format!(
                    "picture in cell {}!{reference}: {warning}",
                    sheet.name
                )),
            },
            Some(CellImage::Web { address }) => {
                sheet.warnings.push(format!(
                    "cell {}!{reference} shows the web picture {address} (IMAGE()), which was not fetched",
                    sheet.name
                ));
                cell.value = Arc::default();
            }
            None => {}
        }
    }
    Ok(())
}

fn sheet_needs_formula_resolver(
    sheet: &Sheet,
    defined_names: &HashMap<String, CellTarget>,
) -> bool {
    let formulas = sheet
        .cells
        .values()
        .filter(|cell| !cell.formula.is_empty())
        .map(|cell| cell.formula.as_str())
        .chain(
            sheet
                .conditional_rules
                .iter()
                .filter_map(|rule| match &rule.kind {
                    ConditionalRuleKind::Expression { formula, .. } => Some(vec![formula.as_str()]),
                    ConditionalRuleKind::CellIs { formulas, .. } => {
                        Some(formulas.iter().map(String::as_str).collect())
                    }
                    _ => None,
                })
                .flatten(),
        );
    formulas.into_iter().any(|formula| {
        formula.contains('!')
            || defined_names
                .keys()
                .any(|name| formula.contains(name.as_str()))
    })
}

struct WorkbookInfo {
    sheets: Vec<(String, String)>,
    /// `state="hidden"` or `state="veryHidden"`, by sheet name.
    sheet_states: HashMap<String, String>,
    date_1904: bool,
    print_areas: HashMap<String, Vec<MergeRange>>,
    print_titles: HashMap<String, PrintTitles>,
    defined_names: HashMap<String, CellTarget>,
    /// The ranges behind the names that Excel gives the data of its newer
    /// charts.
    chart_names: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CellTarget {
    sheet: String,
    row: usize,
    column: usize,
}

#[derive(Clone, Copy, Debug, Default)]
struct PrintTitles {
    rows: Option<(usize, usize)>,
    columns: Option<(usize, usize)>,
}

fn parse_workbook(xml: &[u8], max_events: usize, max_sheets: usize) -> Result<WorkbookInfo> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut result = Vec::new();
    let mut sheet_states = HashMap::new();
    let mut date_1904 = false;
    let mut print_area_capture = None::<usize>;
    let mut print_area_text = String::new();
    let mut raw_print_areas = Vec::<(usize, String)>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "workbook.xml event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"sheet" => {
                    let name = attribute(&start, b"name")
                        .unwrap_or_else(|| format!("Sheet{}", result.len() + 1));
                    let relationship_id = attribute(&start, b"id").unwrap_or_default();
                    if let Some(state) = attribute(&start, b"state")
                        && state != "visible"
                    {
                        sheet_states.insert(name.clone(), state);
                    }
                    if !relationship_id.is_empty() {
                        if result.len() >= max_sheets {
                            return Err(Error::LimitExceeded(format!(
                                "XLSX declares more than {max_sheets} sheets"
                            )));
                        }
                        result.push((name, relationship_id));
                    }
                }
                b"workbookPr" => {
                    date_1904 = attribute(&start, b"date1904")
                        .is_some_and(|value| value == "1" || value == "true");
                }
                b"definedName"
                    if attribute(&start, b"name").as_deref() == Some("_xlnm.Print_Area") =>
                {
                    print_area_capture =
                        attribute(&start, b"localSheetId").and_then(|value| value.parse().ok());
                    print_area_text.clear();
                }
                _ => {}
            },
            Event::Text(text) if print_area_capture.is_some() => {
                print_area_text.push_str(&decode_xlsx_text(&text, "print area")?);
            }
            Event::GeneralRef(reference) if print_area_capture.is_some() => {
                print_area_text.push_str(&decode_xlsx_reference(&reference, "print area")?);
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"definedName" => {
                if let Some(sheet_index) = print_area_capture.take() {
                    raw_print_areas.push((sheet_index, std::mem::take(&mut print_area_text)));
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut print_areas = HashMap::new();
    for (sheet_index, value) in raw_print_areas {
        if let Some((sheet_name, _)) = result.get(sheet_index) {
            let ranges = parse_print_area_ranges(&value);
            if !ranges.is_empty() {
                print_areas.insert(sheet_name.clone(), ranges);
            }
        }
    }
    let print_titles = parse_workbook_print_titles(xml, &result, max_events)?;
    let (defined_names, chart_names) = parse_workbook_defined_names(xml, max_events)?;
    Ok(WorkbookInfo {
        sheets: result,
        sheet_states,
        date_1904,
        print_areas,
        print_titles,
        defined_names,
        chart_names,
    })
}

fn parse_workbook_defined_names(
    xml: &[u8],
    max_events: usize,
) -> Result<(HashMap<String, CellTarget>, HashMap<String, String>)> {
    let mut chart_names = HashMap::new();
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut name = None::<String>;
    let mut value = String::new();
    let mut output = HashMap::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX defined-name event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if local_name(start.name().as_ref()) == b"definedName" => {
                let candidate = attribute(&start, b"name").unwrap_or_default();
                name = (!candidate.starts_with("_xlnm.")).then_some(candidate);
                value.clear();
            }
            Event::Text(text) if name.is_some() => {
                value.push_str(&decode_xlsx_text(&text, "defined name")?);
            }
            Event::GeneralRef(reference) if name.is_some() => {
                value.push_str(&decode_xlsx_reference(&reference, "defined name")?);
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"definedName" => {
                if let Some(name) = name.take() {
                    if name.starts_with("_xlchart.") {
                        chart_names.insert(name, value.trim().to_owned());
                    } else if let Some(target) = parse_named_cell_target(&value) {
                        output.insert(name, target);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok((output, chart_names))
}

fn parse_named_cell_target(value: &str) -> Option<CellTarget> {
    let (sheet, reference) = value.trim().rsplit_once('!')?;
    if reference.contains(':') || reference.contains("#REF!") {
        return None;
    }
    let (row, column) = parse_cell_reference(reference)?;
    let sheet = sheet.trim().trim_matches('\'').replace("''", "'");
    (!sheet.is_empty()).then_some(CellTarget { sheet, row, column })
}

fn parse_print_area_ranges(value: &str) -> Vec<MergeRange> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quoted = false;
    for (index, character) in value.char_indices() {
        if character == '\'' {
            quoted = !quoted;
        } else if character == ',' && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    parts.push(&value[start..]);
    parts
        .into_iter()
        .filter_map(|part| {
            let range = part
                .rsplit_once('!')
                .map_or(part, |(_, range)| range)
                .trim();
            parse_merge_range(range).or_else(|| parse_whole_lines(range))
        })
        .collect()
}

/// Whole columns (`$A:$H`) or rows (`$1:$40`), open at the end: a print area
/// written this way goes as far as the sheet is used.
fn parse_whole_lines(range: &str) -> Option<MergeRange> {
    let range = range.replace('$', "");
    let (first, second) = range.split_once(':')?;
    if let (Ok(first), Ok(second)) = (first.parse::<usize>(), second.parse::<usize>()) {
        return Some(MergeRange {
            start_row: first.min(second).max(1),
            start_column: 1,
            end_row: first.max(second),
            end_column: MAX_SHEET_COLUMN,
        });
    }
    let (first, second) = (parse_column_letters(first)?, parse_column_letters(second)?);
    Some(MergeRange {
        start_row: 1,
        start_column: first.min(second),
        end_row: MAX_SHEET_ROW,
        end_column: first.max(second),
    })
}

fn parse_workbook_print_titles(
    xml: &[u8],
    sheets: &[(String, String)],
    max_events: usize,
) -> Result<HashMap<String, PrintTitles>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut capture = None::<usize>;
    let mut text = String::new();
    let mut raw = Vec::<(usize, String)>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX print-title event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start)
                if local_name(start.name().as_ref()) == b"definedName"
                    && attribute(&start, b"name").as_deref() == Some("_xlnm.Print_Titles") =>
            {
                capture = attribute(&start, b"localSheetId").and_then(|value| value.parse().ok());
                text.clear();
            }
            Event::Text(value) if capture.is_some() => {
                text.push_str(&decode_xlsx_text(&value, "print titles")?);
            }
            Event::GeneralRef(reference) if capture.is_some() => {
                text.push_str(&decode_xlsx_reference(&reference, "print titles")?);
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"definedName" => {
                if let Some(sheet_index) = capture.take() {
                    raw.push((sheet_index, std::mem::take(&mut text)));
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut output = HashMap::new();
    for (sheet_index, value) in raw {
        if let Some((sheet_name, _)) = sheets.get(sheet_index) {
            let titles = parse_print_titles(&value);
            if titles.rows.is_some() || titles.columns.is_some() {
                output.insert(sheet_name.clone(), titles);
            }
        }
    }
    Ok(output)
}

fn parse_print_titles(value: &str) -> PrintTitles {
    let mut titles = PrintTitles::default();
    for part in split_defined_name_parts(value) {
        let range = part
            .rsplit_once('!')
            .map_or(part, |(_, range)| range)
            .trim();
        let range = range.replace('$', "");
        let Some((first, second)) = range.split_once(':') else {
            continue;
        };
        if let (Ok(first), Ok(second)) = (first.parse::<usize>(), second.parse::<usize>()) {
            titles.rows = Some((first.min(second).max(1), first.max(second).max(1)));
        } else if let (Some(first), Some(second)) =
            (parse_column_letters(first), parse_column_letters(second))
        {
            titles.columns = Some((first.min(second), first.max(second)));
        }
    }
    titles
}

fn split_defined_name_parts(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quoted = false;
    for (index, character) in value.char_indices() {
        if character == '\'' {
            quoted = !quoted;
        } else if character == ',' && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

fn parse_column_letters(value: &str) -> Option<usize> {
    let mut column = 0usize;
    for byte in value.bytes() {
        let byte = byte.to_ascii_uppercase();
        if !byte.is_ascii_uppercase() {
            return None;
        }
        column = column
            .checked_mul(26)?
            .checked_add(usize::from(byte - b'A' + 1))?;
    }
    (column > 0).then_some(column)
}

fn parse_shared_strings(xml: &[u8], max_events: usize) -> Result<Vec<Arc<str>>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut result = Vec::new();
    let mut current = String::new();
    let mut in_item = false;
    let mut in_text = false;
    // Phonetic guides (`rPh`, furigana typed through a Japanese IME) are not
    // part of the string's text.
    let mut in_phonetic = false;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "sharedStrings.xml event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => match local_name(start.name().as_ref()) {
                b"si" => {
                    current.clear();
                    in_item = true;
                }
                b"rPh" => in_phonetic = true,
                b"t" if in_item && !in_phonetic => in_text = true,
                _ => {}
            },
            Event::Text(text) if in_text => {
                current.push_str(&decode_xlsx_text(&text, "shared string")?)
            }
            Event::GeneralRef(reference) if in_text => {
                current.push_str(&decode_xlsx_reference(&reference, "shared string")?)
            }
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"t" => in_text = false,
                b"rPh" => in_phonetic = false,
                b"si" => {
                    result.push(shown_text(&std::mem::take(&mut current)).into());
                    in_item = false;
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(result)
}

#[derive(Clone, Debug)]
struct FontStyle {
    family: String,
    /// The Windows character set the font was chosen for.
    charset: i64,
    size: f64,
    color: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    /// How far a superscript stands above the line, as a share of its size.
    raised: f64,
}

impl FontStyle {
    fn metrics(&self) -> FontMetrics {
        FontMetrics::of(&self.family).bold(self.bold)
    }

    /// The width of `text` on one line, in points.
    fn width(&self, text: &str) -> f64 {
        self.metrics().width(text) * self.size
    }

    /// The width to give `text` where the font is one that others stand in
    /// for with other widths.
    fn target_advance(&self, text: &str) -> Option<f64> {
        self.metrics().gives_width(text).then(|| self.width(text))
    }

    /// How far each character moves the next one; at a print scale, in whole
    /// dots of the printer.
    fn advances(&self, scale: Option<f64>) -> impl Fn(char) -> f64 + use<> {
        let (metrics, size) = (self.metrics(), self.size);
        let printed = scale.map(|scale| {
            let scale = scale.max(0.01);
            (printed_size(size, scale), PRINTER_DOT / scale)
        });
        // Where half a character is not a whole dot, ＭＳ 明朝 and
        // ＭＳ ゴシック make it one more.
        let fixed = is_fixed_ms_font(&self.family);
        move |character| {
            let share = metrics.advance(character);
            match printed {
                Some((dots, dot)) if fixed => (dots * 0.5).ceil() * (share * 2.0).round() * dot,
                Some((dots, dot)) => (dots * share).round() * dot,
                None => size * share,
            }
        }
    }

    /// The size its text is drawn in.
    fn size_on_line(&self) -> f64 {
        if self.raised == 0.0 {
            self.size
        } else {
            self.size * RAISED_SIZE
        }
    }

    /// The font of a run in a cell of this one, with the cell's scaled by
    /// `scale`.
    fn of_run(&self, run: &RichRun, scale: f64) -> Self {
        Self {
            family: run.family.clone().unwrap_or_else(|| self.family.clone()),
            size: run.size.map_or(self.size, |size| size * scale),
            bold: run.bold.unwrap_or(self.bold),
            italic: run.italic.unwrap_or(self.italic),
            underline: run.underline.unwrap_or(self.underline),
            strike: run.strike.unwrap_or(self.strike),
            raised: run.raised.unwrap_or(self.raised),
            ..self.clone()
        }
    }

    /// Where the baselines of rich lines are below the top of the first one,
    /// and how high all of them are. Two lines in this font would be
    /// `line_height` apart; larger and raised text takes more.
    fn rich_baselines(
        &self,
        lines: &[Vec<RichRun>],
        scale: f64,
        line_height: f64,
    ) -> (Vec<f64>, f64) {
        let (above, below) = reach_of(&self.family);
        let between = line_height - (above + below) * self.size;
        let mut used = 0.0_f64;
        let mut baselines = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            let (above, below) = line
                .iter()
                .map(|run| {
                    let font = self.of_run(run, scale);
                    let (above, below) = reach_of(&font.family);
                    let (size, raised) = (font.size_on_line(), font.raised * font.size);
                    (above * size + raised, below * size - raised)
                })
                .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
                .unwrap_or((above * self.size, below * self.size));
            if index > 0 {
                used += between;
            }
            baselines.push(used + above);
            used += above + below;
        }
        (baselines, used)
    }
}

impl Default for FontStyle {
    fn default() -> Self {
        Self {
            family: "Calibri, Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
            charset: 1,
            size: 11.0,
            color: "#000000".into(),
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            raised: 0.0,
        }
    }
}

/// A `<patternFill>` while its colours are read.
#[derive(Clone, Debug, Default)]
struct PatternFill {
    pattern: Option<String>,
    foreground: Option<String>,
    background: Option<String>,
    gradient: Option<GradientFill>,
}

impl PatternFill {
    /// A gradient or a hatch, where the fill is one.
    fn uneven(&self) -> Option<CellFill> {
        match &self.gradient {
            Some(gradient) => CellFill::gradient(gradient.clone()),
            None => CellFill::hatch(
                self.pattern.as_deref(),
                self.foreground.as_deref(),
                self.background.as_deref(),
            ),
        }
    }

    /// The colour a cell style's fill gives the cell. A file that names a
    /// colour but no pattern is taken as solid.
    fn color(&self) -> Option<String> {
        pattern_color(
            self.pattern.as_deref().or(Some("solid")),
            self.foreground.as_deref(),
            self.background.as_deref(),
        )
    }

    /// The colour of a differential style, whose plain fill Excel writes the
    /// other way round: the colour is `bgColor`, `fgColor` is that of the
    /// pattern, and `patternType` is left out or `solid`.
    fn differential_color(&self) -> Option<String> {
        match self.pattern.as_deref() {
            None | Some("solid") => self.background.clone().or_else(|| self.foreground.clone()),
            pattern => pattern_color(
                pattern,
                self.foreground.as_deref(),
                self.background.as_deref(),
            ),
        }
    }
}

#[derive(Clone, Debug)]
struct CellStyle {
    font_id: usize,
    fill_id: usize,
    border_id: usize,
    number_format_id: u32,
    horizontal: TextAnchor,
    /// Whether the style names its horizontal alignment; under the general
    /// alignment numbers sit on the right.
    horizontal_set: bool,
    /// `centerContinuous`: centred across the empty cells to the right that
    /// carry the same alignment.
    center_continuous: bool,
    wrap_text: bool,
    vertical: VerticalAlignment,
    /// `<alignment textRotation>`: 1 to 90 turn the text counter-clockwise,
    /// 91 to 180 turn it clockwise by the value less 90, and 255 stacks the
    /// letters one above the other.
    rotation: u16,
    /// `<alignment indent>`: each level is three spaces of the normal font.
    indent: u32,
    /// `<alignment shrinkToFit>`: a line wider than the cell is drawn in a
    /// smaller font, so it fits.
    shrink_to_fit: bool,
}

impl CellStyle {
    /// Under the general alignment numbers sit on the right, and so does text
    /// that is read downwards; an explicit alignment holds for both.
    fn anchor(&self, numeric: bool) -> TextAnchor {
        let right =
            numeric && self.horizontal == TextAnchor::Start || matches!(self.rotation, 90..=179);
        if right && !self.horizontal_set {
            TextAnchor::End
        } else {
            self.horizontal
        }
    }
}

/// `<alignment vertical>`. Excel's default is the bottom of the cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum VerticalAlignment {
    Top,
    Center,
    #[default]
    Bottom,
}

impl From<VerticalAlignment> for Upright {
    fn from(alignment: VerticalAlignment) -> Self {
        match alignment {
            VerticalAlignment::Top => Self::Top,
            VerticalAlignment::Center => Self::Middle,
            VerticalAlignment::Bottom => Self::Bottom,
        }
    }
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            font_id: 0,
            fill_id: 0,
            border_id: 0,
            number_format_id: 0,
            horizontal: TextAnchor::Start,
            horizontal_set: false,
            center_continuous: false,
            wrap_text: false,
            vertical: VerticalAlignment::Bottom,
            rotation: 0,
            indent: 0,
            shrink_to_fit: false,
        }
    }
}

#[derive(Clone, Debug)]
struct Styles {
    fonts: Vec<FontStyle>,
    fills: Vec<Option<String>>,
    /// The fills that are not an even colour, by their place in `fills`.
    uneven_fills: HashMap<usize, CellFill>,
    borders: Vec<CellBorder>,
    cell_styles: Vec<CellStyle>,
    custom_number_formats: HashMap<u32, String>,
    date_1904: bool,
    differential_styles: Vec<Look>,
    table_styles: TableStyles,
    palette: Palette,
}

impl Default for Styles {
    fn default() -> Self {
        Self {
            fonts: vec![FontStyle::default()],
            fills: vec![None],
            uneven_fills: HashMap::new(),
            borders: vec![CellBorder::default()],
            cell_styles: vec![CellStyle::default()],
            custom_number_formats: HashMap::new(),
            date_1904: false,
            differential_styles: Vec::new(),
            table_styles: TableStyles::default(),
            palette: Palette::default(),
        }
    }
}

impl Styles {
    fn parse(xml: &[u8], palette: Palette, max_events: usize) -> Result<Self> {
        let mut styles = Self {
            palette,
            ..Self::default()
        };
        styles.fonts.clear();
        styles.fills.clear();
        styles.borders.clear();
        styles.cell_styles.clear();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut font = None::<FontStyle>;
        let mut fill = None::<PatternFill>;
        let mut border = None::<CellBorder>;
        let mut border_side = None::<String>;
        let mut cell_style = None::<CellStyle>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "styles.xml event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    style_event(
                        &start,
                        &name,
                        &stack,
                        &mut font,
                        &mut fill,
                        &mut border,
                        &mut border_side,
                        &mut cell_style,
                        &mut styles,
                    );
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    style_event(
                        &start,
                        &name,
                        &stack,
                        &mut font,
                        &mut fill,
                        &mut border,
                        &mut border_side,
                        &mut cell_style,
                        &mut styles,
                    );
                    match name.as_str() {
                        "font" if stack.iter().any(|item| item == "fonts") => {
                            styles.fonts.push(font.take().unwrap_or_default());
                        }
                        "fill" if stack.iter().any(|item| item == "fills") => {
                            styles.push_fill(fill.take());
                        }
                        "border" if stack.iter().any(|item| item == "borders") => {
                            styles.borders.push(border.take().unwrap_or_default());
                        }
                        "xf" if stack.iter().any(|item| item == "cellXfs") => {
                            styles
                                .cell_styles
                                .push(cell_style.take().unwrap_or_default());
                        }
                        _ => {}
                    }
                }
                Event::End(end) => {
                    match local_name(end.name().as_ref()) {
                        b"font" => styles.fonts.push(font.take().unwrap_or_default()),
                        b"fill" => styles.push_fill(fill.take()),
                        b"border" => styles.borders.push(border.take().unwrap_or_default()),
                        b"left" | b"right" | b"start" | b"end" | b"top" | b"bottom"
                        | b"diagonal" => {
                            border_side = None;
                        }
                        b"xf" if stack.iter().any(|item| item == "cellXfs") => {
                            styles
                                .cell_styles
                                .push(cell_style.take().unwrap_or_default());
                        }
                        _ => {}
                    }
                    stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        if styles.fonts.is_empty() {
            styles.fonts.push(FontStyle::default());
        }
        if styles.fills.is_empty() {
            styles.fills.push(None);
        }
        if styles.borders.is_empty() {
            styles.borders.push(CellBorder::default());
        }
        if styles.cell_styles.is_empty() {
            styles.cell_styles.push(CellStyle::default());
        }
        styles.differential_styles = parse_differential_styles(xml, &styles.palette, max_events)?;
        styles.table_styles = TableStyles::parse(xml, &styles.differential_styles, max_events)?;
        Ok(styles)
    }

    /// The width in pixels, at 96 to the inch, of a digit in the workbook's
    /// normal font. Column widths are counted in it: 7 for Calibri at 11
    /// points, 8 for the MS and Yu Gothic Japanese Excel starts with.
    fn digit_width(&self) -> f64 {
        let font = self.font(0);
        screen_digit(&font.family, font.size)
    }

    fn cell_style(&self, id: usize) -> &CellStyle {
        self.cell_styles
            .get(id)
            .unwrap_or_else(|| &self.cell_styles[0])
    }

    fn font(&self, id: usize) -> &FontStyle {
        self.fonts.get(id).unwrap_or_else(|| &self.fonts[0])
    }

    fn push_fill(&mut self, fill: Option<PatternFill>) {
        let fill = fill.unwrap_or_default();
        if let Some(uneven) = fill.uneven() {
            self.uneven_fills.insert(self.fills.len(), uneven);
        }
        self.fills.push(if fill.gradient.is_some() {
            None
        } else {
            fill.color()
        });
    }

    fn fill(&self, id: usize) -> Option<&str> {
        self.fills.get(id).and_then(Option::as_deref)
    }

    fn border(&self, id: usize) -> &CellBorder {
        self.borders.get(id).unwrap_or_else(|| &self.borders[0])
    }

    fn format_value(&self, raw: &str, style: &CellStyle) -> String {
        let Ok(value) = raw.parse::<f64>() else {
            return raw.to_owned();
        };
        let format_code = self
            .custom_number_formats
            .get(&style.number_format_id)
            .map(String::as_str)
            .or_else(|| self.builtin_format(style.number_format_id));
        let Some(format_code) = format_code else {
            return general_number(value, GENERAL_CHARACTERS).unwrap_or_else(|| raw.to_owned());
        };
        let format_code = conditional_section(value, format_code).unwrap_or(format_code);
        if is_excel_datetime_format(format_code) {
            return format_excel_datetime(value, format_code, self.date_1904);
        }
        format_number(value, format_code)
    }

    /// The two sides of a number whose format fills the cell between them, as
    /// the currency of an accounting format, and the character that does.
    fn sides(&self, raw: &str, style: &CellStyle) -> Option<(String, char, String)> {
        let code = self
            .custom_number_formats
            .get(&style.number_format_id)
            .map(String::as_str)
            .or_else(|| self.builtin_format(style.number_format_id))
            .filter(|code| code.contains('*') && !is_excel_datetime_format(code))?;
        let (section, value, sign) = number_section(raw.parse().ok()?, code);
        let text = format_section_with_fill(value, section);
        let (left, right) = text.split_once(FILL)?;
        let fill = right.chars().next()?;
        Some((
            format!("{sign}{left}"),
            fill,
            right[fill.len_utf8()..].to_owned(),
        ))
    }

    /// A text as the format of its cell shows it: 山田 is 山田様 in `@"様"`.
    /// The text itself is shared, not copied, where the format adds nothing.
    fn format_shared_text(&self, text: &Arc<str>, style: &CellStyle) -> Arc<str> {
        self.custom_number_formats
            .get(&style.number_format_id)
            .and_then(|code| format_text(text, &number_format_sections(code)))
            .map_or_else(|| Arc::clone(text), Arc::from)
    }

    /// The East Asian script of the workbook's normal font, by its ISO code.
    fn script(&self) -> Option<&'static str> {
        match self.font(0).charset {
            129 => Some("Hang"),
            134 => Some("Hans"),
            136 => Some("Hant"),
            _ => self.is_japanese().then_some("Jpan"),
        }
    }

    /// Whether Japanese Excel made the workbook: its normal font is a
    /// Japanese one.
    fn is_japanese(&self) -> bool {
        let font = self.font(0);
        let family = font.family.split(',').next().unwrap_or_default();
        font.charset == SHIFT_JIS_CHARSET
            || ["ＭＳ", "游", "メイリオ", "ヒラギノ"]
                .iter()
                .any(|name| family.contains(name))
            || [
                "ms pgothic",
                "ms gothic",
                "ms mincho",
                "yu gothic",
                "yu mincho",
                "meiryo",
            ]
            .iter()
            .any(|name| family.to_ascii_lowercase().contains(name))
    }

    /// The code of a format the file names by number only. Excel shows some
    /// of them by the language it runs in; a workbook of Japanese Excel is
    /// shown as there, others as in English.
    fn builtin_format(&self, id: u32) -> Option<&'static str> {
        if self.is_japanese() {
            let code = match id {
                5 => "¥#,##0;¥-#,##0",
                6 => "¥#,##0;[Red]¥-#,##0",
                7 => "¥#,##0.00;¥-#,##0.00",
                8 => "¥#,##0.00;[Red]¥-#,##0.00",
                14 => "yyyy/m/d",
                22 => "yyyy/m/d h:mm",
                37 => "#,##0;-#,##0",
                38 => "#,##0;[Red]-#,##0",
                39 => "#,##0.00;-#,##0.00",
                40 => "#,##0.00;[Red]-#,##0.00",
                _ => return builtin_number_format(id),
            };
            return Some(code);
        }
        builtin_number_format(id)
    }

    /// Whether a cell shows its number as General does: with the digits that
    /// fit its column.
    fn is_general(&self, style: &CellStyle) -> bool {
        self.custom_number_formats
            .get(&style.number_format_id)
            .map(String::as_str)
            .or_else(|| self.builtin_format(style.number_format_id))
            .is_none_or(|code| {
                let code = code.trim();
                code.eq_ignore_ascii_case("general") || code == "G/標準"
            })
    }

    /// The colour a number format's section gives its value, as `[Red]` in
    /// `#,##0;[Red]-#,##0` does for negative numbers.
    fn value_color(&self, raw: &str, style: &CellStyle) -> Option<String> {
        let value = raw.parse::<f64>().ok()?;
        let format_code = self
            .custom_number_formats
            .get(&style.number_format_id)
            .map(String::as_str)
            .or_else(|| self.builtin_format(style.number_format_id))?;
        if let Some(section) = conditional_section(value, format_code) {
            return format_section_color(section);
        }
        let sections = number_format_sections(format_code);
        let section = if value < 0.0 && sections.len() >= 2 {
            sections[1]
        } else if value == 0.0 && sections.len() >= 3 {
            sections[2]
        } else {
            sections[0]
        };
        format_section_color(section)
    }
}

/// The first `[Colour]` of a number-format section: one of the eight names
/// or `[ColorN]` from the default palette.
fn format_section_color(section: &str) -> Option<String> {
    let mut rest = section;
    while let Some(open) = rest.find('[') {
        let close = rest[open..].find(']')? + open;
        let name = rest[open + 1..close].to_ascii_lowercase();
        let color = match name.as_str() {
            "black" => Some("#000000"),
            "white" => Some("#FFFFFF"),
            "red" => Some("#FF0000"),
            "green" => Some("#00FF00"),
            "blue" => Some("#0000FF"),
            "yellow" => Some("#FFFF00"),
            "magenta" => Some("#FF00FF"),
            "cyan" => Some("#00FFFF"),
            _ => name
                .strip_prefix("color")
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| DEFAULT_PALETTE.get(index.checked_sub(1)?).copied()),
        };
        if let Some(color) = color {
            return Some(color.to_string());
        }
        rest = &rest[close + 1..];
    }
    None
}

/// Splits a number format into its `;`-separated sections, ignoring any `;`
/// inside quotes, brackets or after a backslash.
fn number_format_sections(format_code: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let (mut start, mut quoted, mut bracketed, mut escaped) = (0, false, false, false);
    for (index, character) in format_code.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' if !quoted => escaped = true,
            '"' if !bracketed => quoted = !quoted,
            '[' if !quoted => bracketed = true,
            ']' if !quoted => bracketed = false,
            ';' if !quoted && !bracketed => {
                sections.push(&format_code[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    sections.push(&format_code[start..]);
    sections
}

/// The section whose test, such as `[<=999]`, the value meets: postal codes
/// and telephone numbers are written `[<=999]000;[<=9999]000-00;000-0000`,
/// and 元年 with a test on the stored serial. `None` when no section has a
/// test. Never the section for text.
fn conditional_section(value: f64, format_code: &str) -> Option<&str> {
    if !value.is_finite()
        || !format_code.starts_with('[')
        || !format_code.contains(['<', '>', '='])
        || !format_code.contains(';')
    {
        return None;
    }
    let sections = number_format_sections(format_code);
    if !(2..=4).contains(&sections.len()) {
        return None;
    }
    for (index, &section) in sections.iter().take(3).enumerate() {
        let mut rest = section;
        let mut matched = None;
        while let Some(bracket) = rest.strip_prefix('[') {
            let (token, tail) = bracket.split_once(']')?;
            rest = tail;
            // Skip locale, colour and elapsed-time directives.
            let Some(op) = ["<=", ">=", "<>", "<", ">", "="]
                .into_iter()
                .find(|op| token.starts_with(op))
            else {
                continue;
            };
            let limit = token[op.len()..].trim().parse::<f64>().ok()?;
            if matched.is_some() || index == 2 || !limit.is_finite() {
                return None;
            }
            matched = Some(match op {
                "<=" => value <= limit,
                ">=" => value >= limit,
                "<>" => value != limit,
                "<" => value < limit,
                ">" => value > limit,
                _ => value == limit,
            });
        }
        match matched {
            Some(true) => return Some(section),
            Some(false) => continue,
            None if index == 0 => return None,
            // Between a test and the last section stands the one for negative
            // numbers.
            None if index == 1 && sections.len() > 2 && value >= 0.0 => continue,
            None => return Some(section),
        }
    }
    None
}

/// A number as a cell with this format shows it, dates included.
pub(super) fn format_number_as(value: f64, format_code: &str, date_1904: bool) -> String {
    let code = conditional_section(value, format_code).unwrap_or(format_code);
    if is_excel_datetime_format(code) {
        format_excel_datetime(value, code, date_1904)
    } else {
        format_number(value, format_code)
    }
}

/// Formats `value` with an Excel number format such as
/// `"$"#,##0;("$"#,##0)`. A negative value uses the second section when
/// there is one, and that section supplies its own sign or parentheses; with
/// one section the minus sign goes in front of everything, as in `-$1,200`.
fn format_number(value: f64, format_code: &str) -> String {
    let (section, value, sign) = number_section(value, format_code);
    let upper = section.to_ascii_uppercase();
    if upper.contains("E+") || upper.contains("E-") {
        return format!("{sign}{}", format_scientific(value, section));
    }
    if let Some(fraction) = format_fraction(value, section) {
        return format!("{sign}{fraction}");
    }
    let mut formatted = format!("{sign}{}", format_section(value, section));
    // A lone `-0` from rounding a tiny negative value reads as zero in Excel.
    if sign == "-"
        && Numerals::of(section).is_none()
        && !formatted.chars().any(|c| c.is_ascii_digit() && c != '0')
    {
        formatted.remove(0);
    }
    formatted
}

/// The section of a format that shows a number, what of the number it shows,
/// and the sign that goes before it.
fn number_section(value: f64, format_code: &str) -> (&str, f64, &'static str) {
    let sections = number_format_sections(format_code);
    if let Some(section) = conditional_section(value, format_code) {
        // A section for negative numbers by its test shows no sign of its own.
        let negative = value < 0.0 && !section.trim_start_matches('[').starts_with(['<', '=']);
        (section, value.abs(), if negative { "-" } else { "" })
    } else if value < 0.0 && sections.len() >= 2 {
        (sections[1], -value, "")
    } else if value == 0.0 && sections.len() >= 3 {
        (sections[2], 0.0, "")
    } else if value < 0.0 {
        (sections[0], -value, "-")
    } else {
        (sections[0], value, "")
    }
}

fn builtin_number_format(id: u32) -> Option<&'static str> {
    match id {
        1 => Some("0"),
        2 => Some("0.00"),
        3 => Some("#,##0"),
        4 => Some("#,##0.00"),
        5 | 6 => Some("$#,##0"),
        7 | 8 => Some("$#,##0.00"),
        9 => Some("0%"),
        10 => Some("0.00%"),
        11 => Some("0.00E+00"),
        12 => Some("# ?/?"),
        13 => Some("# ??/??"),
        14 => Some("m/d/yyyy"),
        15 => Some("d-mmm-yy"),
        16 => Some("d-mmm"),
        17 => Some("mmm-yy"),
        18 => Some("h:mm AM/PM"),
        19 => Some("h:mm:ss AM/PM"),
        20 => Some("h:mm"),
        21 => Some("h:mm:ss"),
        22 => Some("m/d/yyyy h:mm"),
        // Excel leaves 27–36 and 50–58 to the locale and writes no format
        // code for them. These are the Japanese ones, which Japanese Excel
        // uses for 2023年3月15日 and the 令和 era; Chinese and Korean Excel
        // give the same ids similar dates with 年/月/日.
        27 | 36 | 50 | 57 => Some("[$-411]ge.m.d"),
        28 | 29 | 51 | 54 | 58 => Some("[$-411]ggge\"年\"m\"月\"d\"日\""),
        30 => Some("m/d/yy"),
        31 => Some("yyyy\"年\"m\"月\"d\"日\""),
        32 => Some("h\"時\"mm\"分\""),
        33 => Some("h\"時\"mm\"分\"ss\"秒\""),
        34 | 52 | 55 => Some("yyyy\"年\"m\"月\""),
        35 | 53 | 56 => Some("m\"月\"d\"日\""),
        37 => Some("#,##0;(#,##0)"),
        38 => Some("#,##0;[Red](#,##0)"),
        39 => Some("#,##0.00;(#,##0.00)"),
        40 => Some("#,##0.00;[Red](#,##0.00)"),
        45 => Some("mm:ss"),
        46 => Some("[h]:mm:ss"),
        47 => Some("mm:ss.0"),
        _ => None,
    }
}

fn parse_differential_styles(
    xml: &[u8],
    palette: &Palette,
    max_events: usize,
) -> Result<Vec<Look>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut current = None::<(Look, PatternFill)>;
    let finish = |current: &mut Option<(Look, PatternFill)>| {
        let (mut style, fill) = current.take().unwrap_or_default();
        style.fill = fill.differential_color();
        style
    };
    let mut output = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX differential-style event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_differential_style_event(&start, &name, &stack, palette, &mut current);
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_differential_style_event(&start, &name, &stack, palette, &mut current);
                if name == "dxf" && stack.iter().any(|item| item == "dxfs") {
                    output.push(finish(&mut current));
                }
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"dxf" {
                    output.push(finish(&mut current));
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(output)
}

fn apply_differential_style_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    palette: &Palette,
    current: &mut Option<(Look, PatternFill)>,
) {
    if name == "dxf" && stack.iter().any(|item| item == "dxfs") {
        *current = Some(Default::default());
        return;
    }
    let Some((style, fill)) = current.as_mut() else {
        return;
    };
    if stack.iter().any(|item| item == "font") {
        match name {
            "color" => style.text = palette.color(start),
            "b" => style.bold = Some(flag_value(start)),
            "i" => style.italic = Some(flag_value(start)),
            "strike" => style.strike = Some(flag_value(start)),
            "u" => {
                style.underline = Some(attribute(start, b"val").as_deref() != Some("none"));
            }
            _ => {}
        }
    } else if stack.iter().any(|item| item == "fill") {
        pattern_fill_event(start, name, palette, fill);
    } else if name == "border" {
        style.border = Some(CellBorder::new(start));
    } else if let Some(border) = &mut style.border {
        if name == "color" {
            if let (Some(side), Some(color)) = (stack.last(), palette.color(start)) {
                border.set_color(side, color);
            }
        } else {
            border.set_side(name, start);
        }
    }
}

/// `<b/>` and its like are on unless `val` says otherwise.
fn flag_value(start: &quick_xml::events::BytesStart<'_>) -> bool {
    attribute(start, b"val").is_none_or(|value| value != "0" && value != "false")
}

fn pattern_fill_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    palette: &Palette,
    fill: &mut PatternFill,
) {
    if let Some(gradient) = &mut fill.gradient {
        gradient.read(start, name, palette);
        return;
    }
    match name {
        "gradientFill" => fill.gradient = Some(GradientFill::new(start)),
        "patternFill" => fill.pattern = attribute(start, b"patternType"),
        "fgColor" => fill.foreground = palette.color(start),
        "bgColor" => fill.background = palette.color(start),
        _ => {}
    }
}

/// One character of a number-format section once quotes, escapes and
/// brackets are resolved: a digit placeholder or `/` that the format acts on,
/// or text it prints as written.
#[derive(Clone, Copy, PartialEq)]
enum FormatCharacter {
    Code(char),
    Text(char),
}

/// Formats `value` with a fraction format such as `# ?/?` (`1 1/2`),
/// `# ??/??` (`3 14/99`), `?/?` (`3/2`) or `# ?/8` (`2/8`), or `None` when
/// the section has no fraction. The digits of the denominator cap it, as in
/// Excel, and a written denominator is used as it is.
fn format_fraction(value: f64, section: &str) -> Option<String> {
    let mut characters = Vec::new();
    let mut input = section.chars();
    while let Some(character) = input.next() {
        match character {
            '"' => {
                for quoted in input.by_ref() {
                    if quoted == '"' {
                        break;
                    }
                    characters.push(FormatCharacter::Text(quoted));
                }
            }
            '\\' => characters.extend(input.next().map(FormatCharacter::Text)),
            '_' => {
                input.next();
                characters.push(FormatCharacter::Text(' '));
            }
            '*' => {
                input.next();
            }
            '[' => {
                for inner in input.by_ref() {
                    if inner == ']' {
                        break;
                    }
                }
            }
            '0' | '#' | '?' | '/' | ',' | '1'..='9' => {
                characters.push(FormatCharacter::Code(character));
            }
            _ => characters.push(FormatCharacter::Text(character)),
        }
    }
    let is_placeholder =
        |character: &FormatCharacter| matches!(character, FormatCharacter::Code('0' | '#' | '?'));
    let slash = characters
        .iter()
        .position(|character| *character == FormatCharacter::Code('/'))?;
    let numerator_start = characters[..slash]
        .iter()
        .rposition(|character| !is_placeholder(character))
        .map_or(0, |index| index + 1);
    if numerator_start == slash {
        return None;
    }
    let denominator_end = characters[slash + 1..]
        .iter()
        .position(|character| !matches!(character, FormatCharacter::Code('0'..='9' | '#' | '?')))
        .map_or(characters.len(), |offset| slash + 1 + offset);
    if denominator_end == slash + 1 {
        return None;
    }
    let denominator_code = characters[slash + 1..denominator_end]
        .iter()
        .map(|character| match character {
            FormatCharacter::Code(code) | FormatCharacter::Text(code) => *code,
        })
        .collect::<String>();
    // The whole number: placeholders before the numerator, apart from it by
    // text such as a space.
    let separator_start = characters[..numerator_start]
        .iter()
        .rposition(|character| {
            is_placeholder(character) || *character == FormatCharacter::Code(',')
        })
        .map_or(0, |index| index + 1);
    let integer_start = characters[..separator_start]
        .iter()
        .rposition(|character| {
            !(is_placeholder(character) || *character == FormatCharacter::Code(','))
        })
        .map_or(0, |index| index + 1);
    let has_integer = integer_start < separator_start;
    let text = |range: &[FormatCharacter]| {
        range
            .iter()
            .map(|character| match character {
                FormatCharacter::Code(code) | FormatCharacter::Text(code) => *code,
            })
            .collect::<String>()
    };

    let value = value.abs();
    let (mut whole, part) = if has_integer {
        (value.trunc(), value.fract())
    } else {
        (0.0, value)
    };
    let (mut numerator, denominator) = if let Ok(fixed) = denominator_code.parse::<u64>() {
        let fixed = fixed.max(1);
        ((part * fixed as f64).round() as u64, fixed)
    } else {
        let largest = 10u64.pow(denominator_code.len().min(5) as u32) - 1;
        let mut best = (0u64, 1u64);
        let mut best_error = f64::INFINITY;
        for denominator in 1..=largest {
            let numerator = (part * denominator as f64).round();
            let error = (part - numerator / denominator as f64).abs();
            if error < best_error - 1e-12 {
                best = (numerator as u64, denominator);
                best_error = error;
            }
        }
        best
    };
    if has_integer && numerator >= denominator {
        whole += (numerator / denominator) as f64;
        numerator %= denominator;
    }
    let integer_code = text(&characters[integer_start..separator_start]);
    let integer = if whole == 0.0 && !integer_code.contains('0') {
        String::new()
    } else {
        format_decimal_number(whole, 0, integer_code.contains(','))
    };
    let fraction = if numerator == 0 && has_integer {
        String::new()
    } else {
        format!("{numerator}/{denominator}")
    };
    let separator = if integer.is_empty() || fraction.is_empty() {
        String::new()
    } else {
        text(&characters[separator_start..numerator_start])
    };
    let integer = if integer.is_empty() && fraction.is_empty() {
        "0".to_string()
    } else {
        integer
    };
    Some(format!(
        "{}{integer}{separator}{fraction}{}",
        text(&characters[..integer_start]),
        text(&characters[denominator_end..])
    ))
}

/// Formats `value` like Excel's `0.00E+00`: the mantissa takes the decimals
/// of the pattern before `E`, and the exponent at least as many digits as the
/// zeros after it, with a `+` for a positive exponent when the pattern has
/// `E+`. Rust's `{:E}` wrote `1.23E-4` and `1.23E3`.
fn format_scientific(value: f64, section: &str) -> String {
    let upper = section.to_ascii_uppercase();
    let Some(position) = upper.find("E+").or_else(|| upper.find("E-")) else {
        return format!("{value:E}");
    };
    let decimals = number_format_decimals(&section[..position]);
    let always_sign = upper[position..].starts_with("E+");
    let exponent_digits = section[position + 2..]
        .chars()
        .take_while(|character| matches!(character, '0' | '#' | '?'))
        .count()
        .max(1);
    let formatted = format!("{value:.decimals$e}");
    let Some((mantissa, exponent)) = formatted.split_once('e') else {
        return formatted;
    };
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    let exponent_sign = if exponent < 0 {
        "-"
    } else if always_sign {
        "+"
    } else {
        ""
    };
    format!(
        "{mantissa}E{exponent_sign}{:0width$}",
        exponent.unsigned_abs(),
        width = exponent_digits
    )
}

fn number_format_decimals(format_code: &str) -> usize {
    format_code
        .split('.')
        .nth(1)
        .map_or(0, |fraction| {
            fraction
                .chars()
                .take_while(|character| matches!(character, '0' | '#'))
                .count()
        })
        .min(12)
}

/// The most characters General gives a number, its decimal point included
/// and its minus sign not.
pub(super) const GENERAL_CHARACTERS: usize = 11;

/// `value` as the General format shows it in a column with room for
/// `characters`: decimals are rounded away until it fits, and a number too
/// large or too small for that takes the form `1.23E+15`. `None` when not
/// even that fits.
pub(super) fn general_number(value: f64, characters: usize) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    if magnitude == 0.0 {
        return (characters >= 1).then(|| "0".to_owned());
    }
    let trimmed = |text: String| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    let whole_digits = if magnitude < 1.0 {
        1
    } else {
        magnitude.log10().floor() as usize + 1
    };
    // Below 0.0001 leading zeros would push digits out, unless there are few.
    let exact = trimmed(round_half_up(magnitude, 15));
    if magnitude >= 1e-4 || exact.len() <= characters.min(GENERAL_CHARACTERS) {
        let room = characters.min(GENERAL_CHARACTERS);
        if whole_digits <= room {
            let decimals = room.saturating_sub(whole_digits + 1).min(9);
            let text = trimmed(round_half_up(magnitude, decimals));
            if text.len() <= room && (text != "0" || characters < 6) {
                return Some(format!("{sign}{text}"));
            }
        }
    }
    (0..=5).rev().find_map(|decimals| {
        let text = format!("{magnitude:.decimals$e}");
        let (mantissa, exponent) = text.split_once('e')?;
        let exponent = exponent.parse::<i32>().ok()?;
        let text = format!(
            "{}E{}{:02}",
            trimmed(mantissa.to_owned()),
            if exponent < 0 { '-' } else { '+' },
            exponent.unsigned_abs()
        );
        (text.len() <= characters).then(|| format!("{sign}{text}"))
    })
}

/// What a cell shows of a number that may be too wide for it. Excel does not
/// cut a number, which could read as another one: General drops decimals, and
/// anything else that does not fit is a row of `#`.
fn fit_number(
    text: &str,
    value: f64,
    general: bool,
    font: &FontStyle,
    width: f64,
) -> Option<String> {
    // Narrower than most fonts, so that a number is not taken for too wide
    // on the strength of an estimate.
    let digit = font.size * 0.5;
    let needed = text
        .chars()
        .map(|character| match character {
            '0'..='9' | '#' => digit,
            '.' | ',' | ' ' | ':' | '\'' => font.size * 0.24,
            '-' | '(' | ')' | '/' => font.size * 0.3,
            character => font.size * text_advance_factor(character).min(1.0) * 0.95,
        })
        .sum::<f64>();
    if needed <= width {
        return None;
    }
    let hashes = || "#".repeat(((width / digit).floor() as usize).max(1));
    if !general {
        return Some(hashes());
    }
    let room = (width / digit).floor() as usize;
    let room = room.saturating_sub(usize::from(value < 0.0));
    Some(general_number(value, room).unwrap_or_else(hashes))
}

/// `value`, not negative, with `decimals` places as Excel rounds: on the 15
/// significant digits it keeps, and halves away from zero. 1.005 is 1.01 in
/// `0.00` though the nearest binary number is a little below it.
pub(super) fn round_half_up(value: f64, decimals: usize) -> String {
    let scientific = format!("{value:.14e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return format!("{value:.decimals$}");
    };
    let Ok(exponent) = exponent.parse::<i32>() else {
        return format!("{value:.decimals$}");
    };
    let mut digits = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|digit| digit - b'0')
        .collect::<Vec<_>>();
    // How many of the digits stand before the decimal point.
    let mut point = exponent + 1;
    if point < 1 {
        let zeros = (1 - point) as usize;
        digits.splice(0..0, std::iter::repeat_n(0, zeros));
        point = 1;
    }
    let mut point = point as usize;
    let keep = point + decimals;
    let mut carry = digits.get(keep).is_some_and(|digit| *digit >= 5);
    digits.resize(keep, 0);
    for digit in digits.iter_mut().rev() {
        if !carry {
            break;
        }
        carry = *digit == 9;
        *digit = if carry { 0 } else { *digit + 1 };
    }
    if carry {
        digits.insert(0, 1);
        point += 1;
    }
    let mut text = digits
        .iter()
        .map(|digit| char::from(digit + b'0'))
        .collect::<String>();
    if decimals > 0 {
        text.insert(point, '.');
    }
    text
}

fn format_decimal_number(value: f64, decimals: usize, grouping: bool) -> String {
    let mut formatted = round_half_up(value.abs(), decimals);
    if grouping {
        let split = formatted.find('.').unwrap_or(formatted.len());
        let mut grouped = String::with_capacity(formatted.len() + split / 3);
        for (index, character) in formatted[..split].chars().enumerate() {
            if index > 0 && (split - index).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(character);
        }
        grouped.push_str(&formatted[split..]);
        formatted = grouped;
    }
    if value.is_sign_negative() {
        formatted.insert(0, '-');
    }
    formatted
}

pub(super) fn is_excel_datetime_format(format_code: &str) -> bool {
    let mut probe = String::new();
    let mut quoted = false;
    let mut bracketed = false;
    let mut escaped = false;
    for character in format_code.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            '[' if !quoted => bracketed = true,
            ']' if !quoted => bracketed = false,
            _ if !quoted && !bracketed => probe.push(character.to_ascii_lowercase()),
            _ => {}
        }
    }
    probe
        .chars()
        .any(|character| matches!(character, 'y' | 'd' | 'h' | 's'))
        || probe.contains("aaa")
        || is_month_format(&probe)
        || elapsed_unit(format_code).is_some()
        // A form may keep the month and day in separate cells. Recognize
        // a complete era/year pattern (including ggg with a literal 元年),
        // not individual letters in General,
        // G/標準, scientific notation or literal labels on numeric IDs.
        || matches!(
            probe.split(';').next(),
            Some("ge" | "gee" | "gge" | "ggee" | "ggg" | "ggge" | "gggee")
        )
}

/// `m` and `mm` alone, for a month in a cell of its own.
fn is_month_format(probe: &str) -> bool {
    let section = probe.split(';').next().unwrap_or_default().trim();
    !section.is_empty() && section.len() <= 5 && section.bytes().all(|character| character == b'm')
}

/// The unit that `[h]`, `[mm]` or `[ss]` counts past a day, an hour or a
/// minute.
fn elapsed_unit(format_code: &str) -> Option<char> {
    let lower = format_code.to_ascii_lowercase();
    ['h', 'm', 's'].into_iter().find(|unit| {
        lower.contains(&format!("[{unit}]")) || lower.contains(&format!("[{unit}{unit}]"))
    })
}

fn format_excel_datetime(value: f64, format_code: &str, date_1904: bool) -> String {
    // Guard against extreme values that would overflow the civil date calculation.
    // Excel serial dates outside roughly year 0001 – 9999 are not representable.
    const MIN_SERIAL: f64 = -693_593.0; // ~year 0001
    const MAX_SERIAL: f64 = 2_958_465.0; // ~year 9999
    if !value.is_finite() || !(MIN_SERIAL..=MAX_SERIAL).contains(&value) {
        return format!("{value}");
    }
    // Round to the precision the format shows, as Excel does, before taking
    // the value apart. Flooring 13:05 (0.545138...) gave 13:04, because the
    // serial is stored a hair below the exact minute.
    let fraction_digits = format_code.split_once(".0").map_or(0, |(_, rest)| {
        1 + rest
            .bytes()
            .take_while(|digit| *digit == b'0')
            .count()
            .min(2)
    });
    let ticks_per_second = 10i64.pow(fraction_digits as u32);
    let ticks_per_day = 86_400 * ticks_per_second;
    let ticks = (value * ticks_per_day as f64).round() as i64;
    let serial_day = ticks.div_euclid(ticks_per_day);
    let day_ticks = ticks.rem_euclid(ticks_per_day);
    let total_seconds = day_ticks / ticks_per_second;
    let second_fraction = day_ticks % ticks_per_second;
    let hour = total_seconds.div_euclid(3_600).rem_euclid(24) as u32;
    let minute = total_seconds.div_euclid(60).rem_euclid(60) as u32;
    let second = total_seconds.rem_euclid(60) as u32;
    let (year, month, day, unix_day) = if !date_1904 && serial_day == 60 {
        (1900, 2, 29, -25_508)
    } else {
        let unix_day = if date_1904 {
            serial_day - 24_107
        } else {
            serial_day - 25_569
        };
        let (year, month, day) = civil_from_days(unix_day);
        (year, month, day, unix_day)
    };
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let has_ampm = ["am/pm", "a/p"]
        .iter()
        .any(|name| format_code.to_ascii_lowercase().contains(name));
    // 平成三十年 and 二〇一八年: only the four digits of a year stand alone.
    let numerals = Numerals::of(format_code);
    let number = |value: u32, width: usize| {
        numerals.map_or_else(
            || format!("{value:0width$}"),
            |numerals| {
                if numerals == Numerals::FullWidth {
                    numerals.digits(&format!("{value:0width$}"))
                } else {
                    numerals.number(&value.to_string())
                }
            },
        )
    };
    let mut output = String::new();
    let characters = format_code.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    let mut previous_token = '\0';
    while index < characters.len() {
        let character = characters[index];
        if character == ';' {
            break;
        }
        if character == '"' {
            index += 1;
            while index < characters.len() && characters[index] != '"' {
                output.push(characters[index]);
                index += 1;
            }
            index += usize::from(index < characters.len());
            continue;
        }
        if character == '\\' {
            if let Some(next) = characters.get(index + 1) {
                output.push(*next);
            }
            index += 2;
            continue;
        }
        if matches!(character, '_' | '*') {
            index += 2.min(characters.len() - index);
            continue;
        }
        if character == '[' {
            let end = characters[index..]
                .iter()
                .position(|character| *character == ']')
                .map(|offset| index + offset);
            if let Some(end) = end {
                let content = characters[index + 1..end].iter().collect::<String>();
                let unit = match content.to_ascii_lowercase().as_str() {
                    "h" | "hh" => Some(('h', 3_600)),
                    "m" | "mm" => Some(('m', 60)),
                    "s" | "ss" => Some(('s', 1)),
                    _ => None,
                };
                if let Some((unit, seconds)) = unit {
                    let count = ticks.div_euclid(seconds * ticks_per_second);
                    output.push_str(&format!("{count:0width$}", width = content.len()));
                    previous_token = unit;
                }
                index = end + 1;
                continue;
            }
        }
        let remaining = characters[index..].iter().collect::<String>();
        if remaining.to_ascii_lowercase().starts_with("am/pm") {
            output.push_str(if hour < 12 { "AM" } else { "PM" });
            index += 5;
            continue;
        }
        if remaining.to_ascii_lowercase().starts_with("a/p") {
            output.push(if hour < 12 { 'A' } else { 'P' });
            index += 3;
            continue;
        }
        let lower = character.to_ascii_lowercase();
        if lower == 'a' {
            let count = characters[index..]
                .iter()
                .take_while(|character| character.eq_ignore_ascii_case(&'a'))
                .count();
            if count >= 3 {
                let weekday = (unix_day + 4).rem_euclid(7) as usize;
                output.push(['日', '月', '火', '水', '木', '金', '土'][weekday]);
                if count > 3 {
                    output.push_str("曜日");
                }
                index += count;
                continue;
            }
        }
        if matches!(lower, 'g' | 'e') {
            let mut end = index + 1;
            while end < characters.len() && characters[end].to_ascii_lowercase() == lower {
                end += 1;
            }
            let count = end - index;
            let era = japanese_era(year, month, day);
            match (lower, era) {
                ('g', Some((names, _))) => output.push_str(names[(count - 1).min(2)]),
                ('e', Some((_, era_year))) if count == 1 => {
                    output.push_str(&number(era_year.unsigned_abs(), 1));
                }
                ('e', Some((_, era_year))) => output.push_str(&number(era_year.unsigned_abs(), 2)),
                // Before the Meiji era Excel shows the Western year.
                ('e', None) => output.push_str(&year.to_string()),
                _ => {}
            }
            index = end;
            continue;
        }
        if matches!(lower, 'y' | 'm' | 'd' | 'h' | 's') {
            let mut end = index + 1;
            while end < characters.len() && characters[end].to_ascii_lowercase() == lower {
                end += 1;
            }
            let count = end - index;
            let previous_character = index.checked_sub(1).and_then(|value| characters.get(value));
            let next_character = characters.get(end);
            let minute_token = lower == 'm'
                && (previous_token == 'h'
                    || previous_character == Some(&':')
                    || next_character == Some(&':'));
            match lower {
                'y' => {
                    let digits = if count <= 2 {
                        format!("{:02}", year.rem_euclid(100))
                    } else {
                        format!("{year:04}")
                    };
                    output.push_str(
                        &numerals
                            .map_or_else(|| digits.clone(), |numerals| numerals.digits(&digits)),
                    );
                }
                'm' if minute_token => output.push_str(&number(minute, count.min(2))),
                'm' if count <= 2 => output.push_str(&number(month, count)),
                'm' if count == 5 => {
                    output.push_str(&months[(month - 1) as usize][..1]);
                }
                'm' if count == 3 => output.push_str(months[(month - 1) as usize]),
                'm' => {
                    const FULL: [&str; 12] = [
                        "January",
                        "February",
                        "March",
                        "April",
                        "May",
                        "June",
                        "July",
                        "August",
                        "September",
                        "October",
                        "November",
                        "December",
                    ];
                    output.push_str(FULL[(month - 1) as usize]);
                }
                'd' if count <= 2 => output.push_str(&number(day, count)),
                'd' if count == 3 => {
                    output.push_str(weekdays[(unix_day + 4).rem_euclid(7) as usize]);
                }
                'd' => {
                    const FULL: [&str; 7] = [
                        "Sunday",
                        "Monday",
                        "Tuesday",
                        "Wednesday",
                        "Thursday",
                        "Friday",
                        "Saturday",
                    ];
                    output.push_str(FULL[(unix_day + 4).rem_euclid(7) as usize]);
                }
                'h' => {
                    let display_hour = if has_ampm { (hour + 11) % 12 + 1 } else { hour };
                    output.push_str(&number(display_hour, count.min(2)));
                }
                's' => output.push_str(&number(second, count.min(2))),
                _ => {}
            }
            previous_token = if minute_token { 'm' } else { lower };
            index = end;
            continue;
        }
        if character == '.'
            && characters
                .get(index + 1)
                .is_some_and(|character| *character == '0')
        {
            output.push_str(&format!(".{second_fraction:0fraction_digits$}"));
            index += 1 + fraction_digits;
            continue;
        }
        if character != '@' {
            output.push(character);
        }
        index += 1;
    }
    output
}

/// The first day of an era as year, month and day.
type EraStart = (i32, u32, u32);
/// An era's names as `g`, `gg` and `ggg` show them.
type EraNames = [&'static str; 3];

/// The Japanese era of a date for the `g` and `e` format codes: its names
/// as `g`, `gg` and `ggg` show them (`R`, `令`, `令和`) and the year within
/// it. Dates before the Meiji era have none.
fn japanese_era(year: i32, month: u32, day: u32) -> Option<(EraNames, i32)> {
    const ERAS: [(EraStart, EraNames); 5] = [
        ((2019, 5, 1), ["R", "令", "令和"]),
        ((1989, 1, 8), ["H", "平", "平成"]),
        ((1926, 12, 25), ["S", "昭", "昭和"]),
        ((1912, 7, 30), ["T", "大", "大正"]),
        ((1868, 9, 8), ["M", "明", "明治"]),
    ];
    ERAS.iter()
        .find(|(start, _)| (year, month, day) >= *start)
        .map(|((start_year, _, _), names)| (*names, year - start_year + 1))
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    let days = days_since_unix_epoch + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

#[allow(clippy::too_many_arguments)]
fn style_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    font: &mut Option<FontStyle>,
    fill: &mut Option<PatternFill>,
    border: &mut Option<CellBorder>,
    border_side: &mut Option<String>,
    cell_style: &mut Option<CellStyle>,
    styles: &mut Styles,
) {
    let in_fonts = stack.iter().any(|item| item == "fonts");
    let in_fills = stack.iter().any(|item| item == "fills");
    let in_borders = stack.iter().any(|item| item == "borders");
    let in_cell_xfs = stack.iter().any(|item| item == "cellXfs");
    match name {
        "font" if in_fonts => *font = Some(FontStyle::default()),
        "name" if in_fonts => {
            if let (Some(font), Some(value)) = (font.as_mut(), attribute(start, b"val")) {
                font.family = with_fallback(&value);
            }
        }
        "charset" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.charset = parse_i64(attribute(start, b"val"), 1);
            }
        }
        "sz" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.size = parse_f64(attribute(start, b"val"), 11.0);
            }
        }
        "b" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.bold = flag_value(start);
            }
        }
        "i" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.italic = flag_value(start);
            }
        }
        // `<u/>` is a single line; every value but `none` underlines.
        "u" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.underline = attribute(start, b"val").as_deref() != Some("none");
            }
        }
        "vertAlign" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.raised = raised_by(start);
            }
        }
        "strike" if in_fonts => {
            if let Some(font) = font.as_mut() {
                font.strike = flag_value(start);
            }
        }
        "color" if in_fonts => {
            if let Some(font) = font.as_mut()
                && let Some(color) = styles.palette.color(start)
            {
                font.color = color;
            }
        }
        "fill" if in_fills => *fill = Some(PatternFill::default()),
        "patternFill" | "fgColor" | "bgColor" | "gradientFill" | "stop" | "color" if in_fills => {
            if let Some(fill) = fill.as_mut() {
                pattern_fill_event(start, name, &styles.palette, fill);
            }
        }
        "border" if in_borders => *border = Some(CellBorder::new(start)),
        "left" | "right" | "start" | "end" | "top" | "bottom" | "diagonal" if in_borders => {
            *border_side = Some(name.to_owned());
            if let Some(border) = border {
                border.set_side(name, start);
            }
        }
        "color" if in_borders => {
            if let (Some(border), Some(side), Some(color)) =
                (border, border_side.as_deref(), styles.palette.color(start))
            {
                border.set_color(side, color);
            }
        }
        "numFmt" => {
            let id = parse_i64(attribute(start, b"numFmtId"), -1);
            if id >= 0
                && let Some(code) = attribute(start, b"formatCode")
            {
                styles.custom_number_formats.insert(id as u32, code);
            }
        }
        "xf" if in_cell_xfs => {
            *cell_style = Some(CellStyle {
                font_id: parse_i64(attribute(start, b"fontId"), 0).max(0) as usize,
                fill_id: parse_i64(attribute(start, b"fillId"), 0).max(0) as usize,
                border_id: parse_i64(attribute(start, b"borderId"), 0).max(0) as usize,
                number_format_id: parse_i64(attribute(start, b"numFmtId"), 0).max(0) as u32,
                ..CellStyle::default()
            });
        }
        "alignment" if in_cell_xfs => {
            if let Some(style) = cell_style.as_mut() {
                let horizontal = attribute(start, b"horizontal");
                style.horizontal_set = horizontal
                    .as_deref()
                    .is_some_and(|value| value != "general");
                style.center_continuous = horizontal.as_deref() == Some("centerContinuous");
                style.horizontal = match horizontal.as_deref() {
                    Some("center" | "centerContinuous") => TextAnchor::Middle,
                    Some("right") => TextAnchor::End,
                    _ => TextAnchor::Start,
                };
                style.wrap_text = attribute(start, b"wrapText")
                    .is_some_and(|value| value == "1" || value == "true");
                style.rotation = match parse_i64(attribute(start, b"textRotation"), 0) {
                    value @ 0..=180 => value as u16,
                    255 => STACKED_TEXT,
                    _ => 0,
                };
                style.vertical = match attribute(start, b"vertical").as_deref() {
                    Some("top" | "justify") => VerticalAlignment::Top,
                    Some("center" | "distributed") => VerticalAlignment::Center,
                    _ => VerticalAlignment::Bottom,
                };
                style.indent = parse_i64(attribute(start, b"indent"), 0).clamp(0, 250) as u32;
                style.shrink_to_fit = attribute(start, b"shrinkToFit")
                    .is_some_and(|value| value == "1" || value == "true");
            }
        }
        _ => {}
    }
}

/// `<c t>`: one of a few names, so that a cell need not keep its own copy.
/// A name that is not known is read as a number, like an absent one, but has
/// no numeric value.
fn cell_data_type(start: &BytesStart<'_>) -> &'static str {
    let Some(name) = attribute(start, b"t") else {
        return "";
    };
    ["", "n", "s", "str", "b", "e", "inlineStr", "d"]
        .into_iter()
        .find(|known| *known == name)
        .unwrap_or("?")
}

#[derive(Clone, Debug, Default)]
struct Cell {
    row: usize,
    column: usize,
    style_id: usize,
    /// `vm`: the 1-based value-metadata index, set on Excel 365 rich values
    /// such as pictures placed in a cell.
    value_metadata: usize,
    /// The text shown. Cells that use one shared string share its text.
    value: Arc<str>,
    raw_value: Arc<str>,
    // An empty <v/> in a string formula is a stored result, unlike an
    // absent <v> or an empty numeric placeholder written by generators.
    cached_empty_string: bool,
    data_type: &'static str,
    formula: String,
}

#[derive(Clone, Debug)]
struct ConditionalRule {
    ranges: Vec<MergeRange>,
    priority: usize,
    stop_if_true: bool,
    kind: ConditionalRuleKind,
}

#[derive(Clone, Debug)]
enum ConditionalRuleKind {
    CellIs {
        operator: String,
        formulas: Vec<String>,
        differential_style_id: Option<usize>,
    },
    ColorScale {
        thresholds: Vec<ConditionalThreshold>,
        colors: Vec<String>,
    },
    DataBar {
        thresholds: Vec<ConditionalThreshold>,
        color: String,
        minimum_length: f64,
        maximum_length: f64,
        look: DataBarLook,
    },
    ContainsBlanks {
        invert: bool,
        differential_style_id: Option<usize>,
    },
    ContainsText {
        text: String,
        invert: bool,
        differential_style_id: Option<usize>,
    },
    Expression {
        formula: String,
        differential_style_id: Option<usize>,
    },
    /// `duplicateValues`, or `uniqueValues` for the ones that occur once.
    Duplicates {
        unique: bool,
        differential_style_id: Option<usize>,
    },
    /// `top10`: the `rank` largest or smallest numbers, or that percentage.
    Top {
        rank: usize,
        percent: bool,
        bottom: bool,
        differential_style_id: Option<usize>,
    },
    /// `aboveAverage`, optionally by a number of standard deviations.
    Average {
        above: bool,
        equal: bool,
        deviations: f64,
        differential_style_id: Option<usize>,
    },
    /// `<iconSet>`: one icon per band between the thresholds.
    IconSet {
        set: String,
        thresholds: Vec<ConditionalThreshold>,
        show_value: bool,
        reverse: bool,
    },
    Unsupported(String),
}

/// How a data bar is drawn. A rule with only the Excel 2007 `<dataBar>`
/// draws gradient bars from the left edge, the shortest one at the
/// minimum length, negative values included; Excel 2010's `x14:dataBar`,
/// found through the rule's `x14:id`, can draw solid bars and put an axis
/// at zero with negative bars running left of it.
#[derive(Clone, Debug, PartialEq)]
struct DataBarLook {
    gradient: bool,
    axis: bool,
    negative_color: Option<String>,
    axis_color: String,
}

impl Default for DataBarLook {
    fn default() -> Self {
        Self {
            gradient: true,
            axis: false,
            negative_color: None,
            axis_color: "#000000".into(),
        }
    }
}

/// `x14:dataBar`, keyed by the `id` of its `x14:cfRule`.
#[derive(Clone, Debug)]
struct ExtendedDataBar {
    minimum_length: f64,
    maximum_length: f64,
    look: DataBarLook,
}

/// A data bar in one cell: where it starts and ends as shares of the
/// cell's width, its colour, and the axis position if one is drawn.
#[derive(Clone, Debug, PartialEq)]
struct AppliedDataBar {
    start: f64,
    end: f64,
    color: String,
    gradient: bool,
    axis: Option<(f64, String)>,
}

#[derive(Clone, Debug)]
struct ConditionalThreshold {
    kind: String,
    value: Option<f64>,
    /// `gte`: a value equal to the threshold belongs to the band above it.
    /// Excel's default.
    greater_or_equal: bool,
}

#[derive(Clone, Debug, Default)]
struct AppliedConditionalStyle {
    border: Option<CellBorder>,
    fill: Option<String>,
    font_color: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    data_bar: Option<AppliedDataBar>,
    /// An icon-set icon: the set and the band, 0 being the lowest.
    icon: Option<(String, usize)>,
    hide_value: bool,
}

#[derive(Clone, Copy, Debug)]
struct MergeRange {
    start_row: usize,
    start_column: usize,
    end_row: usize,
    end_column: usize,
}

// A workbook can declare multiple window views. Flag any RTL request once
// per sheet, independently of grid lines and per-cell reading order.
fn apply_sheet_view(start: &quick_xml::events::BytesStart<'_>, sheet: &mut Sheet) {
    const RTL_WARNING: &str = "XLSX sheetView rightToLeft is unsupported: columns and drawings are laid out left-to-right even on sheets with a right-to-left view";
    if attribute(start, b"rightToLeft").is_some_and(|value| value == "1" || value == "true")
        && !sheet.warnings.iter().any(|warning| warning == RTL_WARNING)
    {
        sheet.warnings.push(RTL_WARNING.into());
    }
    if sheet.show_grid_lines {
        sheet.show_grid_lines = !attribute(start, b"showGridLines")
            .is_some_and(|value| value == "0" || value == "false");
    }
}

#[derive(Clone, Debug)]
struct Sheet {
    name: String,
    cells: BTreeMap<(usize, usize), Cell>,
    column_widths: HashMap<usize, f64>,
    hidden_columns: HashSet<usize>,
    row_heights: HashMap<usize, f64>,
    hidden_rows: HashSet<usize>,
    /// The width in pixels of a digit in the workbook's normal font, the
    /// unit column widths are written in.
    digit_width: f64,
    /// `<sheetFormatPr>`: columns and rows that name no size of their own.
    default_column_width: f64,
    default_row_height: f64,
    /// Column widths as the file has them, in digits of the normal font.
    column_digits: HashMap<usize, f64>,
    /// The styles of whole columns and rows, which the cells that the file
    /// leaves out have, and the cells it names without a style.
    column_styles: BTreeMap<usize, usize>,
    row_styles: BTreeMap<usize, usize>,
    plain_cells: HashSet<(usize, usize)>,
    default_column_digits: Option<f64>,
    /// Whether the row heights are those Excel prints, not those of the file.
    has_printed_rows: bool,
    /// Whether Excel itself wrote the row heights: 2010 and later mark the
    /// sheet's default with the descent of its font (`x14ac:dyDescent`).
    heights_are_stored: bool,
    /// Excel 2010 sparklines, with their values once they are read.
    sparklines: Vec<SparklineGroup>,
    merges: Vec<MergeRange>,
    max_row: usize,
    max_column: usize,
    warnings: Vec<String>,
    conditional_rules: Vec<ConditionalRule>,
    /// The tables that have a style.
    tables: Vec<Table>,
    print_areas: Vec<MergeRange>,
    print_titles: PrintTitles,
    row_breaks: Vec<usize>,
    column_breaks: Vec<usize>,
    print_setup: PrintSetup,
    /// `<sheetView showGridLines="0">` turns the sheet's gridlines off.
    show_grid_lines: bool,
    /// `<picture r:id>`: the sheet background, tiled behind the cells.
    background_relationship: String,
    background: Option<LoadedPicture>,
    /// Pictures placed in cells, by (row, column), with their alt text.
    cell_pictures: HashMap<(usize, usize), (LoadedPicture, String)>,
    header_footer: HeaderFooter,
    header_pictures: HashMap<String, HeaderPicture>,
    file_name: Option<String>,
    /// Cells whose text has runs in more than one font, by (row, column).
    rich_text: CellRuns,
}

struct SheetGrid {
    column_positions: Vec<f64>,
    row_positions: Vec<f64>,
}

#[derive(Clone, Debug)]
struct PrintSetup {
    over_then_down: bool,
    enabled: bool,
    paper_width: f64,
    paper_height: f64,
    margin_left: f64,
    margin_right: f64,
    margin_top: f64,
    margin_bottom: f64,
    /// Distance from the paper edge to the header and to the footer.
    margin_header: f64,
    margin_footer: f64,
    /// `firstPageNumber` when `useFirstPageNumber` is set.
    first_page_number: Option<i64>,
    /// `<pageSetUpPr fitToPage>`: `Some(false)` when the file turns fitting
    /// off, `None` when it does not say.
    fit_to_page: Option<bool>,
    /// `fitToWidth` / `fitToHeight`, when the file gives them. Excel's
    /// default for both is one page; zero means "as many as needed".
    fit_to_width: Option<usize>,
    fit_to_height: Option<usize>,
    scale: f64,
    center_horizontal: bool,
    center_vertical: bool,
    /// Whether Excel prints the gridlines.
    grid_lines: bool,
    /// `cellComments="atEnd"`: the sheet's comments are listed on pages of
    /// their own after it.
    comments_at_end: bool,
}

impl Default for PrintSetup {
    fn default() -> Self {
        Self {
            enabled: false,
            over_then_down: false,
            paper_width: 612.0,
            paper_height: 792.0,
            margin_left: 0.7 * 72.0,
            margin_right: 0.7 * 72.0,
            margin_top: 0.75 * 72.0,
            margin_bottom: 0.75 * 72.0,
            margin_header: 0.3 * 72.0,
            margin_footer: 0.3 * 72.0,
            first_page_number: None,
            fit_to_page: None,
            fit_to_width: None,
            fit_to_height: None,
            scale: 1.0,
            center_horizontal: false,
            center_vertical: false,
            grid_lines: false,
            comments_at_end: false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_sheet(
    xml: &[u8],
    name: &str,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    relationships: &Relationships,
    sheet_part: &str,
    print_areas: Vec<MergeRange>,
    print_titles: PrintTitles,
    max_events: usize,
) -> Result<Sheet> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut sheet = Sheet {
        name: name.into(),
        cells: BTreeMap::new(),
        column_widths: HashMap::new(),
        hidden_columns: HashSet::new(),
        row_heights: HashMap::new(),
        hidden_rows: HashSet::new(),
        digit_width: styles.digit_width(),
        default_column_width: default_column_points(styles.digit_width()),
        default_row_height: DEFAULT_ROW_POINTS,
        column_digits: HashMap::new(),
        column_styles: BTreeMap::new(),
        row_styles: BTreeMap::new(),
        plain_cells: HashSet::new(),
        default_column_digits: None,
        has_printed_rows: false,
        heights_are_stored: false,
        sparklines: Vec::new(),
        merges: Vec::new(),
        max_row: 1,
        max_column: 1,
        warnings: Vec::new(),
        conditional_rules: Vec::new(),
        tables: Vec::new(),
        print_areas,
        print_titles,
        row_breaks: Vec::new(),
        column_breaks: Vec::new(),
        print_setup: PrintSetup::default(),
        show_grid_lines: true,
        background_relationship: String::new(),
        background: None,
        cell_pictures: HashMap::new(),
        header_footer: HeaderFooter::default(),
        header_pictures: HashMap::new(),
        file_name: None,
        rich_text: HashMap::new(),
    };
    let mut cursor = CellCursor::default();
    let mut current_cell = None::<Cell>;
    let mut capture = None::<String>;
    let mut in_phonetic = false;
    let mut text = String::new();
    let mut inline_text = String::new();
    let mut cut_cells = 0usize;
    let mut long_texts = HashSet::<Arc<str>>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "worksheet {name} exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => match local_name(start.name().as_ref()) {
                b"c" => {
                    current_cell = cursor.cell(&start).map(|(row, column)| Cell {
                        row,
                        column,
                        style_id: parse_i64(attribute(&start, b"s"), 0).max(0) as usize,
                        value_metadata: parse_i64(attribute(&start, b"vm"), 0).max(0) as usize,
                        data_type: cell_data_type(&start),
                        ..Cell::default()
                    });
                    inline_text.clear();
                }
                b"rPh" if current_cell.is_some() => in_phonetic = true,
                b"v" | b"t" | b"f" if current_cell.is_some() && !in_phonetic => {
                    capture = Some(
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned(),
                    );
                    text.clear();
                }
                b"row" => {
                    let row = cursor.start_row(&start);
                    apply_row(&start, row, &mut sheet)
                }
                b"col" => apply_column(&start, &mut sheet),
                b"sheetFormatPr" => apply_sheet_format(&start, &mut sheet),
                b"sheetView" => apply_sheet_view(&start, &mut sheet),
                _ => {}
            },
            Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"v" => {
                    if let Some(cell) = current_cell.as_mut() {
                        cell.cached_empty_string = cell.data_type == "str";
                    }
                }
                b"row" => {
                    let row = cursor.start_row(&start);
                    apply_row(&start, row, &mut sheet)
                }
                b"col" => apply_column(&start, &mut sheet),
                b"sheetFormatPr" => apply_sheet_format(&start, &mut sheet),
                b"sheetView" => apply_sheet_view(&start, &mut sheet),
                b"picture" => {
                    sheet.background_relationship = attribute(&start, b"id").unwrap_or_default();
                }
                // `<c r="B4" s="3"/>`: an empty cell that still carries a
                // fill or borders. An unstyled one draws nothing.
                b"c" => {
                    let position = cursor.cell(&start);
                    let style_id = parse_i64(attribute(&start, b"s"), 0).max(0) as usize;
                    if style_id == 0
                        && let Some((row, column)) = position
                        && (sheet.column_styles.contains_key(&column)
                            || sheet.row_styles.contains_key(&row))
                    {
                        sheet.plain_cells.insert((row, column));
                    }
                    if style_id > 0
                        && let Some((row, column)) = position
                    {
                        sheet.max_row = sheet.max_row.max(row);
                        sheet.max_column = sheet.max_column.max(column);
                        sheet.cells.insert(
                            (row, column),
                            Cell {
                                row,
                                column,
                                style_id,
                                ..Cell::default()
                            },
                        );
                    }
                }
                b"mergeCell" => {
                    if let Some(range) =
                        attribute(&start, b"ref").and_then(|value| parse_merge_range(&value))
                    {
                        sheet.max_row = sheet.max_row.max(range.end_row);
                        sheet.max_column = sheet.max_column.max(range.end_column);
                        sheet.merges.push(range);
                    }
                }
                _ => {}
            },
            Event::Text(value) if capture.is_some() => {
                text.push_str(&decode_xlsx_text(&value, &format!("cell text in {name}"))?)
            }
            Event::GeneralRef(reference) if capture.is_some() => text.push_str(
                &decode_xlsx_reference(&reference, &format!("cell text in {name}"))?,
            ),
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"v" => {
                    if let Some(cell) = current_cell.as_mut() {
                        cell.cached_empty_string = cell.data_type == "str" && text.is_empty();
                        cell.value = resolve_cell_value(
                            &text,
                            cell.data_type,
                            cell.style_id,
                            shared_strings,
                            styles,
                        );
                        if matches!(cell.data_type, "" | "n" | "b") {
                            // Under the general format both are the same.
                            cell.raw_value = if *cell.value == *text {
                                Arc::clone(&cell.value)
                            } else {
                                text.as_str().into()
                            };
                        }
                        text.clear();
                    }
                    capture = None;
                }
                b"f" => {
                    if let Some(cell) = current_cell.as_mut() {
                        cell.formula = std::mem::take(&mut text);
                    }
                    capture = None;
                }
                b"rPh" => in_phonetic = false,
                b"t" if !in_phonetic => {
                    if inline_text.is_empty() {
                        std::mem::swap(&mut inline_text, &mut text);
                    } else {
                        inline_text.push_str(&text);
                        text.clear();
                    }
                    capture = None;
                }
                b"c" => {
                    if let Some(mut cell) = current_cell.take() {
                        if cell.value.is_empty() && !inline_text.is_empty() {
                            let text = Arc::from(shown_text(&std::mem::take(&mut inline_text)));
                            cell.value =
                                styles.format_shared_text(&text, styles.cell_style(cell.style_id));
                        }
                        if let Some(short) = cut_cell_text(&cell.value).map(Arc::from) {
                            cell.value = short;
                            cut_cells += 1;
                        }
                        if cell.value.len() > LONG_CELL_TEXT_BYTES {
                            if let Some(same) = long_texts.get(&cell.value) {
                                cell.value = Arc::clone(same);
                            } else {
                                long_texts.insert(Arc::clone(&cell.value));
                            }
                        }
                        sheet.max_row = sheet.max_row.max(cell.row);
                        sheet.max_column = sheet.max_column.max(cell.column);
                        sheet.cells.insert((cell.row, cell.column), cell);
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if cut_cells > 0 {
        sheet.warnings.push(format!(
            "the text of {cut_cells} cell(s) in {name} was cut to the {MAX_CELL_CHARACTERS} characters a cell can hold"
        ));
    }
    sheet.conditional_rules =
        parse_conditional_rules(xml, &styles.palette, max_events, &mut sheet.warnings)?;
    (sheet.row_breaks, sheet.column_breaks) = parse_manual_page_breaks(xml, max_events)?;
    sheet.print_setup = parse_print_setup(xml, max_events)?;
    sheet.header_footer = parse_header_footer(xml, max_events)?;
    let _ = (relationships, sheet_part);
    if sheet.cells.len() > MAX_POPULATED_CELLS {
        return Err(Error::LimitExceeded(format!(
            "worksheet {name} contains {} populated cells; maximum is {MAX_POPULATED_CELLS}",
            sheet.cells.len()
        )));
    }
    Ok(sheet)
}

#[allow(clippy::too_many_arguments)]
fn build_formula_context(
    current_sheet: &str,
    sheet: &Sheet,
    workbook: &WorkbookInfo,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    max_events: usize,
) -> Result<FormulaContext> {
    let mut targets = workbook
        .defined_names
        .values()
        .filter(|target| target.sheet != current_sheet)
        .cloned()
        .collect::<HashSet<_>>();
    for cell in sheet.cells.values().filter(|cell| !cell.formula.is_empty()) {
        targets.extend(
            external_formula_targets(&cell.formula)
                .into_iter()
                .filter(|target| target.sheet != current_sheet),
        );
    }
    let mut by_sheet = HashMap::<String, HashSet<(usize, usize)>>::new();
    for target in &targets {
        by_sheet
            .entry(target.sheet.clone())
            .or_default()
            .insert((target.row, target.column));
    }
    let mut external_values = HashMap::new();
    for (sheet_name, positions) in by_sheet {
        let Some((_, relationship_id)) =
            workbook.sheets.iter().find(|(name, _)| name == &sheet_name)
        else {
            continue;
        };
        let Some(sheet_part) = workbook_relationships.target(relationship_id, workbook_part) else {
            continue;
        };
        let xml = package.read(&sheet_part)?;
        let mut values =
            read_selected_sheet_values(&xml, &positions, shared_strings, styles, max_events)?;
        for (row, column) in positions {
            external_values.insert(
                CellTarget {
                    sheet: sheet_name.clone(),
                    row,
                    column,
                },
                values
                    .remove(&(row, column))
                    .unwrap_or(FormulaScalar::Blank),
            );
        }
    }
    Ok(FormulaContext {
        sheet_name: current_sheet.into(),
        defined_names: workbook.defined_names.clone(),
        external_values,
        date_1904: workbook.date_1904,
    })
}

fn external_formula_targets(formula: &str) -> Vec<CellTarget> {
    let mut output = Vec::new();
    for (bang, _) in formula.match_indices('!') {
        let before = formula[..bang].trim_end();
        let sheet = if let Some(quoted) = before.strip_suffix('\'') {
            quoted
                .rfind('\'')
                .map(|start| quoted[start + 1..].replace("''", "'"))
        } else {
            before
                .rsplit(|character: char| {
                    character.is_whitespace()
                        || matches!(character, '(' | ')' | ',' | '+' | '-' | '*' | '/' | '=')
                })
                .next()
                .map(str::to_owned)
        };
        let Some(sheet) = sheet.filter(|sheet| !sheet.is_empty()) else {
            continue;
        };
        let reference = formula[bang + 1..]
            .chars()
            .take_while(|character| character.is_ascii_alphanumeric() || *character == '$')
            .collect::<String>();
        if let Some((row, column)) = parse_cell_reference(&reference) {
            output.push(CellTarget { sheet, row, column });
        }
    }
    output
}

fn read_selected_sheet_values(
    xml: &[u8],
    positions: &HashSet<(usize, usize)>,
    shared_strings: &[Arc<str>],
    styles: &Styles,
    max_events: usize,
) -> Result<HashMap<(usize, usize), FormulaScalar>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut cursor = CellCursor::default();
    let mut current = None::<((usize, usize), String, usize)>;
    let mut capture = false;
    let mut in_phonetic = false;
    let mut text = String::new();
    let mut inline_text = String::new();
    let mut output = HashMap::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX selected-cell event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if local_name(start.name().as_ref()) == b"row" => {
                cursor.start_row(&start);
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"row" => {
                cursor.start_row(&start);
            }
            Event::Empty(start) if local_name(start.name().as_ref()) == b"c" => {
                cursor.cell(&start);
            }
            Event::Start(start) if local_name(start.name().as_ref()) == b"c" => {
                let position = cursor.cell(&start);
                current = position
                    .filter(|position| positions.contains(position))
                    .map(|position| {
                        (
                            position,
                            attribute(&start, b"t").unwrap_or_default(),
                            parse_i64(attribute(&start, b"s"), 0).max(0) as usize,
                        )
                    });
                inline_text.clear();
            }
            Event::Start(start)
                if current.is_some() && local_name(start.name().as_ref()) == b"rPh" =>
            {
                in_phonetic = true;
            }
            Event::Start(start)
                if current.is_some()
                    && !in_phonetic
                    && matches!(local_name(start.name().as_ref()), b"v" | b"t") =>
            {
                capture = true;
                text.clear();
            }
            Event::Text(value) if capture => {
                text.push_str(&decode_xlsx_text(&value, "selected cell")?);
            }
            Event::GeneralRef(reference) if capture => {
                text.push_str(&decode_xlsx_reference(&reference, "selected cell")?);
            }
            Event::End(end) if current.is_some() => match local_name(end.name().as_ref()) {
                b"v" => {
                    if let Some((position, data_type, style_id)) = current.as_ref() {
                        let value =
                            resolve_cell_value(&text, data_type, *style_id, shared_strings, styles);
                        output.insert(*position, scalar_from_cell_text(&text, value, data_type));
                    }
                    capture = false;
                }
                b"rPh" => in_phonetic = false,
                b"t" if !in_phonetic => {
                    inline_text.push_str(&text);
                    capture = false;
                }
                b"c" => {
                    if let Some((position, _, _)) = current.take()
                        && !inline_text.is_empty()
                    {
                        output.insert(
                            position,
                            FormulaScalar::Text(
                                cut_cell_text(&inline_text).unwrap_or(&inline_text).into(),
                            ),
                        );
                    }
                }
                _ => {}
            },
            Event::End(end) if local_name(end.name().as_ref()) == b"c" => current = None,
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(output)
}

fn scalar_from_cell_text(raw: &str, value: Arc<str>, data_type: &str) -> FormulaScalar {
    if matches!(data_type, "" | "n" | "b")
        && let Ok(number) = raw.parse::<f64>()
    {
        FormulaScalar::Number(number)
    } else if data_type == "e" && !value.is_empty() {
        FormulaScalar::Error(value)
    } else if value.is_empty() {
        FormulaScalar::Blank
    } else {
        FormulaScalar::Text(value)
    }
}

#[derive(Default)]
struct FormulaContext {
    sheet_name: String,
    defined_names: HashMap<String, CellTarget>,
    external_values: HashMap<CellTarget, FormulaScalar>,
    date_1904: bool,
}

impl FormulaContext {
    /// Days from 1 January 1970 to a date's serial number.
    fn unix_day(&self, serial: f64) -> f64 {
        serial - if self.date_1904 { 24_107.0 } else { 25_569.0 }
    }
}

/// The results of the formulas evaluated so far.
#[derive(Default)]
struct FormulaMemo {
    values: HashMap<(usize, usize), FormulaScalar>,
    /// The text that formulas built, as opposed to read from cells.
    built_text: usize,
}

impl FormulaMemo {
    fn insert(&mut self, position: (usize, usize), value: FormulaScalar) {
        self.values.insert(position, value);
    }
}

fn evaluate_missing_formulas(sheet: &mut Sheet, styles: &Styles, context: &FormulaContext) {
    let positions = sheet
        .cells
        .iter()
        .filter(|(_, cell)| {
            !cell.formula.is_empty()
                && !cell.cached_empty_string
                && cell.raw_value.is_empty()
                && cell.value.is_empty()
        })
        .map(|(position, _)| *position)
        .collect::<Vec<_>>();
    let mut memo = FormulaMemo::default();
    let mut failed = Vec::new();
    for position in positions {
        let mut visiting = HashSet::new();
        let mut operations = 0usize;
        if let Some(value) = evaluate_formula_position(
            position,
            &sheet.cells,
            context,
            &mut memo,
            &mut visiting,
            &mut operations,
            0,
        ) {
            if let Some(cell) = sheet.cells.get_mut(&position) {
                match value {
                    FormulaScalar::Number(value) => {
                        cell.raw_value = value.to_string().into();
                        cell.value = styles
                            .format_value(&cell.raw_value, styles.cell_style(cell.style_id))
                            .into();
                    }
                    FormulaScalar::Text(value) => cell.value = value,
                    FormulaScalar::Error(value) => {
                        cell.data_type = "e";
                        cell.value = value;
                    }
                    FormulaScalar::Blank => {}
                }
            }
        } else {
            failed.push(cell_reference(position.0, position.1));
        }
    }
    if !failed.is_empty() {
        let sample = failed
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        sheet.warnings.push(format!(
            "XLSX formulas without cached values could not be evaluated in {sample}{}",
            if failed.len() > 8 { ", …" } else { "" }
        ));
    }
}

fn evaluate_formula_position(
    position: (usize, usize),
    cells: &BTreeMap<(usize, usize), Cell>,
    context: &FormulaContext,
    memo: &mut FormulaMemo,
    visiting: &mut HashSet<(usize, usize)>,
    operations: &mut usize,
    depth: usize,
) -> Option<FormulaScalar> {
    if depth > 64 || *operations > 100_000 {
        return None;
    }
    if let Some(value) = memo.values.get(&position) {
        return Some(value.clone());
    }
    let cell = cells.get(&position)?;
    // Also respect the cache when an uncached formula references this cell.
    if cell.cached_empty_string {
        return Some(FormulaScalar::Blank);
    }
    if let Ok(value) = cell.raw_value.parse::<f64>() {
        let value = FormulaScalar::Number(value);
        memo.insert(position, value.clone());
        return Some(value);
    }
    if cell.formula.is_empty() || cell.formula.len() > 1024 * 1024 || !visiting.insert(position) {
        return None;
    }
    let (parsed, complete) = {
        let mut parser = FormulaParser {
            source: cell.formula.trim().trim_start_matches('=').as_bytes(),
            position: 0,
            cells,
            context,
            memo,
            visiting,
            operations,
            depth,
            origin: position,
            shift: (0, 0),
            relative: false,
        };
        let parsed = parser.parse_comparison().and_then(|value| value.scalar());
        parser.skip_spaces();
        let complete = parsed.as_ref().is_some_and(|value| {
            parser.position == parser.source.len()
                && !matches!(value, FormulaScalar::Number(value) if !value.is_finite())
        });
        (parsed, complete)
    };
    visiting.remove(&position);
    complete.then(|| {
        let value = parsed.expect("checked above");
        memo.insert(position, value.clone());
        value
    })
}

/// Works out conditional-format formulas over a sheet, sharing the results of
/// the cells they refer to.
struct ConditionalEvaluator<'a> {
    cells: &'a BTreeMap<(usize, usize), Cell>,
    context: &'a FormulaContext,
    memo: FormulaMemo,
    /// Steps left for the whole sheet: a rule over many cells may read a long
    /// range for each.
    budget: usize,
}

impl ConditionalEvaluator<'_> {
    /// The value of `formula`, written for `anchor`, at `position`, and
    /// whether it could differ at another position.
    fn value(
        &mut self,
        formula: &str,
        anchor: (usize, usize),
        position: (usize, usize),
    ) -> Option<(FormulaValue, bool)> {
        if formula.len() > 1024 * 1024 || self.budget == 0 {
            return None;
        }
        let mut visiting = HashSet::new();
        let mut operations = 0usize;
        let mut parser = FormulaParser {
            source: formula.trim().trim_start_matches('=').as_bytes(),
            position: 0,
            cells: self.cells,
            context: self.context,
            memo: &mut self.memo,
            visiting: &mut visiting,
            operations: &mut operations,
            depth: 0,
            origin: position,
            shift: (
                position.0 as isize - anchor.0 as isize,
                position.1 as isize - anchor.1 as isize,
            ),
            relative: false,
        };
        let value = parser.parse_comparison();
        parser.skip_spaces();
        let complete = parser.position == parser.source.len();
        let relative = parser.relative;
        self.budget = self.budget.saturating_sub(operations + 1);
        value.filter(|_| complete).map(|value| (value, relative))
    }
}

fn formula_value_is_true(value: &FormulaValue) -> bool {
    match value {
        FormulaValue::Error(_) | FormulaValue::Blank => false,
        FormulaValue::Number(value) => value.is_finite() && *value != 0.0,
        FormulaValue::Text(value) | FormulaValue::CellText(value) => !value.is_empty(),
        FormulaValue::Range { values, .. } => values.iter().any(|value| match value {
            FormulaScalar::Number(value) => value.is_finite() && *value != 0.0,
            FormulaScalar::Text(value) => !value.is_empty(),
            FormulaScalar::Error(_) | FormulaScalar::Blank => false,
        }),
    }
}

/// The cells a rule applies to, or `None` for a rule that is tested while
/// drawing or could not be worked out.
type ConditionalMatches = Vec<Option<HashSet<(usize, usize)>>>;

/// Positions of a conditional-format range tested when they hold no cell.
const MAX_CONDITIONAL_POSITIONS: usize = 200_000;
const MAX_CONDITIONAL_OPERATIONS: usize = 20_000_000;

/// Finds the cells each formula-like rule applies to. An empty position a
/// rule colours gets a cell of its own, since only cells are drawn. A rule
/// that cannot be worked out is named in the sheet's warnings.
fn resolve_conditional_matches(sheet: &mut Sheet, context: &FormulaContext) -> ConditionalMatches {
    let mut output = ConditionalMatches::with_capacity(sheet.conditional_rules.len());
    let mut failed = Vec::<String>::new();
    let mut evaluator = ConditionalEvaluator {
        cells: &sheet.cells,
        context,
        memo: FormulaMemo::default(),
        budget: MAX_CONDITIONAL_OPERATIONS,
    };
    for rule in &sheet.conditional_rules {
        let mut attempted = true;
        let matches = match &rule.kind {
            ConditionalRuleKind::Expression { formula, .. } => conditional_positions(rule, sheet)
                .and_then(|positions| {
                    matching_positions(rule, &positions, |anchor, position| {
                        let (value, relative) = evaluator.value(formula, anchor, position)?;
                        Some((formula_value_is_true(&value), relative))
                    })
                }),
            ConditionalRuleKind::CellIs {
                operator, formulas, ..
            } => conditional_positions(rule, sheet).and_then(|positions| {
                matching_positions(rule, &positions, |anchor, position| {
                    let bounds = formulas
                        .iter()
                        .take(2)
                        .map(|formula| {
                            evaluator
                                .value(formula, anchor, position)
                                .and_then(|(value, _)| value.scalar())
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let cell = sheet
                        .cells
                        .get(&position)
                        .map_or(FormulaScalar::Blank, conditional_cell_scalar);
                    // The cell itself differs from place to place.
                    Some((cell_is_matches(&cell, operator, &bounds)?, true))
                })
            }),
            ConditionalRuleKind::Duplicates { unique, .. } => {
                Some(duplicate_positions(rule, sheet, *unique))
            }
            ConditionalRuleKind::Top {
                rank,
                percent,
                bottom,
                ..
            } => Some(top_positions(rule, sheet, *rank, *percent, *bottom)),
            ConditionalRuleKind::Average {
                above,
                equal,
                deviations,
                ..
            } => Some(average_positions(rule, sheet, *above, *equal, *deviations)),
            _ => {
                attempted = false;
                None
            }
        };
        if attempted && matches.is_none() {
            let ranges = rule
                .ranges
                .iter()
                .take(3)
                .map(|range| cell_range_reference(*range))
                .collect::<Vec<_>>();
            failed.push(ranges.join(" "));
        }
        output.push(matches);
    }
    if !failed.is_empty() {
        let count = failed.len();
        failed.truncate(8);
        sheet.warnings.push(format!(
            "XLSX conditional-format formulas could not be worked out for {}{}; their colours are missing",
            failed.join(", "),
            if count > 8 { ", …" } else { "" }
        ));
    }
    let missing = output
        .iter()
        .flatten()
        .flatten()
        .filter(|position| !sheet.cells.contains_key(position))
        .copied()
        .collect::<Vec<_>>();
    for (row, column) in missing {
        sheet.cells.entry((row, column)).or_insert(Cell {
            row,
            column,
            ..Cell::default()
        });
    }
    output
}

/// The positions of a rule's ranges within the part of the sheet in use, or
/// just its populated cells where that would be too many.
fn conditional_positions(rule: &ConditionalRule, sheet: &Sheet) -> Option<Vec<(usize, usize)>> {
    let mut count = 0usize;
    let ranges = rule
        .ranges
        .iter()
        .map(|range| MergeRange {
            end_row: range.end_row.min(sheet.max_row),
            end_column: range.end_column.min(sheet.max_column),
            ..*range
        })
        .filter(|range| range.start_row <= range.end_row && range.start_column <= range.end_column)
        .collect::<Vec<_>>();
    for range in &ranges {
        count = count.checked_add(
            (range.end_row - range.start_row + 1)
                .checked_mul(range.end_column - range.start_column + 1)?,
        )?;
    }
    let mut positions = Vec::new();
    if count <= MAX_CONDITIONAL_POSITIONS {
        for range in &ranges {
            for row in range.start_row..=range.end_row {
                positions
                    .extend((range.start_column..=range.end_column).map(|column| (row, column)));
            }
        }
    } else {
        positions.extend(
            sheet
                .cells
                .keys()
                .filter(|(row, column)| conditional_ranges_contain(&ranges, *row, *column)),
        );
    }
    Some(positions)
}

/// The positions `test` accepts. `test` gets the first cell of the rule's
/// range, which its formula was written for, and says whether its answer
/// holds for that position only.
fn matching_positions(
    rule: &ConditionalRule,
    positions: &[(usize, usize)],
    mut test: impl FnMut((usize, usize), (usize, usize)) -> Option<(bool, bool)>,
) -> Option<HashSet<(usize, usize)>> {
    let anchor = rule
        .ranges
        .first()
        .map(|range| (range.start_row, range.start_column))?;
    let mut matched = HashSet::new();
    for position in positions {
        let (accepted, relative) = test(anchor, *position)?;
        if !relative {
            return Some(if accepted {
                positions.iter().copied().collect()
            } else {
                matched
            });
        }
        if accepted {
            matched.insert(*position);
        }
    }
    Some(matched)
}

fn conditional_cell_scalar(cell: &Cell) -> FormulaScalar {
    scalar_from_cell_text(&cell.raw_value, Arc::clone(&cell.value), cell.data_type)
}

/// Orders two values as Excel does: numbers before text, text without regard
/// to case, and an empty cell equal to 0 or to "".
fn compare_scalars(left: &FormulaScalar, right: &FormulaScalar) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    Some(match (left, right) {
        (FormulaScalar::Error(_), _) | (_, FormulaScalar::Error(_)) => return None,
        (FormulaScalar::Number(left), FormulaScalar::Number(right)) => {
            if (left - right).abs() <= 1e-12 {
                Ordering::Equal
            } else {
                left.total_cmp(right)
            }
        }
        (FormulaScalar::Blank, FormulaScalar::Number(right)) => 0.0f64.partial_cmp(right)?,
        (FormulaScalar::Number(left), FormulaScalar::Blank) => left.partial_cmp(&0.0)?,
        (FormulaScalar::Number(_), FormulaScalar::Text(_)) => Ordering::Less,
        (FormulaScalar::Text(_), FormulaScalar::Number(_)) => Ordering::Greater,
        (left, right) => left
            .as_text()?
            .to_lowercase()
            .cmp(&right.as_text()?.to_lowercase()),
    })
}

/// Whether a `cellIs` rule accepts a cell, or `None` when the rule itself
/// cannot be read.
fn cell_is_matches(cell: &FormulaScalar, operator: &str, bounds: &[FormulaScalar]) -> Option<bool> {
    let first = bounds.first()?;
    if matches!(operator, "between" | "notBetween") {
        let second = bounds.get(1)?;
        let (low, high) = if compare_scalars(first, second).is_some_and(|order| order.is_gt()) {
            (second, first)
        } else {
            (first, second)
        };
        let (Some(low), Some(high)) = (compare_scalars(cell, low), compare_scalars(cell, high))
        else {
            return Some(false);
        };
        return Some((low.is_ge() && high.is_le()) == (operator == "between"));
    }
    let Some(order) = compare_scalars(cell, first) else {
        return Some(false);
    };
    Some(match operator {
        "equal" => order.is_eq(),
        "notEqual" => order.is_ne(),
        "lessThan" => order.is_lt(),
        "lessThanOrEqual" => order.is_le(),
        "greaterThan" => order.is_gt(),
        "greaterThanOrEqual" => order.is_ge(),
        _ => return None,
    })
}

/// The populated cells of a rule's ranges with what they hold.
fn conditional_cells<'a>(
    rule: &'a ConditionalRule,
    sheet: &'a Sheet,
) -> impl Iterator<Item = ((usize, usize), FormulaScalar)> + 'a {
    sheet
        .cells
        .iter()
        .filter(|((row, column), _)| conditional_ranges_contain(&rule.ranges, *row, *column))
        .map(|(position, cell)| (*position, conditional_cell_scalar(cell)))
        .filter(|(_, value)| *value != FormulaScalar::Blank)
}

fn duplicate_positions(
    rule: &ConditionalRule,
    sheet: &Sheet,
    unique: bool,
) -> HashSet<(usize, usize)> {
    let key = |value: &FormulaScalar| match value {
        FormulaScalar::Number(value) => format!("n{value}"),
        value => format!("t{}", value.as_text().unwrap_or_default().to_lowercase()),
    };
    let cells = conditional_cells(rule, sheet)
        .map(|(position, value)| (position, key(&value)))
        .collect::<Vec<_>>();
    let mut counts = HashMap::<&str, usize>::new();
    for (_, key) in &cells {
        *counts.entry(key).or_default() += 1;
    }
    cells
        .iter()
        .filter(|(_, key)| (counts[key.as_str()] == 1) == unique)
        .map(|(position, _)| *position)
        .collect()
}

fn conditional_numbers(rule: &ConditionalRule, sheet: &Sheet) -> Vec<((usize, usize), f64)> {
    conditional_cells(rule, sheet)
        .filter_map(|(position, value)| match value {
            FormulaScalar::Number(value) => Some((position, value)),
            _ => None,
        })
        .collect()
}

fn top_positions(
    rule: &ConditionalRule,
    sheet: &Sheet,
    rank: usize,
    percent: bool,
    bottom: bool,
) -> HashSet<(usize, usize)> {
    let numbers = conditional_numbers(rule, sheet);
    let mut order = numbers.iter().map(|(_, value)| *value).collect::<Vec<_>>();
    order.sort_by(f64::total_cmp);
    if !bottom {
        order.reverse();
    }
    let take = if percent {
        // Ten percent of 5 cells is still one cell.
        (order.len() * rank.min(100) / 100).max(1)
    } else {
        rank
    };
    // Cells as large as the last one taken are coloured too.
    let Some(limit) = order.get(take.min(order.len()).wrapping_sub(1)).copied() else {
        return HashSet::new();
    };
    numbers
        .into_iter()
        .filter(|(_, value)| {
            if bottom {
                *value <= limit
            } else {
                *value >= limit
            }
        })
        .map(|(position, _)| position)
        .collect()
}

fn average_positions(
    rule: &ConditionalRule,
    sheet: &Sheet,
    above: bool,
    equal: bool,
    deviations: f64,
) -> HashSet<(usize, usize)> {
    let numbers = conditional_numbers(rule, sheet);
    let count = numbers.len() as f64;
    let average = numbers.iter().map(|(_, value)| value).sum::<f64>() / count;
    let deviation = if deviations == 0.0 || numbers.len() < 2 {
        0.0
    } else {
        let squares = numbers
            .iter()
            .map(|(_, value)| (value - average).powi(2))
            .sum::<f64>();
        (squares / (count - 1.0)).sqrt() * deviations
    };
    let limit = if above {
        average + deviation
    } else {
        average - deviation
    };
    numbers
        .into_iter()
        .filter(|(_, value)| {
            (above && *value > limit) || (!above && *value < limit) || (equal && *value == limit)
        })
        .map(|(position, _)| position)
        .collect()
}

#[derive(Clone, Debug)]
enum FormulaValue {
    Number(f64),
    Range {
        values: Vec<FormulaScalar>,
        rows: usize,
        columns: usize,
    },
    Text(Arc<str>),
    // Aggregates ignore text in referenced cells but may coerce direct arguments.
    CellText(Arc<str>),
    /// A reference to an empty cell: 0 beside a number, "" beside text.
    Blank,
    Error(Arc<str>),
}

#[derive(Clone, Debug, PartialEq)]
enum FormulaScalar {
    Error(Arc<str>),
    Number(f64),
    Text(Arc<str>),
    Blank,
}

impl FormulaScalar {
    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Text(value) => value.parse().ok(),
            Self::Error(_) | Self::Blank => None,
        }
    }

    fn as_text(&self) -> Option<&str> {
        match self {
            Self::Number(_) => None,
            Self::Text(value) | Self::Error(value) => Some(value),
            Self::Blank => Some(""),
        }
    }
}

impl FormulaValue {
    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Text(value) | Self::CellText(value) => value.parse().ok(),
            Self::Blank => Some(0.0),
            Self::Error(_) | Self::Range { .. } => None,
        }
    }

    fn numbers(&self, coerce_cell_text: bool) -> Vec<f64> {
        match self {
            Self::Error(_) | Self::Blank => Vec::new(),
            Self::Number(value) => vec![*value],
            Self::Range { values, .. } => values
                .iter()
                .filter_map(|value| match value {
                    FormulaScalar::Number(n) => Some(*n),
                    _ if coerce_cell_text => value.as_number(),
                    _ => None,
                })
                .collect(),
            Self::CellText(_) if !coerce_cell_text => Vec::new(),
            Self::Text(value) | Self::CellText(value) => value.parse().ok().into_iter().collect(),
        }
    }

    fn scalars(&self) -> Vec<FormulaScalar> {
        match self {
            Self::Error(value) => vec![FormulaScalar::Error(value.clone())],
            Self::Number(value) => vec![FormulaScalar::Number(*value)],
            Self::Range { values, .. } => values.clone(),
            Self::Blank => vec![FormulaScalar::Blank],
            Self::Text(value) | Self::CellText(value) => vec![FormulaScalar::Text(value.clone())],
        }
    }

    fn scalar(&self) -> Option<FormulaScalar> {
        match self {
            Self::Error(value) => Some(FormulaScalar::Error(value.clone())),
            Self::Number(value) => Some(FormulaScalar::Number(*value)),
            Self::Text(value) | Self::CellText(value) if value.is_empty() => {
                Some(FormulaScalar::Blank)
            }
            Self::Text(value) | Self::CellText(value) => Some(FormulaScalar::Text(value.clone())),
            Self::Blank => Some(FormulaScalar::Blank),
            Self::Range { .. } => None,
        }
    }

    fn range(&self) -> Option<(&[FormulaScalar], usize, usize)> {
        match self {
            Self::Range {
                values,
                rows,
                columns,
            } => Some((values, *rows, *columns)),
            _ => None,
        }
    }
}

struct FormulaParser<'a, 'state> {
    source: &'a [u8],
    position: usize,
    cells: &'a BTreeMap<(usize, usize), Cell>,
    context: &'a FormulaContext,
    memo: &'state mut FormulaMemo,
    visiting: &'state mut HashSet<(usize, usize)>,
    operations: &'state mut usize,
    depth: usize,
    /// The cell the formula is worked out for, which `ROW()` names.
    origin: (usize, usize),
    /// How far that cell is from the one the formula was written for: a
    /// conditional-format formula is written for the first cell of its range,
    /// and its references without `$` move along.
    shift: (isize, isize),
    /// Whether anything read so far depends on `origin` or `shift`.
    relative: bool,
}

impl FormulaParser<'_, '_> {
    fn parse_comparison(&mut self) -> Option<FormulaValue> {
        let left = self.parse_concatenation()?;
        self.skip_spaces();
        let operators = ["<=", ">=", "<>", "=", "<", ">"];
        let operator = operators
            .iter()
            .find(|operator| self.remaining().starts_with(operator.as_bytes()))
            .copied();
        let Some(operator) = operator else {
            return Some(left);
        };
        self.position += operator.len();
        let right = self.parse_concatenation()?;
        formula_comparison_value(&left, &right, operator)
    }

    fn parse_concatenation(&mut self) -> Option<FormulaValue> {
        let mut value = self.parse_expression()?;
        loop {
            self.skip_spaces();
            if self.source.get(self.position) != Some(&b'&') {
                return Some(value);
            }
            self.position += 1;
            let right = self.parse_expression()?;
            let text = formula_text(&value)? + &formula_text(&right)?;
            // More than a cell can hold is an error in Excel too.
            value = if cut_cell_text(&text).is_some() {
                FormulaValue::Error("#VALUE!".into())
            } else {
                self.charge_built_text(text.len())?;
                FormulaValue::Text(text.into())
            };
            self.bump()?;
        }
    }

    fn parse_expression(&mut self) -> Option<FormulaValue> {
        let mut value = self.parse_term()?;
        loop {
            self.skip_spaces();
            let Some(operator) = self.source.get(self.position).copied() else {
                break;
            };
            if !matches!(operator, b'+' | b'-') {
                break;
            }
            self.position += 1;
            let right = self.parse_term()?.as_number()?;
            let left = value.as_number()?;
            value = FormulaValue::Number(if operator == b'+' {
                left + right
            } else {
                left - right
            });
            self.bump()?;
        }
        Some(value)
    }

    fn parse_term(&mut self) -> Option<FormulaValue> {
        let mut value = self.parse_power()?;
        loop {
            self.skip_spaces();
            let Some(operator) = self.source.get(self.position).copied() else {
                break;
            };
            if !matches!(operator, b'*' | b'/') {
                break;
            }
            self.position += 1;
            let right = self.parse_power()?.as_number()?;
            let left = value.as_number()?;
            let result = if operator == b'*' {
                left * right
            } else {
                left / right
            };
            if !result.is_finite() {
                return None;
            }
            value = FormulaValue::Number(result);
            self.bump()?;
        }
        Some(value)
    }

    fn parse_power(&mut self) -> Option<FormulaValue> {
        let left = self.parse_unary()?;
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b'^') {
            self.position += 1;
            let right = self.parse_power()?.as_number()?;
            return Some(FormulaValue::Number(left.as_number()?.powf(right)));
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<FormulaValue> {
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b'+') {
            self.position += 1;
            return self.parse_unary();
        }
        if self.source.get(self.position) == Some(&b'-') {
            self.position += 1;
            return Some(FormulaValue::Number(-self.parse_unary()?.as_number()?));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Option<FormulaValue> {
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b'(') {
            self.position += 1;
            let value = self.parse_comparison()?;
            self.skip_spaces();
            (self.source.get(self.position) == Some(&b')')).then(|| self.position += 1)?;
            return self.apply_percent(value);
        }
        if self.source.get(self.position) == Some(&b'"') {
            self.position += 1;
            let mut value = String::new();
            loop {
                let start = self.position;
                while self
                    .source
                    .get(self.position)
                    .is_some_and(|byte| *byte != b'"')
                {
                    self.position += 1;
                }
                value.push_str(&String::from_utf8_lossy(&self.source[start..self.position]));
                self.position += usize::from(self.position < self.source.len());
                // A quote inside the text is written twice.
                if self.source.get(self.position) != Some(&b'"') {
                    break;
                }
                value.push('"');
                self.position += 1;
            }
            return Some(FormulaValue::Text(value.into()));
        }
        if self.source.get(self.position) == Some(&b'\'') {
            return self.parse_quoted_sheet_reference();
        }
        if self
            .source
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'.')
        {
            let start = self.position;
            self.position += 1;
            while self.source.get(self.position).is_some_and(|byte| {
                byte.is_ascii_digit() || matches!(*byte, b'.' | b'e' | b'E' | b'+' | b'-')
            }) {
                if matches!(self.source[self.position], b'+' | b'-')
                    && !matches!(self.source[self.position - 1], b'e' | b'E')
                {
                    break;
                }
                self.position += 1;
            }
            let value = std::str::from_utf8(&self.source[start..self.position])
                .ok()?
                .parse::<f64>()
                .ok()?;
            return self.apply_percent(FormulaValue::Number(value));
        }
        let start = self.position;
        while self.source.get(self.position).is_some_and(|byte| {
            byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'$') || *byte >= 0x80
        }) {
            self.position += 1;
        }
        if start == self.position {
            return None;
        }
        let identifier = std::str::from_utf8(&self.source[start..self.position]).ok()?;
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b'!') {
            self.position += 1;
            return self.parse_sheet_cell_reference(identifier);
        }
        if self.source.get(self.position) == Some(&b'(') {
            return self.parse_function(identifier);
        }
        if identifier.eq_ignore_ascii_case("TRUE") {
            return Some(FormulaValue::Number(1.0));
        }
        if identifier.eq_ignore_ascii_case("FALSE") {
            return Some(FormulaValue::Number(0.0));
        }
        if let Some(target) = self.context.defined_names.get(identifier).cloned() {
            return self.formula_value_for_target(&target);
        }
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b':')
            && let Some(first) = parse_column_letters(identifier.trim_start_matches('$'))
        {
            return self.parse_column_range(identifier, first);
        }
        let identifier = identifier.to_owned();
        let first = self.resolve_reference(&identifier)?;
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b':') {
            self.position += 1;
            self.skip_spaces();
            let range_start = self.position;
            while self
                .source
                .get(self.position)
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'$')
            {
                self.position += 1;
            }
            let second =
                String::from_utf8_lossy(&self.source[range_start..self.position]).into_owned();
            let second = self.resolve_reference(&second)?;
            let rows = first.0.abs_diff(second.0) + 1;
            let columns = first.1.abs_diff(second.1) + 1;
            let count = rows.checked_mul(columns)?;
            if count > 100_000 {
                return None;
            }
            let mut values = Vec::new();
            for row in first.0.min(second.0)..=first.0.max(second.0) {
                for column in first.1.min(second.1)..=first.1.max(second.1) {
                    self.bump()?;
                    let value = self.cell_scalar((row, column));
                    values.push(value);
                }
            }
            return Some(FormulaValue::Range {
                values,
                rows,
                columns,
            });
        }
        let value = self.cell_scalar(first);
        self.apply_percent(formula_value_from_reference(value))
    }

    /// A cell reference moved with the cell the formula is worked out for,
    /// except where a `$` holds its column or row.
    fn resolve_reference(&mut self, text: &str) -> Option<(usize, usize)> {
        let (row, column) = parse_cell_reference(text)?;
        let fixed_column = text.starts_with('$');
        let fixed_row = text.get(1..).is_some_and(|rest| rest.contains('$'));
        self.relative |= !fixed_column || !fixed_row;
        let moved = |value: usize, by: isize, limit: usize| {
            value
                .checked_add_signed(by)
                .filter(|value| (1..=limit).contains(value))
        };
        Some((
            moved(row, if fixed_row { 0 } else { self.shift.0 }, MAX_SHEET_ROW)?,
            moved(
                column,
                if fixed_column { 0 } else { self.shift.1 },
                MAX_SHEET_COLUMN,
            )?,
        ))
    }

    /// Whole columns, `$A:$A`, down to the last cell in use.
    fn parse_column_range(&mut self, first_text: &str, first: usize) -> Option<FormulaValue> {
        let first_fixed = first_text.starts_with('$');
        self.position += 1;
        self.skip_spaces();
        let start = self.position;
        while self
            .source
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'$')
        {
            self.position += 1;
        }
        let second_text = std::str::from_utf8(&self.source[start..self.position]).ok()?;
        let second = parse_column_letters(second_text.trim_start_matches('$'))?;
        let second_fixed = second_text.starts_with('$');
        self.relative |= !first_fixed || !second_fixed;
        let shift = self.shift.1;
        let moved = |column: usize, fixed: bool| {
            column
                .checked_add_signed(if fixed { 0 } else { shift })
                .filter(|column| (1..=MAX_SHEET_COLUMN).contains(column))
        };
        let (first, second) = (moved(first, first_fixed)?, moved(second, second_fixed)?);
        let rows = self.cells.keys().next_back().map_or(1, |(row, _)| *row);
        let columns = first.abs_diff(second) + 1;
        if rows.checked_mul(columns)? > 100_000 {
            return None;
        }
        let mut values = Vec::new();
        for row in 1..=rows {
            for column in first.min(second)..=first.max(second) {
                self.bump()?;
                values.push(self.cell_scalar((row, column)));
            }
        }
        Some(FormulaValue::Range {
            values,
            rows,
            columns,
        })
    }

    fn parse_quoted_sheet_reference(&mut self) -> Option<FormulaValue> {
        self.position += 1;
        let mut sheet = String::new();
        while self.position < self.source.len() {
            if self.source[self.position] == b'\'' {
                if self.source.get(self.position + 1) == Some(&b'\'') {
                    sheet.push('\'');
                    self.position += 2;
                    continue;
                }
                self.position += 1;
                break;
            }
            let remaining = std::str::from_utf8(&self.source[self.position..]).ok()?;
            let character = remaining.chars().next()?;
            sheet.push(character);
            self.position += character.len_utf8();
        }
        self.skip_spaces();
        (self.source.get(self.position) == Some(&b'!')).then(|| self.position += 1)?;
        self.parse_sheet_cell_reference(&sheet)
    }

    fn parse_sheet_cell_reference(&mut self, sheet: &str) -> Option<FormulaValue> {
        self.skip_spaces();
        let start = self.position;
        while self
            .source
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'$')
        {
            self.position += 1;
        }
        let reference = String::from_utf8_lossy(&self.source[start..self.position]).into_owned();
        let (row, column) = self.resolve_reference(&reference)?;
        self.formula_value_for_target(&CellTarget {
            sheet: sheet.into(),
            row,
            column,
        })
    }

    fn formula_value_for_target(&mut self, target: &CellTarget) -> Option<FormulaValue> {
        let value = if target.sheet == self.context.sheet_name {
            self.cell_scalar((target.row, target.column))
        } else {
            self.context.external_values.get(target)?.clone()
        };
        Some(formula_value_from_reference(value))
    }

    fn parse_function(&mut self, identifier: &str) -> Option<FormulaValue> {
        self.position += 1;
        if identifier.eq_ignore_ascii_case("ROW") || identifier.eq_ignore_ascii_case("COLUMN") {
            // These take where their argument is, not what it holds.
            self.skip_spaces();
            let start = self.position;
            while self
                .source
                .get(self.position)
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'$')
            {
                self.position += 1;
            }
            let reference =
                String::from_utf8_lossy(&self.source[start..self.position]).into_owned();
            self.skip_spaces();
            (self.source.get(self.position) == Some(&b')')).then(|| self.position += 1)?;
            let (row, column) = if reference.is_empty() {
                self.relative = true;
                self.origin
            } else {
                self.resolve_reference(&reference)?
            };
            let value = if identifier.eq_ignore_ascii_case("ROW") {
                row
            } else {
                column
            };
            return self.apply_percent(FormulaValue::Number(value as f64));
        }
        let mut arguments = Vec::new();
        loop {
            self.skip_spaces();
            if self.source.get(self.position) == Some(&b')') {
                self.position += 1;
                break;
            }
            arguments.push(self.parse_comparison()?);
            self.skip_spaces();
            match self.source.get(self.position) {
                Some(b',') | Some(b';') => self.position += 1,
                Some(b')') => {
                    self.position += 1;
                    break;
                }
                _ => return None,
            }
        }
        let name = identifier.trim_start_matches("_xlfn.").to_ascii_uppercase();
        // A typed error is not ignorable text. Preserve the first referenced
        // error before filtering numeric inputs. COUNT skips it; COUNTA counts it.
        if matches!(name.as_str(), "SUM" | "AVERAGE" | "MIN" | "MAX")
            && let Some(error) = arguments.iter().find_map(|argument| match argument {
                FormulaValue::Error(error) => Some(error),
                FormulaValue::Range { values, .. } => values.iter().find_map(|value| match value {
                    FormulaScalar::Error(error) => Some(error),
                    _ => None,
                }),
                _ => None,
            })
        {
            return self.apply_percent(FormulaValue::Error(error.clone()));
        }
        if let Some(value) = inspect_or_text_function(&name, &arguments) {
            if let FormulaValue::Text(text) = &value {
                self.charge_built_text(text.len())?;
            }
            return self.apply_percent(value);
        }
        let flattened = || {
            arguments
                .iter()
                .flat_map(|arg| arg.numbers(matches!(name.as_str(), "AND" | "OR")))
                .collect::<Vec<_>>()
        };
        if name == "VLOOKUP" {
            let lookup = arguments.first()?.scalar()?;
            let (table, rows, columns) = arguments.get(1)?.range()?;
            let result_column = arguments.get(2)?.as_number()?.round() as usize;
            let exact_match = arguments
                .get(3)
                .is_some_and(|value| value.as_number() == Some(0.0));
            if !exact_match || result_column == 0 || result_column > columns {
                return None;
            }
            for row in 0..rows {
                let row_start = row.checked_mul(columns)?;
                if formula_scalars_equal(table.get(row_start)?, &lookup) {
                    let result = table.get(row_start + result_column - 1)?.clone();
                    return self.apply_percent(formula_value_from_scalar(result));
                }
            }
            return None;
        }
        if matches!(name.as_str(), "CONCAT" | "CONCATENATE") {
            let mut text = String::new();
            for value in arguments.iter().flat_map(FormulaValue::scalars) {
                match value {
                    FormulaScalar::Number(value) => text.push_str(&value.to_string()),
                    FormulaScalar::Text(value) | FormulaScalar::Error(value) => {
                        text.push_str(&value)
                    }
                    FormulaScalar::Blank => {}
                }
                // More than a cell can hold is an error in Excel too.
                if cut_cell_text(&text).is_some() {
                    return self.apply_percent(FormulaValue::Error("#VALUE!".into()));
                }
            }
            return self.built_text(text);
        }
        if name == "TRIM" {
            let text = arguments
                .first()?
                .scalar()
                .map(formula_value_from_scalar)
                .and_then(|value| match value {
                    FormulaValue::Text(value) | FormulaValue::CellText(value) => Some(value),
                    FormulaValue::Number(value) => Some(value.to_string().into()),
                    FormulaValue::Blank => Some(Arc::default()),
                    FormulaValue::Error(_) | FormulaValue::Range { .. } => None,
                })?;
            return self.built_text(text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        let value = match name.as_str() {
            // An empty f64 sum is -0; Excel displays 0 for all-text references.
            "SUM" => flattened().into_iter().reduce(|a, b| a + b).unwrap_or(0.0),
            "AVERAGE" => {
                let values = flattened();
                if values.is_empty() {
                    return None;
                }
                values.iter().sum::<f64>() / values.len() as f64
            }
            "MIN" => flattened().into_iter().reduce(f64::min).unwrap_or(0.0),
            "MAX" => flattened().into_iter().reduce(f64::max).unwrap_or(0.0),
            "COUNT" => flattened().len() as f64,
            "COUNTA" => arguments
                .iter()
                .flat_map(FormulaValue::scalars)
                .filter(|value| !matches!(value, FormulaScalar::Blank))
                .count() as f64,
            "LEN" => arguments
                .first()?
                .scalar()
                .map(formula_value_from_scalar)
                .and_then(|value| match value {
                    FormulaValue::Text(value) | FormulaValue::CellText(value) => {
                        Some(value.chars().count() as f64)
                    }
                    FormulaValue::Number(value) => Some(value.to_string().chars().count() as f64),
                    FormulaValue::Blank => Some(0.0),
                    FormulaValue::Error(_) | FormulaValue::Range { .. } => None,
                })?,
            "ABS" => arguments.first()?.as_number()?.abs(),
            "INT" => arguments.first()?.as_number()?.floor(),
            "MOD" => {
                let value = arguments.first()?.as_number()?;
                let divisor = arguments.get(1)?.as_number()?;
                if divisor == 0.0 {
                    return self.apply_percent(FormulaValue::Error("#DIV/0!".into()));
                }
                // The result has the sign of the divisor.
                value - divisor * (value / divisor).floor()
            }
            "ISEVEN" | "ISODD" => {
                let odd = arguments.first()?.as_number()?.trunc().rem_euclid(2.0) == 1.0;
                f64::from(odd == (name == "ISODD"))
            }
            "WEEKDAY" => {
                let serial = arguments.first()?.as_number()?.floor();
                let first_day = match arguments.get(1).map(FormulaValue::as_number) {
                    None => 0.0,
                    Some(Some(1.0 | 17.0)) => 0.0,
                    Some(Some(2.0 | 11.0)) => 1.0,
                    Some(Some(kind)) if (12.0..=16.0).contains(&kind) => kind - 10.0,
                    // Monday as 0.
                    Some(Some(3.0)) => {
                        return self.apply_percent(FormulaValue::Number(
                            (self.context.unix_day(serial) + 3.0).rem_euclid(7.0),
                        ));
                    }
                    _ => return None,
                };
                // 1970-01-01 was a Thursday, day 4 counted from Sunday.
                (self.context.unix_day(serial) + 4.0 - first_day).rem_euclid(7.0) + 1.0
            }
            "YEAR" | "MONTH" | "DAY" => {
                let serial = arguments.first()?.as_number()?.floor();
                if !(0.0..=2_958_465.0).contains(&serial) {
                    return None;
                }
                let (year, month, day) = civil_from_days(self.context.unix_day(serial) as i64);
                match name.as_str() {
                    "YEAR" => f64::from(year),
                    "MONTH" => f64::from(month),
                    _ => f64::from(day),
                }
            }
            "SQRT" => arguments.first()?.as_number()?.sqrt(),
            "AND" => f64::from(flattened().iter().all(|value| *value != 0.0) as u8),
            "OR" => f64::from(flattened().iter().any(|value| *value != 0.0) as u8),
            "NOT" => f64::from((arguments.first()?.as_number()? == 0.0) as u8),
            "ROUND" => {
                let value = arguments.first()?.as_number()?;
                let digits = arguments.get(1)?.as_number()?.round().clamp(-12.0, 12.0) as i32;
                let factor = 10f64.powi(digits);
                (value * factor).round() / factor
            }
            "COUNTIF" => {
                let values = arguments.first()?.scalars();
                let criterion = arguments.get(1)?;
                values
                    .iter()
                    .filter(|value| formula_criterion_matches(value, criterion))
                    .count() as f64
            }
            "COUNTIFS" => {
                if arguments.len() < 2 || arguments.len() % 2 != 0 {
                    return None;
                }
                let pairs = arguments
                    .chunks_exact(2)
                    .map(|pair| (pair[0].scalars(), &pair[1]))
                    .collect::<Vec<_>>();
                let length = pairs.first()?.0.len();
                if pairs.iter().any(|(values, _)| values.len() != length) {
                    return None;
                }
                (0..length)
                    .filter(|index| {
                        pairs.iter().all(|(values, criterion)| {
                            formula_criterion_matches(&values[*index], criterion)
                        })
                    })
                    .count() as f64
            }
            "SUMIF" | "AVERAGEIF" => {
                let criteria_values = arguments.first()?.scalars();
                let criterion = arguments.get(1)?;
                let sum_values = arguments
                    .get(2)
                    .map(FormulaValue::scalars)
                    .unwrap_or_else(|| criteria_values.clone());
                let matched = criteria_values
                    .iter()
                    .zip(sum_values.iter())
                    .filter(|(value, _)| formula_criterion_matches(value, criterion))
                    .filter_map(|(_, value)| value.as_number())
                    .collect::<Vec<_>>();
                if name == "AVERAGEIF" {
                    matched.iter().sum::<f64>() / matched.len().max(1) as f64
                } else {
                    matched.iter().sum()
                }
            }
            "SUMIFS" | "AVERAGEIFS" => {
                if arguments.len() < 3 || arguments.len() % 2 == 0 {
                    return None;
                }
                let aggregate_values = arguments.first()?.scalars();
                let pairs = arguments[1..]
                    .chunks_exact(2)
                    .map(|pair| (pair[0].scalars(), &pair[1]))
                    .collect::<Vec<_>>();
                if pairs
                    .iter()
                    .any(|(values, _)| values.len() != aggregate_values.len())
                {
                    return None;
                }
                let matched = aggregate_values
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        pairs.iter().all(|(values, criterion)| {
                            formula_criterion_matches(&values[*index], criterion)
                        })
                    })
                    .filter_map(|(_, value)| value.as_number())
                    .collect::<Vec<_>>();
                if name == "AVERAGEIFS" {
                    matched.iter().sum::<f64>() / matched.len().max(1) as f64
                } else {
                    matched.iter().sum()
                }
            }
            "IF" => {
                if arguments.first()?.as_number()? != 0.0 {
                    return arguments.get(1).cloned();
                }
                return arguments.get(2).cloned();
            }
            _ => return None,
        };
        self.apply_percent(FormulaValue::Number(value))
    }

    fn cell_scalar(&mut self, position: (usize, usize)) -> FormulaScalar {
        let Some(cell) = self.cells.get(&position) else {
            return FormulaScalar::Blank;
        };
        if let Ok(value) = cell.raw_value.parse::<f64>() {
            return FormulaScalar::Number(value);
        }
        // A saved error is authoritative too, even with an underlying formula.
        if cell.data_type == "e" && !cell.value.is_empty() {
            return FormulaScalar::Error(cell.value.clone());
        }
        // A cached string is authoritative even when the formula is supported.
        if cell.data_type == "str" && !cell.value.is_empty() {
            return FormulaScalar::Text(cell.value.clone());
        }
        if !cell.formula.is_empty()
            && let Some(value) = evaluate_formula_position(
                position,
                self.cells,
                self.context,
                self.memo,
                self.visiting,
                self.operations,
                self.depth + 1,
            )
        {
            return value;
        }
        if !cell.value.is_empty() {
            FormulaScalar::Text(cell.value.clone())
        } else if !cell.raw_value.is_empty() {
            FormulaScalar::Text(cell.raw_value.clone())
        } else {
            FormulaScalar::Blank
        }
    }

    fn apply_percent(&mut self, value: FormulaValue) -> Option<FormulaValue> {
        self.skip_spaces();
        if self.source.get(self.position) == Some(&b'%') {
            self.position += 1;
            return Some(FormulaValue::Number(value.as_number()? / 100.0));
        }
        Some(value)
    }

    fn skip_spaces(&mut self) {
        while self
            .source
            .get(self.position)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.position += 1;
        }
    }

    fn remaining(&self) -> &[u8] {
        &self.source[self.position..]
    }

    fn built_text(&mut self, text: String) -> Option<FormulaValue> {
        self.charge_built_text(text.len())?;
        self.apply_percent(FormulaValue::Text(text.into()))
    }

    fn charge_built_text(&mut self, bytes: usize) -> Option<()> {
        self.memo.built_text += bytes;
        (self.memo.built_text <= MAX_BUILT_TEXT_BYTES).then_some(())
    }

    fn bump(&mut self) -> Option<()> {
        *self.operations += 1;
        (*self.operations <= 100_000).then_some(())
    }
}

/// The text of a value in `&` and the text functions.
fn formula_text(value: &FormulaValue) -> Option<String> {
    match value.scalar()? {
        FormulaScalar::Number(value) => Some(value.to_string()),
        FormulaScalar::Text(value) => Some(value.to_string()),
        FormulaScalar::Blank => Some(String::new()),
        FormulaScalar::Error(_) => None,
    }
}

/// The functions that ask what a cell holds, which take errors as they are,
/// and the ones that cut text, which conditional formats use most.
fn inspect_or_text_function(name: &str, arguments: &[FormulaValue]) -> Option<FormulaValue> {
    let truth = |value: bool| Some(FormulaValue::Number(f64::from(value)));
    let first = arguments.first()?;
    match name {
        "ISBLANK" => return truth(matches!(first, FormulaValue::Blank)),
        "ISERROR" => return truth(matches!(first, FormulaValue::Error(_))),
        "ISERR" => {
            return truth(matches!(first, FormulaValue::Error(error) if &**error != "#N/A"));
        }
        "ISNA" => return truth(matches!(first, FormulaValue::Error(error) if &**error == "#N/A")),
        "ISNUMBER" => return truth(matches!(first, FormulaValue::Number(_))),
        "ISTEXT" => {
            return truth(matches!(
                first,
                FormulaValue::Text(_) | FormulaValue::CellText(_)
            ));
        }
        "ISNONTEXT" => {
            return truth(!matches!(
                first,
                FormulaValue::Text(_) | FormulaValue::CellText(_)
            ));
        }
        "IFERROR" => {
            return if matches!(first, FormulaValue::Error(_)) {
                arguments.get(1).cloned()
            } else {
                Some(first.clone())
            };
        }
        "LEFT" | "RIGHT" | "MID" | "FIND" | "SEARCH" | "EXACT" => {}
        _ => return None,
    }
    if let Some(error) = arguments.iter().find_map(|argument| match argument {
        FormulaValue::Error(error) => Some(error.clone()),
        _ => None,
    }) {
        return Some(FormulaValue::Error(error));
    }
    let count = |index: usize, default: f64| {
        arguments
            .get(index)
            .map_or(Some(default), FormulaValue::as_number)
            .filter(|value| (0.0..=32_767.0).contains(value))
            .map(|value| value as usize)
    };
    let text = formula_text(first)?;
    Some(match name {
        "LEFT" => FormulaValue::Text(text.chars().take(count(1, 1.0)?).collect::<String>().into()),
        "RIGHT" => {
            let skip = text.chars().count().saturating_sub(count(1, 1.0)?);
            FormulaValue::Text(text.chars().skip(skip).collect::<String>().into())
        }
        "MID" => {
            let start = count(1, 1.0)?.checked_sub(1)?;
            FormulaValue::Text(
                text.chars()
                    .skip(start)
                    .take(count(2, 0.0)?)
                    .collect::<String>()
                    .into(),
            )
        }
        "EXACT" => FormulaValue::Number(f64::from(text == formula_text(arguments.get(1)?)?)),
        _ => {
            let within = formula_text(arguments.get(1)?)?;
            let (needle, within) = if name == "SEARCH" {
                // `SEARCH` takes wildcards; those are left to a warning.
                if text.contains(['*', '?', '~']) {
                    return None;
                }
                (text.to_lowercase(), within.to_lowercase())
            } else {
                (text, within)
            };
            let start = count(2, 1.0)?.checked_sub(1)?;
            let skipped = within
                .chars()
                .take(start)
                .map(char::len_utf8)
                .sum::<usize>();
            match within[skipped..].find(&needle) {
                Some(at) => {
                    let before = within[skipped..skipped + at].chars().count();
                    FormulaValue::Number((start + before + 1) as f64)
                }
                None => FormulaValue::Error("#VALUE!".into()),
            }
        }
    })
}

fn formula_value_from_reference(value: FormulaScalar) -> FormulaValue {
    match value {
        FormulaScalar::Text(text) => FormulaValue::CellText(text),
        FormulaScalar::Blank => FormulaValue::Blank,
        other => formula_value_from_scalar(other),
    }
}

fn formula_value_from_scalar(value: FormulaScalar) -> FormulaValue {
    match value {
        FormulaScalar::Error(value) => FormulaValue::Error(value),
        FormulaScalar::Number(value) => FormulaValue::Number(value),
        FormulaScalar::Text(value) => FormulaValue::Text(value),
        FormulaScalar::Blank => FormulaValue::Text(Arc::default()),
    }
}

fn formula_scalars_equal(left: &FormulaScalar, right: &FormulaScalar) -> bool {
    if let (Some(left), Some(right)) = (left.as_number(), right.as_number()) {
        return (left - right).abs() <= 1e-12;
    }
    match (left, right) {
        (FormulaScalar::Blank, FormulaScalar::Blank) => true,
        (FormulaScalar::Blank, FormulaScalar::Text(value))
        | (FormulaScalar::Text(value), FormulaScalar::Blank) => value.is_empty(),
        (FormulaScalar::Text(left), FormulaScalar::Text(right)) => left.eq_ignore_ascii_case(right),
        _ => false,
    }
}

fn formula_comparison_value(
    left: &FormulaValue,
    right: &FormulaValue,
    operator: &str,
) -> Option<FormulaValue> {
    match (left, right) {
        (
            FormulaValue::Range {
                values,
                rows,
                columns,
            },
            FormulaValue::Range {
                values: right_values,
                rows: right_rows,
                columns: right_columns,
            },
        ) if rows == right_rows && columns == right_columns => {
            let compared = values
                .iter()
                .zip(right_values)
                .map(|(left, right)| {
                    formula_values_compare(
                        &formula_value_from_scalar(left.clone()),
                        &formula_value_from_scalar(right.clone()),
                        operator,
                    )
                    .map(|value| FormulaScalar::Number(if value { 1.0 } else { 0.0 }))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(FormulaValue::Range {
                values: compared,
                rows: *rows,
                columns: *columns,
            })
        }
        (
            FormulaValue::Range {
                values,
                rows,
                columns,
            },
            scalar,
        ) => {
            let compared = values
                .iter()
                .map(|value| {
                    formula_values_compare(
                        &formula_value_from_scalar(value.clone()),
                        scalar,
                        operator,
                    )
                    .map(|value| FormulaScalar::Number(if value { 1.0 } else { 0.0 }))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(FormulaValue::Range {
                values: compared,
                rows: *rows,
                columns: *columns,
            })
        }
        (
            scalar,
            FormulaValue::Range {
                values,
                rows,
                columns,
            },
        ) => {
            let compared = values
                .iter()
                .map(|value| {
                    formula_values_compare(
                        scalar,
                        &formula_value_from_scalar(value.clone()),
                        operator,
                    )
                    .map(|value| FormulaScalar::Number(if value { 1.0 } else { 0.0 }))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(FormulaValue::Range {
                values: compared,
                rows: *rows,
                columns: *columns,
            })
        }
        _ => formula_values_compare(left, right, operator)
            .map(|value| FormulaValue::Number(if value { 1.0 } else { 0.0 })),
    }
}

fn formula_values_compare(
    left: &FormulaValue,
    right: &FormulaValue,
    operator: &str,
) -> Option<bool> {
    if let (Some(left), Some(right)) = (left.as_number(), right.as_number()) {
        return Some(match operator {
            "<=" => left <= right,
            ">=" => left >= right,
            "<>" => (left - right).abs() > 1e-12,
            "=" => (left - right).abs() <= 1e-12,
            "<" => left < right,
            ">" => left > right,
            _ => return None,
        });
    }
    let scalar_text = |value: &FormulaValue| match value.scalar()? {
        FormulaScalar::Number(value) => Some(value.to_string().into()),
        FormulaScalar::Error(_) => None,
        FormulaScalar::Text(value) => Some(value),
        FormulaScalar::Blank => Some(Arc::default()),
    };
    let left = scalar_text(left)?.to_lowercase();
    let right = scalar_text(right)?.to_lowercase();
    let ordering = left.cmp(&right);
    Some(match operator {
        "<=" => ordering.is_le(),
        ">=" => ordering.is_ge(),
        "<>" => ordering.is_ne(),
        "=" => ordering.is_eq(),
        "<" => ordering.is_lt(),
        ">" => ordering.is_gt(),
        _ => return None,
    })
}

fn formula_criterion_matches(value: &FormulaScalar, criterion: &FormulaValue) -> bool {
    let criterion = match criterion {
        FormulaValue::Blank => return value.as_number() == Some(0.0),
        FormulaValue::Number(number) => {
            return value
                .as_number()
                .is_some_and(|value| (value - number).abs() <= 1e-12);
        }
        FormulaValue::Text(text) | FormulaValue::CellText(text) => &**text,
        FormulaValue::Error(_) | FormulaValue::Range { .. } => return false,
    };
    let (operator, operand) = ["<=", ">=", "<>", "=", "<", ">"]
        .into_iter()
        .find_map(|operator| {
            criterion
                .strip_prefix(operator)
                .map(|operand| (operator, operand))
        })
        .unwrap_or(("=", criterion));
    if let Ok(expected) = operand.parse::<f64>() {
        let Some(actual) = value.as_number() else {
            return operator == "<>";
        };
        return match operator {
            "<=" => actual <= expected,
            ">=" => actual >= expected,
            "<>" => (actual - expected).abs() > 1e-12,
            "=" => (actual - expected).abs() <= 1e-12,
            "<" => actual < expected,
            ">" => actual > expected,
            _ => false,
        };
    }
    let Some(actual) = value.as_text() else {
        return operator == "<>";
    };
    let comparison = actual.to_lowercase().cmp(&operand.to_lowercase());
    match operator {
        "<=" => comparison.is_le(),
        ">=" => comparison.is_ge(),
        "<>" => !excel_wildcard_matches(actual, operand),
        "=" => excel_wildcard_matches(actual, operand),
        "<" => comparison.is_lt(),
        ">" => comparison.is_gt(),
        _ => false,
    }
}

fn excel_wildcard_matches(value: &str, pattern: &str) -> bool {
    let value = value.to_lowercase().chars().collect::<Vec<_>>();
    #[derive(Clone, Copy)]
    enum Token {
        Literal(char),
        Any,
        Star,
    }
    let mut tokens = Vec::<Token>::new();
    let mut escaped = false;
    for character in pattern.to_lowercase().chars() {
        if escaped {
            tokens.push(Token::Literal(character));
            escaped = false;
        } else if character == '~' {
            escaped = true;
        } else if character == '*' {
            if !matches!(tokens.last(), Some(Token::Star)) {
                tokens.push(Token::Star);
            }
        } else if character == '?' {
            tokens.push(Token::Any);
        } else {
            tokens.push(Token::Literal(character));
        }
        if tokens.len() > 256 {
            return false;
        }
    }
    if escaped {
        tokens.push(Token::Literal('~'));
    }
    if value.len() > 32_768 {
        return false;
    }
    let mut value_index = 0usize;
    let mut token_index = 0usize;
    let mut last_star = None::<usize>;
    let mut retry_value_index = 0usize;
    while value_index < value.len() {
        match tokens.get(token_index) {
            Some(Token::Literal(character)) if *character == value[value_index] => {
                value_index += 1;
                token_index += 1;
            }
            Some(Token::Any) => {
                value_index += 1;
                token_index += 1;
            }
            Some(Token::Star) => {
                last_star = Some(token_index);
                token_index += 1;
                retry_value_index = value_index;
            }
            _ if last_star.is_some() => {
                retry_value_index += 1;
                value_index = retry_value_index;
                token_index = last_star.expect("checked above") + 1;
            }
            _ => return false,
        }
    }
    tokens[token_index..]
        .iter()
        .all(|token| matches!(token, Token::Star))
}

#[derive(Default)]
struct ConditionalRuleBuilder {
    rule_type: String,
    operator: String,
    text: String,
    differential_style_id: Option<usize>,
    priority: usize,
    stop_if_true: bool,
    formulas: Vec<String>,
    thresholds: Vec<ConditionalThreshold>,
    colors: Vec<String>,
    minimum_length: f64,
    maximum_length: f64,
    icon_set: String,
    show_value: bool,
    reverse: bool,
    rank: usize,
    percent: bool,
    bottom: bool,
    above_average: bool,
    equal_average: bool,
    deviations: f64,
    /// `x14:id` in the rule's extension list: the Excel 2010 definition
    /// of the same data bar.
    extension_id: String,
}

fn parse_conditional_rules(
    xml: &[u8],
    palette: &Palette,
    max_events: usize,
    warnings: &mut Vec<String>,
) -> Result<Vec<ConditionalRule>> {
    use quick_xml::name::{Namespace, ResolveResult};
    const X14: &[u8] = b"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
    const XM: &[u8] = b"http://schemas.microsoft.com/office/excel/2006/main";
    let mut reader = quick_xml::NsReader::from_reader(xml);
    // Unlike legacy rules, x14 icon sets can exist only in the extension
    // list. Their xm:sqref follows the rules, not an attribute on the parent.
    let mut x14_group = false;
    let mut has_icons = false;
    let mut capture_range = false;
    let mut icon_groups = 0usize;
    let mut icon_ranges = Vec::new();
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut ranges = Vec::<MergeRange>::new();
    let mut builder = None::<ConditionalRuleBuilder>;
    let mut formula = String::new();
    let mut capture_formula = false;
    let mut output = Vec::new();
    let mut extended_bars = HashMap::<String, ExtendedDataBar>::new();
    let mut extended_rule = None::<(String, ExtendedDataBar)>;
    let mut capture_id = false;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX conditional-format event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) if stack.iter().any(|item| item == "extLst") => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                let ns = reader.resolver().resolve_element(start.name()).0;
                match (stack.len(), name.as_str(), ns) {
                    (4, "conditionalFormatting", ResolveResult::Bound(Namespace(X14)))
                        if stack[0] == "worksheet"
                            && stack[1] == "extLst"
                            && stack[2] == "ext"
                            && stack[3] == "conditionalFormattings" =>
                    {
                        x14_group = true;
                    }
                    (5, "cfRule", ResolveResult::Bound(Namespace(X14))) if x14_group => {
                        has_icons |= attribute(&start, b"type").as_deref() == Some("iconSet");
                    }
                    (5, "sqref", ResolveResult::Bound(Namespace(XM))) if has_icons => {
                        capture_range = true
                    }
                    _ => {}
                }
                extended_data_bar_event(&start, &name, &stack, palette, &mut extended_rule);
                capture_id = name == "id" && builder.is_some();
                stack.push(name);
            }
            Event::Empty(start) if stack.iter().any(|item| item == "extLst") => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                extended_data_bar_event(&start, &name, &stack, palette, &mut extended_rule);
            }
            Event::Text(text) if capture_range && stack.len() == 6 => {
                // Bound the worksheet-level diagnostic, repeated on its pages.
                if icon_ranges.len() < 8 {
                    for range in decode_xlsx_text(&text, "conditional-format range")?
                        .split_whitespace()
                        .filter_map(parse_merge_range)
                        .take(8 - icon_ranges.len())
                    {
                        icon_ranges.push(cell_range_reference(range));
                    }
                }
            }
            Event::Text(text) if capture_id => {
                if let Some(builder) = builder.as_mut() {
                    builder
                        .extension_id
                        .push_str(decode_xlsx_text(&text, "conditional-format id")?.trim());
                }
            }
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if !stack.iter().any(|item| item == "extLst") {
                    conditional_rule_event(
                        &start,
                        &name,
                        palette,
                        &mut ranges,
                        &mut builder,
                        &mut formula,
                        &mut capture_formula,
                    );
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if !stack.iter().any(|item| item == "extLst") {
                    conditional_rule_event(
                        &start,
                        &name,
                        palette,
                        &mut ranges,
                        &mut builder,
                        &mut formula,
                        &mut capture_formula,
                    );
                    // Rules without a formula, such as `duplicateValues`,
                    // have no children.
                    if name == "cfRule"
                        && let Some(builder) = builder.take()
                    {
                        output.push((
                            finish_conditional_rule(builder, ranges.clone()),
                            String::new(),
                        ));
                    }
                }
            }
            Event::Text(text) if capture_formula && !stack.iter().any(|item| item == "extLst") => {
                formula.push_str(&decode_xlsx_text(&text, "conditional-format formula")?);
            }
            Event::GeneralRef(reference)
                if capture_formula && !stack.iter().any(|item| item == "extLst") =>
            {
                formula.push_str(&decode_xlsx_reference(
                    &reference,
                    "conditional-format formula",
                )?);
            }
            Event::End(end) => {
                capture_id = false;
                if stack.len() == 6 {
                    capture_range = false;
                }
                if x14_group && stack.len() == 5 {
                    icon_groups += usize::from(has_icons);
                    x14_group = false;
                    has_icons = false;
                }
                if stack.iter().any(|item| item == "extLst")
                    && local_name(end.name().as_ref()) == b"cfRule"
                    && let Some((id, bar)) = extended_rule.take()
                {
                    extended_bars.insert(id, bar);
                }
                if !stack.iter().any(|item| item == "extLst") {
                    match local_name(end.name().as_ref()) {
                        b"formula" => {
                            if let Some(builder) = builder.as_mut() {
                                builder.formulas.push(std::mem::take(&mut formula));
                            }
                            capture_formula = false;
                        }
                        b"cfRule" => {
                            if let Some(builder) = builder.take() {
                                let id = builder.extension_id.clone();
                                output.push((finish_conditional_rule(builder, ranges.clone()), id));
                            }
                        }
                        b"conditionalFormatting" => ranges.clear(),
                        _ => {}
                    }
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if icon_groups > 0 {
        let examples = if icon_ranges.is_empty() {
            String::new()
        } else {
            format!(" (including {})", icon_ranges.join(", "))
        };
        warnings.push(format!("XLSX worksheet has {icon_groups} conditional-format group(s) with x14 iconSet rules{examples}; extended icon rules were not applied"));
    }
    for (rule, id) in &mut output {
        if let ConditionalRuleKind::DataBar {
            minimum_length,
            maximum_length,
            look,
            ..
        } = &mut rule.kind
            && let Some(extended) = extended_bars.get(id.as_str())
        {
            *minimum_length = extended.minimum_length;
            *maximum_length = extended.maximum_length;
            *look = extended.look.clone();
        }
    }
    let mut output = output.into_iter().map(|(rule, _)| rule).collect::<Vec<_>>();
    output.sort_by_key(|rule| rule.priority);
    Ok(output)
}

/// Read `x14:cfRule type="dataBar"` and its `x14:dataBar` in a worksheet's
/// extension list.
fn extended_data_bar_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    palette: &Palette,
    rule: &mut Option<(String, ExtendedDataBar)>,
) {
    let color = || palette.color(start);
    match name {
        "cfRule" if stack.iter().any(|item| item == "conditionalFormatting") => {
            *rule = (attribute(start, b"type").as_deref() == Some("dataBar")).then(|| {
                (
                    attribute(start, b"id").unwrap_or_default(),
                    ExtendedDataBar {
                        minimum_length: 0.1,
                        maximum_length: 0.9,
                        look: DataBarLook::default(),
                    },
                )
            });
        }
        "dataBar" => {
            if let Some((_, bar)) = rule.as_mut() {
                bar.minimum_length =
                    (parse_f64(attribute(start, b"minLength"), 10.0) / 100.0).clamp(0.0, 1.0);
                bar.maximum_length =
                    (parse_f64(attribute(start, b"maxLength"), 90.0) / 100.0).clamp(0.0, 1.0);
                bar.look.gradient = attribute(start, b"gradient")
                    .is_none_or(|value| value != "0" && value != "false");
                bar.look.axis = attribute(start, b"axisPosition").as_deref() != Some("none");
            }
        }
        "negativeFillColor" => {
            if let Some((_, bar)) = rule.as_mut() {
                bar.look.negative_color = color();
            }
        }
        "axisColor" => {
            if let Some((_, bar)) = rule.as_mut()
                && let Some(value) = color()
            {
                bar.look.axis_color = value;
            }
        }
        _ => {}
    }
}

fn parse_manual_page_breaks(xml: &[u8], max_events: usize) -> Result<(Vec<usize>, Vec<usize>)> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut row_breaks = Vec::new();
    let mut column_breaks = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX page-break event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "brk" {
                    append_manual_page_break(&start, &stack, &mut row_breaks, &mut column_breaks);
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                if local_name(start.name().as_ref()) == b"brk" {
                    append_manual_page_break(&start, &stack, &mut row_breaks, &mut column_breaks);
                }
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    row_breaks.sort_unstable();
    row_breaks.dedup();
    column_breaks.sort_unstable();
    column_breaks.dedup();
    Ok((row_breaks, column_breaks))
}

fn parse_print_setup(xml: &[u8], max_events: usize) -> Result<PrintSetup> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut setup = PrintSetup::default();
    let mut landscape = false;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "XLSX print-setup event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"pageSetup" => {
                    setup.over_then_down =
                        attribute(&start, b"pageOrder").as_deref() == Some("overThenDown");
                    setup.enabled = true;
                    let paper_size = parse_i64(attribute(&start, b"paperSize"), 1).max(1) as u32;
                    (setup.paper_width, setup.paper_height) = excel_paper_size(paper_size);
                    // A custom paper size, which Excel writes as a measure
                    // with its unit, wins over the paper code.
                    if let (Some(width), Some(height)) = (
                        attribute(&start, b"paperWidth").and_then(|value| measure_points(&value)),
                        attribute(&start, b"paperHeight").and_then(|value| measure_points(&value)),
                    ) {
                        (setup.paper_width, setup.paper_height) = (width, height);
                    }
                    landscape = attribute(&start, b"orientation").as_deref() == Some("landscape");
                    setup.fit_to_width = attribute(&start, b"fitToWidth")
                        .map(|value| parse_i64(Some(value), 1).max(0) as usize);
                    setup.fit_to_height = attribute(&start, b"fitToHeight")
                        .map(|value| parse_i64(Some(value), 1).max(0) as usize);
                    setup.scale =
                        (parse_f64(attribute(&start, b"scale"), 100.0) / 100.0).clamp(0.1, 4.0);
                    setup.comments_at_end =
                        attribute(&start, b"cellComments").as_deref() == Some("atEnd");
                    if attribute(&start, b"useFirstPageNumber")
                        .is_some_and(|value| value == "1" || value == "true")
                    {
                        setup.first_page_number =
                            Some(parse_i64(attribute(&start, b"firstPageNumber"), 1));
                    }
                }
                b"pageMargins" => {
                    setup.margin_left = parse_f64(attribute(&start, b"left"), 0.7).max(0.0) * 72.0;
                    setup.margin_right =
                        parse_f64(attribute(&start, b"right"), 0.7).max(0.0) * 72.0;
                    setup.margin_top = parse_f64(attribute(&start, b"top"), 0.75).max(0.0) * 72.0;
                    setup.margin_bottom =
                        parse_f64(attribute(&start, b"bottom"), 0.75).max(0.0) * 72.0;
                    setup.margin_header =
                        parse_f64(attribute(&start, b"header"), 0.3).max(0.0) * 72.0;
                    setup.margin_footer =
                        parse_f64(attribute(&start, b"footer"), 0.3).max(0.0) * 72.0;
                }
                b"pageSetUpPr" => {
                    setup.fit_to_page = attribute(&start, b"fitToPage")
                        .map(|value| value == "1" || value == "true");
                }
                b"printOptions" => {
                    setup.center_horizontal = attribute(&start, b"horizontalCentered")
                        .is_some_and(|value| value == "1" || value == "true");
                    setup.center_vertical = attribute(&start, b"verticalCentered")
                        .is_some_and(|value| value == "1" || value == "true");
                    setup.grid_lines = attribute(&start, b"gridLines")
                        .is_some_and(|value| value == "1" || value == "true");
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if landscape {
        std::mem::swap(&mut setup.paper_width, &mut setup.paper_height);
    }
    Ok(setup)
}

/// A positive universal measure, such as `210mm` or `8.5in`, in points.
fn measure_points(value: &str) -> Option<f64> {
    let value = value.trim();
    let split = value.find(|character: char| character.is_ascii_alphabetic())?;
    let number = value[..split].trim().parse::<f64>().ok()?;
    let points = number
        * match &value[split..] {
            "mm" => 72.0 / 25.4,
            "cm" => 72.0 / 2.54,
            "in" => 72.0,
            "pt" => 1.0,
            "pc" | "pi" => 12.0,
            _ => return None,
        };
    (points.is_finite() && points > 0.0).then_some(points)
}

fn excel_paper_size(paper_size: u32) -> (f64, f64) {
    match paper_size {
        5 => (612.0, 1_008.0),
        8 => (841.89, 1_190.55),
        9 => (595.28, 841.89),
        11 => (419.53, 595.28),
        13 => (612.0, 936.0),
        _ => (612.0, 792.0),
    }
}

fn append_manual_page_break(
    start: &quick_xml::events::BytesStart<'_>,
    stack: &[String],
    row_breaks: &mut Vec<usize>,
    column_breaks: &mut Vec<usize>,
) {
    if attribute(start, b"man").is_some_and(|value| value != "1" && value != "true") {
        return;
    }
    let id = parse_i64(attribute(start, b"id"), 0).max(0) as usize;
    if id == 0 {
        return;
    }
    if stack.iter().any(|item| item == "rowBreaks") {
        row_breaks.push(id);
    } else if stack.iter().any(|item| item == "colBreaks") {
        column_breaks.push(id);
    }
}

fn conditional_rule_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    palette: &Palette,
    ranges: &mut Vec<MergeRange>,
    builder: &mut Option<ConditionalRuleBuilder>,
    formula: &mut String,
    capture_formula: &mut bool,
) {
    let on =
        |name: &[u8]| attribute(start, name).is_some_and(|value| value == "1" || value == "true");
    match name {
        "conditionalFormatting" => {
            *ranges = attribute(start, b"sqref")
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(parse_merge_range)
                .collect();
        }
        "cfRule" => {
            *builder = Some(ConditionalRuleBuilder {
                rule_type: attribute(start, b"type").unwrap_or_default(),
                operator: attribute(start, b"operator").unwrap_or_default(),
                text: attribute(start, b"text").unwrap_or_default(),
                differential_style_id: attribute(start, b"dxfId")
                    .and_then(|value| value.parse().ok()),
                priority: parse_i64(attribute(start, b"priority"), i64::MAX).max(0) as usize,
                stop_if_true: on(b"stopIfTrue"),
                rank: parse_i64(attribute(start, b"rank"), 10).max(0) as usize,
                percent: on(b"percent"),
                bottom: on(b"bottom"),
                above_average: attribute(start, b"aboveAverage")
                    .is_none_or(|value| value != "0" && value != "false"),
                equal_average: on(b"equalAverage"),
                deviations: parse_f64(attribute(start, b"stdDev"), 0.0),
                ..ConditionalRuleBuilder::default()
            });
        }
        "formula" if builder.is_some() => {
            formula.clear();
            *capture_formula = true;
        }
        "cfvo" => {
            if let Some(builder) = builder.as_mut() {
                builder.thresholds.push(ConditionalThreshold {
                    kind: attribute(start, b"type").unwrap_or_else(|| "num".into()),
                    value: attribute(start, b"val").and_then(|value| value.parse().ok()),
                    greater_or_equal: attribute(start, b"gte")
                        .is_none_or(|value| value != "0" && value != "false"),
                });
            }
        }
        "iconSet" => {
            if let Some(builder) = builder.as_mut() {
                builder.icon_set =
                    attribute(start, b"iconSet").unwrap_or_else(|| "3TrafficLights1".into());
                builder.show_value = attribute(start, b"showValue")
                    .is_none_or(|value| value != "0" && value != "false");
                builder.reverse = attribute(start, b"reverse")
                    .is_some_and(|value| value == "1" || value == "true");
            }
        }
        "dataBar" => {
            if let Some(builder) = builder.as_mut() {
                builder.minimum_length = parse_f64(attribute(start, b"minLength"), 10.0) / 100.0;
                builder.maximum_length = parse_f64(attribute(start, b"maxLength"), 90.0) / 100.0;
            }
        }
        "color" => {
            if let Some(builder) = builder.as_mut()
                && let Some(color) = palette.color(start)
            {
                builder.colors.push(color);
            }
        }
        _ => {}
    }
}

fn finish_conditional_rule(
    builder: ConditionalRuleBuilder,
    ranges: Vec<MergeRange>,
) -> ConditionalRule {
    let kind = match builder.rule_type.as_str() {
        "cellIs" => ConditionalRuleKind::CellIs {
            operator: builder.operator,
            formulas: builder.formulas,
            differential_style_id: builder.differential_style_id,
        },
        "colorScale" if builder.colors.len() >= 2 => ConditionalRuleKind::ColorScale {
            thresholds: builder.thresholds,
            colors: builder.colors,
        },
        "dataBar" if !builder.colors.is_empty() => ConditionalRuleKind::DataBar {
            thresholds: builder.thresholds,
            color: builder.colors[0].clone(),
            minimum_length: builder.minimum_length.clamp(0.0, 1.0),
            maximum_length: builder.maximum_length.clamp(0.0, 1.0),
            look: DataBarLook::default(),
        },
        "containsBlanks" => ConditionalRuleKind::ContainsBlanks {
            invert: false,
            differential_style_id: builder.differential_style_id,
        },
        "notContainsBlanks" => ConditionalRuleKind::ContainsBlanks {
            invert: true,
            differential_style_id: builder.differential_style_id,
        },
        "containsText" | "notContainsText" => ConditionalRuleKind::ContainsText {
            text: builder.text,
            invert: builder.rule_type == "notContainsText",
            differential_style_id: builder.differential_style_id,
        },
        // Excel writes the formula of these beside their type.
        "expression" | "beginsWith" | "endsWith" | "containsErrors" | "notContainsErrors"
        | "timePeriod"
            if !builder.formulas.is_empty() =>
        {
            ConditionalRuleKind::Expression {
                formula: builder.formulas[0].clone(),
                differential_style_id: builder.differential_style_id,
            }
        }
        "duplicateValues" | "uniqueValues" => ConditionalRuleKind::Duplicates {
            unique: builder.rule_type == "uniqueValues",
            differential_style_id: builder.differential_style_id,
        },
        "top10" => ConditionalRuleKind::Top {
            rank: builder.rank,
            percent: builder.percent,
            bottom: builder.bottom,
            differential_style_id: builder.differential_style_id,
        },
        "aboveAverage" => ConditionalRuleKind::Average {
            above: builder.above_average,
            equal: builder.equal_average,
            deviations: builder.deviations,
            differential_style_id: builder.differential_style_id,
        },
        "iconSet" if icon_count(&builder.icon_set).is_some() => ConditionalRuleKind::IconSet {
            set: builder.icon_set,
            thresholds: builder.thresholds,
            show_value: builder.show_value,
            reverse: builder.reverse,
        },
        "iconSet" => ConditionalRuleKind::Unsupported(format!("iconSet {}", builder.icon_set)),
        _ => ConditionalRuleKind::Unsupported(builder.rule_type),
    };
    ConditionalRule {
        ranges,
        priority: builder.priority,
        stop_if_true: builder.stop_if_true,
        kind,
    }
}

fn apply_sheet_format(start: &quick_xml::events::BytesStart<'_>, sheet: &mut Sheet) {
    let positive = |name: &[u8]| {
        attribute(start, name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    if let Some(width) = positive(b"defaultColWidth") {
        sheet.default_column_width = column_width_to_points(width.min(255.0), sheet.digit_width);
        sheet.default_column_digits = Some(width.min(255.0));
    }
    if let Some(height) = positive(b"defaultRowHeight") {
        sheet.default_row_height = height.min(409.5);
    }
    sheet.heights_are_stored = attribute(start, b"dyDescent").is_some();
}

fn apply_row(start: &quick_xml::events::BytesStart<'_>, row: usize, sheet: &mut Sheet) {
    if let Some(height) = attribute(start, b"ht").and_then(|value| value.parse::<f64>().ok()) {
        sheet.row_heights.insert(row, height.max(0.0));
    }
    if attribute(start, b"hidden").is_some_and(|value| value == "1" || value == "true") {
        sheet.hidden_rows.insert(row);
    }
    if attribute(start, b"customFormat").is_some_and(|value| value == "1" || value == "true") {
        let style = parse_i64(attribute(start, b"s"), 0).max(0) as usize;
        sheet.row_styles.insert(row, style);
    }
}

fn apply_column(start: &quick_xml::events::BytesStart<'_>, sheet: &mut Sheet) {
    let minimum = parse_i64(attribute(start, b"min"), 1).max(1) as usize;
    let maximum = parse_i64(attribute(start, b"max"), minimum as i64).max(minimum as i64) as usize;
    let digits = attribute(start, b"width").and_then(|value| value.parse::<f64>().ok());
    let width = digits.map_or(sheet.default_column_width, |width| {
        column_width_to_points(width, sheet.digit_width)
    });
    let hidden = attribute(start, b"hidden").is_some_and(|value| value == "1" || value == "true");
    let style = parse_i64(attribute(start, b"style"), 0).max(0) as usize;
    for column in minimum..=maximum.min(16_384) {
        if style > 0 {
            sheet.column_styles.insert(column, style);
        }
        sheet.column_widths.insert(column, width);
        if let Some(digits) = digits.filter(|digits| (0.0..=255.0).contains(digits)) {
            sheet.column_digits.insert(column, digits);
        }
        if hidden {
            sheet.hidden_columns.insert(column);
        }
    }
}

fn resolve_cell_value(
    raw: &str,
    data_type: &str,
    style_id: usize,
    shared_strings: &[Arc<str>],
    styles: &Styles,
) -> Arc<str> {
    let text = |text: Arc<str>| styles.format_shared_text(&text, styles.cell_style(style_id));
    match data_type {
        // A cached formula string can be an ID, not a formatted number.
        "str" | "inlineStr" => text(shown_text(raw).into()),
        "s" => raw
            .parse::<usize>()
            .ok()
            .and_then(|index| shared_strings.get(index))
            .map_or_else(|| raw.into(), |shared| text(Arc::clone(shared))),
        "b" => match raw {
            "1" => "TRUE".into(),
            "0" => "FALSE".into(),
            _ => raw.into(),
        },
        // Excel stores the error as it shows it, `#DIV/0!`; only add the
        // hash when a writer left it off.
        "e" if raw.starts_with('#') => raw.into(),
        "e" => format!("#{raw}").into(),
        _ => styles.format_value(raw, styles.cell_style(style_id)).into(),
    }
}

fn conditional_rule_bounds(
    rule: &ConditionalRule,
    cells: &BTreeMap<(usize, usize), Cell>,
) -> Option<(f64, f64)> {
    if !matches!(
        rule.kind,
        ConditionalRuleKind::ColorScale { .. }
            | ConditionalRuleKind::DataBar { .. }
            | ConditionalRuleKind::IconSet { .. }
    ) {
        return None;
    }
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    for ((row, column), cell) in cells {
        if conditional_ranges_contain(&rule.ranges, *row, *column)
            && let Ok(value) = cell.raw_value.parse::<f64>()
        {
            minimum = minimum.min(value);
            maximum = maximum.max(value);
        }
    }
    (minimum.is_finite() && maximum.is_finite()).then_some((minimum, maximum))
}

#[allow(clippy::too_many_arguments)]
fn applied_conditional_style(
    row: usize,
    column: usize,
    cell: &Cell,
    rules: &[ConditionalRule],
    bounds: &[Option<(f64, f64)>],
    styles: &Styles,
    conditional_matches: &[Option<HashSet<(usize, usize)>>],
) -> AppliedConditionalStyle {
    let mut applied = AppliedConditionalStyle::default();
    let numeric_value = cell.raw_value.parse::<f64>().ok();
    for (index, rule) in rules.iter().enumerate() {
        if !conditional_ranges_contain(&rule.ranges, row, column) {
            continue;
        }
        let matched = match &rule.kind {
            ConditionalRuleKind::ColorScale { thresholds, colors } => {
                if let (Some(value), Some((minimum, maximum))) = (numeric_value, bounds[index]) {
                    applied.fill.get_or_insert_with(|| {
                        conditional_scale_color(value, minimum, maximum, thresholds, colors)
                    });
                    true
                } else {
                    false
                }
            }
            ConditionalRuleKind::DataBar {
                thresholds,
                color,
                minimum_length,
                maximum_length,
                look,
            } => {
                if let (Some(value), Some((minimum, maximum))) = (numeric_value, bounds[index]) {
                    let lower =
                        conditional_threshold_value(thresholds.first(), minimum, maximum, minimum);
                    let upper =
                        conditional_threshold_value(thresholds.get(1), minimum, maximum, maximum);
                    let denominator = (upper - lower).abs();
                    let value_position = if denominator <= 1e-15 {
                        1.0
                    } else {
                        ((value - lower) / (upper - lower)).clamp(0.0, 1.0)
                    };
                    let (zero_position, value_position) = if !look.axis {
                        (
                            0.0,
                            minimum_length + value_position * (maximum_length - minimum_length),
                        )
                    } else if lower < 0.0 && upper > 0.0 {
                        ((-lower / (upper - lower)).clamp(0.0, 1.0), value_position)
                    } else if upper <= 0.0 {
                        (
                            1.0,
                            1.0 - (minimum_length
                                + (1.0 - value_position) * (maximum_length - minimum_length)),
                        )
                    } else {
                        (
                            0.0,
                            minimum_length + value_position * (maximum_length - minimum_length),
                        )
                    };
                    let negative = look.axis && value < 0.0;
                    applied.data_bar = Some(AppliedDataBar {
                        start: zero_position,
                        end: value_position,
                        color: look
                            .negative_color
                            .clone()
                            .filter(|_| negative)
                            .unwrap_or_else(|| color.clone()),
                        gradient: look.gradient,
                        axis: (look.axis && lower < 0.0 && upper > 0.0)
                            .then(|| (zero_position, look.axis_color.clone())),
                    });
                    true
                } else {
                    false
                }
            }
            ConditionalRuleKind::ContainsBlanks {
                invert,
                differential_style_id,
            } => {
                let blank = cell.value.trim().is_empty();
                let matched = if *invert { !blank } else { blank };
                if matched {
                    apply_conditional_differential_style(
                        &mut applied,
                        *differential_style_id,
                        styles,
                    );
                }
                matched
            }
            ConditionalRuleKind::ContainsText {
                text,
                invert,
                differential_style_id,
            } => {
                let contains = cell.value.to_lowercase().contains(&text.to_lowercase());
                let matched = if *invert { !contains } else { contains };
                if matched {
                    apply_conditional_differential_style(
                        &mut applied,
                        *differential_style_id,
                        styles,
                    );
                }
                matched
            }
            ConditionalRuleKind::CellIs {
                differential_style_id,
                ..
            }
            | ConditionalRuleKind::Expression {
                differential_style_id,
                ..
            }
            | ConditionalRuleKind::Duplicates {
                differential_style_id,
                ..
            }
            | ConditionalRuleKind::Top {
                differential_style_id,
                ..
            }
            | ConditionalRuleKind::Average {
                differential_style_id,
                ..
            } => {
                let matched = conditional_matches
                    .get(index)
                    .and_then(Option::as_ref)
                    .is_some_and(|positions| positions.contains(&(row, column)));
                if matched {
                    apply_conditional_differential_style(
                        &mut applied,
                        *differential_style_id,
                        styles,
                    );
                }
                matched
            }
            ConditionalRuleKind::IconSet {
                set,
                thresholds,
                show_value,
                reverse,
            } => {
                if let (Some(value), Some((minimum, maximum)), Some(count)) =
                    (numeric_value, bounds[index], icon_count(set))
                {
                    // The first threshold is the bottom of the lowest band;
                    // each one after it starts the next band.
                    let band = thresholds
                        .iter()
                        .take(count)
                        .skip(1)
                        .take_while(|threshold| {
                            let limit =
                                conditional_threshold_value(Some(threshold), minimum, maximum, 0.0);
                            if threshold.greater_or_equal {
                                value >= limit
                            } else {
                                value > limit
                            }
                        })
                        .count();
                    let band = if *reverse { count - 1 - band } else { band };
                    applied.icon = Some((set.clone(), band));
                    applied.hide_value = !*show_value;
                    true
                } else {
                    false
                }
            }
            ConditionalRuleKind::Unsupported(_) => false,
        };
        if matched && rule.stop_if_true {
            break;
        }
    }
    applied
}

fn apply_conditional_differential_style(
    applied: &mut AppliedConditionalStyle,
    differential_style_id: Option<usize>,
    styles: &Styles,
) {
    let Some(style) =
        differential_style_id.and_then(|style_id| styles.differential_styles.get(style_id))
    else {
        return;
    };
    // Rules come in order of priority; where two set the same property, the
    // first one wins.
    if applied.fill.is_none() {
        applied.fill.clone_from(&style.fill);
    }
    if applied.border.is_none() {
        applied.border.clone_from(&style.border);
    }
    if applied.font_color.is_none() {
        applied.font_color.clone_from(&style.text);
    }
    applied.bold = applied.bold.or(style.bold);
    applied.italic = applied.italic.or(style.italic);
    applied.underline = applied.underline.or(style.underline);
    applied.strike = applied.strike.or(style.strike);
}

fn conditional_ranges_contain(ranges: &[MergeRange], row: usize, column: usize) -> bool {
    ranges.iter().any(|range| {
        row >= range.start_row
            && row <= range.end_row
            && column >= range.start_column
            && column <= range.end_column
    })
}

fn conditional_threshold_value(
    threshold: Option<&ConditionalThreshold>,
    minimum: f64,
    maximum: f64,
    fallback: f64,
) -> f64 {
    let Some(threshold) = threshold else {
        return fallback;
    };
    match threshold.kind.as_str() {
        "min" | "autoMin" => minimum,
        "max" | "autoMax" => maximum,
        "percent" | "percentile" => {
            minimum + (maximum - minimum) * threshold.value.unwrap_or(0.0) / 100.0
        }
        _ => threshold.value.unwrap_or(fallback),
    }
}

fn conditional_scale_color(
    value: f64,
    minimum: f64,
    maximum: f64,
    thresholds: &[ConditionalThreshold],
    colors: &[String],
) -> String {
    let first = conditional_threshold_value(thresholds.first(), minimum, maximum, minimum);
    let last = conditional_threshold_value(
        thresholds.get(colors.len().saturating_sub(1)),
        minimum,
        maximum,
        maximum,
    );
    if colors.len() >= 3 {
        let middle =
            conditional_threshold_value(thresholds.get(1), minimum, maximum, (first + last) * 0.5);
        if value <= middle {
            return interpolate_hex_color(
                &colors[0],
                &colors[1],
                normalized_between(value, first, middle),
            );
        }
        return interpolate_hex_color(
            &colors[1],
            &colors[2],
            normalized_between(value, middle, last),
        );
    }
    interpolate_hex_color(
        &colors[0],
        &colors[1],
        normalized_between(value, first, last),
    )
}

fn normalized_between(value: f64, first: f64, second: f64) -> f64 {
    if (second - first).abs() <= 1e-15 {
        0.0
    } else {
        ((value - first) / (second - first)).clamp(0.0, 1.0)
    }
}

fn interpolate_hex_color(first: &str, second: &str, ratio: f64) -> String {
    let parse = |color: &str| {
        let color = color.trim_start_matches('#');
        (color.len() == 6).then(|| {
            [
                u8::from_str_radix(&color[0..2], 16).unwrap_or(0),
                u8::from_str_radix(&color[2..4], 16).unwrap_or(0),
                u8::from_str_radix(&color[4..6], 16).unwrap_or(0),
            ]
        })
    };
    let first = parse(first).unwrap_or([0, 0, 0]);
    let second = parse(second).unwrap_or(first);
    let ratio = ratio.clamp(0.0, 1.0);
    let mixed: [u8; 3] = std::array::from_fn(|index| {
        (f64::from(first[index]) + (f64::from(second[index]) - f64::from(first[index])) * ratio)
            .round() as u8
    });
    format!("#{:02X}{:02X}{:02X}", mixed[0], mixed[1], mixed[2])
}

struct PrintRegion {
    range: MergeRange,
    scale: f64,
    /// Sheet-local output index of the page directly below in this print area.
    below: Option<usize>,
}

/// At most one adjacent row region ahead per column stripe. Keep the original sheet-space
/// positions and clip; never scan all the merges again for each page.
#[derive(Default)]
struct MergeContinuation {
    text: Vec<Node>,
    clips: Vec<crate::ir::ClipPath>,
}

/// Whether Excel prints a sheet as a job of its own, whose pages count from 1.
/// The settings of the printer tell, a Windows `DEVMODEW`: in 75 workbooks it
/// did so for those that say nothing of colour matching, and for no others.
fn starts_print_job<R: Read + Seek>(
    package: &mut ZipPackage<R>,
    relationships: &Relationships,
    sheet_part: &str,
) -> bool {
    const FIELDS: std::ops::Range<usize> = 72..76;
    const COLOR_MATCHING: u32 = 0x0080_0000 | 0x0100_0000;
    let part = relationships
        .ids_of_type("/printerSettings")
        .find_map(|(id, _)| relationships.target(id, sheet_part));
    let Some(part) = part else {
        return false;
    };
    let settings = package.read_optional_limited(&part, 1 << 20).ok().flatten();
    let fields = settings
        .as_deref()
        .and_then(|settings| settings.get(FIELDS)?.try_into().ok())
        .map_or(0, u32::from_le_bytes);
    fields != 0 && fields & COLOR_MATCHING == 0
}

impl Sheet {
    /// The number `&P` prints on the first page, `next` where the sheet has
    /// none of its own. A sheet that also prints how many pages there are
    /// counts its own, since those of the workbook are not known yet.
    fn number_pages(&mut self, next: i64) -> i64 {
        let next = if self.header_footer.counts_pages() {
            1
        } else {
            next
        };
        *self.print_setup.first_page_number.get_or_insert(next)
    }

    /// Give columns, rows and drawings the size Excel prints them in.
    fn add_table(&mut self, xml: &[u8], styles: &Styles, max_events: usize) -> Result<()> {
        let range = |value: &str| {
            let range = parse_merge_range(value).or_else(|| {
                let (row, column) = parse_cell_reference(value)?;
                Some(MergeRange {
                    start_row: row,
                    start_column: column,
                    end_row: row,
                    end_column: column,
                })
            })?;
            Some((
                (range.start_row, range.start_column),
                (range.end_row, range.end_column),
            ))
        };
        let table = Table::parse(
            xml,
            &styles.table_styles,
            &styles.palette,
            range,
            max_events,
        )?;
        let Some(mut table) = table else {
            return Ok(());
        };
        table.hide_rows(self.hidden_rows.iter().copied());
        // Its empty cells show the style too, where the file leaves them out.
        let rows = table.first.0..=table.last.0.min(self.max_row);
        let columns = table.first.1..=table.last.1;
        if rows.clone().count().saturating_mul(columns.clone().count()) <= MAX_TABLE_CELLS {
            for row in rows {
                for column in columns.clone() {
                    self.cells.entry((row, column)).or_insert_with(|| Cell {
                        row,
                        column,
                        ..Cell::default()
                    });
                }
            }
            self.max_column = self.max_column.max(table.last.1);
        }
        self.tables.push(table);
        Ok(())
    }

    fn shows_grid(&self) -> bool {
        if self.print_setup.enabled {
            self.print_setup.grid_lines
        } else {
            self.show_grid_lines
        }
    }

    /// Add the cells that the file leaves out where the style of their row, or
    /// else of their column, has a colour or lines.
    fn show_formats(&mut self, styles: &Styles, drawings: &[DrawingObject]) -> Result<()> {
        // White shows only where it covers the gridlines or the background.
        let white = self.shows_grid() || !self.background_relationship.is_empty();
        let visible = |style: &usize| {
            let style = styles.cell_style(*style);
            styles
                .fill(style.fill_id)
                .is_some_and(|fill| white || !fill.eq_ignore_ascii_case("#FFFFFF"))
                || styles.uneven_fills.contains_key(&style.fill_id)
                || styles.border(style.border_id).sides() != [false; 4]
        };
        if !self
            .column_styles
            .values()
            .chain(self.row_styles.values())
            .any(visible)
        {
            return Ok(());
        }
        let (drawing_row, drawing_column) = self.drawing_extent(drawings);
        let (mut rows, mut columns) = (
            self.max_row.max(drawing_row),
            self.max_column.max(drawing_column),
        );
        for area in &self.print_areas {
            if area.end_row < MAX_SHEET_ROW {
                rows = rows.max(area.end_row);
            }
            if area.end_column < MAX_SHEET_COLUMN {
                columns = columns.max(area.end_column);
            }
        }
        let of_columns = self
            .column_styles
            .range(..=columns)
            .filter(|(_, style)| visible(style))
            .map(|(column, style)| (*column, *style))
            .collect::<Vec<_>>();
        let mut added = Vec::new();
        'rows: for row in 1..=rows {
            let whole = self
                .row_styles
                .get(&row)
                .map(|style| (*style, visible(style)));
            let formats: Box<dyn Iterator<Item = (usize, usize)>> = match whole {
                Some((_, false)) => continue,
                Some((style, true)) => Box::new((1..=columns).map(move |column| (column, style))),
                None => Box::new(of_columns.iter().copied()),
            };
            for (column, style_id) in formats {
                let position = (row, column);
                if self.cells.contains_key(&position) || self.plain_cells.contains(&position) {
                    continue;
                }
                if added.len() >= MAX_TABLE_CELLS {
                    self.warnings.push(format!(
                        "worksheet {}: the formats of whole rows and columns are drawn for the first {MAX_TABLE_CELLS} empty cells only",
                        self.name
                    ));
                    break 'rows;
                }
                added.push(position);
                self.cells.insert(
                    position,
                    Cell {
                        row,
                        column,
                        style_id,
                        ..Cell::default()
                    },
                );
            }
        }
        // A merged range looks as the cells that the file has for it.
        let merged = merged_populated_cells(&self.merges, &self.cells, true)?;
        for position in added {
            if merged.contains(&position) {
                self.cells.remove(&position);
            }
        }
        Ok(())
    }

    /// What an accounting format shows at the left of a cell, given the text
    /// at its right.
    fn lead(
        text: &Node,
        (left, fill, right): (&str, char, &str),
        font: &FontStyle,
        [x, _, width, _]: [f64; 4],
    ) -> Option<Node> {
        let mut shown = left.to_owned();
        if fill != ' ' {
            let free = width - 6.0 - font.width(left) - font.width(right);
            let one = font.width(&fill.to_string()).max(0.5);
            shown.extend(std::iter::repeat_n(fill, (free / one).max(0.0) as usize));
        }
        if shown.trim().is_empty() {
            return None;
        }
        let mut lead = text.clone();
        if let Node::Text {
            id,
            x: at,
            anchor,
            runs,
            ..
        } = &mut lead
        {
            *id = id.replacen("cell-text", "cell-lead", 1);
            *at = x + 3.0;
            *anchor = TextAnchor::Start;
            runs.truncate(1);
            let run = runs.first_mut()?;
            run.target_advance = font
                .target_advance(&shown)
                .map(|advance| advance * run.font_size / font.size);
            run.text = shown;
        }
        Some(lead)
    }

    fn table_look(&self, row: usize, column: usize) -> Look {
        self.tables
            .iter()
            .find_map(|table| table.look(row, column))
            .unwrap_or_default()
    }

    /// Without a print area, Excel prints the columns that the text of the
    /// last cells runs into as well, as long as they fit the page here.
    fn widen_for_text(&mut self, styles: &Styles) {
        if !self.print_areas.is_empty() {
            return;
        }
        let indent_step = 3.0 * styles.font(0).size * text_advance_factor(' ');
        let mut total = 0.0;
        let mut starts = vec![0.0; self.max_column + 1];
        for (column, start) in starts.iter_mut().enumerate().skip(1) {
            *start = total;
            total += self.column_width(column);
        }
        let mut reaching = Vec::new();
        let mut cells = self
            .cells
            .iter()
            .filter(|(_, cell)| !cell.value.is_empty())
            .peekable();
        while let Some((&(row, column), cell)) = cells.next() {
            let last = cells.peek().is_none_or(|((next, _), _)| *next != row);
            let style = styles.cell_style(cell.style_id);
            if !last
                || matches!(cell.data_type, "" | "n" | "b" | "e")
                || style.wrap_text
                || style.shrink_to_fit
                || style.center_continuous
                || style.rotation == STACKED_TEXT
                || self.hidden_rows.contains(&row)
                || self.hidden_columns.contains(&column)
            {
                continue;
            }
            let font = styles.font(style.font_id);
            let (width, height) = (self.column_width(column), self.row_height(row));
            let indent = f64::from(style.indent) * indent_step;
            let text = font.width(&cell.value);
            let anchor = style.anchor(false);
            let end = if let Some(angle) = text_angle(style.rotation) {
                let border = styles.border(style.border_id);
                let turned = TurnedText {
                    angle,
                    family: &font.family,
                    size: font.size,
                    width: text,
                    across: anchor,
                    upright: style.vertical.into(),
                    indents: (indent, indent),
                    slanted: slope(Some(angle)).is_some() && border.sides() != [false; 4],
                };
                turned.end([0.0, 0.0, width, height])
            } else {
                match anchor {
                    TextAnchor::Start => 1.5 + indent + text,
                    TextAnchor::Middle => (width + text) / 2.0,
                    TextAnchor::End => width,
                }
            };
            let over = end - (total - starts[column]);
            if over > 0.5 {
                reaching.push((over, row, column));
            }
        }
        reaching.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Merged cells keep their text.
        let Some((mut over, ..)) = reaching.into_iter().take(1_000).find(|(_, row, column)| {
            !self.merges.iter().any(|range| {
                (range.start_row..=range.end_row).contains(row)
                    && (range.start_column..=range.end_column).contains(column)
            })
        }) else {
            return;
        };
        let (limit, cells) = if self.fit_pages().is_some_and(|(wide, _)| wide > 0) {
            (f64::INFINITY, PRINT_PAGE_CELLS)
        } else if self.print_setup.enabled {
            let scale = self.print_setup.scale.max(0.01);
            (self.printable_size().0 / scale, PRINT_PAGE_CELLS)
        } else {
            (AUTO_TILE_POINTS, AUTO_TILE_CELLS)
        };
        while over > 0.5 && (self.max_column + 1) * self.max_row <= cells {
            let width = self.column_width(self.max_column + 1);
            total += width;
            if total > limit {
                break;
            }
            over -= width;
            self.max_column += 1;
        }
    }

    fn measure_for_print(&mut self, styles: &Styles, drawings: &mut [DrawingObject]) {
        if !self.print_setup.enabled {
            self.widen_for_text(styles);
            return;
        }
        let font = styles.font(0);
        let heights = self.row_heights.values().copied();
        let digits = self.column_digits.values().copied();
        let measure = measure(
            &font.family,
            font.size,
            self.default_row_height,
            heights,
            digits.chain(self.default_column_digits),
        );
        let columns = measure.digit / (self.digit_width * 0.75);
        self.default_column_width = self
            .default_column_digits
            .map_or(self.default_column_width * columns, |digits| {
                measure.column(digits)
            });
        for (column, width) in &mut self.column_widths {
            *width = self
                .column_digits
                .get(column)
                .map_or(*width * columns, |digits| measure.column(*digits));
        }
        let rows = measure.rows.unwrap_or(1.0);
        self.has_printed_rows = measure.rows.is_some();
        self.default_row_height *= rows;
        for height in self.row_heights.values_mut() {
            *height *= rows;
        }
        for drawing in drawings.iter_mut() {
            drawing.anchor.stretch(columns, rows);
        }
        self.widen_for_text(styles);
        if self.has_printed_rows {
            self.fit_to_dots(drawings);
        }
    }

    /// Say that pages may end elsewhere than in Excel, where it is not known
    /// how high it prints the rows of a workbook in this font.
    fn warn_of_unknown_rows(&self, font: &FontStyle, page: &mut Page) {
        if self.print_setup.enabled && !self.has_printed_rows {
            let family = font.family.split(',').next().unwrap_or_default();
            page.warn(format!(
                "worksheet {}: how high Excel prints rows in the workbook's normal font {} is not known; they have the height the file gives, so pages may end a few rows earlier or later than in Excel",
                self.name,
                family.trim().trim_matches(['\'', '"'])
            ));
        }
    }

    /// Make columns and rows whole dots of the printer at the print scale, as
    /// Excel does; it makes them whole dots before it scales them.
    fn fit_to_dots(&mut self, drawings: &[DrawingObject]) {
        // A row that is nearly a dot more has it, as measured.
        let cut = |size: &mut f64| *size = (*size / PRINTER_DOT + 0.1).floor() * PRINTER_DOT;
        let near = |size: &mut f64| *size = (*size / PRINTER_DOT + 1e-6).round() * PRINTER_DOT;
        near(&mut self.default_column_width);
        self.column_widths.values_mut().for_each(near);
        cut(&mut self.default_row_height);
        self.row_heights.values_mut().for_each(cut);
        let (row, column) = self.drawing_extent(drawings);
        let area = self.print_areas.first().copied().unwrap_or(MergeRange {
            start_row: 1,
            start_column: 1,
            end_row: MAX_SHEET_ROW,
            end_column: MAX_SHEET_COLUMN,
        });
        let end_row = area.end_row.min(self.max_row.max(row).max(area.start_row));
        let end_column = area
            .end_column
            .min(self.max_column.max(column).max(area.start_column));
        let scale = self.print_scale(
            (area.start_column..=end_column)
                .map(|index| self.column_width(index))
                .sum(),
            (area.start_row..=end_row)
                .map(|index| self.row_height(index))
                .sum(),
        );
        let dots = PRINTER_DOT / scale;
        let round = |size: &mut f64| *size = (*size / dots + 1e-6).round() * dots;

        round(&mut self.default_column_width);
        self.column_widths.values_mut().for_each(round);
        round(&mut self.default_row_height);
        self.row_heights.values_mut().for_each(round);
    }

    fn column_width(&self, column: usize) -> f64 {
        if self.hidden_columns.contains(&column) {
            0.0
        } else {
            self.column_widths
                .get(&column)
                .copied()
                .unwrap_or(self.default_column_width)
        }
    }

    /// The last row and column any drawing reaches, 1-based.
    ///
    /// A one-cell or absolute anchor gives a size rather than an end cell, so
    /// the end is found by walking the sheet's column widths and row heights.
    fn drawing_extent(&self, drawing_objects: &[DrawingObject]) -> (usize, usize) {
        if drawing_objects.is_empty() {
            return (1, 1);
        }
        let (span_row, span_column) = drawing_objects
            .iter()
            .map(|object| object.anchor.cell_span().1)
            .fold((0, 0), |(rows, columns), (row, column)| {
                (rows.max(row + 1), columns.max(column + 1))
            });
        let columns = (self.max_column.max(span_column) + 256).min(MAX_DRAWING_COLUMNS);
        let rows = (self.max_row.max(span_row) + 4_096).min(MAX_DRAWING_ROWS);
        let mut column_positions = vec![0.0; columns + 2];
        for column in 1..=columns {
            column_positions[column + 1] = column_positions[column] + self.column_width(column);
        }
        let mut row_positions = vec![0.0; rows + 2];
        for row in 1..=rows {
            row_positions[row + 1] = row_positions[row] + self.row_height(row);
        }
        let last = |positions: &[f64], edge: f64, count: usize| {
            positions
                .partition_point(|position| *position < edge)
                .saturating_sub(1)
                .clamp(1, count)
        };
        drawing_objects
            .iter()
            .map(|object| {
                let [x, y, width, height] =
                    object.rectangle(object.anchor.rectangle(&column_positions, &row_positions));
                let (span_row, span_column) = object.anchor.cell_span().1;
                (
                    last(&row_positions, y + height, rows).max(span_row + 1),
                    last(&column_positions, x + width, columns).max(span_column + 1),
                )
            })
            .fold((1, 1), |(rows, columns), (row, column)| {
                (rows.max(row), columns.max(column))
            })
    }

    fn row_height(&self, row: usize) -> f64 {
        if self.hidden_rows.contains(&row) {
            0.0
        } else {
            self.row_heights
                .get(&row)
                .copied()
                .unwrap_or(self.default_row_height)
        }
    }

    fn build_grid(&self, drawing_objects: &[DrawingObject]) -> SheetGrid {
        let (drawing_max_row, drawing_max_column) = self.drawing_extent(drawing_objects);
        let print_max_column = self
            .print_areas
            .iter()
            .map(|area| area.end_column)
            .filter(|end| *end < MAX_SHEET_COLUMN)
            .max()
            .unwrap_or(1);
        let print_max_row = self
            .print_areas
            .iter()
            .map(|area| area.end_row)
            .filter(|end| *end < MAX_SHEET_ROW)
            .max()
            .unwrap_or(1);
        let max_column = self
            .max_column
            .max(drawing_max_column)
            .max(print_max_column)
            .max(self.print_titles.columns.map_or(1, |(_, end)| end));
        let max_row = self
            .max_row
            .max(drawing_max_row)
            .max(print_max_row)
            .max(self.print_titles.rows.map_or(1, |(_, end)| end));
        let mut column_positions = vec![0.0; max_column + 2];
        for column in 1..=max_column {
            column_positions[column + 1] = column_positions[column] + self.column_width(column);
        }
        let mut row_positions = vec![0.0; max_row + 2];
        for row in 1..=max_row {
            row_positions[row + 1] = row_positions[row] + self.row_height(row);
        }
        SheetGrid {
            column_positions,
            row_positions,
        }
    }

    /// `(pages wide, pages tall)` when the sheet is fitted to a number of
    /// pages, zero meaning as many as needed in that direction.
    ///
    /// Excel fits only when `<pageSetUpPr fitToPage="1"/>` is set, and then
    /// reads `fitToWidth` and `fitToHeight`, each one page by default. A
    /// `pageSetup` that gives the page counts without the switch is fitted
    /// too, as other readers do. A switch that is set to off wins over the
    /// counts: LibreOffice writes `fitToWidth="1" fitToHeight="1"` on every
    /// sheet it saves, next to `fitToPage="false"`.
    fn fit_pages(&self) -> Option<(usize, usize)> {
        let setup = &self.print_setup;
        if setup.fit_to_page == Some(false) {
            return None;
        }
        let pages = if setup.fit_to_page == Some(true) {
            (
                setup.fit_to_width.unwrap_or(1),
                setup.fit_to_height.unwrap_or(1),
            )
        } else {
            (
                setup.fit_to_width.unwrap_or(0),
                setup.fit_to_height.unwrap_or(0),
            )
        };
        (pages != (0, 0)).then_some(pages)
    }

    fn printable_size(&self) -> (f64, f64) {
        let setup = &self.print_setup;
        (
            (setup.paper_width - setup.margin_left - setup.margin_right).max(1.0),
            (setup.paper_height - setup.margin_top - setup.margin_bottom).max(1.0),
        )
    }

    /// The print scale for an area of the given size. Fitting shrinks the
    /// area until it spans the requested pages; like Excel it never enlarges
    /// it.
    fn print_scale(&self, area_width: f64, area_height: f64) -> f64 {
        if !self.print_setup.enabled {
            return 1.0;
        }
        let Some((wide, tall)) = self.fit_pages() else {
            return self.print_setup.scale;
        };
        let (printable_width, printable_height) = self.printable_size();
        let mut scale = 1.0f64;
        if wide > 0 {
            scale = scale.min(wide as f64 * printable_width / area_width.max(1.0));
        }
        if tall > 0 {
            scale = scale.min(tall as f64 * printable_height / area_height.max(1.0));
        }
        // Excel fits in whole per cent.
        let scale = ((scale * 100.0 + 0.01).floor() / 100.0).clamp(0.1, 1.0);
        // It also writes down the scale it came to, which can be a little
        // smaller, since it rounds every column to whole dots.
        let written = self.print_setup.scale;
        if written < scale && written > scale * 0.95 {
            return written;
        }
        scale
    }

    /// Decide how a sheet is split into pages.
    ///
    /// A sheet with an explicit print area and an explicit print setup is laid
    /// out the way the author asked for. Everything else is tiled so that no
    /// content is pushed outside the page it is drawn on: sheets with a print
    /// setup follow the printable area of the chosen paper at the print
    /// scale, and sheets without one fall back to a generic bound.
    fn tiling(&self, scale: f64) -> Tiling {
        if !self.print_setup.enabled {
            return Tiling::Bounded {
                width_points: AUTO_TILE_POINTS,
                height_points: AUTO_TILE_POINTS,
            };
        }
        // Fitting to one page scales the whole print area onto one sheet of
        // paper, so it must not be sliced up first.
        if self.fit_pages() == Some((1, 1)) {
            return Tiling::None;
        }
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let (printable_width, printable_height) = self.printable_size();
        // A little slack, so a fitted area is not split by rounding.
        let slack = if self.fit_pages().is_some() {
            0.01
        } else {
            0.0
        };
        let width_points = (printable_width / scale + slack).max(DEFAULT_COLUMN_POINTS);
        let height_points = (printable_height / scale + slack).max(DEFAULT_ROW_POINTS);
        Tiling::Bounded {
            width_points,
            height_points,
        }
    }

    /// How much to shrink rows the author laid out as one page and that miss
    /// it by a little, or 1.
    ///
    /// Excel fits rows to the pixels of the printer and screen it runs on.
    /// PDFs written by Excel itself show rows up to 11% lower than their
    /// stored height, so a print area tuned to end with the page overflows it
    /// here.
    fn one_page_shrink(&self, start_row: usize, end_row: usize, page_points: f64) -> f64 {
        let laid_out = self.print_setup.enabled
            && !self.has_printed_rows
            && (!self.print_areas.is_empty()
                || !self.row_breaks.is_empty()
                || self.fit_pages().is_some());
        if !laid_out {
            return 1.0;
        }
        let height = |(first, last): (usize, usize)| -> f64 {
            (first..=last).map(|index| self.row_height(index)).sum()
        };
        let titles = self
            .print_titles
            .rows
            .filter(|(_, last)| start_row > *last)
            .map_or(0.0, height);
        let needed = height((start_row, end_row)) + titles;
        if needed <= page_points || needed * MIN_ONE_PAGE_SHRINK > page_points {
            return 1.0;
        }
        // Stay clear of rounding when the rows are added up again.
        page_points / (needed + 0.01)
    }

    /// The pages of the sheet, each with the print scale it is drawn at, or
    /// `None` once there are more than `max_regions`.
    fn render_regions(
        &self,
        drawing_objects: &[DrawingObject],
        max_regions: usize,
    ) -> Option<Vec<PrintRegion>> {
        let (drawing_max_row, drawing_max_column) = self.drawing_extent(drawing_objects);
        let full = MergeRange {
            start_row: 1,
            start_column: 1,
            end_row: self.max_row.max(drawing_max_row),
            end_column: self.max_column.max(drawing_max_column),
        };
        let areas = if self.print_areas.is_empty() {
            vec![full]
        } else {
            self.print_areas
                .iter()
                .map(|area| {
                    let mut area = *area;
                    if area.end_row >= MAX_SHEET_ROW {
                        area.end_row = full.end_row.max(area.start_row);
                    }
                    if area.end_column >= MAX_SHEET_COLUMN {
                        area.end_column = full.end_column.max(area.start_column);
                    }
                    area
                })
                .collect()
        };
        let mut regions = Vec::new();
        for area in areas {
            let first = regions.len();
            let area_width = (area.start_column..=area.end_column)
                .map(|index| self.column_width(index))
                .sum::<f64>();
            let area_height = (area.start_row..=area.end_row)
                .map(|index| self.row_height(index))
                .sum::<f64>();
            let scale = self.print_scale(area_width, area_height);
            let tiling = self.tiling(scale);
            let tile_cells = if self.print_setup.enabled {
                PRINT_PAGE_CELLS
            } else {
                AUTO_TILE_CELLS
            };
            // Fitting to one page overrides the manual breaks, as in Excel.
            let one_page = self.print_setup.enabled && self.fit_pages() == Some((1, 1));
            let breaks = |breaks: &'_ [usize]| -> Vec<usize> {
                if one_page {
                    Vec::new()
                } else {
                    breaks.to_vec()
                }
            };
            let base_row_segments =
                split_print_axis(area.start_row, area.end_row, &breaks(&self.row_breaks));
            let base_column_segments = split_print_axis(
                area.start_column,
                area.end_column,
                &breaks(&self.column_breaks),
            );
            let column_segments = match tiling {
                Tiling::None => base_column_segments,
                Tiling::Bounded {
                    width_points,
                    height_points: _,
                } => base_column_segments
                    .into_iter()
                    .flat_map(|(start, end)| {
                        split_axis_by_limits(
                            start,
                            end,
                            width_points,
                            tile_cells,
                            self.print_titles
                                .columns
                                .filter(|_| self.print_setup.enabled),
                            |index| self.column_width(index),
                        )
                    })
                    .collect::<Vec<_>>(),
            };
            for (start_column, end_column) in column_segments {
                let column_count = end_column - start_column + 1;
                let maximum_rows = (tile_cells / column_count).max(1);
                for (base_start_row, base_end_row) in &base_row_segments {
                    let mut scale = scale;
                    let row_segments = match tiling {
                        Tiling::None => vec![(*base_start_row, *base_end_row)],
                        Tiling::Bounded {
                            width_points: _,
                            height_points,
                        } => {
                            let shrink = if (base_end_row - base_start_row) < maximum_rows {
                                self.one_page_shrink(*base_start_row, *base_end_row, height_points)
                            } else {
                                1.0
                            };
                            scale *= shrink;
                            split_axis_by_limits(
                                *base_start_row,
                                *base_end_row,
                                height_points / shrink,
                                maximum_rows,
                                self.print_titles.rows.filter(|_| self.print_setup.enabled),
                                |index| self.row_height(index),
                            )
                        }
                    };
                    for (start_row, end_row) in row_segments {
                        if regions.len() >= max_regions {
                            return None;
                        }
                        regions.push(PrintRegion {
                            range: MergeRange {
                                start_row,
                                start_column,
                                end_row,
                                end_column,
                            },
                            scale,
                            below: None,
                        });
                    }
                }
            }
            // Do not transpose a rectangular grid: the cell budget can make
            // row boundaries differ between wide and narrow column stripes.
            if self.print_setup.over_then_down {
                regions[first..]
                    .sort_unstable_by_key(|page| (page.range.start_row, page.range.start_column));
                let mut next = HashMap::new();
                for (index, page) in regions.iter_mut().enumerate().skip(first).rev() {
                    page.below = next.insert(page.range.start_column, index);
                }
            } else {
                // The default column-major order already visits adjacent rows
                // consecutively. The merge guard checks the column bounds.
                for index in first..regions.len().saturating_sub(1) {
                    regions[index].below = Some(index + 1);
                }
            }
        }
        if regions.is_empty() {
            let scale = self.print_scale(
                (1..=full.end_column)
                    .map(|index| self.column_width(index))
                    .sum(),
                (1..=full.end_row).map(|index| self.row_height(index)).sum(),
            );
            regions.push(PrintRegion {
                range: full,
                scale,
                below: None,
            });
        }
        Some(regions)
    }

    /// Draws what stands on a page of merged cells that begin on the page
    /// above it or before it: their fill and the lines around them. Their text
    /// stands where the middle of the whole cell is.
    fn continue_merged_cells(
        &self,
        page: &mut Page,
        (region, page_number): (MergeRange, usize),
        styles: &Styles,
        index: &SheetIndex,
        (columns, rows): (&[f64], &[f64]),
        (shift_x, shift_y): (f64, f64),
    ) {
        let border_of = |row: usize, column: usize| {
            let cell = self.cells.get(&(row, column))?;
            Some(styles.border(styles.cell_style(cell.style_id).border_id))
        };
        for range in index.continued(region) {
            let (row, column) = (
                range.start_row.max(region.start_row),
                range.start_column.max(region.start_column),
            );
            let (end_row, end_column) = (
                range.end_row.min(region.end_row),
                range.end_column.min(region.end_column),
            );
            let Some(first) = self.cells.get(&(range.start_row, range.start_column)) else {
                continue;
            };
            let (x, y) = (columns[column], rows[row]);
            let (width, height) = (columns[end_column + 1] - x, rows[end_row + 1] - y);
            if width <= 0.0 || height <= 0.0 {
                continue;
            }
            let start = page.nodes.len();
            let style = styles.cell_style(first.style_id);
            let parts = match styles.uneven_fills.get(&style.fill_id) {
                Some(fill) => fill.paint(page, [x, y, width, height]),
                None => styles
                    .fill(style.fill_id)
                    .map(|fill| ([x, y, width, height], Paint::solid(fill)))
                    .into_iter()
                    .collect(),
            };
            for (part, ([x, y, width, height], paint)) in parts.into_iter().enumerate() {
                let id = match part {
                    0 => format!("cell-fill-{row}-{column}"),
                    _ => format!("cell-fill-{row}-{column}-{part}"),
                };
                let stroke = Stroke::default();
                let node = rect_node(id, x, y, width, height, paint, stroke, "cell");
                page.nodes.push(node);
            }
            let slant = Slant {
                hidden: [
                    column > range.start_column,
                    end_column < range.end_column,
                    row > range.start_row,
                    end_row < range.end_row,
                ],
                ..Slant::default()
            };
            if end_row - row + end_column - column <= MAX_MERGE_EDGE {
                border_of(row, column)
                    .unwrap_or_else(|| styles.border(style.border_id))
                    .draw_merged(
                        page,
                        (row, column),
                        &columns[column..=end_column + 1],
                        &rows[row..=end_row + 1],
                        &slant,
                        border_of,
                    );
            }
            if page.nodes.len() > start {
                let nodes = page.nodes.split_off(start);
                page.nodes.push(Node::Group {
                    id: format!("cell-region-{page_number}-{row}-{column}"),
                    nodes,
                    transform: [1.0, 0.0, 0.0, 1.0, shift_x, shift_y],
                    opacity: 1.0,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "worksheet-cell-region".into(),
                        source_id: format!("{}!{}", self.name, cell_reference(row, column)),
                        ..SourceMeta::default()
                    },
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_region(
        &self,
        page_number: usize,
        styles: &Styles,
        drawing_objects: &[DrawingObject],
        grid: &SheetGrid,
        index: &SheetIndex,
        conditional_matches: &[Option<HashSet<(usize, usize)>>],
        region: MergeRange,
        print_scale: f64,
        region_index: usize,
        region_count: usize,
        below: Option<(MergeRange, usize)>,
        continuation: &mut MergeContinuation,
    ) -> Result<Page> {
        let region_cells = (region.end_row - region.start_row + 1)
            .checked_mul(region.end_column - region.start_column + 1)
            .ok_or_else(|| Error::LimitExceeded("XLSX print region size overflow".into()))?;
        if region_cells > MAX_RENDERED_CELLS {
            return Err(Error::LimitExceeded(format!(
                "worksheet {} print region {} spans {region_cells} cells; maximum is {MAX_RENDERED_CELLS}",
                self.name,
                cell_range_reference(region)
            )));
        }
        let column_positions = &grid.column_positions;
        let row_positions = &grid.row_positions;
        let origin_x = column_positions[region.start_column];
        let origin_y = row_positions[region.start_row];
        let repeated_columns = self
            .print_titles
            .columns
            .filter(|(_, end)| region.start_column > *end);
        let repeated_rows = self
            .print_titles
            .rows
            .filter(|(_, end)| region.start_row > *end);
        let title_origin_x = repeated_columns
            .map(|(start, _)| column_positions[start])
            .unwrap_or(0.0);
        let title_origin_y = repeated_rows
            .map(|(start, _)| row_positions[start])
            .unwrap_or(0.0);
        let title_width = repeated_columns
            .map(|(start, end)| column_positions[end + 1] - column_positions[start])
            .unwrap_or(0.0);
        let title_height = repeated_rows
            .map(|(start, end)| row_positions[end + 1] - row_positions[start])
            .unwrap_or(0.0);
        let body_width = (column_positions[region.end_column + 1] - origin_x).max(1.0);
        let body_height = (row_positions[region.end_row + 1] - origin_y).max(1.0);
        let width = body_width + title_width;
        let height = body_height + title_height;
        if width > MAX_CANVAS_POINTS || height > MAX_CANVAS_POINTS {
            return Err(Error::LimitExceeded(format!(
                "worksheet {} canvas is {width:.0}x{height:.0} points",
                self.name
            )));
        }
        let (page_width, page_height, content_scale, offset_x, offset_y) =
            if self.print_setup.enabled {
                let (printable_width, printable_height) = self.printable_size();
                let scale = print_scale;
                let scaled_width = width * scale;
                let scaled_height = height * scale;
                let offset_x = self.print_setup.margin_left
                    + if self.print_setup.center_horizontal {
                        // Excel counts a little more than the columns.
                        ((printable_width - scaled_width) / 2.0 - 1.4 * scale).max(0.0)
                    } else {
                        0.0
                    };
                let offset_y = self.print_setup.margin_top
                    + if self.print_setup.center_vertical {
                        (printable_height - scaled_height).max(0.0) / 2.0
                    } else {
                        0.0
                    };
                (
                    self.print_setup.paper_width,
                    self.print_setup.paper_height,
                    scale,
                    offset_x,
                    offset_y,
                )
            } else {
                (width, height, 1.0, 0.0, 0.0)
            };
        let mut page = Page::new(page_number, page_width, page_height, "xlsx");
        page.title = if region_count > 1 {
            format!("{} ({region_index}/{region_count})", self.name)
        } else {
            self.name.clone()
        };
        page.description = format!(
            "Worksheet {} region {} rendered as an SVG grid",
            self.name,
            cell_range_reference(region)
        );
        page.warnings.clone_from(&self.warnings);
        for rule in &self.conditional_rules {
            if let ConditionalRuleKind::Unsupported(rule_type) = &rule.kind {
                page.warn(format!(
                    "XLSX conditional-format rule {rule_type} is not yet rendered"
                ));
            }
        }
        let conditional_bounds = &index.conditional_bounds;
        let hidden_by_merge = &index.hidden_by_merge;
        let merge_starts = &index.merge_starts;
        // Cell text is drawn after every cell's fill and borders, so text that
        // runs into an empty neighbour is not painted over by that neighbour.
        let mut text_nodes = std::mem::take(&mut continuation.text);
        // Numbers drawn as `####`, with the value each hides.
        let mut narrow_cells = Vec::<String>::new();
        let mut narrow_count = 0usize;
        page.clips.append(&mut continuation.clips);
        let normal_font = styles.font(0);
        let indent_step = 3.0 * normal_font.size * text_advance_factor(' ');
        // Only the rows this page prints, in key order as before: walking
        // every cell of the sheet for every page cost pages x cells.
        let mut printed_rows = vec![(region.start_row, region.end_row)];
        printed_rows.extend(repeated_rows);
        printed_rows.sort_unstable();
        let mut row_ranges: Vec<(usize, usize)> = Vec::with_capacity(printed_rows.len());
        for (start, end) in printed_rows {
            match row_ranges.last_mut() {
                Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
                _ => row_ranges.push((start, end)),
            }
        }
        let printed_cells = row_ranges
            .into_iter()
            .flat_map(|(start, end)| self.cells.range((start, 0)..=(end, usize::MAX)));
        // Cells with lines around turned text are slanted. They cover the
        // upright cells that they reach over, and merged cells cover them. All
        // text is above that.
        let slants = styles
            .cell_styles
            .iter()
            .any(|style| slope(text_angle(style.rotation)).is_some())
            .then(|| SheetSlants {
                sheet: self,
                styles,
                index,
                columns: column_positions,
                rows: row_positions,
            });
        let mut crossings = Crossings::default();
        let gaps = if self.print_setup.enabled {
            TextGaps::on_paper(content_scale)
        } else {
            TextGaps::ON_SCREEN
        };
        let cells_start = page.nodes.len();
        let [mut upright, mut slanting, mut leaning, mut merged] = [const { Vec::new() }; 4];
        self.continue_merged_cells(
            &mut page,
            (region, page_number),
            styles,
            index,
            (column_positions, row_positions),
            (title_width - origin_x, title_height - origin_y),
        );
        for ((row, column), cell) in printed_cells {
            let row_in_body = *row >= region.start_row && *row <= region.end_row;
            let column_in_body = *column >= region.start_column && *column <= region.end_column;
            let row_in_title =
                repeated_rows.is_some_and(|(start, end)| *row >= start && *row <= end);
            let column_in_title =
                repeated_columns.is_some_and(|(start, end)| *column >= start && *column <= end);
            if !(row_in_body || row_in_title) || !(column_in_body || column_in_title) {
                continue;
            }
            let shift_x = if column_in_title {
                -title_origin_x
            } else {
                title_width - origin_x
            };
            let shift_y = if row_in_title {
                -title_origin_y
            } else {
                title_height - origin_y
            };
            let node_start = page.nodes.len();
            if hidden_by_merge.contains(&(*row, *column)) {
                continue;
            }
            let merge = merge_starts.get(&(*row, *column));
            let end_row = merge.map_or(*row, |range| range.end_row);
            let end_column = merge.map_or(*column, |range| range.end_column);
            let x = column_positions[*column];
            let y = row_positions[*row];
            let cell_width = column_positions[end_column + 1] - x;
            let cell_height = row_positions[end_row + 1] - y;
            if cell_width <= 0.0 || cell_height <= 0.0 {
                continue;
            }
            // What of a merged cell stands on this page.
            let body = |titles: Option<(usize, usize)>, in_title: bool, end: usize| {
                titles.filter(|_| in_title).map_or(end, |(_, last)| last)
            };
            let shown_row = end_row.min(body(repeated_rows, row_in_title, region.end_row));
            let shown_column =
                end_column.min(body(repeated_columns, column_in_title, region.end_column));
            let shown_width = column_positions[shown_column + 1] - x;
            let shown_height = row_positions[shown_row + 1] - y;
            let style = styles.cell_style(cell.style_id);
            let conditional = applied_conditional_style(
                *row,
                *column,
                cell,
                &self.conditional_rules,
                conditional_bounds,
                styles,
                conditional_matches,
            );
            let table = self.table_look(*row, *column);
            let (mut slant, slanted) = slants.as_ref().map_or_else(
                || (Slant::default(), false),
                |slants| slants.of((*row, *column), (end_row, end_column), &mut crossings),
            );
            let cell_fill = conditional
                .fill
                .as_deref()
                .or_else(|| styles.fill(style.fill_id))
                .or(table.fill.as_deref());
            let uneven = styles
                .uneven_fills
                .get(&style.fill_id)
                .filter(|_| conditional.fill.is_none());
            if let Some(fill) = uneven {
                let parts = fill.paint(&mut page, [x, y, shown_width, shown_height]);
                for (part, ([x, y, width, height], paint)) in parts.into_iter().enumerate() {
                    page.nodes.push(rect_node(
                        if part == 0 {
                            format!("cell-fill-{row}-{column}")
                        } else {
                            format!("cell-fill-{row}-{column}-{part}")
                        },
                        x,
                        y,
                        width,
                        height,
                        paint,
                        Stroke::default(),
                        "cell",
                    ));
                }
            } else if let Some(fill) = cell_fill {
                // A fill reaches a quarter point under those of the next cell
                // and row, so that no light seam shows between them.
                let filled = |row: usize, column: usize| {
                    self.cells.get(&(row, column)).is_some_and(|cell| {
                        styles
                            .fill(styles.cell_style(cell.style_id).fill_id)
                            .is_some()
                            || self.table_look(row, column).fill.is_some()
                    })
                };
                let over = |filled: bool| if filled { 0.25 } else { 0.0 };
                let mut node = rect_node(
                    format!("cell-fill-{row}-{column}"),
                    x,
                    y,
                    shown_width + over(filled(*row, shown_column + 1)),
                    shown_height + over(filled(shown_row + 1, *column)),
                    Paint::solid(fill),
                    Stroke::default(),
                    "cell",
                );
                if let (true, Node::Path { d, .. }) = (slanted, &mut node) {
                    *d = slant.outline([x, y, cell_width, cell_height]);
                }
                page.nodes.push(node);
            }
            if let Some(bar) = &conditional.data_bar {
                let start_x = x + 1.0 + (cell_width - 2.0) * bar.start.clamp(0.0, 1.0);
                let end_x = x + 1.0 + (cell_width - 2.0) * bar.end.clamp(0.0, 1.0);
                if (end_x - start_x).abs() > 0.1 {
                    // A gradient bar fades from its colour at the base to
                    // white at its tip, as Excel draws it.
                    let paint = if bar.gradient {
                        Paint::LinearGradient(Box::new(LinearGradient {
                            x1: start_x,
                            y1: 0.0,
                            x2: end_x,
                            y2: 0.0,
                            stops: vec![
                                GradientStop {
                                    offset: 0.0,
                                    color: bar.color.clone(),
                                    opacity: 1.0,
                                },
                                GradientStop {
                                    offset: 1.0,
                                    color: "#FFFFFF".into(),
                                    opacity: 1.0,
                                },
                            ],
                        }))
                    } else {
                        Paint::Solid {
                            color: bar.color.clone(),
                            opacity: 0.65,
                        }
                    };
                    page.nodes.push(rect_node(
                        format!("cell-data-bar-{row}-{column}"),
                        start_x.min(end_x),
                        y + 2.0,
                        (end_x - start_x).abs(),
                        (cell_height - 4.0).max(1.0),
                        paint,
                        Stroke::default(),
                        "conditional-data-bar",
                    ));
                }
                if let Some((position, color)) = &bar.axis {
                    let axis_x = x + 1.0 + (cell_width - 2.0) * position.clamp(0.0, 1.0);
                    page.nodes.push(Node::Path {
                        id: format!("cell-data-bar-axis-{row}-{column}"),
                        d: format!(
                            "M {} {} V {}",
                            fmt(axis_x),
                            fmt(y + 1.0),
                            fmt(y + cell_height - 1.0)
                        ),
                        fill_rule: "nonzero".into(),
                        fill: Paint::None,
                        stroke: Stroke {
                            paint: Paint::solid(color.clone()),
                            width: 0.5,
                            dash_array: vec![1.0, 1.0],
                            miter_limit: 10.0,
                            ..Stroke::default()
                        },
                        transform: IDENTITY,
                        clip_id: None,
                        meta: SourceMeta {
                            kind: "conditional-data-bar-axis".into(),
                            ..SourceMeta::default()
                        },
                    });
                }
            }
            let place = [x, y, cell_width, cell_height];
            let shown = [x, y, shown_width, shown_height];
            // No line closes the cell where the page cuts it.
            slant.hidden[1] |= shown_column < end_column;
            slant.hidden[3] |= shown_row < end_row;

            let border = styles.border(style.border_id);
            // The cells beside it have to be on this page as well.
            if !index.merged(*row, *column) {
                let beside = |row: usize, column: usize| {
                    let cell = self.cells.get(&(row, column))?;
                    Some(styles.border(styles.cell_style(cell.style_id).border_id))
                };
                slant.hidden[0] |= *column > region.start_column
                    && column_positions[*column - 1] < x
                    && beside(*row, *column - 1).is_some_and(|before| border.left_yields(before));
                slant.hidden[2] |= *row > region.start_row
                    && row_positions[*row - 1] < y
                    && beside(*row - 1, *column).is_some_and(|above| border.top_yields(above));
            }
            let edge = shown_row - row + shown_column - column;
            if (1..=MAX_MERGE_EDGE).contains(&edge) {
                border.draw_merged(
                    &mut page,
                    (*row, *column),
                    &column_positions[*column..=shown_column + 1],
                    &row_positions[*row..=shown_row + 1],
                    &slant,
                    |row, column| {
                        let cell = self.cells.get(&(row, column))?;
                        Some(styles.border(styles.cell_style(cell.style_id).border_id))
                    },
                );
            } else {
                match &table.border {
                    Some(table) => {
                        let mut border = border.clone();
                        border.add(table);
                        border.draw(&mut page, (*row, *column), shown, &slant);
                    }
                    None => border.draw(&mut page, (*row, *column), shown, &slant),
                }
            }
            if let Some(border) = &conditional.border {
                border.draw(&mut page, (*row, *column), shown, &slant);
            }
            // A slanted side lies over the cells beside it.
            if slant.leans(0) || slant.leans(1) {
                let (sides, others) = page
                    .nodes
                    .split_off(node_start)
                    .into_iter()
                    .partition::<Vec<_>, _>(|node| {
                        let Node::Path { id, .. } = node else {
                            return false;
                        };
                        id.starts_with("cell-border-")
                            && (id.ends_with("-0") && slant.leans(0)
                                || id.ends_with("-1") && slant.leans(1))
                    });
                page.nodes.extend(others);
                if !sides.is_empty() {
                    leaning.push(Node::Group {
                        id: format!("cell-sides-{page_number}-{row}-{column}"),
                        nodes: sides,
                        transform: [1.0, 0.0, 0.0, 1.0, shift_x, shift_y],
                        opacity: 1.0,
                        clip_id: None,
                        meta: SourceMeta {
                            kind: "worksheet-cell-region".into(),
                            source_id: format!("{}!{}", self.name, cell_reference(*row, *column)),
                            ..SourceMeta::default()
                        },
                    });
                }
            }
            if let Some((picture, alt_text)) = self.cell_pictures.get(&(*row, *column)) {
                // "Place in cell" fits the picture inside the cell, keeping
                // its proportions, and centres it.
                let (natural_width, natural_height) = picture
                    .pixels
                    .map_or((cell_width, cell_height), |(width, height)| {
                        (f64::from(width), f64::from(height))
                    });
                let scale = ((cell_width - 2.0).max(0.0) / natural_width)
                    .min((cell_height - 2.0).max(0.0) / natural_height);
                let (picture_width, picture_height) =
                    (natural_width * scale, natural_height * scale);
                if picture_width > 0.0 && picture_height > 0.0 {
                    page.nodes.push(Node::Image {
                        id: format!("cell-picture-{row}-{column}"),
                        href: picture.href.clone(),
                        x: x + (cell_width - picture_width) / 2.0,
                        y: y + (cell_height - picture_height) / 2.0,
                        width: picture_width,
                        height: picture_height,
                        transform: IDENTITY,
                        opacity: 1.0,
                        clip_id: None,
                        meta: SourceMeta {
                            kind: "cell-picture".into(),
                            source_id: format!("{}!{}", self.name, cell_reference(*row, *column)),
                            alt_text: alt_text.clone(),
                            ..SourceMeta::default()
                        },
                    });
                }
            }
            if (shift_x.abs() > 1e-12 || shift_y.abs() > 1e-12) && page.nodes.len() > node_start {
                let nodes = page.nodes.split_off(node_start);
                page.nodes.push(Node::Group {
                    id: format!("cell-region-{page_number}-{row}-{column}"),
                    nodes,
                    transform: [1.0, 0.0, 0.0, 1.0, shift_x, shift_y],
                    opacity: 1.0,
                    clip_id: None,
                    meta: SourceMeta {
                        kind: "worksheet-cell-region".into(),
                        source_id: format!("{}!{}", self.name, cell_reference(*row, *column)),
                        ..SourceMeta::default()
                    },
                });
            }
            if slants.is_some() {
                let layer = if slanted {
                    &mut slanting
                } else if index.merged(*row, *column) {
                    &mut merged
                } else {
                    &mut upright
                };
                layer.extend(page.nodes.drain(node_start..));
            }
            let mut icon_width = 0.0;
            if let Some((set, band)) = &conditional.icon {
                let size = (cell_height - 3.0).clamp(4.0, 12.0);
                icon_width = size + 2.0;
                page.nodes.extend(icon_nodes(
                    set,
                    *band,
                    x + 2.0,
                    y + (cell_height - size) / 2.0,
                    size,
                    &format!("cell-icon-{row}-{column}"),
                ));
            }
            if !cell.value.is_empty() && !conditional.hide_value {
                let mut font = styles.font(style.font_id).clone();
                // A colour other than that of the workbook's text is the
                // cell's own.
                if font.color == styles.font(0).color
                    && let Some(color) = &table.text
                {
                    font.color.clone_from(color);
                }
                font.bold = (conditional.bold).unwrap_or(font.bold || table.bold == Some(true));
                font.italic =
                    (conditional.italic).unwrap_or(font.italic || table.italic == Some(true));
                font.underline = conditional.underline.unwrap_or(font.underline);
                font.strike = conditional.strike.unwrap_or(font.strike);
                let value_color = styles.value_color(&cell.raw_value, style);
                let cell_font_size = font.size;
                let indent = f64::from(style.indent) * indent_step;
                let (first_column, last_column) = if column_in_title {
                    repeated_columns.unwrap_or((*column, *column))
                } else {
                    (region.start_column, region.end_column)
                };
                // Each empty cell is visited only by the nearest value to its
                // left, so this stays linear in the number of cells.
                let mut run_end = *column;
                if style.center_continuous && merge.is_none() && style.rotation == 0 {
                    while run_end < last_column {
                        let next = run_end + 1;
                        let continues = !hidden_by_merge.contains(&(*row, next))
                            && !index.merged(*row, next)
                            && self.cells.get(&(*row, next)).is_some_and(|other| {
                                other.value.is_empty()
                                    && other.value_metadata == 0
                                    && other.raw_value.is_empty()
                                    && other.formula.is_empty()
                                    && !other.cached_empty_string
                                    && styles.cell_style(other.style_id).center_continuous
                            });
                        if !continues {
                            break;
                        }
                        run_end = next;
                    }
                }
                let spans_run = run_end > *column;
                let text_box_width = if spans_run {
                    column_positions[run_end + 1] - x
                } else {
                    cell_width
                };
                if (style.shrink_to_fit || spans_run) && !style.wrap_text && style.rotation == 0 {
                    let available = text_box_width - 6.0 - indent - icon_width;
                    let needed = if spans_run {
                        // A rich heading may use larger type than its base cell.
                        let width = |value: &str, size: f64| {
                            value
                                .chars()
                                .map(|ch| if ch.is_ascii() { size * 0.62 } else { size })
                                .sum::<f64>()
                        };
                        self.rich_text.get(&(*row, *column)).map_or_else(
                            || width(&cell.value, font.size),
                            |runs| {
                                runs.iter()
                                    .map(|run| width(&run.text, run.size.unwrap_or(font.size)))
                                    .sum()
                            },
                        )
                    } else {
                        font.width(&cell.value)
                    };
                    if needed > available && available > 0.0 {
                        font.size = (font.size * available / needed).max(1.0);
                    }
                }
                // Shrinking to fit scales a rich run's own size the same way.
                let font_scale = font.size / cell_font_size;
                let number = cell.raw_value.parse::<f64>().ok();
                let numeric = number.is_some();
                let fitted = number
                    .filter(|_| {
                        cell.data_type != "b" && !style.shrink_to_fit && style.rotation == 0
                    })
                    .and_then(|number| {
                        fit_number(
                            &cell.value,
                            number,
                            styles.is_general(style),
                            &font,
                            text_box_width - indent - icon_width,
                        )
                    });
                if let Some(shown) = &fitted
                    && shown.starts_with('#')
                {
                    if narrow_cells.len() < 8 {
                        narrow_cells.push(format!(
                            "{} ({})",
                            cell_reference(*row, *column),
                            cell.value
                        ));
                    }
                    narrow_count += 1;
                }
                let sides = (numeric && fitted.is_none() && cell.data_type != "b")
                    .then(|| styles.sides(&cell.raw_value, style))
                    .flatten()
                    .filter(|_| style.rotation == 0);
                let shown = match &sides {
                    Some((_, _, right)) => right,
                    None => fitted.as_deref().unwrap_or(&cell.value),
                };
                // Under the general alignment numbers sit on the right; an
                // explicit left alignment keeps them left.
                let anchor = if sides.is_some() {
                    TextAnchor::End
                } else {
                    style.anchor(numeric)
                };
                let (left, middle, right) = gaps.across;
                let text_x = match anchor {
                    TextAnchor::Start => x + left + indent + icon_width,
                    TextAnchor::Middle => x + text_box_width / 2.0 + middle,
                    TextAnchor::End => x + cell_width - right - indent,
                };
                let angle = text_angle(style.rotation);
                let stacked = style.rotation == STACKED_TEXT;
                let lines = if stacked {
                    cell.value
                        .chars()
                        .filter(|character| !character.is_control())
                        .map(String::from)
                        .collect()
                } else if style.wrap_text && angle.is_none() && !numeric {
                    wrap_cell_text(
                        &cell.value,
                        font.advances(self.print_setup.enabled.then_some(content_scale)),
                        (text_box_width - left - right - indent + gaps.slack).max(font.size),
                    )
                } else if style.wrap_text {
                    // A wrapped number has no room for the space at its end
                    // that its format leaves.
                    vec![shown.trim_end().to_string()]
                } else {
                    vec![shown.to_string()]
                };
                let line_height = font.size
                    * if self.print_setup.enabled {
                        paper_line(&font.family, font.size)
                    } else if stacked {
                        STACKED_LINE_FACTOR
                    } else {
                        screen_line(&font.family, font.size)
                    };
                let block_height = line_height * lines.len() as f64;
                // Where the block starts: what is left of the cell's height, and
                // how much of that stands above the block.
                let spare = cell_height - block_height;
                let block_top = y + match style.vertical {
                    VerticalAlignment::Top => 0.0,
                    VerticalAlignment::Center => spare / 2.0,
                    VerticalAlignment::Bottom => spare,
                };
                // A line's baseline sits where it did when every cell was one
                // centred line: half a line down plus a little under half the
                // font size.
                let first = match gaps.down {
                    Some(down) => {
                        let (above, below) = reach_of(&font.family);
                        let (above, below) = (above * font.size, below * font.size);
                        let between = line_height * (lines.len() as f64 - 1.0);
                        let spare = cell_height - between - above - below;
                        y + above
                            + match style.vertical {
                                VerticalAlignment::Top => down.0,
                                VerticalAlignment::Center => spare / 2.0 + down.1,
                                VerticalAlignment::Bottom => spare - down.2,
                            }
                    }
                    None => block_top + (line_height + font.size * 0.72) / 2.0,
                };
                let baseline = |index: usize| first + line_height * index as f64;
                // Excel lets text run into empty neighbours: rightwards when it
                // is left-aligned, leftwards when right-aligned, both ways when
                // centred. Numbers, wrapped text and merged cells stay inside.
                let (clip_left, clip_right) = if slope(angle).is_some() {
                    // Text at an angle runs over the cells beside it.
                    let over = font.width(&cell.value) + cell_height;
                    let slant = if slanted {
                        slope(angle).unwrap_or(0.0).abs() * cell_height
                    } else {
                        0.0
                    };
                    (x - over - slant, x + cell_width + over + slant)
                } else if spans_run {
                    (x, x + text_box_width)
                } else if numeric
                    || style.wrap_text
                    || style.shrink_to_fit
                    || merge.is_some()
                    || style.rotation != 0
                {
                    // A number that fits by Excel's measure is never cut,
                    // even where the viewer's font is a little wider.
                    let spare = if numeric && !style.shrink_to_fit && style.rotation == 0 {
                        (font.width(shown) + 6.0 + indent - cell_width).max(0.0)
                    } else {
                        0.0
                    };
                    match anchor {
                        TextAnchor::Start => (x, x + cell_width + spare),
                        TextAnchor::Middle => (x - spare / 2.0, x + cell_width + spare / 2.0),
                        TextAnchor::End => (x - spare, x + cell_width),
                    }
                } else {
                    let text_width = indent + 6.0 + font.width(&cell.value);
                    let free = |neighbour: usize| {
                        !hidden_by_merge.contains(&(*row, neighbour))
                            && !index.merged(*row, neighbour)
                            && self
                                .cells
                                .get(&(*row, neighbour))
                                .is_none_or(|other| other.value.is_empty())
                    };
                    let overflow = (text_width - cell_width).max(0.0);
                    let (left_need, right_need) = match anchor {
                        TextAnchor::Start => (0.0, overflow),
                        TextAnchor::End => (overflow, 0.0),
                        TextAnchor::Middle => (overflow / 2.0, overflow / 2.0),
                    };
                    let mut right = x + cell_width;
                    let mut next = *column + 1;
                    while right - (x + cell_width) < right_need && next <= last_column && free(next)
                    {
                        right = column_positions[next + 1];
                        next += 1;
                    }
                    let mut left = x;
                    let mut previous = *column;
                    while x - left < left_need && previous > first_column && free(previous - 1) {
                        previous -= 1;
                        left = column_positions[previous];
                    }
                    (left, right)
                };
                let clip_id = format!("cell-clip-{row}-{column}");
                let clip_to = |bottom: f64| {
                    format!(
                        "M {} {} H {} V {} H {} Z",
                        fmt(clip_left),
                        fmt(y),
                        fmt(clip_right),
                        fmt(bottom),
                        fmt(clip_left)
                    )
                };
                page.clips.push(crate::ir::ClipPath {
                    id: clip_id.clone(),
                    d: clip_to(y + shown_height),
                    transform: IDENTITY,
                    fill_rule: "nonzero".into(),
                    parent_id: None,
                    additional_paths: Vec::new(),
                });
                // Turned text is one line. Stacked letters are centred on one column.
                let placements = if let Some(angle) = angle {
                    let turned = TurnedText {
                        angle,
                        family: &font.family,
                        size: font.size,
                        width: font.width(&cell.value),
                        across: anchor,
                        upright: style.vertical.into(),
                        indents: (indent + icon_width, indent),
                        slanted,
                    };
                    let (cx, cy) = turned.place(place);
                    vec![(cx, cy, TextAnchor::Middle, rotation_about(angle, cx, cy))]
                } else if stacked {
                    let column_x = match anchor {
                        TextAnchor::Start => x + 3.0 + indent + font.size / 2.0,
                        TextAnchor::Middle => x + cell_width / 2.0 + middle / 2.0,
                        TextAnchor::End => x + cell_width - 3.0 - indent - font.size / 2.0,
                    };
                    (0..lines.len())
                        .map(|index| (column_x, baseline(index), TextAnchor::Middle, IDENTITY))
                        .collect()
                } else {
                    (0..lines.len())
                        .map(|index| (text_x, baseline(index), anchor, IDENTITY))
                        .collect::<Vec<_>>()
                };
                let line_count = lines.len();
                let mut drawn = lines
                    .into_iter()
                    .zip(placements)
                    .enumerate()
                    .collect::<Vec<_>>();
                if line_count > MAX_CELL_TEXT_PIECES && angle.is_none() {
                    join_hidden_lines(&mut drawn, |index| {
                        let top = block_top + line_height * index as f64;
                        top + line_height > y && top < y + cell_height
                    });
                }
                // The runs of rich text keep their fonts on every line; the
                // cell's font fills in what a run leaves unset.
                let rich_lines = self
                    .rich_text
                    .get(&(*row, *column))
                    .filter(|_| !stacked && line_count <= MAX_CELL_TEXT_PIECES)
                    .and_then(|runs| {
                        let lines = drawn.iter().map(|(_, (line, _))| line.clone());
                        runs_of_lines(runs, &lines.collect::<Vec<_>>())
                    });
                if let Some(lines) = rich_lines.as_deref().filter(|_| angle.is_none())
                    && let Some(down) = gaps.down
                {
                    let baselines = font.rich_baselines(lines, font_scale, line_height);
                    let (baselines, used) = baselines;
                    let spare = cell_height - used;
                    let top = y + match style.vertical {
                        VerticalAlignment::Top => down.0,
                        VerticalAlignment::Center => spare / 2.0 + down.1,
                        VerticalAlignment::Bottom => spare - down.2,
                    };
                    for ((_, (_, place)), baseline) in drawn.iter_mut().zip(baselines) {
                        place.1 = top + baseline;
                    }
                }
                let mut copied_clip = false;
                for (line_index, (line, (line_x, line_y, line_anchor, line_transform))) in &drawn {
                    let line_index = *line_index;
                    let cell_color = value_color
                        .as_deref()
                        .or(conditional.font_color.as_deref())
                        .unwrap_or(&font.color);
                    let rich = rich_lines.as_ref().and_then(|lines| lines.get(line_index));
                    let plain_run = |text: String| TextRun {
                        target_advance: font
                            .target_advance(&text)
                            .map(|advance| advance * font.size_on_line() / font.size),
                        text,
                        font_family: font.family.clone(),
                        font_size: font.size_on_line(),
                        bold: font.bold,
                        italic: font.italic,
                        fill: Paint::solid(cell_color),
                        baseline_shift: font.raised * font.size,
                        glyph_x_offsets: Vec::new(),
                        underline: font.underline,
                        line_through: font.strike,
                        ..TextRun::default()
                    };
                    let rest = rich.and_then(|runs| runs.get(MAX_CELL_TEXT_PIECES..));
                    if rest.is_some_and(|rest| !rest.is_empty()) {
                        page.warn(format!(
                            "{} changes its font more than {MAX_CELL_TEXT_PIECES} times; the rest of its text has the font of the cell",
                            cell_reference(*row, *column)
                        ));
                    }
                    let runs = match rich {
                        Some(runs) => runs
                            .iter()
                            .take(MAX_CELL_TEXT_PIECES)
                            .map(|run| {
                                let font = font.of_run(run, font_scale);
                                let size = font.size_on_line();
                                TextRun {
                                    target_advance: font
                                        .target_advance(&run.text)
                                        .map(|advance| advance * size / font.size),
                                    text: run.text.clone(),
                                    font_size: size,
                                    bold: font.bold,
                                    italic: font.italic,
                                    fill: Paint::solid(run.color.as_deref().unwrap_or(cell_color)),
                                    baseline_shift: font.raised * font.size,
                                    glyph_x_offsets: Vec::new(),
                                    underline: font.underline,
                                    line_through: font.strike,
                                    font_family: font.family,
                                    ..TextRun::default()
                                }
                            })
                            .chain(rest.filter(|rest| !rest.is_empty()).map(|rest| {
                                plain_run(rest.iter().map(|run| run.text.as_str()).collect())
                            }))
                            .collect(),
                        None => vec![plain_run(line.clone())],
                    };
                    let text = Node::Text {
                        id: if line_index == 0 {
                            format!("cell-text-{row}-{column}")
                        } else {
                            format!("cell-text-{row}-{column}-{}", line_index + 1)
                        },
                        x: *line_x,
                        y: *line_y,
                        runs,
                        anchor: *line_anchor,
                        transform: *line_transform,
                        opacity: 1.0,
                        stroke: Stroke::default(),
                        clip_id: Some(clip_id.clone()),
                        meta: SourceMeta {
                            kind: "cell-text".into(),
                            source_id: format!("{}!{}", self.name, cell_reference(*row, *column)),
                            semantic_role: "cell".into(),
                            alt_text: fitted
                                .as_ref()
                                .map(|_| cell.value.to_string())
                                .unwrap_or_default(),
                            ..SourceMeta::default()
                        },
                    };
                    // A merged cell is visited only on its anchor page. Move
                    // whole lines below the break once, not the entire cell.
                    let bottom = row_positions[region.end_row + 1];
                    let top = block_top + line_index as f64 * line_height;
                    let crosses = row_in_body && end_row > region.end_row;
                    let carry = crosses
                        && top >= bottom - 1e-8
                        && angle.is_none()
                        && !stacked
                        && rich.is_none()
                        && end_column <= region.end_column
                        && self.print_titles.rows.is_none()
                        && self.print_titles.columns.is_none()
                        && below.is_some_and(|(next, _)| {
                            next.start_row == region.end_row + 1
                                && next.start_column == region.start_column
                                && next.end_column == region.end_column
                                && end_row <= next.end_row
                                && block_height <= cell_height + 1e-8
                        });
                    if carry && !copied_clip {
                        let mut clip = page.clips.last().expect("cell text clip").clone();
                        clip.d = clip_to(y + cell_height);
                        continuation.clips.push(clip);
                        copied_clip = true;
                    }
                    if crosses && !carry && top + line_height > bottom + 1e-8 {
                        page.warn(
                            "A merged cell crosses a row page break; some text may be clipped",
                        );
                    }
                    let (target, shift_y, page_number) = if carry {
                        (
                            &mut continuation.text,
                            -bottom,
                            below.expect("carry requires a lower page").1,
                        )
                    } else {
                        (&mut text_nodes, shift_y, page_number)
                    };
                    let mut nodes = vec![text];
                    if let Some((left, fill, right)) = &sides
                        && let Some(lead) =
                            Self::lead(&nodes[0], (left, *fill, right), &font, place)
                    {
                        nodes.insert(0, lead);
                    }
                    if shift_x.abs() > 1e-12 || shift_y.abs() > 1e-12 {
                        target.push(Node::Group {
                            id: format!("cell-text-region-{page_number}-{row}-{column}"),
                            nodes,
                            transform: [1.0, 0.0, 0.0, 1.0, shift_x, shift_y],
                            opacity: 1.0,
                            clip_id: None,
                            meta: SourceMeta {
                                kind: "worksheet-cell-region".into(),
                                source_id: format!(
                                    "{}!{}",
                                    self.name,
                                    cell_reference(*row, *column)
                                ),
                                ..SourceMeta::default()
                            },
                        });
                    } else {
                        target.append(&mut nodes);
                    }
                }
            }
        }
        // Nothing slanted goes past the last column of the page.
        slanting.append(&mut leaning);
        if !slanting.is_empty() {
            let clip_id = format!("cell-slant-clip-{page_number}");
            let right = title_width - origin_x + column_positions[region.end_column + 1];
            page.clips.push(crate::ir::ClipPath {
                id: clip_id.clone(),
                d: format!(
                    "M 0 0 H {} V {} H 0 Z",
                    fmt(right + 0.5),
                    fmt(title_height - origin_y + row_positions[region.end_row + 1] + 0.5)
                ),
                transform: IDENTITY,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            slanting = vec![Node::Group {
                id: format!("cell-slants-{page_number}"),
                nodes: slanting,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: Some(clip_id),
                meta: SourceMeta {
                    kind: "worksheet-cell-region".into(),
                    ..SourceMeta::default()
                },
            }];
        }
        let layers = [upright, slanting, merged];
        page.nodes
            .splice(cells_start..cells_start, layers.into_iter().flatten());
        for (group_index, group) in self.sparklines.iter().enumerate() {
            for (index, sparkline) in group.sparklines.iter().enumerate() {
                let (row, column) = sparkline.target;
                if row < region.start_row
                    || row > region.end_row
                    || column < region.start_column
                    || column > region.end_column
                    || column + 1 >= column_positions.len()
                    || row + 1 >= row_positions.len()
                {
                    continue;
                }
                let x = column_positions[column] + title_width - origin_x;
                let y = row_positions[row] + title_height - origin_y;
                let cell_width = column_positions[column + 1] - column_positions[column];
                let cell_height = row_positions[row + 1] - row_positions[row];
                if cell_width <= 0.0 || cell_height <= 0.0 {
                    continue;
                }
                if group.date_reference.is_some() && group.dates_for(sparkline).is_none() {
                    page.warn(format!(
                        "XLSX sparkline at row {row}, column {column}: unsupported date axis; using equal spacing instead. Expected complete same-sheet line or column data and matching strictly increasing whole-day dates in left-to-right mode."
                    ));
                }
                page.nodes.extend(render_sparkline(
                    group,
                    index,
                    [x, y, cell_width, cell_height],
                    &format!("sparkline-{page_number}-{}-{}", group_index + 1, index + 1),
                ));
            }
        }
        page.nodes.append(&mut text_nodes);
        if narrow_count > 0 {
            page.warn(format!(
                "{narrow_count} number(s) are wider than their column and are drawn as ####, as Excel shows them: {}{}",
                narrow_cells.join(", "),
                if narrow_count > narrow_cells.len() { ", …" } else { "" }
            ));
        }
        let grid_color = "#D9D9D9";
        let mut grid_x = Vec::new();
        if let Some((start, end)) = repeated_columns {
            grid_x.extend(
                column_positions[start..=end + 1]
                    .iter()
                    .map(|position| position - title_origin_x),
            );
        }
        grid_x.extend(
            column_positions[region.start_column..=region.end_column + 1]
                .iter()
                .map(|position| title_width + position - origin_x),
        );
        grid_x.sort_by(f64::total_cmp);
        grid_x.dedup_by(|left, right| (*left - *right).abs() < 1e-9);

        let mut grid_y = Vec::new();
        if let Some((start, end)) = repeated_rows {
            grid_y.extend(
                row_positions[start..=end + 1]
                    .iter()
                    .map(|position| position - title_origin_y),
            );
        }
        grid_y.extend(
            row_positions[region.start_row..=region.end_row + 1]
                .iter()
                .map(|position| title_height + position - origin_y),
        );
        grid_y.sort_by(f64::total_cmp);
        grid_y.dedup_by(|top, bottom| (*top - *bottom).abs() < 1e-9);

        let mut vertical = String::new();
        for position in grid_x {
            vertical.push_str(&format!(
                "M {} {} V {} ",
                fmt(position),
                fmt(0.0),
                fmt(height)
            ));
        }
        let mut horizontal = String::new();
        for position in grid_y {
            horizontal.push_str(&format!(
                "M {} {} H {} ",
                fmt(0.0),
                fmt(position),
                fmt(width)
            ));
        }
        let shows_grid = self.shows_grid();
        // A sheet that hides its grid, or is printed without, keeps the grid's path unstroked, as
        // `hidden-grid` rather than `grid`: it draws nothing but still
        // records the columns and rows, which `reverse` reads back.
        let grid_stroke = Stroke {
            paint: if shows_grid {
                Paint::solid(grid_color)
            } else {
                Paint::None
            },
            width: 0.5,
            miter_limit: 10.0,
            ..Stroke::default()
        };
        page.nodes.insert(
            0,
            Node::Path {
                id: format!("sheet-grid-{page_number}"),
                d: format!("{vertical}{horizontal}"),
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: grid_stroke,
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: if shows_grid { "grid" } else { "hidden-grid" }.into(),
                    source_id: self.name.clone(),
                    ..SourceMeta::default()
                },
            },
        );
        if let Some(background) = &self.background {
            if let Some((pixel_width, pixel_height)) = background.pixels {
                // A background tiles from A1 at the picture's 96-dpi size.
                let tile_width = f64::from(pixel_width) * 0.75;
                let tile_height = f64::from(pixel_height) * 0.75;
                let pattern_id = format!("sheet-background-{page_number}");
                page.patterns.push(TilingPatternDefinition {
                    id: pattern_id.clone(),
                    x: title_width - origin_x,
                    y: title_height - origin_y,
                    width: tile_width,
                    height: tile_height,
                    transform: IDENTITY,
                    nodes: vec![Node::Image {
                        id: format!("{pattern_id}-tile"),
                        href: background.href.clone(),
                        x: 0.0,
                        y: 0.0,
                        width: tile_width,
                        height: tile_height,
                        transform: IDENTITY,
                        opacity: 1.0,
                        clip_id: None,
                        meta: SourceMeta {
                            kind: "sheet-background-tile".into(),
                            source_id: self.name.clone(),
                            ..SourceMeta::default()
                        },
                    }],
                });
                page.nodes.insert(
                    0,
                    rect_node(
                        pattern_id.clone(),
                        0.0,
                        0.0,
                        width,
                        height,
                        Paint::PatternRef {
                            id: pattern_id,
                            opacity: 1.0,
                        },
                        Stroke::default(),
                        "sheet-background",
                    ),
                );
            } else {
                page.warn(format!(
                    "sheet background of {} has no readable pixel size; it was not drawn",
                    self.name
                ));
            }
        }
        // Pictures, shapes and charts are cut at page breaks, as Excel prints
        // them: one that crosses a break shows its top part on one page and
        // the rest on the next, instead of running into the margins of both.
        const OPEN: f64 = 100_000.0;
        let mut drawing_nodes = Vec::new();
        for (index, object) in drawing_objects.iter().enumerate() {
            let anchor_rectangle = object.anchor.rectangle(column_positions, row_positions);
            let rectangle = object.rectangle(anchor_rectangle);
            let [x, y, object_width, object_height] = rectangle;
            let ((from_row, from_column), _) = object.anchor.cell_span();
            let drawing_row = from_row + 1;
            let drawing_column = from_column + 1;
            // render_object turns a picture about its centre. Test that footprint
            // against the body, keeping the original anchor for titles and paint.
            let rotated_picture = matches!(object.content, DrawingContent::Picture { .. })
                && object.rotation.abs() > 1e-9
                && object_width > 0.0
                && object_height > 0.0;
            let (row_in_body, column_in_body, clip_left, clip_top) = if rotated_picture {
                let (w, h) = rotated_box(object_width, object_height, object.rotation);
                let left = x + (object_width - w) / 2.0;
                let top = y + (object_height - h) / 2.0;
                (
                    top + h > origin_y && top < row_positions[region.end_row + 1],
                    left + w > origin_x && left < column_positions[region.end_column + 1],
                    title_width > 0.0 && left < origin_x,
                    title_height > 0.0 && top < origin_y,
                )
            } else {
                (
                    y + object_height >= origin_y && y <= row_positions[region.end_row + 1],
                    x + object_width >= origin_x && x <= column_positions[region.end_column + 1],
                    false,
                    false,
                )
            };
            let row_in_title = repeated_rows
                .is_some_and(|(start, end)| drawing_row >= start && drawing_row <= end);
            let column_in_title = repeated_columns
                .is_some_and(|(start, end)| drawing_column >= start && drawing_column <= end);
            if !(row_in_body || row_in_title) || !(column_in_body || column_in_title) {
                continue;
            }
            let shift_x = if column_in_title {
                -title_origin_x
            } else {
                title_width - origin_x
            };
            let shift_y = if row_in_title {
                -title_origin_y
            } else {
                title_height - origin_y
            };
            let invalid_extent = if object.is_line() {
                object_width <= 0.0 && object_height <= 0.0
            } else {
                object_width <= 0.0 || object_height <= 0.0
            };
            if invalid_extent {
                page.warn(format!(
                    "drawing object {} has no positive anchor extent",
                    object.name
                ));
                continue;
            }
            let id = match &object.content {
                DrawingContent::Picture { .. } | DrawingContent::Placeholder(_) => {
                    format!("drawing-image-{}-{}", page_number, index + 1)
                }
                DrawingContent::Shape(_) => format!("drawing-shape-{}-{}", page_number, index + 1),
                DrawingContent::Chart(_) => format!("drawing-chart-{}-{}", page_number, index + 1),
            };
            let nodes = render_object(&mut page, object, rectangle, &id);
            if nodes.is_empty() {
                continue;
            }
            // On continuation pages, a spill from the previous body must not
            // paint behind the repeated titles. The group clip precedes its translation.
            let clip_left = clip_left && !column_in_title;
            let clip_top = clip_top && !row_in_title;
            let body_clip = (clip_left || clip_top).then(|| {
                let id = format!("drawing-body-{page_number}-{}", index + 1);
                let left = if clip_left { title_width } else { -OPEN };
                let top = if clip_top { title_height } else { -OPEN };
                drawing_clip(&mut page, &id, left, top, width + OPEN, height + OPEN);
                id
            });
            if shift_x.abs() > 1e-12 || shift_y.abs() > 1e-12 || body_clip.is_some() {
                drawing_nodes.push(Node::Group {
                    id: format!("drawing-region-{page_number}-{}", index + 1),
                    nodes,
                    transform: [1.0, 0.0, 0.0, 1.0, shift_x, shift_y],
                    opacity: 1.0,
                    clip_id: body_clip,
                    meta: SourceMeta {
                        kind: "worksheet-drawing-region".into(),
                        source_id: object.name.clone(),
                        ..SourceMeta::default()
                    },
                });
            } else {
                drawing_nodes.extend(nodes);
            }
        }
        if !drawing_nodes.is_empty() {
            // Cut only where the page meets another page. On the outer edges
            // of the sheet a chart's axis labels may sit a little outside its
            // frame, and nothing on the sheet lies beyond them.
            let last_column = column_positions.len().saturating_sub(2);
            let last_row = row_positions.len().saturating_sub(2);
            let left = if region.start_column > 1 { 0.0 } else { -OPEN };
            let top = if region.start_row > 1 { 0.0 } else { -OPEN };
            let right = if region.end_column < last_column {
                width
            } else {
                width + OPEN
            };
            let bottom = if region.end_row < last_row {
                height
            } else {
                height + OPEN
            };
            let clip_id = format!("sheet-drawings-{page_number}");
            drawing_clip(&mut page, &clip_id, left, top, right, bottom);
            page.nodes.push(Node::Group {
                id: format!("sheet-drawings-group-{page_number}"),
                nodes: drawing_nodes,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: Some(clip_id),
                meta: SourceMeta {
                    kind: "worksheet-drawings".into(),
                    source_id: format!("{}!{}", self.name, cell_range_reference(region)),
                    ..SourceMeta::default()
                },
            });
        }
        if ((content_scale - 1.0).abs() > 1e-12 || offset_x.abs() > 1e-12 || offset_y.abs() > 1e-12)
            && !page.nodes.is_empty()
        {
            settle_lines(&mut page.nodes, content_scale);
            page.nodes = vec![Node::Group {
                id: format!("sheet-region-{page_number}"),
                nodes: std::mem::take(&mut page.nodes),
                transform: [content_scale, 0.0, 0.0, content_scale, offset_x, offset_y],
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    kind: "worksheet-region".into(),
                    source_id: format!("{}!{}", self.name, cell_range_reference(region)),
                    ..SourceMeta::default()
                },
            }];
        }
        self.draw_header_footer(
            &mut page,
            styles,
            (region_index, region_count),
            content_scale,
        );
        Ok(page)
    }

    /// Draw the header and footer of the `sequence`-th of `count` pages.
    fn draw_header_footer(
        &self,
        page: &mut Page,
        styles: &Styles,
        (sequence, count): (usize, usize),
        scale: f64,
    ) {
        if self.header_footer.is_empty() {
            return;
        }
        if !self.print_setup.enabled {
            page.warn(format!(
                "header and footer of {} were not drawn: the sheet has no page setup to place them on",
                self.name
            ));
            return;
        }
        let first = self.print_setup.first_page_number.unwrap_or(1);
        let number = (first + sequence as i64 - 1).max(0) as usize;
        let font = styles.font(0);
        render_header_footer(
            page,
            &self.header_footer,
            &self.header_pictures,
            &HeaderFooterFields {
                sequence,
                page: number,
                pages: count,
                sheet: &self.name,
                file_name: self.file_name.as_deref(),
                font_family: &font.family,
                font_size: font.size,
            },
            &PageMargins {
                left: self.print_setup.margin_left,
                right: self.print_setup.margin_right,
                header: self.print_setup.margin_header,
                footer: self.print_setup.margin_footer,
                scale,
            },
        );
    }

    /// A chart sheet prints its chart across the printable area of the page.
    fn render_chart_sheet(
        &self,
        page_number: usize,
        styles: &Styles,
        drawing_objects: &[DrawingObject],
    ) -> Page {
        let mut setup = self.print_setup.clone();
        if !setup.enabled {
            // Excel lays a new chart sheet out landscape on Letter.
            setup = PrintSetup {
                enabled: true,
                paper_width: 792.0,
                paper_height: 612.0,
                ..PrintSetup::default()
            };
        }
        let mut page = Page::new(page_number, setup.paper_width, setup.paper_height, "xlsx");
        page.title.clone_from(&self.name);
        page.description = format!("Chart sheet {}", self.name);
        page.warnings.clone_from(&self.warnings);
        let edges = [0.0, 0.0];
        let rectangles = drawing_objects
            .iter()
            .map(|object| object.rectangle(object.anchor.rectangle(&edges, &edges)))
            .collect::<Vec<_>>();
        let printable = [
            setup.margin_left,
            setup.margin_top,
            (setup.paper_width - setup.margin_left - setup.margin_right).max(1.0),
            (setup.paper_height - setup.margin_top - setup.margin_bottom).max(1.0),
        ];
        let is_chart = |object: &DrawingObject| matches!(object.content, DrawingContent::Chart(_));
        let sized = |rectangle: &[f64; 4]| rectangle[2] > 0.0 && rectangle[3] > 0.0;
        // Excel stretches the chart over the printable area and places the
        // shapes drawn on it inside the chart's own frame. That frame is the
        // coordinate space when the chart has one; a chart written with no
        // extent (openpyxl does this) fills the page and leaves the other
        // shapes at their own size.
        let frame = chart_sheet_frame(
            drawing_objects
                .iter()
                .zip(&rectangles)
                .filter(|(object, rectangle)| is_chart(object) && sized(rectangle))
                .map(|(_, rectangle)| *rectangle),
        )
        .or_else(|| {
            if drawing_objects.iter().any(is_chart) {
                None
            } else {
                chart_sheet_frame(rectangles.iter().copied().filter(sized))
            }
        });
        if frame.is_none() && !drawing_objects.iter().any(is_chart) {
            page.warn(format!("chart sheet {} has no chart to draw", self.name));
        } else {
            let (left, top, scale_x, scale_y) = match frame {
                Some(frame) => (
                    frame[0],
                    frame[1],
                    printable[2] / frame[2],
                    printable[3] / frame[3],
                ),
                None => (0.0, 0.0, 1.0, 1.0),
            };
            for (index, (object, rectangle)) in drawing_objects.iter().zip(rectangles).enumerate() {
                let mapped = if is_chart(object) && !sized(&rectangle) {
                    printable
                } else {
                    [
                        printable[0] + (rectangle[0] - left) * scale_x,
                        printable[1] + (rectangle[1] - top) * scale_y,
                        rectangle[2] * scale_x,
                        rectangle[3] * scale_y,
                    ]
                };
                let id = format!("chart-sheet-{page_number}-{}", index + 1);
                let nodes = render_object(&mut page, object, mapped, &id);
                page.nodes.extend(nodes);
            }
        }
        let chart_sheet = Sheet {
            print_setup: setup,
            ..self.clone()
        };
        chart_sheet.draw_header_footer(&mut page, styles, (1, 1), 1.0);
        page
    }
}

/// The smallest rectangle holding every one given, if any has an area.
fn chart_sheet_frame(rectangles: impl Iterator<Item = [f64; 4]>) -> Option<[f64; 4]> {
    let mut bounds: Option<[f64; 4]> = None;
    for r in rectangles {
        let [x, y, w, h] = r;
        bounds = Some(match bounds {
            None => [x, y, x + w, y + h],
            Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x + w), b[3].max(y + h)],
        });
    }
    bounds
        .map(|b| [b[0], b[1], b[2] - b[0], b[3] - b[1]])
        .filter(|b| b[2] > 0.0 && b[3] > 0.0)
}

fn drawing_clip(page: &mut Page, id: &str, left: f64, top: f64, right: f64, bottom: f64) {
    page.clips.push(crate::ir::ClipPath {
        id: id.into(),
        d: format!(
            "M {} {} H {} V {} H {} Z",
            fmt(left),
            fmt(top),
            fmt(right),
            fmt(bottom),
            fmt(left)
        ),
        transform: IDENTITY,
        fill_rule: "nonzero".into(),
        parent_id: None,
        additional_paths: Vec::new(),
    });
}

#[allow(clippy::too_many_arguments)]
fn rect_node(
    id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    fill: Paint,
    stroke: Stroke,
    kind: &str,
) -> Node {
    Node::Path {
        id,
        d: format!(
            "M {} {} H {} V {} H {} Z",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(y + height),
            fmt(x)
        ),
        fill_rule: "nonzero".into(),
        fill,
        stroke,
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            kind: kind.into(),
            ..SourceMeta::default()
        },
    }
}

/// What a sheet's merged ranges and conditional rules cover, computed once
/// per sheet and shared by every printed page.
struct SheetIndex {
    hidden_by_merge: HashSet<(usize, usize)>,
    merge_starts: HashMap<(usize, usize), MergeRange>,
    /// The merged ranges from top to bottom, each with the last row that it
    /// and those before it reach.
    merges: Vec<(MergeRange, usize)>,
    /// For each populated row, the merged column spans in it, sorted and
    /// joined where they overlap.
    merged_columns: HashMap<usize, Vec<(usize, usize)>>,
    conditional_bounds: Vec<Option<(f64, f64)>>,
}

impl SheetIndex {
    fn new(sheet: &Sheet) -> Result<Self> {
        // merged_hidden_cells counts min(area, populated cells) per range
        // against MAX_MERGE_CHECKS; the populated rows a range spans are
        // never more, so the row spans below cost no more than that.
        let hidden_by_merge = merged_hidden_cells(&sheet.merges, &sheet.cells)?;
        let mut merge_starts = HashMap::new();
        for range in &sheet.merges {
            merge_starts
                .entry((range.start_row, range.start_column))
                .or_insert(*range);
        }
        let mut ranges = merge_starts.values().copied().collect::<Vec<_>>();
        ranges.sort_unstable_by_key(|range| (range.start_row, range.start_column));
        let merges = ranges
            .into_iter()
            .scan(0, |last, range: MergeRange| {
                *last = range.end_row.max(*last);
                Some((range, *last))
            })
            .collect();
        let rows = sheet
            .cells
            .keys()
            .map(|(row, _)| *row)
            .collect::<BTreeSet<_>>();
        let mut merged_columns: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for range in &sheet.merges {
            for row in rows.range(range.start_row..=range.end_row) {
                merged_columns
                    .entry(*row)
                    .or_default()
                    .push((range.start_column, range.end_column));
            }
        }
        for spans in merged_columns.values_mut() {
            spans.sort_unstable();
            let mut joined: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
            for &(start, end) in spans.iter() {
                match joined.last_mut() {
                    Some(last) if start <= last.1 => last.1 = last.1.max(end),
                    _ => joined.push((start, end)),
                }
            }
            *spans = joined;
        }
        let conditional_bounds = sheet
            .conditional_rules
            .iter()
            .map(|rule| conditional_rule_bounds(rule, &sheet.cells))
            .collect();
        Ok(Self {
            hidden_by_merge,
            merge_starts,
            merges,
            merged_columns,
            conditional_bounds,
        })
    }

    /// The merged ranges that reach into a page from the one above it or
    /// before it.
    fn continued(&self, region: MergeRange) -> impl Iterator<Item = MergeRange> + '_ {
        let after = (self.merges).partition_point(|(range, _)| range.start_row <= region.end_row);
        self.merges[..after]
            .iter()
            .rev()
            .take(MAX_CONTINUED_CHECKS)
            .take_while(move |(_, last)| *last >= region.start_row)
            .map(|(range, _)| *range)
            .filter(move |range| {
                range.end_row >= region.start_row
                    && range.end_column >= region.start_column
                    && range.start_column <= region.end_column
                    && (range.start_row < region.start_row
                        || range.start_column < region.start_column)
            })
    }

    /// Whether any merged range covers this cell, its first cell included.
    fn merged(&self, row: usize, column: usize) -> bool {
        self.merged_columns.get(&row).is_some_and(|spans| {
            let after = spans.partition_point(|(start, _)| *start <= column);
            after > 0 && spans[after - 1].1 >= column
        })
    }
}

fn merged_hidden_cells(
    ranges: &[MergeRange],
    cells: &BTreeMap<(usize, usize), Cell>,
) -> Result<HashSet<(usize, usize)>> {
    merged_populated_cells(ranges, cells, false)
}

/// The positions merged ranges cover, without each range's top-left cell
/// unless `with_start`, walking a range cell by cell only while it is no
/// larger than the populated cells and otherwise testing those cells.
fn merged_populated_cells(
    ranges: &[MergeRange],
    cells: &BTreeMap<(usize, usize), Cell>,
    with_start: bool,
) -> Result<HashSet<(usize, usize)>> {
    // Only populated cells are ever drawn, so only they need marking. Walking
    // every position of A1:XFD1048576 would take 17 billion steps.
    let mut hidden = HashSet::new();
    let mut checks = 0usize;
    for range in ranges {
        let rows = range.end_row - range.start_row + 1;
        let columns = range.end_column - range.start_column + 1;
        let area = rows.saturating_mul(columns);
        checks = checks.saturating_add(area.min(cells.len()));
        if checks > MAX_MERGE_CHECKS {
            return Err(Error::LimitExceeded(format!(
                "XLSX merged ranges need more than {MAX_MERGE_CHECKS} cell checks"
            )));
        }
        let covers = |row: usize, column: usize| {
            (with_start || row != range.start_row || column != range.start_column)
                && (range.start_row..=range.end_row).contains(&row)
                && (range.start_column..=range.end_column).contains(&column)
        };
        if area <= cells.len() {
            for row in range.start_row..=range.end_row {
                for column in range.start_column..=range.end_column {
                    if covers(row, column) {
                        hidden.insert((row, column));
                    }
                }
            }
        } else {
            hidden.extend(
                cells
                    .keys()
                    .filter(|(row, column)| covers(*row, *column))
                    .copied(),
            );
        }
    }
    Ok(hidden)
}

/// Tracks where a worksheet's next `<row>` and `<c>` sit. ECMA-376 makes
/// `r` optional on both: a row without it follows the previous row, and a
/// cell without it follows the previous cell in its row. Some generators
/// (streaming writers, older converters) leave every `r` out.
#[derive(Default)]
pub(super) struct CellCursor {
    row: usize,
    column: usize,
}

impl CellCursor {
    pub(super) fn start_row(&mut self, start: &quick_xml::events::BytesStart<'_>) -> usize {
        self.row = attribute(start, b"r")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|row| (1..=MAX_SHEET_ROW).contains(row))
            .unwrap_or_else(|| (self.row + 1).min(MAX_SHEET_ROW));
        self.column = 0;
        self.row
    }

    /// The cell's position: its own `r` when that is a valid reference,
    /// otherwise the next column of the current row. `None` only past the
    /// sheet's last column.
    pub(super) fn cell(
        &mut self,
        start: &quick_xml::events::BytesStart<'_>,
    ) -> Option<(usize, usize)> {
        let position = attribute(start, b"r")
            .and_then(|reference| parse_cell_reference(&reference))
            .or_else(|| {
                let column = self.column + 1;
                (column <= MAX_SHEET_COLUMN).then_some((self.row.max(1), column))
            })?;
        self.column = position.1;
        Some(position)
    }
}

fn parse_cell_reference(value: &str) -> Option<(usize, usize)> {
    let value = value.replace('$', "");
    let split = value.find(|character: char| character.is_ascii_digit())?;
    let (letters, digits) = value.split_at(split);
    let row = digits.parse::<usize>().ok()?;
    let mut column = 0usize;
    for byte in letters.bytes() {
        let upper = byte.to_ascii_uppercase();
        if !upper.is_ascii_uppercase() {
            return None;
        }
        column = column
            .checked_mul(26)?
            .checked_add((upper - b'A' + 1) as usize)?;
    }
    // Excel's own grid ends at row 1,048,576 and column XFD (16,384); a
    // reference past it would size the page grid by a number from the file.
    ((1..=MAX_SHEET_ROW).contains(&row) && (1..=MAX_SHEET_COLUMN).contains(&column))
        .then_some((row, column))
}

fn parse_merge_range(value: &str) -> Option<MergeRange> {
    let mut parts = value.split(':');
    let (start_row, start_column) = parse_cell_reference(parts.next()?)?;
    let (end_row, end_column) = parse_cell_reference(parts.next().unwrap_or(value))?;
    Some(MergeRange {
        start_row: start_row.min(end_row),
        start_column: start_column.min(end_column),
        end_row: start_row.max(end_row),
        end_column: start_column.max(end_column),
    })
}

fn split_print_axis(start: usize, end: usize, breaks: &[usize]) -> Vec<(usize, usize)> {
    if start > end {
        return Vec::new();
    }
    let mut output = Vec::new();
    let mut current = start;
    for breakpoint in breaks {
        if *breakpoint >= current && *breakpoint < end {
            output.push((current, *breakpoint));
            current = breakpoint.saturating_add(1);
        }
    }
    output.push((current, end));
    output
}

/// Split rows or columns so that each part fits. The repeated `titles` take
/// room only on the pages after the one that holds them.
fn split_axis_by_limits(
    start: usize,
    end: usize,
    maximum_points: f64,
    maximum_items: usize,
    titles: Option<(usize, usize)>,
    size: impl Fn(usize) -> f64,
) -> Vec<(usize, usize)> {
    if start > end {
        return Vec::new();
    }
    let mut output = Vec::new();
    let mut segment_start = start;
    let repeated = |segment_start: usize| match titles {
        Some((first, last)) if segment_start > last => {
            (first..=last).map(|index| size(index).max(0.0)).sum()
        }
        _ => 0.0,
    };
    let mut points: f64 = repeated(start);
    let mut items = 0usize;
    for index in start..=end {
        let item_points = size(index).max(0.0);
        if items > 0 && (points + item_points > maximum_points || items >= maximum_items.max(1)) {
            output.push((segment_start, index - 1));
            segment_start = index;
            points = repeated(index);
            items = 0;
        }
        points += item_points;
        items += 1;
    }
    output.push((segment_start, end));
    output
}

fn cell_range_reference(range: MergeRange) -> String {
    format!(
        "{}:{}",
        cell_reference(range.start_row, range.start_column),
        cell_reference(range.end_row, range.end_column)
    )
}

pub(super) fn cell_reference(row: usize, mut column: usize) -> String {
    let mut letters = Vec::new();
    while column > 0 {
        column -= 1;
        letters.push((b'A' + (column % 26) as u8) as char);
        column /= 26;
    }
    letters.reverse();
    format!("{}{row}", letters.into_iter().collect::<String>())
}

/// The width of a column whose file width is `width`, counted in digits of
/// `digit_width` pixels, padding included.
fn column_width_to_points(width: f64, digit_width: f64) -> f64 {
    let pixels = ((256.0 * width + (128.0 / digit_width).floor()) / 256.0 * digit_width).floor();
    pixels * 0.75
}

/// A column Excel gives no width: eight digits and their padding, rounded up
/// to a multiple of eight pixels.
fn default_column_points(digit_width: f64) -> f64 {
    ((8.0 * digit_width + 5.0) / 8.0).ceil() * 8.0 * 0.75
}

/// The text a stored string stands for. Excel writes characters XML cannot
/// hold, and carriage returns, as `_x000D_`, and `_x005F_` for an underscore
/// that would read as the start of one. It shows no carriage return.
pub(super) fn shown_text(stored: &str) -> String {
    let mut output = String::with_capacity(stored.len().min(MAX_CELL_CHARACTERS * 3));
    let mut rest = stored;
    while let Some(at) = rest.find("_x") {
        let code = rest
            .get(at + 2..at + 6)
            .filter(|code| code.bytes().all(|digit| digit.is_ascii_hexdigit()))
            .filter(|_| rest.as_bytes().get(at + 6) == Some(&b'_'))
            .and_then(|code| u32::from_str_radix(code, 16).ok())
            .and_then(char::from_u32);
        let Some(character) = code else {
            output.push_str(&rest[..at + 2]);
            rest = &rest[at + 2..];
            continue;
        };
        output.push_str(&rest[..at]);
        if !character.is_control() || matches!(character, '\n' | '\t') {
            output.push(character);
        }
        rest = &rest[at + 7..];
    }
    output.push_str(rest);
    if output.contains('\r') {
        output = output.replace("\r\n", "\n").replace('\r', "\n");
    }
    output
}

fn decode_xlsx_text(text: &quick_xml::events::BytesText<'_>, context: &str) -> Result<String> {
    let decoded = text
        .decode()
        .map_err(|error| Error::InvalidInput(format!("invalid {context}: {error}")))?;
    quick_xml::escape::unescape(&decoded)
        .map(|value| value.into_owned())
        .map_err(|error| Error::InvalidInput(format!("invalid XML escape in {context}: {error}")))
}

fn decode_xlsx_reference(
    reference: &quick_xml::events::BytesRef<'_>,
    context: &str,
) -> Result<String> {
    decode_xml_reference(reference, context)
}

pub(super) fn fmt(value: f64) -> String {
    crate::svg::number(value, 4)
}

fn deduplicate(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_icon_rules_warn_by_worksheet_not_by_cell() {
        let xml = r#"<worksheet xmlns:a="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:b="http://schemas.microsoft.com/office/excel/2006/main">
          <extLst><ext uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}"><a:conditionalFormattings>
            <a:conditionalFormatting><a:cfRule type="iconSet"><a:iconSet iconSet="3Stars"/></a:cfRule><b:sqref>B2:B5 D2:D5</b:sqref></a:conditionalFormatting>
            <a:conditionalFormatting><a:cfRule type="dataBar"><a:dataBar/></a:cfRule><b:sqref>A1:A2</b:sqref></a:conditionalFormatting>
            <a:conditionalFormatting><a:cfRule type="iconSet"><a:iconSet custom="1"><a:cfIcon iconSet="NoIcons" iconId="0"/></a:iconSet></a:cfRule><b:sqref>F2:F6</b:sqref></a:conditionalFormatting>
          </a:conditionalFormattings></ext></extLst></worksheet>"#;
        let mut warnings = vec![];
        assert!(
            parse_conditional_rules(xml.as_bytes(), &Palette::default(), 1000, &mut warnings)
                .unwrap()
                .is_empty()
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("B2:B5, D2:D5, F2:F6"));
        assert!(warnings[0].contains("x14 iconSet"));
        warnings.clear();
        let other = xml.replace(
            "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main",
            "urn:other",
        );
        parse_conditional_rules(other.as_bytes(), &Palette::default(), 1000, &mut warnings)
            .unwrap();
        assert!(warnings.is_empty());
    }

    #[test]
    fn phonetic_guides_are_not_part_of_cell_text() {
        let shared = r#"<sst><si><t>Plain</t><rPh sb="0" eb="1"><t>ふりがな</t></rPh><phoneticPr fontId="1"/></si><si><r><t>東京</t></r><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si></sst>"#;
        assert_eq!(
            parse_shared_strings(shared.as_bytes(), 1_000).unwrap(),
            ["Plain", "東京"].map(Arc::<str>::from)
        );

        let sheet = r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>大阪</t><rPh sb="0" eb="2"><t>オオサカ</t></rPh></is></c></row></sheetData></worksheet>"#;
        let parsed = parse_sheet(
            sheet.as_bytes(),
            "Sheet1",
            &[],
            &Styles::default(),
            &Relationships::default(),
            "xl/worksheets/sheet1.xml",
            Vec::new(),
            PrintTitles::default(),
            1_000,
        )
        .unwrap();
        assert_eq!(&*parsed.cells[&(1, 1)].value, "大阪");
    }

    #[test]
    fn parses_excel_cell_references() {
        assert_eq!(parse_cell_reference("A1"), Some((1, 1)));
        assert_eq!(parse_cell_reference("$AA$42"), Some((42, 27)));
        assert_eq!(cell_reference(42, 27), "AA42");
    }

    #[test]
    fn formats_excel_dates_times_and_elapsed_hours() {
        let styles = Styles::default();
        let style = |number_format_id| CellStyle {
            number_format_id,
            ..CellStyle::default()
        };
        assert_eq!(styles.format_value("45292", &style(14)), "1/1/2024");
        assert_eq!(styles.format_value("0.5", &style(18)), "12:00 PM");
        assert_eq!(styles.format_value("1.5", &style(46)), "36:00:00");
        // 13:05 and 23:59:59.6 as Excel stores them, a hair off the exact time.
        assert_eq!(
            styles.format_value("0.54513888888888884", &style(18)),
            "1:05 PM"
        );
        assert_eq!(
            styles.format_value("0.99999537037037035", &style(21)),
            "0:00:00"
        );

        let mut styles_1904 = Styles {
            date_1904: true,
            ..Styles::default()
        };
        assert_eq!(styles_1904.format_value("0", &style(14)), "1/1/1904");
        styles_1904.date_1904 = false;
    }

    #[test]
    fn formats_excel_numeric_patterns() {
        let mut styles = Styles::default();
        styles.custom_number_formats.insert(200, "¥#,##0.00".into());
        let style = |number_format_id| CellStyle {
            number_format_id,
            ..CellStyle::default()
        };
        assert_eq!(styles.format_value("12345.6", &style(4)), "12,345.60");
        assert_eq!(styles.format_value("12345.6", &style(200)), "¥12,345.60");
        assert_eq!(styles.format_value("0.125", &style(10)), "12.50%");
        assert_eq!(styles.format_value("1234", &style(11)), "1.23E+03");
        assert_eq!(styles.format_value("0.000123", &style(11)), "1.23E-04");
        styles.custom_number_formats.insert(201, "0.0E-0".into());
        assert_eq!(styles.format_value("98765", &style(201)), "9.9E4");
        assert_eq!(styles.format_value("-1234", &style(37)), "(1,234)");
    }

    #[test]
    fn selects_conditional_sections_on_raw_serials() {
        let style = CellStyle {
            number_format_id: 200,
            ..CellStyle::default()
        };
        for offset in [0, 1462] {
            let mut styles = Styles {
                date_1904: offset != 0,
                ..Styles::default()
            };
            let serial = |n: i32| (n - offset).to_string();
            let era = r#"ggge"年"m"月"d"日""#;
            styles.custom_number_formats.insert(
                200,
                format!(
                    r#"[<={}][$-ja-JP]{era};[>={}]{era};ggg"元年"m"月"d"日";@"#,
                    serial(43585),
                    serial(43831)
                ),
            );
            for (day, expected) in [
                (43585, "平成31年4月30日"),
                (43586, "令和元年5月1日"),
                (43593, "令和元年5月8日"),
                (43830, "令和元年12月31日"),
                (43831, "令和2年1月1日"),
            ] {
                assert_eq!(styles.format_value(&serial(day), &style), expected);
            }
            styles.custom_number_formats.insert(200, era.into());
            assert_eq!(styles.format_value(&serial(43593), &style), "令和1年5月8日");
        }
    }

    #[test]
    fn conditional_dates_keep_literals_colours_and_numeric_branches() {
        let style = CellStyle {
            number_format_id: 200,
            ..CellStyle::default()
        };
        let mut styles = Styles::default();
        styles.custom_number_formats.insert(
            200,
            r#"[Red][<43586]"前;日"yyyy;[Blue][>43830]"翌"\;yyyy;[Green]"元"yyyy"#.into(),
        );
        for (raw, expected, color) in [
            ("43585", "前;日2019", "#FF0000"),
            ("43586", "元2019", "#00FF00"),
            ("43831", "翌;2020", "#0000FF"),
        ] {
            assert_eq!(styles.format_value(raw, &style), expected);
            assert_eq!(styles.value_color(raw, &style).as_deref(), Some(color));
        }
        styles
            .custom_number_formats
            .insert(200, "[=43585.5]0.00;yyyy-mm-dd".into());
        assert_eq!(styles.format_value("43585.5", &style), "43585.50");
        assert_eq!(styles.format_value("43586", &style), "2019-05-01");
        assert_eq!(conditional_section(1.0, "[<>1]yyyy;0"), Some("0"));
        for code in ["[<bad]yyyy;0", "[>NaN]yyyy;0", "[Red]0;yyyy"] {
            assert_eq!(conditional_section(1.0, code), None);
        }
        // Numbers choose their section the same way.
        assert_eq!(conditional_section(1.0, "[>2]0;0.00"), Some("0.00"));
    }

    #[test]
    fn formats_japanese_dates_eras_and_general() {
        let mut styles = Styles::default();
        let style = |number_format_id| CellStyle {
            number_format_id,
            ..CellStyle::default()
        };
        // Japanese Excel writes these ids with no format code of their own.
        assert_eq!(styles.format_value("45000", &style(31)), "2023年3月15日");
        assert_eq!(styles.format_value("45000", &style(57)), "R5.3.15");
        assert_eq!(styles.format_value("45000", &style(58)), "令和5年3月15日");
        assert_eq!(styles.format_value("45000", &style(34)), "2023年3月");
        assert_eq!(styles.format_value("45000", &style(35)), "3月15日");
        assert_eq!(styles.format_value("0.75", &style(32)), "18時00分");
        // The last day of 昭和 and the first of 平成.
        styles
            .custom_number_formats
            .insert(200, "ggge\"年\"m\"月\"d\"日\"".into());
        assert_eq!(styles.format_value("32515", &style(200)), "昭和64年1月7日");
        assert_eq!(styles.format_value("32516", &style(200)), "平成1年1月8日");
        styles
            .custom_number_formats
            .insert(201, "gg ee.mm.dd".into());
        assert_eq!(styles.format_value("45000", &style(201)), "令 05.03.15");

        styles
            .custom_number_formats
            .insert(202, "[DBNum1][$-411]G/標準".into());
        styles
            .custom_number_formats
            .insert(203, "G/標準\"個\"".into());
        styles
            .custom_number_formats
            .insert(204, "General\" pcs\"".into());
        assert_eq!(styles.format_value("123", &style(202)), "百二十三");
        assert_eq!(styles.format_value("5", &style(203)), "5個");
        assert_eq!(styles.format_value("-2.5", &style(203)), "-2.5個");
        assert_eq!(styles.format_value("3", &style(204)), "3 pcs");
    }

    #[test]
    fn formats_what_japanese_forms_use() {
        let mut styles = Styles::default();
        let style = CellStyle {
            number_format_id: 200,
            ..CellStyle::default()
        };
        let postal = "[<=999]000;[<=9999]000-00;000-0000";
        for (code, raw, expected) in [
            ("m\"月\"d\"日\"(aaa)", "45651", "12月25日(水)"),
            ("aaaa", "45651", "水曜日"),
            (
                "[$-411]ggge\"年\"m\"月\"d\"日\"\\(aaa\\);@",
                "45651",
                "令和6年12月25日(水)",
            ),
            (postal, "1000001", "100-0001"),
            (postal, "123", "123"),
            (postal, "12345", "001-2345"),
            (
                "[<43586]ggge\"年\";[<43831]\"令和元年\";ggge\"年\"",
                "43600",
                "令和元年",
            ),
            (
                "[DBNum1][$-411]ggge\"年\"m\"月\"d\"日\"",
                "43459",
                "平成三十年十二月二十五日",
            ),
            ("[DBNum1]yyyy\"年\"", "45651", "二〇二四年"),
            ("[DBNum3]yyyy/mm/dd", "45651", "２０２４/１２/２５"),
            ("[m]:ss", "0.0625", "90:00"),
            ("[hh]\"時間\"mm\"分\"", "1.25", "30時間00分"),
            ("h:mm:ss.000", "0.5000014", "12:00:00.121"),
            ("m", "45651", "12"),
            ("mmmmm", "45651", "D"),
            ("0.##", "2.5", "2.5"),
        ] {
            styles.custom_number_formats.insert(200, code.into());
            assert_eq!(styles.format_value(raw, &style), expected, "{code}");
        }
        styles.custom_number_formats.insert(200, "@\"様\"".into());
        assert_eq!(
            &*styles.format_shared_text(&"山田".into(), &style),
            "山田様"
        );
    }

    #[test]
    fn formats_japanese_era_year_without_month_or_day() {
        let mut styles = Styles::default();
        let style = CellStyle {
            number_format_id: 200,
            ..CellStyle::default()
        };
        for (code, raw, expected) in [
            ("[$-411]ggge;@", "43585", "平成31"),
            ("[$-411]ggge;@", "43831", "令和2"),
            (r#"[$-ja-JP]GGGEE"年";@"#, "43831", "令和02年"),
            (r#"[$-411]ggg"元年""#, "43593", "令和元年"),
            (r#"00000"ggg""#, "123", "00123ggg"),
            ("ge", "43593", "R1"),
            ("[$-411]gge", "43831", "令2"),
            (r#""ggge"00000"#, "123", "ggge00123"),
            ("00000;ggge", "123", "00123"),
            ("0.00E+00", "123", "1.23E+02"),
            ("General", "123", "123"),
            ("G/標準", "123", "123"),
        ] {
            styles.custom_number_formats.insert(200, code.into());
            assert_eq!(styles.format_value(raw, &style), expected, "{code}");
        }
    }

    #[test]
    fn evaluates_nested_formula_functions_and_comparisons() {
        let cells = BTreeMap::from([
            (
                (2, 2),
                Cell {
                    row: 2,
                    column: 2,
                    raw_value: "7".into(),
                    ..Cell::default()
                },
            ),
            (
                (3, 2),
                Cell {
                    row: 3,
                    column: 2,
                    formula: "IF(6<B2,ROUND(9.6,0),0)".into(),
                    ..Cell::default()
                },
            ),
        ]);
        let mut operations = 0;
        let value = evaluate_formula_position(
            (3, 2),
            &cells,
            &FormulaContext::default(),
            &mut FormulaMemo::default(),
            &mut HashSet::new(),
            &mut operations,
            0,
        )
        .and_then(|value| value.as_number());
        assert_eq!(value, Some(10.0));
    }

    #[test]
    fn numeric_aggregates_distinguish_error_cells_from_identical_text() {
        let xml = r#"<worksheet><sheetData>
            <row r="1"><c r="A1"><v>1</v></c><c r="B1" t="e"><v>#DIV/0!</v></c><c r="C1"><v>3.25</v></c></row>
            <row r="2"><c r="A2"><v>1</v></c><c r="B2" t="inlineStr"><is><t>#DIV/0!</t></is></c><c r="C2"><v>3.25</v></c></row>
            <row r="3"><c r="B3" t="e"><f>1/0</f><v>#DIV/0!</v></c></row>
        </sheetData></worksheet>"#;
        let mut sheet = parse_sheet(
            xml.as_bytes(),
            "Audit",
            &[],
            &Styles::default(),
            &Relationships::default(),
            "xl/worksheets/sheet1.xml",
            Vec::new(),
            PrintTitles::default(),
            1_000,
        )
        .unwrap();
        let mut context = FormulaContext::default();
        context.external_values.insert(
            CellTarget {
                sheet: "Other".into(),
                row: 1,
                column: 2,
            },
            scalar_from_cell_text("#DIV/0!", "#DIV/0!".into(), "e"),
        );
        let mut evaluate = |formula: &str| {
            sheet.cells.insert(
                (4, 1),
                Cell {
                    formula: formula.into(),
                    ..Cell::default()
                },
            );
            evaluate_formula_position(
                (4, 1),
                &sheet.cells,
                &context,
                &mut FormulaMemo::default(),
                &mut HashSet::new(),
                &mut 0,
                0,
            )
        };
        for (name, numeric) in [
            ("SUM", 4.25),
            ("AVERAGE", 2.125),
            ("MIN", 1.),
            ("MAX", 3.25),
        ] {
            for args in ["A1:C1", "A1,B1,C1", "A1,B3,C1", "A1,Other!B1,C1"] {
                let formula = format!("{name}({args})");
                assert_eq!(
                    evaluate(&formula),
                    Some(FormulaScalar::Error("#DIV/0!".into())),
                    "{formula}"
                );
            }
            assert_eq!(
                evaluate(&format!("{name}(A2:C2)")),
                Some(FormulaScalar::Number(numeric))
            );
        }
        for args in ["A1:C1", "A2:C2", "A1,B1,C1", "A1,B2,C1"] {
            assert_eq!(
                evaluate(&format!("COUNT({args})")),
                Some(FormulaScalar::Number(2.))
            );
            assert_eq!(
                evaluate(&format!("COUNTA({args})")),
                Some(FormulaScalar::Number(3.))
            );
        }
    }

    #[test]
    fn numeric_aggregates_ignore_referenced_text_but_not_numeric_literals() {
        let xml = r#"<worksheet><sheetData>
            <row r="1"><c r="A1"><v>100</v></c></row>
            <row r="2"><c r="A2" t="inlineStr"><is><t>00123</t></is></c></row>
            <row r="3"><c r="A3" t="s"><v>0</v></c></row>
            <row r="4"><c r="A4" t="str"><f>7</f><v>00007</v></c></row>
            <row r="5"><c r="A5"><v>0</v></c></row>
            <row r="6"><c r="A6"><v>123</v></c></row>
        </sheetData></worksheet>"#;
        let mut sheet = parse_sheet(
            xml.as_bytes(),
            "Audit",
            &["00456".into()],
            &Styles::default(),
            &Relationships::default(),
            "xl/worksheets/sheet1.xml",
            Vec::new(),
            PrintTitles::default(),
            1_000,
        )
        .unwrap();
        assert_eq!(&*sheet.cells[&(4, 1)].value, "00007");
        let mut context = FormulaContext::default();
        context.external_values.insert(
            CellTarget {
                sheet: "IDs".into(),
                row: 1,
                column: 1,
            },
            FormulaScalar::Text("00123".into()),
        );
        for (formula, expected) in [
            ("SUM(A1:A5)", Some(100.0)),
            ("COUNT(A1:A5)", Some(2.0)),
            ("AVERAGE(A1:A5)", Some(50.0)),
            ("AVERAGE(A2:A3)", None),
            ("MAX(A1:A5)", Some(100.0)),
            ("MIN(A2:A3)", Some(0.0)),
            ("SUM(A2,A3,A4,A6)", Some(123.0)),
            ("SUM(A2:A4)", Some(0.0)),
            ("COUNT(A2)", Some(0.0)),
            ("COUNT(IDs!A1)", Some(0.0)),
            (r#"COUNT("00123")"#, Some(1.0)),
            ("A2+1", Some(124.0)),
            ("LEN(A2)", Some(5.0)),
        ] {
            sheet.cells.insert(
                (1, 2),
                Cell {
                    formula: formula.into(),
                    ..Cell::default()
                },
            );
            let result = evaluate_formula_position(
                (1, 2),
                &sheet.cells,
                &context,
                &mut FormulaMemo::default(),
                &mut HashSet::new(),
                &mut 0,
                0,
            );
            assert_eq!(result, expected.map(FormulaScalar::Number), "{formula}");
            if let Some(FormulaScalar::Number(value)) = result {
                assert_ne!(value.to_string(), "-0", "{formula}");
            }
        }
    }

    #[test]
    fn evaluates_conditional_aggregate_formula_functions() {
        let cells = BTreeMap::from([
            (
                (1, 1),
                Cell {
                    row: 1,
                    column: 1,
                    value: "East".into(),
                    ..Cell::default()
                },
            ),
            (
                (2, 1),
                Cell {
                    row: 2,
                    column: 1,
                    value: "West".into(),
                    ..Cell::default()
                },
            ),
            (
                (3, 1),
                Cell {
                    row: 3,
                    column: 1,
                    value: "East".into(),
                    ..Cell::default()
                },
            ),
            (
                (1, 2),
                Cell {
                    row: 1,
                    column: 2,
                    raw_value: "10".into(),
                    ..Cell::default()
                },
            ),
            (
                (2, 2),
                Cell {
                    row: 2,
                    column: 2,
                    raw_value: "20".into(),
                    ..Cell::default()
                },
            ),
            (
                (3, 2),
                Cell {
                    row: 3,
                    column: 2,
                    raw_value: "30".into(),
                    ..Cell::default()
                },
            ),
            (
                (1, 3),
                Cell {
                    row: 1,
                    column: 3,
                    formula: "COUNTIF(A1:A3,\"e*\")".into(),
                    ..Cell::default()
                },
            ),
            (
                (2, 3),
                Cell {
                    row: 2,
                    column: 3,
                    formula: "SUMIF(A1:A3,\"east\",B1:B3)".into(),
                    ..Cell::default()
                },
            ),
            (
                (3, 3),
                Cell {
                    row: 3,
                    column: 3,
                    formula: "AVERAGEIF(B1:B3,\">10\")".into(),
                    ..Cell::default()
                },
            ),
            (
                (1, 4),
                Cell {
                    row: 1,
                    column: 4,
                    formula: "COUNTIFS(A1:A3,\"east\",B1:B3,\">20\")".into(),
                    ..Cell::default()
                },
            ),
            (
                (2, 4),
                Cell {
                    row: 2,
                    column: 4,
                    formula: "SUMIFS(B1:B3,A1:A3,\"east\",B1:B3,\">10\")".into(),
                    ..Cell::default()
                },
            ),
            (
                (3, 4),
                Cell {
                    row: 3,
                    column: 4,
                    formula: "AVERAGEIFS(B1:B3,A1:A3,\"east\")".into(),
                    ..Cell::default()
                },
            ),
        ]);
        for (position, expected) in [
            ((1, 3), 2.0),
            ((2, 3), 40.0),
            ((3, 3), 25.0),
            ((1, 4), 1.0),
            ((2, 4), 30.0),
            ((3, 4), 20.0),
        ] {
            let mut operations = 0;
            let value = evaluate_formula_position(
                position,
                &cells,
                &FormulaContext::default(),
                &mut FormulaMemo::default(),
                &mut HashSet::new(),
                &mut operations,
                0,
            )
            .and_then(|value| value.as_number());
            assert_eq!(value, Some(expected));
        }
    }

    #[test]
    fn unescapes_formula_comparison_entities() {
        let text = quick_xml::events::BytesText::from_escaped("6&lt;B2");
        assert_eq!(decode_xlsx_text(&text, "formula").unwrap(), "6<B2");
    }

    #[test]
    fn formats_excel_fractions() {
        let mut styles = Styles::default();
        let style = |number_format_id| CellStyle {
            number_format_id,
            ..CellStyle::default()
        };
        assert_eq!(styles.format_value("2.75", &style(12)), "2 3/4");
        assert_eq!(styles.format_value("0.3", &style(13)), "3/10");
        for (format, value, expected) in [
            ("# ?/?", "1.5", "1 1/2"),
            ("# ?/?", "-1.25", "-1 1/4"),
            ("# ?/?", "2", "2"),
            ("# ?/?", "0", "0"),
            ("# ?/?", "0.5", "1/2"),
            ("0 ?/?", "0.5", "0 1/2"),
            ("# ??/??", "3.14159", "3 14/99"),
            ("?/?", "1.5", "3/2"),
            ("# ?/8", "0.3", "2/8"),
            ("# ?/4", "2.9", "3"),
            ("#,##0 ?/?", "12345.5", "12,345 1/2"),
            ("\"約\"# ?/?\" kg\"", "1.5", "約1 1/2 kg"),
            ("0.00 kg/m", "3", "3.00 kg/m"),
        ] {
            styles.custom_number_formats.insert(200, format.into());
            assert_eq!(
                styles.format_value(value, &style(200)),
                expected,
                "{format}"
            );
        }
    }

    #[test]
    fn repeated_titles_take_room_only_after_the_page_that_holds_them() {
        let pages = |rows| split_axis_by_limits(1, rows, 100.0, usize::MAX, Some((1, 3)), |_| 10.0);
        // Ten rows fit the first page with its own three title rows.
        assert_eq!(pages(10), [(1, 10)]);
        // Later pages have room for seven beside the repeated ones.
        assert_eq!(pages(20), [(1, 10), (11, 17), (18, 20)]);
    }
}
