//! DrawingML line ends (`a:headEnd`, `a:tailEnd`): the arrowheads, dots and
//! diamonds at the ends of a line, drawn as their own small shapes at the
//! ends of the line's path.

use crate::ir::{LineCap, LineJoin, Paint, Stroke};

/// One end of a line, as `a:headEnd` or `a:tailEnd` gives it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineEnd {
    /// `triangle`, `stealth`, `diamond`, `oval` or `arrow`.
    pub kind: String,
    /// `sm`, `med` or `lg`, across the line.
    pub width: String,
    /// `sm`, `med` or `lg`, along the line.
    pub length: String,
}

impl LineEnd {
    /// The end an `a:headEnd` or `a:tailEnd` element describes; `None` for
    /// `type="none"` or no type.
    pub(crate) fn read(
        kind: Option<String>,
        width: Option<String>,
        length: Option<String>,
    ) -> Option<Self> {
        let kind = kind?;
        (kind != "none").then(|| Self {
            kind,
            width: width.unwrap_or_else(|| "med".into()),
            length: length.unwrap_or_else(|| "med".into()),
        })
    }
}

/// How many line widths an end is, by its size name: the multiples
/// PowerPoint and LibreOffice draw.
fn multiple(size: &str) -> f64 {
    match size {
        "sm" => 2.0,
        "lg" => 5.0,
        _ => 3.0,
    }
}

type Point = (f64, f64);

/// A piece of a path: where it starts, the point it leaves towards, the
/// point it arrives from, and where it ends.
#[derive(Clone, Copy)]
struct Segment {
    start: Point,
    leaves: Point,
    arrives: Point,
    end: Point,
    shape: SegmentShape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SegmentShape {
    Line,
    Curve,
    /// A part of an ellipse, which is not cut.
    Arc,
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The pieces of an absolute SVG path made of `M`, `L`, `H`, `V`, `C`, `Q`
/// and `A` commands that have a length, and whether they are all of it: only
/// the first subpath counts. `None` for a closed path, which has no ends.
fn segments(d: &str) -> Option<(Vec<Segment>, bool)> {
    let mut tokens = Vec::<String>::new();
    let mut number = String::new();
    for character in d.chars() {
        if character.is_ascii_alphabetic() && character != 'e' && character != 'E' {
            if !number.is_empty() {
                tokens.push(std::mem::take(&mut number));
            }
            tokens.push(character.to_string());
        } else if character.is_whitespace() || character == ',' {
            if !number.is_empty() {
                tokens.push(std::mem::take(&mut number));
            }
        } else if character == '-' && !number.is_empty() && !number.ends_with(['e', 'E']) {
            tokens.push(std::mem::take(&mut number));
            number.push(character);
        } else {
            number.push(character);
        }
    }
    if !number.is_empty() {
        tokens.push(number);
    }
    let mut index = 0;
    let mut command = 'M';
    let mut current = (0.0, 0.0);
    let mut segments = Vec::<Segment>::new();
    let mut whole = true;
    let take = |index: &mut usize| -> Option<f64> {
        let value = tokens.get(*index)?.parse::<f64>().ok()?;
        *index += 1;
        Some(value)
    };
    let straight = |start: Point, end: Point| Segment {
        start,
        leaves: end,
        arrives: start,
        end,
        shape: SegmentShape::Line,
    };
    let curve = |start: Point, leaves: Point, arrives: Point, end: Point| Segment {
        start,
        leaves,
        arrives,
        end,
        shape: SegmentShape::Curve,
    };
    let tokens_len = tokens.len();
    while index < tokens_len {
        if let Some(letter) = tokens[index]
            .chars()
            .next()
            .filter(char::is_ascii_alphabetic)
        {
            command = letter;
            index += 1;
            if command == 'Z' || command == 'z' {
                return None;
            }
            continue;
        }
        let start = current;
        match command {
            'M' => {
                current = (take(&mut index)?, take(&mut index)?);
                if !segments.is_empty() {
                    whole = false;
                    break;
                }
                command = 'L';
                continue;
            }
            'L' => {
                current = (take(&mut index)?, take(&mut index)?);
                segments.push(straight(start, current));
            }
            'H' => {
                current = (take(&mut index)?, current.1);
                segments.push(straight(start, current));
            }
            'V' => {
                current = (current.0, take(&mut index)?);
                segments.push(straight(start, current));
            }
            'C' => {
                let first = (take(&mut index)?, take(&mut index)?);
                let second = (take(&mut index)?, take(&mut index)?);
                current = (take(&mut index)?, take(&mut index)?);
                segments.push(curve(start, first, second, current));
            }
            'Q' => {
                let control = (take(&mut index)?, take(&mut index)?);
                current = (take(&mut index)?, take(&mut index)?);
                let towards = |from: Point| {
                    (
                        from.0 + (control.0 - from.0) * 2.0 / 3.0,
                        from.1 + (control.1 - from.1) * 2.0 / 3.0,
                    )
                };
                segments.push(curve(start, towards(start), towards(current), current));
            }
            'A' => {
                for _ in 0..5 {
                    take(&mut index)?;
                }
                current = (take(&mut index)?, take(&mut index)?);
                segments.push(Segment {
                    shape: SegmentShape::Arc,
                    ..straight(start, current)
                });
            }
            _ => return None,
        }
    }
    segments.retain(|segment| distance(segment.start, segment.end) > 1e-6);
    Some((segments, whole))
}

/// Both ends of a path, each with the point the line leaves it towards.
fn path_ends(d: &str) -> Option<((Point, Point), (Point, Point))> {
    let (segments, _) = segments(d)?;
    let (first, last) = (segments.first()?, segments.last()?);
    let leaves = if distance(first.start, first.leaves) > 1e-6 {
        first.leaves
    } else {
        first.end
    };
    let arrives = if distance(last.end, last.arrives) > 1e-6 {
        last.arrives
    } else {
        last.start
    };
    Some(((first.start, leaves), (last.end, arrives)))
}

impl LineEnd {
    /// How long and how wide it is on a line, and how far before the tip the
    /// line itself ends, so that it does not show beside the tip.
    fn sizes(&self, stroke: &Stroke) -> (f64, f64, f64) {
        // Office gives the ends of a thin line the size of those of one two
        // points wide.
        let width = stroke.width.max(2.0);
        let long = multiple(&self.length) * width;
        let wide = multiple(&self.width) * width;
        let back = match self.kind.as_str() {
            "oval" | "diamond" => 0.0,
            "stealth" => long * 0.6,
            "arrow" => {
                // The outer edges of its two strokes meet at the tip.
                let side = wide / 2.0 + ARROW_SPREAD;
                stroke.width / 2.0 * long.hypot(side) / side
            }
            _ => long - stroke.width / 2.0,
        };
        (long, wide, back)
    }
}

/// How much further apart than its size says the strokes of an open arrowhead
/// end, on each side.
const ARROW_SPREAD: f64 = 0.5;

/// The path of a line without what lies under its ends. `None` where that is
/// all of it, or where it cannot be cut.
pub(crate) fn without_ends(
    d: &str,
    stroke: &Stroke,
    head: Option<&LineEnd>,
    tail: Option<&LineEnd>,
) -> Option<String> {
    let back = |end: Option<&LineEnd>| end.map_or(0.0, |end| end.sizes(stroke).2);
    let (head, tail) = (back(head), back(tail));
    if head + tail <= 0.0 || matches!(stroke.paint, Paint::None) {
        return None;
    }
    let (segments, whole) = segments(d)?;
    if !whole {
        return None;
    }
    let turned = |segments: Vec<Segment>| {
        segments
            .into_iter()
            .rev()
            .map(|segment| Segment {
                start: segment.end,
                leaves: segment.arrives,
                arrives: segment.leaves,
                end: segment.start,
                shape: segment.shape,
            })
            .collect::<Vec<_>>()
    };
    let segments = turned(cut(turned(cut(segments, tail)?), head)?);
    let first = segments.first()?;
    let mut output = format!("M {} {}", number(first.start.0), number(first.start.1));
    for segment in &segments {
        let mut write = |letter: char, points: &[Point]| {
            output.push(' ');
            output.push(letter);
            for (x, y) in points {
                output.push_str(&format!(" {} {}", number(*x), number(*y)));
            }
        };
        match segment.shape {
            SegmentShape::Line => write('L', &[segment.end]),
            SegmentShape::Curve => write('C', &[segment.leaves, segment.arrives, segment.end]),
            SegmentShape::Arc => return None,
        }
    }
    Some(output)
}

/// Takes the last `back` points off some pieces.
fn cut(mut segments: Vec<Segment>, mut back: f64) -> Option<Vec<Segment>> {
    while back > 0.0 {
        let last = segments.pop()?;
        let length = distance(last.start, last.end);
        if length <= back {
            back -= length;
            continue;
        }
        let between =
            |a: Point, b: Point, share: f64| (a.0 + (b.0 - a.0) * share, a.1 + (b.1 - a.1) * share);
        match last.shape {
            SegmentShape::Line => {
                let end = between(last.start, last.end, 1.0 - back / length);
                segments.push(Segment {
                    leaves: end,
                    end,
                    ..last
                });
            }
            SegmentShape::Curve => {
                let split = |share: f64| {
                    let one = between(last.start, last.leaves, share);
                    let two = between(last.leaves, last.arrives, share);
                    let three = between(last.arrives, last.end, share);
                    let (four, five) = (between(one, two, share), between(two, three, share));
                    Segment {
                        leaves: one,
                        arrives: four,
                        end: between(four, five, share),
                        ..last
                    }
                };
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..30 {
                    let middle = f64::midpoint(low, high);
                    if distance(split(middle).end, last.end) > back {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                segments.push(split(low));
            }
            SegmentShape::Arc => return None,
        }
        break;
    }
    Some(segments)
}

/// One shape drawn for a line end: its path, fill and outline.
pub(crate) struct EndShape {
    pub d: String,
    pub fill: Paint,
    pub stroke: Stroke,
}

fn number(value: f64) -> String {
    crate::svg::number(value, 3)
}

/// The shapes that draw `head` at the start of path `d` and `tail` at its
/// end, in the line's own paint.
pub(crate) fn end_shapes(
    d: &str,
    stroke: &Stroke,
    head: Option<&LineEnd>,
    tail: Option<&LineEnd>,
) -> Vec<EndShape> {
    if matches!(stroke.paint, Paint::None) || (head.is_none() && tail.is_none()) {
        return Vec::new();
    }
    let Some((start, end)) = path_ends(d) else {
        return Vec::new();
    };
    let mut shapes = Vec::new();
    for (end_kind, (tip, from)) in [(head, start), (tail, end)] {
        let Some(end_kind) = end_kind else {
            continue;
        };
        let length = (tip.0 - from.0).hypot(tip.1 - from.1);
        if length <= 1e-9 {
            continue;
        }
        // Along the line towards the tip, and across it.
        let along = ((tip.0 - from.0) / length, (tip.1 - from.1) / length);
        let across = (-along.1, along.0);
        let (long, wide, inset) = end_kind.sizes(stroke);
        let at = |back: f64, side: f64| {
            format!(
                "{} {}",
                number(tip.0 - along.0 * back + across.0 * side),
                number(tip.1 - along.1 * back + across.1 * side)
            )
        };
        let filled = |d: String| EndShape {
            d,
            fill: stroke.paint.clone(),
            stroke: Stroke::default(),
        };
        match end_kind.kind.as_str() {
            "arrow" => shapes.push(EndShape {
                d: format!(
                    "M {} L {} L {}",
                    at(inset + long, wide / 2.0 + ARROW_SPREAD),
                    at(inset, 0.0),
                    at(inset + long, -wide / 2.0 - ARROW_SPREAD)
                ),
                fill: Paint::None,
                stroke: Stroke {
                    dash_array: Vec::new(),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Miter,
                    ..stroke.clone()
                },
            }),
            "stealth" => shapes.push(filled(format!(
                "M {} L {} L {} L {} Z",
                at(0.0, 0.0),
                at(long, wide / 2.0),
                at(long * 0.6, 0.0),
                at(long, -wide / 2.0)
            ))),
            "diamond" => shapes.push(filled(format!(
                "M {} L {} L {} L {} Z",
                at(-long / 2.0, 0.0),
                at(0.0, wide / 2.0),
                at(long / 2.0, 0.0),
                at(0.0, -wide / 2.0)
            ))),
            "oval" => {
                let (rx, ry) = (long / 2.0, wide / 2.0);
                shapes.push(filled(format!(
                    "M {} A {} {} {} 1 0 {} A {} {} {} 1 0 {} Z",
                    at(rx, 0.0),
                    number(rx),
                    number(ry),
                    number(along.1.atan2(along.0).to_degrees()),
                    at(-rx, 0.0),
                    number(rx),
                    number(ry),
                    number(along.1.atan2(along.0).to_degrees()),
                    at(rx, 0.0),
                )));
            }
            _ => shapes.push(filled(format!(
                "M {} L {} L {} Z",
                at(0.0, 0.0),
                at(long, wide / 2.0),
                at(long, -wide / 2.0)
            ))),
        }
    }
    shapes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_where_a_path_starts_and_ends_and_which_way() {
        let ends = path_ends("M 0 0 L 10 0 V 20").unwrap();
        assert_eq!(
            ends,
            (((0.0, 0.0), (10.0, 0.0)), ((10.0, 20.0), (10.0, 0.0)))
        );
        let curve = path_ends("M 0 0 C 0 10 10 20 20 20").unwrap();
        assert_eq!(
            curve,
            (((0.0, 0.0), (0.0, 10.0)), ((20.0, 20.0), (10.0, 20.0)))
        );
        assert!(path_ends("M 0 0 L 10 0 L 10 10 Z").is_none());
        assert_eq!(path_ends("M1-2L3-4").unwrap().1.0, (3.0, -4.0));
    }

    #[test]
    fn a_line_ends_under_its_ends() {
        let stroke = Stroke {
            paint: Paint::solid("#123456"),
            width: 2.0,
            ..Stroke::default()
        };
        let end = |kind: &str| LineEnd::read(Some(kind.into()), None, None);
        let (triangle, stealth) = (end("triangle"), end("stealth"));
        let without = |d: &str| without_ends(d, &stroke, stealth.as_ref(), triangle.as_ref());
        // Where a triangle of 6 points is as wide as the line, and at the
        // notch of a stealth arrow.
        assert_eq!(
            without("M 0 0 L 50 0 L 100 0").unwrap(),
            "M 3.6 0 L 50 0 L 95 0"
        );
        // A piece shorter than the end goes.
        assert_eq!(without("M 0 0 L 98 0 H 100").unwrap(), "M 3.6 0 L 95 0");
        let curve = without("M 0 0 C 0 50 50 100 100 100").unwrap();
        let (segments, _) = segments(&curve).unwrap();
        assert!((distance(segments[0].end, (100.0, 100.0)) - 5.0).abs() < 0.01);
        assert!((distance(segments[0].start, (0.0, 0.0)) - 3.6).abs() < 0.01);
        // Nothing to cut, nothing left, or not known how.
        assert!(without_ends("M 0 0 L 9 0", &stroke, end("oval").as_ref(), None).is_none());
        assert!(without("M 0 0 L 5 0").is_none());
        assert!(without("M 0 0 A 50 50 0 0 0 100 0").is_none());
    }

    #[test]
    fn draws_a_triangle_at_the_tail_in_the_line_paint() {
        let stroke = Stroke {
            paint: Paint::solid("#123456"),
            width: 2.0,
            ..Stroke::default()
        };
        let tail = LineEnd::read(Some("triangle".into()), None, Some("lg".into()));
        let shapes = end_shapes("M 0 0 L 100 0", &stroke, None, tail.as_ref());
        assert_eq!(shapes.len(), 1);
        // 5 line widths long and 3 wide, with its tip at the end.
        assert_eq!(shapes[0].d, "M 100 0 L 90 3 L 90 -3 Z");
        assert_eq!(shapes[0].fill, Paint::solid("#123456"));
        assert!(LineEnd::read(Some("none".into()), None, None).is_none());
    }
}
