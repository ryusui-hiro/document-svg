//! Annotations drawn as SVG, separate from the page.
//!
//! The overlay is written from resolved geometry and escaped labels only:
//! nothing from an annotation is copied into it as markup, and the page
//! SVG is never edited. [`compose`] puts an overlay over a page by
//! embedding the page's bytes unchanged as a picture, so removing the
//! overlay group gives back exactly the original drawing.

use std::collections::BTreeMap;
use std::fmt::Write;

use base64::Engine;

use super::annotation::{Annotation, OriginType, ReviewStatus};
use super::geometry::Point;
use super::manifest::PageManifest;
use super::resolve::{AnnotationResolution, ResolutionStatus, SelectorResolution};

/// Choices for [`render_overlay`].
#[derive(Clone, Debug)]
pub struct OverlayOptions {
    /// Write each annotation's label (or kind) beside it.
    pub labels: bool,
    /// Outline width in points.
    pub stroke_width: f64,
    /// Decimal places in coordinates.
    pub precision: usize,
    /// Outline colours by annotation id, as `#rgb` or `#rrggbb`, in place
    /// of the colour of its origin; other values are ignored.
    pub colors: BTreeMap<String, String>,
}

impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            labels: true,
            stroke_width: 1.5,
            precision: 2,
            colors: BTreeMap::new(),
        }
    }
}

/// The id of the group [`compose`] puts the annotations in.
pub const OVERLAY_GROUP_ID: &str = "docsvg-annotations";

/// What the label of an annotation no person has decided on (`proposed` or
/// `needs_review`) ends with, so that an unconfirmed proposal is never read
/// as a confirmed annotation in a drawing.
pub const UNCONFIRMED_MARK: &str = "(unconfirmed)";

fn review_name(status: ReviewStatus) -> &'static str {
    match status {
        ReviewStatus::Proposed => "proposed",
        ReviewStatus::NeedsReview => "needs_review",
        ReviewStatus::Accepted => "accepted",
        ReviewStatus::Corrected => "corrected",
        ReviewStatus::Rejected => "rejected",
    }
}

/// An SVG the size of `page` with every resolved annotation drawn: regions
/// outlined, lines as lines, points as dots, elements and text by their box.
/// Manual annotations are blue, model proposals amber, rule findings
/// violet, imported ones teal; rejected ones are grey and dashed, and
/// undecided proposals dashed with [`UNCONFIRMED_MARK`] after their label.
/// Every annotation's group carries `data-review-status`. Unresolved
/// annotations are not drawn.
#[must_use]
pub fn render_overlay(
    page: &PageManifest,
    annotations: &[&Annotation],
    resolutions: &[AnnotationResolution],
    options: &OverlayOptions,
) -> String {
    let mut svg = String::new();
    let precision = options.precision.min(6);
    let n = |value: f64| number(value, precision);
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}pt\" height=\"{}pt\" viewBox=\"0 0 {} {}\" data-page-id=\"{}\">",
        n(page.width),
        n(page.height),
        n(page.width),
        n(page.height),
        escape(&page.page_id)
    );
    svg.push_str(&overlay_group(page, annotations, resolutions, options));
    svg.push_str("</svg>\n");
    svg
}

fn overlay_group(
    page: &PageManifest,
    annotations: &[&Annotation],
    resolutions: &[AnnotationResolution],
    options: &OverlayOptions,
) -> String {
    let precision = options.precision.min(6);
    let n = |value: f64| number(value, precision);
    let mut svg = format!(
        "  <g id=\"{OVERLAY_GROUP_ID}\" fill=\"none\" stroke-width=\"{}\">\n",
        n(options.stroke_width)
    );
    for resolution in resolutions {
        if resolution.page_id != page.page_id || resolution.status != ResolutionStatus::Resolved {
            continue;
        }
        let Some(annotation) = annotations
            .iter()
            .find(|annotation| annotation.id == resolution.annotation_id)
        else {
            continue;
        };
        let color = match (annotation.review.status, annotation.origin.origin_type) {
            (ReviewStatus::Rejected, _) => "#8c959f",
            _ if options
                .colors
                .get(&annotation.id)
                .is_some_and(|color| is_hex_color(color)) =>
            {
                options.colors[&annotation.id].as_str()
            }
            (_, OriginType::Manual) => "#1f6feb",
            (_, OriginType::Ai) => "#d97706",
            (_, OriginType::Rule) => "#7c3aed",
            (_, OriginType::Imported) => "#0f766e",
        };
        let unconfirmed = !annotation.review.status.is_decided();
        let dashed = annotation.review.status == ReviewStatus::Rejected || unconfirmed;
        let _ = write!(
            svg,
            "    <g data-annotation-id=\"{}\" data-review-status=\"{}\" stroke=\"{color}\"{}>",
            escape(&annotation.id),
            review_name(annotation.review.status),
            if dashed {
                " stroke-dasharray=\"4 2\""
            } else {
                ""
            }
        );
        let Some(selector) = resolution
            .selectors
            .iter()
            .find(|selector| selector.status == ResolutionStatus::Resolved)
        else {
            svg.push_str("</g>\n");
            continue;
        };
        draw(&mut svg, selector, color, precision);
        if options.labels
            && let Some(bbox) = resolution.bbox
        {
            let label = annotation
                .body
                .label
                .as_deref()
                .unwrap_or(&annotation.body.kind);
            let label = if unconfirmed {
                format!("{label} {UNCONFIRMED_MARK}")
            } else {
                label.to_string()
            };
            let size = 9.0;
            let y = if bbox.y - 2.0 >= size {
                bbox.y - 2.0
            } else {
                bbox.bottom() + size
            };
            let _ = write!(
                svg,
                "<text x=\"{}\" y=\"{}\" font-size=\"{size}\" font-family=\"sans-serif\" fill=\"{color}\" stroke=\"#ffffff\" stroke-width=\"2\" paint-order=\"stroke\">{}</text>",
                n(bbox.x),
                n(y),
                escape(&label)
            );
        }
        svg.push_str("</g>\n");
    }
    svg.push_str("  </g>\n");
    svg
}

fn draw(svg: &mut String, selector: &SelectorResolution, color: &str, precision: usize) {
    let n = |value: f64| number(value, precision);
    if !selector.parts.is_empty() {
        for part in &selector.parts {
            draw(svg, part, color, precision);
        }
        return;
    }
    let points = |outline: &[Point]| {
        outline
            .iter()
            .map(|[x, y]| format!("{},{}", n(*x), n(*y)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match (selector.outline.len(), selector.closed, selector.bbox) {
        (1, _, _) => {
            let [x, y] = selector.outline[0];
            let _ = write!(
                svg,
                "<circle cx=\"{}\" cy=\"{}\" r=\"3\" fill=\"{color}\"/>",
                n(x),
                n(y)
            );
        }
        (count, true, _) if count >= 3 => {
            let _ = write!(svg, "<polygon points=\"{}\"/>", points(&selector.outline));
        }
        (count, false, _) if count >= 2 => {
            let _ = write!(svg, "<polyline points=\"{}\"/>", points(&selector.outline));
        }
        (_, _, Some(bbox)) => {
            let _ = write!(
                svg,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/>",
                n(bbox.x),
                n(bbox.y),
                n(bbox.width),
                n(bbox.height)
            );
        }
        _ => {}
    }
}

/// The page with the overlay over it, as one SVG: the page bytes are
/// embedded unchanged as a picture, the annotations drawn in the group
/// [`OVERLAY_GROUP_ID`] above it. Removing that group leaves the page as
/// it was drawn.
#[must_use]
pub fn compose(
    page: &PageManifest,
    page_svg: &[u8],
    annotations: &[&Annotation],
    resolutions: &[AnnotationResolution],
    options: &OverlayOptions,
) -> String {
    let precision = options.precision.min(6);
    let n = |value: f64| number(value, precision);
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}pt\" height=\"{}pt\" viewBox=\"0 0 {} {}\" data-page-id=\"{}\">",
        n(page.width),
        n(page.height),
        n(page.width),
        n(page.height),
        escape(&page.page_id)
    );
    let _ = writeln!(
        svg,
        "  <image id=\"docsvg-page\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"data:image/svg+xml;base64,{}\"/>",
        n(page.width),
        n(page.height),
        base64::engine::general_purpose::STANDARD.encode(page_svg)
    );
    svg.push_str(&overlay_group(page, annotations, resolutions, options));
    svg.push_str("</svg>\n");
    svg
}

fn number(value: f64, precision: usize) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.precision$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    };
    if text == "-0" { "0".into() } else { text }
}

/// `#rgb` or `#rrggbb`: the only colours written from options.
fn is_hex_color(color: &str) -> bool {
    color
        .strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit()))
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
    fn labels_are_escaped_not_inserted_as_markup() {
        assert_eq!(
            escape("<script>&\"x\"</script>\u{0}"),
            "&lt;script&gt;&amp;&quot;x&quot;&lt;/script&gt;"
        );
        assert_eq!(number(1.250, 2), "1.25");
        assert_eq!(number(-0.0001, 2), "0");
        assert!(is_hex_color("#1a7f37") && is_hex_color("#abc"));
        assert!(!is_hex_color("red\" onload=\"x") && !is_hex_color("#12345g"));
    }
}
