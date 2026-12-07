//! DrawingML line ends (`a:headEnd`, `a:tailEnd`): the arrowheads, dots and
//! diamonds at the ends of a line, drawn as their own small shapes at the
//! ends of the line's path.

use crate::ir::{Paint, Stroke};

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

/// The first and last segment of an absolute SVG path made of `M`, `L`, `H`,
/// `V`, `C`, `Q` and `A` commands: each end's point, and the point the line
/// leaves it towards. `None` for a closed path, which has no ends.
fn path_ends(d: &str) -> Option<((Point, Point), (Point, Point))> {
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
    // Each segment: where it starts, the point it leaves towards, the point
    // it arrives from, and where it ends.
    let mut segments = Vec::<(Point, Point, Point, Point)>::new();
    let take = |index: &mut usize| -> Option<f64> {
        let value = tokens.get(*index)?.parse::<f64>().ok()?;
        *index += 1;
        Some(value)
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
                    // A second subpath: only the first one's ends count.
                    break;
                }
                command = 'L';
                continue;
            }
            'L' => {
                current = (take(&mut index)?, take(&mut index)?);
                segments.push((start, current, start, current));
            }
            'H' => {
                current = (take(&mut index)?, current.1);
                segments.push((start, current, start, current));
            }
            'V' => {
                current = (current.0, take(&mut index)?);
                segments.push((start, current, start, current));
            }
            'C' => {
                let first = (take(&mut index)?, take(&mut index)?);
                let second = (take(&mut index)?, take(&mut index)?);
                current = (take(&mut index)?, take(&mut index)?);
                segments.push((start, first, second, current));
            }
            'Q' => {
                let control = (take(&mut index)?, take(&mut index)?);
                current = (take(&mut index)?, take(&mut index)?);
                segments.push((start, control, control, current));
            }
            'A' => {
                for _ in 0..5 {
                    take(&mut index)?;
                }
                current = (take(&mut index)?, take(&mut index)?);
                segments.push((start, current, start, current));
            }
            _ => return None,
        }
    }
    let distinct = |a: Point, b: Point| (a.0 - b.0).hypot(a.1 - b.1) > 1e-6;
    let segments = segments
        .into_iter()
        .filter(|(start, _, _, end)| distinct(*start, *end))
        .collect::<Vec<_>>();
    let first = segments.first()?;
    let last = segments.last()?;
    let leaves = if distinct(first.0, first.1) {
        first.1
    } else {
        first.3
    };
    let arrives = if distinct(last.3, last.2) {
        last.2
    } else {
        last.0
    };
    Some(((first.0, leaves), (last.3, arrives)))
}

/// One shape drawn for a line end: its path, fill and outline.
pub(crate) struct EndShape {
    pub d: String,
    pub fill: Paint,
    pub stroke: Stroke,
}

fn number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        "0".into()
    } else {
        rounded.to_string()
    }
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
    let width = stroke.width.max(0.25);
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
        let long = multiple(&end_kind.length) * width;
        let wide = multiple(&end_kind.width) * width;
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
                    at(long, wide / 2.0),
                    at(0.0, 0.0),
                    at(long, -wide / 2.0)
                ),
                fill: Paint::None,
                stroke: Stroke {
                    dash_array: Vec::new(),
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
