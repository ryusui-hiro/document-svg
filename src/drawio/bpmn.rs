//! BPMN events, gateways and activities.
//!
//! draw.io builds these from three layers the style names separately: the
//! gateway diamond behind, the event ring itself, and the symbol that says
//! which event it is.
//!
//! The rings, symbols and places of the marks follow the drawing code of
//! draw.io (Apache-2.0) closely. The outlines in `MARKS` are converted from
//! draw.io's BPMN stencil library, which has terms of its own.
//! See `THIRD_PARTY_NOTICES.md`.

use super::*;

/// A cell's two BPMN colours, its line width and its opacity.
struct Ink {
    fill: Option<String>,
    stroke: Option<String>,
    width: f64,
    /// How wide an end event's ring is.
    end_width: f64,
}

impl Ink {
    fn of(style: &Style) -> Self {
        let color = |key: &str, default: &str| match style.get(key) {
            Some(value) => parse_color(value),
            None => parse_color(default),
        };
        Self {
            fill: color("fillcolor", "#FFFFFF"),
            stroke: color("strokecolor", "#000000"),
            width: super::stroke_width(style),
            end_width: 3.0 * super::stroke_width(style),
        }
    }
}

/// What adds one path to a cell's BPMN drawing: its outline, fill colour, line
/// colour, line width and whether the line is dashed.
fn bpmn_painter<'a>(
    cell: &'a Cell,
    transform: Matrix,
    nodes: &'a mut Vec<Node>,
) -> impl FnMut(String, Option<&str>, Option<&str>, f64, bool) + 'a {
    let fill_opacity = fill_opacity(&cell.style);
    let stroke_opacity: f64 = ["opacity", "strokeopacity"]
        .map(|key| (cell.style.number(key, 100.0) / 100.0).clamp(0.0, 1.0))
        .iter()
        .product();
    let mut dashes = cell.style.clone();
    dashes.values.insert("dashed".into(), "1".into());
    let mut index = 0usize;
    move |d, fill, stroke, width, dashed| {
        if d.is_empty() {
            return;
        }
        index += 1;
        nodes.push(Node::Path {
            id: format!("drawio-{}-bpmn-{index}", cell.id),
            d,
            fill_rule: "nonzero".into(),
            fill: fill.map_or(Paint::None, |color| Paint::Solid {
                color: color.to_owned(),
                opacity: fill_opacity,
            }),
            stroke: stroke.map_or_else(Stroke::default, |color| Stroke {
                paint: Paint::Solid {
                    color: color.to_owned(),
                    opacity: stroke_opacity,
                },
                width,
                dash_array: if dashed {
                    dash_array(&dashes, width)
                } else {
                    Vec::new()
                },
                miter_limit: MITER_LIMIT,
                ..Stroke::default()
            }),
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: "drawio-bpmn".into(),
                source_id: cell.id.clone(),
                ..SourceMeta::default()
            },
        });
    }
}

/// Draw a BPMN event or gateway.
///
/// draw.io builds these from three layers rather than from one outline: an
/// optional gateway diamond behind, the event ring itself, and the symbol that
/// says which event it is. A throwing or end event inverts the symbol's colours,
/// which is what makes a terminate event a solid disc and a throwing message a
/// white envelope.
pub(super) fn draw_bpmn(cell: &Cell, rect: Rect, transform: Matrix, nodes: &mut Vec<Node>) -> bool {
    let style = &cell.style;
    let ink = Ink::of(style);
    let mut paint = bpmn_painter(cell, transform, nodes);
    let of_two = style
        .get("shape")
        .is_some_and(|shape| shape.eq_ignore_ascii_case("mxgraph.bpmn.gateway2"));
    if !of_two && style.get("background") != Some("gateway") {
        draw_bpmn_event(style, rect, &ink, &mut paint);
        return true;
    }
    // A gateway draws its diamond first, then holds its sign in the middle.
    let (cx, cy) = rect.center();
    paint(
        polygon_path(&[
            (cx, rect.y),
            (rect.right(), cy),
            (cx, rect.bottom()),
            (rect.x, cy),
        ]),
        ink.fill.as_deref(),
        ink.stroke.as_deref(),
        ink.width,
        style.flag("dashed"),
    );
    let middle = |left: f64, top: f64, width: f64, height: f64| Rect {
        x: rect.x + rect.width * left,
        y: rect.y + rect.height * top,
        width: rect.width * width,
        height: rect.height * height,
    };
    if !of_two {
        draw_bpmn_event(style, middle(0.25, 0.25, 0.5, 0.5), &ink, &mut paint);
        return true;
    }
    // The BPMN 2.0 gateway names its sign in `gwType`, and only an event-based
    // one holds a ring.
    let (symbol, sign) = match style.get("gwtype").unwrap_or("event") {
        "event" if !matches!(style.get("outline"), None | Some("none")) => {
            draw_bpmn_event(style, middle(0.2, 0.2, 0.6, 0.6), &ink, &mut paint);
            return true;
        }
        "exclusive" => ("exclusiveGw", middle(0.25, 0.25, 0.5, 0.5)),
        "parallel" => ("parallelGw", middle(0.25, 0.25, 0.5, 0.5)),
        "complex" => ("complexGw", middle(0.25, 0.25, 0.5, 0.5)),
        _ => return true,
    };
    let line = ink.stroke.as_deref();
    draw_bpmn_symbol(symbol, sign, line, line, line, ink.width, &mut paint);
    true
}

/// Draw an event's ring, as `outline` names it, and its `symbol`.
fn draw_bpmn_event(
    style: &Style,
    rect: Rect,
    ink: &Ink,
    paint: &mut impl FnMut(String, Option<&str>, Option<&str>, f64, bool),
) {
    let (fill, stroke, width) = (ink.fill.as_deref(), ink.stroke.as_deref(), ink.width);
    let outline = style.text("outline", "none");
    let dashed = style.flag("dashed") || matches!(outline.as_str(), "eventNonint" | "boundNonint");
    match outline.as_str() {
        "standard" | "eventInt" | "eventNonint" => {
            paint(ellipse_path(rect), fill, stroke, width, dashed);
        }
        "catching" | "boundInt" | "boundNonint" => {
            paint(ellipse_path(rect), fill, stroke, width, dashed);
            paint(ellipse_path(rect.grow(-2.0)), None, stroke, width, dashed);
        }
        "throwing" => {
            paint(ellipse_path(rect), fill, stroke, width, dashed);
            paint(
                ellipse_path(Rect {
                    x: rect.x + rect.width * 0.02 + 2.0,
                    y: rect.y + rect.height * 0.02 + 2.0,
                    width: rect.width * 0.96 - 4.0,
                    height: rect.height * 0.96 - 4.0,
                }),
                None,
                stroke,
                width,
                dashed,
            );
        }
        // An end event is the same ring at three times the stroke width.
        "end" => paint(ellipse_path(rect), fill, stroke, ink.end_width, dashed),
        _ => {}
    }
    let symbol = style.text("symbol", "general");
    // A throwing or end event swaps the symbol's colours over, and the BPMN 2.0
    // shapes then fill most symbols without a line round them. The older
    // `mxgraph.bpmn.shape` leaves the line off an error's only.
    let inverse = matches!(outline.as_str(), "throwing" | "end");
    let older = style
        .get("shape")
        .is_some_and(|shape| shape.eq_ignore_ascii_case("mxgraph.bpmn.shape"));
    let lined = matches!(
        symbol.as_str(),
        "message" | "timer" | "conditional" | "terminate"
    ) || (older && symbol != "error");
    let (symbol_fill, symbol_stroke) = match (inverse, lined) {
        (true, true) => (stroke, fill),
        (true, false) => (stroke, None),
        _ => (fill, stroke),
    };
    if symbol == "message" && inverse && style.get("fillcolor").map(parse_color) == Some(None) {
        // Without a fill to draw the flap in, draw.io draws it white.
        let sheet = bpmn_symbol_box("message", rect);
        paint(rectangle_path(sheet), symbol_fill, None, width, false);
        paint(flap_path(sheet), None, Some("#FFFFFF"), width, false);
        return;
    }
    draw_bpmn_symbol(
        &symbol,
        rect,
        symbol_fill,
        symbol_stroke,
        stroke,
        width,
        paint,
    );
}

/// The style a BPMN activity's or conversation's outline is drawn in when its
/// kind changes it: a call has a line four times as thick, a transaction a
/// second line inside the first and an event sub-process a dashed one.
pub(super) fn bpmn_outline_style(name: &str, style: &Style) -> Option<Style> {
    let kind = match name {
        "bpmnTask" => style.get("bpmnshapetype")?,
        "bpmnConversation" => style.get("bpmnconversationtype")?,
        _ => return None,
    };
    let settings = match (kind, name) {
        ("call", _) => {
            // An older activity takes the four units whatever its own width.
            let older = style
                .get("shape")
                .is_some_and(|shape| shape.eq_ignore_ascii_case("mxgraph.bpmn.task"));
            let own = if older {
                1.0
            } else {
                super::stroke_width(style)
            };
            vec![("strokewidth", (4.0 * own).to_string())]
        }
        ("transaction", "bpmnTask") => {
            vec![("rectoutline", "double".into()), ("indent", "3".into())]
        }
        ("subprocess", "bpmnTask") => vec![("dashed", "1".into())],
        _ => return None,
    };
    let mut own = style.clone();
    for (key, value) in settings {
        own.values.insert(key.into(), value);
    }
    Some(own)
}

/// How a part of an activity's mark is painted.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    /// In the fill colour, with a line round it.
    Filled,
    /// In the line colour throughout.
    Solid,
    /// As a line only.
    Open,
}

/// The marks draw.io stamps on an activity from its BPMN stencils, in unit
/// coordinates over the mark's own box.
const MARKS: &[(&str, &[(Mark, &str)])] = &[
    (
        "loop",
        &[(
            Mark::Open,
            "M 0.2446 0.8825 C 0.0681 0.742 0.0184 0.4876 0.1282 0.2866 C 0.238 0.0857 0.4736 -0.0001 0.6799 0.0857 C 0.8862 0.1716 0.9999 0.4027 0.9462 0.627 C 0.8925 0.8513 0.6878 0.9999 0.4669 0.975 M 0.2446 0.6512 L 0.2446 0.8825 L 0 0.8131",
        )],
    ),
    (
        "compensation",
        &[(
            Mark::Filled,
            "M 0 0.5 L 0.5 0 L 0.5 1 Z M 0.5 0.5 L 1 0 L 1 1 Z",
        )],
    ),
    (
        "adHoc",
        &[(
            Mark::Solid,
            "M 0 0.1627 C 0.0633 0.0591 0.1543 -0.0003 0.25 -0.0003 C 0.3457 -0.0003 0.4367 0.0591 0.5 0.1627 C 0.5633 0.2662 0.6543 0.3256 0.75 0.3256 C 0.8457 0.3256 0.9367 0.2662 1 0.1627 L 1 0.8364 C 0.9367 0.94 0.8457 0.9993 0.75 0.9993 C 0.6543 0.9993 0.5633 0.94 0.5 0.8364 C 0.4367 0.7328 0.3457 0.6735 0.25 0.6735 C 0.1543 0.6735 0.0633 0.7328 0 0.8364 Z",
        )],
    ),
    (
        "parallel",
        &[(
            Mark::Open,
            "M 0.2 0 L 0.2 1 M 0.5 0 L 0.5 1 M 0.8 0 L 0.8 1",
        )],
    ),
    (
        "sequential",
        &[(
            Mark::Open,
            "M 0 0.2 L 1 0.2 M 0 0.5 L 1 0.5 M 0 0.8 L 1 0.8",
        )],
    ),
    (
        "subprocess",
        &[(
            Mark::Open,
            "M 0 0 L 1 0 L 1 1 L 0 1 Z M 0.285714 0.5 L 0.714286 0.5 M 0.5 0.285714 L 0.5 0.714286",
        )],
    ),
    (
        "service",
        &[
            (
                Mark::Filled,
                "M 0.0227 0.2639 L 0.1119 0.3317 L 0.1022 0.4044 L 0 0.4439 L 0.0325 0.5814 L 0.1475 0.5672 L 0.1913 0.6272 L 0.1492 0.7252 L 0.2692 0.7979 L 0.3389 0.7109 L 0.4167 0.7204 L 0.4573 0.8199 L 0.5967 0.7883 L 0.5837 0.6746 L 0.6438 0.6272 L 0.7394 0.6762 L 0.8205 0.5561 L 0.7264 0.485 L 0.7362 0.4139 L 0.8416 0.3744 L 0.8108 0.2386 L 0.6891 0.2512 L 0.647 0.1974 L 0.6908 0.0932 L 0.5692 0.0237 L 0.493 0.1122 L 0.4184 0.1011 L 0.3713 0 L 0.2367 0.0347 L 0.2497 0.1453 L 0.1994 0.188 L 0.0957 0.1453 Z M 0.2728 0.418 C 0.2728 0.3381 0.3393 0.2733 0.4213 0.2733 C 0.5034 0.2733 0.5699 0.3381 0.5699 0.418 C 0.5699 0.4979 0.5034 0.5627 0.4213 0.5627 C 0.3393 0.5627 0.2728 0.4979 0.2728 0.418 Z",
            ),
            (
                Mark::Filled,
                "M 0.1811 0.4439 L 0.2703 0.5118 L 0.2606 0.5845 L 0.1584 0.624 L 0.1909 0.7614 L 0.3059 0.7473 L 0.3497 0.8073 L 0.3076 0.9053 L 0.4276 0.9779 L 0.4974 0.891 L 0.5751 0.9004 L 0.6157 1 L 0.7551 0.9684 L 0.7421 0.8547 L 0.8022 0.8073 L 0.8978 0.8563 L 0.9789 0.7361 L 0.8848 0.6651 L 0.8946 0.594 L 1 0.5544 L 0.9692 0.4186 L 0.8475 0.4313 L 0.8054 0.3775 L 0.8492 0.2733 L 0.7276 0.2038 L 0.6514 0.2923 L 0.5768 0.2811 L 0.5297 0.1801 L 0.3952 0.2148 L 0.4081 0.3254 L 0.3579 0.3681 L 0.2541 0.3254 Z M 0.4312 0.5981 C 0.4312 0.5182 0.4977 0.4534 0.5798 0.4534 C 0.6618 0.4534 0.7283 0.5182 0.7283 0.5981 C 0.7283 0.678 0.6618 0.7428 0.5798 0.7428 C 0.4977 0.7428 0.4312 0.678 0.4312 0.5981 Z",
            ),
        ],
    ),
    (
        "user",
        &[
            (
                Mark::Filled,
                "M 0 1 L 0 0.695 C 0.0584 0.5923 0.1481 0.512 0.2553 0.4663 C 0.2863 0.4567 0.3188 0.453 0.3511 0.4554 C 0.3504 0.5497 0.4191 0.6295 0.5106 0.6406 C 0.5604 0.6436 0.6092 0.6254 0.6455 0.5903 C 0.6817 0.5553 0.7022 0.5065 0.7021 0.4554 C 0.7407 0.4504 0.78 0.4541 0.817 0.4663 C 0.9056 0.5142 0.9715 0.5967 1 0.695 L 1 1 Z M 0.7021 0.4554 C 0.7022 0.5065 0.6817 0.5553 0.6455 0.5903 C 0.6092 0.6254 0.5604 0.6436 0.5106 0.6406 C 0.4191 0.6295 0.3504 0.5497 0.3511 0.4554 C 0.3691 0.4536 0.3869 0.45 0.4043 0.4445 L 0.4149 0.4009 C 0.3812 0.3929 0.3534 0.3685 0.3404 0.3356 C 0.3128 0.2815 0.3401 0.2214 0.4077 0.1874 C 0.4752 0.1534 0.5673 0.1534 0.6349 0.1874 C 0.7025 0.2214 0.7297 0.2815 0.7021 0.3356 C 0.6844 0.369 0.6533 0.3929 0.617 0.4009 L 0.6277 0.4445 Z",
            ),
            (
                Mark::Open,
                "M 0.1702 0.8257 L 0.1702 0.9891 M 0.7979 0.8257 L 0.7979 0.9891",
            ),
            (
                Mark::Solid,
                "M 0.3404 0.3356 C 0.2927 0.2869 0.2799 0.2129 0.3085 0.1504 C 0.3445 0.068 0.4226 0.0133 0.5106 0.0088 C 0.6102 0 0.7042 0.0569 0.7447 0.1504 C 0.7707 0.2151 0.7536 0.2896 0.7021 0.3356 C 0.7053 0.3014 0.6978 0.2671 0.6809 0.2376 C 0.636 0.2089 0.5803 0.2048 0.5319 0.2267 C 0.4807 0.2008 0.4198 0.2049 0.3723 0.2376 C 0.3516 0.2658 0.3404 0.3002 0.3404 0.3356 Z",
            ),
        ],
    ),
    (
        "manual",
        &[(
            Mark::Filled,
            "M 0 0.2362 C 0.0204 0.1213 0.0787 0.0315 0.1532 0 L 0.547 0 C 0.571 0.0161 0.5865 0.0525 0.5865 0.0928 C 0.5865 0.133 0.571 0.1695 0.547 0.1856 L 0.2845 0.1856 L 0.9519 0.1856 C 0.9809 0.2035 1 0.2469 1 0.2952 C 1 0.3435 0.9809 0.3869 0.9519 0.4049 L 0.4923 0.4049 L 0.9519 0.4049 C 0.9809 0.4228 1 0.4662 1 0.5145 C 1 0.5628 0.9809 0.6062 0.9519 0.6242 L 0.5361 0.6242 L 0.8972 0.6242 C 0.9334 0.6242 0.9628 0.6695 0.9628 0.7254 C 0.9628 0.7813 0.9334 0.8266 0.8972 0.8266 L 0.5252 0.8266 L 0.8206 0.8266 C 0.8508 0.8266 0.8753 0.8643 0.8753 0.9109 C 0.8753 0.9575 0.8508 0.9953 0.8206 0.9953 L 0.0985 0.9953 C 0.0752 1 0.0517 0.9902 0.0332 0.968 C 0.0147 0.9458 0.0027 0.9131 0 0.8772 Z",
        )],
    ),
    (
        "businessRule",
        &[
            (Mark::Filled, "M 0 0 L 1 0 L 1 1 L 0 1 Z"),
            (
                Mark::Open,
                "M 0 0.2308 L 1 0.2308 M 0.01 0.6154 L 0.994 0.6154 M 0.25 0.2308 L 0.25 1",
            ),
        ],
    ),
    (
        "script",
        &[
            (
                Mark::Filled,
                "M 0.8406 0 C 0.6812 0.1461 0.6812 0.3539 0.8406 0.5 C 1 0.6461 1 0.8539 0.8406 1 L 0.1594 1 C 0.3188 0.8539 0.3188 0.6461 0.1594 0.5 C 0 0.3539 0 0.1461 0.1594 0 Z",
            ),
            (
                Mark::Open,
                "M 0.2956 0.5 L 0.7044 0.5 M 0.1866 0.3 L 0.5954 0.3 M 0.2139 0.1 L 0.6226 0.1 M 0.4046 0.7 L 0.8134 0.7 M 0.3774 0.9 L 0.7861 0.9",
            ),
        ],
    ),
];

/// The marks a BPMN activity, conversation, data object or pool carries over
/// its outline: the kind of task in the top left corner, and what it loops
/// over or stands for in the middle of the lower edge.
pub(super) fn draw_bpmn_marks(cell: &Cell, rect: Rect, transform: Matrix, nodes: &mut Vec<Node>) {
    let style = &cell.style;
    let Some(name) = style
        .get("shape")
        .map(str::to_ascii_lowercase)
        .and_then(|shape| shape.strip_prefix("mxgraph.bpmn.").map(str::to_owned))
    else {
        return;
    };
    // The BPMN 2.0 names draw their marks with a line of one unit and move
    // them clear of a thicker outline. The older names do neither.
    let of_two = name.ends_with('2');
    let mut ink = Ink::of(style);
    let own_width = ink.width;
    if of_two {
        ink.width = 1.0;
        ink.end_width = 1.0;
    }
    let edge = |times: f64| if of_two { times * own_width } else { 0.0 };
    let mut paint = bpmn_painter(cell, transform, nodes);
    let (cx, _) = rect.center();
    let line = ink.stroke.clone();
    let line = line.as_deref();
    match name.as_str() {
        "task" | "task2" => {}
        "data" | "data2" => {
            let transfer = style.get("bpmntransfertype");
            if matches!(transfer, Some("input" | "output")) {
                let (x, y) = (rect.x + 3.0 + edge(0.5), rect.y + 3.0 + edge(0.5));
                paint(
                    polygon_path(&[
                        (x, y + 3.6),
                        (x + 7.7, y + 3.6),
                        (x + 7.7, y),
                        (x + 14.0, y + 6.0),
                        (x + 7.7, y + 12.0),
                        (x + 7.7, y + 8.4),
                        (x, y + 8.4),
                    ]),
                    line.filter(|_| transfer == Some("output")),
                    line,
                    ink.width,
                    style.flag("dashed"),
                );
            }
            if style.flag("iscollection") {
                let bars = bars_path(cx - 6.0, rect.bottom() - 12.0 - edge(0.5), true);
                paint(bars, None, line, ink.width, style.flag("dashed"));
            }
            return;
        }
        "swimlane" => {
            if style.flag("iscollection") {
                let bars = bars_path(cx - 6.0, rect.bottom() - 12.0, true);
                paint(bars, None, line, ink.width, style.flag("dashed"));
            }
            return;
        }
        "conversation" | "conversation2" => {
            if style.flag("isloopsub") {
                let call = style.get("bpmnconversationtype") == Some("call");
                let y = rect.bottom() - 14.0 - edge(if call { 2.0 } else { 0.5 });
                let sign = subprocess_path(cx - 7.0, y);
                paint(sign, None, line, ink.width, style.flag("dashed"));
            }
            return;
        }
        _ => return,
    }
    let kind = style.get("bpmnshapetype").unwrap_or("task");
    let clear = edge(if kind == "call" { 2.0 } else { 0.5 });
    let foot = rect.bottom() - 14.0 - clear - if kind == "transaction" { 3.0 } else { 0.0 };
    // draw.io leaves the fill transparent once the outline is drawn. Some marks
    // set the style's colours again, for themselves and for what follows.
    let restored = |color: &Option<String>, default: &str| {
        Some(color.clone().unwrap_or_else(|| default.to_owned()))
    };
    let (own_fill, own_line) = (
        restored(&ink.fill, "#FFFFFF"),
        restored(&ink.stroke, "#000000"),
    );
    let marker = style.get("taskmarker");
    let mut fill = None::<String>;
    let mut stamp = |mark: &str, inside: Option<&str>, x: f64, y: f64, width: f64, height: f64| {
        let Some((_, parts)) = MARKS.iter().find(|(known, _)| *known == mark) else {
            return;
        };
        let area = Rect {
            x,
            y,
            width,
            height,
        };
        for (how, part) in *parts {
            let fill = match how {
                Mark::Filled => inside,
                Mark::Solid => line,
                Mark::Open => None,
            };
            // The tilde of an ad hoc process has no line of its own.
            let stroke = line.filter(|_| mark != "adHoc");
            paint(unit_path(part, area), fill, stroke, ink.width, false);
        }
    };
    let marks = [
        "isloopstandard",
        "isloopmultiparallel",
        "isloopmultiseq",
        "isloopcomp",
        "isloopsub",
        "isadhoc",
    ];
    let shown = marks.iter().filter(|mark| style.flag(mark));
    let mut x = cx - 7.0 * shown.clone().count() as f64;
    for mark in shown {
        match *mark {
            "isloopstandard" => stamp("loop", None, x + 1.0, foot + 1.0, 12.0, 12.0),
            "isloopmultiparallel" => stamp("parallel", None, x + 1.0, foot + 1.0, 12.0, 12.0),
            "isloopmultiseq" => stamp("sequential", None, x + 1.0, foot + 1.0, 12.0, 12.0),
            "isloopcomp" => stamp("compensation", None, x, foot + 1.0, 14.0, 12.0),
            "isloopsub" => stamp("subprocess", None, x, foot, 14.0, 14.0),
            _ => stamp("adHoc", None, x + 1.0, foot + 4.0, 12.0, 6.0),
        }
        x += 14.0;
    }
    if style.flag("isadhoc") || marker == Some("service") {
        fill = own_fill.clone();
    }
    let inside = fill.as_deref();
    let (left, top) = (rect.x + clear, rect.y + clear);
    match marker {
        Some("service") => stamp("service", inside, left + 2.0, top + 2.0, 16.0, 16.0),
        Some("user") => stamp("user", inside, left + 2.0, top + 2.0, 16.0, 16.0),
        Some("manual") => stamp("manual", inside, left + 3.0, top + 3.0, 18.0, 14.0),
        Some("businessRule") => stamp("businessRule", inside, left + 4.0, top + 4.0, 18.0, 14.0),
        Some("script") => stamp("script", inside, left + 3.0, top + 3.0, 19.0, 18.0),
        Some(message @ ("send" | "receive")) => {
            let area = Rect {
                x: left + 4.0,
                y: top + 4.0,
                width: 18.0,
                height: 13.0,
            };
            let (fill, stroke) = match message {
                "send" => (own_line.as_deref(), own_fill.as_deref()),
                _ => (inside, line),
            };
            draw_envelope(area, fill, stroke, ink.width, &mut paint);
        }
        _ => {}
    }
    // An event sub-process shows the event that starts it.
    // draw.io counts its place from the corner of an envelope drawn before it.
    let past = match marker {
        Some("send" | "receive") => 4.0 + clear,
        _ => 0.0,
    };
    let corner = Rect {
        x: left + past,
        y: top + past,
        width: 20.0,
        height: 20.0,
    };
    (ink.fill, ink.stroke) = match marker {
        // A sent message leaves the two colours swapped.
        Some("send") => (own_line, own_fill),
        _ => (fill, ink.stroke),
    };
    draw_bpmn_event(style, corner, &ink, &mut paint);
}

/// The three bars of a collection or a parallel loop, or lying down those of a
/// sequential one, in a box of twelve.
fn bars_path(x: f64, y: f64, upright: bool) -> String {
    [2.4, 6.0, 9.6]
        .map(|at| {
            if upright {
                line_path((x + at, y), (x + at, y + 12.0))
            } else {
                line_path((x, y + at), (x + 12.0, y + at))
            }
        })
        .join(" ")
}

/// The boxed plus of a collapsed sub-process, in a box of fourteen.
fn subprocess_path(x: f64, y: f64) -> String {
    let frame = Rect {
        x,
        y,
        width: 14.0,
        height: 14.0,
    };
    [
        rectangle_path(frame),
        line_path((x + 4.0, y + 7.0), (x + 10.0, y + 7.0)),
        line_path((x + 7.0, y + 4.0), (x + 7.0, y + 10.0)),
    ]
    .join(" ")
}

/// The flap of a message's sheet.
fn flap_path(rect: Rect) -> String {
    polyline_path(&[(rect.x, rect.y), rect.center(), (rect.right(), rect.y)])
}

/// A message: a sheet with its flap folded down to the middle.
fn draw_envelope(
    rect: Rect,
    fill: Option<&str>,
    stroke: Option<&str>,
    width: f64,
    paint: &mut impl FnMut(String, Option<&str>, Option<&str>, f64, bool),
) {
    paint(rectangle_path(rect), fill, stroke, width, false);
    paint(flap_path(rect), None, stroke, width, false);
}

/// The twelve marks of a timer's dial and its two hands, in unit coordinates.
const TIMER: &str = "M 0.5 0 L 0.5 0.0642 M 0.7484 0.0654 L 0.7126 0.1281 M 0.93 0.2471 L 0.8673 0.2854 M 1 0.5 L 0.9338 0.5 M 0.93 0.7509 L 0.8673 0.7126 M 0.7484 0.9326 L 0.7126 0.8699 M 0.5 0.9338 L 0.5 1 M 0.2496 0.9325 L 0.2854 0.8699 M 0.068 0.7509 L 0.1307 0.7126 M 0 0.5 L 0.0642 0.5 M 0.068 0.2471 L 0.1307 0.2854 M 0.2496 0.0654 L 0.2854 0.1281 M 0.5246 0.0706 L 0.5 0.5 L 0.7804 0.5118";

/// A six-pointed star, in unit coordinates.
const STAR: &str = "M 0 0.25 L 0.3333 0.25 L 0.5 0 L 0.6667 0.25 L 1 0.25 L 0.8333 0.5 L 1 0.75 L 0.6667 0.75 L 0.5 1 L 0.3333 0.75 L 0 0.75 L 0.1667 0.5 Z";

/// The box a symbol occupies inside its event ring, as `mxBpmnShape` scales it.
pub(super) fn bpmn_symbol_box(symbol: &str, rect: Rect) -> Rect {
    let inset = |left: f64, top: f64, width: f64, height: f64| Rect {
        x: rect.x + rect.width * left,
        y: rect.y + rect.height * top,
        width: rect.width * width,
        height: rect.height * height,
    };
    match symbol {
        "message" => inset(0.15, 0.3, 0.7, 0.4),
        "timer" => inset(0.11, 0.11, 0.78, 0.78),
        "escalation" | "signal" => inset(0.19, 0.15, 0.62, 0.57),
        "conditional" => inset(0.3, 0.16, 0.4, 0.68),
        "link" => inset(0.27, 0.33, 0.46, 0.34),
        "error" => inset(0.212, 0.243, 0.58, 0.507),
        "cancel" => inset(0.22, 0.22, 0.56, 0.56),
        "compensation" => inset(0.28, 0.35, 0.44, 0.3),
        "multiple" => inset(0.2, 0.19, 0.6, 0.565),
        "parallelMultiple" => inset(0.2, 0.2, 0.6, 0.6),
        "terminate" => inset(0.05, 0.05, 0.9, 0.9),
        "exclusiveGw" => inset(0.12, 0.0, 0.76, 1.0),
        _ => rect,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_bpmn_symbol(
    symbol: &str,
    rect: Rect,
    fill: Option<&str>,
    stroke: Option<&str>,
    line_color: Option<&str>,
    width: f64,
    paint: &mut impl FnMut(String, Option<&str>, Option<&str>, f64, bool),
) {
    if symbol == "general" || symbol.is_empty() {
        return;
    }
    let box_rect = bpmn_symbol_box(symbol, rect);
    let Rect { x, y, .. } = box_rect;
    let (w, h) = (box_rect.width, box_rect.height);
    let point = |fx: f64, fy: f64| (x + w * fx, y + h * fy);
    let polygon = |points: &[(f64, f64)]| polygon_path(points);
    match symbol {
        "message" => draw_envelope(box_rect, fill, stroke, width, paint),
        "timer" => {
            paint(ellipse_path(box_rect), fill, stroke, width, false);
            paint(unit_path(TIMER, box_rect), None, stroke, width, false);
        }
        "terminate" => paint(ellipse_path(box_rect), fill, stroke, width, false),
        "error" => paint(
            polygon(&[
                point(0.0, 1.0),
                point(0.3287, 0.123),
                point(0.6194, 0.6342),
                point(1.0, 0.0),
                point(0.6625, 0.939),
                point(0.3717, 0.5064),
            ]),
            fill,
            stroke,
            width,
            false,
        ),
        "link" => paint(
            polygon(&[
                point(0.0, 0.76),
                point(0.0, 0.24),
                point(0.63, 0.24),
                point(0.63, 0.0),
                point(1.0, 0.5),
                point(0.63, 1.0),
                point(0.63, 0.76),
            ]),
            fill,
            stroke,
            width,
            false,
        ),
        "signal" => paint(
            polygon(&[point(0.0, 1.0), point(0.5, 0.0), point(1.0, 1.0)]),
            fill,
            stroke,
            width,
            false,
        ),
        "escalation" => paint(
            polygon(&[
                point(0.0, 1.0),
                point(0.5, 0.0),
                point(1.0, 1.0),
                point(0.5, 0.5),
            ]),
            fill,
            stroke,
            width,
            false,
        ),
        "multiple" => paint(
            polygon(&[
                point(0.0, 0.39),
                point(0.5, 0.0),
                point(1.0, 0.39),
                point(0.815, 1.0),
                point(0.185, 1.0),
            ]),
            fill,
            stroke,
            width,
            false,
        ),
        "cancel" => paint(
            polygon(&[
                point(0.1051, 0.0),
                point(0.5, 0.3738),
                point(0.8909, 0.0),
                point(1.0, 0.1054),
                point(0.623, 0.5),
                point(1.0, 0.8926),
                point(0.8909, 1.0),
                point(0.5, 0.6242),
                point(0.1051, 1.0),
                point(0.0, 0.8926),
                point(0.373, 0.5),
                point(0.0, 0.1054),
            ]),
            fill,
            stroke,
            width,
            false,
        ),
        "compensation" => paint(
            format!(
                "{} {}",
                polygon(&[point(0.0, 0.5), point(0.5, 0.0), point(0.5, 1.0)]),
                polygon(&[point(0.5, 0.5), point(1.0, 0.0), point(1.0, 1.0)])
            ),
            fill,
            stroke,
            width,
            false,
        ),
        "conditional" => {
            paint(rectangle_path(box_rect), fill, stroke, width, false);
            let mut lines = String::new();
            for offset in [0.1027, 0.3669, 0.6311, 0.8953] {
                if !lines.is_empty() {
                    lines.push(' ');
                }
                lines.push_str(&format!(
                    "M {} {} L {} {}",
                    n(point(0.0, offset).0),
                    n(point(0.0, offset).1),
                    n(point(0.798, offset).0),
                    n(point(0.798, offset).1)
                ));
            }
            paint(lines, None, stroke, width, false);
        }
        // A gateway's own marks are drawn the other way round: the line colour
        // fills them.
        "exclusiveGw" => paint(
            polygon(&[
                point(0.105, 0.0),
                point(0.5, 0.38),
                point(0.895, 0.0),
                point(1.0, 0.11),
                point(0.6172, 0.5),
                point(1.0, 0.89),
                point(0.895, 1.0),
                point(0.5, 0.62),
                point(0.105, 1.0),
                point(0.0, 0.89),
                point(0.3808, 0.5),
                point(0.0, 0.11),
            ]),
            line_color,
            fill,
            width,
            false,
        ),
        "parallelGw" | "parallelMultiple" => {
            let (fill, stroke) = if symbol == "parallelGw" {
                (line_color, fill)
            } else {
                (fill, stroke)
            };
            paint(
                polygon(&[
                    point(0.38, 0.0),
                    point(0.62, 0.0),
                    point(0.62, 0.38),
                    point(1.0, 0.38),
                    point(1.0, 0.62),
                    point(0.62, 0.62),
                    point(0.62, 1.0),
                    point(0.38, 1.0),
                    point(0.38, 0.62),
                    point(0.0, 0.62),
                    point(0.0, 0.38),
                    point(0.38, 0.38),
                ]),
                fill,
                stroke,
                width,
                false,
            );
        }
        "star" => {
            // A star is solid in the line colour, in the middle of the ring.
            let star = Rect {
                x: x + w / 5.0,
                y: y + h / 6.0,
                width: w * 0.6,
                height: h * 2.0 / 3.0,
            };
            paint(unit_path(STAR, star), line_color, line_color, width, false);
        }
        "complexGw" => paint(
            polygon(&[
                point(0.0, 0.44),
                point(0.36, 0.44),
                point(0.1, 0.18),
                point(0.18, 0.1),
                point(0.44, 0.36),
                point(0.44, 0.0),
                point(0.56, 0.0),
                point(0.56, 0.36),
                point(0.82, 0.1),
                point(0.9, 0.18),
                point(0.64, 0.44),
                point(1.0, 0.44),
                point(1.0, 0.56),
                point(0.64, 0.56),
                point(0.9, 0.82),
                point(0.82, 0.9),
                point(0.56, 0.64),
                point(0.56, 1.0),
                point(0.44, 1.0),
                point(0.44, 0.64),
                point(0.18, 0.9),
                point(0.1, 0.82),
                point(0.36, 0.56),
                point(0.0, 0.56),
            ]),
            line_color,
            fill,
            width,
            false,
        ),
        _ => {}
    }
}
