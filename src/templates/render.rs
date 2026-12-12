//! Drawing every record of a data file through a template, one output set
//! per record and channel, with a manifest of what went in and what came
//! out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::bind::{
    CopyProvider, Dropped, Truncated, ValueSource, fill, finding, instantiate, record_id,
};
use super::check::{check_template, valid_file_name};
use super::data::{DataKind, DataSet, read_data};
use super::model::{BrandStatus, Template};
use crate::visual_spec::{
    AssetResolver, ComposeOptions, Diagnostic, EditableCounts, ExportOptions, FolderAssets,
    MissingGlyphs, OutputFormat, Rejected, Severity, TextFinding, compose, export, has_errors,
};

/// The `format` of every manifest.
pub const MANIFEST_FORMAT: &str = "document-svg/template-manifest";
/// The manifest version this crate writes.
pub const MANIFEST_VERSION: &str = "1.0";
/// The manifest's file name in the output folder.
pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Clone, Debug, Default)]
pub struct RenderOptions {
    /// Channels to draw; empty for every channel.
    pub channels: Vec<String>,
    /// Record ids to draw; empty for every record.
    pub records: Vec<String>,
    /// Formats to write, over each channel's own; empty to keep those.
    pub formats: Vec<OutputFormat>,
    /// Skip a record and channel whose inputs (the filled spec, its assets,
    /// the formats and this version of docsvg) are those the manifest
    /// already in the output folder recorded, and whose files are unchanged.
    pub incremental: bool,
}

/// A finding, owned, as the manifest keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub code: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl From<&Diagnostic> for Finding {
    fn from(diagnostic: &Diagnostic) -> Self {
        Self {
            severity: diagnostic.severity,
            code: diagnostic.code.to_owned(),
            path: diagnostic.path.clone(),
            element: diagnostic.element.clone(),
            message: diagnostic.message.clone(),
            hint: diagnostic.hint.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Drawn in this run.
    Written,
    /// Its inputs and files are those of the last run; not drawn again.
    Unchanged,
    /// Not asked for in this run; the entry is the last run's.
    Skipped,
    /// Not drawn: the record has errors.
    Failed,
}

/// One file written for an output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative to the output folder, with `/`.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// What one format of an output keeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormatEntry {
    pub format: OutputFormat,
    /// `vector` or `raster`.
    pub fidelity: String,
    /// `editable` when it holds text and shapes a person can change,
    /// `appearance` when it only keeps how the page looks.
    pub keeps: String,
    pub editable: EditableCounts,
    pub kept_as_pictures: Vec<String>,
    pub unsupported: Vec<String>,
    pub warnings: Vec<String>,
}

/// A picture an output shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetEntry {
    pub id: String,
    /// The path, or `data:` for an inline picture.
    pub src: String,
    /// The fields its source came from, when it came from the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub resolved: bool,
}

/// One record drawn for one channel.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputEntry {
    pub record_id: String,
    pub channel: String,
    pub status: Status,
    /// For skipped entries: whether the inputs are still those it was drawn from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to_date: Option<bool>,
    /// The SHA-256 of what decides the output: the filled spec, its
    /// pictures, the formats and the docsvg version.
    pub key: String,
    /// The SHA-256 of the record as read.
    pub input_sha256: String,
    /// By kind: `svg`, `png`, `pdf`, `pptx`, `sidecar`, `spec`, `report`.
    pub files: BTreeMap<String, FileEntry>,
    pub missing_fields: Vec<String>,
    pub defaulted_fields: Vec<String>,
    /// Fields whose value is a copy candidate, not data.
    pub generated_fields: Vec<String>,
    pub dropped: Vec<Dropped>,
    pub truncated: Vec<Truncated>,
    /// Elements whose text was made smaller to fit.
    pub shrunk: Vec<String>,
    /// Lines that run out of their frame when drawn with the installed fonts.
    pub overflow: Vec<TextFinding>,
    pub missing_glyphs: Vec<MissingGlyphs>,
    pub unresolved_assets: Vec<String>,
    pub assets: Vec<AssetEntry>,
    pub formats: Vec<FormatEntry>,
    pub diagnostics: Vec<Finding>,
}

impl OutputEntry {
    /// Whether anything was lost, cut, missing or unreadable.
    #[must_use]
    pub fn has_findings(&self) -> bool {
        !self.missing_fields.is_empty()
            || !self.truncated.is_empty()
            || self
                .dropped
                .iter()
                .any(|dropped| dropped.kind == "beyond-max")
            || !self.overflow.is_empty()
            || !self.missing_glyphs.is_empty()
            || !self.unresolved_assets.is_empty()
            || self.status == Status::Failed
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub template_version: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataInfo {
    pub path: String,
    pub kind: String,
    pub sha256: String,
    pub records: usize,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Width and height in `units`.
    pub canvas: [f64; 2],
    pub units: String,
    pub formats: Vec<OutputFormat>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub format: String,
    pub fidelity: String,
    /// `editable` or `appearance`.
    pub keeps: String,
    pub editable: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub records: usize,
    pub outputs: usize,
    pub written: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub failed: usize,
    /// Outputs with missing fields, cut text, dropped list items, text
    /// that runs over, missing glyphs or unresolved pictures.
    pub with_findings: usize,
}

/// What went into a run and what came out, written as `manifest.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub manifest_version: String,
    pub generator: String,
    pub template: TemplateInfo,
    pub data: DataInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    pub locale: String,
    /// `confirmed` or `candidate`, when the template has brand settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand: Option<String>,
    pub fonts_required: Vec<String>,
    /// Required font families this machine does not have.
    pub fonts_missing: Vec<String>,
    pub channels: Vec<ChannelInfo>,
    pub capabilities: Vec<Capability>,
    pub outputs: Vec<OutputEntry>,
    /// Entries of the last manifest whose record or channel is gone; their
    /// files are left where they are.
    pub stale: Vec<OutputEntry>,
    /// Findings about the template and the data as a whole.
    pub diagnostics: Vec<Finding>,
    pub summary: Summary,
}

/// The SHA-256 of `bytes` in lower-case hex, as the manifest writes it.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes)
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn failure(code: &'static str, message: String) -> Rejected {
    Rejected {
        diagnostics: vec![finding(Severity::Error, code, "", None, message)],
    }
}

/// Reads pictures named by the template from the template's folder, and
/// pictures named by a record from the data's folder.
struct Pictures {
    template: FolderAssets,
    data: FolderAssets,
    from_data: HashSet<String>,
}

impl AssetResolver for Pictures {
    fn load(&self, src: &str) -> Result<Vec<u8>, String> {
        if self.from_data.contains(src) {
            self.data.load(src)
        } else {
            self.template.load(src)
        }
    }
}

fn folder_of(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// Reads the template at `template_path` and the data at `data_path` (CSV
/// or JSON, by extension) and draws them into `output`; see [`render`].
pub fn render_files(
    template_path: &Path,
    data_path: &Path,
    output: &Path,
    options: &RenderOptions,
    copy: &dyn CopyProvider,
) -> Result<Manifest, Rejected> {
    let read = |path: &Path| {
        std::fs::read(path).map_err(|problem| {
            failure(
                "io",
                format!("{} cannot be read: {problem}", path.display()),
            )
        })
    };
    let template_bytes = read(template_path)?;
    let template = super::parse_template(&String::from_utf8_lossy(&template_bytes))
        .map_err(|diagnostics| Rejected { diagnostics })?;
    let kind = DataKind::from_path(data_path).ok_or_else(|| {
        failure(
            "invalid-data",
            format!("{} is not .csv or .json", data_path.display()),
        )
    })?;
    let data_bytes = read(data_path)?;
    let text = String::from_utf8(data_bytes.clone()).map_err(|_| {
        failure(
            "invalid-data",
            format!("{} is not UTF-8 text", data_path.display()),
        )
    })?;
    let data = read_data(&text, kind).map_err(|diagnostics| Rejected { diagnostics })?;
    render(
        &template,
        &Sources {
            template: SourceInfo {
                path: template_path.to_string_lossy().into_owned(),
                sha256: sha256(&template_bytes),
            },
            template_folder: folder_of(template_path),
            data: SourceInfo {
                path: data_path.to_string_lossy().into_owned(),
                sha256: sha256(&data_bytes),
            },
            data_kind: kind,
            data_folder: folder_of(data_path),
        },
        &data,
        output,
        options,
        copy,
    )
}

/// Where a template and its data came from, for the manifest and for
/// reading pictures.
#[derive(Clone, Debug)]
pub struct Sources {
    pub template: SourceInfo,
    /// Pictures the template names are read from here.
    pub template_folder: PathBuf,
    pub data: SourceInfo,
    pub data_kind: DataKind,
    /// Pictures a record names are read from here.
    pub data_folder: PathBuf,
}

/// The installed font families, lower case.
fn installed_families() -> HashSet<String> {
    let options = crate::reverse::system_render_options();
    options
        .fontdb
        .faces()
        .flat_map(|face| {
            face.families
                .iter()
                .map(|(name, _): &(String, _)| name.to_lowercase())
        })
        .collect()
}

fn capabilities() -> Vec<Capability> {
    crate::visual_spec::capabilities()
        .into_iter()
        .filter(|capability| capability.format != "sidecar")
        .map(|capability| Capability {
            format: capability.format.into(),
            fidelity: capability.fidelity.into(),
            keeps: keeps(capability.format).into(),
            editable: capability.editable.into(),
            note: capability.note.into(),
        })
        .collect()
}

fn keeps(format: &str) -> &'static str {
    match format {
        "svg" | "pptx" => "editable",
        _ => "appearance",
    }
}

fn previous_manifest(output: &Path) -> Vec<OutputEntry> {
    let Ok(text) = std::fs::read_to_string(output.join(MANIFEST_FILE)) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_str::<Manifest>(&text) else {
        return Vec::new();
    };
    manifest.outputs.into_iter().chain(manifest.stale).collect()
}

fn files_intact(output: &Path, entry: &OutputEntry) -> bool {
    !entry.files.is_empty()
        && entry.files.values().all(|file| {
            std::fs::read(output.join(&file.path)).is_ok_and(|bytes| sha256(&bytes) == file.sha256)
        })
}

fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(folder_of(path))?;
    temporary.write_all(bytes)?;
    temporary.flush()?;
    temporary.persist(path).map_err(|problem| problem.error)?;
    Ok(())
}

/// Draws every record of `data` (or those `options` asks for) through
/// `template` for each channel, into `output/RECORD_ID/CHANNEL.*`: the
/// formats, the sidecar, the filled spec and a report, plus
/// `output/manifest.json`.
///
/// A record with errors (a required field missing, a value of the wrong
/// type, an id that is missing, repeated or cannot be a folder name) is not
/// drawn, and its entries say why; the others are drawn. Missing optional
/// fields, cut text, list items past a repeat's `max`, text that does not
/// fit, characters no font draws and pictures that cannot be read are drawn
/// as well as they can be (a missing picture as a marked placeholder) and
/// listed on the output's entry. Nothing is fetched from the network.
pub fn render(
    template: &Template,
    sources: &Sources,
    data: &DataSet,
    output: &Path,
    options: &RenderOptions,
    copy: &dyn CopyProvider,
) -> Result<Manifest, Rejected> {
    let template_findings = check_template(template);
    if has_errors(&template_findings) {
        return Err(Rejected {
            diagnostics: template_findings,
        });
    }
    for channel in &options.channels {
        if !template.channels.contains_key(channel) {
            return Err(failure(
                "undefined-channel",
                format!(
                    "the template has no channel {channel:?}; it has {}",
                    template
                        .channels
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }
    std::fs::create_dir_all(output)
        .map_err(|problem| failure("io", format!("{}: {problem}", output.display())))?;
    let mut diagnostics: Vec<Finding> = template_findings.iter().map(Finding::from).collect();
    for column in &data.columns {
        if !template.fields.contains_key(column) {
            diagnostics.push(Finding::from(&finding(
                Severity::Warning,
                "unused-column",
                "",
                None,
                format!(
                    "the data has {column:?}, which is not a field of the template; it is not drawn"
                ),
            )));
        }
    }
    let families = installed_families();
    let fonts_missing: Vec<String> = template
        .fonts
        .iter()
        .filter(|family| !families.contains(&family.to_lowercase()))
        .cloned()
        .collect();
    for family in &fonts_missing {
        diagnostics.push(Finding::from(&finding(
            Severity::Warning,
            "missing-font",
            "/fonts",
            None,
            format!("{family:?} is not installed; PNG, PDF and the text check use another font"),
        )));
    }

    let channel_formats = |id: &str| -> Vec<OutputFormat> {
        if !options.formats.is_empty() {
            return options.formats.clone();
        }
        let named = &template.channels[id].formats;
        if named.is_empty() {
            vec![OutputFormat::Svg, OutputFormat::Png, OutputFormat::Pdf]
        } else {
            let mut formats = Vec::new();
            for format in named
                .iter()
                .filter_map(|name| OutputFormat::from_name(name))
            {
                if !formats.contains(&format) {
                    formats.push(format);
                }
            }
            formats
        }
    };
    let channels: Vec<ChannelInfo> = template
        .channels
        .iter()
        .map(|(id, channel)| {
            let canvas = channel.canvas.as_ref().map_or_else(
                || {
                    [
                        template.spec["canvas"]["width"].as_f64().unwrap_or(0.0),
                        template.spec["canvas"]["height"].as_f64().unwrap_or(0.0),
                    ]
                },
                |canvas| [canvas.width, canvas.height],
            );
            let units = channel.units.map_or_else(
                || template.spec["units"].as_str().unwrap_or("px").to_owned(),
                |units| units.name().to_owned(),
            );
            ChannelInfo {
                id: id.clone(),
                title: channel.title.clone(),
                canvas,
                units,
                formats: channel_formats(id),
            }
        })
        .collect();

    // Record ids: missing, repeated (also when only the case differs, as
    // file systems may not tell them apart) or unusable as a folder name
    // stop the record.
    let mut ids: Vec<Option<String>> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for record in &data.records {
        let id = record_id(template, record);
        if let Some(id) = &id {
            *seen.entry(id.to_lowercase()).or_default() += 1;
        }
        ids.push(id);
    }

    let previous = previous_manifest(output);
    let previous_by: HashMap<(String, String), &OutputEntry> = previous
        .iter()
        .map(|entry| ((entry.record_id.clone(), entry.channel.clone()), entry))
        .collect();

    let mut outputs = Vec::new();
    let mut current: HashSet<(String, String)> = HashSet::new();
    let mut copy_used = false;
    for (record, id) in data.records.iter().zip(&ids) {
        let shown_id = id.clone().unwrap_or_else(|| format!("#{}", record.number));
        let selected = options.records.is_empty() || options.records.contains(&shown_id);
        let input_sha256 = sha256(
            serde_json::to_string(&record.values)
                .unwrap_or_default()
                .as_bytes(),
        );
        let mut record_errors = Vec::new();
        match id {
            None => record_errors.push(finding(
                Severity::Error,
                "missing-field",
                record.location.clone(),
                None,
                format!("the record has no {:?}, its id", template.record_id),
            )),
            Some(id) if seen.get(&id.to_lowercase()).copied().unwrap_or(0) > 1 => {
                record_errors.push(finding(
                    Severity::Error,
                    "duplicate-record",
                    record.location.clone(),
                    None,
                    format!("more than one record has the id {id:?} (letter case aside); none of them is drawn, so no output is mixed up"),
                ));
            }
            Some(id) if !valid_file_name(id) => record_errors.push(finding(
                Severity::Error,
                "invalid-record-id",
                record.location.clone(),
                None,
                format!(
                    "the record id {id:?} cannot be a folder name: use letters, digits, _, - and ."
                ),
            )),
            Some(_) => {}
        }
        let (filled, problems) = fill(template, record, copy);
        record_errors.extend(problems);
        for channel in template.channels.keys() {
            let key = (shown_id.clone(), channel.clone());
            current.insert(key.clone());
            let wanted =
                selected && (options.channels.is_empty() || options.channels.contains(channel));
            // An output not asked for keeps the last run's entry, which says
            // whether its inputs are still those it was drawn from.
            let skip = |key_now: Option<&str>, outputs: &mut Vec<OutputEntry>| {
                if let Some(before) = previous_by.get(&key) {
                    let mut kept = (*before).clone();
                    kept.up_to_date = Some(
                        key_now.is_some_and(|now| now == before.key)
                            && files_intact(output, before),
                    );
                    kept.status = Status::Skipped;
                    outputs.push(kept);
                }
            };
            let mut entry = OutputEntry {
                record_id: shown_id.clone(),
                channel: channel.clone(),
                status: Status::Failed,
                up_to_date: None,
                key: String::new(),
                input_sha256: input_sha256.clone(),
                files: BTreeMap::new(),
                missing_fields: Vec::new(),
                defaulted_fields: Vec::new(),
                generated_fields: Vec::new(),
                dropped: Vec::new(),
                truncated: Vec::new(),
                shrunk: Vec::new(),
                overflow: Vec::new(),
                missing_glyphs: Vec::new(),
                unresolved_assets: Vec::new(),
                assets: Vec::new(),
                formats: Vec::new(),
                diagnostics: record_errors.iter().map(Finding::from).collect(),
            };
            if has_errors(&record_errors) {
                if wanted {
                    outputs.push(entry);
                } else {
                    skip(None, &mut outputs);
                }
                continue;
            }
            let formats = channel_formats(channel);
            let instance = match instantiate(template, channel, &filled) {
                Ok(instance) => instance,
                Err(problems) => {
                    if wanted {
                        entry.diagnostics.extend(problems.iter().map(Finding::from));
                        outputs.push(entry);
                    } else {
                        skip(None, &mut outputs);
                    }
                    continue;
                }
            };
            for (name, value) in &filled.values {
                match value.source {
                    ValueSource::Default => entry.defaulted_fields.push(name.clone()),
                    ValueSource::Generated => entry.generated_fields.push(name.clone()),
                    _ => {}
                }
            }
            entry.missing_fields.clone_from(&instance.missing_fields);
            entry.dropped.clone_from(&instance.dropped);
            entry.truncated.clone_from(&instance.truncated);
            entry
                .diagnostics
                .extend(instance.diagnostics.iter().map(Finding::from));
            let pictures = Pictures {
                template: FolderAssets::new(&sources.template_folder),
                data: FolderAssets::new(&sources.data_folder),
                from_data: instance
                    .bound_assets
                    .keys()
                    .filter_map(|asset| instance.spec.assets.get(asset))
                    .map(|asset| asset.src.clone())
                    .collect(),
            };
            for (asset_id, asset) in &instance.spec.assets {
                let src = asset.src.trim();
                let (shown_src, hash) = if src.starts_with("data:") {
                    ("data:".to_owned(), Some(sha256(src.as_bytes())))
                } else {
                    (
                        src.to_owned(),
                        pictures.load(src).ok().map(|bytes| sha256(&bytes)),
                    )
                };
                entry.assets.push(AssetEntry {
                    id: asset_id.clone(),
                    src: shown_src,
                    field: instance.bound_assets.get(asset_id).cloned(),
                    resolved: hash.is_some(),
                    sha256: hash,
                });
            }
            let spec_json = instance.spec.to_json().unwrap_or_default();
            entry.key = sha256(
                json!({
                    "generator": env!("CARGO_PKG_VERSION"),
                    "formats": formats,
                    "spec": spec_json,
                    "assets": entry.assets,
                })
                .to_string()
                .as_bytes(),
            );
            if !wanted {
                skip(Some(&entry.key), &mut outputs);
                continue;
            }
            copy_used |= !entry.generated_fields.is_empty();
            if options.incremental
                && let Some(before) = previous_by.get(&key)
                && before.key == entry.key
                && matches!(
                    before.status,
                    Status::Written | Status::Unchanged | Status::Skipped
                )
                && files_intact(output, before)
            {
                let mut kept = (*before).clone();
                kept.status = Status::Unchanged;
                kept.up_to_date = None;
                kept.input_sha256 = input_sha256.clone();
                outputs.push(kept);
                continue;
            }
            match draw(
                &instance, &pictures, output, &shown_id, channel, &formats, &spec_json, &mut entry,
            ) {
                Ok(()) => entry.status = Status::Written,
                Err(problems) => {
                    entry.status = Status::Failed;
                    entry.diagnostics.extend(problems.iter().map(Finding::from));
                }
            }
            outputs.push(entry);
        }
    }
    let stale: Vec<OutputEntry> = previous
        .iter()
        .filter(|entry| !current.contains(&(entry.record_id.clone(), entry.channel.clone())))
        .cloned()
        .collect();
    let mut summary = Summary {
        records: data.records.len(),
        outputs: outputs.len(),
        ..Summary::default()
    };
    for entry in &outputs {
        match entry.status {
            Status::Written => summary.written += 1,
            Status::Unchanged => summary.unchanged += 1,
            Status::Skipped => summary.skipped += 1,
            Status::Failed => summary.failed += 1,
        }
        summary.with_findings += usize::from(entry.has_findings());
    }
    let manifest = Manifest {
        format: MANIFEST_FORMAT.into(),
        manifest_version: MANIFEST_VERSION.into(),
        generator: format!("document-svg {}", env!("CARGO_PKG_VERSION")),
        template: TemplateInfo {
            id: template.id.clone(),
            revision: template.revision.clone(),
            template_version: template.template_version.clone(),
            path: sources.template.path.clone(),
            sha256: sources.template.sha256.clone(),
        },
        data: DataInfo {
            path: sources.data.path.clone(),
            kind: sources.data_kind.name().into(),
            sha256: sources.data.sha256.clone(),
            records: data.records.len(),
            columns: data.columns.clone(),
        },
        copy: copy_used.then(|| copy.name().to_owned()),
        locale: template.locale().to_owned(),
        brand: template.brand.as_ref().map(|brand| {
            match brand.status {
                BrandStatus::Confirmed => "confirmed",
                BrandStatus::Candidate => "candidate",
            }
            .to_owned()
        }),
        fonts_required: template.fonts.clone(),
        fonts_missing,
        channels,
        capabilities: capabilities(),
        outputs,
        stale,
        diagnostics,
        summary,
    };
    let mut text = serde_json::to_string_pretty(&manifest)
        .map_err(|problem| failure("io", problem.to_string()))?;
    text.push('\n');
    write_atomically(&output.join(MANIFEST_FILE), text.as_bytes())
        .map_err(|problem| failure("io", problem.to_string()))?;
    Ok(manifest)
}

fn relative(output: &Path, path: &Path) -> String {
    path.strip_prefix(output)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Composes and exports one filled spec, and fills in the entry.
#[allow(clippy::too_many_arguments)]
fn draw(
    instance: &super::bind::Instance,
    pictures: &Pictures,
    output: &Path,
    record: &str,
    channel: &str,
    formats: &[OutputFormat],
    spec_json: &str,
    entry: &mut OutputEntry,
) -> Result<(), Vec<Diagnostic>> {
    let io = |problem: String| vec![finding(Severity::Error, "io", "", None, problem)];
    let composition = compose(
        &instance.spec,
        pictures,
        &ComposeOptions {
            allow_missing_assets: true,
            ..ComposeOptions::default()
        },
    )
    .map_err(|rejected| rejected.diagnostics)?;
    let folder = output.join(record);
    let report = export(
        &composition,
        &folder,
        &ExportOptions {
            formats: formats.to_vec(),
            stem: channel.to_owned(),
        },
    )
    .map_err(|problem| io(problem.to_string()))?;
    let spec_path = folder.join(format!("{channel}.spec.json"));
    write_atomically(&spec_path, spec_json.as_bytes())
        .map_err(|problem| io(problem.to_string()))?;

    // The export report without timings, so that the same inputs give the
    // same file, with paths relative to the output folder.
    let mut value = serde_json::to_value(&report).map_err(|problem| io(problem.to_string()))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("timings");
        object.remove("export_ms");
        object.insert(
            "sidecar".into(),
            Value::String(relative(output, Path::new(&report.sidecar))),
        );
        object.insert("spec".into(), Value::String(relative(output, &spec_path)));
        if let Some(Value::Array(items)) = object.get_mut("outputs") {
            for item in items {
                if let Some(item) = item.as_object_mut() {
                    item.remove("elapsed_ms");
                    if let Some(path) = item.get("path").and_then(Value::as_str) {
                        let path = relative(output, Path::new(path));
                        item.insert("path".into(), Value::String(path));
                    }
                }
            }
        }
    }
    let report_path = folder.join(format!("{channel}.report.json"));
    let mut text =
        serde_json::to_string_pretty(&value).map_err(|problem| io(problem.to_string()))?;
    text.push('\n');
    write_atomically(&report_path, text.as_bytes()).map_err(|problem| io(problem.to_string()))?;

    let mut files: Vec<(String, PathBuf)> = report
        .outputs
        .iter()
        .map(|item| {
            (
                item.format.extension().to_owned(),
                PathBuf::from(&item.path),
            )
        })
        .collect();
    files.push(("sidecar".into(), PathBuf::from(&report.sidecar)));
    files.push(("spec".into(), spec_path));
    files.push(("report".into(), report_path));
    for (kind, path) in files {
        let bytes = std::fs::read(&path).map_err(|problem| io(problem.to_string()))?;
        entry.files.insert(
            kind,
            FileEntry {
                path: relative(output, &path),
                sha256: sha256(&bytes),
                bytes: bytes.len() as u64,
            },
        );
    }
    entry.shrunk = report.text.shrunk.clone();
    entry.overflow = report.text.overflow.clone();
    entry.missing_glyphs = report.text.missing_glyphs.clone();
    entry.unresolved_assets = report.unresolved_assets.clone();
    for asset in &mut entry.assets {
        if report.unresolved_assets.contains(&asset.id) {
            asset.resolved = false;
        }
    }
    entry.diagnostics.extend(
        composition
            .diagnostics
            .iter()
            .filter(|diagnostic| !instance.diagnostics.contains(diagnostic))
            .map(Finding::from),
    );
    entry.formats = report
        .outputs
        .iter()
        .map(|item| FormatEntry {
            format: item.format,
            fidelity: item.fidelity.into(),
            keeps: keeps(item.format.extension()).into(),
            editable: item.editable,
            kept_as_pictures: item.kept_as_pictures.clone(),
            unsupported: item.unsupported.clone(),
            warnings: item.warnings.clone(),
        })
        .collect();
    Ok(())
}
