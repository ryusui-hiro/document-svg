//! Pages ready to put in a language model's prompt.
//!
//! [`build`] turns SVG pages into a [`PromptBundle`]: each page shrunk for a
//! model (one decimal place, no metadata, no indentation, ids kept), its text
//! in reading order with positions, and a rough token count, within a token
//! budget. [`render`] writes the bundle as XML-style tags, Markdown or JSON.
//!
//! The text layer is what makes long documents fit: a page of text costs a
//! fraction of its SVG, and the positions still let a model say where on the
//! page something is. The SVG is what lets a model see layout, colour and
//! shape, and imitate them.
//!
//! A page that moves or plays sound as code (see [`crate::layers`]) carries a
//! one-line media summary, and its `<cosine>` and `<band>` audio coefficients
//! are left out of the SVG unless [`PromptOptions::keep_audio`] is set: they
//! are most of such a file and mean nothing to a model reading it.

use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;

use crate::svg::geometry::{Point2D, Transform2D, parse_transform, parse_view_box};
use crate::svg::strike::{StrikeTarget, Stroke, straight_segments, struck_chars, struck_targets};
use crate::xml_escape::quoted as escape;
use crate::{Error, Result, TransformOptions, transform_svg};

/// What each page contributes to the prompt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptMode {
    /// The shrunk SVG only.
    Svg,
    /// The text with positions only: the cheapest, for reading long documents.
    Text,
    /// Both: text first, so a model reads it before the drawing.
    #[default]
    Both,
    /// The text and an outline of the parts that have an id, each with its
    /// box on the page: enough to ask for a change to a named part without
    /// sending the drawing.
    Outline,
}

impl PromptMode {
    pub const NAMES: [&'static str; 4] = ["both", "svg", "text", "outline"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "both" => Some(Self::Both),
            "svg" => Some(Self::Svg),
            "text" => Some(Self::Text),
            "outline" => Some(Self::Outline),
            _ => None,
        }
    }
}

/// How [`render`] writes a bundle.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PromptFormat {
    /// `<document>` and `<page>` tags, the layout model vendors recommend for
    /// long documents.
    #[default]
    Xml,
    /// A heading per page and fenced blocks.
    Markdown,
    /// The bundle as JSON, for code that builds its own prompt.
    Json,
}

impl PromptFormat {
    pub const NAMES: [&'static str; 3] = ["xml", "markdown", "json"];

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "xml" => Some(Self::Xml),
            "markdown" | "md" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Choices for [`build`].
#[derive(Clone, Debug)]
pub struct PromptOptions {
    pub mode: PromptMode,
    /// Decimal places kept in the SVG and the text positions. Default 1.
    pub precision: usize,
    /// Page numbers to include, from 1. `None` means every page.
    pub pages: Option<Vec<usize>>,
    /// Stop adding pages once the rough token count would pass this.
    pub max_tokens: Option<usize>,
    /// Keep `<cosine>` and `<band>` audio elements in the SVG.
    pub keep_audio: bool,
}

impl Default for PromptOptions {
    fn default() -> Self {
        Self {
            mode: PromptMode::Both,
            precision: 1,
            pages: None,
            max_tokens: None,
            keep_audio: false,
        }
    }
}

/// One line of text on a page, in page units: `x` is its left edge (moved for
/// `text-anchor="middle"` or `"end"` by an estimated width), `y` its baseline.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TextLine {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub size: f64,
    /// Where the text is anchored: its start, middle or end, as written.
    #[serde(skip)]
    pub(crate) anchor_x: f64,
}

/// One page of a [`PromptBundle`].
#[derive(Clone, Debug, Serialize)]
pub struct PromptPage {
    pub number: usize,
    /// Explicit PDF display label, never a page selector or a unique ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_label: Option<String>,
    pub width: f64,
    pub height: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub text: Vec<TextLine>,
    /// What the page does beyond a still picture: how long it moves, how much
    /// sound it carries, and whether the sound was left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    /// Captions and subtitles with the seconds they are shown, when the page
    /// times its text.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub timeline: Vec<crate::layers::Caption>,
    /// The parts that have an id, in `--mode outline`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<crate::check::OutlineItem>,
    /// The outline stopped at [`crate::check::MAX_OUTLINE_ITEMS`] parts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outline_truncated: bool,
    /// Rough token count of what this page adds: characters divided by
    /// three. Real tokenizers differ; use it to budget, not to bill.
    pub approx_tokens: usize,
}

/// Pages chosen for a prompt, with what was left out.
#[derive(Clone, Debug, Serialize)]
pub struct PromptBundle {
    pub source: String,
    pub source_format: Option<String>,
    pub page_count: usize,
    pub mode: PromptMode,
    pub pages: Vec<PromptPage>,
    /// Pages asked for but left out because the token budget ran out.
    pub omitted: Vec<usize>,
    /// Conversion warnings: the pages are approximate where these say so.
    pub warnings: Vec<String>,
    pub approx_tokens: usize,
}

/// Rough token count of `text`: one token per three characters, which is
/// close for SVG and English and generous for most other text.
pub fn approx_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(3)
}

/// Most pages a page list names.
const MAX_PAGE_LIST: usize = 100_000;

/// Largest page read once expanded from SVGZ.
pub const MAX_EXPANDED_PAGE: u64 = 256 * 1024 * 1024;

/// `path` is a regular file inside `directory`, not reached through a
/// symbolic link: a page folder cannot point outside itself.
fn inside(directory: &Path, path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_file() {
        return false;
    }
    match (directory.canonicalize(), path.canonicalize()) {
        (Ok(folder), Ok(file)) => file.starts_with(folder),
        _ => false,
    }
}

/// Parse `1,3-5` into page numbers, in the order given, without repeats.
pub fn parse_pages(spec: &str) -> Result<Vec<usize>> {
    let invalid =
        || Error::InvalidInput(format!("pages are numbers or ranges like 1,3-5: {spec:?}"));
    let mut pages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for part in spec
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (start, end) = match part.split_once('-') {
            Some((start, end)) => (start.trim(), end.trim()),
            None => (part, part),
        };
        let start: usize = start.parse().map_err(|_| invalid())?;
        let end: usize = end.parse().map_err(|_| invalid())?;
        if start == 0 || end < start || end - start > MAX_PAGE_LIST {
            return Err(invalid());
        }
        for page in start..=end {
            if seen.insert(page) {
                pages.push(page);
            }
        }
        if pages.len() > MAX_PAGE_LIST {
            return Err(Error::InvalidInput(format!(
                "at most {MAX_PAGE_LIST} pages can be listed"
            )));
        }
    }
    if pages.is_empty() {
        return Err(invalid());
    }
    Ok(pages)
}

/// The SVG pages of a docsvg output folder, in manifest order. Fall back to
/// sorting SVG/SVGZ files by name only when there is no conversion manifest.
pub fn page_files(directory: &Path) -> Result<Vec<PathBuf>> {
    Ok(listed_pages(directory)?.0)
}

#[derive(Clone, Debug, Default)]
struct PageDetails {
    warnings: Vec<String>,
    label: Option<String>,
}

/// The pages of a folder as [`page_files`] finds them, each with the
/// warnings and label its conversion manifest recorded for it, by position.
fn listed_pages(directory: &Path) -> Result<(Vec<PathBuf>, Vec<PageDetails>)> {
    let manifest = directory.join("conversion.json");
    match std::fs::read_to_string(&manifest) {
        Ok(text) => {
            let invalid =
                |problem: &str| Error::InvalidInput(format!("{}: {problem}", manifest.display()));
            let report: serde_json::Value =
                serde_json::from_str(&text).map_err(|err| invalid(&err.to_string()))?;
            let pages = report["pages"]
                .as_array()
                .filter(|pages| !pages.is_empty())
                .ok_or_else(|| invalid("expected a nonempty pages list"))?;
            if let Some(count) = report.get("page_count")
                && count.as_u64() != Some(pages.len() as u64)
            {
                return Err(invalid("page_count does not match the pages list"));
            }
            let mut seen = std::collections::HashSet::new();
            let mut files = Vec::with_capacity(pages.len());
            let mut details = Vec::with_capacity(pages.len());
            for (index, page) in pages.iter().enumerate() {
                let number = index + 1;
                if let Some(reported) = page.get("number")
                    && reported.as_u64() != Some(number as u64)
                {
                    return Err(invalid(&format!(
                        "expected page {number}, found {reported}"
                    )));
                }
                let name = page["svg"]
                    .as_str()
                    .filter(|name| {
                        !name.contains(['/', '\\'])
                            && Path::new(name).extension().is_some_and(|extension| {
                                extension.eq_ignore_ascii_case("svg")
                                    || extension.eq_ignore_ascii_case("svgz")
                            })
                    })
                    .ok_or_else(|| invalid(&format!("page {number} has no valid SVG filename")))?;
                if !seen.insert(name) {
                    return Err(invalid(&format!("page {number} repeats SVG file {name:?}")));
                }
                let path = directory.join(name);
                if !inside(directory, &path) {
                    return Err(invalid(&format!(
                        "page {number} SVG file {name:?} is missing or not a regular file in the folder"
                    )));
                }
                files.push(path);
                details.push(PageDetails {
                    warnings: strings(&page["warnings"]),
                    label: page["source_report"]["page_label"]
                        .as_str()
                        .filter(|label| {
                            report["source_format"] == "pdf" && crate::pdf::labels::valid(label)
                        })
                        .map(str::to_owned),
                });
            }
            return Ok((files, details));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(Error::InvalidInput(format!(
                "could not read {}: {err}",
                manifest.display()
            )));
        }
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)?
        .filter_map(|item| item.ok().map(|item| item.path()))
        .filter(|path| {
            inside(directory, path)
                && path.extension().is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("svg") || extension.eq_ignore_ascii_case("svgz")
                })
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} has no SVG pages",
            directory.display()
        )));
    }
    let details = vec![PageDetails::default(); files.len()];
    Ok((files, details))
}

/// The strings of a JSON list; anything else in it is skipped.
fn strings(list: &serde_json::Value) -> Vec<String> {
    list.as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The pages of an input, read for a prompt.
#[derive(Clone, Debug)]
pub struct LoadedPages {
    pub source: String,
    pub source_format: Option<String>,
    pub pages: Vec<Vec<u8>>,
    pub warnings: Vec<String>,
}

/// An input prepared for a particular prompt. Keeping its options with
/// the page data prevents unselected slots being used in another prompt.
pub struct PreparedPrompt<'a> {
    loaded: LoadedPages,
    /// The warnings and label recorded for each page, by original position; empty for
    /// pages outside the selection.
    page_details: Vec<PageDetails>,
    options: &'a PromptOptions,
}

impl<'a> PreparedPrompt<'a> {
    /// Read all pages for I/O and aggregate byte-limit checks. Retain only
    /// the requested SVG bytes, with indices in the original page order.
    pub fn load(
        input: &Path,
        convert: &crate::ConvertOptions,
        options: &'a PromptOptions,
    ) -> Result<Self> {
        let (loaded, page_details) = read_pages(input, convert, options.pages.as_deref())?;
        Ok(Self {
            loaded,
            page_details,
            options,
        })
    }

    /// Build using the same selection, order and budget as at load time.
    pub fn build(self) -> Result<PromptBundle> {
        let loaded = self.loaded;
        assemble(
            &loaded.source,
            loaded.source_format,
            &loaded.pages,
            loaded.warnings,
            &self.page_details,
            self.options,
        )
    }
}

/// Read the pages of `input`: one `.svg` or `.svgz` file, a folder of pages
/// (a docsvg output folder or library entry), or any document docsvg
/// converts, which is converted into a temporary folder first.
pub fn load_pages(input: &Path, convert: &crate::ConvertOptions) -> Result<LoadedPages> {
    Ok(read_pages(input, convert, None)?.0)
}

// Non-retained slots stay empty so the original page numbers and total
// survive. Only PreparedPrompt can use such a result, with the same selection.
// The second list holds each retained page's warnings and label, by position.
fn read_pages(
    input: &Path,
    convert: &crate::ConvertOptions,
    selection: Option<&[usize]>,
) -> Result<(LoadedPages, Vec<PageDetails>)> {
    let keep = selection.map(|numbers| {
        numbers
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
    });
    let source = input
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| input.display().to_string());
    let retained = |number: usize| keep.as_ref().is_none_or(|set| set.contains(&number));
    let read_report = |directory: &Path| -> (Option<String>, Vec<String>) {
        std::fs::read_to_string(directory.join("conversion.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .map(|report| {
                (
                    report["source_format"].as_str().map(str::to_string),
                    strings(&report["warnings"]),
                )
            })
            .unwrap_or_default()
    };
    // Drop the details of pages outside the selection, as their bytes are.
    let select = |details: Vec<PageDetails>| -> Vec<PageDetails> {
        details
            .into_iter()
            .enumerate()
            .map(|(index, list)| {
                if retained(index + 1) {
                    list
                } else {
                    PageDetails::default()
                }
            })
            .collect()
    };
    let read_all = |files: Vec<PathBuf>| -> Result<Vec<Vec<u8>>> {
        let mut total = 0u64;
        files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                use std::io::Read as _;
                let left = convert.max_input_bytes - total;
                let mut page = std::fs::File::open(&file)?.take(left.saturating_add(1));
                let mut bytes = Vec::new();
                let size = if retained(index + 1) {
                    page.read_to_end(&mut bytes)? as u64
                } else {
                    // Still surface read failures and charge every byte, even
                    // on pages outside the request. Never inflate skipped SVGZ.
                    std::io::copy(&mut page, &mut std::io::sink())?
                };
                if size > left {
                    return Err(Error::LimitExceeded(format!(
                        "the pages are more than {} bytes",
                        convert.max_input_bytes
                    )));
                }
                total += size;
                Ok(bytes)
            })
            .collect()
    };
    if input.is_dir() {
        let (source_format, warnings) = read_report(input);
        // A library entry is named by its title, not its id.
        let source = std::fs::read_to_string(input.join("entry.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|entry| entry["title"].as_str().map(str::to_string))
            .unwrap_or(source);
        let (files, page_details) = listed_pages(input)?;
        return Ok((
            LoadedPages {
                source,
                source_format,
                pages: read_all(files)?,
                warnings,
            },
            select(page_details),
        ));
    }
    let is_svg = input.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("svg") || extension.eq_ignore_ascii_case("svgz")
    });
    if is_svg {
        return Ok((
            LoadedPages {
                source,
                source_format: Some("svg".into()),
                pages: read_all(vec![input.to_path_buf()])?,
                warnings: Vec::new(),
            },
            vec![PageDetails::default()],
        ));
    }
    let staging = tempfile::tempdir()?;
    let output = staging.path().join("pages");
    let report = crate::convert_path(input, &output, convert)?;
    let (files, page_details) = listed_pages(&output)?;
    let pages = read_all(files)?;
    Ok((
        LoadedPages {
            source,
            source_format: serde_json::to_value(report.source_format)?
                .as_str()
                .map(str::to_string),
            pages,
            warnings: report.warnings,
        },
        select(page_details),
    ))
}

/// Build a bundle from pages given as SVG bytes (plain or gzip-compressed),
/// numbered from 1 in the order given.
pub fn build(
    source: &str,
    source_format: Option<String>,
    pages: &[Vec<u8>],
    warnings: Vec<String>,
    options: &PromptOptions,
) -> Result<PromptBundle> {
    assemble(source, source_format, pages, warnings, &[], options)
}

/// [`build`], adding each selected page's own warnings, by original
/// position in `page_details`, as `Page N: …` after the document's.
fn assemble(
    source: &str,
    source_format: Option<String>,
    pages: &[Vec<u8>],
    warnings: Vec<String>,
    page_details: &[PageDetails],
    options: &PromptOptions,
) -> Result<PromptBundle> {
    let precision = options.precision.min(6);
    let wanted: Vec<usize> = match &options.pages {
        Some(list) => {
            if let Some(missing) = list.iter().find(|page| **page == 0 || **page > pages.len()) {
                return Err(Error::InvalidInput(format!(
                    "there is no page {missing}; the document has {} page(s)",
                    pages.len()
                )));
            }
            list.clone()
        }
        None => (1..=pages.len()).collect(),
    };
    let mut bundle = PromptBundle {
        source: source.to_string(),
        source_format,
        page_count: pages.len(),
        mode: options.mode,
        pages: Vec::new(),
        omitted: Vec::new(),
        warnings,
        approx_tokens: 0,
    };
    // Pages whose warnings are already in the bundle: a page asked for twice
    // does not repeat them.
    let mut warned = std::collections::HashSet::new();
    for number in wanted {
        if !bundle.omitted.is_empty() {
            bundle.omitted.push(number);
            continue;
        }
        let bytes = &pages[number - 1];
        let bytes = if crate::svgz::is_compressed(bytes) {
            crate::svgz::decompress(bytes, MAX_EXPANDED_PAGE)?
        } else {
            bytes.clone()
        };
        let text = String::from_utf8_lossy(&bytes);
        let (width, height) = page_size(&text);
        let lines = if options.mode == PromptMode::Svg {
            Vec::new()
        } else {
            text_lines(&text, precision)?
        };
        let (layers, _) = crate::layers::inspect(&text);
        let mut media = layers.is_media().then(|| layers.summary());
        if layers.has_audio()
            && let Some(media) = media.as_mut()
            && let Ok(decoded) = crate::codeaudio::decode(
                &text,
                crate::codeaudio::DecodeOptions {
                    background: false,
                    limit_peaks: false,
                },
            )
        {
            // When the sound is heard, so a model can line it up with the
            // timeline without reading coefficients.
            let heard = decoded.sounding(-45.0, 0.15);
            media.push_str(&if heard.is_empty() {
                "; decoded, the sound never rises above -45 dBFS".to_string()
            } else {
                format!(
                    "; decoded, sound is heard at {}",
                    heard
                        .iter()
                        .map(|(a, b)| format!("{a:.2}-{b:.2} s"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
        }
        let (outline, outline_truncated) = if options.mode == PromptMode::Outline {
            crate::check::outline(&text)
        } else {
            (Vec::new(), false)
        };
        let svg = if matches!(options.mode, PromptMode::Text | PromptMode::Outline) {
            None
        } else {
            let source = if layers.has_audio() && !options.keep_audio {
                let (stripped, removed) = crate::layers::strip_audio(&text);
                if removed > 0
                    && let Some(media) = media.as_mut()
                {
                    media.push_str(&format!(
                        "; its {removed} audio element(s) are left out of the SVG below"
                    ));
                }
                stripped.into_bytes()
            } else {
                bytes.clone()
            };
            let shrunk = transform_svg(
                &source,
                &TransformOptions {
                    minify: true,
                    precision: Some(precision),
                    remove_metadata: true,
                    ..Default::default()
                },
            )?;
            let shrunk = String::from_utf8_lossy(&shrunk).into_owned();
            // The XML declaration and doctype mean nothing inside a prompt.
            let start = shrunk.find("<svg").unwrap_or(0);
            Some(shrunk[start..].to_string())
        };
        let details = page_details.get(number - 1);
        let mut page = PromptPage {
            number,
            page_label: details.and_then(|d| d.label.clone()),
            width,
            height,
            svg,
            text: lines,
            media,
            timeline: if options.mode == PromptMode::Svg {
                Vec::new()
            } else {
                layers.captions.clone()
            },
            outline,
            outline_truncated,
            approx_tokens: 0,
        };
        let notes: Vec<String> = if warned.contains(&number) {
            Vec::new()
        } else {
            details
                .into_iter()
                .flat_map(|d| &d.warnings)
                .map(|warning| format!("Page {number}: {}", one_line(warning)))
                .collect()
        };
        // What the page adds includes its warnings, as the XML writes them.
        let written: String = notes.iter().map(|note| escape(note) + "\n").collect();
        page.approx_tokens = approx_tokens(&render_page_xml(&page)) + approx_tokens(&written);
        if let Some(budget) = options.max_tokens
            && bundle.approx_tokens + page.approx_tokens > budget
        {
            bundle.omitted.push(number);
            continue;
        }
        warned.insert(number);
        bundle.warnings.extend(notes);
        bundle.approx_tokens += page.approx_tokens;
        bundle.pages.push(page);
    }
    Ok(bundle)
}

/// Write a bundle as `format`.
pub fn render(bundle: &PromptBundle, format: PromptFormat) -> Result<String> {
    Ok(match format {
        PromptFormat::Json => serde_json::to_string_pretty(bundle)? + "\n",
        PromptFormat::Xml => {
            let mut out = format!(
                "<document source=\"{}\"{} pages=\"{}\">\n",
                escape(&bundle.source),
                bundle
                    .source_format
                    .as_ref()
                    .map(|format| format!(" format=\"{}\"", escape(format)))
                    .unwrap_or_default(),
                bundle.page_count
            );
            if !bundle.warnings.is_empty() {
                out.push_str("<warnings>\n");
                for warning in &bundle.warnings {
                    out.push_str(&escape(&one_line(warning)));
                    out.push('\n');
                }
                out.push_str("</warnings>\n");
            }
            for page in &bundle.pages {
                out.push_str(&render_page_xml(page));
            }
            if !bundle.omitted.is_empty() {
                out.push_str(&format!(
                    "<omitted pages=\"{}\" reason=\"token budget\"/>\n",
                    page_list(&bundle.omitted)
                ));
            }
            out.push_str("</document>\n");
            out
        }
        PromptFormat::Markdown => {
            let mut out = format!(
                "# {} ({} page(s){})\n\n",
                bundle.source,
                bundle.page_count,
                bundle
                    .source_format
                    .as_ref()
                    .map(|format| format!(", {format}"))
                    .unwrap_or_default()
            );
            if !bundle.warnings.is_empty() {
                out.push_str("Conversion warnings: the pages are approximate here.\n\n");
                for warning in &bundle.warnings {
                    out.push_str(&format!("- {}\n", one_line(warning)));
                }
                out.push('\n');
            }
            for page in &bundle.pages {
                out.push_str(&format!(
                    "## Page {} ({} x {})\n\n",
                    page.number,
                    number(page.width, 1),
                    number(page.height, 1)
                ));
                if let Some(label) = &page.page_label {
                    // Render untrusted labels as literal text, not Markdown.
                    out.push_str(&format!("PDF page label:\n\n    {label}\n\n"));
                }
                if let Some(media) = &page.media {
                    out.push_str(&format!("Media: {media}\n\n"));
                }
                if !page.timeline.is_empty() {
                    out.push_str("Timeline:\n\n");
                    for caption in &page.timeline {
                        out.push_str(&format!(
                            "- {}-{} s: {}\n",
                            number(caption.start, 2),
                            number(caption.end, 2),
                            caption.text
                        ));
                    }
                    out.push('\n');
                }
                // A fence longer than any run of backticks in the page, so
                // text that contains ``` cannot close it early.
                let fence = fence_for(page);
                if !page.text.is_empty() {
                    out.push_str(&format!("{fence}text\n"));
                    for line in &page.text {
                        out.push_str(&format!(
                            "({}, {}) {}\n",
                            number(line.x, 1),
                            number(line.y, 1),
                            line.text
                        ));
                    }
                    out.push_str(&format!("{fence}\n\n"));
                }
                if !page.outline.is_empty() {
                    out.push_str(&format!("Outline:\n\n{fence}text\n"));
                    for item in &page.outline {
                        out.push_str(&outline_line(item));
                        out.push('\n');
                    }
                    if page.outline_truncated {
                        out.push_str(&format!(
                            "(stopped at {} parts)\n",
                            crate::check::MAX_OUTLINE_ITEMS
                        ));
                    }
                    out.push_str(&format!("{fence}\n\n"));
                }
                if let Some(svg) = &page.svg {
                    out.push_str(&format!("{fence}svg\n"));
                    out.push_str(svg.trim_end());
                    out.push_str(&format!("\n{fence}\n\n"));
                }
            }
            if !bundle.omitted.is_empty() {
                out.push_str(&format!(
                    "Pages {} were left out to stay within the token budget.\n",
                    page_list(&bundle.omitted)
                ));
            }
            out
        }
    })
}

/// `  path#kite-tail [150, 100, 175, 165]`: indented by depth, then the box
/// as left, top, right, bottom, and what a group holds.
fn fence_for(page: &PromptPage) -> String {
    let longest = |text: &str| {
        let mut best = 0;
        let mut run = 0;
        for c in text.chars() {
            if c == '`' {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        best
    };
    let mut most = page
        .text
        .iter()
        .map(|line| longest(&line.text))
        .max()
        .unwrap_or(0);
    most = most.max(page.svg.as_deref().map(longest).unwrap_or(0));
    most = most.max(
        page.outline
            .iter()
            .map(|item| longest(&item.id))
            .max()
            .unwrap_or(0),
    );
    "`".repeat((most + 1).max(3))
}

fn outline_line(item: &crate::check::OutlineItem) -> String {
    let mut line = format!("{}{}#{}", "  ".repeat(item.depth), item.element, item.id);
    if let Some([left, top, right, bottom]) = item.bounds {
        line.push_str(&format!(
            " [{}, {}, {}, {}]",
            number(left, 0),
            number(top, 0),
            number(right, 0),
            number(bottom, 0)
        ));
    }
    let leaf = item.shapes <= 1 && item.texts <= 1 && item.element != "g";
    if !leaf {
        let mut parts = Vec::new();
        if item.shapes > 0 {
            parts.push(format!("{} shape(s)", item.shapes));
        }
        if item.texts > 0 {
            parts.push(format!("{} text(s)", item.texts));
        }
        if !parts.is_empty() {
            line.push_str(&format!(" {}", parts.join(", ")));
        }
    }
    line
}

fn render_page_xml(page: &PromptPage) -> String {
    let mut out = format!(
        "<page number=\"{}\" width=\"{}\" height=\"{}\">\n",
        page.number,
        number(page.width, 1),
        number(page.height, 1)
    );
    if let Some(label) = &page.page_label {
        out.push_str(&format!("<page_label>{}</page_label>\n", escape(label)));
    }
    if let Some(media) = &page.media {
        out.push_str(&format!("<media>{}</media>\n", escape(media)));
    }
    if !page.timeline.is_empty() {
        out.push_str("<timeline>\n");
        for caption in &page.timeline {
            out.push_str(&format!(
                "[{}-{} s] {}\n",
                number(caption.start, 2),
                number(caption.end, 2),
                escape(&caption.text)
            ));
        }
        out.push_str("</timeline>\n");
    }
    if !page.text.is_empty() {
        out.push_str("<text>\n");
        for line in &page.text {
            out.push_str(&format!(
                "({}, {}) {}\n",
                number(line.x, 1),
                number(line.y, 1),
                escape(&line.text)
            ));
        }
        out.push_str("</text>\n");
    }
    if !page.outline.is_empty() {
        out.push_str("<outline>\n");
        for item in &page.outline {
            out.push_str(&escape(&outline_line(item)));
            out.push('\n');
        }
        if page.outline_truncated {
            out.push_str(&format!(
                "(stopped at {} parts)\n",
                crate::check::MAX_OUTLINE_ITEMS
            ));
        }
        out.push_str("</outline>\n");
    }
    if let Some(svg) = &page.svg {
        out.push_str(svg.trim_end());
        out.push('\n');
    }
    out.push_str("</page>\n");
    out
}

/// `1,2,3,5` as `1-3,5`.
fn page_list(pages: &[usize]) -> String {
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    let mut parts = Vec::new();
    let mut index = 0;
    while index < sorted.len() {
        let start = sorted[index];
        let mut end = start;
        while index + 1 < sorted.len() && sorted[index + 1] == end + 1 {
            index += 1;
            end = sorted[index];
        }
        parts.push(if start == end {
            start.to_string()
        } else {
            format!("{start}-{end}")
        });
        index += 1;
    }
    parts.join(",")
}

fn number(value: f64, precision: usize) -> String {
    let mut text = String::new();
    crate::svg::compact::push_number(&mut text, value, precision, true);
    if text.is_empty() { "0".into() } else { text }
}

/// `text` on one line, so a warning stays one XML line or Markdown item.
fn one_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\r', '\n']) {
        text.split(['\r', '\n'])
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .into()
    } else {
        text.into()
    }
}

/// The page size from the root `viewBox`, or its `width` and `height`.
fn page_size(svg: &str) -> (f64, f64) {
    let mut reader = Reader::from_str(svg);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element))
                if element.local_name().as_ref() == b"svg" =>
            {
                let attribute = |name: &[u8]| {
                    element
                        .attributes()
                        .flatten()
                        .find(|attribute| attribute.key.as_ref() == name)
                        .map(|attribute| String::from_utf8_lossy(&attribute.value).into_owned())
                };
                if let Some([_, _, width, height]) =
                    attribute(b"viewBox").as_deref().and_then(parse_view_box)
                {
                    return (width, height);
                }
                let length = |name: &[u8]| {
                    attribute(name)
                        .and_then(|value| {
                            value
                                .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                                .parse()
                                .ok()
                        })
                        .unwrap_or(0.0)
                };
                return (length(b"width"), length(b"height"));
            }
            Ok(Event::Eof) | Err(_) => return (0.0, 0.0),
            _ => {}
        }
    }
}

/// Every line of text on the page, in reading order: top to bottom, then left
/// to right, with columns of running text read one column at a time. A
/// `<tspan>` with its own position starts a new line.
/// Converter-labeled glyph paths contribute their original text when present.
pub fn text_lines(svg: &str, precision: usize) -> Result<Vec<TextLine>> {
    let mut lines = join_fragments(extract_positioned_text(svg, precision, true, true)?);
    let strokes = horizontal_strokes(svg)?;
    strike_through(&mut lines, &strokes);
    Ok(order_columns(lines, &strokes)
        .into_iter()
        .map(|positioned| {
            let mut line = positioned.line;
            line.text = mark_struck(&line.text, &positioned.struck);
            line
        })
        .collect())
}

pub(crate) struct PositionedTextLine {
    pub line: TextLine,
    /// The `<text>` or `<tspan>` that starts the line, numbered in document
    /// order among all elements.
    pub element: usize,
    /// The `<text>` the line is part of, numbered the same way.
    pub text: usize,
    /// Approximate glyph rectangle in the line's local space, transformed to page space.
    pub page_corners: [Point2D; 4],
    /// Where the last glyph ends, in page units along the baseline: from the
    /// glyph positions the SVG gives, plus one estimated glyph advance.
    pub(crate) end_x: f64,
    /// Drawn left to right on a level baseline.
    pub(crate) level: bool,
    /// A piece of PDF text on a level baseline, so it can be joined with
    /// the piece that follows it on the same baseline.
    pub(crate) joinable: bool,
    /// The text began or ended with white space before it was trimmed.
    pub(crate) leading_space: bool,
    pub(crate) trailing_space: bool,
    /// For each character of the line's text, whether it is drawn struck
    /// through (`text-decoration: line-through` on it or an ancestor).
    pub(crate) struck: Vec<bool>,
    /// Where each character of the line's text starts, in page units.
    pub(crate) char_x: Vec<f64>,
    /// The text is a replacement for the one drawn.
    replaced: bool,
}

struct PendingTextLine {
    element: usize,
    text_element: usize,
    origin: Point2D,
    transform: Transform2D,
    size: f64,
    anchor: u8,
    text: String,
    /// The line's start and the glyph positions written on the element that
    /// starts it, in that element's own space.
    local: Point2D,
    x_list: Vec<f64>,
    /// Part of a `<text>` the PDF reader wrote, whose lines may arrive in
    /// pieces. Other formats write whole lines and cells, which stay apart.
    pdf: bool,
    /// Whether each character of `text` is struck through.
    struck: Vec<bool>,
    /// Where the drawn glyphs end, in the element's own space, when the
    /// element is glyph outlines whose extent is known.
    ink_end: Option<f64>,
}

/// Every line of text as it is drawn, for checks of the drawing.
pub(crate) fn positioned_text_lines(
    svg: &str,
    precision: usize,
) -> Result<Vec<PositionedTextLine>> {
    extract_positioned_text(svg, precision, false, false)
}

/// Like [`positioned_text_lines`], with the text a PDF gives in place of the
/// drawn one (`data-actual-text`) where there is any.
pub(crate) fn extracted_text_lines(svg: &str, precision: usize) -> Result<Vec<PositionedTextLine>> {
    extract_positioned_text(svg, precision, false, true)
}

// The PDF converter paints some embedded fonts as glyph paths and records the
// decoded text on those paths. Do not treat general SVG accessibility labels
// as document text or pass outline-derived estimates to geometry checks.
fn outlined_text(
    element: &BytesStart<'_>,
    index: usize,
    transform: Transform2D,
    apply_actual_text: bool,
) -> Option<PendingTextLine> {
    if element.local_name().as_ref() != b"path"
        || attribute(element, b"data-content-kind").as_deref() != Some("text-outline")
        || attribute(element, b"data-semantic-role").as_deref() != Some("text")
    {
        return None;
    }
    // An outline whose text an earlier one stands for has no label, but says
    // how far that text goes.
    let label = attribute(element, b"aria-label");
    let more = label.is_none()
        && apply_actual_text
        && attribute(element, b"data-actual-text").is_some_and(|text| text.is_empty());
    let text = match label {
        Some(raw) => quick_xml::escape::unescape(&raw).ok()?.into_owned(),
        None if more => "\u{fffc}".to_owned(),
        None => return None,
    };
    // The PDF reader writes one outline per text-showing operator, so a line
    // set with kerning arrives in pieces as text elements do. The outlines'
    // own extent says where the last glyph ends, where an estimate from
    // Helvetica's widths would not for a font that is not Helvetica.
    // Outline data that cannot be the label's glyphs, far narrower or wider
    // than any font sets that text, says nothing about where it ends.
    let estimate = text_advance(text.chars(), 1.0);
    let ink_end = attribute(element, b"d")
        .and_then(|d| outline_right(&d))
        .filter(|&end| more || (end >= estimate * 0.3 - 0.2 && end <= estimate * 2.5 + 0.5));
    if more && ink_end.is_none() {
        return None;
    }
    Some(PendingTextLine {
        element: index,
        text_element: index,
        origin: transform.apply(Point2D::new(0.0, 0.0)),
        // Font outlines use a one-em glyph space with positive Y up.
        transform: transform.multiply(&Transform2D {
            d: -1.0,
            ..Transform2D::identity()
        }),
        size: 1.0,
        anchor: 0,
        text,
        local: Point2D::new(0.0, 0.0),
        x_list: Vec::new(),
        pdf: ink_end.is_some(),
        struck: Vec::new(),
        ink_end,
    })
}

/// The rightmost x of glyph outline path data, in its own one-em space:
/// where the last glyph's ink ends. `None` when the data draws nothing.
fn outline_right(d: &str) -> Option<f64> {
    use svgtypes::{SimplePathSegment, SimplifyingPathParser};
    let mut right = f64::NEG_INFINITY;
    for segment in SimplifyingPathParser::from(d) {
        let Ok(segment) = segment else { break };
        let x = match segment {
            SimplePathSegment::MoveTo { x, .. } | SimplePathSegment::LineTo { x, .. } => x,
            // An outline's extremes are on-curve points or close to their
            // control points, near enough to place the next piece.
            SimplePathSegment::Quadratic { x1, x, .. } => x1.max(x),
            SimplePathSegment::CurveTo { x1, x2, x, .. } => x1.max(x2).max(x),
            SimplePathSegment::ClosePath => continue,
        };
        right = right.max(x);
    }
    right.is_finite().then_some(right)
}

fn extract_positioned_text(
    svg: &str,
    precision: usize,
    include_outlines: bool,
    apply_actual_text: bool,
) -> Result<Vec<PositionedTextLine>> {
    let mut reader = Reader::from_str(svg);
    reader.config_mut().trim_text(false);
    // The transform in force for each open element.
    let mut stack: Vec<(Vec<u8>, Transform2D)> = Vec::new();
    let mut lines: Vec<PositionedTextLine> = Vec::new();
    let mut current: Option<PendingTextLine> = None;
    let mut in_text = 0usize;
    let mut skip = 0usize;
    let mut font_sizes: Vec<f64> = Vec::new();
    let mut anchors: Vec<u8> = Vec::new();
    // Whether each open element is struck through, itself or by an ancestor.
    let mut strikes: Vec<bool> = Vec::new();
    // Elements read so far, empty ones included.
    let mut count = 0usize;
    // The number of the <text> being read.
    let mut text_element = 0usize;
    // Whether that <text> came from the PDF reader.
    let mut pdf_text = false;

    // The replacement for the text of the <text> being read; empty once a
    // line has taken it.
    let mut actual_text: Option<String> = None;
    let replacement = |element: &BytesStart<'_>| {
        let raw = attribute(element, b"data-actual-text").filter(|_| apply_actual_text)?;
        Some(
            quick_xml::escape::unescape(&raw)
                .map(|value| value.into_owned())
                .unwrap_or(raw),
        )
    };

    let finish = |current: &mut Option<PendingTextLine>,
                  lines: &mut Vec<PositionedTextLine>,
                  actual_text: &mut Option<String>| {
        let Some(PendingTextLine {
            element,
            text_element,
            origin,
            transform,
            size,
            anchor,
            text,
            local,
            x_list,
            pdf,
            struck,
            ink_end,
        }) = current.take()
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let actual = actual_text.as_mut().map(std::mem::take);
        let replaced = actual.is_some();
        // The end of the last glyph: the last position written, plus the
        // advance of what comes after it.
        let raw: Vec<char> = text.chars().collect();
        // Outlines say where their ink ends: estimated advances are scaled to
        // reach it, so the characters spread over the width actually drawn.
        let estimate = text_advance(raw.iter().copied(), size);
        let stretch = match ink_end {
            Some(end) if x_list.is_empty() && estimate > 0.0 && end > local.x => {
                (end - local.x) / estimate
            }
            _ => 1.0,
        };
        let end_local = match (x_list.len(), ink_end) {
            (0, Some(end)) => end,
            (0, None) => local.x + estimate,
            (count, _) => {
                let last = (count - 1).min(raw.len().saturating_sub(1));
                x_list[last] + text_advance(raw[last..].iter().copied(), size)
            }
        };
        // Where each character starts in the element's space: at the
        // position written for it, or one advance after the one before.
        let mut starts = Vec::with_capacity(raw.len());
        let mut cursor = local.x;
        for (index, &character) in raw.iter().enumerate() {
            if let Some(&x) = x_list.get(index) {
                cursor = x;
            }
            starts.push(transform.apply(Point2D::new(cursor, local.y)).x);
            cursor += text_advance(std::iter::once(character), size) * stretch;
        }
        let end = transform.apply(Point2D::new(end_local, local.y));
        if actual.as_deref() == Some("")
            && let Some(previous) = lines.last_mut()
            && previous.replaced
            && (end.y - previous.line.y).abs() <= previous.line.size * 0.2
        {
            // More of the drawing that the previous line's text stands for.
            previous.end_x = previous.end_x.max(end.x);
            return;
        }
        let (text, struck, starts) = match actual {
            // The replacement is spread over the width of the drawn text.
            Some(actual) => {
                let count = actual.chars().count();
                let start = transform.apply(local).x;
                let step = (end.x - start) / count.max(1) as f64;
                let starts = (0..count)
                    .map(|index| start + step * index as f64)
                    .collect();
                let struck = !struck.is_empty() && struck.iter().all(|&struck| struck);
                (actual, vec![struck; count], starts)
            }
            None => (text, struck, starts),
        };
        let leading_space = text.starts_with(char::is_whitespace);
        let trailing_space = text.ends_with(char::is_whitespace);
        let (text, struck, char_x) = collapse_whitespace(&text, &struck, &starts);
        if text.is_empty() {
            return;
        }
        let width = estimate_width(&text, size);
        let shift = match anchor {
            1 => width / 2.0,
            2 => width,
            _ => 0.0,
        };
        let to_page = Transform2D {
            e: origin.x,
            f: origin.y,
            ..transform
        };
        let page_corners = [
            Point2D::new(-shift, -size * 0.8),
            Point2D::new(width - shift, -size * 0.8),
            Point2D::new(width - shift, size * 0.2),
            Point2D::new(-shift, size * 0.2),
        ]
        .map(|point| to_page.apply(point));
        // Preserve the public extraction and reading order estimates. Page
        // checks use the four affine-transformed corners instead.
        let scale = (transform.a * transform.d - transform.b * transform.c)
            .abs()
            .sqrt();
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let level = transform.a > 0.0
            && transform.b.abs() <= transform.a * 1e-3
            && transform.c.abs() <= transform.a * 1e-3;
        let joinable = pdf && level;
        let end_x = if anchor == 0 {
            end.x
        } else {
            origin.x - shift * scale + width * scale
        };
        lines.push(PositionedTextLine {
            line: TextLine {
                text,
                x: origin.x - shift * scale,
                y: origin.y,
                size: size * scale,
                anchor_x: origin.x,
            },
            element,
            text: text_element,
            page_corners,
            end_x,
            level,
            joinable,
            leading_space,
            trailing_space,
            struck,
            char_x,
            replaced,
        });
    };

    loop {
        let event = reader
            .read_event()
            .map_err(|error| Error::InvalidInput(format!("SVG is not well-formed: {error}")))?;
        match event {
            Event::Start(element) => {
                let index = count;
                count += 1;
                let name = element.local_name().as_ref().to_vec();
                let parent = stack
                    .last()
                    .map_or(Transform2D::identity(), |entry| entry.1);
                let transform = attribute(&element, b"transform")
                    .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
                stack.push((name.clone(), transform));
                if skip > 0
                    || matches!(
                        name.as_slice(),
                        b"defs" | b"metadata" | b"desc" | b"title" | b"style" | b"script"
                    )
                {
                    skip += 1;
                    continue;
                }
                if include_outlines && in_text == 0 {
                    finish(
                        &mut outlined_text(&element, index, transform, apply_actual_text),
                        &mut lines,
                        &mut replacement(&element),
                    );
                }
                let inherited = font_sizes.last().copied().unwrap_or(12.0);
                let size = attribute(&element, b"font-size")
                    .and_then(|value| {
                        value
                            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                            .parse()
                            .ok()
                    })
                    .unwrap_or(inherited);
                font_sizes.push(size);
                let struck = strikes.last().copied().unwrap_or(false)
                    || [
                        b"text-decoration".as_slice(),
                        b"text-decoration-line",
                        b"style",
                    ]
                    .iter()
                    .any(|name| {
                        attribute(&element, name)
                            .is_some_and(|value| value.contains("line-through"))
                    });
                strikes.push(struck);
                let anchor = match attribute(&element, b"text-anchor").as_deref() {
                    Some("middle") => 1,
                    Some("end") => 2,
                    Some(_) => 0,
                    None => anchors.last().copied().unwrap_or(0),
                };
                anchors.push(anchor);
                if name == b"text" || (name == b"tspan" && in_text > 0) {
                    if name == b"text" {
                        in_text += 1;
                        text_element = index;
                        actual_text = replacement(&element);
                        pdf_text = attribute(&element, b"id").is_some_and(|id| {
                            id.starts_with("pdf-text-") || id.starts_with("pdf-type3-text-")
                        });
                    }
                    let x_list = attribute(&element, b"x")
                        .map(|value| numbers(&value))
                        .unwrap_or_default();
                    let x = x_list.first().copied();
                    let y = attribute(&element, b"y").and_then(|value| first_number(&value));
                    if name == b"text" || x.is_some() || y.is_some() {
                        let previous = current.as_ref().map(|line| line.origin);
                        finish(&mut current, &mut lines, &mut actual_text);
                        let local = Point2D::new(x.unwrap_or(0.0), y.unwrap_or(0.0));
                        let point = if name == b"tspan" && (x.is_none() || y.is_none()) {
                            // A tspan that moves along one axis only.
                            let start = transform.apply(local);
                            let previous = previous.unwrap_or(start);
                            Point2D::new(
                                if x.is_some() { start.x } else { previous.x },
                                if y.is_some() { start.y } else { previous.y },
                            )
                        } else {
                            transform.apply(local)
                        };
                        current = Some(PendingTextLine {
                            element: index,
                            text_element,
                            origin: point,
                            transform,
                            size,
                            anchor,
                            text: String::new(),
                            local,
                            x_list,
                            pdf: pdf_text,
                            struck: Vec::new(),
                            ink_end: None,
                        });
                    }
                }
            }
            Event::Empty(element) => {
                let index = count;
                count += 1;
                if include_outlines
                    && in_text == 0
                    && skip == 0
                    && element.local_name().as_ref() == b"path"
                {
                    let parent = stack
                        .last()
                        .map_or(Transform2D::identity(), |entry| entry.1);
                    let transform = attribute(&element, b"transform")
                        .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
                    finish(
                        &mut outlined_text(&element, index, transform, apply_actual_text),
                        &mut lines,
                        &mut replacement(&element),
                    );
                }
            }
            Event::Text(text) if skip == 0 && in_text > 0 => {
                if let Some(line) = current.as_mut() {
                    // The size of the first characters is the line's size,
                    // even when a tspan without a position sets it.
                    let raw_text = String::from_utf8_lossy(&text);
                    if line.text.trim().is_empty()
                        && !raw_text.trim().is_empty()
                        && let Some(size) = font_sizes.last()
                    {
                        line.size = *size;
                    }
                    let raw = String::from_utf8_lossy(&text).into_owned();
                    let decoded = quick_xml::escape::unescape(&raw)
                        .map(|value| value.into_owned())
                        .unwrap_or(raw);
                    let struck = strikes.last().copied().unwrap_or(false);
                    line.struck
                        .extend(std::iter::repeat_n(struck, decoded.chars().count()));
                    line.text.push_str(&decoded);
                }
            }
            Event::CData(text) if skip == 0 && in_text > 0 => {
                if let Some(line) = current.as_mut() {
                    let text = String::from_utf8_lossy(&text);
                    let struck = strikes.last().copied().unwrap_or(false);
                    line.struck
                        .extend(std::iter::repeat_n(struck, text.chars().count()));
                    line.text.push_str(&text);
                }
            }
            Event::GeneralRef(reference) if skip == 0 && in_text > 0 => {
                if let Some(line) = current.as_mut() {
                    let name = String::from_utf8_lossy(&reference).into_owned();
                    let resolved = quick_xml::escape::unescape(&format!("&{name};"))
                        .map(|value| value.into_owned())
                        .unwrap_or_default();
                    let struck = strikes.last().copied().unwrap_or(false);
                    line.struck
                        .extend(std::iter::repeat_n(struck, resolved.chars().count()));
                    line.text.push_str(&resolved);
                }
            }
            Event::End(element) => {
                let name = element.local_name().as_ref().to_vec();
                stack.pop();
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                font_sizes.pop();
                strikes.pop();
                anchors.pop();
                if name == b"text" && in_text > 0 {
                    in_text -= 1;
                    finish(&mut current, &mut lines, &mut actual_text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    finish(&mut current, &mut lines, &mut actual_text);

    let round = |value: f64| {
        let factor = 10f64.powi(precision.min(6) as i32);
        (value * factor).round() / factor
    };
    for PositionedTextLine { line, .. } in &mut lines {
        line.x = round(line.x);
        line.anchor_x = round(line.anchor_x);
        line.y = round(line.y);
        line.size = round(line.size);
    }
    // Reading order: lines whose baselines are within half a line of each
    // other are one row, read left to right.
    lines.sort_by(|a, b| {
        a.line
            .y
            .total_cmp(&b.line.y)
            .then(a.line.x.total_cmp(&b.line.x))
    });
    let mut ordered: Vec<PositionedTextLine> = Vec::with_capacity(lines.len());
    let mut row: Vec<PositionedTextLine> = Vec::new();
    for line in lines {
        if let Some(first) = row.first()
            && (line.line.y - first.line.y).abs() > first.line.size.max(line.line.size) * 0.5
        {
            row.sort_by(|a, b| a.line.x.total_cmp(&b.line.x));
            ordered.append(&mut row);
        }
        row.push(line);
    }
    row.sort_by(|a, b| a.line.x.total_cmp(&b.line.x));
    ordered.append(&mut row);
    Ok(ordered)
}

/// Rough advance width of `text` at `size`: half an em for Latin letters and
/// digits, a full em for CJK and other wide characters. Good enough to find
/// text that runs off a page or out of its box, not to lay text out.
pub(crate) fn estimate_width(text: &str, size: f64) -> f64 {
    crate::svg::estimate_text_width(text, size)
}

pub(crate) fn attribute(element: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.local_name().as_ref() == name)
        .map(|attribute| String::from_utf8_lossy(&attribute.value).into_owned())
}

fn first_number(value: &str) -> Option<f64> {
    value
        .split([' ', ','])
        .find(|part| !part.is_empty())
        .and_then(|part| part.parse().ok())
}

/// Every number in an SVG length list such as `x="0 6.7 12.8"`.
fn numbers(value: &str) -> Vec<f64> {
    value
        .split([' ', ',', '\t', '\n', '\r'])
        .filter(|part| !part.is_empty())
        .map_while(|part| part.parse().ok())
        .collect()
}

/// Advance of `text` at `size`, with Helvetica's widths for ASCII: close to
/// most proportional fonts, and far closer than one width for every letter
/// when the question is whether the gap after a word is a space.
fn text_advance(text: impl Iterator<Item = char>, size: f64) -> f64 {
    // Advances of U+0020 to U+007E in thousandths of an em.
    const ASCII: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    text.map(|character| match character {
        ' '..='~' => f64::from(ASCII[character as usize - 0x20]) / 1000.0,
        _ if wide(character) => 1.0,
        _ if character.is_whitespace() => 0.278,
        _ => 0.556,
    })
    .sum::<f64>()
        * size
}

/// CJK and other characters set one em wide, which are not separated by
/// spaces when they are joined.
fn wide(character: char) -> bool {
    matches!(character as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

/// Pieces of one line drawn as separate elements, joined back into the line.
///
/// PDF producers break a line wherever they position a glyph: at a kerning
/// pair, at a stretched word space, or at every character. Read as they are,
/// "fell" arrives as `f` and `ell` on two lines and a figure as one digit per
/// line, so a model cannot quote either. Two pieces are joined when they sit
/// on one baseline at much the same size and the second starts where the
/// first ends, give or take most of an em; a gap wider than a space but
/// still inside that distance becomes one space. Wider gaps, such as
/// between table cells, keep the pieces apart.
fn join_fragments(lines: Vec<PositionedTextLine>) -> Vec<PositionedTextLine> {
    let mut joined: Vec<PositionedTextLine> = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(previous) = joined.last_mut()
            && previous.joinable
            && line.joinable
        {
            let size = previous.line.size.max(line.line.size);
            let smaller = previous.line.size.min(line.line.size);
            let gap = line.line.x - previous.end_x;
            if size > 0.0
                && smaller >= size * 0.8
                && (line.line.y - previous.line.y).abs() <= size * 0.2
                && line.line.x >= previous.line.x
                && gap >= -size * 0.3
                && gap <= size * JOIN_GAP
            {
                let before = previous.line.text.chars().next_back();
                let after = line.line.text.chars().next();
                // Next to a CJK character a gap is the spacing a typesetter
                // puts between scripts, not a space anyone typed.
                let cjk = before.is_some_and(wide) || after.is_some_and(wide);
                let typed = previous.trailing_space || line.leading_space;
                let spaced = !cjk && gap > size * SPACE_GAP;
                // Two figures a gap apart are two cells, as in a narrow
                // spreadsheet column, not one figure: joined, "987" and
                // "(1,500.00)" would read as one value.
                if spaced
                    && !typed
                    && ends_figure(&previous.line.text)
                    && starts_figure(&line.line.text)
                {
                    joined.push(line);
                    continue;
                }
                let space = typed || spaced;
                if space {
                    previous.line.text.push(' ');
                    let joined = previous.struck.last().copied().unwrap_or(false)
                        && line.struck.first().copied().unwrap_or(false);
                    previous.struck.push(joined);
                    previous.char_x.push(previous.end_x);
                }
                previous.line.text.push_str(&line.line.text);
                previous.struck.extend(&line.struck);
                previous.char_x.extend(&line.char_x);
                previous.line.size = size;
                previous.end_x = line.end_x;
                previous.trailing_space = line.trailing_space;
                continue;
            }
        }
        joined.push(line);
    }
    joined
}

/// Whether `text` ends with a figure: a digit, or a digit followed by a
/// percent sign or a closing parenthesis.
fn ends_figure(text: &str) -> bool {
    text.trim_end_matches(['%', ')'])
        .chars()
        .next_back()
        .is_some_and(|character| character.is_ascii_digit())
}

/// Whether `text` starts with a figure, signed, bracketed or after a
/// currency sign.
fn starts_figure(text: &str) -> bool {
    text.trim_start_matches([
        '(', '-', '+', '\u{2212}', '$', '\u{20AC}', '\u{00A3}', '\u{00A5}',
    ])
    .chars()
    .next()
    .is_some_and(|character| character.is_ascii_digit())
}

/// Text with runs of white space made one space and the ends trimmed, with
/// the struck-through flag of each character that is kept. A space between
/// two struck characters is struck too, so a struck phrase stays one run.
fn collapse_whitespace(
    text: &str,
    struck: &[bool],
    starts: &[f64],
) -> (String, Vec<bool>, Vec<f64>) {
    let mut collapsed = String::with_capacity(text.len());
    let mut flags = Vec::with_capacity(struck.len());
    let mut positions = Vec::with_capacity(starts.len());
    let mut space: Option<f64> = None;
    for (index, character) in text.chars().enumerate() {
        let flag = struck.get(index).copied().unwrap_or(false);
        let x = starts.get(index).copied().unwrap_or(0.0);
        if character.is_whitespace() {
            if !collapsed.is_empty() && space.is_none() {
                space = Some(x);
            }
            continue;
        }
        if let Some(space_x) = space.take() {
            collapsed.push(' ');
            flags.push(flags.last().copied().unwrap_or(false) && flag);
            positions.push(space_x);
        }
        collapsed.push(character);
        flags.push(flag);
        positions.push(x);
    }
    (collapsed, flags, positions)
}

/// The horizontal lines drawn on the page: stroked straight path segments,
/// filled bars of level and upright sides, `<line>`s and filled `<rect>`s,
/// outside definitions, clips and masks.
/// Only these can strike through PDF text, which draws its strikes apart
/// from the glyphs.
fn horizontal_strokes(svg: &str) -> Result<Vec<Stroke>> {
    let mut reader = Reader::from_str(svg);
    // The transform, stroke width and whether a stroke is painted, for each
    // open element, and whether the element's contents are not drawn.
    let mut stack: Vec<(Transform2D, f64, bool, bool)> = Vec::new();
    let mut hidden = 0usize;
    let mut strokes = Vec::new();
    loop {
        let event = reader
            .read_event()
            .map_err(|error| Error::InvalidInput(format!("SVG is not well-formed: {error}")))?;
        let (element, empty) = match event {
            Event::Start(element) => (element, false),
            Event::Empty(element) => (element, true),
            Event::End(_) => {
                if stack.pop().is_some_and(|entry| entry.3) {
                    hidden -= 1;
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        let (parent, parent_width, parent_painted, _) =
            stack
                .last()
                .copied()
                .unwrap_or((Transform2D::identity(), 1.0, false, false));
        let transform = attribute(&element, b"transform")
            .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
        let width = attribute(&element, b"stroke-width")
            .and_then(|value| first_number(&value))
            .unwrap_or(parent_width);
        let painted =
            attribute(&element, b"stroke").map_or(parent_painted, |value| value != "none");
        let skip = matches!(
            name.as_slice(),
            b"defs" | b"clipPath" | b"mask" | b"pattern" | b"symbol" | b"marker"
        );
        if !empty {
            stack.push((transform, width, painted, skip));
            if skip {
                hidden += 1;
            }
        }
        if hidden > 0 || skip {
            continue;
        }
        let scale = transform.d.abs();
        let level = transform.b.abs() <= transform.a.abs() * 1e-3
            && transform.c.abs() <= transform.d.abs() * 1e-3;
        if !level {
            continue;
        }
        let mut add = |from: Point2D, to: Point2D, thickness: f64| {
            let (from, to) = (transform.apply(from), transform.apply(to));
            if (from.y - to.y).abs() <= 0.01 && (from.x - to.x).abs() > 0.0 {
                strokes.push(Stroke {
                    y: from.y,
                    start: from.x.min(to.x),
                    end: from.x.max(to.x),
                    thickness: thickness * scale,
                });
            }
        };
        match name.as_slice() {
            b"path" if painted => {
                if let Some(d) = attribute(&element, b"d") {
                    for (from, to) in straight_segments(&d) {
                        add(from, to, width);
                    }
                }
            }
            // A filled bar of level and upright sides, as a PDF fills a
            // thin rectangle for a strike: its middle line, as thick as
            // the bar is tall.
            b"path" if attribute(&element, b"fill").is_none_or(|fill| fill != "none") => {
                if let Some(d) = attribute(&element, b"d") {
                    let segments = straight_segments(&d);
                    if !segments.is_empty()
                        && segments
                            .iter()
                            .all(|(from, to)| from.x == to.x || from.y == to.y)
                    {
                        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
                        let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
                        for point in segments.iter().flat_map(|(from, to)| [*from, *to]) {
                            left = left.min(point.x);
                            right = right.max(point.x);
                            top = top.min(point.y);
                            bottom = bottom.max(point.y);
                        }
                        if right > left && bottom > top {
                            let middle = (top + bottom) / 2.0;
                            add(
                                Point2D::new(left, middle),
                                Point2D::new(right, middle),
                                bottom - top,
                            );
                        }
                    }
                }
            }
            b"line" if painted => {
                let number = |name: &[u8]| {
                    attribute(&element, name)
                        .and_then(|value| first_number(&value))
                        .unwrap_or(0.0)
                };
                add(
                    Point2D::new(number(b"x1"), number(b"y1")),
                    Point2D::new(number(b"x2"), number(b"y2")),
                    width,
                );
            }
            b"rect" if attribute(&element, b"fill").is_none_or(|fill| fill != "none") => {
                let number = |name: &[u8]| {
                    attribute(&element, name)
                        .and_then(|value| first_number(&value))
                        .unwrap_or(0.0)
                };
                let (x, y, w, h) = (
                    number(b"x"),
                    number(b"y"),
                    number(b"width"),
                    number(b"height"),
                );
                if w > 0.0 && h > 0.0 {
                    add(
                        Point2D::new(x, y + h / 2.0),
                        Point2D::new(x + w, y + h / 2.0),
                        h,
                    );
                }
            }
            _ => {}
        }
    }
    Ok(strokes)
}

/// Marks the characters of PDF text that a thin horizontal stroke crosses
/// at mid height: between 0.1 and 0.5 em above the baseline, as strikes
/// are drawn, and so not an underline or the rule between two rows. The
/// stroke may run through several pieces on the baseline, such as the cells
/// of a struck row, but neither end may reach more than one em past the
/// text it crosses, so a rule across the page is not a strike.
fn strike_through(lines: &mut [PositionedTextLine], strokes: &[Stroke]) {
    // Only level PDF text can be struck by a separate stroke; the others
    // stand outside every stroke.
    let targets: Vec<StrikeTarget> = lines
        .iter()
        .map(|line| StrikeTarget {
            baseline: line.line.y,
            start: line.line.x,
            end: if line.joinable { line.end_x } else { f64::NAN },
            size: if line.joinable { line.line.size } else { 0.0 },
        })
        .collect();
    for stroke in strokes {
        for index in struck_targets(stroke, &targets) {
            let line = &mut lines[index];
            let characters: Vec<char> = line.line.text.chars().collect();
            struck_chars(
                stroke,
                &characters,
                &line.char_x,
                line.end_x,
                &mut line.struck,
            );
        }
    }
}

/// The line as a model reads it, with each struck-through run between `~~`
/// as Markdown writes it, so a crossed-out figure is not taken as current.
/// White space at the ends of a run stays outside the marks.
fn mark_struck(text: &str, struck: &[bool]) -> String {
    if !struck.contains(&true) {
        return text.to_string();
    }
    let characters: Vec<char> = text.chars().collect();
    let mut marked = String::with_capacity(text.len() + 8);
    let mut index = 0;
    while index < characters.len() {
        let flag = struck.get(index).copied().unwrap_or(false);
        let mut end = index;
        while end < characters.len() && struck.get(end).copied().unwrap_or(false) == flag {
            end += 1;
        }
        let run = &characters[index..end];
        if flag {
            let leading = run.iter().take_while(|c| c.is_whitespace()).count();
            let trailing = run[leading..]
                .iter()
                .rev()
                .take_while(|c| c.is_whitespace())
                .count();
            let inner = &run[leading..run.len() - trailing];
            marked.extend(&run[..leading]);
            if !inner.is_empty() {
                marked.push_str("~~");
                marked.extend(inner);
                marked.push_str("~~");
            }
            marked.extend(&run[run.len() - trailing..]);
        } else {
            marked.extend(run);
        }
        index = end;
    }
    marked
}

/// Columns of running text read one column at a time, and the cells of a
/// ruled table one cell at a time.
///
/// Lines are first read row by row, left to right. On a two-column page
/// that interleaves the columns: the first line of the left column, then the
/// first of the right, and neither reads as a sentence. Where a run of rows
/// shares a clear gap that no line crosses, and the text on each side of it
/// reads as prose (several lines of several words), each column is read top
/// to bottom before the next. Tables, forms and chart labels keep their rows:
/// their cells are short, and a label belongs next to its value.
///
/// A table whose cells wrap their text has the same problem inside each row:
/// read row by row, the second line of one cell comes between the first and
/// second lines of the next, and read column by column a cell loses its row.
/// Where rules drawn across the gaps divide the run into rows, each row is
/// read cell by cell, every line of a cell before the next cell.
fn order_columns(lines: Vec<PositionedTextLine>, rules: &[Stroke]) -> Vec<PositionedTextLine> {
    let mut rows: Vec<Vec<PositionedTextLine>> = Vec::new();
    for line in lines {
        if let Some(row) = rows.last_mut()
            && let Some(first) = row.first()
            && (line.line.y - first.line.y).abs() <= first.line.size.max(line.line.size) * 0.5
        {
            row.push(line);
            continue;
        }
        rows.push(vec![line]);
    }

    let mut ordered = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        let run = column_run(&rows[index..]);
        let bands = run
            .as_ref()
            .and_then(|(count, gutters)| table_rows(&rows[index..index + count], gutters, rules));
        let order = match (run, bands) {
            (Some((count, gutters)), Some(bands)) => Some((count, gutters, bands)),
            (Some((count, gutters)), None) if prose(&rows[index..index + count], &gutters) => {
                Some((count, gutters, Vec::new()))
            }
            _ => None,
        };
        match order {
            Some((count, gutters, bands)) => {
                // One group per table row (or one for the whole run), each
                // holding one list of lines per column.
                let mut groups: Vec<Vec<Vec<PositionedTextLine>>> = (0..=bands.len())
                    .map(|_| (0..=gutters.len()).map(|_| Vec::new()).collect())
                    .collect();
                for row in rows.drain(index..index + count) {
                    for line in row {
                        let group = bands.iter().take_while(|&&rule| rule < line.line.y).count();
                        let column = gutters
                            .iter()
                            .take_while(|gap| line.line.x >= (gap.0 + gap.1) / 2.0)
                            .count();
                        groups[group][column].push(line);
                    }
                }
                ordered.extend(groups.into_iter().flatten().flatten());
            }
            None => {
                ordered.append(&mut rows[index]);
                index += 1;
            }
        }
    }
    ordered
}

/// The rows at the start of `rows` that are set in columns, with the gaps
/// between the columns, or `None` when the first row does not start such a
/// run.
fn column_run(rows: &[Vec<PositionedTextLine>]) -> Option<(usize, Vec<(f64, f64)>)> {
    let mut first: Vec<&PositionedTextLine> = rows.first()?.iter().collect();
    first.sort_by(|a, b| a.line.x.total_cmp(&b.line.x));
    let size = first.iter().map(|line| line.line.size).fold(0.0, f64::max);
    if size <= 0.0 || first.len() < 2 || first.iter().any(|line| !line.level) {
        return None;
    }
    // Gaps inside the first row wide enough to be a gutter.
    let mut gutters: Vec<(f64, f64)> = first
        .windows(2)
        .map(|pair| (pair[0].end_x, pair[1].line.x))
        .filter(|(start, end)| end - start >= size * GUTTER)
        .collect();
    if gutters.is_empty() || gutters.len() > 3 {
        return None;
    }
    let mut count = 1;
    let mut last_y = first[0].line.y;
    for row in &rows[1..] {
        let y = row[0].line.y;
        if y - last_y > size * 4.0 || row.iter().any(|line| !line.level) {
            break;
        }
        // A gutter narrows to what this row leaves free, and goes when a
        // line spans it or it becomes too narrow. A line from the left may
        // reach into it, as the longer lines under a short heading do, and
        // a line to the right may start inside it.
        let kept: Vec<(f64, f64)> = gutters
            .iter()
            .filter_map(|&(start, end)| {
                let (mut start, mut end) = (start, end);
                for line in row {
                    if line.line.x < start && line.end_x <= end {
                        start = start.max(line.end_x);
                    } else if line.line.x >= start && line.end_x > end {
                        end = end.min(line.line.x);
                    } else {
                        return None;
                    }
                }
                (end - start >= size * GUTTER * 0.5).then_some((start, end))
            })
            .collect();
        if kept.is_empty() {
            break;
        }
        gutters = kept;
        count += 1;
        last_y = y;
    }
    (count > 1).then_some((count, gutters))
}

/// Whether each column of the run holds running text: at least three lines,
/// averaging three words and fifteen characters.
fn prose(rows: &[Vec<PositionedTextLine>], gutters: &[(f64, f64)]) -> bool {
    let mut columns: Vec<(usize, usize, usize)> = vec![(0, 0, 0); gutters.len() + 1];
    for line in rows.iter().flatten() {
        let column = gutters
            .iter()
            .take_while(|gap| line.line.x >= (gap.0 + gap.1) / 2.0)
            .count();
        let entry = &mut columns[column];
        entry.0 += 1;
        entry.1 += line.line.text.split_whitespace().count();
        entry.2 += line.line.text.chars().count();
    }
    columns.iter().all(|&(lines, words, characters)| {
        lines >= 3 && words >= lines * 3 && characters >= lines * 15
    })
}

/// Where the rules of a ruled table divide the run into rows: the heights of
/// the horizontal rules that reach across every gap between its columns,
/// between its first and last lines. A rule drawn one cell at a time, as a
/// word processor draws borders, is joined at its height first. `None` when
/// the rules do not divide the run into rows whose cells are each one block
/// of lines, or when no row has cells wrapped to different numbers of lines,
/// so that reading row by row is right.
fn table_rows(
    rows: &[Vec<PositionedTextLine>],
    gutters: &[(f64, f64)],
    rules: &[Stroke],
) -> Option<Vec<f64>> {
    let first = rows.first()?.first()?;
    let top = first.line.y;
    let bottom = rows.last()?.first()?.line.y;
    let size = first.line.size;
    // Rules between the first and last lines, joined where they meet at one
    // height, as (height, start, end).
    let mut spans: Vec<(f64, f64, f64)> = rules
        .iter()
        .filter(|rule| rule.y > top && rule.y < bottom)
        .map(|rule| (rule.y, rule.start, rule.end))
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut joined: Vec<(f64, f64, f64)> = Vec::new();
    for (y, start, end) in spans {
        if let Some(last) = joined.last_mut()
            && (y - last.0).abs() < 1.0
            && start <= last.2 + size
        {
            last.2 = last.2.max(end);
            continue;
        }
        joined.push((y, start, end));
    }
    // A rule reaches across a gap when it covers the gap's middle half, as a
    // cell's border does where the cell ends in the gap; an underline under
    // a cell's text stops where the text stops.
    let mut heights: Vec<f64> = joined
        .into_iter()
        .filter(|&(_, start, end)| {
            gutters.iter().all(|&(left, right)| {
                let quarter = (right - left) / 4.0;
                start <= left + quarter && end >= right - quarter
            })
        })
        .map(|(y, _, _)| y)
        .collect();
    heights.dedup_by(|a, b| (*a - *b).abs() < 1.0);
    if heights.is_empty() {
        return None;
    }
    let column = |line: &PositionedTextLine| {
        gutters
            .iter()
            .take_while(|gap| line.line.x >= (gap.0 + gap.1) / 2.0)
            .count()
    };
    let band = |y: f64| heights.iter().take_while(|&&rule| rule < y).count();
    // The baselines of each cell: one row's band and one column.
    let mut cells: std::collections::BTreeMap<(usize, usize), Vec<(f64, f64)>> =
        std::collections::BTreeMap::new();
    // Words in each cell, to tell wrapped text from labels stacked in a
    // chart between its grid lines.
    let mut words: std::collections::BTreeMap<(usize, usize), usize> =
        std::collections::BTreeMap::new();
    for line in rows.iter().flatten() {
        let cell = (band(line.line.y), column(line));
        cells
            .entry(cell)
            .or_default()
            .push((line.line.y, line.line.size));
        *words.entry(cell).or_default() += line.line.text.split_whitespace().count();
    }
    for baselines in cells.values_mut() {
        baselines.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Lines of one cell follow each other at the line spacing; a wider
        // gap means the rules missed the border between two rows.
        if baselines
            .windows(2)
            .any(|pair| pair[1].0 - pair[0].0 > pair[0].1.min(pair[1].1) * 1.8)
        {
            return None;
        }
    }
    // A row whose cells wrap text to different numbers of lines. Where
    // every cell of a band has the same number of lines, the lines are as
    // likely to be rows the rules do not separate, as under a header's rule;
    // a cell of single words on several lines is a stack of labels.
    let mut lines_per_cell: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (&(band, column), baselines) in &cells {
        let text = words.get(&(band, column)).copied().unwrap_or(0) >= baselines.len() * 2;
        lines_per_cell
            .entry(band)
            .or_default()
            .push(if text { baselines.len() } else { 1 });
    }
    let wrapped = lines_per_cell.values().any(|counts| {
        let most = counts.iter().max().copied().unwrap_or(0);
        let fewest = counts.iter().min().copied().unwrap_or(0);
        most > 1 && most != fewest
    });
    wrapped.then_some(heights)
}

/// The narrowest gap, in ems, between two columns of text.
const GUTTER: f64 = 1.0;

/// The widest gap, in ems, still read as part of the same line. Word spaces
/// in justified text stay below it; the gap between two table cells is
/// usually wider.
const JOIN_GAP: f64 = 0.6;
/// The narrowest gap, in ems, read as a word space rather than kerning.
const SPACE_GAP: f64 = 0.15;

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200pt" height="100pt" viewBox="0 0 200 100" font-size="10">
<metadata>{"page":1}</metadata>
<rect width="200" height="100" fill="#fff"/>
<g transform="translate(10 0)">
  <text x="100" y="20">Right &amp; up</text>
  <text x="0" y="20.4">Left</text>
  <text transform="translate(5 60)" font-size="8"><tspan x="0" y="0">First</tspan><tspan x="0" y="12">Second</tspan></text>
</g>
<defs><text x="0" y="0">hidden</text></defs>
</svg>"##;

    #[test]
    fn text_comes_in_reading_order_with_positions() {
        let lines = text_lines(PAGE, 1).unwrap();
        let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["Left", "Right & up", "First", "Second"]);
        assert_eq!((lines[0].x, lines[0].y), (10.0, 20.4));
        assert_eq!((lines[1].x, lines[1].y), (110.0, 20.0));
        assert_eq!((lines[3].x, lines[3].y, lines[3].size), (15.0, 72.0, 8.0));
    }

    /// The lines read from a page whose `<text>` elements carry the ids the
    /// PDF reader gives them.
    fn texts(svg: &str) -> Vec<String> {
        let mut numbered = String::new();
        for (index, piece) in svg.split("<text ").enumerate() {
            if index > 0 {
                numbered.push_str(&format!(r#"<text id="pdf-text-1-{index}" "#));
            }
            numbered.push_str(piece);
        }
        text_lines(&numbered, 1)
            .unwrap()
            .into_iter()
            .map(|line| line.text)
            .collect()
    }

    #[test]
    fn pieces_split_at_kerning_are_read_as_one_line() {
        // What a PDF TJ array with a kerning pair inside "fell" becomes.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="11">
<text transform="translate(72 72)"><tspan x="0 6.721 12.837 18.953 22.011 25.069 31.185 34.243 40.359 42.801 45.859">The total f</tspan></text>
<text transform="translate(120.697 72)"><tspan xml:space="preserve" x="0 6.116 8.558 11 14.058 17.116 23.232">ell to </tspan></text>
<text transform="translate(147.207 72)"><tspan x="0 6.116 9.174 15.29 21.406">1,204</tspan></text>
<text transform="translate(72 92)"><tspan x="0 3.058 9.174 14.674 20.79 23.232 28.732">Invoice</tspan></text>
<text transform="translate(109.928 92)"><tspan x="0 6.116 12.232 21.395 27.511 33.627">number</tspan></text>
</svg>"#;
        assert_eq!(texts(svg), ["The total fell to 1,204", "Invoice number"]);
    }

    #[test]
    fn characters_placed_one_by_one_become_words() {
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="11">"#,
        );
        let mut x = 72.0;
        for character in "Due 3,480.00".chars() {
            svg.push_str(&format!(
                r#"<text transform="translate({x} 40)"><tspan x="0">{character}</tspan></text>"#
            ));
            x += text_advance(std::iter::once(character), 11.0);
        }
        svg.push_str("</svg>");
        assert_eq!(texts(&svg), ["Due 3,480.00"]);
    }

    #[test]
    fn cells_and_columns_stay_apart() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 100" font-size="10">
<text x="76" y="20">North</text><text x="240" y="20">1,204</text>
<text x="72" y="40">Left column ends here.</text><text x="190" y="40">Right column</text>
<text x="72" y="60">Base</text><text x="94" y="56" font-size="6">2</text>
</svg>"#;
        assert_eq!(
            texts(svg),
            [
                "North",
                "1,204",
                "Left column ends here.",
                "Right column",
                "Base",
                "2"
            ]
        );
    }

    #[test]
    fn other_formats_keep_their_pieces() {
        // Two spreadsheet cells, the figure right-aligned against the next.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 100" font-size="10">
<text x="329.4" y="20">610</text><text x="350.7" y="20">$1,840.00</text>
</svg>"#;
        let lines = text_lines(svg, 1).unwrap();
        let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["610", "$1,840.00"]);
    }

    #[test]
    fn struck_text_is_marked() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="10">
<text x="10" y="20">Total <tspan text-decoration="line-through">1,200</tspan> 1,350</text>
<text x="10" y="40" style="text-decoration: line-through">Old  terms <tspan>apply</tspan></text>
<text x="10" y="60" text-decoration="underline">Underlined only</text>
</svg>"#;
        let lines = text_lines(svg, 1).unwrap();
        let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Total ~~1,200~~ 1,350",
                "~~Old terms apply~~",
                "Underlined only"
            ]
        );
        // Page checks match the text as drawn, without the marks.
        let positioned = positioned_text_lines(svg, 1).unwrap();
        assert_eq!(positioned[0].line.text, "Total 1,200 1,350");
    }

    #[test]
    fn strokes_through_pdf_text_strike_it() {
        // A red stroke through the old figure, an underline, a rule between
        // rows and a strike drawn inside definitions.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 200" font-size="10">
<text transform="translate(72 92)"><tspan x="0">Contract amount:</tspan></text>
<text transform="translate(160 92)"><tspan x="0 5.6 8.3 13.9 19.5 25 27.8 33.4 38.9">1,200,000</tspan></text>
<text transform="translate(220 92)"><tspan x="0 5.6 8.3 13.9 19.5 25 27.8 33.4 38.9">1,350,000</tspan></text>
<path d="M159 88.6h46.5" fill="none" stroke="#FF0000" stroke-width="0.8"/>
<text transform="translate(160 122)"><tspan x="0">2026-04-01</tspan></text>
<path d="M160 124h51.1" fill="none" stroke="#000" stroke-width="0.6"/>
<text transform="translate(72 152)"><tspan x="0">Paid to date: 600,000</tspan></text>
<path d="M72 140h228" fill="none" stroke="#000" stroke-width="0.5"/>
<path d="M20 160H380" fill="none" stroke="#000"/>
<text transform="translate(72 163)"><tspan x="0">Across the page</tspan></text>
<defs><path d="M72 179h40" stroke="#000"/></defs>
<text transform="translate(72 182)"><tspan x="0">Only defined</tspan></text>
</svg>"##;
        assert_eq!(
            texts(svg),
            [
                "Contract amount:",
                "~~1,200,000~~",
                "1,350,000",
                "2026-04-01",
                "Paid to date: 600,000",
                "Across the page",
                "Only defined"
            ]
        );
    }

    #[test]
    fn a_strike_across_a_row_strikes_each_cell() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 100" font-size="10">
<text transform="translate(72 40)"><tspan x="0">Item A</tspan></text>
<text transform="translate(200 40)"><tspan x="0">120</tspan></text>
<path d="M70 36.5L218 36.5" stroke="#000" stroke-width="0.5"/>
</svg>"##;
        assert_eq!(texts(svg), ["~~Item A~~", "~~120~~"]);
    }

    #[test]
    fn wide_characters_join_without_spaces() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="10">
<text x="10" y="20">売上は</text><text x="40" y="20">増加</text><text x="61" y="20">した。</text>
</svg>"#;
        assert_eq!(texts(svg), ["売上は増加した。"]);
    }

    /// Glyph outlines the way the PDF reader writes an embedded font no
    /// browser has: one path per piece of text, each glyph a block with
    /// side bearings, in a one-em space scaled to the font size.
    fn outline(x: f64, y: f64, size: f64, text: &str) -> String {
        let mut d = String::new();
        let mut cursor = 0.0;
        for character in text.chars() {
            let advance = text_advance(std::iter::once(character), 1.0);
            if !character.is_whitespace() {
                let bearing = advance * 0.07;
                d.push_str(&format!(
                    "M{} 0H{}V.52H{}Z",
                    cursor + bearing,
                    cursor + advance - bearing,
                    cursor + bearing
                ));
            }
            cursor += advance;
        }
        format!(
            r#"<path d="{d}" transform="matrix({size} 0 0 -{size} {x} {y})" data-content-kind="text-outline" data-semantic-role="text" aria-label="{text}"/>"#
        )
    }

    #[test]
    fn outlines_that_a_replacement_stands_for_leave_no_gap() {
        // "ffi" drawn as three outlines, the text on the first, then "cient".
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 200">"#);
        let mut x = 72.0;
        for (index, piece) in ["e", "f", "f", "i", "cient"].into_iter().enumerate() {
            let path = outline(x, 40.0, 20.0, piece);
            let label = format!(r#" aria-label="{piece}""#);
            svg.push_str(&match index {
                1 => path.replace(&label, r#" aria-label="ffi" data-actual-text="ffi""#),
                2 | 3 => path.replace(&label, r#" data-actual-text="""#),
                _ => path,
            });
            x += text_advance(piece.chars(), 20.0);
        }
        svg.push_str("</svg>");
        let lines = text_lines(&svg, 1).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].text, "efficient");
    }

    #[test]
    fn outlined_pieces_are_read_as_one_line() {
        let mut svg =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 200">"#);
        // A heading set one glyph at a time, its spaces drawn as nothing.
        let mut x = 72.0;
        for character in "Quarterly Review".chars() {
            if character != ' ' {
                svg.push_str(&outline(x, 40.0, 20.0, &character.to_string()));
            }
            x += text_advance(std::iter::once(character), 20.0);
        }
        // A line broken at kerning pairs, with a space inside one piece.
        let mut x = 72.0;
        for piece in ["The offic", "e team fou", "nd that 12.5%"] {
            svg.push_str(&outline(x, 80.0, 11.0, piece));
            x += text_advance(piece.chars(), 11.0) - 0.2;
        }
        svg.push_str("</svg>");
        let lines: Vec<String> = text_lines(&svg, 1)
            .unwrap()
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(
            lines,
            ["Quarterly Review", "The office team found that 12.5%"]
        );
    }

    #[test]
    fn figures_a_gap_apart_stay_apart() {
        // Two right-aligned cells of a narrow spreadsheet column, a third of
        // an em apart, and a figure broken at its comma.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="10">
<text x="100" y="20">987</text><text x="120" y="20">(1,500.00)</text>
<text x="100" y="40">12,</text><text x="114.4" y="40">045</text>
</svg>"#;
        assert_eq!(texts(svg), ["987", "(1,500.00)", "12,045"]);
    }

    #[test]
    fn the_gap_between_scripts_is_not_a_space() {
        // A typesetter's quarter em between a figure and a kanji.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" font-size="10">
<text x="10" y="20">2026</text><text x="34.7" y="20">年度の</text><text x="64.7" y="20">売上</text>
</svg>"#;
        assert_eq!(texts(svg), ["2026年度の売上"]);
    }

    #[test]
    fn wrapped_cells_of_a_ruled_table_are_read_whole() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 300" font-size="10">
<text x="76" y="20">Risk</text><text x="204" y="20">Impact</text><text x="364" y="20">Mitigation</text>
<path d="M72 26H520M72 66H520M72 106H520" stroke="#000" stroke-width="0.5"/>
<text x="76" y="40">Supplier delay</text>
<text x="204" y="40">Shipments to the northern</text><text x="204" y="52">region could slip by weeks.</text>
<text x="364" y="40">Keep a second supplier</text><text x="364" y="52">on standby all winter.</text><text x="364" y="64">Order fuel early.</text>
<text x="76" y="80">Currency swings</text>
<text x="204" y="80">A fall in the yen would</text><text x="204" y="92">raise import costs.</text>
<text x="364" y="80">Hedge half of the exposure.</text>
</svg>"##;
        assert_eq!(
            texts(svg),
            [
                "Risk",
                "Impact",
                "Mitigation",
                "Supplier delay",
                "Shipments to the northern",
                "region could slip by weeks.",
                "Keep a second supplier",
                "on standby all winter.",
                "Order fuel early.",
                "Currency swings",
                "A fall in the yen would",
                "raise import costs.",
                "Hedge half of the exposure.",
            ]
        );
    }

    #[test]
    fn rows_under_one_rule_and_stacked_labels_keep_their_rows() {
        // Rows of one line each under a header's rule, and chart labels of
        // one word between grid lines: rows, not cells of several lines.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 300" font-size="10">
<text x="76" y="20">Region</text><text x="204" y="20">Revenue</text><text x="364" y="20">Share</text>
<path d="M72 24H520" stroke="#000"/>
<text x="76" y="36">North</text><text x="204" y="36">15,075</text><text x="364" y="36">35.6%</text>
<text x="76" y="50">South</text><text x="204" y="50">13,587</text><text x="364" y="50">32.0%</text>
<path d="M72 54H520" stroke="#000"/>
<text x="76" y="70">Q1</text><text x="204" y="70">105</text>
<text x="76" y="82">Q2</text><text x="204" y="82">140</text><text x="364" y="82">35%</text>
<path d="M72 90H520" stroke="#000"/>
<text x="76" y="100">Q3</text><text x="204" y="100">120</text><text x="364" y="100">31%</text>
</svg>"##;
        assert_eq!(
            texts(svg),
            [
                "Region", "Revenue", "Share", "North", "15,075", "35.6%", "South", "13,587",
                "32.0%", "Q1", "105", "Q2", "140", "35%", "Q3", "120", "31%",
            ]
        );
    }

    #[test]
    fn two_columns_of_prose_are_read_one_after_the_other() {
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 400" font-size="9"><text x="72" y="40" font-size="16">Annual review</text>"#,
        );
        let left = [
            "Revenue grew in every region.",
            "Europe led with steady renewals.",
            "Asia added three partners.",
        ];
        let right = [
            "Next year we open in Lyon.",
            "Hiring focuses on support staff.",
            "Capital spending stays limited.",
        ];
        for (index, (a, b)) in left.iter().zip(right).enumerate() {
            let y = 70 + index * 11;
            svg.push_str(&format!(
                r#"<text x="72" y="{y}">{a}</text><text x="336" y="{y}">{b}</text>"#
            ));
        }
        svg.push_str(r#"<text x="72" y="140">A closing line across the whole page width, both columns and the gutter.</text></svg>"#);
        let mut expected = vec!["Annual review"];
        expected.extend(left);
        expected.extend(right);
        expected.push("A closing line across the whole page width, both columns and the gutter.");
        assert_eq!(texts(&svg), expected);
    }

    #[test]
    fn tables_and_forms_keep_their_rows() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 612 200" font-size="10">
<text x="72" y="20">Region</text><text x="300" y="20">Revenue</text>
<text x="72" y="40">North</text><text x="300" y="40">1,234.50</text>
<text x="72" y="60">South</text><text x="300" y="60">(1,500.00)</text>
<text x="72" y="80">Contract amount:</text><text x="300" y="80">1,350,000</text>
</svg>"#;
        assert_eq!(
            texts(svg),
            [
                "Region",
                "Revenue",
                "North",
                "1,234.50",
                "South",
                "(1,500.00)",
                "Contract amount:",
                "1,350,000"
            ]
        );
    }

    #[test]
    fn selected_pages_keep_only_requested_buffers_but_check_the_whole_input() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        let compressed = crate::svgz::compress(PAGE.as_bytes()).unwrap();
        std::fs::write(path.join("a.svg"), PAGE).unwrap();
        std::fs::write(path.join("b.svgz"), &compressed).unwrap();
        std::fs::write(path.join("c.svg"), PAGE).unwrap();
        let options = PromptOptions {
            pages: Some(vec![2, 2]),
            ..Default::default()
        };
        let mut convert = crate::ConvertOptions {
            max_input_bytes: (PAGE.len() * 2 + compressed.len()) as u64,
            ..Default::default()
        };
        let all = load_pages(path, &convert).unwrap();
        assert_eq!(all.pages[0], PAGE.as_bytes());
        assert_eq!(all.pages[2], PAGE.as_bytes());
        let expected = build(
            &all.source,
            all.source_format,
            &all.pages,
            all.warnings,
            &options,
        )
        .unwrap();

        let prepared = PreparedPrompt::load(path, &convert, &options).unwrap();
        assert_eq!(prepared.loaded.pages.len(), 3);
        assert_eq!(prepared.loaded.pages[0].capacity(), 0);
        assert_eq!(prepared.loaded.pages[1], compressed);
        assert_eq!(prepared.loaded.pages[2].capacity(), 0);
        let bundle = prepared.build().unwrap();
        assert_eq!(bundle.page_count, 3);
        assert_eq!(bundle.pages.len(), 2, "explicit API duplicates stay intact");
        assert_eq!(
            render(&bundle, PromptFormat::Json).unwrap(),
            render(&expected, PromptFormat::Json).unwrap()
        );

        // The last, unselected file counts even after the selected one fit.
        convert.max_input_bytes -= 1;
        assert!(matches!(
            PreparedPrompt::load(path, &convert, &options),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn page_warnings_are_kept_only_for_selected_pages_and_counted_once() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        for name in ["a.svg", "b.svg", "c.svg"] {
            std::fs::write(path.join(name), PAGE).unwrap();
        }
        std::fs::write(
            path.join("conversion.json"),
            serde_json::json!({"page_count": 3, "warnings": ["Whole"], "pages": [
                {"number": 1, "svg": "a.svg", "warnings": ["one"]},
                {"number": 2, "svg": "b.svg", "warnings": ["two\r\nlines", "<more>"]},
                {"number": 3, "svg": "c.svg", "warnings": ["three"]},
            ]})
            .to_string(),
        )
        .unwrap();
        let options = PromptOptions {
            pages: Some(vec![2, 1, 2]),
            mode: PromptMode::Text,
            ..Default::default()
        };
        let convert = crate::ConvertOptions::default();
        let prepared = PreparedPrompt::load(path, &convert, &options).unwrap();
        assert_eq!(prepared.page_details.len(), 3);
        assert!(
            prepared.page_details[2].warnings.is_empty(),
            "page 3 is not asked for"
        );
        let bundle = prepared.build().unwrap();
        assert_eq!(
            bundle.warnings,
            [
                "Whole",
                "Page 2: two lines",
                "Page 2: <more>",
                "Page 1: one"
            ]
        );
        assert_eq!(bundle.pages.len(), 3);
        assert!(bundle.pages[2].approx_tokens < bundle.pages[0].approx_tokens);
        let markdown = render(&bundle, PromptFormat::Markdown).unwrap();
        assert!(markdown.contains("- Page 2: two lines\n- Page 2: <more>\n"));
        let xml = render(&bundle, PromptFormat::Xml).unwrap();
        assert!(xml.contains("Page 2: &lt;more&gt;\nPage 1: one\n</warnings>"));

        // The public loader and builder stay as they were: document warnings.
        let all = load_pages(path, &convert).unwrap();
        assert_eq!(all.warnings, ["Whole"]);
        let plain = build(&all.source, None, &all.pages, all.warnings, &options).unwrap();
        assert_eq!(plain.warnings, ["Whole"]);
    }

    #[test]
    fn pages_parse_as_lists_and_ranges() {
        assert_eq!(parse_pages("3, 1-2,2").unwrap(), [3, 1, 2]);
        assert!(parse_pages("0").is_err());
        assert!(parse_pages("4-2").is_err());
        assert!(parse_pages("a").is_err());
        assert_eq!(page_list(&[5, 1, 2, 3, 9]), "1-3,5,9");
    }

    #[test]
    fn budget_leaves_out_later_pages() {
        let pages = vec![PAGE.as_bytes().to_vec(); 3];
        let full = build("a.pdf", None, &pages, Vec::new(), &PromptOptions::default()).unwrap();
        assert_eq!(full.pages.len(), 3);
        let one = full.pages[0].approx_tokens;
        let budget = PromptOptions {
            max_tokens: Some(one * 2 + 1),
            ..Default::default()
        };
        let cut = build("a.pdf", None, &pages, Vec::new(), &budget).unwrap();
        assert_eq!(cut.pages.len(), 2);
        assert_eq!(cut.omitted, [3]);
        let xml = render(&cut, PromptFormat::Xml).unwrap();
        assert!(xml.contains("<omitted pages=\"3\" reason=\"token budget\"/>"));
        assert!(xml.contains("(10, 20.4) Left"));
        assert!(xml.contains("Right &amp; up"));
        assert!(!xml.contains("<metadata"));
    }

    #[test]
    fn text_mode_is_much_smaller() {
        let pages = vec![PAGE.as_bytes().to_vec()];
        let text = build(
            "a",
            None,
            &pages,
            Vec::new(),
            &PromptOptions {
                mode: PromptMode::Text,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(text.pages[0].svg.is_none());
        let both = build("a", None, &pages, Vec::new(), &PromptOptions::default()).unwrap();
        assert!(text.approx_tokens < both.approx_tokens);
        assert_eq!((text.pages[0].width, text.pages[0].height), (200.0, 100.0));
    }

    #[test]
    fn missing_pages_are_named() {
        let pages = vec![PAGE.as_bytes().to_vec()];
        let error = build(
            "a",
            None,
            &pages,
            Vec::new(),
            &PromptOptions {
                pages: Some(vec![2]),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("there is no page 2"));
    }
}
