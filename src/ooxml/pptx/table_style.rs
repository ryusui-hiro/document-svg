//! Table styles (`ppt/tableStyles.xml`): the fills, borders and text that a
//! table takes from the style its `<a:tableStyleId>` names, for the whole
//! table, its bands, and its first and last rows and columns.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::EMU_PER_POINT;
use super::style::{StyleColor, StyleColorBase, StyleReference, is_color_transform};
use super::text::CellText;
use super::theme::Theme;
use crate::error::{Error, Result};
use crate::ir::Paint;
use crate::ooxml::{attribute, color_from_hex, local_name, parse_i64};

const MAX_TABLE_STYLES: usize = 512;

/// The parts of a table, from the one every cell takes to the one that wins
/// over all others.
const PARTS: [&str; 13] = [
    "wholeTbl", "band1H", "band2H", "band1V", "band2V", "lastCol", "firstCol", "lastRow",
    "firstRow", "seCell", "swCell", "neCell", "nwCell",
];

#[derive(Clone, Debug)]
enum StyleFill {
    None,
    Color(StyleColor),
    /// `<a:fillRef idx>`.
    Theme(usize, StyleColor),
}

#[derive(Clone, Debug, Default)]
struct StyleBorder {
    width: Option<f64>,
    theme_line: Option<usize>,
    /// `None` until a colour or `<a:noFill>` is read.
    color: Option<Option<StyleColor>>,
}

#[derive(Clone, Debug, Default)]
struct PartStyle {
    fill: Option<StyleFill>,
    /// Left, right, top, bottom, between rows, between columns.
    borders: [Option<StyleBorder>; 6],
    text_color: Option<StyleColor>,
    bold: Option<bool>,
    italic: Option<bool>,
}

#[derive(Clone, Debug, Default)]
struct TableStyle {
    parts: [Option<PartStyle>; PARTS.len()],
}

/// The table styles of a presentation, by ID.
#[derive(Clone, Debug, Default)]
pub(super) struct TableStyles {
    styles: HashMap<String, TableStyle>,
}

/// Which parts of its style a table asks for (`<a:tblPr firstRow bandRow …>`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TableParts {
    pub(super) first_row: bool,
    pub(super) last_row: bool,
    pub(super) first_column: bool,
    pub(super) last_column: bool,
    pub(super) band_rows: bool,
    pub(super) band_columns: bool,
}

/// A border as drawn: its paint and width, and how strong its claim is on an
/// edge that two cells share.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Border {
    pub(super) paint: Paint,
    pub(super) width: f64,
    pub(super) dash: Vec<f64>,
    pub(super) rank: usize,
}

/// The rank of a border that the cell itself sets, over any of a style's.
pub(super) const OWN_BORDER: usize = PARTS.len();

/// What the style gives one cell.
#[derive(Clone, Debug, Default)]
pub(super) struct CellStyle {
    pub(super) fill: Option<Paint>,
    /// Left, right, top and bottom.
    pub(super) borders: [Option<Border>; 4],
    pub(super) text: CellText,
}

impl TableStyles {
    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut result = Self::default();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut current = None::<(String, TableStyle)>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "PPTX table-style event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "tblStyle" {
                        current = Some((
                            attribute(&start, b"styleId").unwrap_or_default(),
                            TableStyle::default(),
                        ));
                    } else if let Some((_, style)) = current.as_mut() {
                        style.read(&start, &name, &stack);
                    }
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if let Some((_, style)) = current.as_mut() {
                        style.read(&start, &name, &stack);
                    }
                }
                Event::End(end) => {
                    if local_name(end.name().as_ref()) == b"tblStyle"
                        && let Some((id, style)) = current.take()
                        && result.styles.len() < MAX_TABLE_STYLES
                    {
                        result.styles.insert(id.to_ascii_uppercase(), style);
                    }
                    stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        Ok(result)
    }

    /// The style `id`, from the file or, as in files other programs write,
    /// from those PowerPoint has built in. `None` when it is neither.
    pub(super) fn get(&self, id: &str) -> Option<StyleOfTable> {
        let id = id.trim().to_ascii_uppercase();
        if let Some(style) = self.styles.get(&id) {
            return Some(StyleOfTable(style.clone()));
        }
        let xml = built_in(&id)?;
        let styles = Self::parse(xml.as_bytes(), usize::MAX).ok()?;
        styles.styles.into_values().next().map(StyleOfTable)
    }
}

/// PowerPoint's own table styles that other programs name without writing
/// them down: Medium Style 2, which is the default, and the two plain ones.
fn built_in(id: &str) -> Option<String> {
    let accent = match id {
        "{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}" => "dk1",
        "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" => "accent1",
        "{21E4AEA4-8DFA-4A89-87EB-49C32662AFE0}" => "accent2",
        "{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}" => "accent3",
        "{00A15C55-8517-42AA-B614-E9B94910E393}" => "accent4",
        "{7DF18680-E054-41AD-8BC1-D1AEF772440D}" => "accent5",
        "{93296810-A885-4BE3-A3E7-6D5BEEA58F35}" => "accent6",
        "{5940675A-B579-460E-94D1-54222C63F5DA}" => {
            let line = |side: &str| {
                format!(
                    r#"<{side}><ln w="12700"><solidFill><schemeClr val="tx1"/></solidFill></ln></{side}>"#
                )
            };
            let borders = SIDES.map(line).concat();
            return Some(format!(
                r#"<tblStyle styleId="grid"><wholeTbl><tcTxStyle><schemeClr val="tx1"/></tcTxStyle><tcStyle><tcBdr>{borders}</tcBdr></tcStyle></wholeTbl></tblStyle>"#
            ));
        }
        "{2D5ABB26-0587-4C30-8999-92F81FD0307C}" => {
            return Some(
                r#"<tblStyle styleId="plain"><wholeTbl><tcTxStyle><schemeClr val="tx1"/></tcTxStyle></wholeTbl></tblStyle>"#
                    .into(),
            );
        }
        _ => return None,
    };
    let line = |side: &str, width: u32| {
        format!(
            r#"<{side}><ln w="{width}"><solidFill><schemeClr val="lt1"/></solidFill></ln></{side}>"#
        )
    };
    let fill = |tint: &str| {
        format!(
            r#"<fill><solidFill><schemeClr val="{accent}">{tint}</schemeClr></solidFill></fill>"#
        )
    };
    let band = |name: &str| {
        let fill = fill(r#"<tint val="40000"/>"#);
        format!("<{name}><tcStyle>{fill}</tcStyle></{name}>")
    };
    let edge = |name: &str, border: String| {
        let fill = fill("");
        format!(
            r#"<{name}><tcTxStyle b="on"><schemeClr val="lt1"/></tcTxStyle><tcStyle><tcBdr>{border}</tcBdr>{fill}</tcStyle></{name}>"#
        )
    };
    Some(format!(
        r#"<tblStyle styleId="medium2"><wholeTbl><tcTxStyle><schemeClr val="dk1"/></tcTxStyle><tcStyle><tcBdr>{}</tcBdr>{}</tcStyle></wholeTbl>{}{}{}{}{}{}</tblStyle>"#,
        SIDES.map(|side| line(side, 12_700)).concat(),
        fill(r#"<tint val="20000"/>"#),
        band("band1H"),
        band("band1V"),
        edge("lastCol", String::new()),
        edge("firstCol", String::new()),
        edge("lastRow", line("top", 38_100)),
        edge("firstRow", line("bottom", 38_100)),
    ))
}

const SIDES: [&str; 6] = ["left", "right", "top", "bottom", "insideH", "insideV"];

impl TableStyle {
    fn read(&mut self, start: &BytesStart<'_>, name: &str, stack: &[String]) {
        let Some(part) = stack
            .iter()
            .map(String::as_str)
            .chain([name])
            .find_map(|item| PARTS.iter().position(|part| *part == item))
        else {
            return;
        };
        let part = self.parts[part].get_or_insert_with(PartStyle::default);
        let inside = |element: &str| stack.iter().any(|item| item == element);
        let side = stack
            .iter()
            .map(String::as_str)
            .chain([name])
            .find_map(|item| SIDES.iter().position(|side| *side == item));
        let color = read_color(start, name);
        let transform = is_color_transform(name).then(|| {
            (
                name.to_owned(),
                parse_i64(attribute(start, b"val"), 0) as f64,
            )
        });
        if name == "tcTxStyle" {
            let switch = |key: &[u8]| match attribute(start, key).as_deref() {
                Some("on" | "1" | "true") => Some(true),
                Some("off" | "0" | "false") => Some(false),
                _ => None,
            };
            part.bold = switch(b"b");
            part.italic = switch(b"i");
        } else if inside("tcTxStyle") {
            // The colour inside `<a:fontRef>` gives way to the one after it.
            if let Some(color) = color {
                part.text_color = Some(color);
            } else if let (Some(transform), Some(color)) = (transform, &mut part.text_color) {
                color.transforms.push(transform);
            }
        } else if let Some(side) = side.filter(|_| inside("tcBdr")) {
            let border = part.borders[side].get_or_insert_with(StyleBorder::default);
            match name {
                "ln" => {
                    border.width = Some(
                        parse_i64(attribute(start, b"w"), 12_700).max(0) as f64 / EMU_PER_POINT,
                    );
                }
                "lnRef" => {
                    let index = parse_i64(attribute(start, b"idx"), 0).max(0) as usize;
                    border.theme_line = Some(index);
                    if index == 0 {
                        border.color = Some(None);
                    }
                }
                "noFill" => border.color = Some(None),
                _ => {
                    if let Some(color) = color {
                        border.color = Some(Some(color));
                    } else if let (Some(transform), Some(Some(color))) =
                        (transform, &mut border.color)
                    {
                        color.transforms.push(transform);
                    }
                }
            }
        } else if inside("tcStyle") {
            match name {
                "noFill" => part.fill = Some(StyleFill::None),
                "fillRef" => {
                    let index = parse_i64(attribute(start, b"idx"), 0).max(0) as usize;
                    part.fill = Some(if index == 0 {
                        StyleFill::None
                    } else {
                        StyleFill::Theme(index, StyleColor::placeholder())
                    });
                }
                _ => match (&mut part.fill, color, transform) {
                    (Some(StyleFill::Theme(_, slot)), Some(color), _) => *slot = color,
                    (Some(StyleFill::None), Some(_), _) if inside("fillRef") => {}
                    (slot, Some(color), _) => *slot = Some(StyleFill::Color(color)),
                    (
                        Some(StyleFill::Color(color) | StyleFill::Theme(_, color)),
                        None,
                        Some(transform),
                    ) => color.transforms.push(transform),
                    _ => {}
                },
            }
        }
    }
}

fn read_color(start: &BytesStart<'_>, name: &str) -> Option<StyleColor> {
    let value = || attribute(start, b"val").unwrap_or_default();
    let base = match name {
        "schemeClr" if value() == "phClr" => StyleColorBase::Placeholder,
        "schemeClr" => StyleColorBase::Scheme(value()),
        "srgbClr" => StyleColorBase::Fixed(color_from_hex(&value(), "#000000")),
        "sysClr" => StyleColorBase::Fixed(color_from_hex(
            &attribute(start, b"lastClr").unwrap_or_else(value),
            "#000000",
        )),
        "prstClr" => StyleColorBase::Fixed(super::color::drawingml_preset_color(&value())),
        _ => return None,
    };
    Some(StyleColor {
        base,
        transforms: Vec::new(),
    })
}

/// One table's style.
pub(super) struct StyleOfTable(TableStyle);

impl StyleOfTable {
    /// What the cell spanning `rows` and `columns` (first and last, from 0)
    /// takes, in a table of `size` rows and columns.
    pub(super) fn cell(
        &self,
        rows: (usize, usize),
        columns: (usize, usize),
        size: (usize, usize),
        parts: TableParts,
        theme: &Theme,
    ) -> CellStyle {
        let (row, column) = (rows.0, columns.0);
        let (last_row, last_column) = (size.0.saturating_sub(1), size.1.saturating_sub(1));
        let first_row = parts.first_row && row == 0;
        let last = parts.last_row && rows.1 >= last_row;
        let first_column = parts.first_column && column == 0;
        let last_in_row = parts.last_column && columns.1 >= last_column;
        let band_row = row - usize::from(parts.first_row && row > 0);
        let band_column = column - usize::from(parts.first_column && column > 0);
        let whole = ((0, last_row), (0, last_column));
        let mut result = CellStyle::default();
        for (rank, part) in self.0.parts.iter().enumerate() {
            let Some(part) = part else {
                continue;
            };
            // The rows and columns the part covers, for its outer borders.
            let region = match PARTS[rank] {
                "wholeTbl" => whole,
                "band1H" if parts.band_rows && !first_row && !last && band_row % 2 == 0 => {
                    (rows, whole.1)
                }
                "band2H" if parts.band_rows && !first_row && !last && band_row % 2 == 1 => {
                    (rows, whole.1)
                }
                "band1V"
                    if parts.band_columns
                        && !first_column
                        && !last_in_row
                        && band_column % 2 == 0 =>
                {
                    (whole.0, columns)
                }
                "band2V"
                    if parts.band_columns
                        && !first_column
                        && !last_in_row
                        && band_column % 2 == 1 =>
                {
                    (whole.0, columns)
                }
                "lastCol" if last_in_row => (whole.0, columns),
                "firstCol" if first_column => (whole.0, columns),
                "lastRow" if last => (rows, whole.1),
                "firstRow" if first_row => (rows, whole.1),
                "seCell" if last && last_in_row => (rows, columns),
                "swCell" if last && first_column => (rows, columns),
                "neCell" if first_row && last_in_row => (rows, columns),
                "nwCell" if first_row && first_column => (rows, columns),
                _ => continue,
            };
            if let Some(fill) = &part.fill {
                result.fill = Some(fill.paint(theme));
            }
            let (region_rows, region_columns) = region;
            let sides = [
                if columns.0 == region_columns.0 { 0 } else { 5 },
                if columns.1 >= region_columns.1 { 1 } else { 5 },
                if rows.0 == region_rows.0 { 2 } else { 4 },
                if rows.1 >= region_rows.1 { 3 } else { 4 },
            ];
            for (slot, side) in result.borders.iter_mut().zip(sides) {
                if let Some(border) = part.borders[side]
                    .as_ref()
                    .and_then(|border| border.resolve(rank, theme))
                {
                    *slot = Some(border);
                }
            }
            if let Some((color, opacity)) = part
                .text_color
                .as_ref()
                .and_then(|color| color.color(theme))
            {
                result.text.fill = Some(Paint::Solid { color, opacity });
            }
            result.text.bold = part.bold.or(result.text.bold);
            result.text.italic = part.italic.or(result.text.italic);
        }
        result
    }
}

impl StyleFill {
    fn paint(&self, theme: &Theme) -> Paint {
        let solid = |color: Option<(String, f64)>| {
            color.map_or(Paint::None, |(color, opacity)| Paint::Solid {
                color,
                opacity,
            })
        };
        match self {
            Self::None => Paint::None,
            Self::Color(color) => solid(color.color(theme)),
            Self::Theme(index, color) => {
                let reference = StyleReference::new(*index, color.color(theme));
                super::style::theme_paint(&reference, theme)
            }
        }
    }
}

impl StyleBorder {
    fn resolve(&self, rank: usize, theme: &Theme) -> Option<Border> {
        let paint = match self.color.as_ref()? {
            Some(color) => {
                let (color, opacity) = color.color(theme)?;
                Paint::Solid { color, opacity }
            }
            None => Paint::None,
        };
        Some(Border {
            paint,
            width: self
                .width
                .or_else(|| theme.format.line_width(self.theme_line?))
                .unwrap_or(1.0),
            dash: Vec::new(),
            rank,
        })
    }
}
