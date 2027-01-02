//! Breaks the text of a Word paragraph into lines and places what is on one.

use std::ops::Range;

use super::model::{
    CLEAR_BREAK, CLEAR_LEFT_BREAK, CLEAR_RIGHT_BREAK, COLUMN_BREAK, Content, LineSpacing, OBJECT,
    Object, PAGE_BREAK, RULE_WIDTH,
};
use super::run::{Measure, Ruby, RubyAlign, Run, is_shared_symbol};
use super::styles::{HangingStop, Justified, ParagraphStyle, TabKind, TabLeader, TabStop};
use super::{CENTER_TAB, RIGHT_TAB, Settings};
use crate::ir::{Paint, TextAnchor, TextRun};
use crate::ooxml::arabic;
use crate::ooxml::font_metrics::is_cjk;
use crate::ooxml::line_break::{hangs, word_breaks_between};
use crate::svg::is_all_backward;

/// How far down an exact line its baseline is, whatever the size of the text.
const EXACT_LINE_ASCENT: f64 = 0.8;
/// Rounding must not break a line that holds exactly its characters.
const SLACK: f64 = 0.0001;

/// The characters of a paragraph, each with its run and its width.
pub(super) struct Glyphs {
    /// The runs, without their text.
    runs: Vec<Run>,
    list: Vec<Glyph>,
    /// How far left of the first line's indent its number starts.
    back: f64,
    /// How many of the characters are that number and what follows it.
    label: usize,
    /// Small kana start no line.
    strict: bool,
}

#[derive(Clone, Copy)]
struct Glyph {
    character: char,
    run: usize,
    width: f64,
    /// A piece of an equation.
    is_equation: bool,
}

/// A side of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Beside {
    Left,
    Right,
}

/// What ends a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineEnd {
    /// The text goes on in the next line.
    Full,
    /// `<w:br/>`.
    Break,
    /// `<w:br w:clear="all"/>`, or the side that it names.
    Clear(Option<Beside>),
    Page,
    Column,
    Paragraph,
}

#[derive(Clone, Debug)]
pub(super) struct Line {
    range: Range<usize>,
    pub(super) end: LineEnd,
    /// Whether the line is the first of the paragraph.
    pub(super) first: bool,
}

impl Line {
    /// Whether nothing but a page break stands on the line.
    pub(super) fn is_page_break(&self) -> bool {
        self.end == LineEnd::Page && self.range.is_empty()
    }
}

/// How long a line may be, and where its tabs stop.
#[derive(Clone, Copy)]
pub(super) struct LineRoom<'a> {
    /// From where the line starts to where it must end.
    pub(super) width: f64,
    /// Where the line starts, from where tab stops are measured.
    pub(super) start: f64,
    /// The right margin, from there too. No tab leads past it to a stop that
    /// the text ends at.
    pub(super) margin: f64,
    /// The tab stops, the one of a hanging indent and the default step.
    /// `None` counts a tab as the width of a space.
    pub(super) tabs: Option<(&'a [TabStop], Option<HangingStop>, f64)>,
    /// A full stop or a comma may stand past the end of the line. Word lets
    /// it in justified text, and up to Word 2010 in any that doesn't set its
    /// punctuation closer; elsewhere the character before goes with it to the
    /// next line.
    pub(super) hangs: bool,
    /// So may those of Latin text, which Word lets only where a paragraph or
    /// its style asks for it.
    pub(super) hangs_latin: bool,
    /// How much of their width the spaces of a line may lose to take one more
    /// word, where they may.
    pub(super) narrows: Option<f64>,
    /// Its full-width punctuation may, to take one more character.
    pub(super) squeezes: bool,
    /// Up to Word 2010, text goes on past the right margin behind a tab that
    /// stops there.
    pub(super) passes: bool,
}

impl LineRoom<'_> {
    pub(super) fn even(width: f64) -> Self {
        Self {
            width,
            start: 0.0,
            margin: width,
            tabs: None,
            hangs: false,
            hangs_latin: false,
            narrows: None,
            squeezes: false,
            passes: false,
        }
    }
}

impl Glyphs {
    /// `extra` is what the section's character grid adds to each full-width
    /// and to each narrower character; `pairs` lets marks next to
    /// each other share an em.
    /// `apart` tells whether kana and kanji stand apart from Latin letters,
    /// and from digits.
    pub(super) fn new(
        runs: &[Run],
        objects: &[Object],
        extra: (f64, f64),
        pairs: bool,
        apart: (bool, bool),
    ) -> Self {
        let mut result = Self {
            runs: Vec::with_capacity(runs.len()),
            list: Vec::new(),
            back: 0.0,
            label: 0,
            strict: false,
        };
        let mut object = 0usize;
        for run in runs {
            if let (Some(ruby), Some(character)) = (&run.ruby, run.text.chars().next()) {
                result.list.push(Glyph {
                    character,
                    run: result.runs.len(),
                    width: ruby.width(),
                    is_equation: false,
                });
                result.runs.push(run.with_text(""));
                continue;
            }
            let measure = run.measure();
            let mut index = result.runs.len();
            result.runs.push(run.with_text(""));
            let mut before = None;
            for (character, shape) in run.text.chars().zip(measure.joined(&run.text)) {
                if let Some(before) = before.replace(character)
                    && let Some(glyph) = result.list.last_mut()
                {
                    glyph.width += measure.between(before, character);
                }
                if character == OBJECT {
                    let mut holder = run.with_text("");
                    let width = objects.get(object).map_or(0.0, Object::line_width);
                    holder.object = Some((object, width));
                    object += 1;
                    result.list.push(Glyph {
                        character,
                        run: result.runs.len(),
                        width,
                        is_equation: objects
                            .get(object - 1)
                            .is_some_and(|object| matches!(object.content, Content::Equation(_))),
                    });
                    result.runs.push(holder);
                    index = result.runs.len();
                    result.runs.push(run.with_text(""));
                    continue;
                }
                let width = measure.advance(shape);
                let width = on_grid(width, character, &measure, extra);
                result.list.push(Glyph {
                    character,
                    run: index,
                    width,
                    is_equation: false,
                });
            }
        }
        result.close_pairs_up(pairs);
        for run in &mut result.runs {
            run.grid_space = extra;
            run.apart = apart;
        }
        result
    }

    /// `<w:strictFirstAndLastChars>`.
    pub(super) fn set_strict(&mut self, strict: bool) {
        self.strict = strict;
    }

    /// Two marks that each fill half of their em share one: 」「 or 。」. Word
    /// counts this as kerning, which both have to ask for.
    fn close_pairs_up(&mut self, pairs: bool) {
        for run in &mut self.runs {
            run.closes_up = pairs && run.is_kerned();
        }
        for index in 1..self.list.len() {
            if self.shares_em(index) {
                let run = self.list[index - 1].run;
                self.list[index - 1].width -= self.runs[run].font_size * 0.5;
                self.runs[run].compressed = true;
            }
        }
    }

    /// Whether the mark at `index` stands in the em of the one before it.
    fn shares_em(&self, index: usize) -> bool {
        let (before, after) = (self.list[index - 1], self.list[index]);
        let run = &self.runs[before.run];
        run.closes_up
            && self.runs[after.run].closes_up
            && run.pairs().share_em(before.character, after.character)
            && run.measure().advance(before.character) >= run.font_size * 0.9
    }

    /// The room that Word leaves before the glyph at `index`, a quarter of
    /// an em where Japanese or Chinese meets Latin letters or digits.
    fn seam(&self, index: usize) -> f64 {
        let Some(before) = index.checked_sub(1).map(|index| self.list[index]) else {
            return 0.0;
        };
        let after = self.list[index];
        let run = &self.runs[before.run];
        let next = &self.runs[after.run];
        let edges = if run.look.border == next.look.border {
            0.0
        } else {
            run.edge() + next.edge()
        };
        if !stand_apart(before.character, after.character, run.apart) {
            return edges;
        }
        let run = if is_ideograph(before.character) {
            run
        } else {
            &self.runs[after.run]
        };
        run.font_size * SEAM + edges
    }

    /// How wide the edge of the box around the text at `index` is, if any.
    fn edge(&self, index: usize) -> f64 {
        self.list
            .get(index)
            .map_or(0.0, |glyph| self.runs[glyph.run].edge())
    }

    /// The width of the text of some glyphs, set on one line.
    fn width(&self, range: Range<usize>) -> f64 {
        let first = range.start;
        range
            .map(|index| {
                self.list[index].width + if index > first { self.seam(index) } else { 0.0 }
            })
            .sum()
    }

    /// How far into its line the glyph at `index` stands, in the first line.
    pub(super) fn along(&self, index: usize) -> f64 {
        self.width(0..index.min(self.list.len()))
    }

    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    /// Whether a line that ends before the glyph at `index` splits a word.
    pub(super) fn breaks_word(&self, index: usize) -> bool {
        let letter = |index: usize| {
            self.list
                .get(index)
                .is_some_and(|glyph| glyph.character.is_alphanumeric() && !is_cjk(glyph.character))
        };
        index > 0 && letter(index - 1) && letter(index)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Whether nothing stands behind the break that ends a line.
    pub(super) fn ends_with(&self, line: &Line) -> bool {
        line.range.end + 1 >= self.list.len()
    }

    /// Whether there are only spaces, if anything, in the line from `at`.
    pub(super) fn is_without_text(&self, at: usize) -> bool {
        self.list[at..]
            .iter()
            .take_while(|glyph| at == 0 || break_of(glyph.character).is_none())
            .all(|glyph| glyph.character == ' ')
    }

    /// Tells that the first run is the number of the paragraph, which stands
    /// a share of its width left of the indent.
    pub(super) fn set_label(&mut self, share: f64) {
        self.label = self.list.iter().take_while(|glyph| glyph.run == 0).count();
        let count = self
            .list
            .iter()
            .take_while(|glyph| glyph.run == 0 && !is_space(glyph.character))
            .count();
        self.back = share * self.width(0..count);
    }

    /// Whether a line from `from` is the first of its paragraph, with at most
    /// page breaks before it.
    pub(super) fn is_first(&self, from: usize) -> bool {
        let breaks = |glyph: &Glyph| break_of(glyph.character) == Some(LineEnd::Page);
        self.list[..from].iter().all(breaks)
    }

    /// Where a line from `from` starts, from its indent.
    pub(super) fn line_start(&self, from: usize) -> f64 {
        if from == 0 { -self.back } else { 0.0 }
    }

    /// The line that starts at `from`, and where the next one does.
    pub(super) fn line(&self, from: usize, room: &LineRoom<'_>) -> (Line, usize) {
        let mut cursor = self.line_start(from) + self.edge(from);
        let mut limit = room.width.max(1.0) + SLACK;
        // Where the line may end, and where the next one then starts.
        let mut chance = None::<(usize, usize)>;
        // Where the text of the line would end there.
        let (mut reached, mut spaced) = (cursor, cursor);
        // No line ends between a number and its text.
        let label = if from == 0 { self.label } else { 0 };
        let mut index = from;
        // Where the text after the last tab starts, whose spaces alone may
        // be set closer.
        let mut tabbed = (from, 0.0);
        let line = |end: usize, kind: LineEnd| Line {
            range: from..end,
            end: kind,
            first: self.is_first(from),
        };
        while let Some(&glyph) = self.list.get(index) {
            if let Some(kind) = break_of(glyph.character) {
                return (line(index, kind), index + 1);
            }
            if is_tab(glyph.character) {
                let (width, stop) = self.tab(index, cursor, room);
                if cursor + width > limit && index > from && stop.is_none() {
                    return (line(index, LineEnd::Full), index);
                }
                if let Some(stop) = stop {
                    limit = limit.max(stop + SLACK);
                }
                cursor += width;
                // A word that does not fit takes the tab before it along.
                let start = if index > from { index } else { index + 1 };
                index += 1;
                tabbed = (index, cursor);
                chance = (index > label).then_some((start, start));
                continue;
            }
            if is_space(glyph.character) {
                // Spaces at the end of a line take no room.
                if index == from || !is_space(self.list[index - 1].character) {
                    spaced = cursor;
                }
                // The edge of a box can come before a space as well.
                cursor += glyph.width + if index > from { self.seam(index) } else { 0.0 };
                index += 1;
                if index > label && !self.in_bracket(from, index) {
                    chance = Some((index, index));
                }
                continue;
            }
            if index > from && is_space(self.list[index - 1].character) {
                reached = spaced;
            } else if index > from && self.may_break(from, index) {
                chance = Some((index, index));
                reached = cursor;
            }
            let seam = if index > from { self.seam(index) } else { 0.0 };
            // Characters that fill the em fill a line exactly, to the twentieth
            // of a point that its room is rounded to, and a hair more.
            let slack = if is_cjk(glyph.character) { 0.06 } else { 0.0 };
            if cursor + seam + glyph.width + self.edge(index) > limit + slack
                && index > from
                && !(room.hangs
                    && (hangs(glyph.character)
                        || (room.hangs_latin && matches!(glyph.character, ',' | '.')))
                    && (cursor <= limit
                        || (room.squeezes
                            && self.squeezed(from, index - 1, cursor - limit, f64::INFINITY))))
                && !(room.squeezes
                    && self.squeezed(
                        from,
                        index,
                        cursor + seam + glyph.width - limit,
                        limit - reached + self.tightened(index),
                    ))
            {
                let chance = chance.filter(|(end, _)| *end > from);
                if let Some(most) = room.narrows
                    && let Some((end, _)) = chance.filter(|(end, _)| *end > tabbed.0)
                    && let Some(end) =
                        self.narrowed(tabbed.0, end, index, (room.width - tabbed.1, most))
                {
                    return match self.list.get(end).map(|glyph| break_of(glyph.character)) {
                        Some(Some(kind)) => (line(end, kind), end + 1),
                        Some(None) => (line(end, LineEnd::Full), end),
                        None => (line(end, LineEnd::Paragraph), end),
                    };
                }
                // A number that fits nowhere loses its sign first.
                let (end, next) = chance.unwrap_or_else(|| {
                    let end = (from + 1..index)
                        .rev()
                        .find(|&end| self.list[end - 1].character == '-')
                        .unwrap_or(index);
                    (end, end)
                });
                return (line(end, LineEnd::Full), next);
            }
            cursor += seam + glyph.width;
            index += 1;
        }
        (line(index, LineEnd::Paragraph), index)
    }

    /// Whether nothing but wide spaces stands between an opening bracket and
    /// the glyph at `index`: as `（　　）`, they stay on one line.
    fn in_bracket(&self, from: usize, index: usize) -> bool {
        self.list[from..index]
            .iter()
            .rev()
            .find(|glyph| glyph.character != '\u{3000}')
            .is_some_and(|glyph| opens(glyph.character))
    }

    /// Whether a line from `from` may end before the glyph at `index`, which
    /// is not a space.
    fn may_break(&self, from: usize, index: usize) -> bool {
        let (last, next) = (&self.list[index - 1], &self.list[index]);
        if last.is_equation || next.is_equation {
            // Between the pieces of one, but not before the full stop after it.
            return last.is_equation && next.is_equation;
        }
        let (before, character) = (last.character, next.character);
        !is_space(before)
            && (word_breaks_between(before, character, self.strict)
                || before == OBJECT
                || character == OBJECT
                || before == '\u{ad}'
                || before == '\u{200b}'
                || (matches!(before, '–' | '—')
                    && index > from + 1
                    && (character.is_alphanumeric()
                        || matches!(character, '«' | '“' | '(' | '\u{a0}')))
                || (before == '-'
                    && (character == '-'
                        || character.is_alphabetic()
                        || matches!(character, '«' | '“' | '(')
                        // Not the sign of a number.
                        || (character.is_numeric()
                            && index > from + 1
                            && !is_space(self.list[index - 2].character)))))
    }

    /// The width of the piece from `from` that no line may end in.
    pub(super) fn word_from(&self, from: usize) -> f64 {
        let count = (from..self.list.len())
            .take_while(|&index| {
                let character = self.list[index].character;
                break_of(character).is_none()
                    && !is_tab(character)
                    && !is_space(character)
                    && (index == from || !self.may_break(from, index))
            })
            .count();
        self.width(from..from + count)
    }

    /// The width of the longest piece that no line may end in, with `first`
    /// before the first one.
    pub(super) fn widest_word(&self, first: f64) -> f64 {
        let (mut widest, mut width, mut from) = (0.0f64, first, 0usize);
        for (index, glyph) in self.list.iter().enumerate() {
            let ends = break_of(glyph.character).is_some()
                || is_tab(glyph.character)
                || is_space(glyph.character);
            if ends || (index > from && self.may_break(from, index)) {
                widest = widest.max(width);
                width = 0.0;
                from = index;
            }
            if ends {
                from = index + 1;
            } else if glyph.width < RULE_WIDTH {
                width += if index > from { self.seam(index) } else { 0.0 } + glyph.width;
            }
        }
        widest.max(width)
    }

    /// How much narrower than its font has it the glyph at `index` is.
    fn tightened(&self, index: usize) -> f64 {
        let glyph = self.list[index];
        let natural = self.runs[glyph.run].measure().natural(glyph.character);
        (natural - glyph.width).max(0.0)
    }

    /// Whether a line takes the glyph at `index` too, `over` past its end, by
    /// setting its punctuation closer. Word takes up to three tenths of an em
    /// from each mark, and all of its empty half where the glyph may not
    /// start a line, but no more than twice the `room` that would be left
    /// over were the line to end before.
    fn squeezed(&self, from: usize, index: usize, over: f64, room: f64) -> bool {
        let share = if closes(self.list[index].character) {
            0.5
        } else {
            0.3
        };
        let spare = self.list[from..=index]
            .iter()
            .filter(|glyph| {
                is_squeezable(glyph.character)
                    && glyph.width >= self.runs[glyph.run].font_size * 0.75
            })
            .map(|glyph| self.runs[glyph.run].font_size * share)
            .sum::<f64>();
        // The room between Japanese and Latin letters halves.
        let seams = (from + 1..=index)
            .filter(|index| {
                let run = &self.runs[self.list[index - 1].run];
                stand_apart(
                    self.list[index - 1].character,
                    self.list[*index].character,
                    run.apart,
                )
            })
            .map(|index| self.runs[self.list[index].run].font_size * SEAM / 2.0)
            .sum::<f64>();
        over <= spare + seams && over <= room * 2.0
    }

    /// Where a justified line ends that takes the word around `index` too,
    /// which passes its end, by setting its spaces closer. Word does so where
    /// they lose no more than `most` of their width, and where they would gain
    /// twice as much at least were the word to go to the next line, which
    /// starts at `end`.
    fn narrowed(
        &self,
        from: usize,
        end: usize,
        index: usize,
        (width, most): (f64, f64),
    ) -> Option<usize> {
        let space = |glyph: &Glyph| glyph.character == ' ';
        let spaces = |glyphs: &[Glyph]| {
            glyphs
                .iter()
                .filter(|glyph| space(glyph))
                .map(|glyph| glyph.width)
                .sum::<f64>()
                // No spaces add up to -0.
                .max(0.0)
        };
        let trimmed = |end: usize| {
            let glyphs = &self.list[from..end];
            let last = glyphs.iter().rposition(|glyph| !space(glyph));
            from..from + last.map_or(0, |last| last + 1)
        };
        let word_end = (index + 1..self.list.len())
            .find(|&next| {
                let after = self.list[next].character;
                is_space(after)
                    || matches!(after, PAGE_BREAK | COLUMN_BREAK | OBJECT)
                    || (self.list[next - 1].character != '\u{ad}' && self.may_break(from, next))
            })
            .unwrap_or(self.list.len());
        let (short, long) = (trimmed(end), trimmed(word_end));
        let glyphs = &self.list[long.clone()];
        if glyphs.iter().any(|glyph| is_tab(glyph.character)) {
            return None;
        }
        let loss = (self.width(long) - width) / spaces(glyphs);
        let gain = (width - self.width(short.clone())) / spaces(&self.list[short]);
        // `gain` is infinite for a line of one word.
        if !((0.0..=most + 0.0001).contains(&loss) && gain >= loss * 1.998) {
            return None;
        }
        Some(
            (word_end..self.list.len())
                .find(|&next| !space(&self.list[next]))
                .unwrap_or(self.list.len()),
        )
    }

    /// How wide the tab at `index` is, and, where it leads to a stop that
    /// the text ends at, that stop from the start of the line.
    fn tab(&self, index: usize, cursor: f64, room: &LineRoom<'_>) -> (f64, Option<f64>) {
        // `tabs` more that follow at once have no room of their own.
        let following = |tabs: usize| -> f64 {
            let count = self.list[index + 1 + tabs..]
                .iter()
                .take_while(|glyph| !is_tab(glyph.character) && break_of(glyph.character).is_none())
                .count();
            let mut end = index + 1 + tabs + count;
            // Spaces at the end of a line stand past the stop.
            if !self
                .list
                .get(end)
                .is_some_and(|glyph| is_tab(glyph.character))
            {
                while end > index + 1 + tabs && is_space(self.list[end - 1].character) {
                    end -= 1;
                }
            }
            self.width(index + 1 + tabs..end)
        };
        let mut more = 0;
        let (stop, kind) = match self.list[index].character {
            CENTER_TAB => (room.width / 2.0, TabKind::Center),
            RIGHT_TAB => (room.width, TabKind::Right),
            _ => {
                let Some((stops, hanging, step)) = room.tabs else {
                    return (self.list[index].width, None);
                };
                let (stop, kind, _) = next_tab_stop(
                    room.start + cursor,
                    (0.0, room.margin),
                    stops,
                    hanging,
                    step,
                    index + 1 == self.label,
                );
                if room.passes
                    && kind == TabKind::Left
                    && stop > room.start + room.width + 0.01
                    && stops
                        .iter()
                        .any(|own| own.kind == kind && own.position == stop)
                {
                    let stop = stop - room.start;
                    return (stop - cursor, Some(stop + following(0)));
                }
                // Behind the last stop, a tab that would lead past the margin
                // leaves the text where the stop before it has it end.
                if kind == TabKind::Right {
                    let (next, _, _) =
                        next_tab_stop(stop, (0.0, room.margin), stops, hanging, step, false);
                    if next > room.margin + 0.01 {
                        more = self.list[index + 1..]
                            .iter()
                            .take_while(|glyph| is_tab(glyph.character))
                            .count();
                    }
                }
                (stop - room.start, kind)
            }
        };
        let text = match kind {
            TabKind::Left | TabKind::Clear => 0.0,
            TabKind::Center => following(0) / 2.0,
            // Text that has no room before the stop takes the last of them to
            // the next line.
            TabKind::Right if following(more) > stop - room.start - cursor => following(0),
            TabKind::Right | TabKind::Decimal => following(more),
        };
        let held = matches!(kind, TabKind::Right | TabKind::Center | TabKind::Decimal);
        (
            (stop - text - cursor).max(0.0),
            held.then_some(stop + if kind == TabKind::Center { text } else { 0.0 }),
        )
    }

    /// Where the text goes on after a line that ends at an object: the tabs
    /// that stop before `to`, on the other side of it, are used up. Word lets
    /// them run on under the object.
    pub(super) fn past_tabs(
        &self,
        line: &Line,
        next: usize,
        room: &LineRoom<'_>,
        to: f64,
    ) -> usize {
        let mut cursor = self.line_start(line.range.start);
        for index in line.range.start..next {
            cursor += if is_tab(self.list[index].character) {
                self.tab(index, cursor, room).0
            } else {
                self.list[index].width
            };
        }
        let mut index = next;
        while self
            .list
            .get(index)
            .is_some_and(|glyph| is_tab(glyph.character))
        {
            let (width, held) = self.tab(index, cursor, room);
            if held.is_some() || width <= 0.0 || room.start + cursor + width > to {
                break;
            }
            cursor += width;
            index += 1;
        }
        index
    }

    /// The runs of a line. Spaces where the text wrapped are left out.
    pub(super) fn runs(&self, line: &Line) -> Vec<Run> {
        let mut glyphs = &self.list[line.range.clone()];
        let mut start = line.range.start;
        if matches!(line.end, LineEnd::Full) {
            while let Some((last, rest)) = glyphs.split_last()
                && is_space(last.character)
                && !is_tab(last.character)
            {
                glyphs = rest;
            }
        }
        if !line.first
            && line.range.start > 0
            && !matches!(
                self.list[line.range.start - 1].character,
                '\n' | CLEAR_BREAK | CLEAR_LEFT_BREAK | CLEAR_RIGHT_BREAK
            )
        {
            while let Some((first, rest)) = glyphs.split_first()
                && first.character == ' '
            {
                glyphs = rest;
                start += 1;
            }
        }
        let mut runs = Vec::<Run>::new();
        let mut last = usize::MAX;
        for (index, glyph) in (start..).zip(glyphs) {
            if glyph.run != last {
                last = glyph.run;
                let next = &self.runs[glyph.run];
                if !runs
                    .last()
                    .is_some_and(|run| run.object.is_none() && next.same_look(run))
                {
                    if index > start
                        && let Some(run) = runs.last_mut()
                    {
                        run.seam = self.seam(index);
                        if self.shares_em(index) {
                            run.seam -= run.font_size * 0.5;
                        }
                    }
                    runs.push(next.clone());
                }
            }
            if let Some(run) = runs.last_mut() {
                run.text.push(glyph.character);
                if self.runs[glyph.run].compressed {
                    run.compressed = true;
                }
            }
        }
        runs
    }

    /// The runs whose characters a line holds, or, for an empty one, the run
    /// at which it stands.
    pub(super) fn heights<'a>(
        &'a self,
        line: &'a Line,
    ) -> impl Iterator<Item = (&'a Run, char)> + 'a {
        let mut last = (usize::MAX, false, false, false);
        let runs = &self.runs;
        self.list[line.range.clone()]
            .iter()
            // A space in another font does not make its line taller.
            .filter(|glyph| glyph.character != ' ')
            .filter(move |glyph| {
                let key = (
                    glyph.run,
                    runs[glyph.run].fonts.draws_east_asian(glyph.character),
                    is_tab(glyph.character),
                    arabic::is_letter(glyph.character),
                );
                std::mem::replace(&mut last, key) != key
            })
            .map(|glyph| (&self.runs[glyph.run], glyph.character))
    }

    /// The horizontal line that stands on a line.
    pub(super) fn rule_on<'a>(&self, line: &Line, objects: &'a [Object]) -> Option<&'a Object> {
        self.list[line.range.clone()]
            .iter()
            .filter_map(|glyph| self.runs[glyph.run].object)
            .find_map(|(index, _)| {
                objects
                    .get(index)
                    .filter(|object| matches!(object.content, Content::Rule(_)))
            })
    }

    /// The run at a place in the text, for the height of an empty line.
    pub(super) fn run_at(&self, line: &Line) -> Option<&Run> {
        // The break that ends a line without text makes it as tall as it is.
        let index = if line.end == LineEnd::Full {
            line.range.start
        } else {
            line.range.end
        };
        let glyph = self.list.get(index).or_else(|| self.list.last())?;
        self.runs.get(glyph.run)
    }
}

/// What parts Japanese and Chinese from Latin text, in ems.
const SEAM: f64 = 0.25;

/// A kana or a kanji.
fn is_ideograph(character: char) -> bool {
    matches!(character,
        '\u{3041}'..='\u{3096}'
        | '\u{30a1}'..='\u{30fa}'
        | '\u{3005}'..='\u{3007}'
        | '\u{3400}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{3ffff}')
}

/// Whether one of two neighbours is a kana or a kanji and the other a Latin
/// letter or a digit that it stands `apart` from.
fn stand_apart(before: char, after: char, (letters, digits): (bool, bool)) -> bool {
    let other = match (is_ideograph(before), is_ideograph(after)) {
        (true, false) => after,
        (false, true) => before,
        _ => return false,
    };
    if other.is_ascii_digit() {
        digits
    } else {
        letters && other < '\u{530}' && other.is_alphabetic()
    }
}

fn has_seam(run: &Run) -> bool {
    run.text
        .chars()
        .zip(run.text.chars().skip(1))
        .any(|(before, after)| stand_apart(before, after, run.apart))
}

/// Space that a line may end at.
fn is_space(character: char) -> bool {
    character.is_whitespace()
        && !matches!(character, '\u{a0}' | '\u{2007}' | '\u{2009}' | '\u{202f}')
}

/// How a character that breaks a line ends it.
fn break_of(character: char) -> Option<LineEnd> {
    match character {
        '\n' => Some(LineEnd::Break),
        CLEAR_BREAK => Some(LineEnd::Clear(None)),
        CLEAR_LEFT_BREAK => Some(LineEnd::Clear(Some(Beside::Left))),
        CLEAR_RIGHT_BREAK => Some(LineEnd::Clear(Some(Beside::Right))),
        PAGE_BREAK => Some(LineEnd::Page),
        COLUMN_BREAK => Some(LineEnd::Column),
        _ => None,
    }
}

pub(super) fn is_tab(character: char) -> bool {
    matches!(character, '\t' | CENTER_TAB | RIGHT_TAB)
}

pub(super) fn closes(character: char) -> bool {
    matches!(
        character,
        '、' | '。' | '，' | '．' | '」' | '』' | '）' | '】' | '〕' | '］' | '｝' | '〉' | '》'
    )
}

/// A full-width mark that leaves half of its em empty.
fn is_squeezable(character: char) -> bool {
    closes(character) || opens(character) || character == '・'
}

pub(super) fn opens(character: char) -> bool {
    matches!(
        character,
        '「' | '『' | '（' | '【' | '〔' | '［' | '｛' | '〈' | '《'
    )
}

/// How tall a line set in runs of these natural heights is under `spacing`,
/// and how far below its top the baseline sits. A multiple adds its room
/// below the text, or takes as much off above it as below; an exact or
/// minimum height adds it above.
pub(super) fn line_metrics(
    spacing: LineSpacing,
    (natural, ascent): (f64, f64),
    grid: Option<f64>,
) -> (f64, f64) {
    // At least nothing leaves the line its own height on a grid too.
    let grid = grid.filter(|_| !matches!(spacing, LineSpacing::AtLeast(..=0.0)));
    if let (Some(pitch), LineSpacing::Multiple(_) | LineSpacing::AtLeast(_)) = (grid, spacing) {
        // The line takes as many lines of the grid as it needs, times its
        // spacing, with the text in the middle.
        let (multiple, natural_height) = match spacing {
            LineSpacing::Multiple(multiple) => (multiple, natural),
            LineSpacing::AtLeast(minimum) => (1.0, natural.max(minimum)),
            LineSpacing::Exact(height) => (1.0, height),
        };
        let lines = ((natural_height - 0.01) / pitch).ceil().max(1.0) * pitch;
        let height = lines.max(pitch * multiple);
        return (height, ascent + (height - natural) / 2.0);
    }
    match spacing {
        LineSpacing::Multiple(multiple) => (natural * multiple, ascent * multiple.min(1.0)),
        LineSpacing::AtLeast(minimum) => {
            let height = natural.max(minimum);
            (height, ascent + (height - natural))
        }
        LineSpacing::Exact(height) => (height, height * EXACT_LINE_ASCENT),
    }
}

/// One piece of a line between tab characters or objects, placed on the line.
pub(super) struct LineSegment {
    pub(super) x: f64,
    pub(super) anchor: TextAnchor,
    pub(super) runs: Vec<Run>,
    /// A tab leader running from `start` to `end` before this piece.
    pub(super) leader: Option<(f64, f64, TabLeader, Paint)>,
}

/// Opens each piece of a right-to-left line with RIGHT-TO-LEFT EMBEDDING and
/// closes it with POP DIRECTIONAL FORMATTING. SVG text runs left to right
/// unless told otherwise, so without them the full stop of an Arabic
/// sentence, and the brackets around a Latin word in it, land on the wrong
/// side. The marks keep `text-anchor` on the physical side, which the SVG
/// `direction` property would turn around in browsers but not in resvg.
pub(super) fn embed_right_to_left(segments: &mut [LineSegment]) {
    for segment in segments {
        if let Some(first) = segment.runs.first_mut() {
            first.text.insert(0, '\u{202b}');
        }
        if let Some(last) = segment.runs.last_mut() {
            last.text.push('\u{202c}');
        }
    }
}

pub(super) fn runs_width(runs: &[Run]) -> f64 {
    runs.iter().map(run_width).sum()
}

pub(super) fn run_width(run: &Run) -> f64 {
    if let Some((_, width)) = run.object {
        return width;
    }
    character_widths(run).into_iter().sum()
}

/// The width of a character where the section's character grid adds `extra`
/// to what fills an em and to narrower characters: letters, and everything
/// but kanji in a proportional Japanese font. `w:snapToGrid` of the paragraph
/// makes no difference to it.
fn on_grid(width: f64, character: char, measure: &Measure, extra: (f64, f64)) -> f64 {
    if extra == (0.0, 0.0) || width <= 0.0 {
        return width;
    }
    let extra = if measure.is_full_width(character) {
        extra.0
    } else {
        extra.1
    };
    (width + extra).max(0.0)
}

/// The width of each character of a run on its line.
pub(super) fn character_widths(run: &Run) -> Vec<f64> {
    let measure = run.measure();
    if let Some(ruby) = &run.ruby {
        // One character stands in the text for all of it.
        let natural = |run: &Run| run.look.spacing.unwrap_or(0.0);
        let spread = natural(run) - ruby.base.first().map_or(0.0, natural);
        let grows = run
            .text
            .chars()
            .next()
            .is_some_and(|character| takes_gap(run, character));
        let gap = if grows { run.gap } else { 0.0 };
        return vec![ruby.width() + spread + gap + run.seam];
    }
    let mut widths = (run.text.chars())
        .zip(measure.joined(&run.text))
        .map(|(character, shape)| {
            let width = measure.advance(shape);
            let width = on_grid(width, character, &measure, run.grid_space);
            let width = if run.gap != 0.0 && takes_gap(run, character) {
                width + run.gap
            } else {
                width
            };
            if run.squeeze != 0.0 && is_squeezable(character) {
                width - run.squeeze
            } else {
                width
            }
        })
        .collect::<Vec<_>>();
    for (index, (first, second)) in run.text.chars().zip(run.text.chars().skip(1)).enumerate() {
        widths[index] += measure.between(first, second);
    }
    if run.apart != (false, false) {
        let mut before = None;
        for (index, after) in run.text.chars().enumerate() {
            if before.is_some_and(|before| stand_apart(before, after, run.apart)) {
                widths[index - 1] += run.font_size * SEAM - run.closer;
            }
            before = Some(after);
        }
    }
    if let Some(last) = widths.last_mut() {
        *last += run.seam;
    }
    if run.closes_up {
        let characters = run.text.chars().collect::<Vec<_>>();
        for index in 1..characters.len() {
            if widths[index - 1] >= run.font_size * 0.9
                && run
                    .pairs()
                    .share_em(characters[index - 1], characters[index])
            {
                widths[index - 1] -= run.font_size * 0.5;
            }
        }
    }
    widths
}

fn split_runs_at_tabs(runs: Vec<Run>) -> Vec<(char, Vec<Run>)> {
    let mut pieces = vec![('\0', Vec::new())];
    for run in runs {
        if run.object.is_some() {
            if let Some((_, piece)) = pieces.last_mut() {
                piece.push(run);
            }
            continue;
        }
        let mut text = String::new();
        for character in run.text.chars() {
            if is_tab(character) {
                if !text.is_empty()
                    && let Some((_, piece)) = pieces.last_mut()
                {
                    piece.push(run.with_text(std::mem::take(&mut text)));
                }
                pieces.push((character, Vec::new()));
            } else {
                text.push(character);
            }
        }
        if !text.is_empty()
            && let Some((_, piece)) = pieces.last_mut()
        {
            let mut last = run.with_text(text);
            last.seam = run.seam;
            piece.push(last);
        }
    }
    pieces
}

/// The first tab stop after `cursor`: a custom stop, the implicit stop a
/// hanging indent gives the first line, or the next default stop past the
/// last custom one. Positions are absolute; `origin` is where `w:pos` and
/// the default stops are measured from; `margin`
/// is where the text ends on the right.
fn next_tab_stop(
    cursor: f64,
    (origin, margin): (f64, f64),
    stops: &[TabStop],
    hanging: Option<HangingStop>,
    default_tab: f64,
    after_number: bool,
) -> (f64, TabKind, TabLeader) {
    const EPSILON: f64 = 0.1;
    // The number of a list item may reach right up to a stop.
    let least = if after_number { -0.002 } else { EPSILON };
    let step = default_tab.max(1.0);
    let custom = stops.iter().filter(|stop| stop.kind != TabKind::Clear);
    let mut best = custom
        .clone()
        .map(|stop| (origin + stop.position, stop.kind, stop.leader))
        .filter(|(position, _, _)| *position > cursor + least)
        .min_by(|left, right| left.0.total_cmp(&right.0));
    if let Some(HangingStop {
        position: hanging,
        after_steps,
    }) = hanging
        // One twip is enough.
        && hanging > cursor + 0.01
        && best.as_ref().is_none_or(|(position, kind, _)| {
            // A right stop in the same place leaves no room for the text.
            hanging < *position || (*kind == TabKind::Right && hanging < position + EPSILON)
        })
    {
        let next = if after_steps && best.is_none() {
            origin + (((cursor - origin + EPSILON) / step).floor() + 1.0) * step
        } else {
            hanging
        };
        best = Some((hanging.min(next), TabKind::Left, TabLeader::None));
    }
    if let Some((stop, kind, leader)) = best {
        let stop = if kind == TabKind::Right {
            stop.min(margin)
        } else {
            stop
        };
        return (stop, kind, leader);
    }
    let last_custom = custom
        .map(|stop| origin + stop.position)
        .fold(cursor, f64::max);
    let steps = ((last_custom - origin) / step + EPSILON / step).floor() + 1.0;
    (origin + steps * step, TabKind::Left, TabLeader::None)
}

/// Where a line goes: its anchor and the stops of its tabs.
impl LineSegment {
    /// Puts the piece as far from the right of a line as it is from the left
    /// now. `across` is the sum of the places of the two ends.
    pub(super) fn mirror(&mut self, across: f64) {
        self.x = across - self.x;
        self.anchor = match self.anchor {
            TextAnchor::Start => TextAnchor::End,
            TextAnchor::Middle => TextAnchor::Middle,
            TextAnchor::End => TextAnchor::Start,
        };
        if let Some((start, end, _, _)) = &mut self.leader {
            (*start, *end) = (across - *end, across - *start);
        }
    }
}

pub(super) struct LinePlace<'a> {
    pub(super) x: f64,
    pub(super) anchor: TextAnchor,
    /// Where a line that is moved to the middle or the right starts before
    /// that. `None` leaves its tabs as spaces.
    pub(super) start: Option<f64>,
    /// The left and right ends of the line's room.
    pub(super) span: (f64, f64),
    /// Where tab stops are measured from.
    pub(super) origin: f64,
    /// The right margin.
    pub(super) margin: f64,
    pub(super) stops: &'a [TabStop],
    pub(super) hanging: Option<HangingStop>,
    pub(super) default_tab: f64,
}

/// Lays out one wrapped line, moving each piece after a tab character to
/// its tab stop. A line in the middle or at the right is laid out from the
/// left with its tabs, and then moved as a whole.
pub(super) fn place_line(runs: Vec<Run>, place: &LinePlace<'_>) -> Vec<LineSegment> {
    let tabbed = runs.iter().any(|run| run.text.contains(is_tab));
    let share = match place.anchor {
        TextAnchor::Start => 0.0,
        TextAnchor::Middle => 0.5,
        TextAnchor::End => 1.0,
    };
    // Spaces at its end do not move a line in the middle or at the right, nor
    // one of right-to-left text, which ends at the left.
    let ends = trailing_spaces(&runs)
        * match place.start {
            Some(_) => share,
            None => share - 1.0,
        };
    if !tabbed || (share > 0.0 && place.start.is_none()) {
        let runs = runs
            .into_iter()
            .map(|mut run| {
                if run.text.contains(is_tab) {
                    run.text = run.text.replace(is_tab, " ");
                }
                run
            })
            .collect::<Vec<_>>();
        let (before, after) = box_edges(&runs);
        // A line that is wider than its room, as with a large picture, starts
        // at the left all the same.
        if let Some(start) = place.start.filter(|_| share > 0.0)
            && runs.iter().any(|run| run.object.is_some())
            && place.x + ends - share * (before + runs_width(&runs) + after) < start
        {
            return split_at_objects(LineSegment {
                x: start + before,
                anchor: TextAnchor::Start,
                runs,
                leader: None,
            });
        }
        return split_at_objects(LineSegment {
            x: place.x + between_edges(place.anchor, before, after) + ends,
            anchor: place.anchor,
            runs,
            leader: None,
        });
    }
    let mut pieces = split_runs_at_tabs(runs).into_iter().peekable();
    let mut segments = Vec::new();
    let start = place.start.filter(|_| share > 0.0).unwrap_or(place.x);
    let mut cursor = start;
    let mut after_number = false;
    let mut last_fill = Paint::solid("#000000");
    if let Some((_, first)) = pieces.next()
        && !first.is_empty()
    {
        let (before, after) = box_edges(&first);
        cursor += before + runs_width(&first) + after;
        after_number = first.iter().all(|run| run.is_number);
        last_fill = first.last().map_or(last_fill, |run| run.fill.clone());
        segments.push(LineSegment {
            x: start + before,
            anchor: TextAnchor::Start,
            runs: first,
            leader: None,
        });
    }
    while let Some((tab, mut piece)) = pieces.next() {
        let (stop, kind, leader) = match tab {
            CENTER_TAB => (
                (place.span.0 + place.span.1) / 2.0,
                TabKind::Center,
                TabLeader::None,
            ),
            RIGHT_TAB => (place.span.1, TabKind::Right, TabLeader::None),
            _ => next_tab_stop(
                cursor,
                (place.origin, place.margin),
                place.stops,
                place.hanging,
                place.default_tab,
                std::mem::take(&mut after_number),
            ),
        };
        // Tabs that would lead past the margin from there have no room.
        while kind == TabKind::Right
            && piece.is_empty()
            && pieces.peek().is_some()
            && !matches!(tab, CENTER_TAB | RIGHT_TAB)
            && next_tab_stop(
                stop,
                (place.origin, place.margin),
                place.stops,
                place.hanging,
                place.default_tab,
                false,
            )
            .0 > place.margin + 0.01
        {
            piece = pieces.next().map(|(_, piece)| piece).unwrap_or_default();
        }
        let (before, after) = box_edges(&piece);
        // Spaces at the end of the line stand past the stop, and at a stop on
        // the right or in the middle those before the next tab too.
        let spaces = if matches!(kind, TabKind::Right | TabKind::Center) || pieces.peek().is_none()
        {
            trailing_spaces(&piece)
        } else {
            0.0
        };
        let width = before + runs_width(&piece) + after - spaces;
        // Where the piece ends if the stop can be honoured; a right, centre or
        // decimal stop the text would overrun falls back to the cursor.
        let end = match kind {
            TabKind::Right => stop,
            TabKind::Center => stop + width / 2.0,
            TabKind::Decimal => {
                let text = piece
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>();
                let fraction = text.find('.').map_or(0.0, |index| {
                    piece
                        .first()
                        .map_or(0.0, |run| run.measure().text(&text[index..]))
                });
                stop + fraction
            }
            TabKind::Left | TabKind::Clear => stop + width,
        };
        // A stop that is honoured anchors the text there, so the renderer's
        // own glyph widths decide where it starts; the estimate only places
        // the leader and the cursor.
        let (end, x, anchor) = if end - width < cursor {
            (cursor + width, cursor, TextAnchor::Start)
        } else {
            match kind {
                TabKind::Right | TabKind::Decimal => (end, end + spaces, TextAnchor::End),
                TabKind::Center => (end, stop + spaces / 2.0, TextAnchor::Middle),
                TabKind::Left | TabKind::Clear => (end, stop, TextAnchor::Start),
            }
        };
        let text_start = end - width;
        let leader = (leader != TabLeader::None && text_start - cursor > 2.0)
            .then(|| (cursor, text_start, leader, last_fill.clone()));
        if let Some(run) = piece.last() {
            last_fill = run.fill.clone();
        }
        if !piece.is_empty() || leader.is_some() {
            segments.push(LineSegment {
                x: x + between_edges(anchor, before, after),
                anchor,
                runs: piece,
                leader,
            });
        }
        // What follows has to keep clear of those spaces.
        cursor = end + if pieces.peek().is_some() { spaces } else { 0.0 };
    }
    let shift = (place.span.1 - cursor) * share + ends;
    for segment in &mut segments {
        segment.x += shift;
        if let Some((from, to, _, _)) = &mut segment.leader {
            *from += shift;
            *to += shift;
        }
    }
    segments.into_iter().flat_map(split_at_objects).collect()
}

/// How wide the spaces are that a line with text ends in.
fn trailing_spaces(runs: &[Run]) -> f64 {
    let mut width = 0.0;
    for run in runs.iter().rev() {
        if run.object.is_some() || run.ruby.is_some() {
            return width;
        }
        let characters = run
            .text
            .chars()
            .rev()
            .zip(character_widths(run).into_iter().rev());
        for (character, space) in characters {
            if character != ' ' {
                return width;
            }
            width += space;
        }
    }
    0.0
}

/// Takes the line under the spaces at the end of a line of text away.
pub(super) fn without_last_underline(mut runs: Vec<Run>) -> Vec<Run> {
    if trailing_spaces(&runs) == 0.0 {
        return runs;
    }
    let mut spaces = Vec::new();
    while let Some(mut run) = runs.pop() {
        let length = run.text.trim_end_matches(' ').len();
        if length == 0 {
            run.underline = false;
            spaces.push(run);
            continue;
        }
        if run.underline && length < run.text.len() {
            let mut end = run.with_text(&run.text[length..]);
            end.underline = false;
            spaces.push(end);
            run.text.truncate(length);
        }
        runs.push(run);
        break;
    }
    runs.extend(spaces.into_iter().rev());
    runs
}

/// How wide the edges of the boxes are that the first and the last run of
/// some text stand in.
fn box_edges(runs: &[Run]) -> (f64, f64) {
    (
        runs.first().map_or(0.0, Run::edge),
        runs.last().map_or(0.0, Run::edge),
    )
}

/// How far text moves that has an edge of a box before and after it.
fn between_edges(anchor: TextAnchor, before: f64, after: f64) -> f64 {
    match anchor {
        TextAnchor::Start => before,
        TextAnchor::Middle => (before - after) / 2.0,
        TextAnchor::End => -after,
    }
}

/// Gives each object of a segment a segment of its own, at its left edge.
fn split_at_objects(segment: LineSegment) -> Vec<LineSegment> {
    if segment.runs.iter().all(|run| run.object.is_none()) {
        return vec![segment];
    }
    split_where(segment, |run| run.object.is_some())
}

/// Gives each run that stands `alone` a segment of its own, at its left edge.
fn split_where(segment: LineSegment, alone: impl Fn(&Run) -> bool) -> Vec<LineSegment> {
    let mut x = left_edge(&segment);
    let mut leader = segment.leader;
    let mut segments = Vec::<LineSegment>::new();
    for run in segment.runs {
        let width = run_width(&run);
        let joins = !alone(&run)
            && segments
                .last()
                .and_then(|segment| segment.runs.last())
                .is_some_and(|run| !alone(run));
        if joins && let Some(last) = segments.last_mut() {
            last.runs.push(run);
        } else {
            segments.push(LineSegment {
                x,
                anchor: TextAnchor::Start,
                runs: vec![run],
                leader: leader.take(),
            });
        }
        x += width;
    }
    segments
}

impl Ruby {
    fn width(&self) -> f64 {
        runs_width(&self.base).max(runs_width(&self.reading))
    }

    /// How far the reading reaches above the baseline of the text.
    pub(super) fn rise(&self) -> f64 {
        let ascent = |run: &Run| {
            let first = run.text.chars().next().unwrap_or(' ');
            run.line_height(run.fonts.draws_east_asian(first)).1
        };
        self.raise + self.reading.iter().map(ascent).fold(0.0, f64::max)
    }

    /// The text and its reading as they stand on a line, from `x` on.
    pub(super) fn segments(&self, x: f64) -> [LineSegment; 2] {
        let width = self.width();
        [&self.base, &self.reading].map(|runs| {
            let spare = width - runs_width(runs);
            #[allow(clippy::cast_precision_loss)]
            let count = runs
                .iter()
                .map(|run| run.text.chars().count())
                .sum::<usize>() as f64;
            let (before, between) = match self.align {
                RubyAlign::Spaces => (spare / count / 2.0, spare / count),
                RubyAlign::Letters if count > 1.0 => (0.0, spare / (count - 1.0)),
                RubyAlign::Left => (0.0, 0.0),
                RubyAlign::Right => (spare, 0.0),
                _ => (spare / 2.0, 0.0),
            };
            let mut runs = runs.clone();
            if between > 0.001 {
                for run in &mut runs {
                    run.look.spacing = Some(run.look.spacing.unwrap_or(0.0) + between);
                }
            }
            LineSegment {
                x: x + before,
                anchor: TextAnchor::Start,
                runs,
                leader: None,
            }
        })
    }
}

/// Parts a segment where text with a reading stands in it: each such run has
/// a segment of its own.
pub(super) fn split_at_rubies(segment: LineSegment) -> Vec<LineSegment> {
    if segment.runs.iter().all(|run| run.ruby.is_none()) {
        return vec![segment];
    }
    split_where(segment, |run| run.ruby.is_some())
}

pub(super) fn left_edge(segment: &LineSegment) -> f64 {
    match segment.anchor {
        TextAnchor::Start => segment.x,
        TextAnchor::Middle => segment.x - runs_width(&segment.runs) / 2.0,
        TextAnchor::End => segment.x - runs_width(&segment.runs),
    }
}

/// Sets the punctuation of a line that is not justified closer where the
/// text would be wider than its `room`.
pub(super) fn squeeze_into(segments: &mut [LineSegment], room: f64) {
    let [segment] = segments else {
        return;
    };
    let over = runs_width(&segment.runs) - room;
    #[allow(clippy::cast_precision_loss)]
    let marks = segment
        .runs
        .iter()
        .flat_map(|run| run.text.chars())
        .filter(|character| is_squeezable(*character))
        .count() as f64;
    let size = segment.runs.last().map_or(0.0, |run| run.font_size);
    if over > 0.01 && over <= marks * size * 0.5 {
        for run in &mut segment.runs {
            run.squeeze = over / marks;
        }
    }
}

/// Makes a line end at `end`, as `w:jc="both"` does: the spaces share the
/// difference and, in a line of Japanese, the gaps after its characters too.
/// The last line of a paragraph is only ever made shorter.
pub(super) fn justify(
    segments: &mut [LineSegment],
    (end, backwards): (f64, bool),
    last: bool,
    squeezes: bool,
) {
    let after_tab = segments.len() > 1;
    let Some(segment) = segments.last_mut() else {
        return;
    };
    if after_tab && segment.runs.iter().any(|run| run.object.is_some()) {
        return;
    }
    let room = match segment.anchor {
        TextAnchor::Start => end - segment.x,
        // Right-to-left text starts at the right. Any other that ends at a
        // place stands at a tab stop.
        TextAnchor::End if !after_tab && backwards => segment.x - end,
        _ => return,
    };
    let missing = room - runs_width(&segment.runs) - box_edges(&segment.runs).1;
    if missing.abs() < 0.01 || (last && missing > 0.0) {
        return;
    }
    let characters = segment
        .runs
        .iter()
        .flat_map(|run| run.text.chars().map(move |character| (run, character)))
        .collect::<Vec<_>>();
    #[allow(clippy::cast_precision_loss)]
    let marks = characters
        .iter()
        .filter(|(_, character)| is_squeezable(*character))
        .count() as f64;
    let size = segment.runs.last().map_or(0.0, |run| run.font_size);
    #[allow(clippy::cast_precision_loss)]
    let seams = segment.runs.iter().map(seams).sum::<usize>() as f64;
    // What the marks can give, and the room between Japanese and Latin.
    let (from_marks, from_seams) = (marks * size * 0.5, seams * size * SEAM / 2.0);
    if squeezes && missing < 0.0 && -missing <= from_marks + from_seams + 0.01 {
        let share = -missing / (from_marks + from_seams);
        for run in &mut segment.runs {
            run.squeeze = size * 0.5 * share;
            run.closer = size * SEAM / 2.0 * share;
            if ends_apart(run) {
                run.seam -= run.closer;
            }
        }
        return;
    }
    let count = characters.len().saturating_sub(1);
    let gaps = characters[..count]
        .iter()
        .filter(|(run, character)| takes_gap(run, *character))
        .count();
    if gaps == 0 {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let gap = missing / gaps as f64;
    for run in &mut segment.runs {
        run.gap = gap;
    }
}

/// How often Japanese and Latin letters meet in a run and at its end.
fn seams(run: &Run) -> usize {
    let within = run
        .text
        .chars()
        .zip(run.text.chars().skip(1))
        .filter(|(before, after)| stand_apart(*before, *after, run.apart))
        .count();
    within + usize::from(ends_apart(run))
}

/// Whether the run ends with the room of such a place.
fn ends_apart(run: &Run) -> bool {
    run.look.border.is_none() && run.seam > run.font_size * SEAM * 0.9
}

/// Whether a justified line grows after `character`: after a space and, in
/// Japanese and Chinese, after each character.
fn takes_gap(run: &Run, character: char) -> bool {
    character == ' '
        || (is_cjk(character) && !is_shared_symbol(character))
        || (run.fonts.prefers_east_asian == Some(true) && run.fonts.draws_east_asian(character))
}

/// Spreads the characters of a line over `width`, as `w:jc="distribute"`
/// does with names in a form.
pub(super) fn distribute(segments: &mut [LineSegment], width: f64) {
    let [segment] = segments else {
        return;
    };
    let natural = runs_width(&segment.runs);
    let count = segment
        .runs
        .iter()
        .map(|run| run.text.chars().count())
        .sum::<usize>();
    if count < 2 || natural >= width {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let gap = (width - natural) / (count - 1) as f64;
    for run in &mut segment.runs {
        let spacing = run.look.spacing.unwrap_or(0.0);
        run.look.spacing = Some(spacing + gap);
    }
}

/// The runs of a segment as the IR has them, for text that starts at `x` or,
/// for another anchor, is measured from there. The characters of a spaced
/// run each get a place of their own.
pub(super) fn text_runs(segment: &LineSegment) -> (f64, TextAnchor, Vec<TextRun>) {
    // Letters that are read from the right join and change places when they
    // are drawn, so they can't be put one by one.
    let backwards = segment
        .runs
        .iter()
        .any(|run| run.text.chars().any(reads_backwards));
    // Where one run is given its width, those beside it are too, so that each
    // can be written where it starts.
    let kept = (segment.runs.iter()).any(|run| run.measure().gives_width(&run.text))
        && (!backwards
            || segment.runs.len() == 1
            || (segment.runs.iter()).all(|run| is_all_backward(&run.text)));
    // Few of the fonts that stand in for others have Arabic letters, and
    // those of another font would run over the margin.
    let joined = |run: &Run| arabic::joins(&run.text);
    let kept = kept
        || ((segment.runs.iter()).any(joined)
            && (segment.runs.iter()).all(|run| !joined(run) || run.joins_as_known()));
    let spaced = !backwards
        && segment.runs.iter().any(|run| {
            run.measure().is_spaced()
            || run.look.half_spaces
            || (run.look.proportional_digits == Some(true)
                && run.text.contains(|character: char| character.is_ascii_digit()))
            || run.grid_space != (0.0, 0.0)
            || run.compressed
            || run.squeeze != 0.0
            || run.seam != 0.0
            || has_seam(run)
            // `word-spacing` would widen no-break spaces too, which Word
            // leaves as they are.
            || (run.gap != 0.0
                && run
                    .text
                    .chars()
                    .any(|character| takes_gap(run, character) != (character == ' ')
                        || character == '\u{a0}'))
        });
    // A run that is given its width as a whole loses what its spaces are wider
    // by: resvg shares that among its letters.
    let spread = kept
        && !backwards
        && (segment.runs.iter()).any(|run| run.gap != 0.0 && run.text.contains(' '));
    if !spaced
        && spread
        && (segment.runs.iter()).any(|run| run.measure().is_far_apart())
        && (segment.runs.iter()).all(|run| !(run.underline || run.line_through))
    {
        let runs = segment.runs.iter().flat_map(words).collect();
        return (left_edge(segment), TextAnchor::Start, runs);
    }
    let spaced = spaced || spread;
    if !spaced {
        let runs = segment
            .runs
            .iter()
            .map(|run| {
                let width = run_width(run);
                let mut text = run.clone().into_text_run();
                if run.gap != 0.0 && text.text.contains([' ', '\u{a0}']) {
                    text.word_spacing = gap(run);
                }
                if kept && width > 0.0 {
                    text.target_advance = Some(width);
                }
                text
            })
            .collect();
        return (segment.x, segment.anchor, runs);
    }
    let left = left_edge(segment);
    let mut x = left;
    let runs = segment
        .runs
        .iter()
        .map(|run| {
            let widths = character_widths(run);
            let mut text = run.clone().into_text_run();
            text.glyph_x_offsets = widths
                .into_iter()
                .map(|width| {
                    let origin = x;
                    x += width;
                    origin
                })
                .collect();
            text
        })
        .collect();
    (left, TextAnchor::Start, runs)
}

/// The words of a run and the spaces between them, each with its own width, so
/// that another font can be drawn narrower or wider in the place of its own.
fn words(run: &Run) -> Vec<TextRun> {
    let plain = run.clone().into_text_run();
    let mut words: Vec<TextRun> = Vec::new();
    let mut after_space = None;
    for (character, width) in run.text.chars().zip(character_widths(run)) {
        let space = character == ' ';
        if after_space != Some(space) {
            words.push(TextRun {
                text: String::new(),
                target_advance: Some(0.0),
                ..plain.clone()
            });
            after_space = Some(space);
        }
        if let Some(word) = words.last_mut() {
            word.text.push(character);
            word.target_advance = word.target_advance.map(|all| all + width);
        }
    }
    words
}

/// What `word-spacing` adds to each space and no-break space so that the run
/// grows as much as Word makes it grow by widening the spaces alone.
#[allow(clippy::cast_precision_loss)]
fn gap(run: &Run) -> f64 {
    let count = |space: char| run.text.chars().filter(|&other| other == space).count() as f64;
    let (spaces, kept) = (count(' '), count('\u{a0}'));
    run.gap * spaces / (spaces + kept).max(1.0)
}

/// Whether a letter is Hebrew, Arabic or of another script that is read from
/// the right.
fn reads_backwards(character: char) -> bool {
    matches!(character, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// Where a paragraph's lines start and how long they are.
pub(super) fn line_room<'a>(
    style: &'a ParagraphStyle,
    width: f64,
    first: bool,
    settings: &Settings,
) -> LineRoom<'a> {
    let left = style.left_indent.unwrap_or(0.0);
    let indent = if first {
        style.first_line_indent.unwrap_or(0.0)
    } else {
        0.0
    };
    let hangs = style.overflows != Some(false)
        && (style.justified.is_some()
            || (settings.compatibility_mode < 15 && !settings.compressed_punctuation));
    LineRoom {
        width: (width - indent).max(6.0),
        start: left + indent,
        margin: left + width + style.right_indent.unwrap_or(0.0),
        tabs: (!style.right_to_left()).then_some((
            style.tabs.as_slice(),
            (indent < 0.0).then(|| settings.hanging_stop(style, left)),
            settings.default_tab,
        )),
        hangs,
        hangs_latin: hangs && style.overflows == Some(true),
        squeezes: settings.squeezes_punctuation(style.justified),
        passes: settings.compatibility_mode < 15,
        narrows: match style.justified {
            Some(Justified::AllButLast) if settings.compatibility_mode >= 15 => Some(0.25),
            Some(Justified::All) => None,
            _ => settings.compresses_spaces().then_some(0.2),
        },
    }
}
