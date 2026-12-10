//! The icons of Excel's conditional-format icon sets, drawn as small vector
//! shapes. Excel's own icons are bitmaps; these keep their shape and colour
//! so a sheet reads the same at a glance.

use crate::ir::{IDENTITY, LineCap, LineJoin, Node, Paint, SourceMeta, Stroke};

const RED: &str = "#D6403A";
const YELLOW: &str = "#F2B90F";
const GREEN: &str = "#2E9E4F";
const GREY: &str = "#808080";
const BLACK: &str = "#262626";
const PINK: &str = "#F2A09C";
const LIGHT_GREY: &str = "#C9C9C9";
const BLUE: &str = "#3F7FC1";

/// The number of icons in a set, or `None` for a set this module does not
/// know.
pub(super) fn icon_count(set: &str) -> Option<usize> {
    match set {
        "3Arrows" | "3ArrowsGray" | "3Flags" | "3TrafficLights1" | "3TrafficLights2" | "3Signs"
        | "3Symbols" | "3Symbols2" | "3Stars" | "3Triangles" => Some(3),
        "4Arrows" | "4ArrowsGray" | "4RedToBlack" | "4Rating" | "4TrafficLights" => Some(4),
        "5Arrows" | "5ArrowsGray" | "5Rating" | "5Quarters" | "5Boxes" => Some(5),
        _ => None,
    }
}

enum Icon {
    /// An arrow pointing `degrees` clockwise from straight up.
    Arrow(f64, &'static str),
    Circle(&'static str),
    /// A circle with a white cross, exclamation mark or tick.
    Symbol(&'static str, Glyph),
    /// The mark alone, in colour.
    Mark(&'static str, Glyph),
    Flag(&'static str),
    Diamond(&'static str),
    Triangle(&'static str),
    /// Rising bars, the first `filled` of `total` in colour.
    Rating(usize, usize),
    /// A circle filled by quarters.
    Quarters(usize),
    /// A 2 x 2 grid with `filled` boxes in colour.
    Boxes(usize),
    Star(Fill),
    /// A triangle pointing up or down, or a dash between them.
    Trend(i8),
}

#[derive(Clone, Copy)]
enum Glyph {
    Cross,
    Exclamation,
    Tick,
}

#[derive(Clone, Copy)]
enum Fill {
    Empty,
    Half,
    Full,
}

fn icon(set: &str, index: usize) -> Option<Icon> {
    use Icon::*;
    let arrows_3 = [(180.0, RED), (90.0, YELLOW), (0.0, GREEN)];
    let arrows_4 = [(180.0, RED), (135.0, YELLOW), (45.0, YELLOW), (0.0, GREEN)];
    let arrows_5 = [
        (180.0, RED),
        (135.0, YELLOW),
        (90.0, YELLOW),
        (45.0, YELLOW),
        (0.0, GREEN),
    ];
    let pick = |arrows: &[(f64, &'static str)], grey: bool| {
        arrows
            .get(index)
            .map(|(angle, colour)| Arrow(*angle, if grey { GREY } else { colour }))
    };
    let three = [RED, YELLOW, GREEN];
    Some(match set {
        "3Arrows" => pick(&arrows_3, false)?,
        "3ArrowsGray" => pick(&arrows_3, true)?,
        "4Arrows" => pick(&arrows_4, false)?,
        "4ArrowsGray" => pick(&arrows_4, true)?,
        "5Arrows" => pick(&arrows_5, false)?,
        "5ArrowsGray" => pick(&arrows_5, true)?,
        "3TrafficLights1" | "3TrafficLights2" => Circle(three.get(index)?),
        "4TrafficLights" => Circle([BLACK, RED, YELLOW, GREEN].get(index)?),
        "4RedToBlack" => Circle([BLACK, GREY, PINK, RED].get(index)?),
        "3Signs" => match index {
            0 => Diamond(RED),
            1 => Triangle(YELLOW),
            2 => Circle(GREEN),
            _ => return None,
        },
        "3Symbols" | "3Symbols2" => {
            let mark = *[Glyph::Cross, Glyph::Exclamation, Glyph::Tick].get(index)?;
            let colour = three[index];
            if set == "3Symbols" {
                Symbol(colour, mark)
            } else {
                Mark(colour, mark)
            }
        }
        "3Flags" => Flag(three.get(index)?),
        "4Rating" if index < 4 => Rating(index + 1, 4),
        "5Rating" if index < 5 => Rating(index, 4),
        "5Quarters" if index < 5 => Quarters(index),
        "5Boxes" if index < 5 => Boxes(index),
        "3Stars" => Star(*[Fill::Empty, Fill::Half, Fill::Full].get(index)?),
        "3Triangles" => Trend(*[-1, 0, 1].get(index)?),
        _ => return None,
    })
}

/// The nodes of icon `index` (0 is the lowest band) of `set`, in a square of
/// `size` points whose top-left corner is at `x`, `y`.
pub(super) fn icon_nodes(
    set: &str,
    index: usize,
    x: f64,
    y: f64,
    size: f64,
    id: &str,
) -> Vec<Node> {
    let Some(icon) = icon(set, index) else {
        return Vec::new();
    };
    let point = |u: f64, v: f64| (x + u * size, y + v * size);
    let fill =
        |d: String, colour: &str, suffix: &str| path(id, suffix, d, Paint::solid(colour), None);
    match icon {
        Icon::Arrow(angle, colour) => {
            // An upward arrow in the unit square, turned about its centre.
            let shape = [
                (0.5, 0.06),
                (0.94, 0.5),
                (0.66, 0.5),
                (0.66, 0.94),
                (0.34, 0.94),
                (0.34, 0.5),
                (0.06, 0.5),
            ];
            let (sin, cos) = angle.to_radians().sin_cos();
            let turned = shape.map(|(u, v)| {
                let (du, dv) = (u - 0.5, v - 0.5);
                point(0.5 + du * cos - dv * sin, 0.5 + du * sin + dv * cos)
            });
            vec![fill(polygon(&turned), colour, "arrow")]
        }
        Icon::Circle(colour) => vec![fill(circle(point(0.5, 0.5), size * 0.42), colour, "circle")],
        Icon::Symbol(colour, mark) => vec![
            fill(circle(point(0.5, 0.5), size * 0.44), colour, "circle"),
            mark_node(id, mark, &point, size, "#FFFFFF"),
        ],
        Icon::Mark(colour, mark) => vec![mark_node(id, mark, &point, size * 1.15, colour)],
        Icon::Flag(colour) => vec![
            fill(
                polygon(&[
                    point(0.2, 0.08),
                    point(0.3, 0.08),
                    point(0.3, 0.94),
                    point(0.2, 0.94),
                ]),
                BLACK,
                "pole",
            ),
            fill(
                polygon(&[
                    point(0.3, 0.1),
                    point(0.86, 0.1),
                    point(0.72, 0.31),
                    point(0.86, 0.52),
                    point(0.3, 0.52),
                ]),
                colour,
                "flag",
            ),
        ],
        Icon::Diamond(colour) => vec![fill(
            polygon(&[
                point(0.5, 0.06),
                point(0.94, 0.5),
                point(0.5, 0.94),
                point(0.06, 0.5),
            ]),
            colour,
            "diamond",
        )],
        Icon::Triangle(colour) => vec![fill(
            polygon(&[point(0.5, 0.08), point(0.94, 0.9), point(0.06, 0.9)]),
            colour,
            "triangle",
        )],
        Icon::Rating(filled, total) => (0..total)
            .map(|bar| {
                let width = 0.8 / total as f64;
                let left = 0.1 + bar as f64 * width;
                let top = 0.9 - 0.8 * (bar + 1) as f64 / total as f64;
                fill(
                    polygon(&[
                        point(left + width * 0.12, top),
                        point(left + width * 0.88, top),
                        point(left + width * 0.88, 0.9),
                        point(left + width * 0.12, 0.9),
                    ]),
                    if bar < filled { BLUE } else { LIGHT_GREY },
                    &format!("bar-{bar}"),
                )
            })
            .collect(),
        Icon::Quarters(filled) => {
            let centre = point(0.5, 0.5);
            let radius = size * 0.42;
            let mut nodes = vec![path(
                id,
                "ring",
                circle(centre, radius),
                Paint::solid("#FFFFFF"),
                Some(BLACK),
            )];
            if filled == 4 {
                nodes.push(fill(circle(centre, radius), BLACK, "quarters"));
            } else if filled > 0 {
                // A sector from twelve o'clock, clockwise.
                let end = (filled as f64 * 90.0).to_radians();
                let (ex, ey) = (centre.0 + radius * end.sin(), centre.1 - radius * end.cos());
                nodes.push(fill(
                    format!(
                        "M {} {} V {} A {} {} 0 {} 1 {} {} Z",
                        fmt(centre.0),
                        fmt(centre.1),
                        fmt(centre.1 - radius),
                        fmt(radius),
                        fmt(radius),
                        u8::from(filled > 2),
                        fmt(ex),
                        fmt(ey)
                    ),
                    BLACK,
                    "quarters",
                ));
            }
            nodes
        }
        Icon::Boxes(filled) => [(0.1, 0.1), (0.52, 0.1), (0.1, 0.52), (0.52, 0.52)]
            .iter()
            .enumerate()
            .map(|(box_index, (u, v))| {
                fill(
                    polygon(&[
                        point(*u, *v),
                        point(u + 0.38, *v),
                        point(u + 0.38, v + 0.38),
                        point(*u, v + 0.38),
                    ]),
                    if box_index < filled { BLUE } else { LIGHT_GREY },
                    &format!("box-{box_index}"),
                )
            })
            .collect(),
        Icon::Star(state) => {
            let points = (0..10)
                .map(|corner| {
                    let angle = (corner as f64 * 36.0).to_radians();
                    let radius = if corner % 2 == 0 { 0.46 } else { 0.19 };
                    point(0.5 + radius * angle.sin(), 0.53 - radius * angle.cos())
                })
                .collect::<Vec<_>>();
            let outline = polygon(&points);
            match state {
                Fill::Empty => vec![path(
                    id,
                    "star",
                    outline,
                    Paint::solid("#FFFFFF"),
                    Some(YELLOW),
                )],
                Fill::Full => vec![fill(outline, YELLOW, "star")],
                Fill::Half => {
                    let left = points
                        .iter()
                        .copied()
                        .filter(|(px, _)| *px <= x + size * 0.5 + 1e-9)
                        .collect::<Vec<_>>();
                    vec![
                        path(id, "star", outline, Paint::solid("#FFFFFF"), Some(YELLOW)),
                        fill(polygon(&left), YELLOW, "star-half"),
                    ]
                }
            }
        }
        Icon::Trend(direction) => vec![match direction {
            1 => fill(
                polygon(&[point(0.5, 0.2), point(0.9, 0.8), point(0.1, 0.8)]),
                GREEN,
                "trend",
            ),
            -1 => fill(
                polygon(&[point(0.1, 0.2), point(0.9, 0.2), point(0.5, 0.8)]),
                RED,
                "trend",
            ),
            _ => fill(
                polygon(&[
                    point(0.15, 0.42),
                    point(0.85, 0.42),
                    point(0.85, 0.58),
                    point(0.15, 0.58),
                ]),
                YELLOW,
                "trend",
            ),
        }],
    }
}

fn mark_node(
    id: &str,
    mark: Glyph,
    point: &dyn Fn(f64, f64) -> (f64, f64),
    size: f64,
    colour: &str,
) -> Node {
    let d = match mark {
        Glyph::Cross => format!(
            "{} {}",
            line(point(0.32, 0.32), point(0.68, 0.68)),
            line(point(0.68, 0.32), point(0.32, 0.68))
        ),
        Glyph::Exclamation => format!(
            "{} {}",
            line(point(0.5, 0.24), point(0.5, 0.58)),
            line(point(0.5, 0.72), point(0.5, 0.76))
        ),
        Glyph::Tick => format!(
            "M {} L {} L {}",
            pair(point(0.28, 0.52)),
            pair(point(0.44, 0.68)),
            pair(point(0.72, 0.34))
        ),
    };
    Node::Path {
        id: format!("{id}-mark"),
        d,
        fill_rule: "nonzero".into(),
        fill: Paint::None,
        stroke: Stroke {
            paint: Paint::solid(colour),
            width: (size * 0.12).max(0.8),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            miter_limit: 4.0,
            ..Stroke::default()
        },
        transform: IDENTITY,
        clip_id: None,
        meta: meta(id),
    }
}

fn path(id: &str, suffix: &str, d: String, fill: Paint, outline: Option<&str>) -> Node {
    Node::Path {
        id: format!("{id}-{suffix}"),
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke: outline.map_or_else(Stroke::default, |colour| Stroke {
            paint: Paint::solid(colour),
            width: 0.8,
            miter_limit: 4.0,
            ..Stroke::default()
        }),
        transform: IDENTITY,
        clip_id: None,
        meta: meta(id),
    }
}

fn meta(id: &str) -> SourceMeta {
    SourceMeta {
        kind: "conditional-icon".into(),
        source_id: id.into(),
        ..SourceMeta::default()
    }
}

fn polygon(points: &[(f64, f64)]) -> String {
    let mut d = String::new();
    for (index, corner) in points.iter().enumerate() {
        d.push_str(if index == 0 { "M " } else { " L " });
        d.push_str(&pair(*corner));
    }
    d.push_str(" Z");
    d
}

fn line(from: (f64, f64), to: (f64, f64)) -> String {
    format!("M {} L {}", pair(from), pair(to))
}

fn circle((cx, cy): (f64, f64), radius: f64) -> String {
    format!(
        "M {} {} A {r} {r} 0 1 1 {} {} A {r} {r} 0 1 1 {} {} Z",
        fmt(cx - radius),
        fmt(cy),
        fmt(cx + radius),
        fmt(cy),
        fmt(cx - radius),
        fmt(cy),
        r = fmt(radius)
    )
}

fn pair((x, y): (f64, f64)) -> String {
    format!("{} {}", fmt(x), fmt(y))
}

fn fmt(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        "0".into()
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_set_has_an_icon_for_each_band() {
        for set in [
            "3Arrows",
            "3ArrowsGray",
            "3Flags",
            "3TrafficLights1",
            "3TrafficLights2",
            "3Signs",
            "3Symbols",
            "3Symbols2",
            "3Stars",
            "3Triangles",
            "4Arrows",
            "4ArrowsGray",
            "4RedToBlack",
            "4Rating",
            "4TrafficLights",
            "5Arrows",
            "5ArrowsGray",
            "5Rating",
            "5Quarters",
            "5Boxes",
        ] {
            let count = icon_count(set).unwrap();
            for index in 0..count {
                assert!(
                    !icon_nodes(set, index, 0.0, 0.0, 12.0, "icon").is_empty(),
                    "{set} {index}"
                );
            }
            assert!(icon_nodes(set, count, 0.0, 0.0, 12.0, "icon").is_empty());
        }
        assert_eq!(icon_count("NoIcons"), None);
    }

    #[test]
    fn arrows_point_down_for_the_lowest_band_and_up_for_the_highest() {
        let tip = |index: usize| {
            let Node::Path { d, .. } = &icon_nodes("3Arrows", index, 0.0, 0.0, 10.0, "a")[0] else {
                unreachable!()
            };
            let mut numbers = d
                .split(|c: char| c.is_ascii_alphabetic())
                .flat_map(str::split_whitespace)
                .map(|value| value.parse::<f64>().unwrap());
            (numbers.next().unwrap(), numbers.next().unwrap())
        };
        assert!(tip(0).1 > 9.0, "down arrow tip {:?}", tip(0));
        assert!(tip(2).1 < 1.0, "up arrow tip {:?}", tip(2));
        assert!(tip(1).0 > 9.0, "sideways arrow tip {:?}", tip(1));
    }
}
