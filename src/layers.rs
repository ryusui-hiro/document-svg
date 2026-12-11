//! What an SVG is made of, in the four roles that code-as-media models give
//! it.
//!
//! Qwen-SVG (Qwen team, 2026) writes pictures, motion, text and sound into one
//! SVG file: `<path>`, gradients and groups draw (CodeImage),
//! `<animateTransform>` and CSS `@keyframes` move (CodeVideo), `<text>` and
//! glyph paths write (CodeLanguage), and `<cosine>` and `<band>` elements hold
//! quantised cosine coefficients and noise energy that a script in the file
//! decodes into sound (CodeAudio). [`inspect`] counts each role, so a
//! checker, a prompt or a person can say what a file does before opening it.
//!
//! The audio elements are not part of SVG: browsers ignore them unless the
//! file's own script reads them, and every static renderer (PNG, PDF, Office)
//! draws one still frame with no sound. Their layout here follows the
//! published Qwen-SVG description, `<cosine at="9.536s" gainOffsetDb="-20"
//! bins="50:-9"/>`; attributes it does not describe are left alone.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;

use crate::prompt::attribute;

/// What an SVG draws, moves, writes and plays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Layers {
    /// Shapes: paths, rectangles, circles, ellipses, lines, polygons,
    /// polylines and embedded images.
    pub shapes: usize,
    /// Linear and radial gradients.
    pub gradients: usize,
    /// `<g>` elements, and how many of them carry an id that names a part.
    pub groups: usize,
    pub named_groups: usize,
    /// `<text>` elements.
    pub text_elements: usize,
    /// SMIL animation elements: `<animate>`, `<animateTransform>`,
    /// `<animateMotion>`, `<set>`.
    pub animations: usize,
    /// CSS `@keyframes` rules in `<style>`.
    pub keyframes: usize,
    /// When the last timed animation ends, in seconds, from `begin`, `dur`
    /// and a numeric `repeatCount`, or from CSS `animation` durations and
    /// delays. `None` when nothing is timed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_seconds: Option<f64>,
    /// An animation repeats without end.
    pub loops: bool,
    /// `<cosine>` audio windows.
    pub audio_windows: usize,
    /// `<band>` noise-energy elements.
    pub noise_bands: usize,
    /// The first and last `at` time of the audio windows, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_end: Option<f64>,
    /// `<script>` elements: the code that plays the audio, among other things.
    pub scripts: usize,
}

impl Layers {
    /// The file moves.
    pub fn has_motion(&self) -> bool {
        self.animations > 0 || self.keyframes > 0
    }

    /// The file carries sound written as code.
    pub fn has_audio(&self) -> bool {
        self.audio_windows > 0 || self.noise_bands > 0
    }

    /// Anything a still picture loses: motion or sound.
    pub fn is_media(&self) -> bool {
        self.has_motion() || self.has_audio()
    }

    /// One line for a person or a model, such as `moves for 6.0 s (loops);
    /// 120 audio windows, 0.0-3.8 s, played by the file's script`.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.has_motion() {
            let mut part = match self.motion_seconds {
                Some(seconds) => format!("moves for {seconds:.1} s"),
                None => "moves".to_string(),
            };
            if self.loops {
                part.push_str(" (loops)");
            }
            part.push_str(&format!(
                " with {} animation element(s) and {} @keyframes rule(s)",
                self.animations, self.keyframes
            ));
            parts.push(part);
        }
        if self.has_audio() {
            let mut part = format!("{} audio window(s)", self.audio_windows);
            if self.noise_bands > 0 {
                part.push_str(&format!(" and {} noise band(s)", self.noise_bands));
            }
            if let (Some(start), Some(end)) = (self.audio_start, self.audio_end) {
                part.push_str(&format!(", {start:.1}-{end:.1} s"));
            }
            part.push_str(if self.scripts > 0 {
                ", played by the file's script"
            } else {
                ", with no script to play them"
            });
            parts.push(part);
        }
        parts.join("; ")
    }
}

/// A problem in the audio code of an SVG: where it is and what is wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioProblem {
    pub message: String,
    pub subject: Option<String>,
}

/// Count what `svg` draws, moves, writes and plays, and list audio elements
/// whose attributes do not read as the published layout. Markup that does
/// not parse is counted up to the point it breaks.
pub fn inspect(svg: &str) -> (Layers, Vec<AudioProblem>) {
    let mut layers = Layers::default();
    let mut problems = Vec::new();
    let mut reader = Reader::from_str(svg);
    let mut in_style = false;
    let mut style = String::new();
    let mut motion_end: Option<f64> = None;
    let extend = |end: f64, motion_end: &mut Option<f64>| {
        if end.is_finite() {
            *motion_end = Some(motion_end.map_or(end, |current: f64| current.max(end)));
        }
    };
    loop {
        let (element, start) = match reader.read_event() {
            Ok(Event::Start(element)) => (element.into_owned(), true),
            Ok(Event::Empty(element)) => (element.into_owned(), false),
            Ok(Event::End(end)) => {
                if end.local_name().as_ref() == b"style" {
                    in_style = false;
                }
                continue;
            }
            Ok(Event::Text(text)) if in_style => {
                style.push_str(&String::from_utf8_lossy(&text));
                continue;
            }
            Ok(Event::CData(text)) if in_style => {
                style.push_str(&String::from_utf8_lossy(&text));
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        match name.as_slice() {
            b"path" | b"rect" | b"circle" | b"ellipse" | b"line" | b"polygon" | b"polyline"
            | b"image" => layers.shapes += 1,
            b"linearGradient" | b"radialGradient" => layers.gradients += 1,
            b"g" => {
                layers.groups += 1;
                if attribute(&element, b"id").is_some_and(|id| !id.trim().is_empty()) {
                    layers.named_groups += 1;
                }
            }
            b"text" => layers.text_elements += 1,
            b"animate" | b"animateTransform" | b"animateMotion" | b"set" => {
                layers.animations += 1;
                let (end, loops) = smil_end(&element);
                layers.loops |= loops;
                if let Some(end) = end {
                    extend(end, &mut motion_end);
                }
            }
            b"style" => in_style = start,
            b"script" => layers.scripts += 1,
            b"cosine" => {
                layers.audio_windows += 1;
                check_window(&element, &mut layers, &mut problems);
            }
            b"band" => {
                layers.noise_bands += 1;
                if let Some(at) = attribute(&element, b"at") {
                    match clock_seconds(&at) {
                        Some(seconds) => widen_audio(&mut layers, seconds),
                        None => problems.push(AudioProblem {
                            message: format!("<band> has an at time that is not a time: {at:?}"),
                            subject: attribute(&element, b"id"),
                        }),
                    }
                }
            }
            _ => {}
        }
        if let Some(inline) = attribute(&element, b"style") {
            let (end, loops) = css_animation_end(&inline);
            layers.loops |= loops;
            if let Some(end) = end {
                extend(end, &mut motion_end);
            }
        }
    }
    layers.keyframes =
        style.matches("@keyframes").count() + style.matches("@-webkit-keyframes").count();
    let (end, loops) = css_animation_end(&style);
    layers.loops |= loops;
    if let Some(end) = end {
        extend(end, &mut motion_end);
    }
    layers.motion_seconds = motion_end;
    (layers, problems)
}

fn widen_audio(layers: &mut Layers, seconds: f64) {
    layers.audio_start = Some(layers.audio_start.map_or(seconds, |s| s.min(seconds)));
    layers.audio_end = Some(layers.audio_end.map_or(seconds, |s| s.max(seconds)));
}

/// `<cosine at="9.536s" gainOffsetDb="-20" bins="50:-9"/>`: a time, a gain
/// in decibels, and bin:coefficient pairs of integers.
fn check_window(element: &BytesStart<'_>, layers: &mut Layers, problems: &mut Vec<AudioProblem>) {
    let subject = attribute(element, b"at").or_else(|| attribute(element, b"id"));
    let mut problem = |message: String| {
        problems.push(AudioProblem {
            message,
            subject: subject.clone(),
        })
    };
    match attribute(element, b"at") {
        None => problem("<cosine> has no at time, so its window cannot be placed".into()),
        Some(at) => match clock_seconds(&at) {
            Some(seconds) => widen_audio(layers, seconds),
            None => problem(format!("<cosine> at {at:?} is not a time")),
        },
    }
    if let Some(gain) = attribute(element, b"gainOffsetDb")
        && gain
            .trim()
            .parse::<f64>()
            .map_or(true, |value| !value.is_finite())
    {
        problem(format!("<cosine> gainOffsetDb {gain:?} is not a number"));
    }
    if let Some(bins) = attribute(element, b"bins") {
        let bad: Vec<&str> = bins
            .split([' ', ',', ';', '\t', '\n'])
            .filter(|pair| !pair.is_empty())
            .filter(|pair| {
                pair.split_once(':').is_none_or(|(bin, value)| {
                    bin.trim().parse::<u32>().is_err() || value.trim().parse::<i64>().is_err()
                })
            })
            .take(3)
            .collect();
        if !bad.is_empty() {
            problem(format!(
                "<cosine> bins should be bin:coefficient pairs of integers, such as 50:-9; found {}",
                bad.iter()
                    .map(|pair| format!("{pair:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
}

/// A SMIL or CSS time: `9.536s`, `200ms`, `1.5min`, `0.1h`, a bare number of
/// seconds, or a clock value such as `01:02.5` or `0:01:02`.
pub fn clock_seconds(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.contains(':') {
        let mut seconds = 0.0;
        let parts: Vec<&str> = value.split(':').collect();
        if parts.len() > 3 {
            return None;
        }
        for part in parts {
            seconds = seconds * 60.0 + part.trim().parse::<f64>().ok()?;
        }
        return seconds.is_finite().then_some(seconds);
    }
    let (number, scale) = if let Some(number) = value.strip_suffix("ms") {
        (number, 0.001)
    } else if let Some(number) = value.strip_suffix("min") {
        (number, 60.0)
    } else if let Some(number) = value.strip_suffix('h') {
        (number, 3600.0)
    } else if let Some(number) = value.strip_suffix('s') {
        (number, 1.0)
    } else {
        (value, 1.0)
    };
    let seconds = number.trim().parse::<f64>().ok()? * scale;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// When a SMIL animation ends, and whether it repeats without end. A `begin`
/// that waits for an event (a click, another animation) counts from zero.
fn smil_end(element: &BytesStart<'_>) -> (Option<f64>, bool) {
    let begin = attribute(element, b"begin")
        .and_then(|begin| {
            begin
                .split(';')
                .filter_map(clock_seconds)
                .min_by(f64::total_cmp)
        })
        .unwrap_or(0.0);
    let repeat = attribute(element, b"repeatCount");
    let loops = repeat.as_deref().is_some_and(|r| r.trim() == "indefinite")
        || attribute(element, b"repeatDur").is_some_and(|r| r.trim() == "indefinite");
    let Some(duration) = attribute(element, b"dur").and_then(|dur| clock_seconds(&dur)) else {
        return (None, loops);
    };
    let count = repeat
        .and_then(|r| r.trim().parse::<f64>().ok())
        .filter(|count| *count > 0.0)
        .unwrap_or(1.0);
    (Some(begin + duration * count), loops)
}

/// When the CSS animations in `css` end: each `animation` shorthand's first
/// time is its duration and its second its delay; `animation-duration` and
/// `animation-delay` are paired in order. `infinite` marks a loop.
fn css_animation_end(css: &str) -> (Option<f64>, bool) {
    let mut end: Option<f64> = None;
    let mut loops = false;
    let mut durations: Vec<f64> = Vec::new();
    let mut delays: Vec<f64> = Vec::new();
    for declaration in css.split([';', '{', '}']) {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let property = property.trim_start_matches("-webkit-");
        let times = |value: &str| -> Vec<f64> {
            value
                .split([' ', ',', '\t', '\n'])
                .filter(|token| token.ends_with('s') && !token.is_empty())
                .filter_map(clock_seconds)
                .collect()
        };
        match property {
            "animation" => {
                // Timing functions such as cubic-bezier(0.1, 0.7, 1, 0.1) and
                // steps(4, end) hold commas and numbers that are neither a
                // list separator nor a repeat count.
                let value = without_parentheses(value);
                for single in value.split(',') {
                    if single.contains("infinite") {
                        loops = true;
                    }
                    let found = times(single);
                    if let Some(duration) = found.first() {
                        let delay = found.get(1).copied().unwrap_or(0.0);
                        let count = single
                            .split_whitespace()
                            .filter_map(|token| token.parse::<f64>().ok())
                            .find(|count| *count > 0.0)
                            .unwrap_or(1.0);
                        let candidate = delay + duration * count;
                        end = Some(end.map_or(candidate, |e: f64| e.max(candidate)));
                    }
                }
            }
            "animation-duration" => durations.extend(times(value)),
            "animation-delay" => delays.extend(times(value)),
            "animation-iteration-count" if value.contains("infinite") => loops = true,
            _ => {}
        }
    }
    for (index, duration) in durations.iter().enumerate() {
        let candidate = duration + delays.get(index).copied().unwrap_or(0.0);
        end = Some(end.map_or(candidate, |e: f64| e.max(candidate)));
    }
    (end, loops)
}

/// `text` with everything inside parentheses taken out.
fn without_parentheses(text: &str) -> String {
    let mut depth = 0usize;
    text.chars()
        .filter(|c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .collect()
}

/// `svg` without its `<cosine>` and `<band>` elements, and how many were
/// taken out. The coefficients are thousands of numbers a model cannot read
/// as sound; what they are is said in one line instead.
pub fn strip_audio(svg: &str) -> (String, usize) {
    strip_elements(svg, &[b"cosine", b"band"])
}

/// `svg` as a still picture: without its audio elements, its scripts and its
/// SMIL animation elements, and how many were taken out. It is the drawing as
/// written, before any animation applies; CSS animations are left in place
/// and static renderers ignore them. Nothing is added, so the result is no
/// less safe than the input, and docsvg's renderer, which refuses scripts and
/// animation, can draw it.
pub fn still_frame(svg: &str) -> (String, usize) {
    strip_elements(
        svg,
        &[
            b"cosine",
            b"band",
            b"script",
            b"animate",
            b"animateTransform",
            b"animateMotion",
            b"set",
            b"discard",
        ],
    )
}

fn strip_elements(svg: &str, names: &[&[u8]]) -> (String, usize) {
    let mut reader = Reader::from_str(svg);
    let mut out = String::with_capacity(svg.len());
    let mut copied = 0usize;
    let mut removed = 0usize;
    let mut depth = 0usize;
    let mut cut_start = 0usize;
    loop {
        let before = reader.buffer_position() as usize;
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(_) => return (svg.to_string(), 0),
        };
        let after = reader.buffer_position() as usize;
        let is_audio = |element: &BytesStart<'_>| names.contains(&element.local_name().as_ref());
        match event {
            Event::Eof => break,
            Event::Start(element) if depth == 0 && is_audio(&element) => {
                depth = 1;
                cut_start = before;
            }
            Event::Start(_) if depth > 0 => depth += 1,
            Event::End(_) if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push_str(&svg[copied..cut_start]);
                    copied = after;
                    removed += 1;
                }
            }
            Event::Empty(element) if depth == 0 && is_audio(&element) => {
                out.push_str(&svg[copied..before]);
                copied = after;
                removed += 1;
            }
            _ => {}
        }
    }
    out.push_str(&svg[copied..]);
    (out, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 180">
<style>@keyframes bob { from { transform: translateY(0) } to { transform: translateY(6px) } }
#kite { animation: bob 1.5s ease-in-out 0.5s infinite alternate; }</style>
<defs><linearGradient id="sky"><stop offset="0" stop-color="#9cf"/></linearGradient></defs>
<rect width="320" height="180" fill="url(#sky)"/>
<g id="kite"><path d="M150 40 L170 60 L150 90 L130 60 Z" fill="#e63"/>
<animateTransform attributeName="transform" type="rotate" values="0 150 60;8 150 60;0 150 60" dur="2s" begin="1s" repeatCount="2"/></g>
<text x="160" y="160" text-anchor="middle">Up it goes</text>
<audio-code><cosine at="0.000s" gainOffsetDb="-12" bins="3:5 7:-2"/><cosine at="0.032s" gainOffsetDb="-14" bins="4:3"/>
<band at="0.064s" energy="2"/><cosine at="1.5s" bins="9:1"></cosine></audio-code>
<script>/* decoder */</script>
</svg>"##;

    #[test]
    fn counts_each_role() {
        let (layers, problems) = inspect(SCENE);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(layers.shapes, 2);
        assert_eq!(layers.gradients, 1);
        assert_eq!((layers.groups, layers.named_groups), (1, 1));
        assert_eq!(layers.text_elements, 1);
        assert_eq!((layers.animations, layers.keyframes), (1, 1));
        assert_eq!(layers.motion_seconds, Some(5.0));
        assert!(layers.loops);
        assert_eq!((layers.audio_windows, layers.noise_bands), (3, 1));
        assert_eq!(
            (layers.audio_start, layers.audio_end),
            (Some(0.0), Some(1.5))
        );
        assert_eq!(layers.scripts, 1);
        let summary = layers.summary();
        assert!(summary.starts_with("moves for 5.0 s (loops)"), "{summary}");
        assert!(summary.contains("3 audio window(s) and 1 noise band(s), 0.0-1.5 s"));
    }

    #[test]
    fn malformed_windows_are_named() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><cosine gainOffsetDb="x" bins="50:-9 51 a:2"/><cosine at="soon"/></svg>"#;
        let (_, problems) = inspect(svg);
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert!(messages[0].contains("no at time"));
        assert!(messages[1].contains("gainOffsetDb"));
        assert!(messages[2].contains("\"51\", \"a:2\""));
        assert!(messages[3].contains("\"soon\""));
    }

    #[test]
    fn timing_functions_do_not_split_or_repeat_an_animation() {
        let (end, loops) = css_animation_end(
            "#a { animation: spin 2s cubic-bezier(0.1, 0.7, 1, 0.1) 1s; } \
             #b { animation: tick 1s steps(4, end) 3, fade 0.5s ease 0.25s; }",
        );
        assert_eq!(end, Some(3.0));
        assert!(!loops);
    }

    #[test]
    fn clock_values_read_as_seconds() {
        assert_eq!(clock_seconds("9.536s"), Some(9.536));
        assert_eq!(clock_seconds("250ms"), Some(0.25));
        assert_eq!(clock_seconds("2"), Some(2.0));
        assert_eq!(clock_seconds("1min"), Some(60.0));
        assert_eq!(clock_seconds("01:02.5"), Some(62.5));
        assert_eq!(clock_seconds("click"), None);
    }

    #[test]
    fn stripping_audio_keeps_everything_else() {
        let (stripped, removed) = strip_audio(SCENE);
        assert_eq!(removed, 4);
        assert!(!stripped.contains("<cosine") && !stripped.contains("<band"));
        assert!(
            stripped.contains("<audio-code>\n</audio-code>"),
            "{stripped}"
        );
        assert!(stripped.contains("Up it goes") && stripped.contains("<script>"));
        let (layers, _) = inspect(&stripped);
        assert_eq!(layers.shapes, 2);
        assert!(!layers.has_audio());
    }

    #[test]
    fn a_still_frame_has_no_motion_sound_or_script() {
        let (still, removed) = still_frame(SCENE);
        assert_eq!(removed, 6);
        let (layers, _) = inspect(&still);
        assert_eq!((layers.animations, layers.scripts), (0, 0));
        assert!(!layers.has_audio());
        assert!(still.contains("kite") && still.contains("Up it goes"));
    }

    #[test]
    fn a_still_picture_is_not_media() {
        let (layers, _) = inspect(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="5" height="5"/></svg>"#,
        );
        assert!(!layers.is_media());
        assert_eq!(layers.summary(), "");
    }
}
