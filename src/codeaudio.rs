//! Turn the sound an SVG carries as code back into a waveform.
//!
//! Qwen-SVG (Qwen team, 2026) writes audio into an SVG as an `<audio>`
//! element of quantised cosine coefficients, which a script in the file
//! plays in a browser. This module does what that script does, without a
//! browser, so the sound can be heard, measured and checked against the
//! captions: [`decode`] returns the samples and [`wav`] writes them as a
//! 16-bit WAV file.
//!
//! The main component follows the technical report exactly. A window of 2N
//! samples and a hop of N (the profile's `h`), frame `m` at `at / hop`
//! starting at output sample (m − 1)·N once one leading hop is trimmed, and
//! for bin k
//!
//! ```text
//! ψ[r] = sin(π/(2N)·(r + ½)) · cos(π/N·(r + ½ + N/2)·(k + ½)),   0 ≤ r < 2N
//! â    = sgn(q) · 10^(g/20) · (|q| / q_max)²,   g = gainDb + gainOffsetDb
//! ```
//!
//! summed over the frames that overlap each sample.
//!
//! The background component is an approximation. The report says that band
//! envelopes are interpolated in decibels and that "a random sequence" fills
//! the bins whose main coefficient is zero, but publishes neither the
//! sequence nor how a level in decibels becomes a coefficient. Here each
//! empty bin of a band gets a pseudo-random coefficient whose size is the
//! band's level, so the noise has the band's loudness over time, and differs
//! sample by sample from what the file's own script plays. [`Decoded`] says
//! when background noise was added.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;

use crate::layers::clock_seconds;
use crate::prompt::attribute;

/// The longest sound decoded, in seconds. Longer declarations are refused
/// rather than allocated.
pub const MAX_SECONDS: f64 = 600.0;
/// The highest sample rate accepted.
pub const MAX_RATE: u32 = 192_000;
/// The largest hop accepted, in samples.
pub const MAX_HOP: u32 = 8_192;
/// Most `<cosine>` and `<band>` elements read.
pub const MAX_ELEMENTS: usize = 200_000;
/// The level above which the whole output is scaled down, when peak limiting
/// is on.
pub const PEAK_LIMIT: f32 = 0.98;

/// How to decode.
#[derive(Clone, Copy, Debug)]
pub struct DecodeOptions {
    /// Fill empty bins with noise at the `<band>` levels.
    pub background: bool,
    /// Scale the whole output down if it would pass [`PEAK_LIMIT`], as the
    /// file's decoder does when peak limiting is on.
    pub limit_peaks: bool,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self {
            background: true,
            limit_peaks: true,
        }
    }
}

/// A decoded waveform.
#[derive(Clone, Debug, Serialize)]
pub struct Decoded {
    pub rate: u32,
    /// Samples between frames.
    pub hop: u32,
    #[serde(skip)]
    pub samples: Vec<f32>,
    /// Main-component frames and the coefficients they hold.
    pub frames: usize,
    pub coefficients: usize,
    /// `<band>` envelopes read, and whether their noise was added.
    pub bands: usize,
    pub background: bool,
    /// How much the output was scaled down to stay under the peak limit;
    /// 1 when it was not.
    pub scale: f32,
    /// The loudest sample before scaling.
    pub peak: f32,
    /// What was skipped or guessed, for a person to read.
    pub notes: Vec<String>,
}

impl Decoded {
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }

    /// Loudness in dBFS (root mean square) of each `step` seconds, from the
    /// start. Silence reads as -120.
    pub fn loudness(&self, step: f64) -> Vec<f64> {
        let size = ((step * f64::from(self.rate)).round() as usize).max(1);
        self.samples
            .chunks(size)
            .map(|chunk| {
                let power =
                    chunk.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / chunk.len() as f64;
                if power <= 1e-12 {
                    -120.0
                } else {
                    10.0 * power.log10()
                }
            })
            .collect()
    }

    /// Stretches where the sound is louder than `threshold` dBFS, measured
    /// every 50 ms, with gaps shorter than `gap` seconds closed.
    pub fn sounding(&self, threshold: f64, gap: f64) -> Vec<(f64, f64)> {
        let step = 0.05;
        let mut spans: Vec<(f64, f64)> = Vec::new();
        for (i, level) in self.loudness(step).into_iter().enumerate() {
            if level < threshold {
                continue;
            }
            let start = i as f64 * step;
            let end = (start + step).min(self.seconds());
            match spans.last_mut() {
                Some(last) if start - last.1 <= gap + 1e-9 => last.1 = end,
                _ => spans.push((start, end)),
            }
        }
        spans
    }

    /// Loudness in dBFS between two times, in seconds.
    pub fn loudness_between(&self, start: f64, end: f64) -> f64 {
        let rate = f64::from(self.rate);
        let from = ((start.max(0.0) * rate) as usize).min(self.samples.len());
        let to = ((end.max(0.0) * rate) as usize).min(self.samples.len());
        if to <= from {
            return -120.0;
        }
        let power = self.samples[from..to]
            .iter()
            .map(|s| f64::from(*s).powi(2))
            .sum::<f64>()
            / (to - from) as f64;
        if power <= 1e-12 {
            -120.0
        } else {
            10.0 * power.log10()
        }
    }
}

/// Why a file's audio could not be decoded.
#[derive(Debug, PartialEq)]
pub enum DecodeError {
    /// The file has no `<audio>` element holding `<cosine>` or `<band>`.
    NoAudio,
    /// The `<audio>` element does not say what it needs to.
    Format(String),
    /// The sound is longer, faster or larger than the limits.
    TooLarge(String),
    /// The markup does not parse.
    Markup(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAudio => write!(f, "the SVG has no <audio> element with <cosine> or <band>"),
            Self::Format(why) | Self::TooLarge(why) => f.write_str(why),
            Self::Markup(why) => write!(f, "the SVG does not parse: {why}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// One `<band>` envelope: bins `lo..hi` and its knots in seconds and dB.
struct Band {
    lo: usize,
    hi: usize,
    knots: Vec<(f64, f64)>,
}

impl Band {
    fn level(&self, seconds: f64) -> Option<f64> {
        let first = self.knots.first()?;
        let last = self.knots.last()?;
        if seconds <= first.0 {
            return Some(first.1);
        }
        if seconds >= last.0 {
            return Some(last.1);
        }
        let after = self.knots.iter().position(|(t, _)| *t > seconds)?;
        let (t0, l0) = self.knots[after - 1];
        let (t1, l1) = self.knots[after];
        if t1 - t0 <= f64::EPSILON {
            return Some(l1);
        }
        Some(l0 + (l1 - l0) * (seconds - t0) / (t1 - t0))
    }
}

/// What the `<audio>` element and its children say, before synthesis.
struct Code {
    rate: u32,
    hop: u32,
    q_max: u32,
    samples: Option<u64>,
    /// Frame index → (bin, weight).
    frames: std::collections::BTreeMap<i64, Vec<(usize, f64)>>,
    coefficients: usize,
    bands: Vec<Band>,
    notes: Vec<String>,
    /// `<cosine>` and `<band>` elements read, usable or not.
    seen: usize,
}

/// Decode the first `<audio>` element of `svg` into samples.
pub fn decode(svg: &str, options: DecodeOptions) -> Result<Decoded, DecodeError> {
    let code = read(svg)?;
    synthesize(code, options)
}

fn number(element: &BytesStart<'_>, name: &[u8]) -> Option<f64> {
    attribute(element, name)
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

fn read(svg: &str) -> Result<Code, DecodeError> {
    let mut reader = Reader::from_str(svg);
    let mut code: Option<Code> = None;
    // Depth of the <audio> element being read, and of the <g> span in it.
    let mut depth = 0usize;
    let mut audio_depth: Option<usize> = None;
    let mut span: Option<(usize, f64)> = None;
    let mut elements = 0usize;
    let mut done = false;
    while !done {
        let (element, start) = match reader.read_event() {
            Ok(Event::Start(element)) => {
                depth += 1;
                (element, true)
            }
            Ok(Event::Empty(element)) => (element, false),
            Ok(Event::End(_)) => {
                if span.is_some_and(|(at, _)| at == depth) {
                    span = None;
                }
                if audio_depth == Some(depth) {
                    // Only the first <audio> element with code is decoded.
                    if code.as_ref().is_some_and(|c| c.seen > 0) {
                        done = true;
                    } else {
                        code = None;
                    }
                    audio_depth = None;
                }
                depth = depth.saturating_sub(1);
                continue;
            }
            Ok(Event::Eof) => break,
            Err(error) => return Err(DecodeError::Markup(error.to_string())),
            Ok(_) => continue,
        };
        let name = element.local_name();
        match name.as_ref() {
            b"audio" if audio_depth.is_none() && start => {
                audio_depth = Some(depth);
                code = Some(header(&element)?);
            }
            b"g" if audio_depth.is_some() && start => {
                if attribute(&element, b"at").is_some_and(|at| clock_seconds(&at).is_some()) {
                    span = Some((depth, number(&element, b"gainDb").unwrap_or(0.0)));
                }
            }
            b"cosine" | b"band" if audio_depth.is_some() => {
                elements += 1;
                if elements > MAX_ELEMENTS {
                    return Err(DecodeError::TooLarge(format!(
                        "the audio has more than {MAX_ELEMENTS} <cosine> and <band> elements"
                    )));
                }
                let code = code.as_mut().expect("set with audio_depth");
                code.seen += 1;
                if name.as_ref() == b"cosine" {
                    frame(&element, span.map_or(0.0, |(_, gain)| gain), code);
                } else {
                    band(&element, code);
                }
            }
            _ => {}
        }
    }
    match code {
        Some(code) if code.seen > 0 => Ok(code),
        _ => Err(DecodeError::NoAudio),
    }
}

fn header(element: &BytesStart<'_>) -> Result<Code, DecodeError> {
    let format = crate::layers::AudioFormat::from_element(element);
    let rate = format.rate.ok_or_else(|| {
        DecodeError::Format(
            "the <audio> element gives no rate, in its rate attribute or profile".into(),
        )
    })?;
    if rate == 0 || rate > MAX_RATE {
        return Err(DecodeError::TooLarge(format!(
            "a rate of {rate} Hz is outside 1-{MAX_RATE} Hz"
        )));
    }
    let hop = format.hop.ok_or_else(|| {
        DecodeError::Format(
            "the <audio> profile names no hop, such as h512 in mdct-r16000-h512-q9".into(),
        )
    })?;
    if !(2..=MAX_HOP).contains(&hop) {
        return Err(DecodeError::TooLarge(format!(
            "a hop of {hop} samples is outside 2-{MAX_HOP}"
        )));
    }
    let mut notes = Vec::new();
    let q_max = match format.q_max {
        Some(0) | None => {
            notes.push("the profile names no coefficient range; q9 (-9 to 9) was assumed".into());
            9
        }
        Some(q) => q,
    };
    if let Some(profile) = &format.profile
        && !profile.starts_with("mdct-")
    {
        notes.push(format!(
            "profile {profile:?} is not an mdct profile; it was decoded as one"
        ));
    }
    if let Some(samples) = format.samples
        && samples as f64 / f64::from(rate) > MAX_SECONDS
    {
        return Err(DecodeError::TooLarge(format!(
            "the audio declares {:.0} s; at most {MAX_SECONDS:.0} s is decoded",
            samples as f64 / f64::from(rate)
        )));
    }
    Ok(Code {
        rate,
        hop,
        q_max,
        samples: format.samples,
        frames: Default::default(),
        coefficients: 0,
        bands: Vec::new(),
        notes,
        seen: 0,
    })
}

fn note(code: &mut Code, message: String) {
    if code.notes.len() < 20 && !code.notes.contains(&message) {
        code.notes.push(message);
    }
}

fn frame(element: &BytesStart<'_>, span_gain: f64, code: &mut Code) {
    let Some(at) = attribute(element, b"at").and_then(|at| clock_seconds(&at)) else {
        note(
            code,
            "a <cosine> without a readable at time was skipped".into(),
        );
        return;
    };
    let hop_seconds = f64::from(code.hop) / f64::from(code.rate);
    let index = (at / hop_seconds).round();
    if !index.is_finite() || index < 0.0 || index * hop_seconds > MAX_SECONDS + 1.0 {
        note(
            code,
            format!("a <cosine> at {at} s, outside the audio, was skipped"),
        );
        return;
    }
    let gain = span_gain + number(element, b"gainOffsetDb").unwrap_or(0.0);
    let amplitude = 10f64.powf(gain / 20.0);
    let half = code.hop as usize;
    let q_max = f64::from(code.q_max);
    let mut weights = Vec::new();
    for run in attribute(element, b"bins")
        .unwrap_or_default()
        .split_whitespace()
    {
        let Some((first, values)) = run.split_once(':') else {
            note(
                code,
                format!("bins run {run:?} has no starting bin and was skipped"),
            );
            continue;
        };
        let Ok(first) = first.parse::<usize>() else {
            note(
                code,
                format!("bins run {run:?} has no starting bin and was skipped"),
            );
            continue;
        };
        for (offset, value) in values.split(',').enumerate() {
            let Ok(q) = value.trim().parse::<i64>() else {
                note(
                    code,
                    format!("a coefficient in {run:?} is not a whole number and was skipped"),
                );
                continue;
            };
            let bin = first.saturating_add(offset);
            if bin >= half {
                note(
                    code,
                    format!("bin {bin} is above the profile's {half} bins and was skipped"),
                );
                continue;
            }
            if q == 0 {
                continue;
            }
            let magnitude = (q.unsigned_abs() as f64).min(q_max) / q_max;
            weights.push((bin, q.signum() as f64 * amplitude * magnitude * magnitude));
        }
    }
    code.coefficients += weights.len();
    code.frames.entry(index as i64).or_default().extend(weights);
}

fn band(element: &BytesStart<'_>, code: &mut Code) {
    let half = code.hop as usize;
    let lo = number(element, b"lo")
        .map_or(0, |v| v.max(0.0) as usize)
        .min(half);
    let hi = number(element, b"hi")
        .map_or(half, |v| v.max(0.0) as usize)
        .min(half);
    let mut knots: Vec<(f64, f64)> = attribute(element, b"knots")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|knot| {
            let (time, level) = knot.rsplit_once(':')?;
            let level = level.parse::<f64>().ok().filter(|l| l.is_finite())?;
            Some((clock_seconds(time)?, level))
        })
        .collect();
    knots.sort_by(|a, b| a.0.total_cmp(&b.0));
    if hi <= lo || knots.is_empty() {
        note(code, "a <band> with no bins or no knots was skipped".into());
        return;
    }
    code.bands.push(Band { lo, hi, knots });
}

/// A small deterministic generator, so the same file decodes to the same
/// samples every time.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

fn synthesize(code: Code, options: DecodeOptions) -> Result<Decoded, DecodeError> {
    let half = code.hop as usize;
    let rate = code.rate;
    let last_frame = code.frames.keys().next_back().copied().unwrap_or(0);
    let last_knot = code
        .bands
        .iter()
        .filter_map(|band| band.knots.last().map(|k| k.0))
        .fold(0.0, f64::max);
    let length = match code.samples {
        Some(samples) => samples as usize,
        None => {
            let from_frames = (last_frame as usize + 1) * half;
            let from_bands = (last_knot * f64::from(rate)) as usize;
            from_frames.max(from_bands)
        }
    };
    if length as f64 / f64::from(rate) > MAX_SECONDS {
        return Err(DecodeError::TooLarge(format!(
            "the audio runs {:.0} s; at most {MAX_SECONDS:.0} s is decoded",
            length as f64 / f64::from(rate)
        )));
    }
    let mut notes = code.notes;
    if code.samples.is_none() {
        notes.push(
            "the <audio> element declares no samples; the length was taken from its last frame"
                .into(),
        );
    }
    // Untrimmed: frame m starts at m·N; one hop is trimmed at the end.
    let frame_count = length / half + 2;
    let mut buffer = vec![0f64; (frame_count + 1) * half];
    let background = options.background && !code.bands.is_empty();
    let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
    let mut column = vec![0f64; half];
    let window: Vec<f64> = (0..2 * half)
        .map(|r| (std::f64::consts::PI / (2.0 * half as f64) * (r as f64 + 0.5)).sin())
        .collect();
    let empty = Vec::new();
    for m in 0..frame_count {
        let main = code.frames.get(&(m as i64)).unwrap_or(&empty);
        if main.is_empty() && !background {
            continue;
        }
        column.iter_mut().for_each(|value| *value = 0.0);
        for (bin, weight) in main {
            column[*bin] += weight;
        }
        if background {
            let seconds = m as f64 * half as f64 / f64::from(rate);
            for band in &code.bands {
                let Some(level) = band.level(seconds) else {
                    continue;
                };
                let size = 10f64.powf(level / 20.0);
                for value in &mut column[band.lo..band.hi] {
                    if *value == 0.0 {
                        *value = size * noise.next();
                    }
                }
            }
        }
        add_frame(&column, &window, &mut buffer[m * half..(m + 2) * half]);
    }
    let mut samples: Vec<f32> = buffer
        .iter()
        .skip(half)
        .take(length)
        .map(|value| *value as f32)
        .collect();
    samples.resize(length, 0.0);
    let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
    let scale = if options.limit_peaks && peak > PEAK_LIMIT {
        PEAK_LIMIT / peak
    } else {
        1.0
    };
    if scale < 1.0 {
        samples.iter_mut().for_each(|s| *s *= scale);
    }
    if !code.bands.is_empty() {
        notes.push(if background {
            "background noise follows each <band>'s level but not the file's own random sequence, which is not published".into()
        } else {
            "background noise from <band> was left out".into()
        });
    }
    Ok(Decoded {
        rate,
        hop: code.hop,
        samples,
        frames: code.frames.values().filter(|f| !f.is_empty()).count(),
        coefficients: code.coefficients,
        bands: code.bands.len(),
        background,
        scale,
        peak,
        notes,
    })
}

/// Add one frame's windowed cosines into `out` (2N samples). Each bin's
/// cosine is stepped by rotation rather than recomputed, so a dense frame
/// costs one complex multiply per bin and sample.
fn add_frame(column: &[f64], window: &[f64], out: &mut [f64]) {
    let half = column.len() as f64;
    let mut sum = vec![0f64; out.len()];
    for (k, weight) in column.iter().enumerate() {
        if *weight == 0.0 {
            continue;
        }
        let step = std::f64::consts::PI / half * (k as f64 + 0.5);
        let phase = step * (0.5 + half / 2.0);
        let (mut re, mut im) = (phase.cos(), phase.sin());
        let (step_re, step_im) = (step.cos(), step.sin());
        for (r, value) in sum.iter_mut().enumerate() {
            *value += weight * re;
            let next_re = re * step_re - im * step_im;
            im = re * step_im + im * step_re;
            re = next_re;
            // Keep the rotation on the unit circle over long frames.
            if r % 256 == 255 {
                let norm = (re * re + im * im).sqrt();
                re /= norm;
                im /= norm;
            }
        }
    }
    for ((out, value), w) in out.iter_mut().zip(sum).zip(window) {
        *out += value * w;
    }
}

/// Write samples as a mono 16-bit PCM WAV file.
pub fn wav(decoded: &Decoded) -> Vec<u8> {
    let data = decoded.samples.len() * 2;
    let mut bytes = Vec::with_capacity(44 + data);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + data) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&decoded.rate.to_le_bytes());
    bytes.extend_from_slice(&(decoded.rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data as u32).to_le_bytes());
    for sample in &decoded.samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 512;

    fn svg(body: &str, samples: usize) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><audio profile="mdct-r16000-h512-q9-legacybg" rate="16000" samples="{samples}">{body}</audio></svg>"#
        )
    }

    fn basis(r: usize, k: usize) -> f64 {
        let n = N as f64;
        let r = r as f64;
        (std::f64::consts::PI / (2.0 * n) * (r + 0.5)).sin()
            * (std::f64::consts::PI / n * (r + 0.5 + n / 2.0) * (k as f64 + 0.5)).cos()
    }

    #[test]
    fn one_cosine_matches_the_report() {
        // Frame 3 (0.096 s) starts at output sample 2N once a hop is trimmed.
        let file = svg(
            r#"<g at="0s" gainDb="-6"><cosine at="0.096s" gainOffsetDb="0" bins="21:6"/></g>"#,
            16_000,
        );
        let decoded = decode(file.as_str(), DecodeOptions::default()).unwrap();
        let weight = 10f64.powf(-6.0 / 20.0) * (6.0f64 / 9.0).powi(2);
        for r in [0, 100, 511, 512, 900, 1023] {
            let expected = weight * basis(r, 21);
            let got = f64::from(decoded.samples[2 * N + r]);
            assert!((got - expected).abs() < 1e-5, "r={r}: {got} vs {expected}");
        }
        assert_eq!(decoded.samples[2 * N - 1], 0.0);
        assert_eq!(decoded.samples[4 * N], 0.0);
        assert_eq!((decoded.frames, decoded.coefficients), (1, 1));
        assert_eq!(decoded.samples.len(), 16_000);
    }

    #[test]
    fn doubling_a_coefficient_quadruples_its_amplitude() {
        let peak = |q: i32| {
            let file = svg(
                &format!(r#"<g at="0s" gainDb="0"><cosine at="0.032s" bins="27:{q}"/></g>"#),
                4_000,
            );
            let decoded = decode(&file, DecodeOptions::default()).unwrap();
            decoded.samples.iter().fold(0f32, |p, s| p.max(s.abs()))
        };
        let ratio = peak(-6) / peak(-3);
        assert!((ratio - 4.0).abs() < 1e-3, "{ratio}");
    }

    #[test]
    fn runs_cover_consecutive_bins_and_span_gain_adds() {
        let file = svg(
            r#"<g at="0s" gainDb="-13"><cosine at="0.032s" gainOffsetDb="3" bins="52:-3,8,7"/></g>"#,
            4_000,
        );
        let decoded = decode(&file, DecodeOptions::default()).unwrap();
        assert_eq!(decoded.coefficients, 3);
        let amplitude = 10f64.powf(-10.0 / 20.0);
        let expected: f64 = [(52, -3.0), (53, 8.0), (54, 7.0)]
            .iter()
            .map(|(k, q): &(usize, f64)| {
                q.signum() * amplitude * (q.abs() / 9.0).powi(2) * basis(300, *k)
            })
            .sum();
        // Frame 1 starts at output sample 0.
        assert!((f64::from(decoded.samples[300]) - expected).abs() < 1e-5);
    }

    #[test]
    fn overlapping_frames_add() {
        let one = |at: &str| {
            decode(
                &svg(
                    &format!(r#"<g at="0s" gainDb="0"><cosine at="{at}" bins="10:9"/></g>"#),
                    4_000,
                ),
                DecodeOptions {
                    limit_peaks: false,
                    ..Default::default()
                },
            )
            .unwrap()
            .samples
        };
        let both = decode(
            &svg(r#"<g at="0s" gainDb="-20"><cosine at="0.032s" gainOffsetDb="20" bins="10:9"/><cosine at="0.064s" gainOffsetDb="20" bins="10:9"/></g>"#, 4_000),
            DecodeOptions { limit_peaks: false, ..Default::default() },
        )
        .unwrap()
        .samples;
        let (a, b) = (one("0.032s"), one("0.064s"));
        for n in (0..3 * N).step_by(37) {
            assert!((both[n] - (a[n] + b[n])).abs() < 1e-5);
        }
    }

    #[test]
    fn bands_add_noise_at_their_level_and_can_be_left_out() {
        let file = svg(r#"<band lo="20" hi="40" knots="0s:-30 0.5s:-30"/>"#, 8_000);
        let with = decode(&file, DecodeOptions::default()).unwrap();
        assert!(with.background);
        let level = with.loudness_between(0.1, 0.4);
        assert!(level > -40.0 && level < -15.0, "{level}");
        let without = decode(
            &file,
            DecodeOptions {
                background: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(without.loudness_between(0.1, 0.4), -120.0);
        // The same file decodes to the same samples.
        assert_eq!(
            with.samples,
            decode(&file, DecodeOptions::default()).unwrap().samples
        );
    }

    #[test]
    fn peaks_are_limited_by_scaling_everything() {
        let body: String = (0..40)
            .map(|k| format!(r#"<cosine at="0.032s" bins="{k}:9"/>"#))
            .collect();
        let file = svg(&format!(r#"<g at="0s" gainDb="6">{body}</g>"#), 4_000);
        let decoded = decode(&file, DecodeOptions::default()).unwrap();
        assert!(decoded.peak > PEAK_LIMIT && decoded.scale < 1.0);
        let peak = decoded.samples.iter().fold(0f32, |p, s| p.max(s.abs()));
        assert!((peak - PEAK_LIMIT).abs() < 1e-4);
    }

    #[test]
    fn limits_and_missing_parts_are_refused() {
        assert_eq!(
            decode("<svg/>", DecodeOptions::default()).unwrap_err(),
            DecodeError::NoAudio
        );
        let long = svg(r#"<cosine at="0s" bins="1:1"/>"#, 16_000 * 3_600);
        assert!(matches!(
            decode(&long, DecodeOptions::default()),
            Err(DecodeError::TooLarge(_))
        ));
        let no_hop =
            r#"<svg><audio rate="16000" samples="100"><cosine at="0s" bins="1:1"/></audio></svg>"#;
        assert!(matches!(
            decode(no_hop, DecodeOptions::default()),
            Err(DecodeError::Format(_))
        ));
        let far = svg(
            r#"<cosine at="1e300s" bins="1:1"/><cosine at="0.032s" bins="600:9 2:x"/>"#,
            1_000,
        );
        let decoded = decode(&far, DecodeOptions::default()).unwrap();
        assert_eq!(decoded.coefficients, 0);
        assert!(decoded.notes.len() >= 2, "{:?}", decoded.notes);
    }

    #[test]
    fn wav_has_a_header_and_one_sample_per_two_bytes() {
        let file = svg(r#"<cosine at="0.032s" bins="5:9"/>"#, 1_000);
        let decoded = decode(&file, DecodeOptions::default()).unwrap();
        let bytes = wav(&decoded);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(bytes.len(), 44 + 2_000);
        assert_eq!(
            u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            16_000
        );
    }
}
