//! Reads the equations of a document (Office MathML, ECMA-376 Part 1, §22.1)
//! into a tree, which [`super::equation`] lays out.

use std::io::{Read, Seek};

use quick_xml::events::{BytesStart, Event};

use super::equation::{self, Equation};
use super::model::{Content, OBJECT, Object, Paragraph};
use super::parse::Parser;
use super::run::Run;
use crate::error::Result;
use crate::ir::TextAnchor;
use crate::ooxml::element::Element;

/// Deeper parts of an equation are left out.
const MAX_DEPTH: usize = 24;

/// Parts that stand one after the other.
pub(super) type List = Vec<Part>;

/// One part of an equation.
#[derive(Clone, Debug)]
pub(super) struct Part {
    /// How its signs look (`m:ctrlPr`): their size and colour.
    pub(super) look: Run,
    pub(super) kind: Kind,
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    Text {
        text: String,
        letters: Letters,
    },
    /// `m:nor`: text as in a sentence, in a font of its own.
    Words(Vec<Run>),
    /// `w:br`.
    Break,
    Fraction {
        bar: FractionBar,
        over: List,
        under: List,
    },
    Radical {
        degree: List,
        base: List,
    },
    /// `m:sSub`, `m:sSup`, `m:sSubSup` and, before its base, `m:sPre`.
    Scripts {
        base: List,
        below: Option<List>,
        above: Option<List>,
        before: bool,
    },
    /// A large operator, such as ∑ or ∫.
    Nary {
        sign: char,
        /// The limits stand over and under the sign, not beside it.
        stacked: bool,
        below: Option<List>,
        above: Option<List>,
        base: List,
    },
    /// Brackets around parts, with a sign between them.
    Delimited {
        open: Option<char>,
        close: Option<char>,
        between: Option<char>,
        grows: bool,
        items: Vec<List>,
    },
    Function {
        name: List,
        base: List,
    },
    Matrix {
        rows: Vec<Vec<List>>,
        columns: Vec<TextAnchor>,
    },
    /// `m:eqArr`: lines under one another.
    Lines(Vec<List>),
    /// Something under or over a part, such as what goes below `lim`.
    Limit {
        base: List,
        limit: List,
        below: bool,
    },
    Accent {
        mark: char,
        base: List,
    },
    Bar {
        above: bool,
        base: List,
    },
    /// A brace or an arrow as long as the part that it stands over or under.
    Stretched {
        sign: char,
        above: bool,
        /// The sign stands on the line, and the part over or under it.
        sign_on_line: bool,
        base: List,
    },
    /// `m:borderBox`: the lines at the top, bottom, left and right.
    Framed {
        sides: [bool; 4],
        base: List,
    },
    /// `m:box` and `m:phant`.
    Plain {
        shown: bool,
        base: List,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FractionBar {
    Line,
    None,
    Skewed,
    Slash,
}

/// Which letters a text has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Letters {
    pub(super) script: Script,
    pub(super) bold: bool,
    pub(super) italic: bool,
}

/// `m:scr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Script {
    Roman,
    Calligraphic,
    Fraktur,
    DoubleStruck,
    SansSerif,
    Monospace,
}

/// Where the limits of large operators go when an equation does not say.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// `m:intLim`.
    pub(super) integrals_stacked: bool,
    /// `m:naryLim`.
    pub(super) others_stacked: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            integrals_stacked: false,
            others_stacked: true,
        }
    }
}

impl<R: Read + Seek> Parser<'_, R> {
    /// Reads an `m:oMath` or `m:oMathPara` into the paragraph, whose text has
    /// the look of `normal`. `alone` is an equation with a line to itself.
    /// Returns where such a one stands on its line.
    pub(super) fn equation(
        &mut self,
        xml: &[u8],
        normal: &Run,
        alone: bool,
        paragraph: &mut Paragraph,
    ) -> Result<Option<TextAnchor>> {
        let tree = Element::parse(xml, self.max_events)?;
        let mut anchor = None;
        for element in &tree.children {
            match element.name.as_str() {
                "oMath" => self.put_equation(element, normal, false, paragraph),
                "oMathPara" => {
                    let place = element
                        .child("oMathParaPr")
                        .and_then(|properties| value(properties, "jc"));
                    anchor = Some(match place {
                        Some("left") => TextAnchor::Start,
                        Some("right") => TextAnchor::End,
                        _ => TextAnchor::Middle,
                    });
                    for equation in element
                        .children
                        .iter()
                        .filter(|child| child.name == "oMath")
                    {
                        self.put_equation(equation, normal, alone, paragraph);
                    }
                }
                _ => {}
            }
        }
        Ok(anchor.filter(|_| alone))
    }

    fn put_equation(
        &mut self,
        element: &Element,
        normal: &Run,
        alone: bool,
        paragraph: &mut Paragraph,
    ) {
        // What the equation starts with tells how large all its signs are.
        let first = first_child(element);
        let mut inner = match first.filter(|first| first.name != "r") {
            Some(part) => self.control(part, normal),
            None => first.map_or_else(|| normal.clone(), |run| self.look(run, normal)),
        };
        inner.bold = false;
        inner.italic = false;
        let list = self.math_list(element, normal, 0);
        for piece in equation::lay_out(&list, &inner, alone) {
            let Some(piece) = piece else {
                paragraph.runs.push(normal.with_text("\n"));
                continue;
            };
            let Equation {
                width,
                ascent,
                descent,
                ..
            } = piece;
            let mut holder = inner.with_text(OBJECT.to_string());
            holder.settle(self.theme);
            paragraph.runs.push(holder);
            paragraph.objects.push(Object {
                width,
                height: ascent + descent,
                effects: [0.0, -descent, 0.0, 0.0],
                alt_text: piece.reading.clone(),
                content: Content::Equation(Box::new(piece)),
            });
        }
    }

    /// The look that the `w:rPr` of an element gives to `normal`.
    fn look(&self, element: &Element, normal: &Run) -> Run {
        let mut look = normal.clone();
        let properties = element.child("rPr").into_iter().chain(
            // `m:rPr` comes first, under the same local name.
            element
                .children
                .iter()
                .filter(|child| child.name == "rPr")
                .skip(1),
        );
        for property in properties.flat_map(|properties| &properties.children) {
            if let Some(Event::Start(start)) = tag(property) {
                if property.name == "rStyle" {
                    if let Some(id) = property.attribute("val") {
                        look.apply_style(&self.styles.character(id));
                    }
                } else {
                    look.apply(&start, &property.name);
                }
            }
        }
        look.underline = false;
        look
    }

    /// The look of the signs of a part: its `m:ctrlPr` over the paragraph's
    /// text.
    fn control(&self, element: &Element, normal: &Run) -> Run {
        element
            .children
            .iter()
            .find(|child| child.name.ends_with("Pr"))
            .and_then(|properties| properties.child("ctrlPr"))
            .map_or_else(|| normal.clone(), |control| self.look(control, normal))
    }

    /// The parts inside an element. `normal` has the look of
    /// the paragraph's text.
    fn math_list(&mut self, element: &Element, normal: &Run, depth: usize) -> List {
        let mut list = Vec::new();
        if depth >= MAX_DEPTH {
            self.warn("DOCX equation nests too deep and is shown in part");
            return list;
        }
        for child in &element.children {
            match child.name.as_str() {
                "r" => self.math_run(child, normal, &mut list),
                "del" | "moveFrom" => {}
                // What was inserted, and content controls.
                "ins" | "moveTo" | "sdt" | "sdtContent" | "smartTag" | "oMath" | "e" => {
                    list.extend(self.math_list(child, normal, depth + 1));
                }
                _ => {
                    if let Some(part) = self.math_part(child, normal, depth) {
                        list.push(part);
                    }
                }
            }
        }
        list
    }

    fn math_run(&mut self, element: &Element, normal: &Run, list: &mut List) {
        let mut look = self.look(element, normal);
        if look.hidden {
            return;
        }
        let property = |name: &str| {
            element
                .children
                .iter()
                .filter(|child| child.name == "rPr")
                .find_map(|properties| properties.child(name))
        };
        let words = property("nor").is_some_and(is_on);
        let style = property("sty").and_then(|style| style.attribute("val"));
        let letters = Letters {
            script: match property("scr").and_then(|script| script.attribute("val")) {
                Some("script") => Script::Calligraphic,
                Some("fraktur") => Script::Fraktur,
                Some("double-struck") => Script::DoubleStruck,
                Some("sans-serif") => Script::SansSerif,
                Some("monospace") => Script::Monospace,
                _ => Script::Roman,
            },
            bold: matches!(style, Some("b" | "bi")),
            italic: !matches!(style, Some("p" | "b")),
        };
        let mut text = String::new();
        let flush = |text: &mut String, list: &mut List, look: &mut Run| {
            if text.is_empty() {
                return;
            }
            let text = std::mem::take(text);
            let kind = if words {
                let mut runs = look.with_text(text).by_font(self.theme);
                for run in &mut runs {
                    run.settle(self.theme);
                }
                Kind::Words(runs)
            } else {
                Kind::Text { text, letters }
            };
            list.push(Part {
                look: look.clone(),
                kind,
            });
        };
        for child in &element.children {
            match child.name.as_str() {
                "t" => text.extend(
                    child
                        .text
                        .chars()
                        .filter(|character| !character.is_control()),
                ),
                "tab" => text.push(' '),
                "sym" => text.extend(
                    child
                        .attribute("char")
                        .and_then(|code| u32::from_str_radix(code, 16).ok())
                        .and_then(char::from_u32),
                ),
                "br" => {
                    flush(&mut text, list, &mut look);
                    list.push(Part {
                        look: look.clone(),
                        kind: Kind::Break,
                    });
                }
                _ => {}
            }
        }
        flush(&mut text, list, &mut look);
    }

    fn math_part(&mut self, element: &Element, normal: &Run, depth: usize) -> Option<Part> {
        let nothing = Element::default();
        let properties = element
            .children
            .iter()
            .find(|child| child.name.ends_with("Pr"))
            .unwrap_or(&nothing);
        let look = self.control(element, normal);
        let mut part = |name: &str| {
            element
                .child(name)
                .map(|child| self.math_list(child, normal, depth + 1))
                .unwrap_or_default()
        };
        let kind = match element.name.as_str() {
            "f" => Kind::Fraction {
                bar: match value(properties, "type") {
                    Some("noBar") => FractionBar::None,
                    Some("skw") => FractionBar::Skewed,
                    Some("lin") => FractionBar::Slash,
                    _ => FractionBar::Line,
                },
                over: part("num"),
                under: part("den"),
            },
            "rad" => Kind::Radical {
                degree: if switch(properties, "degHide") {
                    Vec::new()
                } else {
                    part("deg")
                },
                base: part("e"),
            },
            "sSub" | "sSup" | "sSubSup" | "sPre" => Kind::Scripts {
                base: part("e"),
                below: element.child("sub").is_some().then(|| part("sub")),
                above: element.child("sup").is_some().then(|| part("sup")),
                before: element.name == "sPre",
            },
            "nary" => {
                let sign = character(properties, "chr")
                    .unwrap_or(Some('∫'))
                    .unwrap_or('∫');
                let shown = |hide: &str, name: &str| {
                    !switch(properties, hide) && element.child(name).is_some()
                };
                let (has_below, has_above) = (shown("subHide", "sub"), shown("supHide", "sup"));
                let (below, above) = (
                    has_below.then(|| part("sub")),
                    has_above.then(|| part("sup")),
                );
                let base = part("e");
                let limits = self.settings.math_limits;
                Kind::Nary {
                    sign,
                    stacked: match value(properties, "limLoc") {
                        Some(place) => place == "undOvr",
                        None if matches!(sign, '∫'..='∳') => limits.integrals_stacked,
                        None => limits.others_stacked,
                    },
                    below,
                    above,
                    base,
                }
            }
            "d" => Kind::Delimited {
                open: character(properties, "begChr").unwrap_or(Some('(')),
                close: character(properties, "endChr").unwrap_or(Some(')')),
                between: character(properties, "sepChr").unwrap_or(Some('|')),
                grows: properties.child("grow").is_none_or(is_on),
                items: element
                    .children
                    .iter()
                    .filter(|child| child.name == "e")
                    .map(|child| self.math_list(child, normal, depth + 1))
                    .collect(),
            },
            "func" => Kind::Function {
                name: part("fName"),
                base: part("e"),
            },
            "m" => Kind::Matrix {
                columns: columns(properties),
                rows: element
                    .children
                    .iter()
                    .filter(|child| child.name == "mr")
                    .map(|row| {
                        row.children
                            .iter()
                            .filter(|child| child.name == "e")
                            .map(|child| self.math_list(child, normal, depth + 1))
                            .collect()
                    })
                    .collect(),
            },
            "eqArr" => Kind::Lines(
                element
                    .children
                    .iter()
                    .filter(|child| child.name == "e")
                    .map(|child| self.math_list(child, normal, depth + 1))
                    .collect(),
            ),
            "limLow" | "limUpp" => Kind::Limit {
                base: part("e"),
                limit: part("lim"),
                below: element.name == "limLow",
            },
            "acc" => Kind::Accent {
                mark: character(properties, "chr")
                    .unwrap_or(Some('\u{302}'))
                    .unwrap_or(' '),
                base: part("e"),
            },
            "bar" => Kind::Bar {
                above: value(properties, "pos") == Some("top"),
                base: part("e"),
            },
            "groupChr" => {
                let above = value(properties, "pos") == Some("top");
                // Which of the two stands on the line: the upper or the lower.
                let line = value(properties, "vertJc").unwrap_or(if above { "bot" } else { "top" });
                Kind::Stretched {
                    sign: character(properties, "chr")
                        .unwrap_or(Some('⏟'))
                        .unwrap_or(' '),
                    above,
                    sign_on_line: (line == "top") == above,
                    base: part("e"),
                }
            }
            "borderBox" => Kind::Framed {
                sides: ["hideTop", "hideBot", "hideLeft", "hideRight"]
                    .map(|side| !switch(properties, side)),
                base: part("e"),
            },
            "box" => Kind::Plain {
                shown: true,
                base: part("e"),
            },
            "phant" => Kind::Plain {
                shown: properties.child("show").is_none_or(is_on),
                base: part("e"),
            },
            _ => return None,
        };
        Some(Part { look, kind })
    }
}

/// An element's start tag, for the readers of text properties.
fn tag(element: &Element) -> Option<Event<'static>> {
    let mut start = BytesStart::new(element.name.clone());
    for (name, value) in element.attributes() {
        start.push_attribute((name, value));
    }
    Some(Event::Start(start))
}

fn first_child(element: &Element) -> Option<&Element> {
    let first = element
        .children
        .iter()
        .find(|child| !matches!(child.name.as_str(), "del" | "moveFrom" | "argPr"))?;
    if matches!(first.name.as_str(), "ins" | "moveTo") {
        return first_child(first);
    }
    Some(first)
}

/// The `m:val` of a child.
fn value<'a>(properties: &'a Element, name: &str) -> Option<&'a str> {
    properties.child(name)?.attribute("val")
}

fn is_on(property: &Element) -> bool {
    property
        .attribute("val")
        .is_none_or(|value| !matches!(value, "0" | "false" | "off"))
}

/// Whether a child stands there that is not switched off.
fn switch(properties: &Element, name: &str) -> bool {
    properties.child(name).is_some_and(is_on)
}

/// The sign that a child names: `None` without that child, and `Some(None)`
/// where it says that there is no sign.
fn character(properties: &Element, name: &str) -> Option<Option<char>> {
    let value = properties.child(name)?.attribute("val").unwrap_or_default();
    Some(value.chars().next())
}

/// Where the cells of a matrix stand in their columns.
fn columns(properties: &Element) -> Vec<TextAnchor> {
    let mut columns = Vec::new();
    let groups = properties
        .child("mcs")
        .into_iter()
        .flat_map(|groups| &groups.children);
    for group in groups.filter_map(|group| group.child("mcPr")) {
        let count = value(group, "count")
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(1)
            .min(64);
        let anchor = match value(group, "mcJc") {
            Some("left") => TextAnchor::Start,
            Some("right") => TextAnchor::End,
            _ => TextAnchor::Middle,
        };
        columns.extend(std::iter::repeat_n(anchor, count));
    }
    columns
}
