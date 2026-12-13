//! Writing a composition to files, with a report of what each format kept.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::change::{Change, apply_changes};
use super::compile::DrawnText;
use super::validate::{Diagnostic, Rejected, Severity, diagnostic, parse_spec};
use super::{
    ComposeOptions, ComposeTimings, Composition, FolderAssets, VisualSpec, compose, elapsed_ms,
};
use crate::ir::Node;
use crate::{ReverseOptions, svg_to_document};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Svg,
    Png,
    Pdf,
    Pptx,
}

impl OutputFormat {
    pub const ALL: [OutputFormat; 4] = [Self::Svg, Self::Png, Self::Pdf, Self::Pptx];

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "svg" => Some(Self::Svg),
            "png" => Some(Self::Png),
            "pdf" => Some(Self::Pdf),
            "pptx" => Some(Self::Pptx),
            _ => None,
        }
    }

    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
            Self::Pdf => "pdf",
            Self::Pptx => "pptx",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub formats: Vec<OutputFormat>,
    /// File name without extension: `STEM.svg`, `STEM.sidecar.json`, ...
    pub stem: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            formats: OutputFormat::ALL.to_vec(),
            stem: "diagram".into(),
        }
    }
}

/// What a person can select and edit in one output, by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditableCounts {
    pub text: usize,
    pub shapes: usize,
    pub connectors: usize,
    pub images: usize,
    pub groups: usize,
    /// Parts drawn into a picture, nothing in them editable.
    pub pictures: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct OutputReport {
    pub format: OutputFormat,
    pub path: String,
    pub bytes: u64,
    /// Time to write this format from the SVG, in milliseconds.
    pub elapsed_ms: f64,
    /// `vector` or `raster`.
    pub fidelity: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pixel_size: Option<[u32; 2]>,
    pub editable: EditableCounts,
    /// What became a picture, and why.
    pub kept_as_pictures: Vec<String>,
    /// How connectors came out.
    pub connectors: String,
    /// What this format does not keep.
    pub unsupported: Vec<String>,
    /// The exporter's own warnings.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MissingGlyphs {
    pub element: String,
    pub text_node: String,
    /// The characters no installed font draws.
    pub characters: String,
    pub codepoints: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextFinding {
    pub element: String,
    pub text_node: String,
    /// `overflow` when the drawn line runs out of its frame, `clipped` when
    /// the element cuts it off there.
    pub kind: String,
    /// The drawn line, `[left, top, right, bottom]` in points.
    pub drawn_pt: [f64; 4],
    /// The room it has, `[left, top, right, bottom]` in points.
    pub frame_pt: [f64; 4],
}

/// Text as the installed fonts draw it, the same fonts PNG, PDF and the
/// PPTX fallbacks are drawn with.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TextReport {
    /// Font faces the check could use; 0 means none was found and every
    /// character is reported missing.
    pub font_faces: usize,
    pub lines_checked: usize,
    pub missing_glyphs: Vec<MissingGlyphs>,
    pub overflow: Vec<TextFinding>,
    /// Elements whose text was made smaller to fit.
    pub shrunk: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ExportReport {
    pub converter: &'static str,
    pub version: &'static str,
    pub spec_version: String,
    pub canvas_pt: [f64; 2],
    pub elements: usize,
    pub connectors: usize,
    pub relations: usize,
    /// The spec as drawn, after any changes, when it was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
    pub sidecar: String,
    pub diagnostics: Vec<Diagnostic>,
    pub text: TextReport,
    /// Assets that could not be loaded, by id.
    pub unresolved_assets: Vec<String>,
    /// Image elements drawn as placeholders.
    pub placeholders: Vec<String>,
    pub outputs: Vec<OutputReport>,
    /// Checking, layout and SVG writing.
    pub timings: ComposeTimings,
    /// Writing every file, the text check included.
    pub export_ms: f64,
    /// What no output reconstructs.
    pub not_reconstructed: Vec<&'static str>,
}

const NOT_RECONSTRUCTED: [&str; 3] = [
    "relations, connector ends and input data live in the sidecar, not in any output's own structure",
    "no output is the source application's document: spreadsheet formulas, CAD constraints and slide masters are not produced or recovered",
    "the theme is applied as colours on each part, not as a PowerPoint or CSS theme",
];

fn failure(code: &'static str, message: String) -> Rejected {
    Rejected {
        diagnostics: vec![diagnostic(Severity::Error, code, "", None, message, None)],
    }
}

/// Reads the spec at `spec_path`, applies `changes`, draws it with pictures
/// read from the spec's folder, and writes the formats asked for into
/// `output`, with the spec as drawn (`STEM.spec.json`), the sidecar and
/// `STEM.report.json`. Files of the same names are replaced.
pub fn compose_files(
    spec_path: &Path,
    output: &Path,
    changes: &[Change],
    compose_options: &ComposeOptions,
    export_options: &ExportOptions,
) -> Result<ExportReport, Rejected> {
    let text = std::fs::read_to_string(spec_path).map_err(|problem| {
        failure(
            "io",
            format!("{} cannot be read: {problem}", spec_path.display()),
        )
    })?;
    let spec = parse_spec(&text).map_err(|diagnostics| Rejected { diagnostics })?;
    let base = spec_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    compose_spec_files(
        &spec,
        &FolderAssets::new(base),
        output,
        changes,
        compose_options,
        export_options,
    )
}

/// [`compose_files`] for a spec already in memory, pictures read through
/// `resolver`.
pub fn compose_spec_files(
    spec: &VisualSpec,
    resolver: &dyn super::AssetResolver,
    output: &Path,
    changes: &[Change],
    compose_options: &ComposeOptions,
    export_options: &ExportOptions,
) -> Result<ExportReport, Rejected> {
    let spec = if changes.is_empty() {
        spec.clone()
    } else {
        apply_changes(spec, changes).map_err(|diagnostics| Rejected { diagnostics })?
    };
    let composition = compose(&spec, resolver, compose_options)?;
    let mut report = export(&composition, output, export_options)
        .map_err(|problem| failure("export-failed", problem.to_string()))?;
    let spec_path = output.join(format!("{}.spec.json", export_options.stem));
    let write = spec
        .to_json()
        .and_then(|json| Ok(replace_file(&spec_path, json.as_bytes())?));
    write.map_err(|problem| failure("io", problem.to_string()))?;
    report.spec = Some(spec_path.to_string_lossy().into_owned());
    let report_path = output.join(format!("{}.report.json", export_options.stem));
    let json = serde_json::to_string_pretty(&report)
        .map_err(|problem| failure("io", problem.to_string()))?;
    replace_file(&report_path, format!("{json}\n").as_bytes())
        .map_err(|problem| failure("io", problem.to_string()))?;
    Ok(report)
}

/// Writes `bytes` to `path` through a temporary file in the same folder,
/// so a reader never sees half a file.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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

fn valid_stem(stem: &str) -> bool {
    !stem.is_empty()
        && stem.len() <= 128
        && !stem.starts_with('.')
        && stem
            .chars()
            .all(|character| character.is_alphanumeric() || "_-.".contains(character))
}

/// Writes `composition` into the folder `output` in each format asked for,
/// plus `STEM.sidecar.json`, and reports what each format kept.
pub fn export(
    composition: &Composition,
    output: &Path,
    options: &ExportOptions,
) -> crate::Result<ExportReport> {
    let started = Instant::now();
    if !valid_stem(&options.stem) {
        return Err(crate::Error::InvalidInput(format!(
            "the file name {:?} must be letters, digits, _, - or .",
            options.stem
        )));
    }
    std::fs::create_dir_all(output)?;
    let work = tempfile::tempdir_in(output)?;
    let svg_work = work.path().join(format!("{}.svg", options.stem));
    std::fs::write(&svg_work, composition.svg.as_bytes())?;
    let sidecar_path = output.join(format!("{}.sidecar.json", options.stem));
    replace_file(&sidecar_path, composition.sidecar_json()?.as_bytes())?;

    let mut formats = Vec::new();
    for format in &options.formats {
        if !formats.contains(format) {
            formats.push(*format);
        }
    }
    let mut outputs = Vec::new();
    for format in formats {
        let format_started = Instant::now();
        let target = output.join(format!("{}.{}", options.stem, format.extension()));
        let report = if format == OutputFormat::Svg {
            replace_file(&target, composition.svg.as_bytes())?;
            svg_report(composition)
        } else {
            let produced = work.path().join(format!("out.{}", format.extension()));
            let reverse = svg_to_document(
                &svg_work,
                &produced,
                &ReverseOptions {
                    editable: format == OutputFormat::Pptx,
                    ..ReverseOptions::default()
                },
            )?;
            std::fs::rename(&produced, &target)
                .or_else(|_| std::fs::copy(&produced, &target).map(|_| ()))?;
            match format {
                OutputFormat::Pptx => pptx_report(composition, &reverse),
                _ => raster_report(format, &target, &reverse),
            }
        };
        outputs.push(OutputReport {
            path: target.to_string_lossy().into_owned(),
            bytes: std::fs::metadata(&target)?.len(),
            elapsed_ms: elapsed_ms(format_started),
            ..report
        });
    }
    let text = check_text(composition);
    let unresolved_assets = composition
        .sidecar
        .assets
        .iter()
        .filter(|asset| !asset.resolved)
        .map(|asset| asset.id.clone())
        .collect();
    let (connectors, elements) =
        composition
            .sidecar
            .elements
            .iter()
            .fold((0, 0), |(connectors, elements), element| {
                (
                    connectors + usize::from(element.kind == "connector"),
                    elements + 1,
                )
            });
    Ok(ExportReport {
        converter: "document-svg",
        version: env!("CARGO_PKG_VERSION"),
        spec_version: composition.spec.version.clone(),
        canvas_pt: [composition.page.width, composition.page.height],
        elements,
        connectors,
        relations: composition.spec.relations.len(),
        spec: None,
        sidecar: sidecar_path.to_string_lossy().into_owned(),
        diagnostics: composition.diagnostics.clone(),
        text,
        unresolved_assets,
        placeholders: composition.placeholders.clone(),
        outputs,
        timings: composition.timings,
        export_ms: elapsed_ms(started),
        not_reconstructed: NOT_RECONSTRUCTED.to_vec(),
    })
}

fn count_nodes(nodes: &[Node], counts: &mut EditableCounts, connector_parts: &mut usize) {
    for node in nodes {
        match node {
            Node::Text { .. } => counts.text += 1,
            Node::Image { .. } => counts.images += 1,
            Node::Path { meta, .. } => {
                if matches!(meta.semantic_role.as_str(), "connector" | "arrowhead") {
                    *connector_parts += 1;
                } else {
                    counts.shapes += 1;
                }
            }
            Node::Group { nodes, meta, .. } => {
                if meta.semantic_role == "connector" {
                    counts.connectors += 1;
                } else {
                    counts.groups += 1;
                }
                count_nodes(nodes, counts, connector_parts);
            }
        }
    }
}

fn svg_report(composition: &Composition) -> OutputReport {
    let mut editable = EditableCounts::default();
    let mut connector_parts = 0;
    count_nodes(&composition.page.nodes, &mut editable, &mut connector_parts);
    OutputReport {
        format: OutputFormat::Svg,
        path: String::new(),
        bytes: 0,
        elapsed_ms: 0.0,
        fidelity: "vector",
        pixel_size: None,
        editable,
        kept_as_pictures: if editable.images > 0 {
            vec![format!(
                "{} asset picture(s), embedded as they are",
                editable.images
            )]
        } else {
            Vec::new()
        },
        connectors: format!(
            "{} connector(s) as <g> groups named by their spec id, each a path with filled arrowheads; their ends are in the sidecar",
            editable.connectors
        ),
        unsupported: vec![
            "fonts are not embedded; viewers without the theme's fonts substitute their own".into(),
        ],
        warnings: Vec::new(),
    }
}

fn raster_report(
    format: OutputFormat,
    target: &Path,
    reverse: &crate::ReverseReport,
) -> OutputReport {
    let pixel_size = if format == OutputFormat::Png {
        std::fs::read(target).ok().and_then(|bytes| {
            image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .ok()?
                .into_dimensions()
                .ok()
                .map(|(width, height)| [width, height])
        })
    } else {
        None
    };
    let unsupported = match format {
        OutputFormat::Pdf => vec![
            "vector PDF: the current PDF exporter embeds the page as one 96 dpi picture".into(),
            "selectable or searchable text".into(),
        ],
        _ => vec!["any editable part: the page is pixels".into()],
    };
    OutputReport {
        format,
        path: String::new(),
        bytes: 0,
        elapsed_ms: 0.0,
        fidelity: "raster",
        pixel_size,
        editable: EditableCounts {
            pictures: 1,
            ..EditableCounts::default()
        },
        kept_as_pictures: vec!["the whole page".into()],
        connectors: "drawn into the picture".into(),
        unsupported,
        warnings: reverse.warnings.clone(),
    }
}

fn pptx_report(composition: &Composition, reverse: &crate::ReverseReport) -> OutputReport {
    let summary = reverse.editable.clone().unwrap_or_default();
    let elbows = composition
        .sidecar
        .elements
        .iter()
        .filter(|element| element.kind == "connector" && element.points.len() > 2)
        .count();
    let straight = composition
        .sidecar
        .elements
        .iter()
        .filter(|element| element.kind == "connector")
        .count()
        - elbows;
    let mut kept_as_pictures = summary
        .picture_reasons
        .iter()
        .map(|(reason, count)| format!("{reason} ({count})"))
        .collect::<Vec<_>>();
    if summary.pages_kept_as_pictures > 0 {
        kept_as_pictures.push(format!(
            "{} whole slide(s) kept as a picture",
            summary.pages_kept_as_pictures
        ));
    }
    let mut warnings = reverse.warnings.clone();
    warnings.extend(
        summary
            .approximations
            .iter()
            .map(|(note, count)| format!("{note} ({count})")),
    );
    OutputReport {
        format: OutputFormat::Pptx,
        path: String::new(),
        bytes: 0,
        elapsed_ms: 0.0,
        fidelity: "vector",
        pixel_size: None,
        editable: EditableCounts {
            text: summary.text_boxes,
            shapes: summary.shapes,
            connectors: summary.connectors,
            images: summary.images,
            groups: summary.groups,
            pictures: summary.element_pictures
                + summary.pages_kept_as_pictures
                + summary.background_pictures,
        },
        kept_as_pictures,
        connectors: format!(
            "{straight} straight connector(s) become PowerPoint connector lines and {elbows} elbow connector(s) become freeform lines; none is glued to the shapes it joins, so moving a shape leaves its connectors behind, and arrowheads are separate triangle shapes"
        ),
        unsupported: vec![
            "connector glue to shapes".into(),
            "a shape's label as the shape's own text: labels are separate text boxes grouped with their shape".into(),
            "rounded rectangles, ellipses and diamonds as preset shapes: they are freeform shapes".into(),
            "relations and input data: they are in the sidecar".into(),
        ],
        warnings,
    }
}

/// Draws the SVG's text with the installed fonts and reports characters no
/// font has and lines that run out of their frame.
pub(crate) fn check_text(composition: &Composition) -> TextReport {
    let options = crate::reverse::system_render_options();
    let mut report = TextReport {
        font_faces: options.fontdb.len(),
        lines_checked: composition.texts.len(),
        shrunk: composition
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "text-shrunk")
            .filter_map(|diagnostic| diagnostic.element.clone())
            .collect(),
        ..TextReport::default()
    };
    let tree = resvg::usvg::Tree::from_data(composition.svg.as_bytes(), &options).ok();
    let mut drawn: HashMap<String, &resvg::usvg::Text> = HashMap::new();
    // The renderer works in CSS pixels; the page is in points.
    let mut scale = 1.0;
    if let Some(tree) = &tree {
        collect_text(tree.root(), &mut drawn);
        if composition.page.width > 0.0 {
            scale = f64::from(tree.size().width()) / composition.page.width;
        }
    }
    for line in &composition.texts {
        check_line(line, drawn.get(&line.node_id).copied(), scale, &mut report);
    }
    report
}

fn collect_text<'a>(
    group: &'a resvg::usvg::Group,
    out: &mut HashMap<String, &'a resvg::usvg::Text>,
) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Group(group) => collect_text(group, out),
            resvg::usvg::Node::Text(text) => {
                out.insert(text.id().to_owned(), text);
            }
            _ => {}
        }
    }
}

fn check_line(
    line: &DrawnText,
    text: Option<&resvg::usvg::Text>,
    scale: f64,
    report: &mut TextReport,
) {
    let mut missing = BTreeMap::new();
    match text {
        None => {
            for character in line
                .text
                .chars()
                .filter(|character| !character.is_whitespace())
            {
                missing.insert(character, ());
            }
        }
        Some(text) => {
            for span in text.layouted() {
                for glyph in &span.positioned_glyphs {
                    if glyph.id.0 == 0 {
                        for character in glyph.text.chars().filter(|c| !c.is_whitespace()) {
                            missing.insert(character, ());
                        }
                    }
                }
            }
            let bounds = text.abs_bounding_box();
            let round = |value: f64| (value * 100.0).round() / 100.0;
            let drawn = [
                f64::from(bounds.left()) / scale,
                f64::from(bounds.top()) / scale,
                f64::from(bounds.right()) / scale,
                f64::from(bounds.bottom()) / scale,
            ];
            let area = line.area;
            let frame = [area.x, area.y, area.x + area.width, area.y + area.height];
            // The line box is taller than the letters; half a line of
            // slack keeps a line that only touches the edge from counting.
            let horizontal = 1.0;
            let vertical = (drawn[3] - drawn[1]) * 0.25;
            if drawn[0] < frame[0] - horizontal
                || drawn[2] > frame[2] + horizontal
                || drawn[1] < frame[1] - vertical
                || drawn[3] > frame[3] + vertical
            {
                report.overflow.push(TextFinding {
                    element: line.element.clone(),
                    text_node: line.node_id.clone(),
                    kind: if line.clip { "clipped" } else { "overflow" }.into(),
                    drawn_pt: drawn.map(round),
                    frame_pt: frame.map(round),
                });
            }
        }
    }
    if !missing.is_empty() {
        let characters = missing.keys().collect::<String>();
        report.missing_glyphs.push(MissingGlyphs {
            element: line.element.clone(),
            text_node: line.node_id.clone(),
            codepoints: missing
                .keys()
                .map(|character| format!("U+{:04X}", u32::from(*character)))
                .collect(),
            characters,
        });
    }
}
