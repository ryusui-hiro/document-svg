//! Remarks from a meeting recording turned into annotations, with the page
//! and the quote checked here rather than taken from the model.
//!
//! A model that watched and listened to a recording of a meeting (a review
//! of a deck shared on screen) proposes remark candidates
//! ([`RemarkCandidates`], `schemas/1.0/meeting-remarks.schema.json`): for
//! each remark the stretch of the recording, a summary, the words it points
//! at, the page numbers the model thinks were on screen, and whether the
//! model heard and saw it (`observed`) or concluded it (`inferred`), as the
//! inspection recipe's external steps record it. [`import_remarks`] decides
//! everything else deterministically:
//!
//! - **The page** comes from the recording's frames, not the model. Every
//!   frame given ([`RecordingFrame`], a still of the screen at a second of
//!   the recording) is compared with every page's drawing ([`PageImage`])
//!   with [`crate::similarity::compare`], the score `render_svg` uses
//!   against a reference picture. A screen share shows the page scaled down
//!   with margins around it, so the frame is cut to the page first: to the
//!   crop the caller gives, or else to the box of what differs from the
//!   colour of its corners. A frame shows a page when that page scores at
//!   least [`ImportOptions::min_score`] and every other page at least
//!   [`ImportOptions::min_margin`] less; pages closer than that make the
//!   frame `ambiguous`, and nothing is assigned to either of them.
//! - **The model's page numbers** are only compared with that: a number the
//!   document does not have stops the remark (`page_not_found`), and a
//!   number that disagrees with the frames is a flag on the annotation for
//!   the person who reviews it.
//! - **The quote** is looked for on the decided page with the grounded
//!   answer verifier ([`super::grounding::verify`]: exact, whitespace, NFKC,
//!   hyphenation) and kept as a `TextQuoteSelector` with its context and a
//!   `TextPositionSelector` of the document's own words. Not on the page,
//!   on another page or on the page twice, the remark is not annotated.
//! - **The revision**: a remark made on another revision of the document
//!   (`revision`) is not annotated.
//!
//! Every annotation is a model's proposal: `origin.type` `ai` with the
//! provider, model, run id and prompt version, the model's confidence as it
//! gave it, `review.status` `needs_review`, and evidence of the kind
//! [`MEDIA_TIME_RANGE`] (the recording's SHA-256 and the seconds), the
//! frames that decided the page and the document's words. Neither the
//! recording nor a transcript is put in the sidecar. A remark that is not
//! annotated is kept in [`ImportReport::unplaced`] with the reason. A person
//! approves or rejects the proposals in a session ([`review_commands`]).
//!
//! Nothing here calls a model, reads the clock or the network: the same
//! candidates, frames and pages give the same bytes.

use std::collections::BTreeSet;

use image::{RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::SCHEMA_VERSION;
use super::annotation::{
    Annotation, AnnotationSet, Body, EvidenceRef, MEDIA_TIME_RANGE, MergeReport, Origin,
    OriginType, Review, ReviewEvent, ReviewStatus, Target, merge_candidates,
};
use super::grounding::{
    AnswerOrigin, Citation, CitationReport, CitationStatus, Claim, ClaimKind, DocumentRef,
    GroundedAnswer, MatchLevel, Quote,
};
use super::manifest::{DocumentManifest, ElementIndex, page_id, sha256_hex};
use super::recipe::definition::canonical_json;
use super::recipe::run::Observation;
use super::resolve::quote_for;
use super::selector::{Selector, TextPositionSelector};
use super::session::{Command, DocumentSession, propose_commands};

/// The `schema` of remark candidates.
pub const CANDIDATES: &str = "document-svg/meeting-remarks";
/// The `schema` of a list of frames ([`FrameList`]).
pub const FRAMES: &str = "document-svg/recording-frames";
/// The name in a report's `report` field.
pub const REPORT: &str = "document-svg/meeting-remarks-import";
/// `schemas/1.0/meeting-remarks.schema.json`: every field required and
/// optional ones nullable, so it serves Structured Outputs in strict mode.
pub const CANDIDATES_SCHEMA: &str = include_str!("../../schemas/1.0/meeting-remarks.schema.json");
/// `schemas/1.0/meeting-remarks-report.schema.json`.
pub const REPORT_SCHEMA: &str =
    include_str!("../../schemas/1.0/meeting-remarks-report.schema.json");
/// Who proposes the annotations in a session.
pub const ACTOR: &str = "docsvg annotate import-remarks";

/// What an annotation from a remark means; every report states it.
pub const MEANING: &str = "an annotation says that a frame of the recording at the remark's time shows this page and that the quoted words are on it; it does not say that the model heard the remark right or that the remark is correct. Every annotation needs a person's review.";

/// Least score for a frame to show a page. On the fixtures a page drawn
/// scaled down onto a margin (55 to 90 % of the frame's width, with noise)
/// scores 0.93 to 0.998 against itself, at most 0.61 against the other
/// pages of the deck, and a desktop with no page at most 0.35.
pub const DEFAULT_MIN_SCORE: f64 = 0.7;
/// Least lead of the best page over every other for a frame to show it. On
/// the fixtures the right page leads by 0.33 or more; two pages that differ
/// in a letter of the title and two amounts are within 0.002 of each other.
pub const DEFAULT_MIN_MARGIN: f64 = 0.05;
/// The longest side frames and pages are compared at, in pixels.
pub const COMPARE_SIDE: u32 = 256;
/// A cut frame narrower or lower than this, in pixels, shows nothing.
pub const MIN_CROP_SIDE: u32 = 16;
/// How far, per channel of 0 to 255, a pixel may be from the corner colour
/// and still count as margin.
pub const MARGIN_TOLERANCE: u8 = 24;
/// Most remarks read from one file.
pub const MAX_REMARKS: usize = 10_000;

// ------------------------------------------------------------------ input

/// The document the remarks are about, as the caller filled it in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDocument {
    /// The manifest's `documentId`; `null` for any.
    #[serde(default)]
    pub document_id: Option<String>,
    /// The `sourceSha256` of the revision shown in the meeting.
    #[serde(default)]
    pub revision: Option<String>,
}

/// The recording, by hash only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingRef {
    /// SHA-256 of the recording file, 64 hex digits.
    pub sha256: String,
    #[serde(default)]
    pub duration_seconds: Option<f64>,
}

/// One remark the model proposes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remark {
    pub id: String,
    /// Seconds from the start of the recording.
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// What was said, in a sentence. Not a transcript.
    pub summary: String,
    /// The words on the page the remark is about, as shown.
    #[serde(default)]
    pub quote: Option<String>,
    /// Physical page numbers from 1 the model thinks were on screen.
    #[serde(default)]
    pub pages: Vec<i64>,
    /// `observed`: heard and seen in the recording; `inferred`: concluded.
    pub observation: Observation,
    /// The `sourceSha256` the remark is about when it is not the document's.
    #[serde(default)]
    pub revision: Option<String>,
    /// As the model gave it; not a probability.
    #[serde(default)]
    pub confidence: Option<f64>,
}

/// A model's remark candidates from one recording of one document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemarkCandidates {
    pub schema: String,
    pub schema_version: String,
    #[serde(default)]
    pub document: CandidateDocument,
    pub recording: RecordingRef,
    /// Filled in by the caller, not the model.
    #[serde(default)]
    pub origin: Option<AnswerOrigin>,
    pub remarks: Vec<Remark>,
}

/// A still of the recording.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingFrame {
    /// Seconds from the start of the recording.
    pub seconds: f64,
    pub image: RgbaImage,
    /// SHA-256 of the file the frame was read from.
    pub sha256: String,
    /// Where the shared screen is in the frame, `[x, y, width, height]` in
    /// pixels from the top left. Without it the frame is cut to the box of
    /// what differs from its corner colour.
    pub crop: Option<[u32; 4]>,
}

/// One entry of a [`FrameList`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameEntry {
    pub seconds: f64,
    /// A PNG or JPEG file, relative to the list.
    pub path: String,
    /// When given, the file must have this SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
}

/// The frames a caller took from a recording, as a JSON file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameList {
    pub schema: String,
    pub schema_version: String,
    /// SHA-256 of the recording the frames were taken from.
    pub recording_sha256: String,
    pub frames: Vec<FrameEntry>,
}

/// A page as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct PageImage {
    pub page_id: String,
    pub image: RgbaImage,
}

/// Thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOptions {
    /// Least score, 0 to 1, for a frame to show a page.
    pub min_score: f64,
    /// Least lead, 0 to 1, of the best page over every other.
    pub min_margin: f64,
    /// Frames this many seconds before the start or after the end of a
    /// remark count for it too.
    pub slack_seconds: f64,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            min_score: DEFAULT_MIN_SCORE,
            min_margin: DEFAULT_MIN_MARGIN,
            slack_seconds: 0.0,
        }
    }
}

impl ImportOptions {
    /// # Errors
    ///
    /// When a threshold is out of range.
    pub fn check(&self) -> Result<(), String> {
        if !(self.min_score.is_finite() && self.min_score > 0.0 && self.min_score <= 1.0) {
            return Err(format!(
                "minScore must be above 0 and at most 1, not {}",
                self.min_score
            ));
        }
        if !(self.min_margin.is_finite() && (0.0..1.0).contains(&self.min_margin)) {
            return Err(format!(
                "minMargin must be at least 0 and below 1, not {}",
                self.min_margin
            ));
        }
        if !(self.slack_seconds.is_finite() && self.slack_seconds >= 0.0) {
            return Err(format!(
                "slackSeconds must be 0 or more, not {}",
                self.slack_seconds
            ));
        }
        Ok(())
    }
}

// ----------------------------------------------------------------- report

/// What became of the candidates as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    /// Every remark became an annotation.
    Accepted,
    /// Some did.
    Partial,
    /// None did.
    None,
    /// The candidates were not read: another schema, document or recording.
    Refused,
}

/// How a frame was cut to the shared screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CropMethod {
    /// The caller's crop.
    Given,
    /// The box of what differs from the corner colour.
    Trimmed,
    /// Nothing differs from the corner colour, or the box is too small.
    Empty,
    /// The crop is outside the frame.
    Invalid,
}

/// Which page a frame shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameDecision {
    /// One page, by the thresholds.
    Matched,
    /// Two or more pages within the margin of each other: none is chosen.
    Ambiguous,
    /// No page scores enough.
    NoMatch,
}

/// A page's score against a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageScore {
    pub page_id: String,
    /// 0 to 1, four decimals.
    pub score: f64,
}

/// What one frame shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameMatch {
    pub seconds: f64,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    /// The part compared, `[x, y, width, height]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[u32; 4]>,
    pub crop_method: CropMethod,
    pub decision: FrameDecision,
    /// The page shown, or the pages it cannot be told from.
    pub page_ids: Vec<String>,
    /// Every page, best first.
    pub scores: Vec<PageScore>,
}

/// Why an annotation needs more than the usual review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagCode {
    /// The model named other page numbers than the frames show.
    PageClaimMismatch,
    /// The model concluded the remark rather than heard and saw it.
    Inferred,
}

/// A flag and what it means here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    pub code: FlagCode,
    pub message: String,
}

/// A remark that became an annotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placed {
    pub remark_id: String,
    pub annotation_id: String,
    pub page_id: String,
    /// The seconds of the frames that showed the page.
    pub frames: Vec<f64>,
    pub match_level: MatchLevel,
    /// The document's own words where the quote was found.
    pub document_text: String,
    pub text_range: [usize; 2],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Flag>,
}

/// Why a remark did not become an annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnplacedCode {
    /// No id, no summary, or not `0 <= start <= end`.
    Invalid,
    /// Another remark has the id.
    DuplicateId,
    /// It ends after the recording does.
    OutsideRecording,
    /// About another revision of the document.
    StaleRevision,
    /// The model named a page the document does not have.
    PageNotFound,
    /// No frame falls in the remark's time.
    NoFrame,
    /// No frame at that time shows a page of this revision.
    FrameUnmatched,
    /// The frames cannot tell two or more pages apart, or show different
    /// pages.
    AmbiguousPage,
    /// The remark quotes nothing, so it has no place on the page.
    NoQuote,
    /// The quote is on no page.
    QuoteNotFound,
    /// The quote is on another page than the frames show.
    QuoteNotOnPage,
    /// The quote is on the page more than once.
    QuoteAmbiguous,
}

/// A remark kept without an annotation, with the reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unplaced {
    pub remark_id: String,
    pub reason: UnplacedCode,
    pub message: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    pub observation: Observation,
    #[serde(default)]
    pub confidence: Option<f64>,
    /// The page the frames show, when they decided one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// The pages the frames could not tell apart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    /// Where the quote is instead, for `quote_not_on_page`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found_on: Vec<String>,
    /// The seconds of the frames looked at.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<f64>,
}

/// The document the remarks were imported on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentIdentity {
    pub document_id: String,
    pub source_sha256: String,
    pub rendition_id: String,
}

/// Counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub remarks: usize,
    pub annotated: usize,
    /// Annotations with a flag.
    pub flagged: usize,
    pub unplaced: usize,
    pub frames: usize,
}

/// What [`import_remarks`] did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// [`REPORT`].
    pub report: String,
    pub schema_version: String,
    pub status: ImportStatus,
    pub meaning: String,
    /// Why the candidates were refused, when they were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    pub document: DocumentIdentity,
    /// The recording's SHA-256.
    pub recording_sha256: String,
    /// `sha256:` of the canonical JSON of everything the result rests on:
    /// the candidates, the document, the frames' hashes and crops, the
    /// pages' sizes and the options.
    pub inputs_digest: String,
    pub origin: AnswerOrigin,
    pub options: ImportOptions,
    pub summary: Summary,
    pub frames: Vec<FrameMatch>,
    pub annotated: Vec<Placed>,
    pub unplaced: Vec<Unplaced>,
    /// The proposals, all `needs_review`; `None` when refused.
    #[serde(default)]
    pub annotations: Option<AnnotationSet>,
}

// ------------------------------------------------------------ the matching

/// `image` on white, cut to `crop` and shrunk to [`COMPARE_SIDE`].
fn prepared(image: &RgbaImage, crop: [u32; 4]) -> RgbaImage {
    let [x, y, width, height] = crop;
    let cut = imageops::crop_imm(image, x, y, width, height).to_image();
    let flat = crate::similarity::on_white(&cut);
    let longest = width.max(height);
    if longest <= COMPARE_SIDE {
        return flat;
    }
    let scale = f64::from(COMPARE_SIDE) / f64::from(longest);
    imageops::resize(
        &flat,
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
        imageops::FilterType::Triangle,
    )
}

/// The box of what differs from the corner colour (the one most corners
/// share), on white. `None` when nothing does.
fn content_box(image: &RgbaImage) -> Option<[u32; 4]> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let on_white = |pixel: &image::Rgba<u8>| -> [u8; 3] {
        let alpha = f64::from(pixel[3]) / 255.0;
        let channel = |value: u8| (f64::from(value) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
        [channel(pixel[0]), channel(pixel[1]), channel(pixel[2])]
    };
    let close = |a: [u8; 3], b: [u8; 3]| {
        a.iter()
            .zip(&b)
            .all(|(a, b)| a.abs_diff(*b) <= MARGIN_TOLERANCE)
    };
    let corners = [
        on_white(image.get_pixel(0, 0)),
        on_white(image.get_pixel(width - 1, 0)),
        on_white(image.get_pixel(0, height - 1)),
        on_white(image.get_pixel(width - 1, height - 1)),
    ];
    let mut border = corners[0];
    let mut best = 0;
    for corner in corners {
        let count = corners
            .iter()
            .filter(|other| close(corner, **other))
            .count();
        if count > best {
            best = count;
            border = corner;
        }
    }
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for (x, y, pixel) in image.enumerate_pixels() {
        if !close(on_white(pixel), border) {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    (left <= right && top <= bottom).then(|| [left, top, right - left + 1, bottom - top + 1])
}

/// A page ready to compare: whole, and cut to its content.
struct PreparedPage {
    page_id: String,
    variants: Vec<RgbaImage>,
}

fn prepare_page(page: &PageImage) -> PreparedPage {
    let (width, height) = page.image.dimensions();
    let mut variants = Vec::new();
    if width > 0 && height > 0 {
        let whole = [0, 0, width, height];
        variants.push(prepared(&page.image, whole));
        if let Some(content) = content_box(&page.image)
            && content != whole
            && content[2] >= MIN_CROP_SIDE
            && content[3] >= MIN_CROP_SIDE
        {
            variants.push(prepared(&page.image, content));
        }
    }
    PreparedPage {
        page_id: page.page_id.clone(),
        variants,
    }
}

/// How alike a page and a cut frame are: the mean of the structure (SSIM)
/// and edge scores of [`crate::similarity::compare`], the better of the
/// whole page and the page cut to its content.
fn page_score(page: &PreparedPage, frame: &RgbaImage) -> f64 {
    page.variants
        .iter()
        .filter_map(|variant| crate::similarity::compare(variant, frame))
        .map(|score| (score.structure + score.edges) / 2.0)
        .fold(0.0, f64::max)
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0 + 0.0
}

fn match_frame(
    frame: &RecordingFrame,
    pages: &[PreparedPage],
    options: &ImportOptions,
) -> FrameMatch {
    let (width, height) = frame.image.dimensions();
    let (crop, method) = match frame.crop {
        Some(crop @ [x, y, w, h]) => {
            if w == 0
                || h == 0
                || u64::from(x) + u64::from(w) > u64::from(width)
                || u64::from(y) + u64::from(h) > u64::from(height)
            {
                (Some(crop), CropMethod::Invalid)
            } else {
                (Some(crop), CropMethod::Given)
            }
        }
        None => match content_box(&frame.image) {
            Some(crop) => (Some(crop), CropMethod::Trimmed),
            None => (None, CropMethod::Empty),
        },
    };
    let method = match (method, crop) {
        (CropMethod::Given | CropMethod::Trimmed, Some([_, _, w, h]))
            if w < MIN_CROP_SIDE || h < MIN_CROP_SIDE =>
        {
            CropMethod::Empty
        }
        (method, _) => method,
    };
    let mut result = FrameMatch {
        seconds: frame.seconds,
        sha256: frame.sha256.clone(),
        width,
        height,
        crop,
        crop_method: method,
        decision: FrameDecision::NoMatch,
        page_ids: Vec::new(),
        scores: Vec::new(),
    };
    let Some(crop) = crop.filter(|_| matches!(method, CropMethod::Given | CropMethod::Trimmed))
    else {
        return result;
    };
    let cut = prepared(&frame.image, crop);
    let mut scores: Vec<(usize, f64)> = pages
        .iter()
        .enumerate()
        .map(|(position, page)| (position, page_score(page, &cut)))
        .collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    if let Some(&(_, best)) = scores.first()
        && best >= options.min_score
    {
        // The best page, and every other that does not trail it by the
        // margin, in page order.
        let mut close: Vec<usize> = scores
            .iter()
            .filter(|(_, score)| {
                *score >= options.min_score && (*score >= best || best - score < options.min_margin)
            })
            .map(|(position, _)| *position)
            .collect();
        close.sort_unstable();
        let close: Vec<String> = close
            .into_iter()
            .map(|position| pages[position].page_id.clone())
            .collect();
        result.decision = if close.len() == 1 {
            FrameDecision::Matched
        } else {
            FrameDecision::Ambiguous
        };
        result.page_ids = close;
    }
    result.scores = scores
        .into_iter()
        .map(|(position, score)| PageScore {
            page_id: pages[position].page_id.clone(),
            score: round4(score),
        })
        .collect();
    result
}

// ------------------------------------------------------------- the import

fn valid_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn same_revision(cited: &str, actual: &str) -> bool {
    let cited = cited.trim();
    let cited = cited.strip_prefix("sha256:").unwrap_or(cited);
    cited.eq_ignore_ascii_case(actual)
}

/// The frames in time order (and by hash at the same second), so the order
/// they are given in changes nothing.
fn sorted_frames(frames: &[RecordingFrame]) -> Vec<&RecordingFrame> {
    let mut ordered: Vec<&RecordingFrame> = frames.iter().collect();
    ordered.sort_by(|a, b| {
        a.seconds
            .total_cmp(&b.seconds)
            .then(a.sha256.cmp(&b.sha256))
            .then(a.crop.cmp(&b.crop))
    });
    ordered
}

/// `sha256:` of the canonical JSON of what the import rests on.
fn inputs_digest(
    candidates: &RemarkCandidates,
    manifest: &DocumentManifest,
    frames: &[RecordingFrame],
    pages: &[PageImage],
    recording_sha256: &str,
    options: &ImportOptions,
) -> String {
    let value = json!({
        "candidates": serde_json::to_value(candidates).unwrap_or_default(),
        "document": {
            "documentId": manifest.document_id,
            "sourceSha256": manifest.source_sha256,
            "renditionId": manifest.rendition_id,
        },
        "recordingSha256": recording_sha256,
        "frames": sorted_frames(frames).into_iter().map(|frame| json!({
            "seconds": frame.seconds,
            "sha256": frame.sha256,
            "crop": frame.crop,
        })).collect::<Vec<_>>(),
        "pages": pages.iter().map(|page| json!({
            "pageId": page.page_id,
            "width": page.image.width(),
            "height": page.image.height(),
            "sha256": sha256_hex(page.image.as_raw()),
        })).collect::<Vec<_>>(),
        "options": serde_json::to_value(options).unwrap_or_default(),
    });
    format!("sha256:{}", sha256_hex(canonical_json(&value).as_bytes()))
}

/// A remark on its way: the page decided, the quote still to find.
struct Pending<'a> {
    remark: &'a Remark,
    page_id: String,
    frames: Vec<f64>,
    frame_notes: Vec<String>,
    flags: Vec<Flag>,
}

/// Import `candidates` on the document `manifest` and `indexes` describe,
/// deciding each remark's page from `frames` (stills of the recording whose
/// SHA-256 is `recording_sha256`) compared with `pages` (each page's
/// drawing), and its place from its quote. See the module documentation for
/// the rules.
#[must_use]
pub fn import_remarks(
    candidates: &RemarkCandidates,
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
    pages: &[PageImage],
    frames: &[RecordingFrame],
    recording_sha256: &str,
    options: &ImportOptions,
) -> ImportReport {
    let origin = candidates.origin.clone().unwrap_or_default();
    let mut report = ImportReport {
        report: REPORT.into(),
        schema_version: SCHEMA_VERSION.into(),
        status: ImportStatus::None,
        meaning: MEANING.into(),
        refused: Vec::new(),
        document: DocumentIdentity {
            document_id: manifest.document_id.clone(),
            source_sha256: manifest.source_sha256.clone(),
            rendition_id: manifest.rendition_id.clone(),
        },
        recording_sha256: candidates.recording.sha256.to_ascii_lowercase(),
        inputs_digest: inputs_digest(
            candidates,
            manifest,
            frames,
            pages,
            recording_sha256,
            options,
        ),
        origin: origin.clone(),
        options: *options,
        summary: Summary {
            remarks: candidates.remarks.len(),
            frames: frames.len(),
            ..Summary::default()
        },
        frames: Vec::new(),
        annotated: Vec::new(),
        unplaced: Vec::new(),
        annotations: None,
    };
    if candidates.schema != CANDIDATES || !candidates.schema_version.starts_with("1.") {
        report.refused.push(format!(
            "the candidates are {} {}, not {CANDIDATES} 1.x",
            candidates.schema, candidates.schema_version
        ));
    }
    if let Err(problem) = options.check() {
        report.refused.push(problem);
    }
    if let Some(document) = &candidates.document.document_id
        && *document != manifest.document_id
    {
        report.refused.push(format!(
            "the remarks are about document {document}; the document given is {}",
            manifest.document_id
        ));
    }
    if !valid_sha256(&candidates.recording.sha256) {
        report
            .refused
            .push("recording.sha256 is not 64 hex digits".into());
    } else if !candidates
        .recording
        .sha256
        .eq_ignore_ascii_case(recording_sha256)
    {
        report.refused.push(format!(
            "the remarks are about recording {}, the frames are of {recording_sha256}",
            candidates.recording.sha256
        ));
    }
    if candidates.remarks.len() > MAX_REMARKS {
        report.refused.push(format!(
            "{} remarks; at most {MAX_REMARKS} are read",
            candidates.remarks.len()
        ));
    }
    let missing: Vec<&str> = manifest
        .pages
        .iter()
        .filter(|page| !pages.iter().any(|image| image.page_id == page.page_id))
        .map(|page| page.page_id.as_str())
        .collect();
    if !missing.is_empty() {
        report.refused.push(format!(
            "no drawing was given for {}; every page is needed to compare the frames with",
            missing.join(", ")
        ));
    }
    if !report.refused.is_empty() {
        report.status = ImportStatus::Refused;
        return report;
    }

    let prepared_pages: Vec<PreparedPage> = manifest
        .pages
        .iter()
        .filter_map(|page| pages.iter().find(|image| image.page_id == page.page_id))
        .map(prepare_page)
        .collect();
    report.frames = sorted_frames(frames)
        .iter()
        .map(|frame| match_frame(frame, &prepared_pages, options))
        .collect();

    let mut seen = BTreeSet::new();
    let mut pending = Vec::new();
    for remark in &candidates.remarks {
        let unplaced = |reason: UnplacedCode, message: String| Unplaced {
            remark_id: remark.id.clone(),
            reason,
            message,
            start_seconds: remark.start_seconds,
            end_seconds: remark.end_seconds,
            summary: remark.summary.clone(),
            quote: remark.quote.clone(),
            observation: remark.observation,
            confidence: remark.confidence,
            page_id: None,
            candidates: Vec::new(),
            found_on: Vec::new(),
            frames: Vec::new(),
        };
        let (start, end) = (remark.start_seconds, remark.end_seconds);
        if remark.id.trim().is_empty()
            || remark.summary.trim().is_empty()
            || !(start.is_finite() && end.is_finite())
            || start < 0.0
            || end < start
        {
            report.unplaced.push(unplaced(
                UnplacedCode::Invalid,
                "a remark needs an id, a summary and 0 <= startSeconds <= endSeconds".into(),
            ));
            continue;
        }
        if !seen.insert(remark.id.as_str()) {
            report.unplaced.push(unplaced(
                UnplacedCode::DuplicateId,
                "another remark has this id".into(),
            ));
            continue;
        }
        if let Some(duration) = candidates.recording.duration_seconds
            && duration.is_finite()
            && end > duration + 1e-9
        {
            report.unplaced.push(unplaced(
                UnplacedCode::OutsideRecording,
                format!("the recording is {duration} s long"),
            ));
            continue;
        }
        if let Some(revision) = remark
            .revision
            .as_deref()
            .or(candidates.document.revision.as_deref())
            && !same_revision(revision, &manifest.source_sha256)
        {
            report.unplaced.push(unplaced(
                UnplacedCode::StaleRevision,
                format!(
                    "made on revision {revision} of the document, which is now {}; import it against that revision, then carry the annotations over with docsvg annotate reanchor",
                    manifest.source_sha256
                ),
            ));
            continue;
        }
        let absent: Vec<String> = remark
            .pages
            .iter()
            .filter(|number| {
                **number < 1
                    || usize::try_from(**number)
                        .map_or(true, |number| manifest.page(&page_id(number)).is_none())
            })
            .map(ToString::to_string)
            .collect();
        if !absent.is_empty() {
            report.unplaced.push(unplaced(
                UnplacedCode::PageNotFound,
                format!(
                    "the model named page {} and the document has {} page(s); the remark is kept for a person rather than placed by the frames alone",
                    absent.join(", "),
                    manifest.page_count
                ),
            ));
            continue;
        }

        // The page, from the frames in the remark's time.
        let (from, to) = (start - options.slack_seconds, end + options.slack_seconds);
        let shown: Vec<&FrameMatch> = report
            .frames
            .iter()
            .filter(|frame| frame.seconds >= from && frame.seconds <= to)
            .collect();
        let seconds: Vec<f64> = shown.iter().map(|frame| frame.seconds).collect();
        if shown.is_empty() {
            report.unplaced.push(unplaced(
                UnplacedCode::NoFrame,
                format!(
                    "no frame was given between {from} and {to} s; the page is not taken from the model alone"
                ),
            ));
            continue;
        }
        let mut decided = BTreeSet::new();
        let mut unclear = BTreeSet::new();
        for frame in &shown {
            match frame.decision {
                FrameDecision::Matched => {
                    decided.insert(frame.page_ids[0].clone());
                }
                FrameDecision::Ambiguous => unclear.extend(frame.page_ids.iter().cloned()),
                FrameDecision::NoMatch => {}
            }
        }
        let position = |id: &String| {
            manifest
                .pages
                .iter()
                .position(|page| page.page_id == *id)
                .unwrap_or(usize::MAX)
        };
        if !unclear.is_empty() || decided.len() > 1 {
            let mut candidates: Vec<String> = unclear.union(&decided).cloned().collect();
            candidates.sort_by_key(position);
            let mut entry = unplaced(
                UnplacedCode::AmbiguousPage,
                if unclear.is_empty() {
                    format!(
                        "the frames at this time show different pages ({}); none is chosen",
                        candidates.join(", ")
                    )
                } else {
                    format!(
                        "the frames at this time cannot tell {} apart (within {} of each other); none is chosen",
                        candidates.join(", "),
                        options.min_margin
                    )
                },
            );
            entry.candidates = candidates;
            entry.frames = seconds;
            report.unplaced.push(entry);
            continue;
        }
        let Some(page) = decided.into_iter().next() else {
            let mut entry = unplaced(
                UnplacedCode::FrameUnmatched,
                format!(
                    "no frame at this time shows a page of this revision (no page scores {} or more); it may show another revision, another window or nothing",
                    options.min_score
                ),
            );
            entry.frames = seconds;
            report.unplaced.push(entry);
            continue;
        };
        let matched: Vec<&FrameMatch> = shown
            .iter()
            .copied()
            .filter(|frame| frame.decision == FrameDecision::Matched)
            .collect();
        let mut flags = Vec::new();
        let number = position(&page) + 1;
        if !remark.pages.is_empty() && !remark.pages.contains(&(number as i64)) {
            flags.push(Flag {
                code: FlagCode::PageClaimMismatch,
                message: format!(
                    "the model said page {}; the frame(s) at {} s show {page}",
                    remark
                        .pages
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                    matched
                        .iter()
                        .map(|frame| frame.seconds.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
        if remark.observation == Observation::Inferred {
            flags.push(Flag {
                code: FlagCode::Inferred,
                message: "the model concluded this remark rather than heard and saw it".into(),
            });
        }
        let frame_notes = matched
            .iter()
            .map(|frame| {
                let next = frame
                    .scores
                    .iter()
                    .find(|score| score.page_id != page)
                    .map(|score| format!(", next {} {}", score.page_id, score.score))
                    .unwrap_or_default();
                let own = frame
                    .scores
                    .iter()
                    .find(|score| score.page_id == page)
                    .map_or(0.0, |score| score.score);
                format!(
                    "frame at {} s, sha256 {}: {page} {own}{next}",
                    frame.seconds, frame.sha256
                )
            })
            .collect();
        if remark
            .quote
            .as_ref()
            .is_none_or(|quote| quote.trim().is_empty())
        {
            let mut entry = unplaced(
                UnplacedCode::NoQuote,
                format!("the frames show {page}, but the remark quotes nothing to place it by"),
            );
            entry.page_id = Some(page);
            entry.frames = seconds;
            report.unplaced.push(entry);
            continue;
        }
        pending.push(Pending {
            remark,
            page_id: page,
            frames: matched.iter().map(|frame| frame.seconds).collect(),
            frame_notes,
            flags,
        });
    }

    // The quotes, with the grounded answer verifier.
    let answer = GroundedAnswer {
        schema_version: "1.0".into(),
        question: None,
        answer_status: Default::default(),
        answer: None,
        document: DocumentRef {
            document_id: manifest.document_id.clone(),
            revision: Some(manifest.source_sha256.clone()),
        },
        claims: pending
            .iter()
            .map(|item| Claim {
                id: item.remark.id.clone(),
                text: item.remark.summary.clone(),
                kind: ClaimKind::Inferred,
                citations: vec![Citation {
                    page_id: Some(item.page_id.clone()),
                    quote: item.remark.quote.clone().map(|exact| Quote {
                        exact,
                        prefix: None,
                        suffix: None,
                    }),
                    ..Citation::default()
                }],
                values: Vec::new(),
                computation: None,
            })
            .collect(),
        origin: None,
    };
    let verdicts = super::grounding::verify(&answer, manifest, indexes);
    let mut annotations = Vec::new();
    for (item, verdict) in pending.into_iter().zip(&verdicts.claims) {
        let remark = item.remark;
        let citation: Option<&CitationReport> =
            verdict.evidence.first().or(verdict.dropped.first());
        let index = indexes.iter().find(|index| index.page_id == item.page_id);
        match (citation, index) {
            (Some(found), Some(index))
                if found.status == CitationStatus::Found
                    && found.text_range.is_some()
                    && found.document_text.is_some() =>
            {
                let range = found.text_range.unwrap_or_default();
                let document_text = found.document_text.clone().unwrap_or_default();
                let mut selectors = Vec::new();
                if let Some(quote) = quote_for(&index.text, range) {
                    selectors.push(Selector::TextQuote(quote));
                }
                selectors.push(Selector::TextPosition(TextPositionSelector {
                    start: range[0],
                    end: range[1],
                }));
                annotations.push(annotation(
                    remark,
                    &item,
                    &candidates.recording.sha256.to_ascii_lowercase(),
                    &origin,
                    manifest,
                    selectors,
                    &document_text,
                    found.match_level.unwrap_or(MatchLevel::Exact),
                ));
                report.annotated.push(Placed {
                    remark_id: remark.id.clone(),
                    annotation_id: remark.id.clone(),
                    page_id: item.page_id.clone(),
                    frames: item.frames.clone(),
                    match_level: found.match_level.unwrap_or(MatchLevel::Exact),
                    document_text,
                    text_range: range,
                    flags: item.flags.clone(),
                });
            }
            (found, _) => {
                let status = found.map_or(CitationStatus::Invalid, |found| found.status);
                let reason = match status {
                    CitationStatus::WrongPage => UnplacedCode::QuoteNotOnPage,
                    CitationStatus::Ambiguous => UnplacedCode::QuoteAmbiguous,
                    _ => UnplacedCode::QuoteNotFound,
                };
                let message = found
                    .and_then(|found| found.message.clone())
                    .unwrap_or_else(|| status.name().replace('_', " "));
                let mut found_on: Vec<String> = found
                    .map(|found| {
                        found
                            .found_on
                            .iter()
                            .map(|place| place.page_id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                found_on.dedup();
                report.unplaced.push(Unplaced {
                    remark_id: remark.id.clone(),
                    reason,
                    message: format!("the frames show {}; {message}", item.page_id),
                    start_seconds: remark.start_seconds,
                    end_seconds: remark.end_seconds,
                    summary: remark.summary.clone(),
                    quote: remark.quote.clone(),
                    observation: remark.observation,
                    confidence: remark.confidence,
                    page_id: Some(item.page_id.clone()),
                    candidates: Vec::new(),
                    found_on,
                    frames: item.frames.clone(),
                });
            }
        }
    }

    let mut set = AnnotationSet::new(manifest);
    if !annotations.is_empty() {
        // An empty set is at revision 0, so the merge cannot conflict.
        let _ = merge_candidates(&mut set, annotations, 0);
    }
    report.annotations = Some(set);
    let order = |id: &str| {
        candidates
            .remarks
            .iter()
            .position(|remark| remark.id == id)
            .unwrap_or(usize::MAX)
    };
    report
        .annotated
        .sort_by_key(|placed| order(&placed.remark_id));
    report.unplaced.sort_by(|a, b| {
        order(&a.remark_id)
            .cmp(&order(&b.remark_id))
            .then(a.reason.cmp(&b.reason))
    });
    report.summary.annotated = report.annotated.len();
    report.summary.flagged = report
        .annotated
        .iter()
        .filter(|placed| !placed.flags.is_empty())
        .count();
    report.summary.unplaced = report.unplaced.len();
    report.status = if report.annotated.is_empty() {
        ImportStatus::None
    } else if report.unplaced.is_empty() {
        ImportStatus::Accepted
    } else {
        ImportStatus::Partial
    };
    report
}

#[allow(clippy::too_many_arguments)]
fn annotation(
    remark: &Remark,
    item: &Pending<'_>,
    recording_sha256: &str,
    origin: &AnswerOrigin,
    manifest: &DocumentManifest,
    selectors: Vec<Selector>,
    document_text: &str,
    level: MatchLevel,
) -> Annotation {
    let mut evidence = vec![EvidenceRef {
        kind: MEDIA_TIME_RANGE.into(),
        note: Some(
            "the stretch of the recording the model gave for this remark; the recording is identified by its SHA-256 and is not stored here".into(),
        ),
        media_sha256: Some(recording_sha256.into()),
        start_seconds: Some(remark.start_seconds),
        end_seconds: Some(remark.end_seconds),
        ..EvidenceRef::default()
    }];
    evidence.extend(item.frame_notes.iter().map(|note| EvidenceRef {
        kind: "frame".into(),
        page_id: Some(item.page_id.clone()),
        note: Some(note.clone()),
        ..EvidenceRef::default()
    }));
    evidence.push(EvidenceRef {
        kind: "text".into(),
        page_id: Some(item.page_id.clone()),
        text: Some(document_text.into()),
        note: Some(format!("the quote, found at the {} level", level.name())),
        ..EvidenceRef::default()
    });
    Annotation {
        schema_version: SCHEMA_VERSION.into(),
        id: remark.id.clone(),
        target: Target {
            document_id: manifest.document_id.clone(),
            source_sha256: Some(manifest.source_sha256.clone()),
            rendition_id: Some(manifest.rendition_id.clone()),
            page_id: item.page_id.clone(),
            selectors,
        },
        body: Body {
            kind: "comment".into(),
            label: Some("remark".into()),
            comment: Some(remark.summary.clone()),
            value: Some(json!({
                "observation": remark.observation,
                "quote": remark.quote,
                "modelPages": remark.pages,
                "pageFromFrames": item.frames,
            })),
            taxonomy: None,
        },
        origin: Origin {
            origin_type: OriginType::Ai,
            author: None,
            provider: origin.provider.clone(),
            model: origin.model.clone(),
            run_id: origin.run_id.clone(),
            rerun_of: None,
            prompt_version: origin.prompt_version.clone(),
            confidence: remark.confidence,
            evidence,
        },
        review: Review {
            status: ReviewStatus::NeedsReview,
            requires_review: true,
            history: item
                .flags
                .iter()
                .map(|flag| ReviewEvent {
                    status: ReviewStatus::NeedsReview,
                    by: Some(ACTOR.into()),
                    at: None,
                    note: Some(flag.message.clone()),
                })
                .collect(),
        },
        revision: 1,
        created: None,
        modified: None,
        conflicts_with: Vec::new(),
        reanchored: None,
    }
}

// ------------------------------------------------------------- afterwards

/// Add the annotations of `report` to `sidecar`, a sidecar of the same
/// document, revision and rendition, without overwriting what a person made
/// or decided ([`merge_candidates`]).
///
/// # Errors
///
/// When the sidecar belongs to another document, revision or rendition, or
/// the report was refused: the sidecar is not changed.
pub fn merge_into(
    sidecar: &mut AnnotationSet,
    report: &ImportReport,
) -> Result<MergeReport, String> {
    if sidecar.document_id != report.document.document_id
        || sidecar.source_sha256.as_deref() != Some(report.document.source_sha256.as_str())
        || sidecar.rendition_id.as_deref() != Some(report.document.rendition_id.as_str())
    {
        return Err(
            "the sidecar belongs to another document, revision or rendition; the remarks were not added to it"
                .into(),
        );
    }
    let Some(set) = &report.annotations else {
        return Err("the remarks were refused; nothing was added".into());
    };
    let expected = sidecar.revision;
    merge_candidates(sidecar, set.annotations.clone(), expected).map_err(|error| error.to_string())
}

/// `propose` commands that put the report's annotations into `session`'s
/// review queue; a person approves or rejects each one there.
///
/// # Errors
///
/// When the session is for another document, revision or rendition, or the
/// report was refused.
pub fn review_commands(
    report: &ImportReport,
    session: &DocumentSession,
) -> Result<Vec<Command>, String> {
    let Some(set) = &report.annotations else {
        return Err("the remarks were refused; there is nothing to propose".into());
    };
    propose_commands(set, session, ACTOR, "remarks")
}

/// Every page of `manifest` drawn as a picture, from the page SVGs (in the
/// manifest's page order), as `render_svg` draws them.
///
/// # Errors
///
/// When a page has no SVG or cannot be drawn.
pub fn page_images(
    manifest: &DocumentManifest,
    svgs: &[Option<Vec<u8>>],
) -> Result<Vec<PageImage>, String> {
    manifest
        .pages
        .iter()
        .enumerate()
        .map(|(position, page)| {
            let svg = svgs
                .get(position)
                .and_then(Option::as_ref)
                .ok_or_else(|| format!("no SVG of {} was found to draw", page.page_id))?;
            let drawn = crate::review::render_png(svg, &crate::review::RenderOptions::default())
                .map_err(|error| format!("{} cannot be drawn: {error}", page.page_id))?;
            let image = crate::similarity::decode_reference(&drawn.png)
                .map_err(|error| format!("{}: {error}", page.page_id))?;
            Ok(PageImage {
                page_id: page.page_id.clone(),
                image,
            })
        })
        .collect()
}
