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
//! draws one still frame with no sound. Their layout here follows the Qwen-SVG
//! technical report (December 2026): an `<audio profile="mdct-r16000-h512-q9-…"
//! rate="16000" samples="…">` element holds `<g at=".." gainDb="..">` spans of
//! up to 16 frames, each frame a `<cosine at="3.296s" gainOffsetDb="12"
//! bins="27:-3 52:-3,8,7">` whose `at` lies on the hop grid and whose `bins`
//! are runs of a starting bin and up to 16 quantised coefficients, and
//! `<band lo=".." hi=".." knots="t:dB ..">` noise envelopes. Attributes the
//! report does not describe are left alone.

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
    /// Embedded raster or SVG pictures (`<image>`).
    pub images: usize,
    /// `<video>`, HTML `<audio src>`, `<iframe>`, `<object>` and `<embed>`:
    /// media that only a browser showing the SVG inline plays.
    pub embedded_media: usize,
    /// `<script>` elements: the code that plays the audio, among other things.
    pub scripts: usize,
    /// Text shown for a stretch of time: subtitles and captions, from a
    /// `<set>` or `<animate>` of `opacity`, `visibility` or `display` inside
    /// the `<text>`. In document order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub captions: Vec<Caption>,
    /// The `at` time of every audio window, in document order.
    #[serde(skip)]
    pub window_times: Vec<f64>,
    /// What the `<audio>` element declares, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_format: Option<AudioFormat>,
}

/// The format an `<audio>` element declares: its `profile`, such as
/// `mdct-r16000-h512-q9-legacybg` (rate 16 kHz, a hop of 512 samples,
/// coefficients from -9 to 9), and its `rate` and `samples`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AudioFormat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// Samples between frames.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hop: Option<u32>,
    /// The largest quantised coefficient the profile allows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub q_max: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samples: Option<u64>,
}

impl AudioFormat {
    /// Read the `profile`, `rate` and `samples` of an `<audio>` element.
    pub fn from_element(element: &BytesStart<'_>) -> Self {
        let mut format = Self {
            profile: attribute(element, b"profile"),
            rate: attribute(element, b"rate").and_then(|rate| rate.trim().parse().ok()),
            samples: attribute(element, b"samples").and_then(|n| n.trim().parse().ok()),
            ..Self::default()
        };
        for part in format.profile.clone().unwrap_or_default().split('-') {
            let number = |prefix: char| {
                part.strip_prefix(prefix)
                    .and_then(|digits| digits.parse::<u32>().ok())
            };
            if let Some(rate) = number('r') {
                format.rate.get_or_insert(rate);
            } else if let Some(hop) = number('h') {
                format.hop = Some(hop);
            } else if let Some(q) = number('q') {
                format.q_max = Some(q);
            }
        }
        format
    }

    /// The rate the profile names, such as 16000 in `mdct-r16000-…`.
    pub fn profile_rate(&self) -> Option<u32> {
        self.profile.as_deref()?.split('-').find_map(|part| {
            part.strip_prefix('r')
                .and_then(|digits| digits.parse::<u32>().ok())
        })
    }

    /// Seconds between frames.
    pub fn hop_seconds(&self) -> Option<f64> {
        match (self.hop, self.rate) {
            (Some(hop), Some(rate)) if rate > 0 => Some(f64::from(hop) / f64::from(rate)),
            _ => None,
        }
    }

    /// The length the element declares, in seconds.
    pub fn seconds(&self) -> Option<f64> {
        match (self.samples, self.rate) {
            (Some(samples), Some(rate)) if rate > 0 => Some(samples as f64 / f64::from(rate)),
            _ => None,
        }
    }
}

/// A line of text and when it is shown, in seconds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Caption {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

impl Layers {
    /// Captions shown while no audio window starts, in a file that carries
    /// audio: dialogue whose sound is missing or out of step with its text.
    /// A window starting up to `slack` seconds before a caption counts.
    pub fn silent_captions(&self, slack: f64) -> Vec<&Caption> {
        if !self.has_audio() {
            return Vec::new();
        }
        self.captions
            .iter()
            .filter(|caption| {
                !self
                    .window_times
                    .iter()
                    .any(|at| *at >= caption.start - slack && *at < caption.end)
            })
            .collect()
    }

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
            if let Some(format) = &self.audio_format {
                let mut details = Vec::new();
                if let Some(rate) = format.rate {
                    details.push(format!("{rate} Hz"));
                }
                if let Some(hop) = format.hop_seconds() {
                    details.push(format!("{:.0} ms hop", hop * 1000.0));
                }
                if let Some(seconds) = format.seconds() {
                    details.push(format!("{seconds:.1} s declared"));
                }
                if !details.is_empty() {
                    part.push_str(&format!(" ({})", details.join(", ")));
                }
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

/// A `<text>` being read: its depth, its words and when it is shown.
type OpenCaption = (usize, String, Option<(f64, f64)>);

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
    // The <text> being read: its depth, its words and when it is shown.
    let mut caption: Option<OpenCaption> = None;
    let mut depth = 0usize;
    let mut format = AudioFormat::default();
    // The frame span being read: its depth, its start and its frame count.
    let mut span: Option<(usize, f64, usize)> = None;
    let mut audio_depth: Option<usize> = None;
    let extend = |end: f64, motion_end: &mut Option<f64>| {
        if end.is_finite() {
            *motion_end = Some(motion_end.map_or(end, |current: f64| current.max(end)));
        }
    };
    loop {
        let (element, start) = match reader.read_event() {
            Ok(Event::Start(element)) => {
                depth += 1;
                (element.into_owned(), true)
            }
            Ok(Event::Empty(element)) => (element.into_owned(), false),
            Ok(Event::End(end)) => {
                if end.local_name().as_ref() == b"style" {
                    in_style = false;
                }
                if span.as_ref().is_some_and(|(at, _, _)| *at == depth) {
                    span = None;
                }
                if audio_depth == Some(depth) {
                    audio_depth = None;
                    format = AudioFormat::default();
                }
                if caption.as_ref().is_some_and(|(at, _, _)| *at == depth) {
                    let (_, text, shown) = caption.take().expect("checked above");
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if let Some((start, end)) = shown
                        && !text.is_empty()
                    {
                        layers.captions.push(Caption { text, start, end });
                    }
                }
                depth = depth.saturating_sub(1);
                continue;
            }
            Ok(Event::Text(text)) if caption.is_some() => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                let decoded = quick_xml::escape::unescape(&raw)
                    .map(|value| value.into_owned())
                    .unwrap_or(raw);
                if let Some((_, words, _)) = caption.as_mut() {
                    words.push_str(&decoded);
                }
                continue;
            }
            Ok(Event::GeneralRef(reference)) if caption.is_some() => {
                let name = String::from_utf8_lossy(&reference).into_owned();
                let resolved = quick_xml::escape::unescape(&format!("&{name};"))
                    .map(|value| value.into_owned())
                    .unwrap_or_default();
                if let Some((_, words, _)) = caption.as_mut() {
                    words.push_str(&resolved);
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
            b"path" | b"rect" | b"circle" | b"ellipse" | b"line" | b"polygon" | b"polyline" => {
                layers.shapes += 1
            }
            b"image" => {
                layers.shapes += 1;
                layers.images += 1;
            }
            b"linearGradient" | b"radialGradient" => layers.gradients += 1,
            b"audio"
                if attribute(&element, b"src").is_some()
                    && attribute(&element, b"profile").is_none() =>
            {
                layers.embedded_media += 1;
            }
            b"audio" => {
                format = AudioFormat::from_element(&element);
                if let (Some(stated), Some(profile)) = (
                    attribute(&element, b"rate").and_then(|r| r.trim().parse::<u32>().ok()),
                    format.profile_rate(),
                ) && stated != profile
                {
                    problems.push(AudioProblem {
                        message: format!(
                            "<audio> rate {stated} disagrees with its profile's r{profile}; the profile's hop and grid are read at {stated} Hz"
                        ),
                        subject: format.profile.clone(),
                    });
                }
                layers.audio_format = Some(format.clone());
                if start {
                    audio_depth = Some(depth);
                }
            }
            b"video" | b"iframe" | b"object" | b"embed" => layers.embedded_media += 1,
            b"g" => {
                if start && let Some(gain) = attribute(&element, b"gainDb") {
                    let subject = attribute(&element, b"at");
                    if gain.trim().parse::<f64>().map_or(true, |g| !g.is_finite()) {
                        problems.push(AudioProblem {
                            message: format!("<g> gainDb {gain:?} is not a number"),
                            subject: subject.clone(),
                        });
                    }
                    match subject.as_deref().and_then(clock_seconds) {
                        Some(at) => {
                            if let Some(hop) = format.hop_seconds()
                                && ((at / hop) - (at / hop).round()).abs() > 0.02
                            {
                                problems.push(AudioProblem {
                                    message: format!(
                                        "the span at {at} s is not on the {:.0} ms hop grid",
                                        hop * 1000.0
                                    ),
                                    subject: subject.clone(),
                                });
                            }
                            span = Some((depth, at, 0));
                        }
                        None => problems.push(AudioProblem {
                            message: "a <g gainDb> span has no at time to start from".into(),
                            subject,
                        }),
                    }
                }
                layers.groups += 1;
                if attribute(&element, b"id").is_some_and(|id| !id.trim().is_empty()) {
                    layers.named_groups += 1;
                }
            }
            b"text" => {
                layers.text_elements += 1;
                if start && caption.is_none() {
                    caption = Some((depth, String::new(), None));
                }
            }
            b"animate" | b"animateTransform" | b"animateMotion" | b"set" | b"discard" => {
                layers.animations += 1;
                if let Some((_, _, shown)) = caption.as_mut()
                    && let Some(window) = shown_window(&element)
                {
                    *shown =
                        Some(shown.map_or(window, |(a, b)| (a.min(window.0), b.max(window.1))));
                }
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
                if let Some((_, _, frames)) = span.as_mut() {
                    *frames += 1;
                }
                check_window(
                    &element,
                    &mut layers,
                    &mut problems,
                    &format,
                    span.map(|(_, at, frames)| (at, frames)),
                );
            }
            b"band" => {
                layers.noise_bands += 1;
                check_band(&element, &mut problems);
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
    if layers.has_motion()
        && let Ok(scene) = crate::timeline::Scene::parse(svg)
    {
        // The scene follows CSS longhands, iteration counts, negative
        // delays and animations on a caption's groups, which the streaming
        // count above cannot.
        let (end, loops) = scene.motion_end();
        layers.motion_seconds = end;
        layers.loops = loops;
        let length = [
            end,
            format.seconds(),
            layers
                .audio_end
                .map(|e| e + format.hop_seconds().unwrap_or(0.0)),
        ]
        .into_iter()
        .flatten()
        .fold(0.0, f64::max);
        let captions = scene.captions(length);
        if !captions.is_empty() || !layers.captions.is_empty() {
            layers.captions = captions
                .into_iter()
                .map(|(text, start, end)| Caption { text, start, end })
                .collect();
        }
    }
    (layers, problems)
}

/// When a `<set>` or `<animate>` of `opacity`, `visibility` or `display`
/// shows its text: from its first numeric `begin` for its `dur`. One that
/// hides (`to="0"`, `hidden`, `none`) shows nothing.
fn shown_window(element: &BytesStart<'_>) -> Option<(f64, f64)> {
    let property = attribute(element, b"attributeName")?;
    if !matches!(property.trim(), "opacity" | "visibility" | "display") {
        return None;
    }
    if let Some(to) = attribute(element, b"to") {
        let to = to.trim();
        if to == "hidden" || to == "none" || to.parse::<f64>().is_ok_and(|v| v <= 0.0) {
            return None;
        }
    }
    let begin = attribute(element, b"begin")
        .and_then(|begin| {
            begin
                .split(';')
                .filter_map(clock_seconds)
                .min_by(f64::total_cmp)
        })
        .unwrap_or(0.0);
    let duration = attribute(element, b"dur").and_then(|dur| clock_seconds(&dur))?;
    Some((begin, begin + duration))
}

fn widen_audio(layers: &mut Layers, seconds: f64) {
    layers.window_times.push(seconds);
    layers.audio_start = Some(layers.audio_start.map_or(seconds, |s| s.min(seconds)));
    layers.audio_end = Some(layers.audio_end.map_or(seconds, |s| s.max(seconds)));
}

/// Most coefficients one run of `bins` holds, and most frames in a span.
const RUN_LENGTH: usize = 16;

/// `<cosine at="3.296s" gainOffsetDb="12" bins="27:-3 52:-3,8,7"/>`: a time
/// on the hop grid, inside the declared length and the frame span it is in,
/// a gain in decibels, and runs of a starting bin and up to 16 quantised
/// coefficients within the profile's range. `span` is the start of the
/// enclosing `<g at gainDb>` and how many frames it has so far.
fn check_window(
    element: &BytesStart<'_>,
    layers: &mut Layers,
    problems: &mut Vec<AudioProblem>,
    format: &AudioFormat,
    span: Option<(f64, usize)>,
) {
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
            Some(seconds) => {
                widen_audio(layers, seconds);
                if let Some(hop) = format.hop_seconds() {
                    let frames = seconds / hop;
                    if (frames - frames.round()).abs() > 0.02 {
                        problem(format!(
                            "<cosine> at {at:?} is not on the {:.0} ms hop grid of the profile",
                            hop * 1000.0
                        ));
                    }
                    if let Some((start, frames)) = span {
                        let end = start + hop * RUN_LENGTH as f64;
                        if seconds < start - 1e-6 || seconds >= end - 1e-6 {
                            problem(format!(
                                "<cosine> at {at:?} is outside its span, {start:.3}-{end:.3} s"
                            ));
                        }
                        if frames == RUN_LENGTH + 1 {
                            problem(format!(
                                "the span at {start:.3} s holds more than {RUN_LENGTH} frames"
                            ));
                        }
                    }
                }
                if let Some(length) = format.seconds()
                    && seconds > length + 1e-6
                {
                    problem(format!(
                        "<cosine> at {at:?} is after the end of the audio, which declares {length:.3} s"
                    ));
                }
            }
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
    let bins = attribute(element, b"bins").unwrap_or_default();
    if bins.trim().is_empty() {
        problem("<cosine> has no bins, so its window is silent".into());
    } else {
        let mut bad: Vec<String> = bins
            .split_whitespace()
            .filter_map(|run| {
                run_problem(run, format.q_max, format.hop).map(|why| format!("{run:?} ({why})"))
            })
            .take(3)
            .collect();
        let mut used = std::collections::HashSet::new();
        for run in bins.split_whitespace() {
            if let Some((first, values)) = run.split_once(':')
                && let Ok(first) = first.parse::<u32>()
            {
                let count = values.split(',').count() as u32;
                if (first..first.saturating_add(count)).any(|bin| !used.insert(bin))
                    && bad.len() < 3
                {
                    bad.push(format!("{run:?} (sets a bin an earlier run already set)"));
                }
            }
        }
        if !bad.is_empty() {
            problem(format!(
                "<cosine> bins are runs of a starting bin and up to {RUN_LENGTH} coefficients, such as 52:-3,8,7; found {}",
                bad.join(", ")
            ));
        }
    }
}

/// What is wrong with one run of `bins`, such as `52:-3,8,7`.
fn run_problem(run: &str, q_max: Option<u32>, bins: Option<u32>) -> Option<&'static str> {
    let Some((bin, values)) = run.split_once(':') else {
        return Some("no starting bin");
    };
    let Ok(bin) = bin.parse::<u32>() else {
        return Some("the starting bin is not a whole number");
    };
    let values: Vec<&str> = values.split(',').collect();
    if values.len() > RUN_LENGTH {
        return Some("more than 16 coefficients");
    }
    if let Some(bins) = bins
        && bin.saturating_add(values.len() as u32) > bins
    {
        return Some("it runs past the profile's last bin");
    }
    let mut numbers = Vec::new();
    for value in values {
        match value.parse::<i64>() {
            Ok(number) => numbers.push(number),
            Err(_) => return Some("a coefficient is not a whole number"),
        }
    }
    if let Some(q_max) = q_max
        && numbers
            .iter()
            .any(|number| number.unsigned_abs() > u64::from(q_max))
    {
        return Some("a coefficient is outside the profile's range");
    }
    None
}

/// `<band lo="19" hi="32" knots="0s:-50 3.296s:-40"/>`: knots of a time and
/// a level in decibels, in time order.
fn check_band(element: &BytesStart<'_>, problems: &mut Vec<AudioProblem>) {
    let Some(knots) = attribute(element, b"knots") else {
        return;
    };
    let subject = attribute(element, b"id").or_else(|| {
        attribute(element, b"lo").map(|lo| {
            format!(
                "band {lo}-{}",
                attribute(element, b"hi").unwrap_or_default()
            )
        })
    });
    let bound = |name: &[u8]| attribute(element, name).and_then(|v| v.trim().parse::<f64>().ok());
    if let (Some(lo), Some(hi)) = (bound(b"lo"), bound(b"hi"))
        && (lo >= hi || lo < 0.0)
    {
        problems.push(AudioProblem {
            message: format!("<band> lo {lo} and hi {hi} name no bins"),
            subject: subject.clone(),
        });
    }
    let mut previous = f64::NEG_INFINITY;
    for knot in knots.split_whitespace() {
        let parsed = knot.rsplit_once(':').and_then(|(time, level)| {
            Some((
                clock_seconds(time)?,
                level.parse::<f64>().ok().filter(|l| l.is_finite())?,
            ))
        });
        let message = match parsed {
            None => format!("<band> knot {knot:?} is not a time and a level, such as 3.296s:-40"),
            Some((time, _)) if time < previous => {
                format!("<band> knot {knot:?} comes before the knot ahead of it")
            }
            Some((time, _)) => {
                previous = time;
                continue;
            }
        };
        problems.push(AudioProblem {
            message,
            subject: subject.clone(),
        });
        return;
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
            let part = part.trim();
            if part.starts_with(['-', '+']) {
                return None;
            }
            seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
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

/// A mistake in how an SVG is animated: its kind, what is wrong, and the
/// selector it concerns.
#[derive(Clone, Debug, PartialEq)]
pub struct MotionProblem {
    /// `animation-transform`, `animation-origin` or `animation-conflict`.
    pub kind: &'static str,
    pub message: String,
    pub subject: String,
}

/// The `@keyframes` rules and the other rules of a style sheet: each
/// keyframes name with its body, and each rule's selector with its
/// declarations. At-rules other than `@keyframes`, such as `@media`, are
/// left out.
/// A name or selector with the text of its block.
type Block = (String, String);

fn style_rules(css: &str) -> (Vec<Block>, Vec<Block>) {
    let mut keyframes = Vec::new();
    let mut rules = Vec::new();
    let bytes: Vec<char> = css.chars().collect();
    let mut index = 0;
    let mut prelude = String::new();
    while index < bytes.len() {
        let c = bytes[index];
        if c != '{' {
            prelude.push(c);
            index += 1;
            continue;
        }
        // Read the block up to its matching brace.
        let mut depth = 1;
        let mut body = String::new();
        index += 1;
        while index < bytes.len() && depth > 0 {
            match bytes[index] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth > 0 {
                body.push(bytes[index]);
            }
            index += 1;
        }
        let head = prelude.trim().to_string();
        prelude.clear();
        // The at-rule's name is matched in any case, but the keyframes name
        // keeps its own: CSS compares it case-sensitively with the name in
        // `animation`, and `spinWheel` must still match `spinWheel`.
        let lower = head.to_ascii_lowercase();
        if let Some(prefix) = ["@keyframes", "@-webkit-keyframes"]
            .into_iter()
            .find(|prefix| lower.starts_with(prefix))
        {
            keyframes.push((head[prefix.len()..].trim().to_string(), body));
        } else if !head.starts_with('@') && !head.is_empty() {
            rules.push((head, body));
        }
    }
    (keyframes, rules)
}

/// Mistakes in CSS animation that make a part jump, spin around the wrong
/// point or lose a motion, as found when language models animate SVG
/// (Keyframer, arXiv:2402.06071, removed inline transforms before
/// animating for the first reason):
///
/// - `animation-transform`: a rule animates `transform` on an element that
///   has a `transform` attribute. The animation replaces it while it runs,
///   so the part jumps to where it would be without it.
/// - `animation-origin`: a rule rotates or scales without `transform-origin`.
///   An SVG element turns around the page's (0, 0), not its own middle.
/// - `animation-conflict`: one rule runs two animations that both set
///   `transform`; only the last is seen.
pub fn motion_problems(svg: &str) -> Vec<MotionProblem> {
    let mut reader = Reader::from_str(svg);
    let mut style = String::new();
    let mut in_style = false;
    let mut transformed: Vec<String> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                if element.local_name().as_ref() == b"style" {
                    in_style = true;
                }
                if attribute(&element, b"transform").is_some()
                    && let Some(id) = attribute(&element, b"id")
                {
                    transformed.push(id.trim().to_string());
                }
            }
            Ok(Event::End(end)) if end.local_name().as_ref() == b"style" => in_style = false,
            Ok(Event::Text(text)) if in_style => style.push_str(&String::from_utf8_lossy(&text)),
            Ok(Event::CData(text)) if in_style => style.push_str(&String::from_utf8_lossy(&text)),
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let (keyframes, rules) = style_rules(&style);
    let mut problems = Vec::new();
    for (selector, body) in rules {
        let mut names: Vec<String> = Vec::new();
        let mut has_origin = false;
        for declaration in body.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let property = property.trim().to_ascii_lowercase();
            let property = property.trim_start_matches("-webkit-");
            match property {
                "animation" | "animation-name" => {
                    for single in without_parentheses(value).split(',') {
                        if let Some(name) = single
                            .split_whitespace()
                            .find(|token| keyframes.iter().any(|(keyframe, _)| keyframe == token))
                        {
                            names.push(name.to_string());
                        }
                    }
                }
                "transform-origin" => has_origin = true,
                _ => {}
            }
        }
        let moving: Vec<&(String, String)> = keyframes
            .iter()
            .filter(|(name, body)| names.contains(name) && body.contains("transform"))
            .collect();
        if moving.is_empty() {
            continue;
        }
        let subject = selector.split_whitespace().collect::<Vec<_>>().join(" ");
        for part in selector.split(',') {
            if let Some(id) = part.trim().strip_prefix('#')
                && transformed.iter().any(|other| other == id)
            {
                problems.push(MotionProblem {
                    kind: "animation-transform",
                    message: format!(
                        "the animation of #{id} sets transform, which replaces its transform attribute while it runs, so the part jumps; move the attribute to a parent <g> and animate the child"
                    ),
                    subject: subject.clone(),
                });
            }
        }
        if !has_origin
            && moving.iter().any(|(_, body)| {
                body.contains("rotate") || body.contains("scale") || body.contains("skew")
            })
        {
            problems.push(MotionProblem {
                kind: "animation-origin",
                message: format!(
                    "{subject} rotates or scales without transform-origin, so it turns around the page's top-left corner, not its own centre; set transform-origin (with transform-box: fill-box for the element's own box)"
                ),
                subject: subject.clone(),
            });
        }
        if moving.len() > 1 {
            problems.push(MotionProblem {
                kind: "animation-conflict",
                message: format!(
                    "{subject} runs {} animations that all set transform; only the last one is seen. Animate nested groups, one motion each",
                    moving.len()
                ),
                subject,
            });
        }
    }
    problems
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
    // The reader skips a byte order mark and counts positions after it.
    if let Some(rest) = svg.strip_prefix('\u{feff}') {
        let (out, removed) = strip_elements(rest, names);
        return (format!("\u{feff}{out}"), removed);
    }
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
                    let Some(kept) = svg.get(copied..cut_start) else {
                        return (svg.to_string(), 0);
                    };
                    out.push_str(kept);
                    copied = after;
                    removed += 1;
                }
            }
            Event::Empty(element) if depth == 0 && is_audio(&element) => {
                let Some(kept) = svg.get(copied..before) else {
                    return (svg.to_string(), 0);
                };
                out.push_str(kept);
                copied = after;
                removed += 1;
            }
            _ => {}
        }
    }
    out.push_str(svg.get(copied..).unwrap_or_default());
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
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><cosine gainOffsetDb="x" bins="50:-9,3 51 a:2"/><cosine at="soon"/></svg>"#;
        let (_, problems) = inspect(svg);
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(messages.len(), 5, "{messages:?}");
        assert!(messages[4].contains("no bins"));
        assert!(messages[0].contains("no at time"));
        assert!(messages[1].contains("gainOffsetDb"));
        assert!(
            messages[2].contains("\"51\" (no starting bin), \"a:2\" (the starting bin"),
            "{}",
            messages[2]
        );
        assert!(messages[3].contains("\"soon\""));
    }

    /// The layout of the Qwen-SVG technical report: a profile on <audio>,
    /// spans of frames on the hop grid, runs of coefficients, band knots.
    #[test]
    fn audio_follows_its_profile() {
        let good = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><audio profile="mdct-r16000-h512-q9-legacybg" rate="16000" samples="32000"><g at="0.512s" gainDb="-13"><cosine at="0.96s" gainOffsetDb="0" bins="21:6 44:9 66:6"/><cosine at="0.992s" gainOffsetDb="2" bins="75:-2,0,4,-4,2,9,7,4,-3 162:-2,2"/></g><band lo="19" hi="32" knots="0s:-50 0.96s:-40"/></audio></svg>"#;
        let (layers, problems) = inspect(good);
        assert!(problems.is_empty(), "{problems:?}");
        let format = layers.audio_format.as_ref().unwrap();
        assert_eq!(
            (format.rate, format.hop, format.q_max),
            (Some(16000), Some(512), Some(9))
        );
        assert_eq!(format.hop_seconds(), Some(0.032));
        assert_eq!(format.seconds(), Some(2.0));
        assert!(
            layers
                .summary()
                .contains("(16000 Hz, 32 ms hop, 2.0 s declared)")
        );

        let bad = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><audio profile="mdct-r16000-h512-q9" samples="32000"><g at="0s" gainDb="-13"><cosine at="0.05s" bins="3:12"/><cosine at="0.64s" bins="1:1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1"/></g><cosine at="2.4s" bins="1:1"/><band lo="1" hi="2" knots="1s:-40 0.5s:-30"/></audio></svg>"#;
        let (_, problems) = inspect(bad);
        let messages: Vec<&str> = problems.iter().map(|p| p.message.as_str()).collect();
        assert_eq!(messages.len(), 6, "{messages:#?}");
        assert!(messages[0].contains("not on the 32 ms hop grid"));
        assert!(messages[1].contains("outside the profile's range"));
        assert!(messages[2].contains("outside its span, 0.000-0.512 s"));
        assert!(messages[3].contains("more than 16 coefficients"));
        assert!(messages[4].contains("after the end of the audio, which declares 2.000 s"));
        assert!(messages[5].contains("comes before the knot ahead of it"));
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
    fn animation_mistakes_are_named() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><style>
@keyframes spin { to { transform: rotate(360deg) } }
@keyframes hop { 50% { transform: translateY(-5px) } }
@keyframes fade { to { opacity: 0 } }
@media (prefers-reduced-motion) { #wheel { animation: none } }
#wheel { animation: spin 2s linear infinite; }
#ball, .dot { animation: hop 1s, spin 3s; transform-origin: center; }
#ghost { animation: fade 1s; }
#ok { animation: spin 1s steps(4, end); transform-origin: 10px 10px; transform-box: view-box; }
</style><circle id="wheel" r="5" transform="translate(50 50)"/><circle id="ball" r="2"/><circle id="ok" r="2"/></svg>"##;
        let problems = motion_problems(svg);
        let found: Vec<(&str, &str)> = problems
            .iter()
            .map(|p| (p.kind, p.subject.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("animation-transform", "#wheel"),
                ("animation-origin", "#wheel"),
                ("animation-conflict", "#ball, .dot"),
            ],
            "{problems:#?}"
        );
    }

    #[test]
    fn keyframes_names_keep_their_case() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><style>
@keyframes spinWheel { to { transform: rotate(360deg) } }
@-WEBKIT-KEYFRAMES Hop { 50% { transform: translateY(-5px) } }
#w { animation: spinWheel 2s infinite; }
#h { animation: Hop 1s; transform-origin: center; }
#other { animation: spinwheel 2s; }
</style><rect id="w" transform="translate(5 5)" width="10" height="10"/><rect id="h" transform="translate(5 5)" width="10" height="10"/><rect id="other" width="10" height="10"/></svg>"##;
        let found: Vec<(&str, String)> = motion_problems(svg)
            .into_iter()
            .map(|p| (p.kind, p.subject))
            .collect();
        assert_eq!(
            found,
            [
                ("animation-transform", "#w".to_string()),
                ("animation-origin", "#w".to_string()),
                ("animation-transform", "#h".to_string()),
            ],
        );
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

    #[test]
    fn the_review_gaps_are_closed() {
        // A byte order mark no longer shifts the cut, and multibyte text
        // survives it.
        let bom = "\u{feff}<svg xmlns=\"http://www.w3.org/2000/svg\">éab<cosine at=\"0s\"/></svg>";
        let (still, removed) = still_frame(bom);
        assert_eq!(removed, 1);
        assert_eq!(
            still,
            "\u{feff}<svg xmlns=\"http://www.w3.org/2000/svg\">éab</svg>"
        );
        // The rate disagreeing with the profile, bins past the last one,
        // runs that overlap, bands with no bins and a span off the grid.
        let svg = r#"<svg><audio profile="mdct-r16000-h512-q9" rate="44100"><g at="0.01s" gainDb="loud"><cosine at="0s" bins="510:1,2,3 27:1,2 28:5"/></g><band lo="9" hi="3" knots="0s:NaN"/></audio></svg>"#;
        let (_, problems) = inspect(svg);
        let all = problems
            .iter()
            .map(|p| p.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "disagrees with its profile",
            "not a number",
            "hop grid",
            "past the profile's last bin",
            "already set",
            "name no bins",
            "not a time and a level",
        ] {
            assert!(all.contains(expected), "{expected}: {all}");
        }
        // A signed clock value is not read as positive.
        assert_eq!(clock_seconds("-0:01"), None);
        // An HTML <audio src> is media, not CodeAudio, and <discard> moves.
        let (layers, _) = inspect(
            r#"<svg><foreignObject><audio src="a.mp3"/><video src="v.mp4"/></foreignObject><rect><discard begin="2s"/></rect></svg>"#,
        );
        assert_eq!(layers.embedded_media, 2);
        assert!(layers.audio_format.is_none());
        assert_eq!(layers.animations, 1);
    }

    #[test]
    fn captions_shown_by_keyframes_on_their_group_are_timed() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512"><style>
            @keyframes say { 0%, 25% { opacity: 0 } 25.1%, 60% { opacity: 1 } 60.1%, 100% { opacity: 0 } }
            #sub { animation-name: say; animation-duration: 4s; animation-iteration-count: 1; animation-timing-function: linear }
        </style><text x="5" y="20">Title</text><g id="sub"><text x="256" y="274">Hello <tspan>there</tspan></text></g></svg>"#;
        let (layers, _) = inspect(svg);
        assert_eq!(layers.motion_seconds, Some(4.0));
        assert!(!layers.loops);
        assert_eq!(layers.captions.len(), 1, "{:?}", layers.captions);
        let caption = &layers.captions[0];
        assert_eq!(caption.text, "Hello there");
        assert!(
            (caption.start - 1.0).abs() < 0.05 && (caption.end - 2.4).abs() < 0.05,
            "{caption:?}"
        );
    }
}
