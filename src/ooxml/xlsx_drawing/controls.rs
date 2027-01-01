//! Form controls, drawn as Excel prints them: check boxes, option buttons,
//! lists, buttons, labels, group boxes, scroll bars and spin buttons. The file
//! says what kind a control is, what it reads and what is chosen, but holds no
//! picture of it, so each is put together here from DrawingML shapes.

use std::fmt::Write as _;

use super::EMU_PER_POINT;
use super::vml::{LegacyObject, LegacyText};
use crate::ooxml::font_metrics::FontMetrics;
use crate::xml_escape::{attr, text as escape_text};

/// A pixel of a 96 dpi screen, by which Excel measures the parts of controls.
const PIXEL: f64 = 0.75;
/// The side of the box of a check box and of the ring of an option button.
const MARK: f64 = 11.0 * PIXEL;
const MARK_LEFT: f64 = 3.0 * PIXEL;
/// Where the text of a check box starts.
const MARK_TEXT: f64 = 18.0 * PIXEL;
/// How wide the button of a list and the bar of a longer one are.
const BAR: f64 = 16.0 * PIXEL;
const FACE: &str = "F0F0F0";
const EDGE: &str = "808080";
const CHOSEN: &str = "0078D7";
/// Excel sets the text of lists in the font of the system's own controls.
const LIST_FONT: &str = "Segoe UI";
const LIST_SIZE: f64 = 9.0;
const LIST_LINE: f64 = 16.0 * PIXEL;
/// More lines than a list on a sheet can show.
const MAX_LIST_LINES: usize = 200;

/// Left, top, width and height in points, from the corner of the control.
type Place = [f64; 4];

/// The shapes of a control as the children of a group, or nothing for a kind
/// that is not known. `choices` are the texts of the cells that it lists.
pub(super) fn control_shapes(object: &LegacyObject, choices: &[String]) -> Option<String> {
    let [width, height] = object.size;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let whole = [0.0, 0.0, width, height];
    let mut shapes = Shapes::default();
    if let Some(fill) = &object.fill {
        shapes.shape("rect", whole, Some(fill), None);
    }
    if let Some(line) = &object.line {
        shapes.shape("rect", whole, None, Some((line, PIXEL)));
    }
    match object.kind.as_str() {
        "Checkbox" | "Radio" => {
            let top = match object.vertical_align.as_str() {
                "Center" => (height - MARK) / 2.0,
                "Bottom" => height - MARK - 2.0 * PIXEL,
                _ => 2.0 * PIXEL,
            };
            shapes.mark(object, [MARK_LEFT, top, MARK, MARK]);
            shapes.text(
                object,
                [MARK_TEXT, 0.0, (width - MARK_TEXT).max(PIXEL), height],
            );
        }
        "Label" => shapes.text(object, whole),
        "Button" => {
            shapes.shape("rect", whole, Some(FACE), Some((EDGE, PIXEL)));
            shapes.text(object, whole);
        }
        "GBox" => shapes.group_box(object, width, height),
        "Drop" => {
            let button = BAR.min(width);
            shapes.shape("rect", whole, Some("FFFFFF"), Some((EDGE, PIXEL)));
            if let Some(choice) = object.chosen.checked_sub(1).and_then(|at| choices.get(at)) {
                let room = [0.0, 0.0, (width - button).max(PIXEL), height];
                shapes.line_of_list(choice, room, "000000");
            }
            shapes.arrow_button([width - button, 0.0, button, height], Arrow::Down);
        }
        "List" => shapes.list(object, choices, width, height),
        "Scroll" => shapes.scroll_bar(object, width, height),
        "Spin" => {
            let half = if object.horizontal { width } else { height } / 2.0;
            if object.horizontal {
                shapes.arrow_button([0.0, 0.0, half, height], Arrow::Left);
                shapes.arrow_button([half, 0.0, half, height], Arrow::Right);
            } else {
                shapes.arrow_button([0.0, 0.0, width, half], Arrow::Up);
                shapes.arrow_button([0.0, half, width, half], Arrow::Down);
            }
        }
        _ => return None,
    }
    Some(shapes.xml)
}

#[derive(Clone, Copy)]
enum Arrow {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Default)]
struct Shapes {
    xml: String,
}

impl Shapes {
    /// A preset shape with a fill, and a line of a colour and a width.
    fn shape(&mut self, preset: &str, place: Place, fill: Option<&str>, line: Option<(&str, f64)>) {
        let geometry = format!(r#"<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>"#);
        self.drawn(&geometry, place, fill, line, "");
    }

    /// Lines through points that are shares of the place.
    fn strokes(&mut self, place: Place, strokes: &[&[(f64, f64)]], line: (&str, f64)) {
        let mut geometry =
            String::from(r#"<a:custGeom><a:pathLst><a:path w="1000" h="1000" fill="none">"#);
        for points in strokes {
            for (index, (x, y)) in points.iter().enumerate() {
                let command = if index == 0 { "moveTo" } else { "lnTo" };
                let _ = write!(
                    geometry,
                    r#"<a:{command}><a:pt x="{:.0}" y="{:.0}"/></a:{command}>"#,
                    x * 1_000.0,
                    y * 1_000.0
                );
            }
        }
        geometry.push_str("</a:path></a:pathLst></a:custGeom>");
        self.drawn(&geometry, place, None, Some(line), "");
    }

    fn drawn(
        &mut self,
        geometry: &str,
        place: Place,
        fill: Option<&str>,
        line: Option<(&str, f64)>,
        body: &str,
    ) {
        let [x, y, width, height] = place.map(|value| (value * EMU_PER_POINT).round());
        let paint = |color: Option<&str>| {
            color.map_or_else(
                || "<a:noFill/>".to_owned(),
                |color| format!(r#"<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>"#),
            )
        };
        let _ = write!(
            self.xml,
            r#"<sp><nvSpPr><cNvPr id="0" name=""/></nvSpPr><spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>{geometry}{}<a:ln w="{:.0}">{}</a:ln></spPr>{body}</sp>"#,
            paint(fill),
            line.map_or(0.0, |(_, width)| width * EMU_PER_POINT),
            paint(line.map(|(color, _)| color)),
        );
    }

    /// The box of a check box or the ring of an option button, with what is
    /// in it.
    fn mark(&mut self, object: &LegacyObject, place: Place) {
        let [x, y, side, _] = place;
        let edge = Some(("000000", PIXEL));
        if object.kind == "Radio" {
            self.shape("ellipse", place, Some("FFFFFF"), edge);
            if object.checked > 0 {
                let dot = side * 0.45;
                let at = (side - dot) / 2.0;
                self.shape("ellipse", [x + at, y + at, dot, dot], Some("000000"), None);
            }
            return;
        }
        self.shape(
            "rect",
            place,
            Some(if object.checked == 2 {
                "C0C0C0"
            } else {
                "FFFFFF"
            }),
            edge,
        );
        if object.checked > 0 {
            let mark: &[(f64, f64)] = &[(0.2, 0.5), (0.42, 0.74), (0.82, 0.26)];
            self.strokes(place, &[mark], ("000000", 1.5 * PIXEL));
        }
    }

    /// The text of the control as its file has it.
    fn text(&mut self, object: &LegacyObject, place: Place) {
        let align = match object.align.as_str() {
            "Center" => "ctr",
            "Right" => "r",
            _ => "l",
        };
        let anchor = match object.vertical_align.as_str() {
            "Center" => "ctr",
            "Bottom" => "b",
            _ => "t",
        };
        self.paragraphs(&object.lines, place, align, anchor);
    }

    fn paragraphs(&mut self, lines: &[Vec<LegacyText>], place: Place, align: &str, anchor: &str) {
        if lines.iter().all(Vec::is_empty) {
            return;
        }
        let mut body = format!(
            r#"<txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"/>"#
        );
        for line in lines {
            let _ = write!(body, r#"<a:p><a:pPr algn="{align}"/>"#);
            for run in line {
                let _ = write!(
                    body,
                    r#"<a:r><a:rPr sz="{:.0}" b="{}" i="{}" u="{}"><a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#,
                    run.size * 100.0,
                    u8::from(run.bold),
                    u8::from(run.italic),
                    if run.underline { "sng" } else { "none" },
                    run.color.as_deref().unwrap_or("000000"),
                );
                if !run.font.is_empty() {
                    let font = attr(&run.font);
                    let _ = write!(
                        body,
                        r#"<a:latin typeface="{font}"/><a:ea typeface="{font}"/>"#
                    );
                }
                let _ = write!(body, "</a:rPr><a:t>{}</a:t></a:r>", escape_text(&run.text));
            }
            body.push_str("</a:p>");
        }
        body.push_str("</txBody>");
        self.drawn(
            r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#,
            place,
            None,
            None,
            &body,
        );
    }

    /// A frame whose upper side runs through its title and leaves room for it.
    fn group_box(&mut self, object: &LegacyObject, width: f64, height: f64) {
        let left = 8.0 * PIXEL;
        let title = object.lines.first().map_or(&[][..], Vec::as_slice);
        let size = title.iter().map(|run| run.size).fold(0.0, f64::max);
        let length = title
            .iter()
            .map(|run| FontMetrics::of(&run.font).bold(run.bold).width(&run.text) * run.size)
            .sum::<f64>();
        let top = (size * 0.6).min(height / 2.0);
        let place = [0.0, top, width, height - top];
        let line = (EDGE, PIXEL);
        if length > 0.0 {
            let from = (left - 2.0 * PIXEL) / width;
            let to = ((left + length + 2.0 * PIXEL) / width).min(1.0);
            self.strokes(
                place,
                &[&[
                    (from, 0.0),
                    (0.0, 0.0),
                    (0.0, 1.0),
                    (1.0, 1.0),
                    (1.0, 0.0),
                    (to, 0.0),
                ]],
                line,
            );
            self.paragraphs(
                &object.lines[..1],
                [left, 0.0, (width - left).max(PIXEL), size * 1.3],
                "l",
                "t",
            );
        } else {
            self.shape("rect", place, None, Some(line));
        }
    }

    fn list(&mut self, object: &LegacyObject, choices: &[String], width: f64, height: f64) {
        self.shape(
            "rect",
            [0.0, 0.0, width, height],
            Some("FFFFFF"),
            Some((EDGE, PIXEL)),
        );
        let lines = ((height / LIST_LINE) as usize).min(MAX_LIST_LINES);
        let longer = choices.len() > lines && width > 2.0 * BAR;
        let room = if longer { width - BAR } else { width };
        // The first line that shows.
        let first = object.value[0].max(0.0) as usize;
        for (index, choice) in choices.iter().enumerate().skip(first).take(lines) {
            let place = [0.0, (index - first) as f64 * LIST_LINE, room, LIST_LINE];
            let chosen = index + 1 == object.chosen;
            if chosen {
                self.shape("rect", place, Some(CHOSEN), None);
            }
            self.line_of_list(choice, place, if chosen { "FFFFFF" } else { "000000" });
        }
        if longer {
            let hidden = (choices.len() - lines) as f64;
            self.bar([room, 0.0, BAR, height], false, first as f64 / hidden);
        }
    }

    fn line_of_list(&mut self, text: &str, place: Place, color: &str) {
        let [x, y, width, height] = place;
        let run = LegacyText {
            text: text.to_owned(),
            font: LIST_FONT.into(),
            size: LIST_SIZE,
            color: Some(color.into()),
            ..LegacyText::default()
        };
        let left = 3.0 * PIXEL;
        self.paragraphs(
            &[vec![run]],
            [x + left, y, (width - left).max(PIXEL), height],
            "l",
            "ctr",
        );
    }

    fn scroll_bar(&mut self, object: &LegacyObject, width: f64, height: f64) {
        let [value, least, greatest] = object.value;
        let share = if greatest > least {
            (value - least) / (greatest - least)
        } else {
            0.0
        };
        self.bar([0.0, 0.0, width, height], object.horizontal, share);
    }

    /// A scroll bar, with its thumb at a share of its way.
    fn bar(&mut self, place: Place, horizontal: bool, share: f64) {
        let [x, y, width, height] = place;
        self.shape("rect", place, Some(FACE), None);
        let (length, across) = if horizontal {
            (width, height)
        } else {
            (height, width)
        };
        let button = across.min(length / 2.0);
        let way = length - 2.0 * button;
        let thumb = button.min(way);
        let at = button + (way - thumb).max(0.0) * share.clamp(0.0, 1.0);
        let part = |from: f64, size: f64| {
            if horizontal {
                [x + from, y, size, height]
            } else {
                [x, y + from, width, size]
            }
        };
        if thumb > 1.0 {
            self.shape("rect", part(at, thumb), Some("CDCDCD"), None);
        }
        let (back, on) = if horizontal {
            (Arrow::Left, Arrow::Right)
        } else {
            (Arrow::Up, Arrow::Down)
        };
        self.arrow(part(0.0, button), back);
        self.arrow(part(length - button, button), on);
    }

    fn arrow_button(&mut self, place: Place, arrow: Arrow) {
        self.shape("rect", place, Some(FACE), Some((EDGE, PIXEL)));
        self.arrow(place, arrow);
    }

    fn arrow(&mut self, place: Place, arrow: Arrow) {
        let [x, y, width, height] = place;
        let long = (7.0 * PIXEL).min(width * 0.6).min(height * 0.6);
        let (across, down) = match arrow {
            Arrow::Up | Arrow::Down => (long, long / 2.0),
            Arrow::Left | Arrow::Right => (long / 2.0, long),
        };
        let points: [(f64, f64); 3] = match arrow {
            Arrow::Up => [(0.0, 1.0), (0.5, 0.0), (1.0, 1.0)],
            Arrow::Down => [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)],
            Arrow::Left => [(1.0, 0.0), (0.0, 0.5), (1.0, 1.0)],
            Arrow::Right => [(0.0, 0.0), (1.0, 0.5), (0.0, 1.0)],
        };
        self.strokes(
            [
                x + (width - across) / 2.0,
                y + (height - down) / 2.0,
                across,
                down,
            ],
            &[&points],
            ("404040", 1.5 * PIXEL),
        );
    }
}
