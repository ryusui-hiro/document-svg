//! Responsive web pages built from the structure of a document.
//!
//! [`generate`] converts one page of a document (PDF, PPTX, DOCX and every
//! other input [`crate::convert_path`] reads) and writes a project folder:
//!
//! - `index.html`: native, script-free HTML. Text is headings, paragraphs
//!   and lists; pictures and drawings are figures; links are `<a href>`
//!   with their text as accessible name.
//! - `styles.css`: mobile first. Every row of the page is one column on a
//!   narrow screen and splits into the columns of the source where each has
//!   room; large text shrinks between the narrowest and widest checked
//!   width. This is reflow, not a scaled picture of the page.
//! - `assets/`: the source's own pictures, and its drawings (logos,
//!   diagrams) as SVG with the clips, masks, patterns, gradients and
//!   transforms they use.
//! - `web.json`: the [`WebProject`] record described by
//!   `schemas/web-page-1.0.schema.json`: the scene manifest of the page
//!   ([`SceneManifest`]: every text line, shape, picture and group with its
//!   box, colours and fonts, and what is missing, estimated or
//!   approximate), the structured page ([`WebPage`]), the behaviour
//!   specification it was given, the assets with their dependencies, fonts,
//!   source references, components used, what is unresolved, the layout at
//!   each checked width, and the check of the code against the page.
//!
//! What the appearance cannot say (where a button goes, what a form sends,
//! a picture's text alternative) comes from a [`BehaviorSpec`]. A
//! button-like part without one is shown as text and listed in
//! [`WebPage::unimplemented`], never drawn as a working control.
//!
//! Code generation sits behind [`WebAdapter`]: [`HtmlCssAdapter`] is the
//! built-in one, and a React, Vue or language-model adapter takes the same
//! [`AdapterInput`]. [`FakeGenerationAdapter`] returns fixed files, which is
//! how tests and CI exercise an outside generator without calling one.
//! [`validate`] checks any adapter's code against the page. Nothing here
//! runs scripts of the document or of generated code, or fetches anything.

mod assets;
mod html;
mod layout;
mod scene;
mod structure;
pub mod types;
mod validate;

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::ConvertOptions;
use crate::error::{Error, Result};
use crate::ir::Page;

pub use html::HtmlCssAdapter;
pub use types::*;
pub use validate::validate;

/// The widths, in CSS pixels, a page is laid out and checked at when none
/// are given: a phone and a desktop window.
pub const DEFAULT_WIDTHS: [u32; 2] = [375, 1280];

/// Options for [`generate`] and [`build`].
#[derive(Clone, Debug)]
pub struct WebOptions {
    /// Viewport widths in CSS pixels to lay out and check the page at; at
    /// least one, each from 200 to 4000. Large text scales between the
    /// narrowest and the widest.
    pub widths: Vec<u32>,
    /// The page of the document to use, from 1.
    pub page: usize,
    /// BCP 47 language of the text; detected from its script when `None`.
    pub lang: Option<String>,
    /// The page title; the document's title or the first heading otherwise.
    pub title: Option<String>,
    pub behavior: BehaviorSpec,
    /// How the document is read.
    pub convert: ConvertOptions,
}

impl Default for WebOptions {
    fn default() -> Self {
        Self {
            widths: DEFAULT_WIDTHS.to_vec(),
            page: 1,
            lang: None,
            title: None,
            behavior: BehaviorSpec::default(),
            convert: ConvertOptions::default(),
        }
    }
}

/// What an adapter is given to write code from.
pub struct AdapterInput<'a> {
    pub page: &'a WebPage,
    pub manifest: &'a SceneManifest,
    /// The assets, already written to the paths they name.
    pub assets: &'a [AssetRecord],
    pub viewports: &'a [u32],
    pub source: &'a SourceInfo,
    pub behavior: &'a BehaviorSpec,
}

/// One file an adapter wrote, by its path inside the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedFile {
    pub path: String,
    pub contents: Vec<u8>,
}

/// What an adapter returns: its files, the entry `index.html` among them,
/// and the kinds of component it used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Generated {
    pub files: Vec<GeneratedFile>,
    pub components: Vec<String>,
}

/// Writes the code of a project from the structured page. Assets and
/// `web.json` are written by this module, not by the adapter.
pub trait WebAdapter {
    /// A short name recorded in `web.json`, such as `html-css`.
    fn name(&self) -> &str;
    fn generate(&self, input: &AdapterInput<'_>) -> Result<Generated>;
}

/// An adapter that returns the files it was made with, whatever the input:
/// a stand-in for an outside generator, such as a language model, in tests
/// and CI. Its answer goes through the same checks as any other.
#[derive(Clone, Debug, Default)]
pub struct FakeGenerationAdapter {
    pub name: String,
    pub files: Vec<GeneratedFile>,
    pub components: Vec<String>,
}

impl WebAdapter for FakeGenerationAdapter {
    fn name(&self) -> &str {
        if self.name.is_empty() {
            "fake"
        } else {
            &self.name
        }
    }

    fn generate(&self, _input: &AdapterInput<'_>) -> Result<Generated> {
        Ok(Generated {
            files: self.files.clone(),
            components: self.components.clone(),
        })
    }
}

/// The structured page, its manifest and its assets, before any code is
/// written.
#[derive(Clone, Debug)]
pub struct WebBuild {
    pub source: SourceInfo,
    pub viewports: Vec<u32>,
    pub manifest: SceneManifest,
    pub page: WebPage,
    pub behavior: BehaviorSpec,
    /// Asset records and their bytes.
    pub assets: Vec<(AssetRecord, Vec<u8>)>,
    pub fonts: Vec<FontRecord>,
    pub sources: Vec<SourceReference>,
    pub unresolved: Vec<Unresolved>,
    pub layouts: Vec<ViewportLayout>,
    pub warnings: Vec<String>,
}

/// A generated project: its record and every file, assets included.
#[derive(Clone, Debug)]
pub struct WebOutput {
    pub project: WebProject,
    pub files: Vec<GeneratedFile>,
}

/// Converts page `options.page` of `input` and writes the project into
/// `output`, which must not exist or be empty, with [`HtmlCssAdapter`].
pub fn generate(input: &Path, output: &Path, options: &WebOptions) -> Result<WebProject> {
    generate_with(&HtmlCssAdapter, input, output, options)
}

/// [`generate`] with another adapter.
pub fn generate_with(
    adapter: &dyn WebAdapter,
    input: &Path,
    output: &Path,
    options: &WebOptions,
) -> Result<WebProject> {
    check_output(output)?;
    let built = build_from_path(input, options)?;
    let rendered = render(&built, adapter)?;
    write_project(output, &rendered)?;
    Ok(rendered.project)
}

/// Reads page `options.page` of `input` and builds the structured page.
pub fn build_from_path(input: &Path, options: &WebOptions) -> Result<WebBuild> {
    check_options(options)?;
    let converted = crate::convert::convert_path_to_pages(input, &options.convert)?;
    let page_count = converted.pages.len();
    let Some(page) = converted.pages.get(options.page - 1) else {
        return Err(Error::InvalidInput(format!(
            "the document has {page_count} page(s); page {} was asked for",
            options.page
        )));
    };
    let bytes = fs::read(input)?;
    let source = SourceInfo {
        file: input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        format: converted.source_format.to_string(),
        sha256: assets::hex(&Sha256::digest(&bytes)),
        page: options.page,
        page_count,
    };
    let mut built = build(page, source, options)?;
    if page_count > 1 {
        built.warnings.push(format!(
            "the document has {page_count} pages; only page {} was used",
            options.page
        ));
    }
    for warning in converted.warnings {
        if !built.warnings.contains(&warning) {
            built.warnings.push(warning);
        }
    }
    Ok(built)
}

/// Builds the structured page from one page of the page model.
pub fn build(page: &Page, source: SourceInfo, options: &WebOptions) -> Result<WebBuild> {
    check_options(options)?;
    let mut viewports = options.widths.clone();
    viewports.sort_unstable();
    viewports.dedup();
    let leaves = scene::leaves(page);
    let mut manifest = scene::manifest(page, &leaves);
    let fallback_title = Path::new(&source.file)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Page".into());
    let analysis = structure::analyze(
        page,
        &leaves,
        &structure::StructureOptions {
            title: options.title.as_deref(),
            lang: options.lang.as_deref(),
            fallback_title: &fallback_title,
            behavior: &options.behavior,
        },
    );
    manifest.background = analysis.background.clone();
    manifest.links = analysis.links.clone();
    let leaf_list = &leaves;
    let asset_of = analysis
        .figures
        .iter()
        .flat_map(|figure| {
            figure
                .leaves
                .iter()
                .map(move |&leaf| (leaf_list[leaf].id().to_owned(), figure.id.clone()))
        })
        .collect::<HashMap<_, _>>();
    for item in &mut manifest.items {
        if let Some((role, used_by)) = analysis.roles.get(&item.id) {
            item.role = *role;
            item.used_by.clone_from(used_by);
        }
        if let Some(figure) = asset_of.get(&item.id) {
            if item.role != ItemRole::FigureText {
                item.role = ItemRole::Figure;
            }
            item.used_by = Some(figure.clone());
        }
        if let (Some(text), Some(level)) = (&mut item.text, analysis.heading_levels.get(&item.id)) {
            text.heading_level = Some(*level);
        }
    }
    let titles = structure::page_blocks(&analysis.page)
        .filter_map(|block| match block {
            Block::Figure { id, alt, .. } => Some((id.clone(), alt.clone())),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    let missing_figures = structure::page_blocks(&analysis.page)
        .filter_map(|block| match block {
            Block::Figure {
                id,
                certainty: Certainty::Missing,
                ..
            } => Some(id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut page_structure = analysis.page;
    let figures = analysis
        .figures
        .into_iter()
        .filter(|figure| {
            !missing_figures.contains(&figure.id)
                || figure
                    .leaves
                    .iter()
                    .any(|&leaf| matches!(leaves[leaf].node, crate::ir::Node::Path { .. }))
        })
        .collect::<Vec<_>>();
    // A figure that is only a picture in another file has no asset.
    for block in structure::page_blocks_mut(&mut page_structure) {
        if let Block::Figure { id, asset, .. } = block
            && !figures.iter().any(|figure| figure.id == *id)
        {
            asset.clear();
        }
    }
    let written = assets::write_assets(page, &leaves, &figures, &titles)?;
    let mut unresolved = analysis.unresolved;
    let mut warnings = analysis.warnings;
    for item in &manifest.missing {
        unresolved.push(Unresolved {
            kind: if item.kind == "reader" {
                "source".into()
            } else {
                "asset".into()
            },
            target: item
                .item
                .clone()
                .or_else(|| (!item.reference.is_empty()).then(|| item.reference.clone()))
                .unwrap_or_else(|| format!("page {}", page.number)),
            message: item.message.clone(),
        });
    }
    for asset in &written {
        for missing in &asset.record.missing {
            warnings.push(format!(
                "{} needs {missing}, which the page does not define; it is drawn without it",
                asset.record.path
            ));
        }
    }
    let fonts = font_records(&manifest, &page_structure);
    let sources = source_references(&page_structure, &leaves, page.number);
    let narrow = viewports.first().copied().unwrap_or(DEFAULT_WIDTHS[0]);
    let wide = viewports.last().copied().unwrap_or(DEFAULT_WIDTHS[1]);
    let layouts = viewports
        .iter()
        .map(|&width| layout::layout(&page_structure, width, narrow, wide))
        .collect();
    for warning in &page.warnings {
        if !warnings.contains(warning) {
            warnings.push(warning.clone());
        }
    }
    Ok(WebBuild {
        source,
        viewports,
        manifest,
        page: page_structure,
        behavior: options.behavior.clone(),
        assets: written
            .into_iter()
            .map(|asset| (asset.record, asset.bytes))
            .collect(),
        fonts,
        sources,
        unresolved,
        layouts,
        warnings,
    })
}

/// Writes the code with `adapter`, checks it against the page, and gives
/// the project with every file. Nothing is written to disk.
pub fn render(built: &WebBuild, adapter: &dyn WebAdapter) -> Result<WebOutput> {
    let records = built
        .assets
        .iter()
        .map(|(record, _)| record.clone())
        .collect::<Vec<_>>();
    let generated = adapter.generate(&AdapterInput {
        page: &built.page,
        manifest: &built.manifest,
        assets: &records,
        viewports: &built.viewports,
        source: &built.source,
        behavior: &built.behavior,
    })?;
    for file in &generated.files {
        check_project_path(&file.path)?;
        if file.path == "web.json" || records.iter().any(|record| record.path == file.path) {
            return Err(Error::InvalidInput(format!(
                "adapter {} wrote {}, which the project keeps for itself",
                adapter.name(),
                file.path
            )));
        }
    }
    let asset_paths = records
        .iter()
        .map(|record| record.path.clone())
        .collect::<Vec<_>>();
    let validation = validate(
        &built.page,
        &generated.files,
        &asset_paths,
        built
            .viewports
            .first()
            .copied()
            .unwrap_or(DEFAULT_WIDTHS[0]),
    );
    let mut files = generated.files.clone();
    files.extend(built.assets.iter().map(|(record, bytes)| GeneratedFile {
        path: record.path.clone(),
        contents: bytes.clone(),
    }));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut unresolved = built.unresolved.clone();
    for font in &built.fonts {
        unresolved.push(Unresolved {
            kind: "font".into(),
            target: font.family.clone(),
            message: format!(
                "{} is named but not packaged; the page falls back to {}",
                font.family, font.css_stack
            ),
        });
    }
    let project = WebProject {
        schema: SCHEMA.into(),
        generator: GeneratorInfo {
            name: "document-svg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            adapter: adapter.name().into(),
        },
        source: built.source.clone(),
        viewports: built.viewports.clone(),
        manifest: built.manifest.clone(),
        page: built.page.clone(),
        behavior: built.behavior.clone(),
        project: ProjectRecord {
            entry: "index.html".into(),
            files: files.iter().map(|file| file.path.clone()).collect(),
            assets: records,
            fonts: built.fonts.clone(),
            sources: built.sources.clone(),
            components: generated.components,
            unresolved,
            layouts: built.layouts.clone(),
        },
        validation,
        warnings: built.warnings.clone(),
    };
    Ok(WebOutput { project, files })
}

/// Writes every file and `web.json` into `output`, which must not exist or
/// be empty.
pub fn write_project(output: &Path, rendered: &WebOutput) -> Result<()> {
    check_output(output)?;
    fs::create_dir_all(output)?;
    for file in &rendered.files {
        check_project_path(&file.path)?;
        let path = output.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, &file.contents)?;
    }
    let mut json = serde_json::to_vec_pretty(&rendered.project)?;
    json.push(b'\n');
    fs::write(output.join("web.json"), json)?;
    Ok(())
}

/// Checks the code in `candidate` (a folder with `index.html`, its style
/// sheets and the project's `assets/`) against a project record, such as
/// the `web.json` of [`generate`]. Use it to score what another generator
/// or a model wrote for the same page.
pub fn validate_folder(candidate: &Path, project: &WebProject) -> Result<Validation> {
    let mut files = Vec::new();
    let mut stack = vec![candidate.to_path_buf()];
    let mut total = 0u64;
    while let Some(folder) = stack.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
                continue;
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(candidate)
                .map_err(|_| Error::InvalidInput("file outside the folder".into()))?
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let wanted = relative.ends_with(".html")
                || relative.ends_with(".css")
                || relative.ends_with(".js")
                || relative.ends_with(".mjs");
            total += entry.metadata()?.len();
            if total > 64 * 1024 * 1024 {
                return Err(Error::LimitExceeded(
                    "the folder holds more than 64 MiB".into(),
                ));
            }
            files.push(GeneratedFile {
                contents: if wanted { fs::read(&path)? } else { Vec::new() },
                path: relative,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let assets = files
        .iter()
        .map(|file| file.path.clone())
        .filter(|path| path.starts_with("assets/"))
        .collect::<Vec<_>>();
    let code = files
        .into_iter()
        .filter(|file| !file.path.starts_with("assets/"))
        .collect::<Vec<_>>();
    Ok(validate(
        &project.page,
        &code,
        &assets,
        project
            .viewports
            .first()
            .copied()
            .unwrap_or(DEFAULT_WIDTHS[0]),
    ))
}

fn check_options(options: &WebOptions) -> Result<()> {
    if options.page == 0 {
        return Err(Error::InvalidInput("pages are numbered from 1".into()));
    }
    if options.widths.is_empty() {
        return Err(Error::InvalidInput("give at least one width".into()));
    }
    if let Some(width) = options
        .widths
        .iter()
        .find(|width| !(200..=4000).contains(*width))
    {
        return Err(Error::InvalidInput(format!(
            "width {width} is outside 200 to 4000 CSS pixels"
        )));
    }
    if options.widths.len() > 8 {
        return Err(Error::InvalidInput("give at most 8 widths".into()));
    }
    Ok(())
}

fn check_output(output: &Path) -> Result<()> {
    match fs::symlink_metadata(output) {
        Ok(metadata) => {
            if !metadata.is_dir() || fs::read_dir(output)?.next().is_some() {
                return Err(Error::InvalidInput("output directory must be empty".into()));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// A relative path inside the project, in `/` form, without `..`.
fn check_project_path(path: &str) -> Result<()> {
    let ok = !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidInput(format!(
            "{path:?} is not a relative path inside the project"
        )))
    }
}

fn font_records(manifest: &SceneManifest, page: &WebPage) -> Vec<FontRecord> {
    let mut out = Vec::new();
    for font in &manifest.fonts {
        if font.family.is_empty() {
            continue;
        }
        let mut roles = Vec::new();
        for item in &manifest.items {
            if let Some(text) = &item.text
                && text.font_family == font.family
            {
                let role = match item.role {
                    ItemRole::Heading => "heading",
                    ItemRole::Link => "link",
                    ItemRole::Action => "action",
                    ItemRole::FigureText => "figure",
                    _ => "body",
                };
                if !roles.iter().any(|existing| existing == role) {
                    roles.push(role.to_owned());
                }
            }
        }
        roles.sort();
        out.push(FontRecord {
            family: font.family.clone(),
            css_stack: if page.theme.font_family.starts_with(&font.family)
                || page
                    .theme
                    .font_family
                    .starts_with(&format!("\"{}\"", font.family))
            {
                page.theme.font_family.clone()
            } else {
                structure::css_font_stack(&font.family)
            },
            roles,
            packaged: false,
        });
    }
    out
}

fn source_references(
    page: &WebPage,
    leaves: &[scene::Leaf<'_>],
    number: usize,
) -> Vec<SourceReference> {
    let sources = leaves
        .iter()
        .map(|leaf| (leaf.id().to_owned(), leaf.meta().source_id.clone()))
        .collect::<HashMap<_, _>>();
    structure::page_blocks(page)
        .map(|block| {
            let mut source_ids = Vec::new();
            for item in block.items() {
                if let Some(source) = sources.get(item)
                    && !source.is_empty()
                    && !source_ids.contains(source)
                {
                    source_ids.push(source.clone());
                }
            }
            SourceReference {
                element: block.id().to_owned(),
                page: number,
                items: block.items().to_vec(),
                source_ids,
            }
        })
        .collect()
}
