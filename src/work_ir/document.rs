//! The SVG a plan is made from, as the SDK and as work see it.

use std::path::Path;

use super::source::{self, WorkSvg};
use crate::error::{Error, Result};
use crate::ir::Matrix;
use crate::sdk::{DocumentManifest, ElementIndex, IndexOptions};

/// Largest SVG read for work, in bytes.
pub const MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;

/// An SVG drawing with its manifest, element index and page SVG (the SDK's
/// view: element ids, the source and display revisions) and its shapes
/// with their curves (work's view).
#[derive(Clone, Debug)]
pub struct WorkDocument {
    pub manifest: DocumentManifest,
    pub index: ElementIndex,
    /// The page as docsvg draws it: what an overlay is drawn over.
    pub page_svg: String,
    /// `document_svg::sdk::display_revision` of the manifest and index.
    pub display_revision: String,
    /// SVG user units to page points.
    pub user_to_page: Matrix,
    pub(crate) svg: WorkSvg,
}

impl WorkDocument {
    /// Reads an SVG (or SVGZ) file.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, is not SVG, or does not parse.
    pub fn open(path: &Path, document_id: Option<String>) -> Result<Self> {
        let format = crate::SourceFormat::detect(path)?;
        if format != crate::SourceFormat::Svg {
            return Err(Error::Unsupported(format!(
                "work plans are made from SVG; {} is {format}: convert it to SVG first",
                path.display()
            )));
        }
        let bytes = crate::convert::read_limited_file(path, MAX_SVG_BYTES, "SVG")?;
        let bytes = if crate::svgz::is_compressed(&bytes) {
            crate::svgz::decompress(&bytes, MAX_SVG_BYTES)?
        } else {
            bytes
        };
        let text = String::from_utf8(bytes)
            .map_err(|problem| Error::InvalidInput(format!("SVG is not UTF-8: {problem}")))?;
        let convert = crate::ConvertOptions::default();
        let indexed = crate::sdk::index_path(
            path,
            &convert,
            IndexOptions {
                document_id,
                include_svg: true,
                ..IndexOptions::default()
            },
        )?;
        let indexes = indexed.indexes();
        let display_revision = crate::sdk::display_revision(&indexed.manifest, &indexes)
            .map_err(Error::InvalidInput)?;
        let page = indexed
            .pages
            .first()
            .ok_or_else(|| Error::InvalidInput("the SVG has no page".into()))?;
        let page_manifest = &indexed.manifest.pages[0];
        let user_to_page = page_manifest
            .source_space
            .as_ref()
            .map_or(crate::ir::IDENTITY, |space| space.to_page);
        let mut svg = source::read(&text, &page_manifest.page_id)?;
        source::check_against_index(&mut svg, &page.elements, user_to_page);
        Ok(Self {
            index: page.elements.clone(),
            page_svg: page.svg.clone().unwrap_or_default(),
            manifest: indexed.manifest.clone(),
            display_revision,
            user_to_page,
            svg,
        })
    }

    /// The page id the plan names (`page-0001`).
    #[must_use]
    pub fn page_id(&self) -> &str {
        &self.index.page_id
    }

    /// Notes on elements whose element-index id could not be confirmed.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.svg.warnings
    }
}
