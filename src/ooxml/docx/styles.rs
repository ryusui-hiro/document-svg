//! Word styles (`styles.xml`), the paragraph and run properties they carry,
//! tab stops and frames, and list numbering (`numbering.xml`).

use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{
    BorderLine, LineSpacing, MAX_TAB_STOPS, TWIPS_PER_POINT, TableBorders, TextFlow,
    docx_font_family, in_paragraph_mark, toggle_value, underline_value,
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
    /// `w:leftChars`, `w:rightChars` and `w:firstLineChars` (negative for
    /// `w:hangingChars`), in characters, where the file gives no twips for
    /// the same indent. [`ParagraphStyle::settle_indents`] turns them into
    /// points.
    left_chars: Option<f64>,
    right_chars: Option<f64>,
    first_line_chars: Option<f64>,
    /// `<w:numPr>` of a style, which numbers a heading.
    pub(super) numbering_id: Option<String>,
    pub(super) numbering_level: Option<usize>,
    /// `<w:shd>` of the paragraph: `Some(None)` takes an inherited one off.
    pub(super) shading: Option<Option<String>>,
    /// `<w:pBdr>`.
    pub(super) borders: ParagraphBorders,
    /// `<w:sz>` of the paragraph mark, which an empty line is as tall as.
    pub(super) mark_size: Option<f64>,
    /// `<w:snapToGrid>`: whether lines keep to the section's line grid.
    pub(super) snap_to_grid: Option<bool>,
    /// `<w:keepNext>`: the paragraph stays on the page of the next one, as a
    /// heading does.
    pub(super) keep_next: Option<bool>,
    /// `<w:pageBreakBefore>`.
    pub(super) page_break_before: Option<bool>,
}

/// `<w:pBdr>`: the paragraph's rules, and how far each stands from the text
/// in points (top, left, bottom, right).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ParagraphBorders {
    pub(super) lines: TableBorders,
    pub(super) space: [Option<f64>; 4],
}

impl ParagraphBorders {
    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str) {
        self.lines.apply(start, name);
        let side = match name {
            "top" => 0,
            "left" | "start" => 1,
            "bottom" => 2,
            "right" | "end" => 3,
            _ => return,
        };
        self.space[side] = Some(
            attribute(start, b"space")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .map_or(0.0, |value| value.clamp(0.0, 31.0)),
        );
    }

    fn merge(&mut self, other: &Self) {
        self.lines.merge(&other.lines);
        for (own, other) in self.space.iter_mut().zip(other.space) {
            *own = other.or(*own);
        }
    }

    /// The drawn lines, in the order of `space`, with their distance.
    pub(super) fn sides(&self) -> [Option<(&BorderLine, f64)>; 4] {
        [
            &self.lines.top,
            &self.lines.left,
            &self.lines.bottom,
            &self.lines.right,
        ]
        .into_iter()
        .zip(self.space)
        .map(|(line, space)| Some((line.as_ref()?.as_ref()?, space.unwrap_or(0.0))))
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_default()
    }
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
        inherit!(frame);
        inherit!(hidden);
        inherit!(caps);
        inherit!(bidi);
        inherit!(text_direction);
        inherit!(numbering_id);
        inherit!(numbering_level);
        inherit!(shading);
        inherit!(mark_size);
        inherit!(snap_to_grid);
        inherit!(keep_next);
        inherit!(page_break_before);
        self.borders.merge(&other.borders);
        // An indent in characters and one in points replace each other.
        for (points, characters, other_points, other_characters) in [
            (
                &mut self.left_indent,
                &mut self.left_chars,
                other.left_indent,
                other.left_chars,
            ),
            (
                &mut self.right_indent,
                &mut self.right_chars,
                other.right_indent,
                other.right_chars,
            ),
            (
                &mut self.first_line_indent,
                &mut self.first_line_chars,
                other.first_line_indent,
                other.first_line_chars,
            ),
        ] {
            if other_points.is_some() || other_characters.is_some() {
                *points = other_points;
                *characters = other_characters;
            }
        }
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

    /// Whether the paragraph has shading or borders of its own to draw.
    pub(super) fn decorated(&self) -> bool {
        matches!(self.shading, Some(Some(_))) || self.borders.sides().iter().any(Option::is_some)
    }

    /// How far the shading and borders reach left and right of the page's
    /// or cell's text area: from the leftmost line to the right indent.
    pub(super) fn decorated_indents(&self) -> (f64, f64) {
        (
            self.left_indent.unwrap_or(0.0) + self.first_line_indent.unwrap_or(0.0).min(0.0),
            self.right_indent.unwrap_or(0.0),
        )
    }

    pub(super) fn same_decoration(&self, other: &Self) -> bool {
        self.shading == other.shading
            && self.borders == other.borders
            && self.frame == other.frame
            && self.decorated_indents() == other.decorated_indents()
    }

    /// Turns indents given in characters into points, by the paragraph's
    /// own size of text.
    pub(super) fn settle_indents(&mut self) {
        let size = self.font_size.unwrap_or(11.0);
        for (points, characters) in [
            (&mut self.left_indent, &mut self.left_chars),
            (&mut self.right_indent, &mut self.right_chars),
            (&mut self.first_line_indent, &mut self.first_line_chars),
        ] {
            if let Some(characters) = characters.take() {
                points.get_or_insert(characters * size);
            }
        }
    }
}

fn toggle_attribute(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "on"))
}

/// The colour of a `<w:shd>`: its fill, with the pattern's colour mixed in
/// by the share of the area a `pctNN` pattern covers. `None` for a clear one.
pub(super) fn shading_fill(start: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let color = |key: &[u8]| {
        attribute(start, key)
            .filter(|value| value != "auto")
            .and_then(|value| crate::svg::color::parse_rrggbb(value.trim()))
    };
    let share = match attribute(start, b"val").as_deref() {
        Some("solid") => 1.0,
        Some(value) => value
            .strip_prefix("pct")
            .and_then(|percent| percent.parse::<f64>().ok())
            .map_or(0.0, |percent| (percent / 100.0).clamp(0.0, 1.0)),
        None => 0.0,
    };
    let fill = color(b"fill");
    if share == 0.0 {
        return fill.map(|[red, green, blue]| format!("#{red:02X}{green:02X}{blue:02X}"));
    }
    let front = color(b"color").unwrap_or([0, 0, 0]);
    let back = fill.unwrap_or([255, 255, 255]);
    let mix = |index: usize| {
        (f64::from(back[index]) + (f64::from(front[index]) - f64::from(back[index])) * share)
            .round() as u8
    };
    Some(format!("#{:02X}{:02X}{:02X}", mix(0), mix(1), mix(2)))
}

#[derive(Clone, Debug)]
pub(super) struct Styles {
    pub(super) default: ParagraphStyle,
    by_id: HashMap<String, ParagraphStyle>,
    /// The paragraph style marked `w:default`, usually Normal, which a
    /// paragraph without a `<w:pStyle>` has.
    default_paragraph: Option<String>,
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
            default_paragraph: None,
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
                        if attribute(&start, b"type").as_deref() == Some("paragraph")
                            && toggle_attribute(attribute(&start, b"default").as_deref())
                        {
                            styles.default_paragraph.clone_from(&current_id);
                        }
                        current_based_on = None;
                        current = ParagraphStyle::default();
                        current_borders = TableBorders::default();
                    } else if name == "docDefaults" {
                        in_defaults = true;
                        // A file that names its defaults starts from Word's
                        // own: 10 points and no space after a paragraph.
                        styles.default.font_size = Some(10.0);
                        styles.default.space_after = Some(0.0);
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
        let mut current = match &self.default_paragraph {
            Some(default) if !self.by_id.contains_key(id) => default.as_str(),
            _ => id,
        };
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
    /// `<w:startOverride>` of a `<w:num>`, by number and level.
    restarts: HashMap<(String, usize), usize>,
    /// `<w:pStyle>` of a level: the level a style's `<w:numPr>` stands for
    /// when it names none.
    style_levels: HashMap<(String, String), usize>,
}

/// Where each list stands while a document is laid out.
#[derive(Clone, Debug, Default)]
pub(super) struct NumberingCounters {
    /// The last value of each level, by abstract list: two `<w:num>` of the
    /// same list go on counting from each other.
    values: HashMap<(String, usize), usize>,
    /// The `<w:num>` met so far; one with a start of its own restarts the
    /// list where it first comes up.
    met: HashSet<String>,
}

#[derive(Clone, Debug)]
pub(super) struct NumberLevel {
    format: String,
    text: String,
    start: usize,
    pub(super) left_indent: Option<f64>,
    /// Negative for `w:hanging`.
    pub(super) first_line_indent: Option<f64>,
    /// `<w:isLgl>`: every number in the text is a plain figure.
    legal: bool,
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
            first_line_indent: None,
            legal: false,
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
        let mut override_level = 0usize;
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
                                level.first_line_indent = first_line_twips(&start);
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
                        b"pStyle" => {
                            if let (Some(id), Some((index, _)), Some(style)) =
                                (&abstract_id, &level, attribute(&start, b"val"))
                            {
                                result.style_levels.insert((id.clone(), style), *index);
                            }
                        }
                        b"isLgl" => {
                            if let Some((_, level)) = level.as_mut() {
                                level.legal = toggle_value(&start);
                            }
                        }
                        b"lvlOverride" => {
                            override_level =
                                parse_i64(attribute(&start, b"ilvl"), 0).max(0) as usize;
                        }
                        b"startOverride" => {
                            if let Some(number_id) = &number_id {
                                result.restarts.insert(
                                    (number_id.clone(), override_level),
                                    parse_i64(attribute(&start, b"val"), 1).max(0) as usize,
                                );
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

    /// The level a style numbers its paragraphs with when its `<w:numPr>`
    /// names none.
    pub(super) fn style_level(&self, number_id: &str, style_id: &str) -> Option<usize> {
        let list = self.instances.get(number_id)?;
        self.style_levels
            .get(&(list.clone(), style_id.to_owned()))
            .copied()
    }

    pub(super) fn marker(
        &self,
        number_id: &str,
        level: usize,
        counters: &mut NumberingCounters,
    ) -> Option<String> {
        let specification = self.level(number_id, level)?;
        let list = self.instances.get(number_id)?;
        if counters.met.insert(number_id.to_owned()) {
            for ((_, restarted), start) in
                self.restarts.iter().filter(|((id, _), _)| id == number_id)
            {
                counters
                    .values
                    .insert((list.clone(), *restarted), start.saturating_sub(1));
            }
        }
        let counters = &mut counters.values;
        counters.retain(|(id, item_level), _| id != list || *item_level <= level);
        let counter = counters
            .entry((list.clone(), level))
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
                .get(&(list.clone(), referenced_level))
                .copied()
                .unwrap_or(referenced.start);
            let format = if specification.legal {
                "decimal"
            } else {
                referenced.format.as_str()
            };
            marker = marker.replace(&placeholder, &format_list_number(value, format));
        }
        Some(marker)
    }
}

pub(crate) fn format_list_number(value: usize, format: &str) -> String {
    match format {
        "lowerLetter" => alphabetic_number(value, false),
        "upperLetter" => alphabetic_number(value, true),
        "lowerRoman" => roman_number(value).to_ascii_lowercase(),
        "upperRoman" => roman_number(value),
        "none" => String::new(),
        "decimalZero" => format!("{value:02}"),
        "decimalFullWidth" | "decimalFullWidth2" => full_width_number(value),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => enclosed_number(
            value,
            &[(1, 20, 0x2460), (21, 35, 0x3251), (36, 50, 0x32B1)],
        ),
        "decimalEnclosedParen" => enclosed_number(value, &[(1, 20, 0x2474)]),
        "decimalEnclosedFullstop" => enclosed_number(value, &[(1, 20, 0x2488)]),
        "ideographEnclosedCircle" => enclosed_number(value, &[(1, 10, 0x3280)]),
        "aiueo" | "aiueoFullWidth" => letter_of(value, AIUEO),
        "iroha" | "irohaFullWidth" => letter_of(value, IROHA),
        "ideographDigital"
        | "japaneseDigitalTenThousand"
        | "taiwaneseDigital"
        | "koreanDigital2" => value
            .to_string()
            .bytes()
            .filter_map(|digit| IDEOGRAPHS.chars().nth(usize::from(digit - b'0')))
            .collect(),
        "japaneseCounting"
        | "chineseCounting"
        | "chineseCountingThousand"
        | "taiwaneseCounting"
        | "taiwaneseCountingThousand" => counting_number(value),
        _ => value.to_string(),
    }
}

const AIUEO: &str =
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
const IROHA: &str = "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシヱヒモセスン";
const IDEOGRAPHS: &str = "〇一二三四五六七八九";

/// The value's letter, round again after the last one.
fn letter_of(value: usize, letters: &str) -> String {
    let Some(index) = value.checked_sub(1) else {
        return String::new();
    };
    letters
        .chars()
        .nth(index % letters.chars().count())
        .into_iter()
        .collect()
}

fn full_width_number(value: usize) -> String {
    value
        .to_string()
        .bytes()
        .filter_map(|digit| char::from_u32(0xFF10 + u32::from(digit - b'0')))
        .collect()
}

/// A number drawn as one character, from Unicode's runs of them (first
/// value, last value, first character); plain figures outside those.
fn enclosed_number(value: usize, runs: &[(usize, usize, u32)]) -> String {
    runs.iter()
        .find(|(first, last, _)| (*first..=*last).contains(&value))
        .and_then(|(first, _, character)| char::from_u32(character + (value - first) as u32))
        .map_or_else(|| value.to_string(), String::from)
}

/// 一, 十, 十一, 二十, 百二十三: up to 9,999, and digit by digit past it.
fn counting_number(value: usize) -> String {
    let digit = |digit: usize| IDEOGRAPHS.chars().nth(digit).into_iter();
    if value == 0 || value > 9_999 {
        return format_list_number(value, "ideographDigital");
    }
    let mut output = String::new();
    for (unit, name) in [(1_000, "千"), (100, "百"), (10, "十"), (1, "")] {
        let count = value / unit % 10;
        if count > 1 || (count == 1 && unit == 1) {
            output.extend(digit(count));
        }
        if count > 0 {
            output.push_str(name);
        }
    }
    output
}

/// `w:firstLine`, or `w:hanging` as a negative indent, in points.
fn first_line_twips(start: &quick_xml::events::BytesStart<'_>) -> Option<f64> {
    let points = |key: &[u8]| {
        attribute(start, key)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(|value| value / TWIPS_PER_POINT)
    };
    points(b"hanging")
        .map(|value| -value)
        .or_else(|| points(b"firstLine"))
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
        "numId" if stack.last().is_some_and(|item| item == "numPr") => {
            style.numbering_id = attribute(start, b"val");
        }
        "ilvl" if stack.last().is_some_and(|item| item == "numPr") => {
            style.numbering_level = Some(parse_i64(attribute(start, b"val"), 0).max(0) as usize);
        }
        "shd" if stack.last().is_some_and(|item| item == "pPr") => {
            style.shading = Some(shading_fill(start));
        }
        _ if stack.last().is_some_and(|item| item == "pBdr") => style.borders.apply(start, name),
        "keepNext" if stack.last().is_some_and(|item| item == "pPr") => {
            style.keep_next = Some(toggle_value(start));
        }
        "pageBreakBefore" if stack.last().is_some_and(|item| item == "pPr") => {
            style.page_break_before = Some(toggle_value(start));
        }
        "snapToGrid" if stack.last().is_some_and(|item| item == "pPr") => {
            style.snap_to_grid = Some(toggle_value(start));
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
            style.first_line_indent = first_line_twips(start);
            // Word writes an indent in characters beside the twips it came
            // to; other programs may write the characters alone. They are
            // in hundredths, and 0 stands for "not in characters".
            let characters = |key: &[u8]| {
                attribute(start, key)
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite() && *value != 0.0)
                    .map(|value| value / 100.0)
            };
            if style.left_indent.is_none() {
                style.left_chars = characters(b"leftChars").or_else(|| characters(b"startChars"));
            }
            if style.right_indent.is_none() {
                style.right_chars = characters(b"rightChars").or_else(|| characters(b"endChars"));
            }
            if style.first_line_indent.is_none() {
                style.first_line_chars = characters(b"hangingChars")
                    .map(|value| -value)
                    .or_else(|| characters(b"firstLineChars"));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::format_list_number;

    #[test]
    fn list_numbers_take_the_forms_japanese_documents_use() {
        for (format, value, expected) in [
            ("decimalEnclosedCircle", 1, "①"),
            ("decimalEnclosedCircle", 21, "㉑"),
            ("decimalEnclosedCircle", 50, "㊿"),
            ("decimalEnclosedCircle", 51, "51"),
            ("decimalFullWidth", 12, "１２"),
            ("aiueoFullWidth", 1, "ア"),
            ("aiueoFullWidth", 46, "ン"),
            ("iroha", 3, "ハ"),
            ("japaneseCounting", 10, "十"),
            ("japaneseCounting", 21, "二十一"),
            ("japaneseCounting", 110, "百十"),
            ("ideographDigital", 10, "一〇"),
            ("decimalZero", 3, "03"),
            ("none", 3, ""),
            ("lowerLetter", 27, "aa"),
        ] {
            assert_eq!(format_list_number(value, format), expected, "{format}");
        }
    }
}
