//! Places the parts of an equation as Word does.
//!
//! The distances are shares of the size of the text. They are those of the
//! font Cambria Math, which Word sets equations in, as measured in PDF files
//! that Word wrote.

use super::math::{FractionBar, Kind, Letters, List, Part, Script};
use super::run::Run;
use crate::ir::TextAnchor;
use crate::ooxml::font_metrics::FontMetrics;

/// How far above the baseline the middle of a sign such as + is.
const AXIS: f64 = 0.2856;
/// How thick the line of a fraction or a root is.
const RULE: f64 = 0.065;
/// The space on both sides of a sign such as +.
const AROUND_OPERATORS: f64 = 4.0 / 18.0;
/// The space on both sides of a sign such as =.
const AROUND_RELATIONS: f64 = 5.0 / 18.0;
/// The space after a comma, a large operator or the name of a function.
const THIN: f64 = 3.0 / 18.0;
/// How far an italic letter leans over what follows it.
const LEAN: f64 = 0.03;
/// The line of text in this font, above and below the baseline.
const LINE: f64 = 1.1724;
const LINE_ASCENT: f64 = 0.9502;
/// The room over the letters of subscripts, superscripts and matrices.
const ROOM: f64 = 0.187;

/// Upright letters and signs.
const UPRIGHT: &str = "Cambria Math, Cambria, 'STIX Two Math', 'Noto Sans Math', serif";
/// Italic and bold letters: the font for equations has no such faces of its
/// own, but draws the letters as Cambria does.
const LETTERS: &str = "Cambria, 'STIX Two Text', 'Times New Roman', serif";

/// A laid out equation, or a piece of one that no line may end in. Its origin
/// is at its left edge, on the baseline; `y` grows downwards.
#[derive(Clone, Debug, Default)]
pub(super) struct Equation {
    pub(super) width: f64,
    pub(super) ascent: f64,
    pub(super) descent: f64,
    /// How far up the line above must leave room, which is more than what is
    /// drawn.
    room: f64,
    /// The size of the largest text or sign on the baseline.
    line: f64,
    pub(super) inks: Vec<Ink>,
    /// The equation in one line of text.
    pub(super) reading: String,
    /// How far the last letter leans over what follows.
    lean: f64,
    /// Nothing but letters on the line.
    simple: bool,
    /// A fraction or something in tall brackets, which keeps a little away
    /// from its neighbours.
    apart: bool,
}

#[derive(Clone, Debug)]
pub(super) enum Ink {
    Text {
        y: f64,
        /// How many times its usual height a bracket is, around its middle.
        stretch: f64,
        /// The runs, and where each of their characters starts.
        runs: Vec<(Run, Vec<f64>)>,
    },
    /// A letter with its accent, or a sign that is centred on `x`.
    Sign {
        x: f64,
        y: f64,
        centred: bool,
        run: Run,
    },
    /// A filled shape.
    Shape { points: Vec<Step>, run: Run },
}

/// A step of an outline.
#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Move(f64, f64),
    Line(f64, f64),
    Curve([f64; 6]),
}

impl Step {
    fn shift(&mut self, dx: f64, dy: f64) {
        match self {
            Self::Move(x, y) | Self::Line(x, y) => {
                *x += dx;
                *y += dy;
            }
            Self::Curve(points) => {
                for pair in points.chunks_exact_mut(2) {
                    pair[0] += dx;
                    pair[1] += dy;
                }
            }
        }
    }
}

/// How large a part is set.
#[derive(Clone, Copy)]
struct Level {
    /// The equation has a line to itself.
    display: bool,
    /// Inside a fraction of such an equation.
    inner: bool,
    /// How deep in subscripts and superscripts, or in the fractions of an
    /// equation within a line.
    depth: u8,
    /// The size of the text that the equation starts with.
    base: f64,
    /// Under a line, where superscripts are raised less.
    cramped: bool,
}

impl Level {
    fn size(self, size: f64) -> f64 {
        let share = match self.depth {
            0 => return size,
            1 => 0.73,
            _ => 0.6,
        };
        ((size * share + 1e-6) * 2.0).floor().max(1.0) / 2.0
    }

    fn script(self) -> Self {
        Self {
            depth: (self.depth + 1).min(2),
            ..self
        }
    }

    /// Inside a fraction.
    fn fraction(self) -> Self {
        if self.display && self.depth == 0 {
            Self {
                inner: true,
                ..self
            }
        } else {
            self.script()
        }
    }

    fn cramped(self) -> Self {
        Self {
            cramped: true,
            ..self
        }
    }

    /// How far a superscript is raised, in ems.
    fn raise(self) -> f64 {
        if self.cramped { 0.29 } else { 0.367 }
    }

    /// Whether fractions and large operators have their full height.
    fn is_tall(self) -> bool {
        self.display && !self.inner && self.depth == 0
    }
}

/// What a sign is to its neighbours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Ordinary,
    Operator,
    Relation,
    Opening,
    Closing,
    Comma,
    Space,
    /// The name of a function or a large operator with what follows it.
    Named,
    /// What is [`Equation::apart`].
    Apart,
}

fn class_of(character: char) -> Class {
    match character {
        '+' | '−' | '-' | '±' | '∓' | '×' | '÷' | '∗' | '*' | '∘' | '∙' | '⋅' | '·' | '∩' | '∪'
        | '∧' | '∨' | '⊕' | '⊖' | '⊗' | '⊘' | '⊙' | '⊎' | '⊓' | '⊔' | '∖' | '⋆' | '†' | '‡'
        | '⋄' => Class::Operator,
        '='
        | '<'
        | '>'
        | '≠'
        | '∝'
        | '∶'
        | '≃'..='≯'
        | '≰'..='⊊'
        | '⊏'..='⊒'
        | '⊢'
        | '⊣'
        | '⊥'
        | '⊨'
        | '⊲'..='⊵'
        | '⋞'..='⋭'
        | '⩽'
        | '⩾'
        | '∈'..='∍'
        | '∣'..='∦'
        | '←'..='⇿'
        | '⟵'..='⟿'
        | '∼'
        | '∽'
        | '≁' => Class::Relation,
        '(' | '[' | '{' | '⟨' | '⌊' | '⌈' => Class::Opening,
        ')' | ']' | '}' | '⟩' | '⌋' | '⌉' | '!' => Class::Closing,
        ',' | ';' => Class::Comma,
        _ if character.is_whitespace() => Class::Space,
        _ => Class::Ordinary,
    }
}

/// The room between two neighbours that are no operators.
fn room_between(before: Option<Class>, after: Class) -> f64 {
    match (before, after) {
        (Some(Class::Apart | Class::Named), Class::Ordinary | Class::Opening)
        | (Some(Class::Ordinary | Class::Closing | Class::Apart), Class::Apart | Class::Named) => {
            THIN
        }
        (Some(Class::Apart | Class::Named), Class::Space)
        | (Some(Class::Space), Class::Apart | Class::Named) => THIN / 2.0,
        _ => 0.0,
    }
}

/// Lays out the parts of an equation. It comes back in pieces that a line may
/// end between; `None` is a line break. `signs` tells the usual size.
pub(super) fn lay_out(list: &List, signs: &Run, alone: bool) -> Vec<Option<Equation>> {
    let level = Level {
        display: alone,
        inner: false,
        depth: 0,
        base: signs.font_size,
        cramped: false,
    };
    let mut row = Row::new(level, true);
    row.parts(list);
    row.finish()
}

/// Lays out the parts of an argument. Word shows an empty one as a box on the
/// screen, whose room is there on paper too.
fn lay_out_list(list: &List, level: Level) -> Equation {
    lay_out_cell(list, level, None)
}

fn lay_out_cell(list: &List, level: Level, before: Option<Class>) -> Equation {
    if list.is_empty() {
        let size = level.size(level.base);
        return Equation {
            width: 0.918 * size,
            ascent: 0.66 * size,
            descent: 0.2 * size,
            room: LINE_ASCENT * size,
            simple: true,
            ..Equation::default()
        };
    }
    let mut row = Row::new(level, false);
    row.before = before;
    row.parts(list);
    row.finish()
        .into_iter()
        .flatten()
        .next()
        .unwrap_or_default()
}

/// Parts being put next to one another.
struct Row {
    level: Level,
    /// The pieces that are done, where lines may end.
    done: Option<Vec<Option<Equation>>>,
    open: Equation,
    before: Option<Class>,
    /// Whether the last sign that is no space has something to follow it.
    asks_for_more: bool,
}

impl Row {
    fn new(level: Level, breaks: bool) -> Self {
        Self {
            level,
            done: breaks.then(Vec::new),
            open: Equation {
                simple: true,
                ..Equation::default()
            },
            before: None,
            asks_for_more: false,
        }
    }

    fn finish(mut self) -> Vec<Option<Equation>> {
        if self.done.is_some() {
            self.open.width += std::mem::take(&mut self.open.lean);
        }
        let mut pieces = self.done.take().unwrap_or_default();
        if pieces.is_empty() || !self.open.is_empty() {
            pieces.push(Some(self.open));
        }
        pieces
    }

    fn end_piece(&mut self) {
        if let Some(done) = &mut self.done
            && !self.open.is_empty()
        {
            let next = Equation {
                simple: true,
                ..Equation::default()
            };
            done.push(Some(std::mem::replace(&mut self.open, next)));
        }
    }

    fn space(&self, share: f64) -> f64 {
        if self.level.depth == 0 {
            self.level.base * share
        } else {
            0.0
        }
    }

    fn parts(&mut self, list: &List) {
        for (index, part) in list.iter().enumerate() {
            let has_more = index + 1 < list.len();
            match &part.kind {
                Kind::Text { text, letters } => self.text(text, *letters, &part.look, has_more),
                Kind::Words(runs) => self.words(runs),
                Kind::Break => {
                    self.end_piece();
                    if let Some(done) = &mut self.done {
                        done.push(None);
                    }
                    self.before = None;
                }
                Kind::Plain { shown: true, base } => self.parts(base),
                _ => {
                    let named = matches!(part.kind, Kind::Function { .. } | Kind::Nary { .. });
                    let mut block = self.level.part(part);
                    block.line = block.line.max(self.level.size(self.level.base));
                    // An arrow with text stands apart as an arrow alone does.
                    let relation = matches!(
                        part.kind,
                        Kind::Stretched { sign, .. } if class_of(sign) == Class::Relation
                    );
                    let class = match (named, block.apart) {
                        _ if relation => Class::Relation,
                        (true, _) => Class::Named,
                        (_, true) => Class::Apart,
                        _ => Class::Ordinary,
                    };
                    let around = self.space(AROUND_RELATIONS);
                    let space = match self.before {
                        None | Some(Class::Relation | Class::Space) if relation => 0.0,
                        _ if relation => around,
                        before => self.space(room_between(before, class)),
                    };
                    self.add_space(space);
                    self.put(block, class);
                    let space_follows = list.get(index + 1).is_some_and(|next| {
                        matches!(&next.kind, Kind::Text { text, .. }
                            if text.starts_with(char::is_whitespace))
                    });
                    if relation && has_more && !space_follows {
                        self.add_space(around);
                    }
                    self.open.simple = false;
                }
            }
        }
    }

    fn add_space(&mut self, space: f64) {
        self.open.width += space;
    }

    /// Puts a part behind the ones before it.
    fn put(&mut self, block: Equation, class: Class) {
        self.open.width += std::mem::take(&mut self.open.lean);
        let lean = block.lean;
        self.open.append(block);
        self.open.lean = lean;
        self.before = Some(class);
        self.asks_for_more = false;
    }

    fn text(&mut self, text: &str, letters: Letters, look: &Run, has_more: bool) {
        let size = self.level.size(look.font_size);
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            // Word shows a hyphen as a minus sign.
            let character = match character {
                '-' => '−',
                '*' => '∗',
                other => other,
            };
            let mut class = class_of(character);
            let goes_on = has_more || characters.peek().is_some();
            if class == Class::Operator
                && (!goes_on
                    || !matches!(
                        self.before,
                        Some(
                            Class::Ordinary
                                | Class::Closing
                                | Class::Named
                                | Class::Apart
                                | Class::Space
                        )
                    )
                    || (self.before == Some(Class::Space) && self.asks_for_more))
            {
                // A sign of its own, as in −1.
                class = Class::Ordinary;
            }
            let around = match class {
                Class::Operator => self.space(AROUND_OPERATORS),
                Class::Relation if self.before.is_some() || goes_on => self.space(AROUND_RELATIONS),
                _ => 0.0,
            };
            if matches!(class, Class::Operator | Class::Relation) {
                self.open.width += std::mem::take(&mut self.open.lean);
                if self.before.is_some() && self.before != Some(Class::Relation) {
                    self.add_space(around);
                    // An equation with a line to itself goes on in the next one
                    // with the sign; one in the text, with what follows it.
                    if self.level.display {
                        self.end_piece();
                    }
                }
            } else {
                let space = self.space(room_between(self.before, class));
                self.add_space(space);
            }
            let (glyph, width, lean) = glyph(character, letters, look, size, self.level.depth);
            if lean == 0.0 {
                self.open.width += self.open.lean;
            }
            self.open.lean = 0.0;
            let (ascent, descent) = reach(character, glyph.italic);
            self.open.append(Equation {
                width,
                ascent: ascent * size,
                descent: descent * size,
                line: size,
                room: if ascent > 0.0 {
                    (ascent + ROOM) * size
                } else {
                    0.0
                },
                lean: 0.0,
                simple: true,
                apart: false,
                reading: character.to_string(),
                inks: if character.is_whitespace() {
                    Vec::new()
                } else {
                    vec![Ink::Text {
                        y: 0.0,
                        stretch: 1.0,
                        runs: vec![(glyph, vec![0.0])],
                    }]
                },
            });
            self.open.lean = lean * size;
            match class {
                Class::Operator => self.add_space(around),
                Class::Relation if goes_on => self.add_space(around),
                Class::Comma if goes_on => {
                    let space = self.space(THIN);
                    self.add_space(space);
                }
                _ => {}
            }
            if matches!(class, Class::Operator | Class::Relation) && !self.level.display {
                self.end_piece();
            }
            if class != Class::Space {
                self.asks_for_more =
                    matches!(class, Class::Operator | Class::Relation | Class::Opening);
            }
            self.before = Some(class);
        }
    }

    /// Text as in a sentence, whose lines may end at its spaces.
    fn words(&mut self, runs: &[Run]) {
        for run in runs {
            for piece in run.text.split_inclusive(' ') {
                let mut run = run.with_text(piece);
                run.font_size = self.level.size(run.font_size);
                run.bold = false;
                let measure = run.measure();
                let mut x = 0.0;
                let mut places = Vec::new();
                let (mut ascent, mut descent) = (0.0f64, 0.0f64);
                for character in piece.chars() {
                    places.push(x);
                    x += measure.advance(character);
                    let reach = reach(character, run.italic);
                    ascent = ascent.max(reach.0 * run.font_size);
                    descent = descent.max(reach.1 * run.font_size);
                }
                let ends = piece.ends_with(' ');
                let block = Equation {
                    width: x,
                    ascent,
                    descent,
                    room: ascent + ROOM * run.font_size,
                    line: run.font_size,
                    reading: piece.to_owned(),
                    simple: true,
                    apart: false,
                    lean: 0.0,
                    inks: vec![Ink::Text {
                        y: 0.0,
                        stretch: 1.0,
                        runs: vec![(run, places)],
                    }],
                };
                self.put(block, Class::Ordinary);
                if ends {
                    self.end_piece();
                }
            }
        }
    }
}

impl Equation {
    fn is_empty(&self) -> bool {
        self.inks.is_empty() && self.width <= 0.0
    }

    fn shift(&mut self, dx: f64, dy: f64) {
        for ink in &mut self.inks {
            match ink {
                Ink::Text { y, runs, .. } => {
                    *y += dy;
                    for place in runs.iter_mut().flat_map(|(_, places)| places) {
                        *place += dx;
                    }
                }
                Ink::Sign { x, y, .. } => {
                    *x += dx;
                    *y += dy;
                }
                Ink::Shape { points, .. } => {
                    for point in points {
                        point.shift(dx, dy);
                    }
                }
            }
        }
    }

    /// Puts `other` at (`x`, `y`) without moving the edge.
    fn place(&mut self, mut other: Self, x: f64, y: f64) {
        other.shift(x, y);
        self.ascent = self.ascent.max(other.ascent - y);
        self.descent = self.descent.max(other.descent + y);
        self.room = self.room.max(other.room - y);
        if y.abs() < 1e-6 {
            self.line = self.line.max(other.line);
        }
        self.reading.push_str(&other.reading);
        for ink in other.inks {
            // Letters that go on in the same line become one text.
            if let Ink::Text {
                y: next,
                stretch,
                runs,
            } = &ink
                && let Some(Ink::Text {
                    y,
                    stretch: usual,
                    runs: open,
                }) = self.inks.last_mut()
                && (*y - next).abs() < 1e-6
                && (*stretch - 1.0).abs() < 1e-9
                && (*usual - 1.0).abs() < 1e-9
            {
                for (run, places) in runs {
                    match open.last_mut() {
                        Some((last, known)) if last.same_look(run) && last.object.is_none() => {
                            last.text.push_str(&run.text);
                            known.extend(places);
                        }
                        _ => open.push((run.clone(), places.clone())),
                    }
                }
                continue;
            }
            self.inks.push(ink);
        }
    }

    /// Puts `other` behind this.
    fn append(&mut self, other: Self) {
        let (x, width) = (self.width, other.width);
        self.place(other, x, 0.0);
        self.width = x + width;
    }

    fn of_shape(points: Vec<Step>, run: &Run) -> Self {
        let mut run = run.with_text("");
        run.underline = false;
        Self {
            inks: vec![Ink::Shape { points, run }],
            ..Self::default()
        }
    }

    /// A filled rectangle from (`left`, `top`).
    fn rule(left: f64, top: f64, width: f64, height: f64, run: &Run) -> Self {
        Self::of_shape(
            vec![
                Step::Move(left, top),
                Step::Line(left + width, top),
                Step::Line(left + width, top + height),
                Step::Line(left, top + height),
            ],
            run,
        )
    }

    fn whole_width(&self) -> f64 {
        self.width + self.lean
    }

    /// How the equation reads in the place of a base or an argument.
    fn grouped(reading: &str) -> String {
        if reading.chars().count() > 1 {
            format!("({reading})")
        } else {
            reading.to_owned()
        }
    }
}

impl Level {
    /// Lays out a part that is more than text.
    fn part(self, part: &Part) -> Equation {
        let look = &part.look;
        // All the signs have the size that the equation starts with.
        let size = self.size(self.base);
        match &part.kind {
            Kind::Text { .. } | Kind::Words(_) | Kind::Break | Kind::Plain { .. } => {
                let Kind::Plain { shown, base } = &part.kind else {
                    return Equation::default();
                };
                let mut base = lay_out_list(base, self);
                if !shown {
                    base.inks.clear();
                }
                base
            }
            Kind::Fraction { bar, over, under } => self.fraction_of(*bar, over, under, look, size),
            Kind::Radical { degree, base } => self.radical(degree, base, look, size),
            Kind::Scripts {
                base,
                below,
                above,
                before,
            } => {
                let base = lay_out_list(base, self);
                let below =
                    (below.as_ref()).map(|list| lay_out_list(list, self.script().cramped()));
                let above = above.as_ref().map(|list| lay_out_list(list, self.script()));
                if *before {
                    scripts_before(base, below, above, self.raise(), size)
                } else {
                    scripts(base, below, above, self.raise(), size)
                }
            }
            Kind::Nary {
                sign,
                stacked,
                below,
                above,
                base,
            } => {
                let below =
                    (below.as_ref()).map(|list| lay_out_list(list, self.script().cramped()));
                let above = above.as_ref().map(|list| lay_out_list(list, self.script()));
                let base = lay_out_list(base, self);
                self.nary(*sign, *stacked, (below, above), base, look, size)
            }
            Kind::Delimited {
                open,
                close,
                between,
                grows,
                items,
            } => {
                let items = items
                    .iter()
                    .map(|item| lay_out_list(item, self))
                    .collect::<Vec<_>>();
                delimited((*open, *close, *between), *grows, items, look, size)
            }
            Kind::Function { name, base } => {
                let mut result = lay_out_list(name, self);
                result.width += std::mem::take(&mut result.lean);
                if self.depth == 0 {
                    result.width += THIN * size;
                }
                let base = lay_out_list(base, self);
                let lean = base.lean;
                result.reading.push(' ');
                result.append(base);
                result.lean = lean;
                result
            }
            Kind::Matrix { rows, columns } => {
                let rows = rows
                    .iter()
                    .map(|row| row.iter().map(|cell| lay_out_list(cell, self)).collect())
                    .collect::<Vec<Vec<_>>>();
                matrix(
                    rows,
                    |column| columns.get(column).copied(),
                    (size, LINE),
                    size,
                )
            }
            Kind::Lines(lines) => {
                // `&` lines the rows up: what stands before the first one
                // ends there, and what follows it starts there.
                let rows = lines
                    .iter()
                    .map(|line| {
                        let cells = split_at_marks(line);
                        cells
                            .iter()
                            .enumerate()
                            .map(|(index, cell)| {
                                let before = (index > 0).then_some(Class::Ordinary);
                                if cell.is_empty() && cells.len() > 1 {
                                    return Equation::default();
                                }
                                lay_out_cell(cell, self, before)
                            })
                            .collect()
                    })
                    .collect::<Vec<Vec<_>>>();
                let aligned = rows.iter().any(|row| row.len() > 1);
                let anchor = |column: usize| {
                    Some(match (aligned, column % 2) {
                        (false, _) => TextAnchor::Middle,
                        (_, 0) => TextAnchor::End,
                        _ => TextAnchor::Start,
                    })
                };
                matrix(rows, anchor, (0.0, 1.18), size)
            }
            Kind::Limit { base, limit, below } => {
                let base = lay_out_list(base, self);
                let limit = lay_out_list(limit, self.script());
                let drop = if *below {
                    (base.descent + 0.6 * size).max(base.descent + limit.ascent + 0.07 * size)
                } else {
                    -(base.ascent + limit.descent + 0.25 * size)
                };
                let (wide, narrow) = (base.whole_width(), limit.whole_width());
                let width = wide.max(narrow);
                let mut result = Equation::default();
                result.place(base, (width - wide) / 2.0, 0.0);
                result.reading.push(if *below { '_' } else { '^' });
                let reading = Equation::grouped(&limit.reading);
                let end = result.reading.clone() + &reading;
                result.place(limit, (width - narrow) / 2.0, drop);
                result.reading = end;
                result.width = width;
                result
            }
            Kind::Accent { mark, base } => accent(*mark, lay_out_list(base, self), look, size),
            Kind::Bar { above, base } => {
                let base = lay_out_list(base, self);
                let (width, thick, gap) = (base.whole_width(), RULE * size, 0.15 * size);
                let top = if *above {
                    -(base.ascent + gap + thick)
                } else {
                    base.descent + gap
                };
                let mut result = base;
                result.width = width;
                result.lean = 0.0;
                result.place(Equation::rule(0.0, top, width, thick, look), 0.0, 0.0);
                result.ascent = result.ascent.max(-top);
                result.descent = result.descent.max(top + thick);
                result
            }
            Kind::Stretched {
                sign,
                above,
                sign_on_line,
                base,
            } => {
                // What stands over or under a sign on the line is a label.
                let style = if *sign_on_line { self.script() } else { self };
                let base = lay_out_list(base, style);
                stretched(*sign, *above, *sign_on_line, base, look, size)
            }
            Kind::Framed { sides, base } => {
                let base = lay_out_list(base, self);
                framed(*sides, base, look, size)
            }
        }
    }

    fn fraction_of(
        self,
        bar: FractionBar,
        over: &List,
        under: &List,
        look: &Run,
        size: f64,
    ) -> Equation {
        if bar == FractionBar::Slash {
            let mut result = lay_out_list(over, self);
            result.append(sign('/', look, size));
            result.append(lay_out_list(under, self));
            return result;
        }
        let over = lay_out_list(over, self.fraction());
        let under = lay_out_list(under, self.fraction().cramped());

        let reading = format!(
            "{}/{}",
            Equation::grouped(&over.reading),
            Equation::grouped(&under.reading)
        );
        let mut result = Equation::default();
        if bar == FractionBar::Skewed {
            let (wide, next) = (over.whole_width(), under.whole_width());
            result.place(over, 0.0, -0.33 * size);
            let slash = sign('⁄', look, size);
            let start = (wide - 0.08 * size).max(0.0);
            let end = start + slash.width - 0.08 * size;
            result.place(slash, start, 0.0);
            result.place(under, end, 0.68 * size);
            result.width = end + next;
            result.reading = reading;
            return result;
        }
        let (up, down, gap) = if self.is_tall() {
            (0.76, 0.67, 0.1)
        } else {
            (0.584, 0.5, 0.065)
        };
        let (axis, half) = (AXIS * size, RULE * size / 2.0);
        let up = (up * size).max(axis + half + gap * size + over.descent);
        let down = (down * size).max(under.ascent + gap * size + half - axis);
        let (wide, other) = (over.whole_width(), under.whole_width());
        let width = wide.max(other);
        result.place(over, (width - wide) / 2.0, -up);
        if bar == FractionBar::Line {
            let rule = Equation::rule(0.0, -axis - half, width, 2.0 * half, look);
            result.place(rule, 0.0, 0.0);
        }
        result.place(under, (width - other) / 2.0, down);
        result.width = width;
        result.reading = reading;
        result.apart = true;
        result
    }

    fn radical(self, degree: &List, base: &List, look: &Run, size: f64) -> Equation {
        let mut inner = lay_out_list(base, self.cramped());
        inner.width += std::mem::take(&mut inner.lean);
        let (gap, thick) = (0.04 * size, RULE * size);
        let depth = inner.descent.max(0.0);
        let needed = inner.ascent + gap + thick + depth;
        // The sign comes in a few heights.
        let height = [0.97, 1.28, 1.75, 2.26, 3.4]
            .into_iter()
            .find(|height| height * size >= needed)
            .map_or(needed, |height| height * size);
        let top = inner.ascent + gap + thick + (height - needed) / 2.0;
        let shape = if height <= size { 0.657 } else { 0.745 };
        let sign = shape * size;
        let mut result = Equation::default();
        let mut reading = "√".to_owned();
        let mut left = 0.0;
        if !degree.is_empty() {
            let script = Self { depth: 2, ..self };
            let degree = lay_out_list(degree, script);
            reading = format!("{}√", degree.reading);
            let width = degree.whole_width();
            left = (width - 0.31 * size).max(0.0);
            result.place(degree, left + 0.31 * size - width, -(top - 0.4 * height));
        }
        let bottom = height - top;
        let end = left + sign;
        let (at, hook) = (
            |share: f64| left + share * size,
            (0.46 * height).min(0.62 * size),
        );
        let points = vec![
            // The long stroke and the line over the base.
            Step::Move(end, -top),
            Step::Line(end + inner.width, -top),
            Step::Line(end + inner.width, -top + thick),
            Step::Line(end + 0.02 * size, -top + thick),
            Step::Line(at(0.335), bottom),
            Step::Line(at(0.285), bottom),
            // The hook.
            Step::Line(at(0.145), bottom - hook + 0.075 * size),
            Step::Line(at(0.065), bottom - hook + 0.125 * size),
            Step::Line(at(0.045), bottom - hook + 0.09 * size),
            Step::Line(at(0.195), bottom - hook),
            Step::Line(at(0.315), bottom - 0.14 * size),
        ];
        let mut shape = Equation::of_shape(points, look);
        // The font asks for some room over the line.
        shape.ascent = top + 0.078 * size;
        shape.room = top + ROOM * size;
        shape.descent = bottom;
        result.place(shape, 0.0, 0.0);
        reading.push_str(&Equation::grouped(&inner.reading));
        result.width = end + inner.width;
        result.place(inner, end, 0.0);
        result.reading = reading;
        result
    }

    fn nary(
        self,
        sign: char,
        stacked: bool,
        (below, above): (Option<Equation>, Option<Equation>),
        base: Equation,
        look: &Run,
        size: f64,
    ) -> Equation {
        let integral = matches!(sign, '∫'..='∳');
        let tall = self.is_tall() || (self.display && self.depth == 0);
        let stacked = stacked && tall;
        let usual = UPRIGHT_WIDTHS.width(sign);
        let (scale, width) = match (integral, tall) {
            (true, true) => (1.9, large_width(sign)),
            (true, false) => (1.25, usual),
            (false, true) => (1.87, large_width(sign)),
            (false, false) => (1.0, usual),
        };
        let (width, glyph) = (width * size, scale * size);
        let axis = AXIS * size;
        // The sign is drawn around the axis, larger than the text.
        let (rise, fall) = (0.75 * glyph, 0.21 * glyph);
        let y = (rise - fall) / 2.0 - axis;
        let run = plain(sign, look, glyph);
        let mut result = Equation {
            reading: sign.to_string(),
            ..Equation::default()
        };
        let ink = Equation {
            ascent: rise,
            descent: fall,
            inks: vec![Ink::Sign {
                x: width / 2.0,
                y: 0.0,
                centred: true,
                run,
            }],
            ..Equation::default()
        };
        let mut reading = sign.to_string();
        for (mark, limit) in [('_', &below), ('^', &above)] {
            if let Some(limit) = limit {
                reading.push(mark);
                reading.push_str(&Equation::grouped(&limit.reading));
            }
        }
        reading.push(' ');
        let has_scripts = !stacked && (below.is_some() || above.is_some());
        if stacked {
            let wide = [&below, &above]
                .into_iter()
                .flatten()
                .map(Equation::whole_width)
                .fold(width, f64::max);
            let half = 0.945 * size;
            result.place(ink, (wide - width) / 2.0, y);
            if let Some(below) = below {
                let x = (wide - below.whole_width()) / 2.0;
                let drop = 0.75 * size + below.ascent;
                result.place(below, x, drop);
            }
            if let Some(above) = above {
                let x = (wide - above.whole_width()) / 2.0;
                let raise = half + axis + 0.26 * size + above.descent;
                result.place(above, x, -raise);
            }
            result.width = wide;
        } else {
            result.place(ink, 0.0, y);
            result.width = width;
            let (up, down) = match (integral, tall) {
                (true, true) => (1.133, 0.947),
                (true, false) => (0.75, 0.5),
                (false, true) => (0.95, 0.65),
                (false, false) => (0.55, 0.3),
            };
            let lean = match (integral, tall) {
                (true, true) => 0.378,
                (true, false) => 0.2,
                _ => 0.0,
            };
            let mut end = width;
            if let Some(below) = below {
                let x = width - lean * size;
                end = end.max(x + below.whole_width());
                result.place(below, x, down * size);
            }
            if let Some(above) = above {
                end = end.max(width + above.whole_width());
                result.place(above, width, -up * size);
            }
            result.width = end;
        }
        if !has_scripts && self.depth == 0 {
            result.width += THIN * size;
        }
        reading.push_str(&base.reading);
        let lean = base.lean;
        result.append(base);
        result.lean = lean;
        result.reading = reading;
        result
    }
}

/// The parts of a line of `m:eqArr` between its `&`.
fn split_at_marks(line: &List) -> Vec<List> {
    let mut cells = vec![Vec::new()];
    for part in line {
        let Kind::Text { text, letters } = &part.kind else {
            if let Some(cell) = cells.last_mut() {
                cell.push(part.clone());
            }
            continue;
        };
        for (index, text) in text.split('&').enumerate() {
            if index > 0 {
                cells.push(Vec::new());
            }
            if let Some(cell) = cells.last_mut().filter(|_| !text.is_empty()) {
                cell.push(Part {
                    look: part.look.clone(),
                    kind: Kind::Text {
                        text: text.to_owned(),
                        letters: *letters,
                    },
                });
            }
        }
    }
    cells
}

/// How far a superscript stands from the letter before it.
fn script_gap(base: &Equation) -> f64 {
    let Some(Ink::Text { runs, .. }) = base.inks.last().filter(|_| base.simple) else {
        return 0.0;
    };
    let Some((run, _)) = runs.last().filter(|(run, _)| run.italic) else {
        return 0.0;
    };
    let share = match run.text.chars().next_back() {
        Some('e') => 0.077,
        Some('x' | 'y') => 0.05,
        Some('f') => 0.1,
        _ => LEAN,
    };
    share * run.font_size
}

fn scripts(
    base: Equation,
    below: Option<Equation>,
    above: Option<Equation>,
    raise: f64,
    size: f64,
) -> Equation {
    let (mut up, mut down) = (raise * size, 0.205 * size);
    if !base.simple {
        up = up.max(base.ascent - 0.22 * size);
        down = down.max(base.descent + 0.08 * size);
    }
    if let Some(below) = &below {
        down = down.max(below.ascent - 0.373 * size);
    }
    if let (Some(below), Some(above)) = (&below, &above) {
        // Both move apart where they would be too close.
        let short = 0.15 * size - (up - above.descent + down - below.ascent);
        if short > 0.0 {
            up = (up + short / 2.0).max(0.373 * size + above.descent);
            down += short / 2.0;
        }
    }
    let gap = script_gap(&base);
    let mut closer = match &below {
        Some(below) if below.reading.starts_with('1') => 0.02,
        _ => 0.003,
    };
    // The bowl of a `b` leaves a digit some room.
    let digit = below.as_ref().is_some_and(|below| {
        below
            .reading
            .starts_with(|first: char| first.is_ascii_digit())
    });
    if base.simple && base.reading.ends_with('b') && digit {
        closer += 0.035;
    }
    let mut result = base;
    result.lean = 0.0;
    let edge = result.width;
    let mut reading = Equation::grouped(&result.reading);
    if result.simple {
        reading.clone_from(&result.reading);
    }
    let mut end = edge;
    for (script, mark, x, y) in [
        (below, '_', edge - closer * size, down),
        (above, '^', edge + gap, -up),
    ] {
        let Some(script) = script else { continue };
        reading.push(mark);
        reading.push_str(&Equation::grouped(&script.reading));
        end = end.max(x + script.whole_width());
        result.place(script, x, y);
    }
    result.width = end + 0.041 * size;
    result.simple = false;
    result.reading = reading;
    result
}

fn scripts_before(
    base: Equation,
    below: Option<Equation>,
    above: Option<Equation>,
    raise: f64,
    size: f64,
) -> Equation {
    let width = [&below, &above]
        .into_iter()
        .flatten()
        .map(Equation::whole_width)
        .fold(0.0, f64::max);
    let (mut up, mut down) = (raise * size, 0.205 * size);
    if let (Some(below), Some(above)) = (&below, &above) {
        let short = 0.15 * size - (up - above.descent + down - below.ascent);
        up += short.max(0.0) / 2.0;
        down += short.max(0.0) / 2.0;
    }
    let mut result = Equation::default();
    let mut reading = String::new();
    for (script, mark, y) in [(below, '_', down), (above, '^', -up)] {
        let Some(script) = script else { continue };
        reading.push(mark);
        reading.push_str(&Equation::grouped(&script.reading));
        let x = width - script.whole_width();
        result.place(script, x, y);
    }
    reading.push_str(&base.reading);
    let lean = base.lean;
    result.width = width;
    result.append(base);
    result.lean = lean;
    result.reading = reading;
    result
}

/// A bracket, or the sign between two parts inside brackets, `height` tall.
fn bracket(character: char, look: &Run, size: f64, height: f64) -> Equation {
    let mut result = sign(character, look, size);
    let usual = result.ascent + result.descent;
    if height > usual * 1.05 {
        let tall = height / size;
        let width = match character {
            '(' | ')' if tall > 2.45 => 0.5737,
            '(' | ')' => 0.492,
            '{' | '}' if tall > 2.45 => 0.498,
            '{' | '}' => 0.394,
            '[' | ']' | '⌊' | '⌋' | '⌈' | '⌉' => 0.39,
            _ => result.width / size,
        };

        result.width = width * size;
        if let Some(Ink::Text { stretch, .. }) = result.inks.first_mut() {
            *stretch = height / usual;
        }
        result.ascent = AXIS * size + height / 2.0;
        result.room = result.ascent + 0.15 * size;
        result.descent = height / 2.0 - AXIS * size;
    }
    result
}

fn delimited(
    (open, close, between): (Option<char>, Option<char>, Option<char>),
    grows: bool,
    items: Vec<Equation>,
    look: &Run,
    size: f64,
) -> Equation {
    let axis = AXIS * size;
    let half = items
        .iter()
        .map(|item| (item.ascent - axis).max(item.descent + axis))
        .fold(0.0, f64::max);
    let height = match 2.0 * half / size {
        _ if !grows => 0.0,
        ..=1.25 => 0.0,
        // The smaller of the font's brackets does up to there.
        ..=1.92 => 1.64 * size,
        asked => 0.95 * asked * size,
    };
    let mut result = Equation::default();
    let sign = |character: Option<char>, result: &mut Equation| {
        if let Some(character) = character.filter(|character| !character.is_whitespace()) {
            // A comma or a semicolon between the items does not grow.
            let height = if character.is_ascii_punctuation()
                && !matches!(
                    character,
                    '(' | ')' | '[' | ']' | '{' | '}' | '|' | '/' | '\\'
                ) {
                0.0
            } else {
                height
            };
            result.append(bracket(character, look, size, height));
        }
    };
    sign(open, &mut result);
    for (index, mut item) in items.into_iter().enumerate() {
        if index > 0 {
            sign(between, &mut result);
        }
        item.width += std::mem::take(&mut item.lean);
        result.append(item);
    }
    sign(close, &mut result);
    result.apart = height > 0.0;
    result
}

/// Cells in rows and columns around the axis.
fn matrix(
    rows: Vec<Vec<Equation>>,
    anchor: impl Fn(usize) -> Option<TextAnchor>,
    (gap, line): (f64, f64),
    size: f64,
) -> Equation {
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths = (0..count)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(Equation::whole_width)
                .fold(0.0, f64::max)
        })
        .collect::<Vec<_>>();
    let reach = |row: &[Equation]| {
        row.iter()
            .fold((0.0f64, 0.0f64), |(ascent, descent), cell| {
                (ascent.max(cell.ascent), descent.max(cell.descent))
            })
    };
    let mut lines = Vec::new();
    let mut y = 0.0;
    let mut above: Option<f64> = None;
    for row in &rows {
        let (ascent, descent) = reach(row);
        if let Some(above) = above {
            y += (line * size).max(above + ascent + 0.34 * size);
        }
        above = Some(descent);
        lines.push((y, ascent, descent));
    }
    let top = lines.first().map_or(0.0, |(y, ascent, _)| y - ascent);
    let bottom = lines.last().map_or(0.0, |(y, _, descent)| y + descent);
    let lift = -AXIS * size - f64::midpoint(top, bottom);
    let mut result = Equation::default();
    let mut reading = Vec::new();
    for (row, (y, ..)) in rows.into_iter().zip(lines) {
        let mut x = 0.0;
        let mut words = Vec::new();
        for (column, cell) in row.into_iter().enumerate() {
            let spare = widths[column] - cell.whole_width();
            let inset = match anchor(column) {
                Some(TextAnchor::Start) => 0.0,
                Some(TextAnchor::End) => spare,
                _ => spare / 2.0,
            };
            words.push(cell.reading.clone());
            result.place(cell, x + inset, y + lift);
            x += widths[column] + gap;
        }
        reading.push(words.join(" "));
    }
    #[allow(clippy::cast_precision_loss)]
    let gaps = gap * count.saturating_sub(1) as f64;
    result.width = widths.iter().sum::<f64>() + gaps;
    result.room = result.ascent + ROOM * size;
    result.reading = reading.join("; ");
    result
}

fn accent(mark: char, base: Equation, look: &Run, size: f64) -> Equation {
    let narrow = base.simple && base.reading.chars().count() == 1;
    let (width, top) = (base.whole_width(), base.ascent);
    let mut result = base;
    result.reading.push(mark);
    // A letter takes its mark into the text, as in any word.
    if narrow
        && matches!(mark, '\u{300}'..='\u{304}' | '\u{306}'..='\u{308}' | '\u{30a}' | '\u{30c}')
        && let Some(Ink::Text { runs, y, .. }) = result.inks.pop()
        && let Some((run, places)) = runs.into_iter().next()
    {
        result.inks.push(Ink::Sign {
            x: places.first().copied().unwrap_or_default(),
            y,
            centred: false,
            run: run.with_text(format!("{}{mark}", run.text)),
        });
        result.ascent += 0.24 * size;
        return result;
    }
    let (left, right) = (0.06 * size, width);
    let (thick, low) = (RULE * size, top + 0.1 * size);
    let middle = f64::midpoint(left, right);
    let high = low + 0.18 * size;
    let mut shapes = Vec::new();
    let line = |y: f64| Equation::rule(left, -y - thick, right - left, thick, look);
    let arrow = |ends: [bool; 2]| arrow(left, right, -(low + 0.09 * size), ends, look, size);
    match mark {
        '\u{305}' | '\u{304}' | '¯' | '‾' => shapes.push(line(low + 0.04 * size)),
        '\u{33f}' => {
            shapes.push(line(low + 0.02 * size));
            shapes.push(line(low + 0.16 * size));
        }
        '\u{20d7}' => shapes.push(arrow([false, true])),
        '\u{20d6}' => shapes.push(arrow([true, false])),
        '\u{20e1}' => shapes.push(arrow([true, true])),
        '\u{20d1}' | '\u{20d0}' => shapes.push(arrow([mark == '\u{20d0}', mark == '\u{20d1}'])),
        '\u{307}' | '\u{308}' | '\u{20db}' | '\u{20dc}' => {
            let count = match mark {
                '\u{307}' => 1,
                '\u{308}' => 2,
                '\u{20db}' => 3,
                _ => 4,
            };
            let step = 0.17 * size;
            for index in 0..count {
                let x = middle + (f64::from(index) - f64::from(count - 1) / 2.0) * step;
                let dot = 0.1 * size;
                shapes.push(Equation::of_shape(
                    circle(x, -(low + 0.07 * size), dot / 2.0),
                    look,
                ));
            }
        }
        '\u{303}' => shapes.push(Equation::of_shape(
            wave(left, right, -(low + 0.09 * size), 0.05 * size, thick),
            look,
        )),
        // A roof for ˆ and its like, the other way round for ˇ.
        _ => {
            let (edge, peak) = if matches!(mark, '\u{30c}' | '\u{306}') {
                (high, low)
            } else {
                (low, high)
            };
            shapes.push(Equation::of_shape(
                vec![
                    Step::Move(left, -edge),
                    Step::Line(middle, -peak - thick / 2.0),
                    Step::Line(right, -edge),
                    Step::Line(middle, -peak + thick / 2.0),
                ],
                look,
            ));
        }
    }
    for shape in shapes {
        result.place(shape, 0.0, 0.0);
    }
    result.ascent = result.ascent.max(high);
    result.width = width;
    result.lean = 0.0;
    result.simple = false;
    result
}

fn circle(x: f64, y: f64, radius: f64) -> Vec<Step> {
    let bend = radius * 0.5523;
    vec![
        Step::Move(x - radius, y),
        Step::Curve([x - radius, y - bend, x - bend, y - radius, x, y - radius]),
        Step::Curve([x + bend, y - radius, x + radius, y - bend, x + radius, y]),
        Step::Curve([x + radius, y + bend, x + bend, y + radius, x, y + radius]),
        Step::Curve([x - bend, y + radius, x - radius, y + bend, x - radius, y]),
    ]
}

/// A tilde as a band.
fn wave(left: f64, right: f64, y: f64, height: f64, thick: f64) -> Vec<Step> {
    let (width, half) = (right - left, thick / 2.0);
    let at = |share: f64| left + share * width;
    vec![
        Step::Move(left, y + height),
        Step::Curve([
            at(0.2),
            y - 2.0 * height - half,
            at(0.35),
            y - height - half,
            at(0.5),
            y - half,
        ]),
        Step::Curve([
            at(0.65),
            y + height - half,
            at(0.8),
            y + height,
            right,
            y - height,
        ]),
        Step::Curve([
            at(0.8),
            y + 2.0 * height + half,
            at(0.65),
            y + height + half,
            at(0.5),
            y + half,
        ]),
        Step::Curve([
            at(0.35),
            y - height + half,
            at(0.2),
            y - height,
            left,
            y + height,
        ]),
    ]
}

/// A line with heads at its left and right ends.
fn arrow(left: f64, right: f64, y: f64, heads: [bool; 2], look: &Run, size: f64) -> Equation {
    let (half, long, wide) = (0.025 * size, 0.2 * size, 0.11 * size);
    let mut points = vec![
        Step::Move(left + half, y - half),
        Step::Line(right - half, y - half),
        Step::Line(right - half, y + half),
        Step::Line(left + half, y + half),
    ];
    for (head, tip, back) in [(heads[0], left, long), (heads[1], right, -long)] {
        if head {
            points.extend([
                Step::Move(tip, y),
                Step::Line(tip + back, y - wide),
                Step::Line(tip + 0.7 * back, y),
                Step::Line(tip + back, y + wide),
            ]);
        }
    }
    Equation::of_shape(points, look)
}

/// A brace that opens downwards, from `left` to `right`; `flip` is 1 for one
/// whose tip points up and −1 for the other way.
fn brace(left: f64, right: f64, edge: f64, height: f64, flip: f64, thick: f64) -> Vec<Step> {
    let middle = f64::midpoint(left, right);
    let bend = height.min((right - left) / 4.0);
    let y = |share: f64| edge - flip * share * height;
    let thick = thick * flip / 2.0;
    let line = y(0.5);
    vec![
        Step::Move(left, y(0.0)),
        Step::Curve([
            left,
            y(0.35),
            left + bend * 0.4,
            line - thick,
            left + bend,
            line - thick,
        ]),
        Step::Line(middle - bend, line - thick),
        Step::Curve([
            middle - bend * 0.4,
            line - thick,
            middle,
            y(0.7),
            middle,
            y(1.0),
        ]),
        Step::Curve([
            middle,
            y(0.7),
            middle + bend * 0.4,
            line - thick,
            middle + bend,
            line - thick,
        ]),
        Step::Line(right - bend, line - thick),
        Step::Curve([
            right - bend * 0.4,
            line - thick,
            right,
            y(0.35),
            right,
            y(0.0),
        ]),
        Step::Curve([
            right,
            y(0.15),
            right - bend * 0.4,
            line + thick,
            right - bend,
            line + thick,
        ]),
        Step::Line(middle + bend, line + thick),
        Step::Curve([
            middle + bend * 0.4,
            line + thick,
            middle,
            y(0.55),
            middle,
            y(0.75),
        ]),
        Step::Curve([
            middle,
            y(0.55),
            middle - bend * 0.4,
            line + thick,
            middle - bend,
            line + thick,
        ]),
        Step::Line(left + bend, line + thick),
        Step::Curve([left + bend * 0.4, line + thick, left, y(0.15), left, y(0.0)]),
    ]
}

fn stretched(
    character: char,
    above: bool,
    sign_on_line: bool,
    base: Equation,
    look: &Run,
    size: f64,
) -> Equation {
    let is_arrow = matches!(character, '←'..='⇿' | '⟵'..='⟿');
    let (reading, base_width) = (base.reading.clone(), base.whole_width());
    let width = if is_arrow {
        base_width.max(1.2 * size)
    } else {
        base_width
    };
    let (height, gap) = (0.3 * size, if sign_on_line { 0.19 } else { 0.1 } * size);
    // Where the edge of the sign that is next to the base is.
    let edge = if above {
        -(base.ascent + gap)
    } else {
        base.descent + gap
    };
    let flip = if above { 1.0 } else { -1.0 };
    let mut shape = match character {
        '←' | '→' | '↔' | '⇐' | '⇒' | '⇔' | '⟵' | '⟶' | '⟷' => {
            let heads = [
                matches!(character, '←' | '↔' | '⇐' | '⇔' | '⟵' | '⟷'),
                matches!(character, '→' | '↔' | '⇒' | '⇔' | '⟶' | '⟷'),
            ];
            arrow(0.0, width, edge - flip * height / 2.0, heads, look, size)
        }
        '⏜' | '⏝' | '⏞' | '⏟' | '︷' | '︸' => {
            let thick = 0.8 * RULE * size;
            Equation::of_shape(brace(0.0, width, edge, height, flip, thick), look)
        }
        _ => Equation::rule(0.0, edge - flip * height / 2.0, width, RULE * size, look),
    };
    shape.ascent = -edge + if above { height } else { 0.0 };
    shape.descent = edge + if above { 0.0 } else { height };
    let mut result = Equation::default();
    result.place(base, (width - base_width) / 2.0, 0.0);
    result.place(shape, 0.0, 0.0);
    if sign_on_line {
        // The sign goes to the axis, and the base over or under it.
        let middle = edge - flip * height / 2.0;
        let lift = -AXIS * size - middle;
        result.shift(0.0, lift);
        result.ascent -= lift;
        result.room -= lift;
        result.descent += lift;
    }
    result.width = width;
    result.reading = format!("{}{character}", Equation::grouped(&reading));
    result
}

fn framed(sides: [bool; 4], base: Equation, look: &Run, size: f64) -> Equation {
    let (room, thick) = (0.15 * size, RULE * size);
    let edge = room + thick;
    let width = base.whole_width() + 2.0 * edge;
    let (ascent, descent) = (base.ascent + edge, base.descent + edge);
    let height = ascent + descent;
    let mut result = Equation::default();
    result.place(base, edge, 0.0);
    let lines = [
        (0.0, -ascent, width, thick),
        (0.0, descent - thick, width, thick),
        (0.0, -ascent, thick, height),
        (width - thick, -ascent, thick, height),
    ];
    for ((left, top, width, height), shown) in lines.into_iter().zip(sides) {
        if shown {
            result.place(Equation::rule(left, top, width, height, look), 0.0, 0.0);
        }
    }
    result.ascent = ascent;
    result.descent = descent;
    result.width = width;
    result
}

/// An upright sign in the look of `look`.
fn plain(character: char, look: &Run, size: f64) -> Run {
    let mut run = look.with_text(character.to_string());
    run.font_family = UPRIGHT.into();
    run.font_size = size;
    run.bold = false;
    run.italic = false;
    run.baseline_shift = 0.0;
    run.look.spacing = None;
    run.look.scale = None;
    run
}

fn sign(character: char, look: &Run, size: f64) -> Equation {
    let (ascent, descent) = reach(character, false);
    Equation {
        width: UPRIGHT_WIDTHS.width(character) * size,
        ascent: ascent * size,
        descent: descent * size,
        reading: character.to_string(),
        inks: vec![Ink::Text {
            y: 0.0,
            stretch: 1.0,
            runs: vec![(plain(character, look, size), vec![0.0])],
        }],
        ..Equation::default()
    }
}

/// How a character of an equation is written, its width, and how far it leans
/// over the next, as a share of its size.
fn glyph(character: char, letters: Letters, look: &Run, size: f64, depth: u8) -> (Run, f64, f64) {
    // The font has wider letters for small sizes.
    let smaller = depth > 0;
    let mut run = plain(character, look, size);
    let is_letter =
        character.is_alphabetic() && !is_han(character) || matches!(character, '∂' | '∇');
    let digit = character.is_ascii_digit();
    if is_han(character) {
        run.font_family.clone_from(&look.fonts.stack());
        let width = run.measure().natural(character);
        return (run, width, 0.0);
    }
    if letters.script != Script::Roman
        && character.is_ascii_alphanumeric()
        && let Some(special) = special_letter(character, letters)
    {
        run.text = special.to_string();
        let share = match letters.script {
            Script::Monospace | Script::DoubleStruck => 0.6,
            _ => 0.58,
        };
        return (run, share * size, 0.0);
    }
    let mut share;
    let mut lean = 0.0;
    if is_letter && (letters.italic || letters.bold) {
        run.font_family = LETTERS.into();
        run.italic = letters.italic;
        run.bold = letters.bold;
        share = letter_width(character, letters);
        if letters.italic {
            lean = LEAN;
        }
        if smaller {
            share *= 1.1;
        }
    } else {
        if digit && letters.bold {
            run.bold = true;
            run.font_family = LETTERS.into();
        }
        share = UPRIGHT_WIDTHS.width(character);
        if digit && letters.bold {
            share *= 1.08;
        }
        if digit && smaller {
            share *= 1.045;
        }
    }
    (run, share * size, lean)
}

fn is_han(character: char) -> bool {
    matches!(character, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}

/// The widths of the upright signs.
struct Widths;
const UPRIGHT_WIDTHS: Widths = Widths;

impl Widths {
    fn width(&self, character: char) -> f64 {
        match character {
            '∫' => 0.5,
            '⁄' => 0.5513,
            '⟨' | '⟩' => 0.3589,
            '⟦' | '⟧' => 0.44,
            '⌊' | '⌋' | '⌈' | '⌉' => 0.35,
            '‖' => 0.5288,
            '\u{2009}' => THIN,
            '\u{2005}' => AROUND_OPERATORS,
            '\u{2004}' => 1.0 / 3.0,
            '\u{2002}' => 0.5,
            '\u{2003}' => 1.0,
            '\u{200b}' | '\u{2061}'..='\u{2064}' => 0.0,
            _ => FontMetrics::of("Cambria Math").advance_in(character, false),
        }
    }
}

/// The width of a large operator in an equation of its own.
fn large_width(sign: char) -> f64 {
    match sign {
        '∫' | '∮' | '∱'..='∳' => 0.8066,
        '∬' | '∯' => 1.2041,
        '∭' | '∰' => 1.6016,
        '∑' => 1.3257,
        '∏' | '∐' => 1.5088,
        '⋃' | '⋂' => 1.3921,
        '⋀' | '⋁' => 1.4355,
        '⨀'..='⨂' => 2.1274,
        _ => 1.4,
    }
}

/// The widths of the italic letters from a to z and from A to Z, in parts of
/// 2048.
const ITALIC: [u16; 52] = [
    1141, 1104, 942, 1187, 1016, 1126, 1253, 1136, 649, 736, 1130, 647, 1717, 1175, 1091, 1142,
    1103, 974, 946, 808, 1175, 1114, 1513, 1090, 1146, 990, 1297, 1344, 1222, 1418, 1279, 1251,
    1345, 1473, 734, 731, 1317, 1136, 1790, 1463, 1385, 1249, 1385, 1305, 1084, 1219, 1383, 1297,
    1906, 1321, 1234, 1193,
];

fn letter_width(character: char, letters: Letters) -> f64 {
    let index = match character {
        'a'..='z' => Some(character as usize - 'a' as usize),
        'A'..='Z' => Some(character as usize - 'A' as usize + 26),
        _ => None,
    };
    if letters.italic {
        let width = match (character, index) {
            (_, Some(index)) => f64::from(ITALIC[index]) / 2048.0,
            ('θ', _) => 0.5625,
            ('π', _) => 0.5928,
            ('∂', _) => 0.5562,
            ('∇', _) => 0.6128,
            ('ϑ', _) => 0.5864,
            _ => FontMetrics::of("Cambria").italic(true).advance(character),
        };
        return if letters.bold { width * 1.07 } else { width };
    }
    FontMetrics::of("Cambria")
        .bold(letters.bold)
        .advance(character)
}

/// The character of Unicode's mathematical alphabets for a letter or digit.
fn special_letter(character: char, letters: Letters) -> Option<char> {
    // The letters that were in Unicode before the alphabets.
    let known = match (letters.script, letters.bold, character) {
        (Script::Calligraphic, false, 'B') => 'ℬ',
        (Script::Calligraphic, false, 'E') => 'ℰ',
        (Script::Calligraphic, false, 'F') => 'ℱ',
        (Script::Calligraphic, false, 'H') => 'ℋ',
        (Script::Calligraphic, false, 'I') => 'ℐ',
        (Script::Calligraphic, false, 'L') => 'ℒ',
        (Script::Calligraphic, false, 'M') => 'ℳ',
        (Script::Calligraphic, false, 'R') => 'ℛ',
        (Script::Calligraphic, false, 'e') => 'ℯ',
        (Script::Calligraphic, false, 'g') => 'ℊ',
        (Script::Calligraphic, false, 'o') => 'ℴ',
        (Script::Fraktur, false, 'C') => 'ℭ',
        (Script::Fraktur, false, 'H') => 'ℌ',
        (Script::Fraktur, false, 'I') => 'ℑ',
        (Script::Fraktur, false, 'R') => 'ℜ',
        (Script::Fraktur, false, 'Z') => 'ℨ',
        (Script::DoubleStruck, _, 'C') => 'ℂ',
        (Script::DoubleStruck, _, 'H') => 'ℍ',
        (Script::DoubleStruck, _, 'N') => 'ℕ',
        (Script::DoubleStruck, _, 'P') => 'ℙ',
        (Script::DoubleStruck, _, 'Q') => 'ℚ',
        (Script::DoubleStruck, _, 'R') => 'ℝ',
        (Script::DoubleStruck, _, 'Z') => 'ℤ',
        _ => '\0',
    };
    if known != '\0' {
        return Some(known);
    }
    let code = u32::from(character);
    if character.is_ascii_digit() {
        let start = match letters.script {
            Script::DoubleStruck => 0x1_d7d8,
            Script::SansSerif if letters.bold => 0x1_d7ec,
            Script::SansSerif => 0x1_d7e2,
            Script::Monospace => 0x1_d7f6,
            _ => return None,
        };
        return char::from_u32(start + code - u32::from('0'));
    }
    let start = match (letters.script, letters.bold, letters.italic) {
        (Script::Calligraphic, false, _) => 0x1_d49c,
        (Script::Calligraphic, true, _) => 0x1_d4d0,
        (Script::Fraktur, false, _) => 0x1_d504,
        (Script::Fraktur, true, _) => 0x1_d56c,
        (Script::DoubleStruck, ..) => 0x1_d538,
        (Script::SansSerif, false, false) => 0x1_d5a0,
        (Script::SansSerif, true, false) => 0x1_d5d4,
        (Script::SansSerif, false, true) => 0x1_d608,
        (Script::SansSerif, true, true) => 0x1_d63c,
        (Script::Monospace, ..) => 0x1_d670,
        (Script::Roman, ..) => return None,
    };
    let index = if character.is_ascii_uppercase() {
        code - u32::from('A')
    } else {
        code - u32::from('a') + 26
    };
    char::from_u32(start + index)
}

/// How far a character reaches above and below the baseline, as a share of
/// its size.
fn reach(character: char, italic: bool) -> (f64, f64) {
    match character {
        '0'..='9' => (0.66, 0.01),
        'b' | 'd' | 'h' | 'k' | 'l' => (0.69, 0.01),
        'f' => (0.69, if italic { 0.2 } else { 0.0 }),
        'i' => (0.66, 0.01),
        'j' => (0.66, 0.22),
        't' => (0.57, 0.01),
        'g' | 'p' | 'q' | 'y' => (0.47, 0.205),
        'a'..='z' => (0.47, 0.01),
        'Q' => (0.67, 0.18),
        'J' => (0.66, 0.1),
        'A'..='Z' => (0.66, 0.01),
        'α' | 'ε' | 'ι' | 'κ' | 'ν' | 'ο' | 'π' | 'σ' | 'τ' | 'υ' | 'ω' => (0.47, 0.01),
        'γ' | 'η' | 'μ' | 'ρ' | 'χ' | 'ς' | 'φ' => (0.47, 0.23),
        'β' | 'ζ' | 'ξ' | 'ψ' | 'ϕ' => (0.69, 0.23),
        'δ' | 'θ' | 'λ' | 'ϑ' | '∂' => (0.69, 0.01),
        'Α'..='Ω' | '∇' => (0.66, 0.01),
        '(' | ')' | '[' | ']' | '{' | '}' | '|' | '/' | '‖' | '⟨' | '⟩' | '⌊' | '⌋' | '⌈' | '⌉'
        | '⟦' | '⟧' => (0.75, 0.2),
        '⁄' => (0.69, 0.05),
        ',' | ';' => (0.1, 0.15),
        '.' | '…' => (0.1, 0.0),
        '′' | '″' => (0.69, 0.0),
        _ if is_han(character) => (0.86, 0.12),
        _ if class_of(character) == Class::Relation => (0.43, 0.0),
        _ if class_of(character) == Class::Operator => (0.53, 0.0),
        _ if character.is_whitespace() => (0.0, 0.0),
        _ => (0.69, 0.1),
    }
}

impl Equation {
    /// How far the line that it stands on reaches above and below the
    /// baseline.
    pub(super) fn reach(&self) -> (f64, f64) {
        (self.ascent.max(self.room), self.descent)
    }

    /// The same for its text on the baseline alone.
    pub(super) fn text_reach(&self) -> (f64, f64) {
        (LINE_ASCENT * self.line, (LINE - LINE_ASCENT) * self.line)
    }
}
