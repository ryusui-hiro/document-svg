//! Word styles (`styles.xml`), the paragraph and run properties they carry,
//! tab stops and frames, and list numbering (`numbering.xml`).

use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{
    LineSpacing, MAX_TAB_STOPS, TWIPS_PER_POINT, TableBorders, TextFlow, docx_font_family,
    in_paragraph_mark, toggle_value, underline_value,
};
use crate::error::{Error, Result};
use crate::ir::TextAnchor;
use crate::ooxml::symbol_font::symbol_font_bullet;
use crate::ooxml::{attribute, color_from_hex, local_name, parse_i64};

#[derive(Clone, Debug, Default)]
pub(super) struct ParagraphStyle {
    pub(super) font_family: Option<String>,
    pub(super) font_size: Option<f64>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    /// `<w:u>`: any underline but `none`.
    pub(super) underline: Option<bool>,
    /// `<w:strike>` or `<w:dstrike>`.
    pub(super) strike: Option<bool>,
    pub(super) color: Option<String>,
    pub(super) alignment: Option<TextAnchor>,
    pub(super) space_before: Option<f64>,
    pub(super) space_after: Option<f64>,
    pub(super) line_spacing: Option<LineSpacing>,
    pub(super) left_indent: Option<f64>,
    pub(super) right_indent: Option<f64>,
    pub(super) first_line_indent: Option<f64>,
    /// Custom tab stops from `<w:tabs>`, sorted by position.
    pub(super) tabs: Vec<TabStop>,
    /// `<w:framePr>`: the paragraph sits in a frame at its own place.
    pub(super) frame: Option<Frame>,
    /// `<w:vanish>`: hidden text, which Word does not print.
    pub(super) hidden: Option<bool>,
    /// `<w:caps>` or `<w:smallCaps>`: lower-case letters print as capitals.
    pub(super) caps: Option<bool>,
    /// `<w:bidi>`: a right-to-left paragraph, as in Arabic or Hebrew.
    bidi: Option<bool>,
    /// `<w:textDirection>` of the paragraph. Word uses it only for a
    /// paragraph in a frame ([MS-OI29500] on §17.3.1.41), and so does this
    /// layout.
    pub(super) text_direction: Option<TextFlow>,
}

/// Where a framed paragraph sits, in points, and what the position is
/// measured from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    /// `w:h` with `w:hRule`: the frame's height and whether it is exact
    /// rather than a minimum. `auto`, the default, leaves it to the text.
    pub(super) height: Option<(f64, bool)>,
    pub(super) horizontal: String,
    pub(super) vertical: String,
}

/// One `<w:tab>` inside `<w:tabs>`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TabStop {
    /// Points from the start of the text column (the page margin, or a table
    /// cell's text area), not from the paragraph's own indent.
    pub(super) position: f64,
    pub(super) kind: TabKind,
    pub(super) leader: TabLeader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabKind {
    Left,
    Center,
    Right,
    Decimal,
    /// `clear` removes an inherited stop at the same position.
    Clear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TabLeader {
    #[default]
    None,
    Dot,
    Hyphen,
    Underscore,
}

impl ParagraphStyle {
    /// Where the lines sit. Word reads `w:jc` from the start of the text, so
    /// in a right-to-left paragraph `left` and `start` mean the right side.
    pub(super) fn anchor(&self) -> TextAnchor {
        match (
            self.alignment.unwrap_or(TextAnchor::Start),
            self.right_to_left(),
        ) {
            (TextAnchor::Start, true) => TextAnchor::End,
            (TextAnchor::End, true) => TextAnchor::Start,
            (anchor, _) => anchor,
        }
    }

    pub(super) fn right_to_left(&self) -> bool {
        self.bidi == Some(true)
    }

    pub(super) fn merge(&mut self, other: &Self) {
        macro_rules! inherit {
            ($field:ident) => {
                if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                }
            };
        }
        inherit!(font_family);
        inherit!(font_size);
        inherit!(bold);
        inherit!(italic);
        inherit!(underline);
        inherit!(strike);
        inherit!(color);
        inherit!(alignment);
        inherit!(space_before);
        inherit!(space_after);
        inherit!(line_spacing);
        inherit!(left_indent);
        inherit!(right_indent);
        inherit!(first_line_indent);
        inherit!(frame);
        inherit!(hidden);
        inherit!(caps);
        inherit!(bidi);
        inherit!(text_direction);
        for stop in &other.tabs {
            self.tabs
                .retain(|existing| (existing.position - stop.position).abs() > 0.05);
            if stop.kind != TabKind::Clear {
                self.tabs.push(stop.clone());
            }
        }
        self.tabs
            .sort_by(|left, right| left.position.total_cmp(&right.position));
    }
}

#[derive(Clone, Debug)]
pub(super) struct Styles {
    pub(super) default: ParagraphStyle,
    by_id: HashMap<String, ParagraphStyle>,
    based_on: HashMap<String, String>,
    /// `<w:tblBorders>` of each table style.
    table_borders: HashMap<String, TableBorders>,
}

impl Default for Styles {
    fn default() -> Self {
        Self {
            default: ParagraphStyle {
                font_family: Some(
                    "Calibri, Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
                ),
                font_size: Some(11.0),
                color: Some("#000000".into()),
                space_after: Some(8.0),
                line_spacing: Some(LineSpacing::Multiple(1.0)),
                ..ParagraphStyle::default()
            },
            by_id: HashMap::new(),
            based_on: HashMap::new(),
            table_borders: HashMap::new(),
        }
    }
}

impl Styles {
    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut styles = Self::default();
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut current_id = None::<String>;
        let mut current_based_on = None::<String>;
        let mut current = ParagraphStyle::default();
        let mut current_borders = TableBorders::default();
        let mut in_defaults = false;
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
                    if name == "style" {
                        current_id = attribute(&start, b"styleId");
                        current_based_on = None;
                        current = ParagraphStyle::default();
                        current_borders = TableBorders::default();
                    } else if name == "docDefaults" {
                        in_defaults = true;
                    } else if name == "basedOn" && current_id.is_some() {
                        current_based_on = attribute(&start, b"val");
                    }
                    if stack.last().is_some_and(|item| item == "tblBorders")
                        && !stack.iter().any(|item| item == "tblStylePr")
                    {
                        current_borders.apply(&start, &name);
                    }
                    apply_style_property(&start, &name, &stack, &mut current);
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "basedOn" && current_id.is_some() {
                        current_based_on = attribute(&start, b"val");
                    }
                    // Only the style's own table properties: a conditional
                    // `<w:tblStylePr>` (header row, banding) is not modelled.
                    if stack.last().is_some_and(|item| item == "tblBorders")
                        && !stack.iter().any(|item| item == "tblStylePr")
                    {
                        current_borders.apply(&start, &name);
                    }
                    apply_style_property(&start, &name, &stack, &mut current);
                }
                Event::End(end) => {
                    match local_name(end.name().as_ref()) {
                        b"style" => {
                            if let Some(id) = current_id.take() {
                                if let Some(parent) = current_based_on.take() {
                                    styles.based_on.insert(id.clone(), parent);
                                }
                                if !current_borders.is_empty() {
                                    styles
                                        .table_borders
                                        .insert(id.clone(), std::mem::take(&mut current_borders));
                                }
                                styles.by_id.insert(id, current.clone());
                            }
                        }
                        b"docDefaults" => {
                            styles.default.merge(&current);
                            current = ParagraphStyle::default();
                            in_defaults = false;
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
        let _ = in_defaults;
        Ok(styles)
    }

    /// The borders a table style and the styles it is based on give, or
    /// `None` when no style of that name exists.
    pub(super) fn resolve_table_borders(&self, id: &str) -> Option<TableBorders> {
        if !self.by_id.contains_key(id) {
            return None;
        }
        let mut chain = Vec::new();
        let mut current = id;
        let mut visited = HashSet::new();
        while visited.insert(current.to_owned()) && chain.len() < 32 {
            if let Some(borders) = self.table_borders.get(current) {
                chain.push(borders);
            }
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        let mut result = TableBorders::default();
        for borders in chain.into_iter().rev() {
            result.merge(borders);
        }
        Some(result)
    }

    pub(super) fn resolve(&self, id: &str) -> ParagraphStyle {
        let mut result = self.default.clone();
        let mut chain = Vec::new();
        let mut current = id;
        let mut visited = HashSet::new();
        for _ in 0..32 {
            if !visited.insert(current.to_owned()) {
                break;
            }
            if let Some(style) = self.by_id.get(current) {
                chain.push(style);
            }
            let Some(parent) = self.based_on.get(current) else {
                break;
            };
            current = parent;
        }
        for style in chain.into_iter().rev() {
            result.merge(style);
        }
        result
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Numbering {
    instances: HashMap<String, String>,
    levels: HashMap<(String, usize), NumberLevel>,
}

#[derive(Clone, Debug)]
pub(super) struct NumberLevel {
    format: String,
    text: String,
    start: usize,
    pub(super) left_indent: Option<f64>,
    pub(super) hanging_indent: Option<f64>,
    /// The font of the level's `<w:rPr>`, which draws a bullet such as
    /// Word's default Symbol `U+F0B7`.
    font: Option<String>,
    /// `<w:suff>`: what follows the number. Word's default is a tab, which
    /// takes the text to the hanging indent.
    pub(super) suffix: &'static str,
}

impl Default for NumberLevel {
    fn default() -> Self {
        Self {
            format: "decimal".into(),
            text: "%1.".into(),
            start: 1,
            left_indent: None,
            hanging_indent: None,
            font: None,
            suffix: "\t",
        }
    }
}

impl Numbering {
    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut result = Self::default();
        let mut abstract_id = None::<String>;
        let mut level = None::<(usize, NumberLevel)>;
        let mut number_id = None::<String>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "DOCX numbering.xml event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) | Event::Empty(start) => {
                    match local_name(start.name().as_ref()) {
                        b"abstractNum" => abstract_id = attribute(&start, b"abstractNumId"),
                        b"lvl" => {
                            level = Some((
                                parse_i64(attribute(&start, b"ilvl"), 0).max(0) as usize,
                                NumberLevel::default(),
                            ));
                        }
                        b"start" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.start =
                                    parse_i64(attribute(&start, b"val"), 1).max(1) as usize;
                            }
                        }
                        b"numFmt" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.format =
                                    attribute(&start, b"val").unwrap_or_else(|| "decimal".into());
                            }
                        }
                        b"lvlText" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.text =
                                    attribute(&start, b"val").unwrap_or_else(|| "%1.".into());
                            }
                        }
                        b"ind" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.left_indent = attribute(&start, b"left")
                                    .or_else(|| attribute(&start, b"start"))
                                    .and_then(|value| value.parse::<f64>().ok())
                                    .map(|value| value / TWIPS_PER_POINT);
                                level.hanging_indent = attribute(&start, b"hanging")
                                    .and_then(|value| value.parse::<f64>().ok())
                                    .map(|value| value / TWIPS_PER_POINT);
                            }
                        }
                        b"rFonts" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.font = attribute(&start, b"ascii")
                                    .or_else(|| attribute(&start, b"hAnsi"));
                            }
                        }
                        b"suff" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.suffix = match attribute(&start, b"val").as_deref() {
                                    Some("space") => " ",
                                    Some("nothing") => "",
                                    _ => "\t",
                                };
                            }
                        }
                        b"num" => number_id = attribute(&start, b"numId"),
                        b"abstractNumId" if number_id.is_some() => {
                            if let (Some(number_id), Some(target)) =
                                (number_id.as_ref(), attribute(&start, b"val"))
                            {
                                result.instances.insert(number_id.clone(), target);
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(end) => match local_name(end.name().as_ref()) {
                    b"lvl" => {
                        if let (Some(abstract_id), Some((level_index, level))) =
                            (abstract_id.as_ref(), level.take())
                        {
                            result
                                .levels
                                .insert((abstract_id.clone(), level_index), level);
                        }
                    }
                    b"abstractNum" => abstract_id = None,
                    b"num" => number_id = None,
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        Ok(result)
    }

    pub(super) fn level(&self, number_id: &str, level: usize) -> Option<&NumberLevel> {
        let abstract_id = self.instances.get(number_id)?;
        self.levels
            .get(&(abstract_id.clone(), level))
            .or_else(|| self.levels.get(&(abstract_id.clone(), 0)))
    }

    pub(super) fn marker(
        &self,
        number_id: &str,
        level: usize,
        counters: &mut HashMap<(String, usize), usize>,
    ) -> Option<String> {
        let specification = self.level(number_id, level)?;
        counters.retain(|(id, item_level), _| id != number_id || *item_level <= level);
        let counter = counters
            .entry((number_id.to_owned(), level))
            .or_insert(specification.start.saturating_sub(1));
        *counter += 1;
        if specification.format == "bullet" {
            return Some(symbol_font_bullet(
                specification.font.as_deref(),
                &specification.text,
            ));
        }
        let mut marker = specification.text.clone();
        for referenced_level in 0..9 {
            let placeholder = format!("%{}", referenced_level + 1);
            if !marker.contains(&placeholder) {
                continue;
            }
            let referenced = self.level(number_id, referenced_level)?;
            let value = counters
                .get(&(number_id.to_owned(), referenced_level))
                .copied()
                .unwrap_or(referenced.start);
            marker = marker.replace(&placeholder, &format_list_number(value, &referenced.format));
        }
        Some(marker)
    }
}

fn format_list_number(value: usize, format: &str) -> String {
    match format {
        "lowerLetter" => alphabetic_number(value, false),
        "upperLetter" => alphabetic_number(value, true),
        "lowerRoman" => roman_number(value).to_ascii_lowercase(),
        "upperRoman" => roman_number(value),
        _ => value.to_string(),
    }
}

fn alphabetic_number(mut value: usize, uppercase: bool) -> String {
    if value == 0 {
        return String::new();
    }
    let mut output = Vec::new();
    while value > 0 {
        value -= 1;
        let base = if uppercase { b'A' } else { b'a' };
        output.push((base + (value % 26) as u8) as char);
        value /= 26;
    }
    output.into_iter().rev().collect()
}

fn roman_number(mut value: usize) -> String {
    let mut output = String::new();
    for (number, numeral) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= number {
            output.push_str(numeral);
            value -= number;
        }
    }
    output
}

pub(super) fn apply_style_property(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    style: &mut ParagraphStyle,
) {
    match name {
        "rFonts" => {
            style.font_family = docx_font_family(start);
        }
        "sz" if stack
            .iter()
            .any(|item| matches!(item.as_str(), "rPr" | "rPrDefault")) =>
        {
            style.font_size = Some(parse_i64(attribute(start, b"val"), 22) as f64 / 2.0);
        }
        "b" => style.bold = Some(toggle_value(start)),
        "i" => style.italic = Some(toggle_value(start)),
        "u" if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) => {
            style.underline = Some(underline_value(start));
        }
        "strike" | "dstrike"
            if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) =>
        {
            style.strike = Some(toggle_value(start));
        }
        "vanish" if stack.iter().any(|item| item == "rPr") && !in_paragraph_mark(stack) => {
            style.hidden = Some(toggle_value(start));
        }
        "caps" | "smallCaps" if stack.iter().any(|item| item == "rPr") => {
            style.caps = Some(toggle_value(start));
        }
        "color" => {
            if let Some(value) = attribute(start, b"val")
                && value != "auto"
            {
                style.color = Some(color_from_hex(&value, "#000000"));
            }
        }
        "jc" => {
            style.alignment = Some(match attribute(start, b"val").as_deref() {
                Some("center") => TextAnchor::Middle,
                Some("right" | "end") => TextAnchor::End,
                _ => TextAnchor::Start,
            });
        }
        // A `<w:bidi>` in a section break's `<w:sectPr>` orders the columns,
        // not the text.
        "bidi"
            if stack.iter().any(|item| item == "pPr")
                && !stack.iter().any(|item| item == "sectPr") =>
        {
            style.bidi = Some(toggle_value(start));
        }
        "tab" if stack.iter().any(|item| item == "tabs") => {
            // Word keeps at most 64 stops a paragraph; a hostile list of
            // thousands would make every merge below quadratic.
            if style.tabs.len() >= MAX_TAB_STOPS {
                return;
            }
            let kind = match attribute(start, b"val").as_deref() {
                Some("center") => TabKind::Center,
                Some("right" | "end") => TabKind::Right,
                Some("decimal") => TabKind::Decimal,
                Some("clear") => TabKind::Clear,
                // A bar tab draws a rule rather than stopping text; it is
                // not drawn, and text does not stop at it.
                Some("bar") => return,
                _ => TabKind::Left,
            };
            let leader = match attribute(start, b"leader").as_deref() {
                Some("dot" | "middleDot") => TabLeader::Dot,
                Some("hyphen") => TabLeader::Hyphen,
                Some("underscore" | "heavy") => TabLeader::Underscore,
                _ => TabLeader::None,
            };
            let position = parse_i64(attribute(start, b"pos"), 0) as f64 / TWIPS_PER_POINT;
            style.merge(&ParagraphStyle {
                tabs: vec![TabStop {
                    position,
                    kind,
                    leader,
                }],
                ..ParagraphStyle::default()
            });
            // `merge` drops a `clear` stop once it has removed its target, but
            // a style's own `clear` must still reach the styles it is merged
            // into later, so keep it in this style's list.
            if kind == TabKind::Clear {
                style.tabs.push(TabStop {
                    position,
                    kind,
                    leader,
                });
            }
        }
        "spacing" => {
            style.space_before = attribute(start, b"before")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.space_after = attribute(start, b"after")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            let rule = attribute(start, b"lineRule");
            style.line_spacing = attribute(start, b"line")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map(|value| match rule.as_deref() {
                    Some("exact") => LineSpacing::Exact((value / TWIPS_PER_POINT).max(1.0)),
                    Some("atLeast") => LineSpacing::AtLeast((value / TWIPS_PER_POINT).max(0.0)),
                    _ => LineSpacing::Multiple((value / 240.0).max(0.8)),
                });
        }
        "textDirection" if stack.iter().any(|item| item == "pPr") => {
            style.text_direction =
                attribute(start, b"val").and_then(|value| TextFlow::from_value(&value));
        }
        "framePr" => {
            let twips = |key: &[u8]| {
                attribute(start, key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite())
                    .map_or(0.0, |value| value / TWIPS_PER_POINT)
            };
            style.frame = Some(Frame {
                x: twips(b"x"),
                y: twips(b"y"),
                width: twips(b"w"),
                height: match attribute(start, b"hRule").as_deref() {
                    _ if twips(b"h") <= 0.0 => None,
                    Some("exact") => Some((twips(b"h"), true)),
                    Some("atLeast") => Some((twips(b"h"), false)),
                    _ => None,
                },
                horizontal: attribute(start, b"hAnchor").unwrap_or_else(|| "text".into()),
                vertical: attribute(start, b"vAnchor").unwrap_or_else(|| "text".into()),
            });
        }
        "ind" => {
            style.left_indent = attribute(start, b"left")
                .or_else(|| attribute(start, b"start"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.right_indent = attribute(start, b"right")
                .or_else(|| attribute(start, b"end"))
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
            style.first_line_indent = attribute(start, b"firstLine")
                .and_then(|value| value.parse::<f64>().ok())
                .map(|value| value / TWIPS_PER_POINT);
        }
        _ => {}
    }
}
