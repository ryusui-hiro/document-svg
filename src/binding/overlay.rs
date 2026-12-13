//! The state overlay: each bound element outlined in the colour of its
//! state, with its value, provenance and age, over the page or on its own.
//!
//! Like the SDK overlay ([`crate::sdk::overlay`]) it is written from
//! resolved geometry and escaped text only, and [`compose`] embeds the page
//! unchanged as a picture, so removing the overlay group gives the drawing
//! back as it was.

use std::fmt::Write;

use base64::Engine;

use super::evaluate::{BindingState, Evaluation, PointState};
use crate::sdk::PageManifest;
use crate::sdk::geometry::Rect;

/// The id of the group that holds the state overlay.
pub const OVERLAY_GROUP_ID: &str = "docsvg-binding-state";

/// The colour each state is drawn in.
#[must_use]
pub fn state_colour(state: PointState) -> &'static str {
    match state {
        PointState::Ok => "#2e7d32",
        PointState::OutOfRange | PointState::UnexpectedState => "#c62828",
        PointState::Stale => "#b26a00",
        PointState::Missing => "#616161",
        PointState::Unreadable => "#6a1b9a",
        PointState::UnitMismatch => "#ad1457",
        PointState::Unresolved => "#37474f",
    }
}

/// An SVG the size of `page` with every resolved binding of that page
/// drawn: solid outlines for measured and device-reported values, dashed
/// for values inferred from images or recordings and for stale ones. An
/// inferred value is labelled `estimated`, and a reading that rests on a
/// stretch of a recording gives its time (`video 0:12–0:15`). Bindings that did not
/// resolve are listed at the foot of the page instead, since there is no
/// place to draw them.
#[must_use]
pub fn render_overlay(page: &PageManifest, evaluation: &Evaluation) -> String {
    let mut svg = open_svg(page);
    svg.push_str(&overlay_group(page, evaluation));
    svg.push_str("</svg>\n");
    svg
}

/// The page with the state overlay above it. The page SVG is embedded
/// unchanged as a picture.
#[must_use]
pub fn compose(page: &PageManifest, page_svg: &[u8], evaluation: &Evaluation) -> String {
    let mut svg = open_svg(page);
    let _ = writeln!(
        svg,
        "  <image id=\"docsvg-page\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"data:image/svg+xml;base64,{}\"/>",
        number(page.width),
        number(page.height),
        base64::engine::general_purpose::STANDARD.encode(page_svg)
    );
    svg.push_str(&overlay_group(page, evaluation));
    svg.push_str("</svg>\n");
    svg
}

fn open_svg(page: &PageManifest) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}pt\" height=\"{h}pt\" viewBox=\"0 0 {w} {h}\" data-page-id=\"{}\">\n",
        escape(&page.page_id),
        w = number(page.width),
        h = number(page.height),
    )
}

fn overlay_group(page: &PageManifest, evaluation: &Evaluation) -> String {
    let mut svg = format!(
        "  <g id=\"{OVERLAY_GROUP_ID}\" font-family=\"sans-serif\" data-evaluated-at=\"{}\" data-binding-revision=\"{}\" data-view-revision=\"{}\">\n",
        escape(&evaluation.evaluated_at),
        evaluation.binding_revision,
        escape(&evaluation.view_revision)
    );
    let on_page: Vec<&BindingState> = evaluation
        .states
        .iter()
        .filter(|state| state.page_id == page.page_id)
        .collect();
    let mut unplaced = Vec::new();
    for state in on_page {
        let Some(bbox) = state
            .anchor
            .highlight
            .or(state.anchor.bbox)
            .filter(|_| state.state != PointState::Unresolved)
        else {
            unplaced.push(state);
            continue;
        };
        draw_state(&mut svg, page, state, &bbox);
    }
    if !unplaced.is_empty() {
        let size = 8.0;
        let mut y = page.height - 6.0 - size * 1.3 * (unplaced.len() as f64 - 1.0);
        for state in unplaced {
            let _ = writeln!(
                svg,
                "    <text class=\"unplaced\" x=\"6\" y=\"{}\" font-size=\"{}\" fill=\"{}\" data-binding-id=\"{}\" data-state=\"unresolved\">not placed: {} {} ({}) {}</text>",
                number(y),
                number(size),
                state_colour(PointState::Unresolved),
                escape(&state.binding_id),
                escape(&state.equipment_id),
                escape(&state.point_id),
                escape(&format!("{:?}", state.anchor.status).to_lowercase()),
                escape(&state.display)
            );
            y += size * 1.3;
        }
    }
    svg.push_str("  </g>\n");
    svg
}

fn draw_state(svg: &mut String, page: &PageManifest, state: &BindingState, bbox: &Rect) {
    let colour = state_colour(state.state);
    let inferred = state
        .observation
        .as_ref()
        .is_some_and(|observation| observation.provenance == super::model::Provenance::Inferred);
    let dashed = inferred || state.flags.contains(&PointState::Stale);
    // The stretch of a recording the reading rests on, if it names one.
    let video = state.observation.as_ref().and_then(|observation| {
        observation
            .evidence
            .iter()
            .find_map(|evidence| evidence.time_range().map(|range| (evidence, range)))
    });
    let pad = 3.0;
    let (x, y) = (bbox.x - pad, bbox.y - pad);
    let (width, height) = (bbox.width + 2.0 * pad, bbox.height + 2.0 * pad);
    let _ = writeln!(
        svg,
        "    <g class=\"binding\" data-binding-id=\"{}\" data-equipment-id=\"{}\" data-point-id=\"{}\" data-state=\"{}\"{}>",
        escape(&state.binding_id),
        escape(&state.equipment_id),
        escape(&state.point_id),
        state.state.name(),
        state
            .observation
            .as_ref()
            .map(|observation| {
                let mut attributes = format!(
                    " data-observation-id=\"{}\" data-provenance=\"{}\"",
                    escape(&observation.observation_id),
                    observation.provenance.name()
                );
                if inferred && state.value.is_some() {
                    attributes.push_str(" data-estimate=\"true\"");
                }
                if let Some((evidence, (start, end))) = video {
                    let _ = write!(
                        attributes,
                        " data-video-start-seconds=\"{}\" data-video-end-seconds=\"{}\"",
                        seconds_number(start),
                        seconds_number(end)
                    );
                    if let Some(sha256) = &evidence.sha256 {
                        let _ = write!(attributes, " data-video-sha256=\"{}\"", escape(sha256));
                    }
                }
                attributes
            })
            .unwrap_or_default()
    );
    let _ = writeln!(
        svg,
        "      <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"2\" fill=\"{colour}\" fill-opacity=\"0.08\" stroke=\"{colour}\" stroke-width=\"1.5\"{}/>",
        number(x),
        number(y),
        number(width),
        number(height),
        if dashed {
            " stroke-dasharray=\"4 2\""
        } else {
            ""
        }
    );
    // The label: tag and value, then state, provenance and age.
    let size = 7.5;
    let first = format!("{} {}", state.point_id, state.display);
    let mut second = state.state.name().replace('_', " ");
    if let Some(observation) = &state.observation {
        second.push_str(" · ");
        // A value a model or a person read from a picture or a recording is
        // an estimate, and says so.
        if inferred && state.value.is_some() {
            second.push_str("estimated");
        } else {
            second.push_str(&observation.provenance.name().replace('_', " "));
        }
    }
    if let Some((_, (start, end))) = video {
        second.push_str(" · video ");
        second.push_str(&video_time(start));
        if end > start {
            second.push('–');
            second.push_str(&video_time(end));
        }
    }
    if let Some(age) = state.age_seconds {
        second.push_str(" · ");
        second.push_str(&age_text(age));
    }
    let longest = first.chars().count().max(second.chars().count()) as f64;
    let label_width = longest * size * 0.55 + 6.0;
    let label_height = size * 2.0 + 6.0;
    let mut label_x = x + width + 2.0;
    if label_x + label_width > page.width {
        label_x = (x - label_width - 2.0).max(0.0);
    }
    let label_y = y.clamp(0.0, (page.height - label_height).max(0.0));
    let _ = writeln!(
        svg,
        "      <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"#ffffff\" fill-opacity=\"0.9\" stroke=\"{colour}\" stroke-width=\"0.75\"/>",
        number(label_x),
        number(label_y),
        number(label_width),
        number(label_height)
    );
    let _ = writeln!(
        svg,
        "      <text x=\"{}\" y=\"{}\" font-size=\"{}\" fill=\"{colour}\" font-weight=\"bold\">{}</text>",
        number(label_x + 3.0),
        number(label_y + size + 1.5),
        number(size),
        escape(&first)
    );
    let _ = writeln!(
        svg,
        "      <text x=\"{}\" y=\"{}\" font-size=\"{}\" fill=\"{colour}\">{}</text>",
        number(label_x + 3.0),
        number(label_y + 2.0 * size + 3.0),
        number(size * 0.9),
        escape(&second)
    );
    svg.push_str("    </g>\n");
}

fn age_text(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    if seconds < 120 {
        format!("{seconds} s ago")
    } else if seconds < 7_200 {
        format!("{} min ago", seconds / 60)
    } else if seconds < 172_800 {
        format!("{} h ago", seconds / 3_600)
    } else {
        format!("{} d ago", seconds / 86_400)
    }
}

/// Seconds into a recording as `m:ss` (`h:mm:ss` from an hour), with
/// tenths when they are not whole.
fn video_time(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (whole, tenth) = (tenths / 10, tenths % 10);
    let (hours, minutes, rest) = (whole / 3_600, whole / 60 % 60, whole % 60);
    let mut text = if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    };
    if tenth > 0 {
        let _ = write!(text, ".{tenth}");
    }
    text
}

/// Seconds for an attribute, with up to three decimals.
fn seconds_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    if text == "-0" { "0".into() } else { text }
}

/// Escapes text for an attribute or element content, dropping characters
/// XML does not allow.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(' '),
            character if character < ' ' || matches!(character, '\u{fffe}' | '\u{ffff}') => {}
            character => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_and_ages_are_short() {
        assert_eq!(
            escape("<a href='x'>&</a>"),
            "&lt;a href=&apos;x&apos;&gt;&amp;&lt;/a&gt;"
        );
        assert_eq!(age_text(59.4), "59 s ago");
        assert_eq!(age_text(5_400.0), "90 min ago");
        assert_eq!(age_text(90_000.0), "25 h ago");
        assert_eq!(number(12.5), "12.5");
        assert_eq!(number(-0.001), "0");
        assert_eq!(video_time(12.0), "0:12");
        assert_eq!(video_time(74.55), "1:14.6");
        assert_eq!(video_time(3_725.0), "1:02:05");
        assert_eq!(seconds_number(12.25), "12.25");
        assert_eq!(seconds_number(14.0), "14");
    }
}
