//! As much of CSS as the pages that programs store in Word documents use.

use std::collections::HashMap;

use svgtypes::Color;

/// Declarations past which a style sheet is cut off.
const MAX_RULES: usize = 20_000;

/// Points in a pixel.
pub(super) const PIXEL: f64 = 0.75;

/// Declarations by the names of their properties, in lower case.
#[derive(Clone, Debug, Default)]
pub(super) struct Declarations(HashMap<String, String>);

impl Declarations {
    /// Reads `name: value; name: value`.
    pub(super) fn parse(text: &str) -> Self {
        let mut own = Self::default();
        let mut margin_lost = false;
        for declaration in split_outside(text, ';') {
            let Some((name, value)) = declaration.split_once(':') else {
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            let value = value
                .rfind('!')
                .filter(|at| value[at + 1..].trim().eq_ignore_ascii_case("important"))
                .map_or(value, |at| value[..at].trim_end());
            if name.is_empty() || value.is_empty() {
                continue;
            }
            if name == "margin" || name == "padding" {
                own.set_sides(&name, value);
                continue;
            }
            if name.starts_with("margin-") && !is_length(value) {
                margin_lost = true;
                continue;
            }
            // Once Word cannot read a margin ("14,4px"), it takes the one
            // below for none.
            let value = if margin_lost && name == "margin-bottom" {
                "0"
            } else {
                value
            };
            own.0.insert(name, value.to_owned());
        }
        own
    }

    /// The one to four values of `margin` and `padding`.
    fn set_sides(&mut self, name: &str, value: &str) {
        let values: Vec<&str> = value.split_whitespace().collect();
        let sides = match *values.as_slice() {
            [all] => [all; 4],
            [vertical, horizontal] => [vertical, horizontal, vertical, horizontal],
            [top, horizontal, bottom] => [top, horizontal, bottom, horizontal],
            [top, right, bottom, left] => [top, right, bottom, left],
            _ => return,
        };
        for (side, value) in ["top", "right", "bottom", "left"].iter().zip(sides) {
            if is_length(value) {
                self.0.insert(format!("{name}-{side}"), value.to_owned());
            }
        }
    }

    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub(super) fn set(&mut self, name: &str, value: &str) {
        self.0.insert(name.to_owned(), value.to_owned());
    }

    /// Takes over the declarations of a stronger rule.
    pub(super) fn merge(&mut self, stronger: &Self) {
        for (name, value) in &stronger.0 {
            // The short form takes the place of what stood in the long ones.
            if name == "border" {
                self.0
                    .retain(|own, _| !own.starts_with("border-") || own == "border-collapse");
            }
            self.0.insert(name.clone(), value.clone());
        }
    }
}

/// One part of a selector: `td.wide#total`.
#[derive(Clone, Debug, Default)]
struct Simple {
    element: String,
    id: String,
    classes: Vec<String>,
}

impl Simple {
    fn parse(text: &str) -> Option<Self> {
        let mut own = Self::default();
        let mut rest = text;
        let name = |rest: &str| {
            rest.find(['.', '#', '[', ':'])
                .map_or(rest.len(), |at| at.max(0))
        };
        let end = name(rest);
        own.element = rest[..end].trim_matches('*').to_ascii_lowercase();
        rest = &rest[end..];
        while let Some(kind) = rest.chars().next() {
            let tail = &rest[kind.len_utf8()..];
            let end = name(tail);
            match kind {
                '.' => own.classes.push(tail[..end].to_ascii_lowercase()),
                '#' => own.id = tail[..end].to_owned(),
                // Word reads no attributes and no states.
                _ => return None,
            }
            rest = &tail[end..];
        }
        Some(own)
    }

    fn matches(&self, node: &Subject<'_>) -> bool {
        (self.element.is_empty() || self.element == node.element)
            && (self.id.is_empty() || node.id == Some(self.id.as_str()))
            && self.classes.iter().all(|class| {
                node.classes
                    .iter()
                    .any(|own| own.eq_ignore_ascii_case(class))
            })
    }

    fn weight(&self) -> u32 {
        u32::from(!self.element.is_empty())
            + 100 * self.classes.len().min(99) as u32
            + 10_000 * u32::from(!self.id.is_empty())
    }
}

/// An element as a selector sees it.
#[derive(Clone, Debug)]
pub(super) struct Subject<'a> {
    pub(super) element: &'a str,
    pub(super) id: Option<&'a str>,
    pub(super) classes: Vec<&'a str>,
}

#[derive(Debug)]
struct Rule {
    /// From the outermost element to the one that the rule is about.
    selector: Vec<Simple>,
    weight: u32,
    declarations: Declarations,
}

#[derive(Debug, Default)]
pub(super) struct Sheet(Vec<Rule>);

impl Sheet {
    pub(super) fn add(&mut self, text: &str) {
        let text = without_comments(text);
        let mut rest = text.as_str();
        while let Some(open) = rest.find('{') {
            let selectors = rest[..open].trim();
            let body = &rest[open + 1..];
            // What stands in `@media` and `@page` is another matter.
            if selectors.starts_with('@') {
                rest = &body[past_block(body)..];
                continue;
            }
            let end = body.find('}').unwrap_or(body.len());
            let declarations = Declarations::parse(&body[..end]);
            for selector in selectors.split(',') {
                let parts: Option<Vec<Simple>> = selector
                    .split(|character: char| character.is_whitespace() || character == '>')
                    .filter(|part| !part.is_empty())
                    .map(Simple::parse)
                    .collect();
                if let Some(selector) = parts.filter(|parts| !parts.is_empty())
                    && self.0.len() < MAX_RULES
                {
                    self.0.push(Rule {
                        weight: selector.iter().map(Simple::weight).sum(),
                        selector,
                        declarations: declarations.clone(),
                    });
                }
            }
            rest = body.get(end + 1..).unwrap_or_default();
        }
    }

    /// What the sheet says of the last of `path`, which stands in the others.
    pub(super) fn style(&self, path: &[Subject<'_>]) -> Declarations {
        let mut own = Declarations::default();
        let Some((node, around)) = path.split_last() else {
            return own;
        };
        let mut found: Vec<&Rule> = self
            .0
            .iter()
            .filter(|rule| {
                let Some((last, outer)) = rule.selector.split_last() else {
                    return false;
                };
                if !last.matches(node) {
                    return false;
                }
                let mut around = around.iter().rev();
                outer
                    .iter()
                    .rev()
                    .all(|part| around.any(|node| part.matches(node)))
            })
            .collect();
        found.sort_by_key(|rule| rule.weight);
        for rule in found {
            own.merge(&rule.declarations);
        }
        own
    }
}

fn without_comments(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        clean.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .split_once("*/")
            .map_or("", |(_, after)| after);
    }
    clean.push_str(rest);
    clean.replace("<!--", "").replace("-->", "")
}

/// Where the block that is open at the start of `text` has ended.
fn past_block(text: &str) -> usize {
    let mut depth = 1usize;
    for (at, character) in text.char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return at + 1;
        }
    }
    text.len()
}

/// Splits at a character that stands in neither quotes nor brackets.
fn split_outside(text: &str, at: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0usize, None);
    for (index, character) in text.char_indices() {
        match (quote, character) {
            (Some(open), _) => {
                if open == character {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(character),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, _) if character == at && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

fn is_length(value: &str) -> bool {
    value.eq_ignore_ascii_case("auto") || length(value, 12.0, 0.0).is_some()
}

/// A length in points. `em` is the size of the text and `whole` what a
/// percentage is of.
pub(super) fn length(value: &str, em: f64, whole: f64) -> Option<f64> {
    let value = value.trim();
    let end = value
        .find(|character: char| !matches!(character, '0'..='9' | '.' | '-' | '+'))
        .unwrap_or(value.len());
    let number: f64 = value[..end].parse().ok()?;
    let unit = match value[end..].trim().to_ascii_lowercase().as_str() {
        "px" => PIXEL,
        "pt" => 1.0,
        "pc" => 12.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "em" => em,
        "rem" => 12.0,
        "ex" | "ch" => em / 2.0,
        "%" => whole / 100.0,
        "" if number == 0.0 => 0.0,
        _ => return None,
    };
    Some(number * unit).filter(|points| points.is_finite() && points.abs() <= 10_000.0)
}

/// The size of text in points, for the one around it of `outer` points.
pub(super) fn font_size(value: &str, outer: f64) -> Option<f64> {
    let named = match value.trim().to_ascii_lowercase().as_str() {
        "xx-small" => 7.5,
        "x-small" => 7.5,
        "small" => 10.0,
        "medium" => 12.0,
        "large" => 13.5,
        "x-large" => 18.0,
        "xx-large" => 24.0,
        "smaller" => outer / 1.2,
        "larger" => outer * 1.2,
        _ => length(value, outer, outer)?,
    };
    (0.5..=1_638.0).contains(&named).then_some(named)
}

/// A colour as six hexadecimal digits, or nothing for none.
pub(super) fn color(value: &str) -> Option<String> {
    let value = value.trim();
    match value.to_ascii_lowercase().as_str() {
        "windowtext" => return Some("000000".into()),
        "window" => return Some("FFFFFF".into()),
        "transparent" | "auto" | "inherit" | "initial" => return None,
        _ => {}
    }
    // Old pages leave out the sign: `bgcolor="FFCC00"`.
    let bare = value.len() == 6 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    let color = if bare {
        format!("#{value}").parse::<Color>()
    } else {
        value.parse::<Color>()
    }
    .ok()?;
    (color.alpha > 0).then(|| format!("{:02X}{:02X}{:02X}", color.red, color.green, color.blue))
}

/// A line around a box: its width in points, its kind and its colour.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub(super) width: f64,
    pub(super) kind: String,
    pub(super) color: Option<String>,
}

/// The line that `border`, or `border-left` and the like, ask for. `None`
/// where nothing is said, and a width of 0 for no line.
pub(super) fn border(own: &Declarations, side: &str) -> Option<Line> {
    let mut line: Option<Line> = None;
    for name in ["border".to_owned(), format!("border-{side}")] {
        let Some(value) = own.get(&name) else {
            continue;
        };
        let mut read = Line {
            width: 2.25,
            kind: "none".into(),
            color: None,
        };
        for part in split_outside(value, ' ')
            .into_iter()
            .filter(|part| !part.is_empty())
        {
            read.take(part);
        }
        line = Some(read);
    }
    for (at, part) in ["width", "style", "color"].into_iter().enumerate() {
        for name in [format!("border-{part}"), format!("border-{side}-{part}")] {
            let Some(value) = own.get(&name) else {
                continue;
            };
            let values = split_outside(value, ' ');
            let index = match (name.matches('-').count(), side) {
                (1, "right") => 1,
                (1, "bottom") => 2,
                (1, "left") => 3,
                _ => 0,
            };
            let value = values
                .get(index)
                .or_else(|| values.get(index.saturating_sub(2)))
                .or_else(|| values.first());
            let line = line.get_or_insert_with(|| Line {
                width: 2.25,
                kind: if at == 1 { "none" } else { "" }.into(),
                color: None,
            });
            if let Some(value) = value {
                line.take(value);
            }
        }
    }
    line.filter(|line| !line.kind.is_empty()).map(|mut line| {
        if matches!(line.kind.as_str(), "none" | "hidden") {
            line.width = 0.0;
        }
        line
    })
}

impl Line {
    fn take(&mut self, part: &str) {
        let name = part.trim().to_ascii_lowercase();
        match name.as_str() {
            "none" | "hidden" | "solid" | "dotted" | "dashed" | "double" | "groove" | "ridge"
            | "inset" | "outset" => self.kind = name,
            "thin" => self.width = PIXEL,
            "medium" => self.width = 2.25,
            "thick" => self.width = 4.5,
            _ => {
                if let Some(width) = length(&name, 12.0, 0.0) {
                    self.width = width.max(0.0);
                } else if let Some(color) = color(part) {
                    self.color = Some(color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stronger_rules_win_and_ancestors_count() {
        let mut sheet = Sheet::default();
        sheet.add(
            "<!-- /* x */ .note { color: red } p { color: blue; margin: 1px 2px }
             @media print { p { color: lime } } div.box p { text-align: right } -->",
        );
        let node = |element, classes: &[&'static str]| Subject {
            element,
            id: None,
            classes: classes.to_vec(),
        };
        let style = sheet.style(&[node("div", &["box"]), node("td", &[]), node("p", &["note"])]);
        assert_eq!(style.get("color"), Some("red"));
        assert_eq!(style.get("text-align"), Some("right"));
        assert_eq!(style.get("margin-left"), Some("2px"));
        let style = sheet.style(&[node("p", &[])]);
        assert_eq!(style.get("color"), Some("blue"));
        assert_eq!(style.get("text-align"), None);
    }

    #[test]
    fn a_margin_that_cannot_be_read_takes_the_one_below_with_it() {
        let style = Declarations::parse("margin-top:6,0px; margin-bottom:13px");
        assert_eq!(style.get("margin-top"), None);
        assert_eq!(style.get("margin-bottom"), Some("0"));
    }

    #[test]
    fn lengths_colours_and_lines() {
        assert_eq!(length("16px", 12.0, 0.0), Some(12.0));
        assert_eq!(length("50%", 12.0, 80.0), Some(40.0));
        assert_eq!(length("14,4px", 12.0, 0.0), None);
        assert_eq!(color("rgb(255, 0, 16)").as_deref(), Some("FF0010"));
        assert_eq!(color("FFCC00").as_deref(), Some("FFCC00"));
        assert_eq!(color("#auto"), None);
        let style = Declarations::parse("border: 1px solid #abc; border-left: none");
        let line = border(&style, "top").unwrap();
        assert_eq!((line.width, line.color.as_deref()), (0.75, Some("AABBCC")));
        assert_eq!(border(&style, "left").unwrap().width, 0.0);
        assert!(border(&Declarations::default(), "left").is_none());
    }
}
