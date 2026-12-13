//! Bounded SubRip (SRT), WebVTT and ASS/SSA subtitle previews.
//!
//! Cue text and timing are rendered as inert text. No HTML, script, style,
//! media, or external reference from a track is executed or fetched.

use std::borrow::Cow;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::document::html::{HtmlBlock, render_blocks_to_pages};
use crate::error::{Error, Result};

const MAX_SUBTITLE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SUBTITLE_LINES: usize = 1_000_000;
const MAX_SUBTITLE_LINE_BYTES: usize = 1024 * 1024;
const MAX_CUES: usize = 100_000;
const MAX_CUE_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOTAL_TEXT_BYTES: usize = 32 * 1024 * 1024;
const MAX_IDENTIFIER_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SubtitleKind {
    Srt,
    Vtt,
    /// Advanced SubStation Alpha (`.ass`) and SubStation Alpha (`.ssa`).
    Ass,
}

impl SubtitleKind {
    fn label(self) -> &'static str {
        match self {
            Self::Srt => "SubRip subtitles",
            Self::Vtt => "WebVTT subtitles",
            Self::Ass => "ASS/SSA subtitles",
        }
    }

    fn source_format(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Ass => "ass",
        }
    }
}

#[derive(Default)]
struct ParseWarnings {
    malformed_blocks: usize,
    comments: usize,
    metadata_blocks: usize,
    cue_settings: usize,
    inline_markup: usize,
    controls: usize,
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
    kind: SubtitleKind,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_SUBTITLE_BYTES),
        kind.label(),
    )?;
    let (text, encoding_note) = decode_subtitle_input(bytes, kind)?;
    let (blocks, mut warnings) = parse_blocks(&text, kind)?;
    if let Some(note) = encoding_note {
        warnings.push(note.into());
    }
    let mut page_sink = SubtitlePageSink {
        inner: sink,
        warnings: &warnings,
        kind,
    };
    render_blocks_to_pages(&blocks, &mut page_sink, options)?;
    Ok(warnings)
}

struct SubtitlePageSink<'a> {
    inner: &'a mut dyn PageConsumer,
    warnings: &'a [String],
    kind: SubtitleKind,
}

impl PageConsumer for SubtitlePageSink<'_> {
    fn consume(&mut self, mut page: crate::ir::Page) -> Result<()> {
        page.source_format = self.kind.source_format().into();
        if page.title.is_empty() {
            page.title = self.kind.label().into();
        }
        for warning in self.warnings {
            page.warn(warning.clone());
        }
        self.inner.consume(page)
    }
}

pub(crate) fn looks_like_subtitle_prefix(prefix: &[u8]) -> Option<SubtitleKind> {
    let text = String::from_utf8_lossy(prefix);
    let normalized = text.trim_start_matches('\u{feff}');
    if normalized
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .is_some_and(|line| line.eq_ignore_ascii_case("[Script Info]"))
    {
        return Some(SubtitleKind::Ass);
    }
    if normalized.lines().next().is_some_and(|line| {
        line == "WEBVTT" || line.starts_with("WEBVTT ") || line.starts_with("WEBVTT\t")
    }) {
        return Some(SubtitleKind::Vtt);
    }
    for line in normalized.lines().take(64) {
        if let Some((start, end)) = line.split_once("-->") {
            if parse_timestamp(start.trim(), SubtitleKind::Srt).is_some()
                && end
                    .split_whitespace()
                    .next()
                    .is_some_and(|end| parse_timestamp(end, SubtitleKind::Srt).is_some())
            {
                return Some(SubtitleKind::Srt);
            }
            if parse_timestamp(start.trim(), SubtitleKind::Vtt).is_some()
                && end
                    .split_whitespace()
                    .next()
                    .is_some_and(|end| parse_timestamp(end, SubtitleKind::Vtt).is_some())
            {
                return Some(SubtitleKind::Vtt);
            }
        }
    }
    None
}

fn parse_blocks(text: &str, kind: SubtitleKind) -> Result<(Vec<HtmlBlock>, Vec<String>)> {
    let normalized_storage = normalize_line_terminators(text);
    let normalized = normalized_storage.trim_start_matches('\u{feff}');
    validate(normalized, kind)?;
    if kind == SubtitleKind::Ass {
        return parse_ass_blocks(normalized);
    }
    let mut lines = normalized
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .peekable();
    let mut header = None::<String>;
    let mut warnings = ParseWarnings::default();
    if kind == SubtitleKind::Vtt {
        let first = lines.next().unwrap_or_default();
        if !(first == "WEBVTT" || first.starts_with("WEBVTT ") || first.starts_with("WEBVTT\t")) {
            return Err(Error::InvalidInput(
                "WebVTT input must start with the WEBVTT signature".into(),
            ));
        }
        let suffix = first.strip_prefix("WEBVTT").unwrap_or_default().trim();
        if !suffix.is_empty() {
            let (suffix, had_controls) = sanitize_text(suffix);
            warnings.controls += usize::from(had_controls);
            header = Some(suffix);
        }
        while lines.peek().is_some_and(|line| !line.trim().is_empty()) {
            let line = lines.next().unwrap_or_default().trim();
            if !line.is_empty() {
                let (line, had_controls) = sanitize_text(line);
                warnings.controls += usize::from(had_controls);
                header = Some(match header.take() {
                    Some(existing) => format!("{existing} · {line}"),
                    None => line,
                });
                if header
                    .as_ref()
                    .is_some_and(|header| header.len() > MAX_TOTAL_TEXT_BYTES)
                {
                    return Err(Error::LimitExceeded(format!(
                        "WebVTT header exceeds {MAX_TOTAL_TEXT_BYTES} bytes"
                    )));
                }
            }
        }
    }

    let mut blocks = vec![HtmlBlock::Heading {
        level: 1,
        text: kind.label().into(),
    }];
    let mut rendered_text_bytes = 0usize;
    if let Some(header) = header {
        let (header, had_controls) = sanitize_text(&header);
        warnings.controls += usize::from(had_controls);
        rendered_text_bytes = "Track: ".len() + header.len();
        if rendered_text_bytes > MAX_TOTAL_TEXT_BYTES {
            return Err(Error::LimitExceeded(format!(
                "subtitle text exceeds {MAX_TOTAL_TEXT_BYTES} bytes"
            )));
        }
        blocks.push(HtmlBlock::Paragraph {
            text: format!("Track: {header}"),
        });
    }

    let mut cue_count = 0usize;
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let first_line = line.trim();
        if kind == SubtitleKind::Vtt
            && (first_line == "NOTE"
                || first_line.starts_with("NOTE ")
                || first_line.starts_with("NOTE\t"))
        {
            warnings.comments = warnings.comments.saturating_add(1);
            while lines.peek().is_some_and(|line| !line.trim().is_empty()) {
                lines.next();
            }
            continue;
        }
        if kind == SubtitleKind::Vtt && (first_line == "STYLE" || first_line == "REGION") {
            warnings.metadata_blocks = warnings.metadata_blocks.saturating_add(1);
            while lines.peek().is_some_and(|line| !line.trim().is_empty()) {
                lines.next();
            }
            continue;
        }

        let mut cue_lines = vec![line];
        while lines.peek().is_some_and(|line| !line.trim().is_empty()) {
            cue_lines.push(lines.next().unwrap_or_default());
            if cue_lines.len() > MAX_SUBTITLE_LINES {
                return Err(Error::LimitExceeded(format!(
                    "{} cue contains too many lines",
                    kind.label()
                )));
            }
        }

        let timing_index = cue_lines
            .iter()
            .take(2)
            .position(|line| line.contains("-->"));
        let Some(timing_index) = timing_index else {
            warnings.malformed_blocks = warnings.malformed_blocks.saturating_add(1);
            continue;
        };
        let Some((start, end, has_settings)) = parse_timing(cue_lines[timing_index], kind) else {
            warnings.malformed_blocks = warnings.malformed_blocks.saturating_add(1);
            continue;
        };
        if start > end {
            warnings.malformed_blocks = warnings.malformed_blocks.saturating_add(1);
            continue;
        }
        if has_settings {
            warnings.cue_settings = warnings.cue_settings.saturating_add(1);
        }

        let identifier = if timing_index == 1 {
            let id = cue_lines[0].trim();
            if id.len() > MAX_IDENTIFIER_BYTES {
                warnings.malformed_blocks = warnings.malformed_blocks.saturating_add(1);
                continue;
            }
            let (id, had_controls) = sanitize_text(id);
            warnings.controls += usize::from(had_controls);
            Some(id)
        } else {
            None
        };
        let mut cue_text = String::new();
        let mut vtt = (kind == SubtitleKind::Vtt).then(WebVttMarkup::default);
        let text_lines = &cue_lines[timing_index + 1..];
        for (line_index, text_line) in text_lines.iter().enumerate() {
            if !cue_text.is_empty() {
                cue_text.push_str(" · ");
            }
            let (clean, had_markup, had_controls) = flatten_markup(text_line, vtt.as_mut());
            // WebVTT escapes `&`, `<` and `>` as character references, and
            // SubRip files made from ASS scripts carry `{\an8}`-style
            // override tags; both used to show up literally in the cue.
            let (clean, had_overrides) = match kind {
                SubtitleKind::Vtt => (decode_character_references(&clean), false),
                SubtitleKind::Srt | SubtitleKind::Ass => strip_override_tags(&clean),
            };
            let had_markup = had_markup || had_overrides;
            warnings.inline_markup += usize::from(had_markup);
            warnings.controls += usize::from(had_controls);
            cue_text.push_str(&clean);
            if line_index + 1 == text_lines.len()
                && let Some(vtt) = &vtt
            {
                // Balance unfinished readings before enforcing the byte limit.
                vtt.finish(&mut cue_text);
            }
            if cue_text.len() > MAX_CUE_TEXT_BYTES {
                return Err(Error::LimitExceeded(format!(
                    "subtitle cue text exceeds {MAX_CUE_TEXT_BYTES} bytes"
                )));
            }
        }
        if cue_text.trim().is_empty() {
            warnings.malformed_blocks = warnings.malformed_blocks.saturating_add(1);
            continue;
        }
        let timing_text = format!("{}–{}", format_time(start), format_time(end));
        cue_count += 1;
        if cue_count > MAX_CUES {
            return Err(Error::LimitExceeded(format!(
                "{} exceeds {MAX_CUES} cues",
                kind.label()
            )));
        }
        let mut prefix = timing_text;
        if let Some(identifier) = identifier.filter(|id| !id.is_empty()) {
            prefix.push_str(" [");
            prefix.push_str(&identifier);
            prefix.push(']');
        }
        prefix.push_str("  ");
        rendered_text_bytes = rendered_text_bytes
            .checked_add(cue_text.len())
            .and_then(|value| value.checked_add(prefix.len()))
            .ok_or_else(|| Error::LimitExceeded("subtitle text size overflow".into()))?;
        if rendered_text_bytes > MAX_TOTAL_TEXT_BYTES {
            return Err(Error::LimitExceeded(format!(
                "subtitle text exceeds {MAX_TOTAL_TEXT_BYTES} bytes"
            )));
        }
        prefix.push_str(&cue_text);
        blocks.push(HtmlBlock::Paragraph { text: prefix });
    }

    if cue_count == 0 {
        return Err(Error::InvalidInput(format!(
            "{} contains no valid subtitle cues",
            kind.label()
        )));
    }
    let mut messages = Vec::new();
    push_summary(
        &mut messages,
        warnings.malformed_blocks,
        "malformed subtitle blocks were skipped",
    );
    push_summary(
        &mut messages,
        warnings.comments,
        "WebVTT NOTE comment blocks were omitted",
    );
    push_summary(
        &mut messages,
        warnings.metadata_blocks,
        "WebVTT STYLE/REGION blocks were omitted",
    );
    push_summary(
        &mut messages,
        warnings.cue_settings,
        "cue positioning/settings were not reproduced",
    );
    push_summary(
        &mut messages,
        warnings.inline_markup,
        "subtitle inline styling and timed-text tags were flattened to readable text",
    );
    push_summary(
        &mut messages,
        warnings.controls,
        "subtitle control characters were removed",
    );
    Ok((blocks, messages))
}

fn validate(text: &str, kind: SubtitleKind) -> Result<()> {
    if text.len() as u64 > MAX_SUBTITLE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "{} exceeds {MAX_SUBTITLE_BYTES} bytes",
            kind.label()
        )));
    }
    for (index, line) in text.lines().enumerate() {
        if index >= MAX_SUBTITLE_LINES {
            return Err(Error::LimitExceeded(format!(
                "{} exceeds {MAX_SUBTITLE_LINES} lines",
                kind.label()
            )));
        }
        if line.len() > MAX_SUBTITLE_LINE_BYTES {
            return Err(Error::LimitExceeded(format!(
                "subtitle line exceeds {MAX_SUBTITLE_LINE_BYTES} bytes"
            )));
        }
    }
    Ok(())
}

fn decode_subtitle_input(
    bytes: Vec<u8>,
    kind: SubtitleKind,
) -> Result<(String, Option<&'static str>)> {
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return Ok((text, None)),
        Err(error) => error.into_bytes(),
    };
    if kind == SubtitleKind::Vtt {
        return Err(Error::InvalidInput(
            "WebVTT input must be valid UTF-8".into(),
        ));
    }
    let ass = kind == SubtitleKind::Ass;
    let (encoding, payload, note) = if let Some(payload) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (
            encoding_rs::UTF_16LE,
            payload,
            if ass {
                "ASS/SSA input was decoded from UTF-16LE"
            } else {
                "SubRip input was decoded from UTF-16LE"
            },
        )
    } else if let Some(payload) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (
            encoding_rs::UTF_16BE,
            payload,
            if ass {
                "ASS/SSA input was decoded from UTF-16BE"
            } else {
                "SubRip input was decoded from UTF-16BE"
            },
        )
    } else {
        (
            encoding_rs::WINDOWS_1252,
            bytes.as_slice(),
            if ass {
                "ASS/SSA input was not UTF-8; Windows-1252 fallback decoding was used"
            } else {
                "SubRip input was not UTF-8; Windows-1252 fallback decoding was used"
            },
        )
    };
    let (decoded, had_errors) = encoding.decode_without_bom_handling(payload);
    if had_errors {
        return Err(Error::InvalidInput(format!(
            "{} contains invalid text for the detected encoding",
            kind.label()
        )));
    }
    let decoded = decoded.into_owned();
    if decoded.len() as u64 > MAX_SUBTITLE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "decoded {} exceeds {MAX_SUBTITLE_BYTES} bytes",
            kind.label()
        )));
    }
    Ok((decoded, Some(note)))
}

fn normalize_line_terminators(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let mut normalized = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\r' {
            normalized.push('\n');
            if characters.peek() == Some(&'\n') {
                characters.next();
            }
        } else {
            normalized.push(character);
        }
    }
    Cow::Owned(normalized)
}

fn parse_timing(line: &str, kind: SubtitleKind) -> Option<(u64, u64, bool)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_timestamp(left.trim(), kind)?;
    let mut right_fields = right.split_whitespace();
    let end = parse_timestamp(right_fields.next()?, kind)?;
    Some((start, end, right_fields.next().is_some()))
}

fn parse_timestamp(value: &str, kind: SubtitleKind) -> Option<u64> {
    let separator = match kind {
        SubtitleKind::Srt => ',',
        SubtitleKind::Vtt => '.',
        SubtitleKind::Ass => return None,
    };
    let (clock, millis) = value.split_once(separator)?;
    if millis.len() != 3 || !millis.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut parts = clock.split(':');
    let first = parts.next()?;
    let second = parts.next()?;
    let third = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let (hours, minutes, seconds) = match (kind, third) {
        (SubtitleKind::Srt, Some(seconds)) => {
            let hours = first;
            let minutes = second;
            if hours.len() < 2 || minutes.len() != 2 || seconds.len() != 2 {
                return None;
            }
            (
                hours.parse::<u64>().ok()?,
                minutes.parse::<u64>().ok()?,
                seconds.parse::<u64>().ok()?,
            )
        }
        (SubtitleKind::Vtt, None) => {
            let minutes = first;
            let seconds = second;
            if minutes.len() != 2 || seconds.len() != 2 {
                return None;
            }
            (
                0,
                minutes.parse::<u64>().ok()?,
                seconds.parse::<u64>().ok()?,
            )
        }
        (SubtitleKind::Vtt, Some(seconds)) => {
            let hours = first;
            let minutes = second;
            if hours.is_empty() || minutes.len() != 2 || seconds.len() != 2 {
                return None;
            }
            (
                hours.parse::<u64>().ok()?,
                minutes.parse::<u64>().ok()?,
                seconds.parse::<u64>().ok()?,
            )
        }
        _ => return None,
    };
    if minutes > 59 || seconds > 59 {
        return None;
    }
    let millis = millis.parse::<u64>().ok()?;
    hours
        .checked_mul(3_600_000)?
        .checked_add(minutes.checked_mul(60_000)?)?
        .checked_add(seconds.checked_mul(1_000)?)?
        .checked_add(millis)
}

/// Reads the `[Script Info]` title and the `Dialogue:` lines of the
/// `[Events]` section. Styles, fonts, graphics and override tags are not
/// reproduced; the dialogue text is shown with its timing and speaker.
fn parse_ass_blocks(text: &str) -> Result<(Vec<HtmlBlock>, Vec<String>)> {
    let kind = SubtitleKind::Ass;
    let mut blocks = vec![HtmlBlock::Heading {
        level: 1,
        text: kind.label().into(),
    }];
    let mut warnings = ParseWarnings::default();
    let mut section = String::new();
    let mut title = None::<String>;
    // SSA and ASS both name the event fields in a Format line. Without
    // one, the ASS v4+ order is assumed.
    let mut fields: Vec<String> = [
        "layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text",
    ]
    .map(String::from)
    .to_vec();
    let mut skipped_sections = 0usize;
    let mut comments = 0usize;
    let mut cue_count = 0usize;
    let mut rendered_text_bytes = 0usize;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            if !matches!(section.as_str(), "script info" | "events") {
                skipped_sections += 1;
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim_start();
        match section.as_str() {
            "script info" if key.eq_ignore_ascii_case("Title") && title.is_none() => {
                let (value, had_controls) = sanitize_text(value.trim());
                warnings.controls += usize::from(had_controls);
                if !value.is_empty() && value.len() <= MAX_IDENTIFIER_BYTES {
                    title = Some(value);
                }
            }
            "events" if key.eq_ignore_ascii_case("Format") => {
                fields = value
                    .split(',')
                    .map(|field| field.trim().to_ascii_lowercase())
                    .collect();
            }
            "events" if key.eq_ignore_ascii_case("Comment") => comments += 1,
            "events" if key.eq_ignore_ascii_case("Dialogue") => {
                let Some(text_index) = fields.iter().position(|field| field == "text") else {
                    warnings.malformed_blocks += 1;
                    continue;
                };
                // The text is the last field and may itself hold commas.
                let values = value.splitn(text_index + 1, ',').collect::<Vec<_>>();
                if values.len() != text_index + 1 {
                    warnings.malformed_blocks += 1;
                    continue;
                }
                let field = |name: &str| {
                    fields
                        .iter()
                        .position(|field| field == name)
                        .and_then(|index| values.get(index))
                        .map(|value| value.trim())
                };
                let (Some(start), Some(end)) = (
                    field("start").and_then(parse_ass_time),
                    field("end").and_then(parse_ass_time),
                ) else {
                    warnings.malformed_blocks += 1;
                    continue;
                };
                if start > end {
                    warnings.malformed_blocks += 1;
                    continue;
                }
                let (dialogue, had_markup) = ass_dialogue_text(values[text_index]);
                warnings.inline_markup += usize::from(had_markup);
                let (dialogue, had_controls) = sanitize_text(&dialogue);
                warnings.controls += usize::from(had_controls);
                if dialogue.is_empty() {
                    // Drawing commands and empty events carry no text.
                    warnings.malformed_blocks += 1;
                    continue;
                }
                if dialogue.len() > MAX_CUE_TEXT_BYTES {
                    return Err(Error::LimitExceeded(format!(
                        "subtitle cue text exceeds {MAX_CUE_TEXT_BYTES} bytes"
                    )));
                }
                cue_count += 1;
                if cue_count > MAX_CUES {
                    return Err(Error::LimitExceeded(format!(
                        "{} exceeds {MAX_CUES} cues",
                        kind.label()
                    )));
                }
                let mut paragraph = format!("{}–{}  ", format_time(start), format_time(end));
                if let Some(name) = field("name")
                    .filter(|name| !name.is_empty() && name.len() <= MAX_IDENTIFIER_BYTES)
                {
                    let (name, had_controls) = sanitize_text(name);
                    warnings.controls += usize::from(had_controls);
                    paragraph.push_str(&name);
                    paragraph.push_str(": ");
                }
                paragraph.push_str(&dialogue);
                rendered_text_bytes = rendered_text_bytes.saturating_add(paragraph.len());
                if rendered_text_bytes > MAX_TOTAL_TEXT_BYTES {
                    return Err(Error::LimitExceeded(format!(
                        "subtitle text exceeds {MAX_TOTAL_TEXT_BYTES} bytes"
                    )));
                }
                blocks.push(HtmlBlock::Paragraph { text: paragraph });
            }
            _ => {}
        }
    }
    if cue_count == 0 {
        return Err(Error::InvalidInput(format!(
            "{} contains no dialogue lines",
            kind.label()
        )));
    }
    if let Some(title) = title {
        blocks.insert(
            1,
            HtmlBlock::Paragraph {
                text: format!("Track: {title}"),
            },
        );
    }
    let mut messages = vec![
        "ASS/SSA styles, fonts, positioning, karaoke timing and vector drawings are not reproduced"
            .to_string(),
    ];
    push_summary(
        &mut messages,
        warnings.malformed_blocks,
        "malformed or text-less dialogue lines were skipped",
    );
    push_summary(
        &mut messages,
        comments,
        "ASS/SSA comment events were omitted",
    );
    push_summary(
        &mut messages,
        skipped_sections,
        "ASS/SSA style, font and graphic sections were omitted",
    );
    push_summary(
        &mut messages,
        warnings.inline_markup,
        "ASS/SSA override tags were removed from dialogue text",
    );
    push_summary(
        &mut messages,
        warnings.controls,
        "subtitle control characters were removed",
    );
    Ok((blocks, messages))
}

/// Reads an ASS/SSA time, `H:MM:SS.cc`. Some writers use three decimal
/// places, which are read as milliseconds.
fn parse_ass_time(value: &str) -> Option<u64> {
    let (clock, fraction) = value.split_once('.')?;
    let mut parts = clock.split(':');
    let hours = parts.next()?;
    let minutes = parts.next()?;
    let seconds = parts.next()?;
    if parts.next().is_some()
        || hours.is_empty()
        || hours.len() > 4
        || minutes.len() != 2
        || seconds.len() != 2
        || !(1..=3).contains(&fraction.len())
    {
        return None;
    }
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if !(digits(hours) && digits(minutes) && digits(seconds) && digits(fraction)) {
        return None;
    }
    let minutes = minutes.parse::<u64>().ok()?;
    let seconds = seconds.parse::<u64>().ok()?;
    if minutes > 59 || seconds > 59 {
        return None;
    }
    let millis = fraction.parse::<u64>().ok()? * 10u64.pow(3 - fraction.len() as u32);
    Some(hours.parse::<u64>().ok()? * 3_600_000 + minutes * 60_000 + seconds * 1_000 + millis)
}

/// Turns ASS dialogue text into plain text: override blocks such as
/// `{\b1}` are removed, `\N` and `\n` become line separators and `\h`
/// a space. A `{\p1}` drawing is dropped up to the next `{\p0}`.
fn ass_dialogue_text(input: &str) -> (String, bool) {
    let mut output = String::with_capacity(input.len());
    let mut had_markup = false;
    let mut drawing = false;
    let mut rest = input;
    while let Some(character) = rest.chars().next() {
        if character == '{'
            && let Some(end) = rest.find('}')
        {
            let block = &rest[1..end];
            if block.contains('\\') {
                had_markup = true;
                for tag in block.split('\\') {
                    if let Some(level) = tag.trim().strip_prefix('p')
                        && let Ok(level) = level.trim().parse::<u32>()
                    {
                        drawing = level > 0;
                    }
                }
            } else if !drawing {
                // Plain braces hold translator notes; they are not shown
                // on screen either.
                had_markup = true;
            }
            rest = &rest[end + 1..];
            continue;
        }
        if character == '\\' {
            match rest[1..].chars().next() {
                Some('N' | 'n') => {
                    if !drawing {
                        output.push_str(" · ");
                    }
                    rest = &rest[2..];
                    continue;
                }
                Some('h') => {
                    if !drawing {
                        output.push(' ');
                    }
                    rest = &rest[2..];
                    continue;
                }
                _ => {}
            }
        }
        if !drawing {
            output.push(character);
        }
        rest = &rest[character.len_utf8()..];
    }
    let text = output
        .split(" · ")
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (text, had_markup)
}

fn format_time(milliseconds: u64) -> String {
    let hours = milliseconds / 3_600_000;
    let minutes = milliseconds / 60_000 % 60;
    let seconds = milliseconds / 1_000 % 60;
    let millis = milliseconds % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// Cue-local because a ruby span may cross lines. Each open ruby tracks
/// whether it is inside an `rt`; the final `</rt>` may be omitted before `</ruby>`.
#[derive(Default)]
struct WebVttMarkup {
    readings: Vec<bool>,
}

impl WebVttMarkup {
    fn tag(&mut self, name: &str, closing: bool, output: &mut String) {
        match (name, closing) {
            ("ruby", false) => self.readings.push(false),
            ("ruby", true) => {
                if self.readings.pop() == Some(true) {
                    output.push('）');
                }
            }
            ("rt", _) => {
                // Only open an inactive reading or close an active one.
                if let Some(active) = self.readings.last_mut()
                    && *active == closing
                {
                    *active = !closing;
                    output.push(if closing { '）' } else { '（' });
                }
            }
            _ => {}
        }
    }

    fn finish(&self, output: &mut String) {
        for &active in &self.readings {
            if active {
                output.push('）');
            }
        }
    }
}

fn flatten_markup(input: &str, mut vtt: Option<&mut WebVttMarkup>) -> (String, bool, bool) {
    let mut output = String::with_capacity(input.len());
    let mut index = 0usize;
    let mut had_markup = false;
    let mut had_controls = false;
    while index < input.len() {
        let rest = &input[index..];
        let Some('<') = rest.chars().next() else {
            let character = rest.chars().next().unwrap_or_default();
            if character.is_control() {
                had_controls = true;
                if character == '\t' {
                    output.push(' ');
                }
            } else {
                output.push(character);
            }
            index += character.len_utf8();
            continue;
        };
        let Some(relative_end) = rest.find('>') else {
            output.push('<');
            index += 1;
            continue;
        };
        if relative_end > 512 {
            output.push('<');
            index += 1;
            continue;
        }
        let body = rest[1..relative_end].trim();
        let normalized = body.trim_start_matches('/');
        let tag = normalized
            .split(|character: char| character.is_whitespace() || character == '.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let closing = body.starts_with('/');
        let known = matches!(
            tag.as_str(),
            "b" | "i" | "u" | "font" | "c" | "v" | "lang" | "ruby" | "rt"
        ) || is_vtt_timestamp(body);
        if known {
            had_markup = true;
            if let Some(state) = vtt.as_deref_mut() {
                state.tag(&tag, closing, &mut output);
            }
            if tag == "v" && !closing {
                let speaker = if vtt.is_some() {
                    // In <v.class1.class2 Name>, only the annotation after
                    // ASCII space or tab names the speaker. Decode escapes later.
                    normalized
                        .split_once([' ', '\t'])
                        .map_or("", |(_, name)| name.trim())
                } else {
                    normalized.strip_prefix('v').unwrap_or_default().trim()
                };
                let speaker =
                    speaker.trim_matches(|character| character == '<' || character == '>');
                if !speaker.is_empty() {
                    let (clean_speaker, speaker_controls) = sanitize_text(speaker);
                    had_controls |= speaker_controls;
                    if !clean_speaker.is_empty() {
                        if !output.is_empty() {
                            output.push(' ');
                        }
                        output.push_str(&clean_speaker);
                        output.push_str(": ");
                    }
                }
            }
            index += relative_end + 1;
        } else {
            output.push('<');
            index += 1;
        }
    }
    (output.trim().to_string(), had_markup, had_controls)
}

/// Decodes the character references WebVTT text uses: `&amp;`, `&lt;`,
/// `&gt;`, `&nbsp;`, `&lrm;`, `&rlm;`, `&quot;`, `&apos;` and numeric ones.
/// Anything else is left as written.
fn decode_character_references(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let decoded = rest[1..]
            .find(';')
            .filter(|end| *end <= 10)
            .and_then(|end| {
                let name = &rest[1..=end];
                let character = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "nbsp" => Some('\u{a0}'),
                    "lrm" => Some('\u{200e}'),
                    "rlm" => Some('\u{200f}'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => {
                        let number = name.strip_prefix('#')?;
                        let value = match number.strip_prefix(['x', 'X']) {
                            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                            None => number.parse().ok()?,
                        };
                        char::from_u32(value)
                            .filter(|character| *character != '\0' && !character.is_control())
                    }
                }?;
                Some((character, end + 2))
            });
        match decoded {
            Some((character, length)) => {
                output.push(character);
                rest = &rest[length..];
            }
            None => {
                output.push('&');
                rest = &rest[1..];
            }
        }
    }
    output.push_str(rest);
    output
}

/// Removes ASS/SSA override blocks such as `{\an8}` or `{\i1}` that SubRip
/// files converted from ASS scripts carry. Braces that do not start with a
/// backslash are ordinary text and stay.
fn strip_override_tags(input: &str) -> (String, bool) {
    if !input.contains("{\\") {
        return (input.to_owned(), false);
    }
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    let mut stripped = false;
    while let Some(start) = rest.find("{\\") {
        match rest[start..].find('}') {
            Some(end) => {
                output.push_str(&rest[..start]);
                rest = &rest[start + end + 1..];
                stripped = true;
            }
            None => break,
        }
    }
    output.push_str(rest);
    let output = output.split_whitespace().collect::<Vec<_>>().join(" ");
    (output, stripped)
}

fn is_vtt_timestamp(value: &str) -> bool {
    parse_timestamp(value, SubtitleKind::Vtt).is_some()
}

fn sanitize_text(value: &str) -> (String, bool) {
    let mut had_controls = false;
    let text = value
        .chars()
        .filter_map(|character| {
            if character.is_control() {
                had_controls = true;
                (character == '\t').then_some(' ')
            } else {
                Some(character)
            }
        })
        .collect();
    (text, had_controls)
}

fn push_summary(messages: &mut Vec<String>, count: usize, description: &str) {
    if count > 0 {
        messages.push(format!("{count} {description}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ass_times_with_two_or_three_decimal_places() {
        assert_eq!(parse_ass_time("0:00:02.50"), Some(2_500));
        assert_eq!(parse_ass_time("1:02:03.045"), Some(3_723_045));
        assert_eq!(parse_ass_time("10:00:00.0"), Some(36_000_000));
        for invalid in [
            "0:60:00.00",
            "0:00:02",
            "0:0:02.50",
            "a:00:02.50",
            "0:00:02.5000",
        ] {
            assert_eq!(parse_ass_time(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn flattens_ass_dialogue_text() {
        assert_eq!(
            ass_dialogue_text(r"{\an8}{\k20}Ka{\k30}ra\Noke"),
            ("Kara · oke".into(), true)
        );
        assert_eq!(ass_dialogue_text(r"a\hb\nc"), ("a b · c".into(), false));
        assert_eq!(
            ass_dialogue_text(r"{\p1}m 0 0 l 1 1{\p0}after"),
            ("after".into(), true)
        );
        assert_eq!(ass_dialogue_text("{TL: pun}text"), ("text".into(), true));
        assert_eq!(
            ass_dialogue_text("open { brace"),
            ("open { brace".into(), false)
        );
    }

    #[test]
    fn parses_srt_sequences_unicode_and_multiline_cues() {
        let input = "1\r\n00:00:01,250 --> 00:00:02,500\r\nHello <i>世界</i>\r\nSecond line\r\n\r\n2\r\n01:02:03,004 --> 01:02:04,000\r\nNext\r\n";
        let (blocks, warnings) = parse_blocks(input, SubtitleKind::Srt).unwrap();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("inline styling"))
        );
        let text = blocks
            .iter()
            .filter_map(|block| match block {
                HtmlBlock::Paragraph { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            text[0],
            "00:00:01.250–00:00:02.500 [1]  Hello 世界 · Second line"
        );
        assert!(text[1].starts_with("01:02:03.004–01:02:04.000"));
    }

    #[test]
    fn decodes_webvtt_references_and_drops_subrip_override_tags() {
        let vtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nTom &amp; Jerry &lt;3 &#x263A; &bogus; R&D\n";
        let (blocks, _) = parse_blocks(vtt, SubtitleKind::Vtt).unwrap();
        assert!(blocks.iter().any(|block| matches!(block, HtmlBlock::Paragraph { text } if text.contains("Tom & Jerry <3 \u{263A} &bogus; R&D"))), "{blocks:?}");

        let srt =
            "1\n00:00:01,000 --> 00:00:02,000\n{\\an8}<i>Top</i> {\\i1}line{\\i0} {not a tag}\n";
        let (blocks, _) = parse_blocks(srt, SubtitleKind::Srt).unwrap();
        assert!(blocks.iter().any(|block| matches!(block, HtmlBlock::Paragraph { text } if text.contains("Top line {not a tag}"))), "{blocks:?}");
        assert!(!format!("{blocks:?}").contains("\\an8"));
    }

    #[test]
    fn parses_webvtt_header_voice_tags_and_omits_metadata_blocks() {
        let input = "WEBVTT - English\nKind: captions\n\nNOTE generated file\ncomment\n\nSTYLE\n::cue { color: red }\n\nintro\n00:01.000 --> 00:02.000 align:start\n<v Narrator>Hello <b>there</b></v>\n";
        let (blocks, warnings) = parse_blocks(input, SubtitleKind::Vtt).unwrap();
        assert!(warnings.iter().any(|warning| warning.contains("NOTE")));
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("STYLE/REGION"))
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("positioning/settings"))
        );
        assert!(blocks.iter().any(|block| matches!(block, HtmlBlock::Paragraph { text } if text.contains("Narrator: Hello there"))));
        assert!(blocks.iter().any(|block| matches!(block, HtmlBlock::Paragraph { text } if text.contains("English · Kind: captions"))));
    }

    #[test]
    fn rejects_malformed_timestamps_and_enforces_budgets() {
        assert!(
            parse_blocks(
                "1\n00:00:01.000 --> 00:00:02.000\nText\n",
                SubtitleKind::Srt
            )
            .is_err()
        );
        assert!(
            parse_blocks(
                "WEBVTT\n\n00:99.000 --> 01:00.000\nText\n",
                SubtitleKind::Vtt
            )
            .is_err()
        );
        assert!(parse_timestamp("00:00:02,000", SubtitleKind::Srt).is_some());
        assert!(parse_timestamp("99:59.000", SubtitleKind::Vtt).is_none());
    }

    #[test]
    fn detects_extensionless_srt_and_webvtt() {
        assert_eq!(
            looks_like_subtitle_prefix(b"WEBVTT\n\n"),
            Some(SubtitleKind::Vtt)
        );
        assert_eq!(
            looks_like_subtitle_prefix(b"1\n00:00:01,000 --> 00:00:02,000\nText\n"),
            Some(SubtitleKind::Srt)
        );
        assert_eq!(looks_like_subtitle_prefix(b"00:00:01 --> 00:00:02\n"), None);
    }

    #[test]
    fn decodes_common_subrip_encodings_and_keeps_webvtt_utf8_only() {
        let cp1252 = b"1\n00:00:01,000 --> 00:00:02,000\nCaf\xe9\n".to_vec();
        let (text, note) = decode_subtitle_input(cp1252, SubtitleKind::Srt).unwrap();
        assert_eq!(
            note,
            Some("SubRip input was not UTF-8; Windows-1252 fallback decoding was used")
        );
        assert!(text.contains("Café"));

        let utf16: Vec<u8> = "1\r00:00:01,000 --> 00:00:02,000\rCafé\r"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut utf16le = vec![0xff, 0xfe];
        utf16le.extend(utf16);
        let (text, note) = decode_subtitle_input(utf16le, SubtitleKind::Srt).unwrap();
        assert_eq!(note, Some("SubRip input was decoded from UTF-16LE"));
        let (blocks, _) = parse_blocks(&text, SubtitleKind::Srt).unwrap();
        assert!(
            blocks.iter().any(
                |block| matches!(block, HtmlBlock::Paragraph { text } if text.contains("Café"))
            )
        );

        assert!(decode_subtitle_input(b"WEBVTT\n\n\xFF".to_vec(), SubtitleKind::Vtt).is_err());
    }
}
