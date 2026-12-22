//! Running the deck: each page through the provider loop, then the files
//! and a report that separates what stayed editable from what became a
//! picture.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;

use super::check::{PageOutcome, Prepared, UsedValue, check_answer, prepare};
use super::model::{Deck, DeckPage, PageKind};
use crate::templates::{DataKind, DataSet, read_data};
use crate::visual_spec::{
    Diagnostic, ExportOptions, OutputFormat, ProviderRequest, Rejected, Severity, SpecProvider,
    TextReport, Verdict, VisualSpec, attempt_loop, export,
};
use crate::{ReverseOptions, svg_to_document};

/// The `format` of every deck report.
pub const REPORT_FORMAT: &str = "document-svg/deck-report";
/// The deck report version this crate writes.
pub const REPORT_VERSION: &str = "1.0";
/// The report's file name in the output folder.
pub const REPORT_FILE: &str = "deck.report.json";

/// What PowerPoint, the PDF and the checks do not do, said in every report.
pub const KNOWN_LIMITS: [&str; 8] = [
    "PowerPoint connectors are not glued to the shapes they join: moving a shape in PowerPoint leaves its connectors where they were; change the page's spec and compose again instead",
    "in PowerPoint, arrowheads are separate triangle shapes, a shape's label is a separate text box grouped with it, and rounded rectangles, ellipses and diamonds are freeform shapes",
    "the PDF holds each page as one 96 dpi picture: its text cannot be selected or searched",
    "the theme is applied as colours on each part, not as a slide master or PowerPoint theme",
    "the number check finds digits, Roman and circled numerals and kanji numerals before a unit; numbers spelled out in words (twelve, 十二) are not found",
    "text is checked with the fonts installed on this machine; another machine with other fonts can draw it wider",
    "the checks measure the layout and where values come from; they do not judge whether a statement is true or the right field was used",
    "relations, connector ends and each page's data are in the page sidecars, not in the PPTX",
];

/// How a deck is run and written.
#[derive(Clone, Debug)]
pub struct DeckOptions {
    /// Attempts per page before the page is given up, at least 1.
    pub max_attempts: u32,
    /// Write `deck.pptx`.
    pub pptx: bool,
    /// Rebuild the PPTX as shapes, text boxes and tables PowerPoint edits
    /// (`reverse --editable`); otherwise each slide is one picture.
    pub editable: bool,
    /// Write `deck.pdf`.
    pub pdf: bool,
}

impl Default for DeckOptions {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            pptx: true,
            editable: true,
            pdf: true,
        }
    }
}

/// A drawing sent back to the provider with a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Drawing {
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}

impl Drawing {
    fn of(png: &[u8]) -> Option<Self> {
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(png))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        Some(Self {
            width,
            height,
            bytes: png.len(),
        })
    }
}

/// One answer of the provider and what the checks said.
#[derive(Clone, Debug, Serialize)]
pub struct Attempt {
    pub attempt: u32,
    pub accepted: bool,
    /// The errors that sent it back, or the warnings it was accepted with.
    pub findings: Vec<Diagnostic>,
    /// The PNG sent back with the findings, when the page could be drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawing: Option<Drawing>,
}

/// One page of the deck.
#[derive(Clone, Debug, Serialize)]
pub struct PageReport {
    pub id: String,
    pub kind: PageKind,
    pub number: usize,
    pub title: String,
    pub accepted: bool,
    pub attempts: Vec<Attempt>,
    /// Files written for the page, by kind, relative to the output folder:
    /// `svg`, `png`, `sidecar`, `spec` (as drawn) and `model` (as the
    /// model wrote it, with its bindings).
    pub files: BTreeMap<&'static str, String>,
    /// Every value the page shows and where it came from.
    pub values: Vec<UsedValue>,
    /// The drawn text, checked with the installed fonts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<TextReport>,
}

/// A file written for the whole deck.
#[derive(Clone, Debug, Serialize)]
pub struct DeckOutput {
    pub format: OutputFormat,
    /// Relative to the output folder.
    pub path: String,
    pub bytes: u64,
    pub pages: usize,
    /// `vector` or `raster`.
    pub fidelity: &'static str,
}

/// What a person can select and edit in the PPTX.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct EditableParts {
    pub text_boxes: usize,
    pub shapes: usize,
    pub connectors: usize,
    /// Native tables, rebuilt from cells that tile a grid.
    pub tables: usize,
    pub cells: usize,
    pub images: usize,
    pub groups: usize,
}

/// What became a picture in the PPTX, nothing in it editable.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PictureParts {
    /// Single elements kept as pictures inside editable slides.
    pub elements: usize,
    /// Whole slides kept as one picture.
    pub slides: usize,
    pub backgrounds: usize,
    /// The slides, numbered from 1, on which something is a picture.
    pub slides_with_pictures: Vec<usize>,
    /// Why, with how many each time.
    pub reasons: BTreeMap<String, usize>,
}

/// Everything a deck run did. Paths are relative to the output folder and
/// no time is recorded, so the same deck, data and answers give the same
/// report.
#[derive(Clone, Debug, Serialize)]
pub struct DeckReport {
    pub format: &'static str,
    pub version: &'static str,
    pub converter: &'static str,
    pub converter_version: &'static str,
    pub deck: String,
    pub title: String,
    /// Every page passed its checks and the deck files were written.
    pub complete: bool,
    pub canvas: [f64; 2],
    pub units: &'static str,
    pub margin: f64,
    pub align_tolerance: f64,
    /// Findings about the deck and data that did not stop it.
    pub warnings: Vec<Diagnostic>,
    pub pages: Vec<PageReport>,
    pub outputs: Vec<DeckOutput>,
    /// For the PPTX: what stayed editable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editable: Option<EditableParts>,
    /// For the PPTX: what became a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<PictureParts>,
    /// Approximations the PPTX rebuild made, with how many each time.
    pub approximations: BTreeMap<String, usize>,
    pub known_limits: Vec<String>,
}

/// What [`check_page`] found about one answer.
#[derive(Clone, Debug, Serialize)]
pub struct PageCheck {
    pub page: String,
    pub attempt: u32,
    pub accepted: bool,
    pub findings: Vec<Diagnostic>,
    /// The page drawn as a PNG, when it could be drawn.
    #[serde(skip)]
    pub rendered_png: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawing: Option<Drawing>,
    /// The spec with the data filled in, when the page passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<VisualSpec>,
    /// What to send the model next, when the page was refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_request: Option<ProviderRequest>,
}

impl PageCheck {
    /// A verdict as the caller sees it; `first` is the request the retry of
    /// a refused answer starts from.
    pub(super) fn of(
        page: &str,
        attempt: u32,
        output: &str,
        verdict: Verdict<PageOutcome>,
        first: impl FnOnce() -> ProviderRequest,
    ) -> Self {
        match verdict {
            Verdict::Accept { value, diagnostics } => {
                let rendered_png = crate::review::render_png(
                    value.composition.svg.as_bytes(),
                    &crate::review::RenderOptions::default(),
                )
                .ok()
                .map(|drawn| drawn.png);
                Self {
                    page: page.to_owned(),
                    attempt,
                    accepted: true,
                    findings: diagnostics,
                    drawing: rendered_png.as_deref().and_then(Drawing::of),
                    rendered_png,
                    spec: Some(value.spec),
                    next_request: None,
                }
            }
            Verdict::Refuse {
                diagnostics,
                rendered_png,
            } => {
                let mut next = first();
                next.attempt = attempt + 1;
                next.previous_output = Some(output.to_owned());
                next.diagnostics.clone_from(&diagnostics);
                next.rendered_png.clone_from(&rendered_png);
                Self {
                    page: page.to_owned(),
                    attempt,
                    accepted: false,
                    findings: diagnostics,
                    drawing: rendered_png.as_deref().and_then(Drawing::of),
                    rendered_png,
                    spec: None,
                    next_request: Some(next),
                }
            }
        }
    }
}

impl PageReport {
    /// A page nothing passed for yet.
    pub(super) fn new(page: &DeckPage, index: usize) -> Self {
        Self {
            id: page.id.clone(),
            kind: page.kind,
            number: index + 1,
            title: page.title.clone(),
            accepted: false,
            attempts: Vec::new(),
            files: BTreeMap::new(),
            values: Vec::new(),
            text: None,
        }
    }

    pub(super) fn accept(&mut self, files: BTreeMap<&'static str, String>, outcome: &PageOutcome) {
        self.files = files;
        self.accepted = true;
        self.values.clone_from(&outcome.values);
        self.text = Some(outcome.text.clone());
    }
}

/// The name of a page's files without their extensions.
pub(super) fn page_stem(index: usize, page: &DeckPage) -> String {
    format!("{:02}-{}", index + 1, page.id)
}

pub(super) fn record_attempt<T>(attempts: &mut Vec<Attempt>, attempt: u32, verdict: &Verdict<T>) {
    attempts.push(match verdict {
        Verdict::Accept { diagnostics, .. } => Attempt {
            attempt,
            accepted: true,
            findings: diagnostics.clone(),
            drawing: None,
        },
        Verdict::Refuse {
            diagnostics,
            rendered_png,
        } => Attempt {
            attempt,
            accepted: false,
            findings: diagnostics.clone(),
            drawing: rendered_png.as_deref().and_then(Drawing::of),
        },
    });
}

pub(super) fn failure(code: &'static str, message: String) -> Rejected {
    Rejected {
        diagnostics: vec![Diagnostic {
            severity: Severity::Error,
            code,
            path: String::new(),
            element: None,
            message,
            hint: None,
        }],
    }
}

pub(super) fn page_index(prepared: &Prepared, page: &str) -> Result<usize, Rejected> {
    prepared
        .deck
        .pages
        .iter()
        .position(|candidate| candidate.id == page)
        .ok_or_else(|| {
            failure(
                "undefined-id",
                format!(
                    "the deck has no page {page:?}; it has {}",
                    prepared
                        .deck
                        .pages
                        .iter()
                        .map(|page| page.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })
}

fn first_request(prepared: &Prepared, index: usize) -> ProviderRequest {
    ProviderRequest {
        instruction: prepared.page(index).notes.clone().unwrap_or_default(),
        attempt: 1,
        previous_output: None,
        diagnostics: Vec::new(),
        context: Some(prepared.context(index)),
        rendered_png: None,
    }
}

/// The first request for page `page`: the page's notes as the
/// instruction, and in `context` the page, canvas, theme, fields with their
/// values as drawn, the rules the checks apply, a starter page and the
/// page's examples. An app sends it to its model.
pub fn page_request(
    deck: &Deck,
    base: &Path,
    data: &DataSet,
    page: &str,
) -> Result<ProviderRequest, Rejected> {
    let prepared = prepare(deck, base, data)?;
    let index = page_index(&prepared, page)?;
    Ok(first_request(&prepared, index))
}

/// Checks the model's answer `output` for page `page`, the `attempt`th, as
/// the deck loop would, and draws it. A refused answer comes back with the
/// request to send next: the findings, each with what to do, and the
/// drawing.
pub fn check_page(
    deck: &Deck,
    base: &Path,
    data: &DataSet,
    page: &str,
    output: &str,
    attempt: u32,
) -> Result<PageCheck, Rejected> {
    let prepared = prepare(deck, base, data)?;
    let index = page_index(&prepared, page)?;
    let verdict = check_answer(&prepared, index, output);
    Ok(PageCheck::of(page, attempt.max(1), output, verdict, || {
        first_request(&prepared, index)
    }))
}

/// Writes `bytes` to `path` through a temporary file in the same folder.
pub(super) fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.flush()?;
    temporary.persist(path).map_err(|problem| problem.error)?;
    Ok(())
}

pub(super) fn io(problem: impl std::fmt::Display) -> Rejected {
    failure("io", problem.to_string())
}

pub(super) fn write_page(
    output: &Path,
    stem: &str,
    outcome: &PageOutcome,
) -> Result<BTreeMap<&'static str, String>, Rejected> {
    let pages = output.join("pages");
    export(
        &outcome.composition,
        &pages,
        &ExportOptions {
            formats: vec![OutputFormat::Svg, OutputFormat::Png],
            stem: stem.to_owned(),
        },
    )
    .map_err(io)?;
    let spec = outcome.spec.to_json().map_err(io)?;
    replace_file(&pages.join(format!("{stem}.spec.json")), spec.as_bytes()).map_err(io)?;
    let model = outcome.model.to_json().map_err(io)?;
    replace_file(&pages.join(format!("{stem}.model.json")), model.as_bytes()).map_err(io)?;
    Ok(BTreeMap::from([
        ("svg", format!("pages/{stem}.svg")),
        ("png", format!("pages/{stem}.png")),
        ("sidecar", format!("pages/{stem}.sidecar.json")),
        ("spec", format!("pages/{stem}.spec.json")),
        ("model", format!("pages/{stem}.model.json")),
    ]))
}

/// Writes every page's SVG into one file per format: the deck PPTX or PDF.
fn write_deck_file(
    output: &Path,
    svgs: &[String],
    format: OutputFormat,
    editable: bool,
) -> Result<(DeckOutput, crate::ReverseReport), Rejected> {
    let work = tempfile::tempdir_in(output).map_err(io)?;
    let folder = work.path().join("pages");
    std::fs::create_dir_all(&folder).map_err(io)?;
    for (index, svg) in svgs.iter().enumerate() {
        std::fs::write(folder.join(format!("page-{:04}.svg", index + 1)), svg).map_err(io)?;
    }
    let name = format!("deck.{}", format.extension());
    let produced = work.path().join(&name);
    let report = svg_to_document(
        &folder,
        &produced,
        &ReverseOptions {
            editable,
            ..ReverseOptions::default()
        },
    )
    .map_err(io)?;
    let target = output.join(&name);
    std::fs::rename(&produced, &target)
        .or_else(|_| std::fs::copy(&produced, &target).map(|_| ()))
        .map_err(io)?;
    let bytes = std::fs::metadata(&target).map_err(io)?.len();
    Ok((
        DeckOutput {
            format,
            path: name,
            bytes,
            pages: svgs.len(),
            fidelity: if format == OutputFormat::Pptx && editable {
                "vector"
            } else {
                "raster"
            },
        },
        report,
    ))
}

/// Runs the deck: asks `provider` for each page's spec, checks every answer
/// and sends the findings and the drawing back until the page passes or
/// `options.max_attempts` is reached, then writes into `output`:
///
/// - `pages/NN-ID.svg`, `.png`, `.sidecar.json`, `.spec.json` (as drawn)
///   and `.model.json` (as the model wrote it) for every page that passed;
/// - `deck.pptx` (editable unless `options.editable` is off) and
///   `deck.pdf`, only when every page passed;
/// - `deck.report.json`, always.
///
/// Files of the same names are replaced. `base` is the folder pictures and
/// examples are read from. Errors in the deck or data stop it before the
/// provider is asked.
pub fn compose_deck(
    deck: &Deck,
    base: &Path,
    data: &DataSet,
    provider: &mut dyn SpecProvider,
    output: &Path,
    options: &DeckOptions,
) -> Result<DeckReport, Rejected> {
    let prepared = prepare(deck, base, data)?;
    std::fs::create_dir_all(output.join("pages")).map_err(io)?;
    let mut pages = Vec::new();
    let mut svgs = Vec::new();
    for (index, page) in deck.pages.iter().enumerate() {
        let mut attempts: Vec<Attempt> = Vec::new();
        let result = attempt_loop(
            provider,
            &page.notes.clone().unwrap_or_default(),
            Some(prepared.context(index)),
            options.max_attempts,
            |answer, attempt| {
                let verdict = check_answer(&prepared, index, answer);
                record_attempt(&mut attempts, attempt, &verdict);
                verdict
            },
        );
        let mut report = PageReport::new(page, index);
        match result {
            Ok(accepted) => {
                report.accept(
                    write_page(output, &page_stem(index, page), &accepted.value)?,
                    &accepted.value,
                );
                svgs.push(accepted.value.composition.svg.clone());
            }
            Err(failure) => {
                // A provider error never reached the check: record it.
                if failure.diagnostics.iter().any(|d| d.code == "provider") {
                    attempts.push(Attempt {
                        attempt: failure.attempts,
                        accepted: false,
                        findings: failure.diagnostics,
                        drawing: None,
                    });
                }
            }
        }
        report.attempts = attempts;
        pages.push(report);
    }
    finish_deck(&prepared, output, options, pages, &svgs)
}

/// Writes the deck files when every page passed, and the report.
pub(super) fn finish_deck(
    prepared: &Prepared,
    output: &Path,
    options: &DeckOptions,
    pages: Vec<PageReport>,
    svgs: &[String],
) -> Result<DeckReport, Rejected> {
    let deck = &prepared.deck;
    let complete = pages.iter().all(|page| page.accepted);
    let mut outputs = Vec::new();
    let mut editable = None;
    let mut pictures = None;
    let mut approximations = BTreeMap::new();
    let mut known_limits: Vec<String> =
        KNOWN_LIMITS.iter().map(|&limit| limit.to_owned()).collect();
    if complete {
        if options.pptx {
            let (written, reverse) =
                write_deck_file(output, svgs, OutputFormat::Pptx, options.editable)?;
            outputs.push(written);
            if let Some(summary) = reverse.editable {
                editable = Some(EditableParts {
                    text_boxes: summary.text_boxes,
                    shapes: summary.shapes,
                    connectors: summary.connectors,
                    tables: summary.tables,
                    cells: summary.cells,
                    images: summary.images,
                    groups: summary.groups,
                });
                pictures = Some(PictureParts {
                    elements: summary.element_pictures,
                    slides: summary.pages_kept_as_pictures,
                    backgrounds: summary.background_pictures,
                    slides_with_pictures: summary.pages_with_pictures.clone(),
                    reasons: summary.picture_reasons.clone(),
                });
                approximations = summary.approximations;
            } else {
                pictures = Some(PictureParts {
                    slides: svgs.len(),
                    slides_with_pictures: (1..=svgs.len()).collect(),
                    reasons: BTreeMap::from([(
                        "the PPTX was written without --editable: each slide is one picture"
                            .to_owned(),
                        svgs.len(),
                    )]),
                    ..PictureParts::default()
                });
                known_limits.insert(
                    0,
                    "the PPTX was written without the editable rebuild: every slide is one picture"
                        .into(),
                );
            }
        }
        if options.pdf {
            let (written, _) = write_deck_file(output, svgs, OutputFormat::Pdf, false)?;
            outputs.push(written);
        }
    }
    let canvas = deck.canvas();
    let report = DeckReport {
        format: REPORT_FORMAT,
        version: REPORT_VERSION,
        converter: "document-svg",
        converter_version: env!("CARGO_PKG_VERSION"),
        deck: deck.id.clone(),
        title: deck.title.clone(),
        complete,
        canvas: [canvas.width, canvas.height],
        units: deck.units.name(),
        margin: deck.margin(),
        align_tolerance: deck.align_tolerance(),
        warnings: prepared.warnings.clone(),
        pages,
        outputs,
        editable,
        pictures,
        approximations,
        known_limits,
    };
    let json = serde_json::to_string_pretty(&report).map_err(io)?;
    replace_file(&output.join(REPORT_FILE), format!("{json}\n").as_bytes()).map_err(io)?;
    Ok(report)
}

/// Reads a deck file and its data (`.json` or `.csv`, one record) and runs
/// [`compose_deck`], with pictures and examples read from the deck's folder.
pub fn compose_deck_files(
    deck_path: &Path,
    data_path: &Path,
    provider: &mut dyn SpecProvider,
    output: &Path,
    options: &DeckOptions,
) -> Result<DeckReport, Rejected> {
    let (deck, data) = read_deck_files(deck_path, data_path)?;
    let base = deck_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    compose_deck(&deck, base, &data, provider, output, options)
}

/// Reads a deck file and its data: a JSON object of field values, a JSON
/// array or `records` list holding one, or a CSV file with one row.
pub fn read_deck_files(deck_path: &Path, data_path: &Path) -> Result<(Deck, DataSet), Rejected> {
    let text = std::fs::read_to_string(deck_path)
        .map_err(|problem| failure("io", format!("{}: {problem}", deck_path.display())))?;
    let deck = Deck::from_json(&text).map_err(|diagnostics| Rejected { diagnostics })?;
    let data_text = std::fs::read_to_string(data_path)
        .map_err(|problem| failure("io", format!("{}: {problem}", data_path.display())))?;
    let kind = DataKind::from_path(data_path).unwrap_or(DataKind::Json);
    let data = read_deck_data(&data_text, kind)?;
    Ok((deck, data))
}

/// Reads a deck's data: for JSON, a single object of field values is taken
/// as the one record.
pub fn read_deck_data(text: &str, kind: DataKind) -> Result<DataSet, Rejected> {
    if kind == DataKind::Json
        && let Ok(serde_json::Value::Object(object)) =
            serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        && !object.contains_key("records")
    {
        return crate::templates::read_json_value(serde_json::Value::Array(vec![
            serde_json::Value::Object(object),
        ]))
        .map_err(|diagnostics| Rejected { diagnostics });
    }
    read_data(text, kind).map_err(|diagnostics| Rejected { diagnostics })
}
