//! The text of a shape or a table cell: what each run looks like once its
//! styles are applied, where lines break, bullets and numbers, and where
//! every line stands.

use std::ops::{Deref, DerefMut};

use super::{
    GradientFill, MAX_PPTX_PARAGRAPH_LINES, PPTX_LINE_HEIGHT, PptxTextStyle,
    PresentationTextStyles, Shape, Spread, TabStops, TextSpacing, Theme, office_font_stack,
    rectangle_path,
};
use crate::ir::{Matrix, Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun};
use crate::ooxml::docx::format_list_number;
use crate::ooxml::font_metrics::{FontMetrics, before, east_asian_of, is_cjk, line_of, reach_of};
use crate::ooxml::line_break::{breaks_between, hangs};
use crate::ooxml::symbol_font::{drawn_as, symbol_font_bullet, symbol_font_text};
use crate::ooxml::vertical_text::stand_upright_in_shape;

/// The distance of the tab stops a paragraph does not set itself.
const DEFAULT_TAB: f64 = 72.0;

/// A run as the slide writes it. A size of 0, no paint and `None` stand for
/// what the paragraph's level, placeholder and theme give.
#[derive(Clone, Debug)]
pub(super) struct Run {
    text: TextRun,
    pub(super) gradient: GradientFill,
    /// `<a:latin>` and `<a:ea>`.
    pub(super) latin: Option<String>,
    pub(super) east_asian: Option<String>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    /// `<a:sym>`: the font of the codes from U+F020 to U+F0FF.
    pub(super) symbol_font: Option<String>,
    /// `cap`: `all` or `small`.
    pub(super) capitals: Option<String>,
    /// `baseline`: how far the run is raised, as a share of its size.
    pub(super) raised: f64,
    /// `spc`: points added after each character.
    pub(super) spacing: Option<f64>,
    pub(super) kerned_from: Option<f64>,
    pub(super) highlight: Option<Paint>,
}

impl Default for Run {
    fn default() -> Self {
        Self {
            text: TextRun {
                font_family: String::new(),
                font_size: 0.0,
                fill: Paint::None,
                ..TextRun::default()
            },
            gradient: GradientFill::default(),
            latin: None,
            east_asian: None,
            bold: None,
            italic: None,
            symbol_font: None,
            capitals: None,
            raised: 0.0,
            spacing: None,
            kerned_from: None,
            highlight: None,
        }
    }
}

impl Deref for Run {
    type Target = TextRun;

    fn deref(&self) -> &TextRun {
        &self.text
    }
}

impl DerefMut for Run {
    fn deref_mut(&mut self) -> &mut TextRun {
        &mut self.text
    }
}

/// The bullet of a paragraph or of a list level.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Bullet {
    #[default]
    None,
    Character(String),
    /// `<a:buAutoNum type startAt>`.
    Number {
        scheme: String,
        start: usize,
    },
}

/// What a table style says of the text of a cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CellText {
    pub(super) fill: Option<Paint>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
}

/// One line: its text from tab to tab, each part with its distance from the
/// start of the line.
struct Line {
    parts: Vec<(f64, Vec<StyledRun>)>,
    width: f64,
    /// The text runs on into the next line.
    runs_on: bool,
    /// The size of its largest text, or of the break that ends it empty.
    size: f64,
    top: f64,
    baseline: f64,
}

impl Line {
    /// How far below its top the baseline of a line of this `height` sits.
    /// PowerPoint makes a line 1.2 times as high as its text whatever the
    /// font, and divides that as the font divides its own height. A wider
    /// spacing leaves a quarter of it below the baseline; a closer one is
    /// taken off the top.
    fn rise(&self, height: f64, spacing: Option<TextSpacing>, style: &PptxTextStyle) -> f64 {
        let share = match spacing {
            Some(TextSpacing::Percent(share)) => share,
            _ => 1.0,
        };
        if share > 1.0 + 1e-6 {
            return height * 0.75;
        }
        let runs = self.parts.iter().flat_map(|(_, runs)| runs);
        let (ascent, descent) = runs
            .map(|run| {
                let (ascent, descent) = reach_of(&run.run.font_family);
                (ascent * run.run.font_size, descent * run.run.font_size)
            })
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
            .unwrap_or_else(|| reach_of(style.latin.as_deref().unwrap_or_default()));
        height - height / share * descent / (ascent + descent)
    }

    /// How high a single-spaced line is on an Excel sheet, where the fonts
    /// of its text say, and how far below its top the baseline is.
    fn on_sheet(&self, style: &PptxTextStyle, theme: &Theme) -> (f64, f64) {
        let (above, below) = self
            .parts
            .iter()
            .flat_map(|(_, runs)| runs)
            .map(|run| sheet_line(&run.run))
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
            .unwrap_or_else(|| {
                sheet_line(&TextRun {
                    font_family: style.latin.clone().unwrap_or(theme.minor_font.clone()),
                    font_size: self.size,
                    ..TextRun::default()
                })
            });
        (above + below, above)
    }
}

/// How far the line of a run reaches above its baseline and below it, in the
/// fonts that its characters are set in.
fn sheet_line(run: &TextRun) -> (f64, f64) {
    let reach = |font: &str| {
        let (height, above) = line_of(font, run.bold, run.italic);
        (above * run.font_size, (height - above) * run.font_size)
    };
    let (mut above, mut below) = (0.0_f64, 0.0_f64);
    for (font, used) in [
        (
            run.font_family.as_str(),
            run.text.is_empty() || run.text.chars().any(|c| !is_cjk(c)),
        ),
        (
            east_asian_of(&run.font_family),
            run.text.chars().any(is_cjk),
        ),
    ] {
        if used {
            let (up, down) = reach(font);
            (above, below) = (above.max(up), below.max(down));
        }
    }
    (above, below)
}

#[derive(Clone, Debug)]
struct StyledRun {
    run: TextRun,
    /// Points added after each character.
    spacing: f64,
    kerned: bool,
    highlight: Option<Paint>,
    width: f64,
}

struct LaidOutParagraph {
    index: usize,
    anchor: TextAnchor,
    spread: Option<Spread>,
    margin_left: f64,
    /// Where the first line starts, from `margin_left`.
    first_offset: f64,
    bullet: Option<LaidOutBullet>,
    lines: Vec<Line>,
}

struct LaidOutBullet {
    run: TextRun,
    /// How far before the text it starts.
    room: f64,
}

/// Text laid out from the top of its box, which is not placed yet.
pub(super) struct LaidOutText {
    paragraphs: Vec<LaidOutParagraph>,
    pub(super) height: f64,
    /// A paragraph wrapped past `MAX_PPTX_PARAGRAPH_LINES`.
    pub(super) truncated: bool,
    width: f64,
    /// Where each line ends, those of empty paragraphs too.
    ends: Vec<f64>,
}

impl LaidOutText {
    /// Leaves out the lines that do not fit in `room`, but for the first one,
    /// and returns whether any of them has text.
    pub(super) fn cut(&mut self, room: f64) -> bool {
        let fits = |end: &f64| *end <= room + 0.05;
        if self.ends.last().is_none_or(fits) {
            return false;
        }
        let first = self.ends[0];
        self.height = self
            .ends
            .iter()
            .copied()
            .take_while(|end| fits(end))
            .last()
            .unwrap_or(first);
        let mut cut = false;
        for paragraph in &mut self.paragraphs {
            let count = paragraph.lines.len();
            paragraph.lines.retain(|line| line.top < self.height - 0.05);
            cut |= paragraph.lines.len() < count;
        }
        self.paragraphs
            .retain(|paragraph| !paragraph.lines.is_empty());
        cut
    }
    /// Makes the box as narrow as its longest line and returns how much
    /// narrower that is.
    pub(super) fn gather(&mut self) -> f64 {
        let used = self
            .paragraphs
            .iter()
            .flat_map(|paragraph| {
                paragraph
                    .lines
                    .iter()
                    .map(|line| paragraph.margin_left + line.width)
            })
            .fold(0.0, f64::max);
        let spare = (self.width - used).max(0.0);
        self.width -= spare;
        spare
    }
}

/// The box a text is drawn into, inside its insets.
pub(super) struct TextFrame {
    pub(super) id: String,
    pub(super) left: f64,
    pub(super) top: f64,
    pub(super) transform: Matrix,
    pub(super) clip_id: Option<String>,
    /// The `kind` of the text nodes.
    pub(super) kind: &'static str,
    pub(super) upright: bool,
    /// Number of columns, the room between them and their height.
    pub(super) columns: Option<(usize, f64, f64)>,
}

/// Lays out the paragraphs of `shape` in lines of `width` points.
pub(super) fn lay_out_text(
    shape: &Shape,
    theme: &Theme,
    text_styles: &PresentationTextStyles,
    width: f64,
) -> LaidOutText {
    let mut result = LaidOutText {
        paragraphs: Vec::new(),
        height: 0.0,
        truncated: false,
        width,
        ends: Vec::new(),
    };
    let mut numbers = Numbers::default();
    let text_scale = shape.text_scale.unwrap_or(1.0);
    for (index, paragraph) in shape.paragraphs.iter().enumerate() {
        let mut style = text_styles.style(&shape.placeholder_type, paragraph.level);
        if let Some(paint) = shape.style.text_paint() {
            style.fill = Some(paint);
        }
        if let Some(cell) = &shape.cell_text {
            if cell.fill.is_some() {
                style.fill.clone_from(&cell.fill);
            }
            style.bold = cell.bold.unwrap_or(style.bold);
            style.italic = cell.italic.unwrap_or(style.italic);
        }
        if let Some(level) = shape.list_style.get(paragraph.level) {
            level.apply_to(&mut style);
        }
        if style.font_size <= 0.0 {
            style.font_size = 18.0;
        }
        let paragraph_spacing = paragraph.spacing.or(style.spacing);
        let reduction = shape.line_spacing_reduction;
        let line_spacing = match paragraph_spacing.line {
            line if reduction <= 0.0 => line,
            Some(TextSpacing::Percent(share)) => {
                Some(TextSpacing::Percent((share - reduction).max(0.1)))
            }
            Some(points) => Some(points),
            None => Some(TextSpacing::Percent(1.0 - reduction)),
        };
        let spacing = |value: Option<TextSpacing>, size: f64| {
            value.map_or(0.0, |spacing| spacing.line_height(size))
        };
        let line_height = |size: f64| {
            line_spacing.map_or(size * PPTX_LINE_HEIGHT, |spacing| spacing.line_height(size))
        };
        if paragraph.runs.is_empty() {
            let size = paragraph.end_font_size.unwrap_or(style.font_size);
            let size = scaled_size(size, text_scale);
            if index > 0 {
                result.height += spacing(paragraph_spacing.before, size);
            }
            let share = if text_styles.on_sheet {
                let run = TextRun {
                    font_family: style.latin.clone().unwrap_or(theme.minor_font.clone()),
                    font_size: 1.0,
                    ..TextRun::default()
                };
                let (above, below) = sheet_line(&run);
                (above + below) / PPTX_LINE_HEIGHT
            } else {
                1.0
            };
            result.height += line_height(size) * share;
            result.ends.push(result.height);
            if index + 1 < shape.paragraphs.len() {
                result.height += spacing(paragraph_spacing.after, size);
            }
            continue;
        }
        let runs = paragraph
            .runs
            .iter()
            .flat_map(|run| style_run(run, &style, theme, text_scale))
            .collect::<Vec<_>>();
        let source = paragraph.bullet.as_ref().unwrap_or(&style.bullet);
        let bullet = match source {
            _ if runs.iter().all(|run| run.run.text.trim().is_empty()) => String::new(),
            Bullet::Number { scheme, start } => numbers.next(paragraph.level, scheme, *start),
            other => {
                numbers.interrupt(paragraph.level);
                match other {
                    // A Wingdings or Symbol bullet as the character it draws:
                    // Wingdings `§` is a small square, not a section sign.
                    Bullet::Character(character) => symbol_font_bullet(
                        paragraph
                            .bullet_font
                            .as_deref()
                            .or(style.bullet_font.as_deref()),
                        character,
                    ),
                    _ => String::new(),
                }
            }
        };
        // Wingdings draws these smaller than a text font does.
        let drawn = match source {
            Bullet::Character(character) if *character != bullet => drawn_as(
                paragraph
                    .bullet_font
                    .as_deref()
                    .or(style.bullet_font.as_deref())
                    .unwrap_or("Symbol"),
                &bullet,
            ),
            _ => None,
        };
        let bullet_scale = match source {
            _ if drawn.is_some() => 1.0,
            Bullet::Character(character)
                if *character != bullet && matches!(bullet.as_str(), "●" | "■" | "◆") =>
            {
                0.75
            }
            _ => 1.0,
        };
        let anchor = paragraph
            .alignment
            .or(style.alignment)
            .unwrap_or(TextAnchor::Start);
        let margin_left = paragraph.margin_left.unwrap_or(style.margin_left);
        let indent = paragraph.indent.unwrap_or(style.indent);
        let bullet_font = paragraph
            .bullet_font
            .as_deref()
            .or(style.bullet_font.as_deref())
            .and_then(|name| match name.trim() {
                "" => None,
                "+mj-lt" => Some(theme.major_font.clone()),
                "+mn-lt" => Some(theme.minor_font.clone()),
                name if name.starts_with('+') || symbol_font_text(name, "").is_some() => None,
                name => Some(office_font_stack(name)),
            });
        let bullet = (!bullet.is_empty()).then(|| {
            let first = runs.iter().find(|run| !run.run.text.is_empty());
            let size = first.map_or(style.font_size, |run| run.run.font_size);
            let size = paragraph
                .bullet_size
                .or(style.bullet_size)
                .map_or(size, |share| share.points(size));
            let mut run = TextRun {
                font_family: bullet_font.unwrap_or_else(|| {
                    first.map_or_else(String::new, |run| run.run.font_family.clone())
                }),
                font_size: size * bullet_scale,
                // On the middle of the line all the same.
                baseline_shift: size * (1.0 - bullet_scale) * 0.38,
                bold: style.bold,
                italic: style.italic,
                fill: paragraph
                    .bullet_color
                    .clone()
                    .or_else(|| style.bullet_color.clone())
                    .or_else(|| first.map(|run| run.run.fill.clone()))
                    .unwrap_or_else(|| Paint::solid("#000000")),
                text: bullet,
                ..TextRun::default()
            };
            if let Some(drawn) = &drawn {
                drawn.font_family.clone_into(&mut run.font_family);
                run.baseline_shift = size * drawn.raised;
                run.font_size = size * drawn.scale;
            }
            let metrics = metrics_of(&run);
            let width = run.font_size
                * run
                    .text
                    .chars()
                    .map(|character| metrics.advance(character))
                    .sum::<f64>();
            LaidOutBullet {
                run,
                // A number wider than its indent pushes the text on.
                room: indent.abs().max(width),
            }
        });
        // A bullet hangs in the indent; without one the first line does.
        let first_offset = match &bullet {
            Some(bullet) => (margin_left + indent.min(0.0)).max(0.0) + bullet.room - margin_left,
            None => indent.max(-margin_left),
        };
        let available = (width - margin_left).max(6.0);
        let mut tabs = paragraph.tabs.clone();
        tabs.inherit(&style.tabs);
        let mut lines = Wrapper::new(&runs, available, first_offset, margin_left, &tabs)
            .wrap(shape.no_wrap == Some(true));
        if lines.len() > MAX_PPTX_PARAGRAPH_LINES {
            lines.truncate(MAX_PPTX_PARAGRAPH_LINES);
            result.truncated = true;
        }
        for (line_index, line) in lines.iter_mut().enumerate() {
            // Space before the first paragraph would push the text off its
            // inset, which PowerPoint does not do either.
            if line_index == 0 && index > 0 {
                result.height += spacing(paragraph_spacing.before, line.size);
            }
            line.top = result.height;
            let height = if text_styles.on_sheet {
                let (single, rise) = line.on_sheet(&style, theme);
                let height = match line_spacing {
                    Some(TextSpacing::Percent(share)) => single * share,
                    Some(TextSpacing::Points(points)) => points,
                    None => single,
                };
                // Closer and wider lines gain and lose at their top.
                line.baseline = line.top + rise + height - single;
                height
            } else {
                let height = line_height(line.size);
                line.baseline = line.top + line.rise(height, line_spacing, &style);
                height
            };
            result.height += height;
            result.ends.push(result.height);
        }
        // The space after the last paragraph is not part of the text.
        if index + 1 < shape.paragraphs.len() {
            let last_size = lines.last().map_or(style.font_size, |line| line.size);
            result.height += spacing(paragraph_spacing.after, last_size);
        }
        result.paragraphs.push(LaidOutParagraph {
            index,
            anchor,
            spread: match paragraph.alignment {
                Some(_) => paragraph.spread,
                None => style.spread,
            },
            margin_left,
            first_offset,
            bullet,
            lines,
        });
    }
    result
}

/// The size of text that is shrunk to fit its box: whole points.
fn scaled_size(size: f64, scale: f64) -> f64 {
    if scale < 1.0 {
        (size * scale).round().max(1.0)
    } else {
        size.max(1.0)
    }
}

/// Applies the styles a run inherits. Small capitals become two sizes.
fn style_run(
    source: &Run,
    style: &PptxTextStyle,
    theme: &Theme,
    text_scale: f64,
) -> Vec<StyledRun> {
    let mut run = source.text.clone();
    if run.font_size <= 0.0 {
        run.font_size = style.font_size;
    }
    run.font_size = scaled_size(run.font_size, text_scale);
    let latin = source.latin.as_ref().or(style.latin.as_ref());
    let east_asian = source.east_asian.as_ref().or(style.east_asian.as_ref());
    run.font_family = font_stack(
        latin.unwrap_or(&theme.minor_font),
        east_asian.unwrap_or(&theme.minor_east_asian_font),
    );
    // In a box of size 1, until the run has its place on a line.
    if let Some(paint) = source.gradient.clone().paint([0.0, 0.0, 1.0, 1.0]) {
        run.fill = paint;
    }
    if matches!(run.fill, Paint::None) {
        run.fill = style
            .fill
            .clone()
            .unwrap_or_else(|| Paint::solid(theme.color("tx1")));
    }
    run.bold = source.bold.unwrap_or(style.bold);
    run.italic = source.italic.unwrap_or(style.italic);
    if source.raised != 0.0 {
        run.baseline_shift = run.font_size * source.raised;
        run.font_size *= 2.0 / 3.0;
    }
    let kerned_from = source.kerned_from.or(style.kerned_from).unwrap_or(0.0);
    let styled = |run: TextRun| StyledRun {
        kerned: run.font_size >= kerned_from - 0.01,
        run,
        spacing: source.spacing.or(style.letter_spacing).unwrap_or(0.0),
        highlight: source.highlight.clone(),
        width: 0.0,
    };
    // Text set in Wingdings or Symbol is pictures; other text has them where
    // it uses the codes such fonts keep for themselves.
    let name = source.latin.as_deref().unwrap_or_default();
    if let Some(text) = symbol_font_text(name.split(',').next().unwrap_or_default(), &run.text) {
        run.text = text;
    } else if let Some(font) = &source.symbol_font {
        run.text = run
            .text
            .split_inclusive(|_| true)
            .map(|character| {
                let code = character.chars().next().map_or(0, u32::from);
                symbol_font_text(font, character)
                    .filter(|_| (0xf020..=0xf0ff).contains(&code))
                    .unwrap_or_else(|| character.to_owned())
            })
            .collect();
    }
    match source
        .capitals
        .as_ref()
        .or(style.capitals.as_ref())
        .map(String::as_str)
    {
        Some("all") => {
            run.text = run.text.to_uppercase();
            vec![styled(run)]
        }
        Some("small") => {
            let mut parts = Vec::<(bool, String)>::new();
            for character in run.text.chars() {
                let small = character.is_lowercase();
                match parts.last_mut() {
                    Some((last, text)) if *last == small => text.push(character),
                    _ => parts.push((small, character.into())),
                }
            }
            parts
                .into_iter()
                .map(|(small, text)| {
                    let mut run = run.clone();
                    run.text = text.to_uppercase();
                    if small {
                        run.font_size *= 0.8;
                    }
                    styled(run)
                })
                .collect()
        }
        _ => vec![styled(run)],
    }
}

/// Latin letters in the first font and Japanese in the second: a browser
/// takes each character from the first font that has it.
fn font_stack(latin: &str, east_asian: &str) -> String {
    if east_asian.is_empty() || latin == east_asian {
        latin.to_owned()
    } else if latin.is_empty() {
        east_asian.to_owned()
    } else {
        before(latin, east_asian)
    }
}

/// Counts the numbered paragraphs of each level.
#[derive(Default)]
struct Numbers {
    levels: Vec<Option<(String, usize)>>,
}

impl Numbers {
    fn next(&mut self, level: usize, scheme: &str, start: usize) -> String {
        self.levels.truncate(level + 1);
        self.levels.resize(level + 1, None);
        let slot = &mut self.levels[level];
        let value = match slot {
            Some((current, value)) if current == scheme => *value + 1,
            _ => start,
        };
        *slot = Some((scheme.to_owned(), value));
        numbered(scheme, value)
    }

    /// A paragraph without a number starts the ones after it over.
    fn interrupt(&mut self, level: usize) {
        self.levels.truncate(level);
    }
}

/// One of DrawingML's numbering schemes, such as `alphaLcParenR`.
fn numbered(scheme: &str, value: usize) -> String {
    let (kind, form) = ["ParenBoth", "ParenR", "Period", "Plain", "Minus"]
        .into_iter()
        .find_map(|form| Some((scheme.strip_suffix(form)?, form)))
        .unwrap_or((scheme, "Period"));
    let number = match kind {
        "alphaLc" => format_list_number(value, "lowerLetter"),
        "alphaUc" => format_list_number(value, "upperLetter"),
        "romanLc" => format_list_number(value, "lowerRoman"),
        "romanUc" => format_list_number(value, "upperRoman"),
        "circleNumDb" | "circleNumWdWhite" => format_list_number(value, "decimalEnclosedCircle"),
        "arabicDb" => format_list_number(value, "decimalFullWidth"),
        kind if kind.starts_with("ea1") => format_list_number(value, "japaneseCounting"),
        _ => value.to_string(),
    };
    match form {
        "ParenBoth" => format!("({number})"),
        "ParenR" => format!("{number})"),
        "Period" if kind == "ea1JpnChsDb" || kind == "arabicDb" => format!("{number}．"),
        "Period" => format!("{number}."),
        "Minus" => format!("- {number} -"),
        _ => number,
    }
}

#[derive(Clone, Copy)]
struct Glyph {
    character: char,
    /// Index into the paragraph's runs.
    run: usize,
    width: f64,
}

/// Breaks a paragraph into lines. Japanese and Chinese text breaks where
/// those scripts allow it; a word of any other script stays whole unless it
/// is wider than the line.
struct Wrapper<'a> {
    runs: &'a [StyledRun],
    metrics: Vec<FontMetrics>,
    width: f64,
    kerning: f64,
    margin_left: f64,
    tabs: &'a TabStops,
    /// The stop the text after the last tab ends at, or has its middle at.
    open_stop: Option<(f64, TextAnchor)>,
    lines: Vec<Vec<(f64, Vec<Glyph>)>>,
    /// The lines that end with a line break.
    broken: Vec<usize>,
    sizes: Vec<f64>,
    /// Where the next glyph goes, from the paragraph's margin.
    position: f64,
    /// The line starts the paragraph or follows a line break, so the spaces
    /// it starts with are drawn.
    hard_start: bool,
    spaces: Vec<Glyph>,
}

impl<'a> Wrapper<'a> {
    fn new(
        runs: &'a [StyledRun],
        width: f64,
        first_offset: f64,
        margin_left: f64,
        tabs: &'a TabStops,
    ) -> Self {
        Self {
            runs,
            metrics: runs.iter().map(|run| metrics_of(&run.run)).collect(),
            width,
            // Pairs of Latin letters stand closer than the sum of their widths,
            // by a little more than half a hundredth in running text, in a
            // font whose pairs are not known.
            kerning: if runs
                .iter()
                .any(|run| run.run.text.chars().any(is_cjk) || metrics_of(&run.run).knows_pairs())
            {
                1.0
            } else {
                1.006
            },
            margin_left,
            tabs,
            open_stop: None,
            lines: vec![vec![(0.0, Vec::new())]],
            broken: Vec::new(),
            sizes: vec![0.0],
            position: first_offset,
            hard_start: true,
            spaces: Vec::new(),
        }
    }

    fn wrap(mut self, no_wrap: bool) -> Vec<Line> {
        if no_wrap {
            self.width = f64::INFINITY;
        }
        let first_offset = self.position;
        let runs = self.runs;
        let mut word = Vec::new();
        'runs: for (run, source) in runs.iter().enumerate() {
            let mut characters = source.run.text.chars().peekable();
            while let Some(character) = characters.next() {
                // Past the cap the caller drops the rest; wrapping it is waste.
                if self.lines.len() > MAX_PPTX_PARAGRAPH_LINES {
                    word.clear();
                    break 'runs;
                }
                match character {
                    '\n' | '\u{b}' => {
                        self.place_word(&mut word);
                        self.place_spaces();
                        self.grow_line(source.run.font_size);
                        self.broken.push(self.lines.len() - 1);
                        self.new_line();
                        self.hard_start = true;
                    }
                    '\t' => {
                        self.place_word(&mut word);
                        self.place_spaces();
                        self.grow_line(source.run.font_size);
                        self.place_tab();
                    }
                    _ => {
                        let glyph = Glyph {
                            character,
                            run,
                            width: advance(
                                source,
                                self.metrics[run],
                                character,
                                characters.peek().copied(),
                            ),
                        };
                        if character.is_whitespace() && character != '\u{3000}' {
                            self.place_word(&mut word);
                            self.spaces.push(glyph);
                        } else {
                            word.push(glyph);
                        }
                    }
                }
            }
        }
        self.place_word(&mut word);
        // Spaces at the end of a paragraph count for the height of its line.
        for space in std::mem::take(&mut self.spaces) {
            self.grow_line(runs[space.run].run.font_size);
        }
        self.settle_tab();
        self.finish(first_offset)
    }

    /// Moves the text after a tab so that it ends at its stop.
    fn settle_tab(&mut self) {
        let Some((stop, anchor)) = self.open_stop.take() else {
            return;
        };
        if let Some((start, glyphs)) = self.lines.last_mut().and_then(|line| line.last_mut()) {
            let width = glyphs.iter().map(|glyph| glyph.width).sum::<f64>();
            let share = if anchor == TextAnchor::End { 1.0 } else { 0.5 };
            *start = start.max(stop - width * share);
            self.position = *start + width;
        }
    }

    fn new_line(&mut self) {
        self.settle_tab();
        self.lines.push(vec![(0.0, Vec::new())]);
        self.sizes.push(0.0);
        self.position = 0.0;
        self.hard_start = false;
        self.spaces.clear();
    }

    fn line_is_empty(&self) -> bool {
        self.lines
            .last()
            .is_none_or(|line| line.len() == 1 && line[0].1.is_empty())
    }

    fn push(&mut self, glyph: Glyph) {
        if let Some((_, glyphs)) = self.lines.last_mut().and_then(|line| line.last_mut()) {
            glyphs.push(glyph);
        }
        self.grow_line(self.runs[glyph.run].run.font_size);
        self.position += glyph.width;
    }

    /// Makes the line at least as high as text of this size.
    fn grow_line(&mut self, font_size: f64) {
        if let Some(size) = self.sizes.last_mut() {
            *size = size.max(font_size);
        }
    }

    fn place_spaces(&mut self) {
        let spaces = std::mem::take(&mut self.spaces);
        if self.hard_start || !self.line_is_empty() {
            for space in spaces {
                self.push(space);
            }
        }
    }

    fn place_tab(&mut self) {
        self.settle_tab();
        // Stops are measured from the edge of the text, not of the paragraph.
        let from = self.position + self.margin_left;
        let every = self.tabs.every.unwrap_or(DEFAULT_TAB);
        let (stop, anchor) = self
            .tabs
            .stops
            .iter()
            .flatten()
            .copied()
            .filter(|(stop, _)| *stop > from + 0.5)
            // The text of a paragraph whose first line hangs is a stop too.
            .chain((self.margin_left > from + 0.5).then_some((self.margin_left, TextAnchor::Start)))
            .min_by(|(one, _), (other, _)| one.total_cmp(other))
            .unwrap_or_else(|| {
                let next = if every > 0.0 {
                    ((from + 0.5) / every).floor() * every + every
                } else {
                    from
                };
                (next, TextAnchor::Start)
            });
        if anchor == TextAnchor::Start {
            self.position = stop - self.margin_left;
        } else {
            self.open_stop = Some((stop - self.margin_left, anchor));
        }
        let start = self.position;
        if let Some(line) = self.lines.last_mut() {
            line.push((start, Vec::new()));
        }
    }

    fn place_word(&mut self, word: &mut Vec<Glyph>) {
        let mut glyphs = word.drain(..).peekable();
        let mut part = Vec::new();
        while let Some(glyph) = glyphs.next() {
            part.push(glyph);
            if glyphs
                .peek()
                .is_none_or(|next| breaks_between(glyph.character, next.character))
            {
                self.place_part(&mut part);
            }
        }
    }

    fn place_part(&mut self, part: &mut Vec<Glyph>) {
        let width = part.iter().map(|glyph| glyph.width).sum::<f64>();
        // A closing 。 or 、 may hang past the end of the line.
        let needed = match part.last() {
            Some(last) if hangs(last.character) => width - last.width,
            _ => width,
        };
        let spaces = self.spaces.iter().map(|space| space.width).sum::<f64>();
        // Widths are added up in the order of the text: allow for rounding.
        let limit = self.width * self.kerning + 0.002;
        if needed <= limit {
            if self.position + spaces + needed > limit && !self.line_is_empty() {
                self.new_line();
            }
            self.place_spaces();
            for glyph in part.drain(..) {
                self.push(glyph);
            }
        } else {
            if !self.line_is_empty() {
                self.new_line();
            }
            self.place_spaces();
            for glyph in part.drain(..) {
                if !self.line_is_empty() && self.position + glyph.width > limit {
                    if self.lines.len() > MAX_PPTX_PARAGRAPH_LINES {
                        break;
                    }
                    self.new_line();
                }
                self.push(glyph);
            }
        }
        self.spaces.clear();
    }

    fn finish(self, first_offset: f64) -> Vec<Line> {
        let fallback = self.runs.last().map_or(1.0, |run| run.run.font_size);
        let count = self.lines.len();
        let mut lines = Vec::with_capacity(count);
        for (index, (parts, size)) in self.lines.into_iter().zip(self.sizes).enumerate() {
            let origin = if index == 0 { first_offset } else { 0.0 };
            let mut end = 0.0f64;
            let parts = parts
                .into_iter()
                .enumerate()
                .map(|(part, (start, glyphs))| {
                    let start = if part == 0 { 0.0 } else { start - origin };
                    let mut runs = Vec::<(usize, StyledRun)>::new();
                    let mut width = 0.0;
                    for glyph in glyphs {
                        width += glyph.width;
                        match runs.last_mut() {
                            // The spaces a line starts with stand alone: in
                            // another font, they are not as wide beside its
                            // letters, and the letters would move.
                            Some((source, last))
                                if *source == glyph.run
                                    && !starts_after_spaces(&last.run.text, glyph.character) =>
                            {
                                last.run.text.push(glyph.character);
                                last.width += glyph.width;
                            }
                            _ => {
                                let mut run = self.runs[glyph.run].clone();
                                run.run.text = glyph.character.into();
                                run.width = glyph.width;
                                runs.push((glyph.run, run));
                            }
                        }
                    }
                    // Without the font, the text keeps the room it takes with
                    // it, and what stands beside it its place.
                    if runs
                        .iter()
                        .any(|(source, run)| self.metrics[*source].gives_width(&run.run.text))
                    {
                        for (_, run) in &mut runs {
                            run.run.target_advance = Some(run.width).filter(|width| *width > 0.0);
                        }
                    }
                    end = start + width;
                    (
                        start,
                        merge_runs(runs.into_iter().map(|(_, run)| run).collect()),
                    )
                })
                .collect();
            lines.push(Line {
                parts,
                width: end,
                runs_on: index + 1 < count && !self.broken.contains(&index),
                size: if size > 0.0 { size } else { fallback.max(1.0) },
                top: 0.0,
                baseline: 0.0,
            });
        }
        lines
    }
}

/// Joins neighbours that look the same: slides often split a word into runs.
/// Whether `text` is nothing but ideographic spaces and `next` is not one.
fn starts_after_spaces(text: &str, next: char) -> bool {
    next != '\u{3000}' && !text.is_empty() && text.chars().all(|character| character == '\u{3000}')
}

fn merge_runs(runs: Vec<StyledRun>) -> Vec<StyledRun> {
    let mut merged = Vec::<StyledRun>::new();
    for next in runs {
        if let Some(last) = merged.last_mut()
            && !next
                .run
                .text
                .chars()
                .next()
                .is_some_and(|first| starts_after_spaces(&last.run.text, first))
            && last.highlight == next.highlight
            && (last.spacing - next.spacing).abs() < 1e-9
            && last.run.font_family == next.run.font_family
            && (last.run.font_size - next.run.font_size).abs() < 1e-9
            && last.run.bold == next.run.bold
            && last.run.italic == next.run.italic
            && last.run.underline == next.run.underline
            && last.run.line_through == next.run.line_through
            && last.run.fill == next.run.fill
            && (last.run.baseline_shift - next.run.baseline_shift).abs() < 1e-9
        {
            last.run.text.push_str(&next.run.text);
            last.width += next.width;
            if last.run.target_advance.is_some() || next.run.target_advance.is_some() {
                last.run.target_advance = Some(last.width);
            }
        } else {
            merged.push(next);
        }
    }
    merged
}

/// Draws `text` in `frame`.
pub(super) fn draw_text(
    text: LaidOutText,
    frame: &TextFrame,
    meta: &SourceMeta,
    nodes: &mut Vec<Node>,
) {
    let mut counter = 0usize;
    // How far the current column moves its lines.
    let (mut shift_x, mut shift_y) = (0.0, 0.0);
    let mut column = 1usize;
    for paragraph in text.paragraphs {
        let left = frame.left + paragraph.margin_left;
        for (line_index, line) in paragraph.lines.into_iter().enumerate() {
            if let Some((columns, gap, height)) = frame.columns
                && column < columns
                && line.baseline + shift_y > height
            {
                column += 1;
                shift_x += text.width + gap;
                shift_y = -line.top;
            }
            let y = frame.top + line.baseline + shift_y;
            let node = |id: String, x: f64, runs: Vec<TextRun>, anchor: TextAnchor, kind: &str| {
                Node::Text {
                    id,
                    x: x + shift_x,
                    y,
                    runs,
                    anchor,
                    transform: frame.transform,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: frame.clip_id.clone(),
                    meta: SourceMeta {
                        kind: kind.into(),
                        ..meta.clone()
                    },
                }
            };
            let first = line_index == 0;
            let line_left = left + if first { paragraph.first_offset } else { 0.0 };
            let bullet = paragraph.bullet.as_ref().filter(|_| first);
            let right = frame.left + text.width;
            let (x, start) = match paragraph.anchor {
                TextAnchor::Start => (line_left, line_left),
                TextAnchor::Middle => {
                    let x = (line_left + right) / 2.0;
                    (x, x - line.width / 2.0)
                }
                TextAnchor::End => (right, right - line.width),
            };
            if let Some(bullet) = bullet {
                let x = start - bullet.room;
                let mut run = bullet.run.clone();
                let size = run.font_size;
                place_gradient(&mut run.fill, [x + shift_x, y - size, size, size]);
                counter += 1;
                let id = format!("{}-bullet-{}-{counter}", frame.id, paragraph.index + 1);
                nodes.push(node(id, x, vec![run], TextAnchor::Start, "bullet"));
            }
            for highlight in highlights(&line.parts, start + shift_x, y, frame, meta) {
                counter += 1;
                nodes.push(highlight.with_id(&frame.id, counter));
            }
            let tabbed = line.parts.len() > 1;
            for (offset, runs) in line.parts {
                // An empty line keeps its place among the text of the shape;
                // an empty part beside a tab has nothing to draw.
                if runs.is_empty() && tabbed {
                    continue;
                }
                let mut at = start + offset + shift_x;
                let mut runs = runs;
                for StyledRun { run, width, .. } in &mut runs {
                    let size = run.font_size;
                    place_gradient(&mut run.fill, [at, y - size * 0.9, *width, size * 1.15]);
                    at += *width;
                }
                if frame.upright {
                    for run in &mut runs {
                        run.run.target_advance = None;
                    }
                }
                let spaced = runs.iter().any(|run| run.spacing != 0.0);
                let spread = paragraph
                    .spread
                    .filter(|spread| *spread == Spread::Distributed || line.runs_on);
                let (x, anchor) = if let Some(spread) = spread.filter(|_| !tabbed) {
                    distribute(&mut runs, line_left + shift_x, right + shift_x, spread);
                    (line_left, TextAnchor::Start)
                } else if spaced {
                    place_characters(
                        &mut runs,
                        start + offset + shift_x,
                        0.0,
                        Spread::Distributed,
                    );
                    (start + offset, TextAnchor::Start)
                } else if tabbed {
                    (start + offset, TextAnchor::Start)
                } else {
                    (x, paragraph.anchor)
                };
                let runs = runs.into_iter().map(|run| run.run).collect();
                counter += 1;
                let id = format!("{}-text-{}-{counter}", frame.id, paragraph.index + 1);
                let node = node(id, x, runs, anchor, frame.kind);
                if frame.upright {
                    nodes.extend(stand_upright_in_shape(node));
                } else {
                    nodes.push(node);
                }
            }
        }
    }
}

fn metrics_of(run: &TextRun) -> FontMetrics {
    FontMetrics::of(&run.font_family)
        .bold(run.bold)
        .italic(run.italic)
}

/// Moves a gradient from a box of size 1 to the box of a run.
fn place_gradient(paint: &mut Paint, [x, y, width, height]: [f64; 4]) {
    match paint {
        Paint::LinearGradient(gradient) => {
            gradient.x1 = x + gradient.x1 * width;
            gradient.x2 = x + gradient.x2 * width;
            gradient.y1 = y + gradient.y1 * height;
            gradient.y2 = y + gradient.y2 * height;
        }
        Paint::RadialGradient(gradient) => {
            gradient.cx = x + gradient.cx * width;
            gradient.cy = y + gradient.cy * height;
            (gradient.fx, gradient.fy) = (gradient.cx, gradient.cy);
            gradient.radius *= width.max(height);
        }
        _ => {}
    }
}

/// `algn="dist"`: spreads the characters of a line over its whole width, as
/// Japanese forms do with names in a column.
///
/// `algn="just"` widens only the spaces, and the joints between characters of
/// scripts that are written without them.
fn distribute(runs: &mut [StyledRun], left: f64, right: f64, spread: Spread) {
    let count = joints(runs, spread).filter(|joint| *joint).count();
    let natural = runs.iter().map(|run| run.width).sum::<f64>();
    let gap = if count == 0 || natural >= right - left {
        0.0
    } else {
        #[allow(clippy::cast_precision_loss)]
        let gap = (right - left - natural) / count as f64;
        gap
    };
    if gap > 0.0 || runs.iter().any(|run| run.spacing != 0.0) {
        place_characters(runs, left, gap, spread);
    }
}

/// For each character of a line, whether the one after it can be moved away.
fn joints(runs: &[StyledRun], spread: Spread) -> impl Iterator<Item = bool> + use<> {
    let characters = runs
        .iter()
        .flat_map(|run| run.run.text.chars())
        .collect::<Vec<_>>();
    (0..characters.len()).map(move |at| match characters.get(at + 1) {
        None => false,
        Some(_) if spread == Spread::Distributed => true,
        Some(next) => {
            characters[at] == ' ' || (*next != ' ' && breaks_between(characters[at], *next))
        }
    })
}

/// Gives each character of a line that starts at `x` a place of its own,
/// `gap` further from the one before it than it would be, where the text is
/// spread.
fn place_characters(runs: &mut [StyledRun], mut x: f64, gap: f64, spread: Spread) {
    let mut joints = joints(runs, spread);
    for run in runs {
        let metrics = metrics_of(&run.run);
        let mut followers = run.run.text.chars().skip(1);
        let offsets = (run.run.text.chars())
            .map(|character| {
                let origin = x;
                x += advance(run, metrics, character, followers.next());
                if joints.next() == Some(true) {
                    x += gap;
                }
                origin
            })
            .collect();
        run.run.target_advance = None;
        run.run.glyph_x_offsets = offsets;
    }
}

/// How far a character moves the one after it.
fn advance(run: &StyledRun, metrics: FontMetrics, character: char, next: Option<char>) -> f64 {
    let natural = run.run.font_size * metrics.advance(character);
    let pair = next
        .filter(|_| run.kerned)
        .map_or(0.0, |next| metrics.kerning(character, next));
    if natural <= 0.0 {
        0.0
    } else {
        (natural + run.run.font_size * pair + run.spacing).max(0.0)
    }
}

struct Highlight {
    d: String,
    fill: Paint,
    transform: Matrix,
    clip_id: Option<String>,
    meta: SourceMeta,
}

impl Highlight {
    fn with_id(self, frame: &str, counter: usize) -> Node {
        Node::Path {
            id: format!("{frame}-highlight-{counter}"),
            d: self.d,
            fill_rule: "nonzero".into(),
            fill: self.fill,
            stroke: Stroke::default(),
            transform: self.transform,
            clip_id: self.clip_id,
            meta: self.meta,
        }
    }
}

/// `<a:highlight>`: the marker behind a run, as high as its line of text.
fn highlights(
    parts: &[(f64, Vec<StyledRun>)],
    start: f64,
    baseline: f64,
    frame: &TextFrame,
    meta: &SourceMeta,
) -> Vec<Highlight> {
    let mut result = Vec::new();
    for (offset, runs) in parts {
        let mut x = start + offset;
        for run in runs {
            if let Some(fill) = &run.highlight {
                let size = run.run.font_size;
                result.push(Highlight {
                    d: rectangle_path(x, baseline - size * 0.9, run.width, size * 1.15),
                    fill: fill.clone(),
                    transform: frame.transform,
                    clip_id: frame.clip_id.clone(),
                    meta: SourceMeta {
                        kind: "text-highlight".into(),
                        ..meta.clone()
                    },
                });
            }
            x += run.width;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Numbers, numbered};

    #[test]
    fn numbers_take_the_form_of_their_scheme() {
        for (scheme, value, expected) in [
            ("arabicPeriod", 3, "3."),
            ("arabicParenBoth", 12, "(12)"),
            ("alphaLcParenR", 27, "aa)"),
            ("romanUcPeriod", 4, "IV."),
            ("circleNumDbPlain", 2, "②"),
            ("ea1JpnChsDbPeriod", 3, "三．"),
            ("arabicDbPlain", 5, "５"),
        ] {
            assert_eq!(numbered(scheme, value), expected, "{scheme}");
        }
    }

    #[test]
    fn a_paragraph_without_a_number_starts_the_list_over() {
        let mut numbers = Numbers::default();
        assert_eq!(numbers.next(0, "arabicPeriod", 1), "1.");
        assert_eq!(numbers.next(1, "alphaLcPeriod", 1), "a.");
        assert_eq!(numbers.next(1, "alphaLcPeriod", 1), "b.");
        assert_eq!(numbers.next(0, "arabicPeriod", 1), "2.");
        assert_eq!(numbers.next(1, "alphaLcPeriod", 1), "a.");
        numbers.interrupt(0);
        assert_eq!(numbers.next(0, "arabicPeriod", 5), "5.");
    }
}
