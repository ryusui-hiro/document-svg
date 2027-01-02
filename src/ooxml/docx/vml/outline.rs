//! The outline of a VML shape: the formulas and the path of its type, worked
//! out for its own adjustments.

use std::fmt::Write as _;

use crate::ooxml::element::Element;

/// A degree of an angle in VML.
const DEGREE: f64 = 65_536.0;
/// The longest outline that is written.
const LONGEST: usize = 1 << 20;
/// The most formulas that a shape type may have. Word allows 128.
const MAX_FORMULAS: usize = 1_024;

/// What the values of a path hang on.
pub(super) struct Values {
    formulas: Vec<f64>,
    adjustments: Vec<f64>,
}

impl Values {
    /// Works out the formulas of `kind`, or those of the shape itself. What
    /// the shape does not adjust is as in its type.
    pub(super) fn of(shape: &Element, kind: Option<&Element>, size: (f64, f64)) -> Self {
        let list = |element: Option<&Element>| {
            element
                .and_then(|element| element.attribute("adj"))
                .map(|adjustments| {
                    adjustments
                        .split(',')
                        .map(|value| value.trim().parse::<f64>().ok())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let (own, usual) = (list(Some(shape)), list(kind));
        let adjustments = (0..own.len().max(usual.len()).min(64))
            .map(|index| {
                let of = |list: &[Option<f64>]| list.get(index).copied().flatten();
                of(&own).or_else(|| of(&usual)).unwrap_or(0.0)
            })
            .collect();
        let mut values = Self {
            formulas: Vec::new(),
            adjustments,
        };
        let formulas = shape
            .child("formulas")
            .or_else(|| kind.and_then(|kind| kind.child("formulas")));
        for formula in formulas
            .iter()
            .flat_map(|formulas| &formulas.children)
            .take(MAX_FORMULAS)
        {
            let value = values
                .work_out(formula.attribute("eqn").unwrap_or_default(), size)
                .filter(|value| value.is_finite())
                .unwrap_or(0.0);
            values.formulas.push(value);
        }
        values
    }

    fn work_out(&self, formula: &str, size: (f64, f64)) -> Option<f64> {
        let mut words = formula.split_whitespace();
        let name = words.next()?;
        let mut next = || {
            words
                .next()
                .and_then(|word| match word {
                    "width" => Some(size.0),
                    "height" => Some(size.1),
                    word => self.value(word),
                })
                .unwrap_or(0.0)
        };
        let (a, b, c) = (next(), next(), next());
        let angle = |value: f64| (value / DEGREE).to_radians();
        Some(match name {
            "val" => a,
            "sum" => a + b - c,
            "prod" | "product" if c == 0.0 => 0.0,
            "prod" | "product" => a * b / c,
            "mid" => (a + b) / 2.0,
            "abs" => a.abs(),
            "min" => a.min(b),
            "max" => a.max(b),
            "if" => {
                if a > 0.0 {
                    b
                } else {
                    c
                }
            }
            "mod" => (a * a + b * b + c * c).sqrt(),
            "atan2" => b.atan2(a).to_degrees() * DEGREE,
            "sin" => a * angle(b).sin(),
            "cos" => a * angle(b).cos(),
            "tan" => a * angle(b).tan(),
            "cosatan2" => a * c.atan2(b).cos(),
            "sinatan2" => a * c.atan2(b).sin(),
            "sqrt" => a.max(0.0).sqrt(),
            "sumangle" => a + (b - c) * DEGREE,
            "ellipse" if b != 0.0 => c * (1.0 - (a / b).powi(2)).max(0.0).sqrt(),
            _ => return None,
        })
    }

    /// A number, or a reference to a formula or an adjustment.
    fn value(&self, word: &str) -> Option<f64> {
        let listed = |list: &[f64], index: &str| {
            index
                .parse::<usize>()
                .ok()
                .and_then(|index| list.get(index).copied())
        };
        if let Some(index) = word.strip_prefix('@') {
            return listed(&self.formulas, index);
        }
        if let Some(index) = word.strip_prefix('#') {
            return listed(&self.adjustments, index);
        }
        word.parse::<f64>().ok().filter(|value| value.is_finite())
    }

    /// The numbers after a command: with commas between them, where nothing
    /// stands for 0, or right behind one another, as in `@4@5`.
    fn list(&self, arguments: &str) -> Vec<f64> {
        let mut list = Vec::new();
        let arguments = arguments.trim();
        if arguments.is_empty() {
            return list;
        }
        for part in arguments.split(',') {
            let mut word = String::new();
            let mut any = false;
            for character in part.chars().chain([' ']) {
                let ends = character.is_whitespace() || matches!(character, '@' | '#' | '-' | '+');
                if ends && !word.is_empty() {
                    list.push(self.value(&word).unwrap_or(0.0));
                    any = true;
                    word.clear();
                }
                if !character.is_whitespace() {
                    word.push(character);
                }
            }
            if !any {
                list.push(0.0);
            }
        }
        list
    }
}

/// A part of a path, up to its `e`.
#[derive(Default)]
struct Part {
    steps: String,
    unfilled: bool,
    unstroked: bool,
    drawn: bool,
}

struct Pen {
    origin: (f64, f64),
    at: (f64, f64),
    part: Part,
}

impl Pen {
    fn point(&self, (x, y): (f64, f64)) -> String {
        format!(
            r#"<a:pt x="{:.0}" y="{:.0}"/>"#,
            x - self.origin.0,
            y - self.origin.1
        )
    }

    fn go(&mut self, to: (f64, f64)) {
        let point = self.point(to);
        let _ = write!(self.part.steps, "<a:moveTo>{point}</a:moveTo>");
        self.at = to;
    }

    fn line(&mut self, to: (f64, f64)) {
        let point = self.point(to);
        let _ = write!(self.part.steps, "<a:lnTo>{point}</a:lnTo>");
        self.at = to;
        self.part.drawn = true;
    }

    fn curve(&mut self, first: (f64, f64), second: (f64, f64), to: (f64, f64)) {
        let points = [first, second, to].map(|point| self.point(point)).concat();
        let _ = write!(self.part.steps, "<a:cubicBezTo>{points}</a:cubicBezTo>");
        self.at = to;
        self.part.drawn = true;
    }

    /// A part of the ellipse around `centre`. The angles are in radians,
    /// clockwise from the right as the page shows them.
    fn arc(
        &mut self,
        (x, y): (f64, f64),
        (across, down): (f64, f64),
        (from, sweep): (f64, f64),
        joined: bool,
    ) {
        let place = |angle: f64| (x + across * angle.cos(), y + down * angle.sin());
        let start = place(from);
        if joined && !self.part.steps.is_empty() {
            self.line(start);
        } else {
            self.go(start);
        }
        let sweep = sweep.clamp(-std::f64::consts::TAU, std::f64::consts::TAU);
        let count = (sweep.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
            .ceil()
            .max(1.0);
        let step = sweep / count;
        let reach = 4.0 / 3.0 * (step / 4.0).tan();
        let mut angle = from;
        while (angle - from - sweep).abs() > step.abs() / 2.0 {
            let next = angle + step;
            let (one, two) = (place(angle), place(next));
            self.curve(
                (
                    one.0 - reach * across * angle.sin(),
                    one.1 + reach * down * angle.cos(),
                ),
                (
                    two.0 + reach * across * next.sin(),
                    two.1 - reach * down * next.cos(),
                ),
                two,
            );
            angle = next;
        }
    }

    /// `wa`, `wr`, `at` and `ar`: a part of the ellipse in a box, from where
    /// it is seen towards one point to where it is seen towards another.
    fn arc_between(&mut self, given: &[f64], clockwise: bool, joined: bool) {
        let centre = (
            f64::midpoint(given[0], given[2]),
            f64::midpoint(given[1], given[3]),
        );
        let radii = (
            (given[2] - given[0]).abs() / 2.0,
            (given[3] - given[1]).abs() / 2.0,
        );
        let angle = |x: f64, y: f64| {
            ((y - centre.1) / radii.1.max(1e-6)).atan2((x - centre.0) / radii.0.max(1e-6))
        };
        let (from, to) = (angle(given[4], given[5]), angle(given[6], given[7]));
        let full = std::f64::consts::TAU;
        let sweep = (if clockwise { to - from } else { from - to }).rem_euclid(full);
        let sweep = if sweep < 1e-9 { full } else { sweep };
        let sweep = if clockwise { sweep } else { -sweep };
        self.arc(centre, radii, (from, sweep), joined);
    }
}

/// Puts a path into DrawingML. `None` where nothing is drawn, or where a
/// command is not known.
pub(super) fn geometry(
    path: &str,
    values: &Values,
    origin: (f64, f64),
    size: (f64, f64),
) -> Option<String> {
    let mut pen = Pen {
        origin,
        at: (0.0, 0.0),
        part: Part::default(),
    };
    let mut parts = Vec::new();
    let mut rest = path;
    let mut length = 0usize;
    while !rest.is_empty() {
        let letters = rest
            .find(|character: char| !character.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let (commands, after) = rest.split_at(letters);
        let end = after
            .find(|character: char| character.is_ascii_alphabetic())
            .unwrap_or(after.len());
        let (arguments, next) = after.split_at(end);
        rest = next;
        let command = flags(commands, &mut pen, &mut parts);
        draw(command, &values.list(arguments), &mut pen)?;
        length += arguments.len() + commands.len();
        if pen.part.steps.len() > LONGEST || length > LONGEST {
            return None;
        }
    }
    parts.push(pen.part);
    let (width, height) = (size.0.max(1.0), size.1.max(1.0));
    let mut output = String::new();
    for part in parts.iter().filter(|part| part.drawn) {
        let fill = if part.unfilled { r#" fill="none""# } else { "" };
        let stroke = if part.unstroked { r#" stroke="0""# } else { "" };
        let _ = write!(
            output,
            r#"<a:path w="{width:.0}" h="{height:.0}"{fill}{stroke}>{}</a:path>"#,
            part.steps
        );
    }
    (!output.is_empty()).then_some(output)
}

/// Does the commands that take no numbers, and may run into the next one:
/// `xe`, `xem`, `nfe`. Returns what is left.
fn flags<'c>(mut commands: &'c str, pen: &mut Pen, parts: &mut Vec<Part>) -> &'c str {
    loop {
        if let Some(after) = commands.strip_prefix('x') {
            if pen.part.drawn {
                pen.part.steps.push_str("<a:close/>");
            }
            commands = after;
        } else if let Some(after) = commands.strip_prefix('e') {
            parts.push(std::mem::take(&mut pen.part));
            commands = after;
        } else if let Some(after) = commands.strip_prefix("nf") {
            pen.part.unfilled = true;
            commands = after;
        } else if let Some(after) = commands.strip_prefix("ns") {
            pen.part.unstroked = true;
            commands = after;
        } else if commands.len() > 1
            && commands.starts_with('h')
            && matches!(commands.as_bytes()[1], b'a'..=b'i')
        {
            commands = &commands[2..];
        } else {
            return commands;
        }
    }
}

fn draw(command: &str, numbers: &[f64], pen: &mut Pen) -> Option<()> {
    let pairs = || {
        numbers
            .chunks(2)
            .map(|pair| (pair[0], pair.get(1).copied().unwrap_or(0.0)))
    };
    let past = |at: (f64, f64), (x, y): (f64, f64)| (at.0 + x, at.1 + y);
    match command {
        "" => {}
        "m" => pen.go(pairs().next().unwrap_or((0.0, 0.0))),
        "t" => pen.go(past(pen.at, pairs().next().unwrap_or((0.0, 0.0)))),
        "l" => pairs().for_each(|to| pen.line(to)),
        "r" => pairs().for_each(|to| pen.line(past(pen.at, to))),
        "c" | "v" => {
            let points = pairs().collect::<Vec<_>>();
            for curve in points.chunks_exact(3) {
                let start = if command == "v" { pen.at } else { (0.0, 0.0) };
                pen.curve(
                    past(start, curve[0]),
                    past(start, curve[1]),
                    past(start, curve[2]),
                );
            }
        }
        "qb" => {
            let points = pairs().collect::<Vec<_>>();
            for (index, &bend) in points.iter().enumerate().take(points.len() - 1) {
                let next = points[index + 1];
                let to = if index + 2 == points.len() {
                    next
                } else {
                    (f64::midpoint(bend.0, next.0), f64::midpoint(bend.1, next.1))
                };
                let towards = |end: (f64, f64)| {
                    (
                        end.0 + (bend.0 - end.0) * 2.0 / 3.0,
                        end.1 + (bend.1 - end.1) * 2.0 / 3.0,
                    )
                };
                pen.curve(towards(pen.at), towards(to), to);
            }
        }
        "qx" | "qy" => {
            const ROUND: f64 = 0.552_284_75;
            let mut sideways = command == "qx";
            for end in pairs() {
                let at = pen.at;
                let (dx, dy) = (end.0 - at.0, end.1 - at.1);
                let (first, second) = if sideways {
                    ((at.0 + dx * ROUND, at.1), (end.0, end.1 - dy * ROUND))
                } else {
                    ((at.0, at.1 + dy * ROUND), (end.0 - dx * ROUND, end.1))
                };
                pen.curve(first, second, end);
                sideways = !sideways;
            }
        }
        "wa" | "wr" | "at" | "ar" => {
            for arc in numbers.chunks_exact(8) {
                pen.arc_between(arc, command.starts_with('w'), !command.ends_with('r'));
            }
        }
        "ae" | "al" => {
            for arc in numbers.chunks_exact(6) {
                let angle = |value: f64| -(value / DEGREE).to_radians();
                pen.arc(
                    (arc[0], arc[1]),
                    (arc[2], arc[3]),
                    (angle(arc[4]), angle(arc[5])),
                    command == "ae",
                );
            }
        }
        _ => return None,
    }
    Some(())
}

/// How much of a shape's width and height lies left of its text, above,
/// right and below, as its type says.
pub(super) fn text_margins(shape: &Element, kind: &Element, size: (f64, f64)) -> Option<[f64; 4]> {
    let given = kind.child("path")?.attribute("textboxrect")?;
    let sides = Values::of(shape, Some(kind), size).list(given.split(';').next()?);
    let &[left, top, right, bottom] = sides.as_slice() else {
        return None;
    };
    let (width, height) = (size.0.max(1.0), size.1.max(1.0));
    let margins = [
        left / width,
        top / height,
        1.0 - right / width,
        1.0 - bottom / height,
    ];
    margins
        .iter()
        .all(|margin| (0.0..1.0).contains(margin))
        .then_some(margins)
}
