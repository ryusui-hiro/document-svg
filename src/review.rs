//! Structured entry points for checking, drawing and comparing generated SVG
//! and for reading pages into a model's prompt.
//!
//! `docsvg check`, `docsvg prompt` and the MCP tools `check_svg`,
//! `render_svg` and `read_pages` print text for a person or a model. The
//! functions here return the same findings as values, so the Node.js and
//! Python bindings (and Rust callers) do not have to parse command output:
//!
//! - [`check`]: [`crate::check::check_svg`], plus what an edit changed when
//!   the SVG before the edit is given.
//! - [`render_png`]: the SVG drawn as a PNG, as a still frame when it moves.
//! - [`similarity`]: the drawing compared with a reference picture.
//! - [`prompt`]: the pages of a file as text with positions and shrunk SVG,
//!   within a token budget.
//! - [`svg_text_spans`]: text boxes read back from an SVG page.
//!
//! The checks are heuristic. Text widths are estimated from the font size,
//! so a finding is a place to look and a clean report is not proof that a
//! drawing is right; every result carries those limitations.
//!
//! [`render_png`], [`similarity`] and [`prompt`] write into a private
//! temporary folder, because the renderer and the converters write files;
//! the folder is removed before they return, also on failure.

use std::path::Path;

use serde::Serialize;

use crate::check::{
    CheckIssue, CheckReport, EditReport, Preservation, ProtectOptions, ProtectedReport, check_svg,
    compare_edits, compare_protected,
};
use crate::prompt::{PromptBundle, PromptFormat, PromptOptions, approx_tokens};
use crate::{ConvertOptions, Error, Result, ReverseOptions, TextSpan};

/// Limitations every check result carries.
pub const CHECK_LIMITATIONS: [&str; 3] = [
    "Text widths and positions are estimated from the font size; findings are places to look, not proof.",
    "A clean check does not show that the drawing is semantically right or looks as intended; render it to see.",
    "Edits are compared by element id; unnamed elements are compared only inside a named parent.",
];

/// Limitations every similarity result carries.
pub const SIMILARITY_LIMITATIONS: [&str; 2] = [
    "Scores need no learned model: pixels, structure (SSIM) and edges, from 0 (unrelated) to 1 (identical). Read the notes before trusting a high score.",
    "The drawing is made by the bundled renderer with the fonts it finds; another renderer or font can differ.",
];

/// Largest SVG accepted, after an SVGZ file is expanded.
pub const MAX_SVG_BYTES: u64 = crate::prompt::MAX_EXPANDED_PAGE;

/// Choices for [`check`].
#[derive(Clone, Debug, Default)]
pub struct CheckOptions {
    /// The SVG before an edit, to list what the edit changed.
    pub before: Option<String>,
    /// With `before`: the element ids the edit was meant to change. Changes
    /// to any other id are reported as `unexpected-edit` issues.
    pub allow: Vec<String>,
    /// With `before`: draw both versions and count the pixels that changed
    /// outside the approved regions, as `docsvg check --protect` does.
    pub protect: Option<ProtectOptions>,
}

/// What [`check`] found.
#[derive(Clone, Debug, Serialize)]
pub struct SvgCheck {
    /// No issue was found. Not proof of correctness; see `limitations`.
    pub ok: bool,
    pub report: CheckReport,
    /// What changed since `before`, when it was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edits: Option<EditReport>,
    /// Ids changed, added or removed that `allow` did not name.
    pub unexpected_edits: Vec<String>,
    /// The protected render check, when `protect` was given with `before`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected: Option<ProtectedReport>,
    pub limitations: Vec<&'static str>,
}

/// The SVG as bytes, expanded when it is SVGZ.
fn expand(svg: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    if crate::svgz::is_compressed(svg) {
        Ok(std::borrow::Cow::Owned(crate::svgz::decompress(
            svg,
            MAX_SVG_BYTES,
        )?))
    } else if svg.len() as u64 > MAX_SVG_BYTES {
        Err(Error::LimitExceeded(format!(
            "SVG is {} bytes; maximum is {MAX_SVG_BYTES} bytes",
            svg.len()
        )))
    } else {
        Ok(std::borrow::Cow::Borrowed(svg))
    }
}

/// Check an SVG (or SVGZ) as `docsvg check` does, and with
/// [`CheckOptions::before`] list what an edit changed.
pub fn check(svg: &[u8], options: &CheckOptions) -> Result<SvgCheck> {
    let svg = expand(svg)?;
    let mut report = check_svg(&svg);
    let mut unexpected_edits = Vec::new();
    let after = String::from_utf8_lossy(&svg);
    let edits = options.before.as_ref().map(|before| {
        let edits = compare_edits(before, &after);
        unexpected_edits = add_edit_findings(&mut report, &edits, &options.allow);
        edits
    });
    let protected = match (&options.before, &options.protect) {
        (Some(before), Some(protect)) => {
            let protected = compare_protected(before, &after, protect);
            add_protected_findings(&mut report, &protected);
            Some(protected)
        }
        _ => None,
    };
    Ok(SvgCheck {
        ok: report.ok(),
        report,
        edits,
        unexpected_edits,
        protected,
        limitations: CHECK_LIMITATIONS.to_vec(),
    })
}

/// Add the outcome of a protected render check to `report` as issues, as
/// `docsvg check --protect` reports it: `protection-unverified` when the
/// check could not be made (never a pass) and `protected-change` when
/// protected pixels changed.
pub fn add_protected_findings(report: &mut CheckReport, protected: &ProtectedReport) {
    match (&protected.status, &protected.preservation) {
        (Preservation::Unverified, _) => report.issues.push(CheckIssue {
            kind: "protection-unverified",
            message: protected
                .unverified
                .clone()
                .unwrap_or_else(|| "the render check was not made".into()),
            subject: None,
        }),
        (Preservation::Changed, Some(kept)) => report.issues.push(CheckIssue {
            kind: "protected-change",
            message: format!(
                "{} of {} protected pixel(s) changed outside the approved regions{}",
                kept.changed_pixels,
                kept.pixels,
                kept.damage
                    .map(|rect| format!(
                        ", within {},{},{},{}",
                        rect.x, rect.y, rect.width, rect.height
                    ))
                    .unwrap_or_default()
            ),
            subject: None,
        }),
        _ => {}
    }
}

/// Add what an edit comparison found to `report` as issues, as
/// `docsvg check --before` reports them, and return the ids that changed
/// without being in `allow` (empty when `allow` is).
pub fn add_edit_findings(
    report: &mut CheckReport,
    edits: &EditReport,
    allow: &[String],
) -> Vec<String> {
    // The new file's repeated ids are already findings; the old file's are
    // worth a word, since only its first was compared.
    for id in &edits.duplicates {
        if !report
            .issues
            .iter()
            .any(|issue| issue.kind == "duplicate-id" && issue.subject.as_deref() == Some(id))
        {
            report.issues.push(CheckIssue {
                kind: "duplicate-id",
                message: format!(
                    "the id {id} is used by more than one element in one of the files; only the first was compared"
                ),
                subject: Some(id.clone()),
            });
        }
    }
    // An unparsable file or an ambiguous id leaves the edits unverified:
    // empty lists are not a pass.
    if let Some(message) = &edits.comparison_issue {
        report.issues.push(CheckIssue {
            kind: "edit-unverified",
            message: message.clone(),
            subject: None,
        });
    }
    let mut unexpected = Vec::new();
    if allow.is_empty() {
        return unexpected;
    }
    let allowed = |id: &String| allow.iter().any(|allowed| allowed == id);
    for (id, what) in edits.changed.iter().filter(|(id, _)| !allowed(id)) {
        report.issues.push(CheckIssue {
            kind: "unexpected-edit",
            message: format!(
                "{id} changed ({}) but was not to be edited",
                what.join(", ")
            ),
            subject: Some(id.clone()),
        });
        unexpected.push(id.clone());
    }
    for (id, how) in edits
        .added
        .iter()
        .map(|id| (id, "added"))
        .chain(edits.removed.iter().map(|id| (id, "removed")))
        .filter(|(id, _)| !allowed(id))
    {
        report.issues.push(CheckIssue {
            kind: "unexpected-edit",
            message: format!("{id} was {how} but was not to be edited"),
            subject: Some(id.clone()),
        });
        unexpected.push(id.clone());
    }
    unexpected
}

/// Choices for [`render_png`] and [`similarity`].
#[derive(Clone, Debug, Default)]
pub struct RenderOptions {
    /// For an SVG that moves: draw the frame a browser shows this many
    /// seconds in. Default: the start.
    pub at: Option<f64>,
}

/// The moment an SVG that moves was drawn at.
#[derive(Clone, Debug, Serialize)]
pub struct Frame {
    pub at_seconds: f64,
    /// Why the still frame may differ from what a browser shows.
    pub notes: Vec<String>,
}

/// An SVG drawn as a PNG.
#[derive(Clone, Debug, Serialize)]
pub struct RenderedSvg {
    #[serde(skip)]
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Present when the SVG moves, plays sound or runs scripts, or `at` was
    /// given: it was drawn as one still frame, without scripts or audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<Frame>,
}

/// Draw an SVG (or SVGZ) as a PNG, as the MCP tool `render_svg` does.
///
/// An SVG that does not parse is refused with [`Error::InvalidInput`]; one
/// that moves or plays sound is drawn as the still frame at
/// [`RenderOptions::at`], since the renderer refuses scripts and animation.
pub fn render_png(svg: &[u8], options: &RenderOptions) -> Result<RenderedSvg> {
    let svg = expand(svg)?;
    let (drawable, frame) = drawable(&svg, options)?;
    let folder = tempfile::Builder::new()
        .prefix("document-svg-render-")
        .tempdir()?;
    let input = folder.path().join("page.svg");
    let output = folder.path().join("page.png");
    std::fs::write(&input, &drawable)?;
    crate::svg_to_document(&input, &output, &ReverseOptions::default())?;
    let png = std::fs::read(&output)?;
    let (width, height) = png_size(&png)?;
    Ok(RenderedSvg {
        png,
        width,
        height,
        frame,
    })
}

/// The SVG as the renderer can draw it, and the frame it was drawn at.
fn drawable(svg: &[u8], options: &RenderOptions) -> Result<(Vec<u8>, Option<Frame>)> {
    if let Some(at) = options.at
        && (!at.is_finite() || at < 0.0)
    {
        return Err(Error::InvalidInput(
            "at is a number of seconds from 0".into(),
        ));
    }
    let report = check_svg(svg);
    if report.issues.iter().any(|issue| issue.kind == "malformed") {
        return Err(Error::InvalidInput(
            "the SVG does not parse; check_svg says where".into(),
        ));
    }
    let still = report.layers.is_media() || report.layers.scripts > 0 || options.at.is_some();
    if !still {
        return Ok((svg.to_vec(), None));
    }
    let at = options.at.unwrap_or(0.0);
    let (svg, notes) = crate::timeline::drawable(&String::from_utf8_lossy(svg), at);
    Ok((
        svg.into_bytes(),
        Some(Frame {
            at_seconds: at,
            notes,
        }),
    ))
}

fn png_size(png: &[u8]) -> Result<(u32, u32)> {
    // IHDR: width and height are the first two fields of the first chunk.
    if png.len() < 24 || &png[12..16] != b"IHDR" {
        return Err(Error::InvalidInput(
            "the renderer did not write a PNG".into(),
        ));
    }
    let field = |offset: usize| {
        u32::from_be_bytes([
            png[offset],
            png[offset + 1],
            png[offset + 2],
            png[offset + 3],
        ])
    };
    Ok((field(16), field(20)))
}

/// The picture an SVG should look like.
#[derive(Clone, Copy, Debug)]
pub enum Reference<'a> {
    /// A PNG or JPEG file.
    Path(&'a Path),
    /// A PNG or JPEG already in memory.
    Bytes(&'a [u8]),
}

/// Choices for [`similarity`].
#[derive(Clone, Debug, Default)]
pub struct SimilarityOptions {
    pub render: RenderOptions,
    /// Also return a PNG that marks the differences in red.
    pub difference_image: bool,
}

/// How close the drawing of an SVG is to a reference picture.
#[derive(Clone, Debug, Serialize)]
pub struct SvgSimilarity {
    /// One minus the mean absolute colour difference, over white.
    pub pixels: f64,
    /// Agreement of opacity before compositing.
    pub alpha: f64,
    /// Mean structural similarity (SSIM) of the grey levels.
    pub structure: f64,
    /// Agreement of the outlines.
    pub edges: f64,
    /// Reasons the scores may mislead, such as a target of one colour.
    pub notes: Vec<String>,
    /// The size both pictures were compared at.
    pub width: u32,
    pub height: u32,
    /// Estimated tokens of the SVG markup (characters / 3).
    pub svg_tokens: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<Frame>,
    /// The drawing of the SVG, as PNG.
    #[serde(skip)]
    pub drawing_png: Vec<u8>,
    /// The differences in red, as PNG, when asked for.
    #[serde(skip)]
    pub difference_png: Option<Vec<u8>>,
    pub limitations: Vec<&'static str>,
}

/// Draw an SVG and compare the drawing with `reference`, as
/// `docsvg check --reference` and the MCP tool `render_svg` with a
/// reference do.
pub fn similarity(
    svg: &[u8],
    reference: Reference<'_>,
    options: &SimilarityOptions,
) -> Result<SvgSimilarity> {
    let target = match reference {
        Reference::Path(path) => crate::similarity::open_reference(path),
        Reference::Bytes(bytes) => crate::similarity::decode_reference(bytes),
    }
    .map_err(Error::InvalidInput)?;
    let expanded = expand(svg)?;
    let svg_tokens = approx_tokens(&String::from_utf8_lossy(&expanded));
    let rendered = render_png(&expanded, &options.render)?;
    let drawing = image::load_from_memory(&rendered.png)
        .map_err(|problem| Error::InvalidInput(format!("cannot read the drawing: {problem}")))?
        .to_rgba8();
    let (score, alpha) = crate::similarity::compare_with_alpha(&drawing, &target)
        .ok_or_else(|| Error::InvalidInput("one of the pictures is empty".into()))?;
    let difference_png = if options.difference_image {
        let mut png = Vec::new();
        crate::similarity::difference_image(&drawing, &target)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|problem| Error::InvalidInput(problem.to_string()))?;
        Some(png)
    } else {
        None
    };
    Ok(SvgSimilarity {
        pixels: score.pixels,
        alpha,
        structure: score.structure,
        edges: score.edges,
        notes: score.notes,
        width: score.width,
        height: score.height,
        svg_tokens,
        frame: rendered.frame,
        drawing_png: rendered.png,
        difference_png,
        limitations: SIMILARITY_LIMITATIONS.to_vec(),
    })
}

/// The pages of a file for a model's prompt.
#[derive(Clone, Debug, Serialize)]
pub struct PromptResult {
    #[serde(flatten)]
    pub bundle: PromptBundle,
    /// Some pages asked for were left out to fit the token budget; they are
    /// listed in `omitted`.
    pub partial: bool,
    /// The bundle written as `format`, when one was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Read the pages of `input` (one SVG or SVGZ, a folder of pages, or any
/// document docsvg converts) for a prompt, as `docsvg prompt` does. A
/// document is converted into a temporary folder first.
pub fn prompt(
    input: &Path,
    convert: &ConvertOptions,
    options: &PromptOptions,
    format: Option<PromptFormat>,
) -> Result<PromptResult> {
    let loaded = crate::prompt::load_pages(input, convert)?;
    let bundle = crate::prompt::build(
        &loaded.source,
        loaded.source_format,
        &loaded.pages,
        loaded.warnings,
        options,
    )?;
    let text = format
        .map(|format| crate::prompt::render(&bundle, format))
        .transpose()?;
    Ok(PromptResult {
        partial: !bundle.omitted.is_empty(),
        bundle,
        text,
    })
}

/// The SHA-256 of a source, in lowercase hex, to identify the original
/// apart from how it was converted or shown.
pub fn source_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Text boxes of an SVG page, read back from its `<text>` elements.
///
/// The boxes follow the same convention as [`crate::SvgPage::text_spans`]:
/// `x`, `y`, `width` and `height` are in the text's own space and
/// `transform` maps them onto the page, in SVG user units. Widths are
/// estimated from the font size. Returns the spans and whether a limit cut
/// the list short.
pub fn svg_text_spans(svg: &str, max_spans: usize, max_text_bytes: usize) -> (Vec<TextSpan>, bool) {
    let Ok(lines) = crate::prompt::positioned_text_lines(svg, 6) else {
        return (Vec::new(), false);
    };
    let mut spans = Vec::new();
    let mut text_bytes = 0usize;
    for positioned in lines {
        let text = positioned.line.text;
        let next = text_bytes.saturating_add(text.len());
        if spans.len() >= max_spans || next > max_text_bytes {
            return (spans, true);
        }
        text_bytes = next;
        // Corners: top left, top right, bottom right, bottom left.
        let [top_left, top_right, _, bottom_left] = positioned.page_corners;
        let width =
            ((top_right.x - top_left.x).powi(2) + (top_right.y - top_left.y).powi(2)).sqrt();
        let height =
            ((bottom_left.x - top_left.x).powi(2) + (bottom_left.y - top_left.y).powi(2)).sqrt();
        if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let transform = [
            (top_right.x - top_left.x) / width,
            (top_right.y - top_left.y) / width,
            (bottom_left.x - top_left.x) / height,
            (bottom_left.y - top_left.y) / height,
            top_left.x,
            top_left.y,
        ];
        spans.push(TextSpan {
            text,
            x: 0.0,
            y: 0.0,
            width,
            height,
            font_size: positioned.line.size,
            transform,
        });
    }
    (spans, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABEL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40" width="100" height="40"><rect id="box" x="2" y="2" width="40" height="20" fill="#eee"/><text id="label" x="4" y="16" font-size="10">A label that is too long</text></svg>"##;

    #[test]
    fn check_reports_issues_and_its_limits() {
        let result = check(LABEL.as_bytes(), &CheckOptions::default()).unwrap();
        assert!(!result.ok);
        assert!(
            result
                .report
                .issues
                .iter()
                .any(|issue| issue.kind == "text-overflow")
        );
        assert!(result.edits.is_none());
        assert_eq!(result.limitations.len(), CHECK_LIMITATIONS.len());
    }

    #[test]
    fn check_lists_edits_outside_the_allowed_ids() {
        let after = LABEL.replace("fill=\"#eee\"", "fill=\"#f00\"");
        let result = check(
            after.as_bytes(),
            &CheckOptions {
                before: Some(LABEL.into()),
                allow: vec!["label".into()],
                protect: Some(ProtectOptions::default()),
            },
        )
        .unwrap();
        let edits = result.edits.unwrap();
        assert_eq!(edits.changed.len(), 1);
        assert_eq!(result.unexpected_edits, ["box"]);
        assert!(
            result
                .report
                .issues
                .iter()
                .any(|issue| issue.kind == "unexpected-edit")
        );
        // The fill changed everywhere on the box, so the render check sees it.
        let protected = result.protected.unwrap();
        assert_eq!(protected.status, Preservation::Changed);
        assert!(
            result
                .report
                .issues
                .iter()
                .any(|issue| issue.kind == "protected-change")
        );
    }

    #[test]
    fn render_draws_a_png_and_refuses_malformed_svg() {
        let rendered = render_png(LABEL.as_bytes(), &RenderOptions::default()).unwrap();
        assert!(rendered.png.starts_with(b"\x89PNG"));
        assert!(rendered.width > 0 && rendered.height > 0);
        assert!(rendered.frame.is_none());
        let error = render_png(b"<svg", &RenderOptions::default()).unwrap_err();
        assert_eq!(error.code(), "invalid_input");
        let error =
            render_png(LABEL.as_bytes(), &RenderOptions { at: Some(f64::NAN) }).unwrap_err();
        assert_eq!(error.code(), "invalid_input");
    }

    #[test]
    fn similarity_of_a_drawing_with_itself_is_high() {
        let rendered = render_png(LABEL.as_bytes(), &RenderOptions::default()).unwrap();
        let score = similarity(
            LABEL.as_bytes(),
            Reference::Bytes(&rendered.png),
            &SimilarityOptions {
                difference_image: true,
                ..SimilarityOptions::default()
            },
        )
        .unwrap();
        assert!(score.pixels > 0.99, "{score:?}");
        assert!(score.structure > 0.95, "{score:?}");
        assert!(score.difference_png.unwrap().starts_with(b"\x89PNG"));
        assert!(score.svg_tokens > 0);
        let error = similarity(
            LABEL.as_bytes(),
            Reference::Bytes(b"not a picture"),
            &SimilarityOptions::default(),
        )
        .unwrap_err();
        assert_eq!(error.code(), "invalid_input");
    }

    #[test]
    fn prompt_returns_the_bundle_and_its_text() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.svg");
        std::fs::write(&path, LABEL).unwrap();
        let result = prompt(
            &path,
            &ConvertOptions::default(),
            &PromptOptions {
                mode: crate::prompt::PromptMode::Text,
                ..PromptOptions::default()
            },
            Some(PromptFormat::Xml),
        )
        .unwrap();
        assert!(!result.partial);
        assert_eq!(result.bundle.page_count, 1);
        assert_eq!(
            result.bundle.pages[0].text[0].text,
            "A label that is too long"
        );
        assert!(result.text.unwrap().contains("A label that is too long"));
        let value = serde_json::to_value(
            prompt(
                &path,
                &ConvertOptions::default(),
                &PromptOptions::default(),
                None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(value["page_count"], 1);
        assert_eq!(value["partial"], false);
    }

    #[test]
    fn text_spans_are_read_back_with_a_page_transform() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><g transform="translate(10 20)"><text x="5" y="30" font-size="10">Hello</text></g><text x="50" y="80" font-size="8">World</text></svg>"#;
        let (spans, truncated) = svg_text_spans(svg, 10, 1000);
        assert!(!truncated);
        assert_eq!(spans.len(), 2);
        let hello = &spans[0];
        assert_eq!(hello.text, "Hello");
        // The top left corner sits 0.8 em above the baseline.
        assert!((hello.transform[4] - 15.0).abs() < 1e-6, "{hello:?}");
        assert!((hello.transform[5] - 42.0).abs() < 1e-6, "{hello:?}");
        assert!((hello.height - 10.0).abs() < 1e-6);
        assert!(hello.width > 0.0);
        let (spans, truncated) = svg_text_spans(svg, 1, 1000);
        assert!(truncated);
        assert_eq!(spans.len(), 1);
        let (spans, truncated) = svg_text_spans(svg, 10, 3);
        assert!(truncated);
        assert!(spans.is_empty());
    }
}
