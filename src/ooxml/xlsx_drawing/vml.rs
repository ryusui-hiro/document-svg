//! The VML part behind `<legacyDrawing>` of a worksheet: what it says of the
//! form controls and the embedded objects of the sheet. Cell comments stand in
//! the same part; they are read elsewhere.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::ooxml::vml::{PictureLook, color_value, is_true};
use crate::ooxml::{attribute, decode_xml_reference, local_name};

/// The shape type of form controls, which has neither fill nor line unless a
/// shape says so itself.
const CONTROL_TYPE: &str = "t201";

/// A stretch of a control's text in one look.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::ooxml) struct LegacyText {
    pub(super) text: String,
    pub(super) font: String,
    /// In points.
    pub(super) size: f64,
    pub(super) color: Option<String>,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
}

/// A form control or an embedded object as VML has it.
#[derive(Clone, Debug, Default)]
pub(in crate::ooxml) struct LegacyObject {
    /// The `shapeId` by which the worksheet calls it.
    pub(super) id: String,
    /// `Checkbox`, `Radio`, `Drop`, `Pict` and so on.
    pub(super) kind: String,
    /// The relationship of its picture, from the VML part.
    pub(super) picture: Option<String>,
    pub(super) look: PictureLook,
    pub(super) fill: Option<String>,
    pub(super) line: Option<String>,
    pub(super) hidden: bool,
    pub(super) printed: bool,
    /// Column, pixels, row, pixels of the one corner and of the other.
    pub(super) anchor: Option<[i64; 8]>,
    /// Left and top on the sheet, where the style says so, and width and
    /// height, all in points.
    pub(super) position: Option<[f64; 2]>,
    pub(super) size: [f64; 2],
    pub(super) lines: Vec<Vec<LegacyText>>,
    pub(super) align: String,
    pub(super) vertical_align: String,
    /// 0, 1, or 2 for a mark that is neither.
    pub(super) checked: u8,
    pub(super) horizontal: bool,
    /// The value of a scroll bar, and the least and the greatest it can have.
    pub(super) value: [f64; 3],
    /// The cells that a list shows, and which of them is chosen, from 1.
    pub(super) choices: String,
    pub(super) chosen: usize,
}

/// The objects of the part in its order, which is theirs from back to front.
/// What a broken part holds up to the error is kept.
pub(in crate::ooxml) fn legacy_objects(vml: &[u8], max_events: usize) -> Vec<LegacyObject> {
    let mut reader = Reader::from_reader(vml);
    reader.config_mut().check_end_names = false;
    let mut buffer = Vec::new();
    let mut objects = Vec::new();
    let mut current = None::<LegacyObject>;
    let mut state = TextState::default();
    let mut field = String::new();
    let mut groups = Vec::<Group>::new();
    for _ in 0..max_events {
        let Ok(event) = reader.read_event_into(&mut buffer) else {
            break;
        };
        match event {
            Event::Eof => break,
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"shape" =>
            {
                current = Some(shape_of(&start, groups.last()));
                state = TextState::default();
            }
            Event::Start(start)
                if local_name(start.name().as_ref()) == b"group" && groups.len() < 64 =>
            {
                groups.push(Group::of(&start, groups.last()));
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"group" => {
                groups.pop();
            }
            Event::End(end) if local_name(end.name().as_ref()) == b"shape" => {
                objects.extend(
                    current
                        .take()
                        .filter(|object| !matches!(object.kind.as_str(), "" | "Note")),
                );
            }
            Event::Start(start) => {
                if let Some(object) = &mut current {
                    let name = local_name(start.name().as_ref()).to_vec();
                    open_element(object, &mut state, &name, &start);
                    field = String::from_utf8_lossy(&name).into_owned();
                }
            }
            Event::Empty(start) => {
                if let Some(object) = &mut current {
                    let name = local_name(start.name().as_ref()).to_vec();
                    if matches!(name.as_slice(), b"imagedata" | b"br" | b"div") {
                        open_element(object, &mut state, &name, &start);
                    }
                    // An empty element of the client data says yes.
                    set_field(object, &String::from_utf8_lossy(&name), "True");
                }
            }
            Event::End(end) => {
                match local_name(end.name().as_ref()) {
                    b"font" => {
                        state.fonts.pop();
                    }
                    b"b" | b"strong" => state.bold = state.bold.saturating_sub(1),
                    b"i" | b"em" => state.italic = state.italic.saturating_sub(1),
                    b"u" => state.underline = state.underline.saturating_sub(1),
                    b"textbox" => state.reads = false,
                    _ => {}
                }
                field.clear();
            }
            Event::Text(text) => {
                if let Some(object) = &mut current {
                    let text = String::from_utf8_lossy(&text);
                    if state.reads {
                        add_text(object, &state, &text);
                    } else {
                        set_field(object, &field, text.trim());
                    }
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(object) = &mut current
                    && state.reads
                    && let Ok(text) = decode_xml_reference(&reference, "the text of a form control")
                {
                    add_text(object, &state, &text);
                }
            }
            _ => {}
        }
        buffer.clear();
    }
    objects
}

/// The HTML around a piece of text.
#[derive(Default)]
struct TextState {
    reads: bool,
    fonts: Vec<(String, f64, Option<String>)>,
    bold: usize,
    italic: usize,
    underline: usize,
}

/// The measure of the shapes in a `<v:group>`, which count in units of their
/// own: where its origin lies on the sheet, and how long a unit is, in points.
struct Group {
    origin: [f64; 2],
    unit: [f64; 2],
}

impl Group {
    fn of(start: &BytesStart<'_>, parent: Option<&Self>) -> Self {
        let (position, size) = place_of(start, parent);
        let pair = |name: &[u8], default: f64| {
            let value = attribute(start, name).unwrap_or_default();
            let mut parts = value.split(',').map(|part| part.trim().parse::<f64>().ok());
            [(); 2].map(|()| {
                parts
                    .next()
                    .flatten()
                    .filter(|value| value.is_finite())
                    .unwrap_or(default)
            })
        };
        let from = pair(b"coordorigin", 0.0);
        let count = pair(b"coordsize", 1_000.0);
        let unit = [0, 1].map(|at| size[at] / count[at].abs().max(1.0));
        let position = position.unwrap_or_default();
        Self {
            origin: [0, 1].map(|at| position[at] - from[at] * unit[at]),
            unit,
        }
    }
}

/// Where a shape or a group stands on the sheet, if it says so, and how large
/// it is.
fn place_of(start: &BytesStart<'_>, group: Option<&Group>) -> (Option<[f64; 2]>, [f64; 2]) {
    let style = attribute(start, b"style").unwrap_or_default();
    let number = |names: [&str; 2]| {
        names.iter().find_map(|name| {
            let value = style_setting(&style, name)?;
            value
                .strip_suffix("pt")
                .unwrap_or(value)
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        })
    };
    let corner = [["margin-left", "left"], ["margin-top", "top"]].map(number);
    let size = [["width", ""], ["height", ""]].map(|names| number(names).unwrap_or(0.0).max(0.0));
    let Some(group) = group else {
        let [Some(x), Some(y)] = corner else {
            return (None, size);
        };
        return (Some([x, y]), size);
    };
    (
        Some([0, 1].map(|at| group.origin[at] + corner[at].unwrap_or(0.0) * group.unit[at])),
        [0, 1].map(|at| size[at] * group.unit[at]),
    )
}

fn style_setting<'a>(style: &'a str, name: &str) -> Option<&'a str> {
    style
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim())
}

fn shape_of(start: &BytesStart<'_>, group: Option<&Group>) -> LegacyObject {
    let id = attribute(start, b"spid")
        .or_else(|| attribute(start, b"id"))
        .unwrap_or_default();
    let kind = attribute(start, b"type").unwrap_or_default();
    let (position, size) = place_of(start, group);
    let style = attribute(start, b"style").unwrap_or_default();
    // Only what the shape says itself counts: the types that Excel gives its
    // objects have neither fill nor line.
    let paint = |on: &[u8], color: &[u8], default: bool| {
        attribute(start, on)
            .map_or(default, |value| is_true(&value))
            .then(|| attribute(start, color).and_then(|color| color_value(&color)))
            .flatten()
    };
    let control = kind.ends_with(CONTROL_TYPE);
    LegacyObject {
        id: id.rsplit("_s").next().unwrap_or_default().to_owned(),
        fill: paint(b"filled", b"fillcolor", control),
        line: paint(b"stroked", b"strokecolor", control),
        hidden: style_setting(&style, "visibility") == Some("hidden"),
        printed: true,
        position,
        size,
        ..LegacyObject::default()
    }
}

fn open_element(
    object: &mut LegacyObject,
    state: &mut TextState,
    name: &[u8],
    start: &BytesStart<'_>,
) {
    match name {
        b"ClientData" => {
            object.kind = attribute(start, b"ObjectType").unwrap_or_default();
        }
        b"imagedata" => {
            object.picture = attribute(start, b"relid").or_else(|| attribute(start, b"id"));
            object.look = PictureLook::read(|name| attribute(start, name.as_bytes()));
        }
        b"textbox" => state.reads = true,
        b"div" if state.reads => object.lines.push(Vec::new()),
        b"br" if state.reads => object.lines.push(Vec::new()),
        b"font" => {
            let (face, size, color) = state.fonts.last().cloned().unwrap_or_default();
            state.fonts.push((
                attribute(start, b"face").unwrap_or(face),
                // In twentieths of a point.
                attribute(start, b"size")
                    .and_then(|size| size.parse::<f64>().ok())
                    .filter(|size| (20.0..=8_000.0).contains(size))
                    .map_or(size, |size| size / 20.0),
                attribute(start, b"color")
                    .and_then(|color| color_value(&color))
                    .or(color),
            ));
        }
        b"b" | b"strong" => state.bold += 1,
        b"i" | b"em" => state.italic += 1,
        b"u" => state.underline += 1,
        _ => {}
    }
}

/// Adds text with its white space as HTML has it: a line break of the file is
/// a space.
fn add_text(object: &mut LegacyObject, state: &TextState, text: &str) {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if !matches!(character, ' ' | '\n' | '\r' | '\t') {
            shown.push(character);
        } else if !shown.ends_with(' ') {
            shown.push(' ');
        }
    }
    if object.lines.is_empty() {
        object.lines.push(Vec::new());
    }
    let Some(line) = object.lines.last_mut() else {
        return;
    };
    if line.is_empty() && shown.trim().is_empty() {
        return;
    }
    let (font, size, color) = state.fonts.last().cloned().unwrap_or_default();
    line.push(LegacyText {
        text: shown,
        font,
        size: if size > 0.0 { size } else { 9.0 },
        color,
        bold: state.bold > 0,
        italic: state.italic > 0,
        underline: state.underline > 0,
    });
}

fn set_field(object: &mut LegacyObject, field: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let number = || {
        value
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
    };
    let yes = !matches!(value, "False" | "false" | "0" | "f");
    match field {
        "Anchor" => {
            let parts = value
                .split(',')
                .filter_map(|part| part.trim().parse::<i64>().ok())
                .collect::<Vec<_>>();
            object.anchor = <[i64; 8]>::try_from(parts).ok();
        }
        "PrintObject" => object.printed = yes,
        "Visible" => object.hidden |= !yes,
        "TextHAlign" => value.clone_into(&mut object.align),
        "TextVAlign" => value.clone_into(&mut object.vertical_align),
        "Checked" => {
            object.checked = match value {
                "True" => 1,
                value => value.parse::<u8>().unwrap_or(0).min(2),
            }
        }
        "Horiz" => object.horizontal = yes,
        "Val" => object.value[0] = number(),
        "Min" => object.value[1] = number(),
        "Max" => object.value[2] = number(),
        "FmlaRange" => value.clone_into(&mut object.choices),
        "Sel" => object.chosen = value.parse().unwrap_or(0),
        _ => {}
    }
}
