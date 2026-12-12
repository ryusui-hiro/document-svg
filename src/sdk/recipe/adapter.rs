//! The document a recipe reads, behind a trait.
//!
//! The engine never opens files or calls a converter itself: it asks a
//! [`DocumentAdapter`] for the document's identity and its text elements.
//! [`IndexedAdapter`] is the adapter over a manifest and element indexes
//! from [`crate::sdk::index_path`]; an application with its own document
//! model implements the trait over that instead.

use serde::{Deserialize, Serialize};

use crate::sdk::geometry::Rect;
use crate::sdk::locator::SourceLocator;
use crate::sdk::manifest::{DocumentManifest, ElementIndex, NodeType};

/// Which document, which revision of it, and how it was drawn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentIdentity {
    pub document_id: String,
    /// The source revision.
    pub source_sha256: String,
    /// The display revision: element ids and geometry are only comparable
    /// within one rendition.
    pub rendition_id: String,
    pub source_format: String,
}

/// One piece of text on a page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextItem {
    pub page_id: String,
    pub page_number: usize,
    pub element_id: String,
    pub text: String,
    /// In page points, top-left origin, y down. Text boxes may be
    /// estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<SourceLocator>,
    /// `[start, end)` in the page text, in code points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<[usize; 2]>,
}

/// One page's size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    pub page_id: String,
    pub number: usize,
    pub width: f64,
    pub height: f64,
}

/// What the engine needs of a document.
pub trait DocumentAdapter {
    fn identity(&self) -> DocumentIdentity;
    fn pages(&self) -> Vec<PageInfo>;
    /// Every text element, page by page in paint order.
    fn text_items(&self) -> Vec<TextItem>;
    /// The page's text, for the words around a quote. `None` when the
    /// adapter has none.
    fn page_text(&self, _page_id: &str) -> Option<String> {
        None
    }
    /// False when the source format records no id that names one element
    /// (PDF records resource names, not objects).
    fn source_ids_identify_elements(&self) -> bool {
        false
    }
}

/// The adapter over a manifest and its element indexes.
pub struct IndexedAdapter<'a> {
    pub manifest: &'a DocumentManifest,
    pub indexes: &'a [ElementIndex],
}

impl<'a> IndexedAdapter<'a> {
    #[must_use]
    pub fn new(manifest: &'a DocumentManifest, indexes: &'a [ElementIndex]) -> Self {
        Self { manifest, indexes }
    }
}

impl DocumentAdapter for IndexedAdapter<'_> {
    fn identity(&self) -> DocumentIdentity {
        DocumentIdentity {
            document_id: self.manifest.document_id.clone(),
            source_sha256: self.manifest.source_sha256.clone(),
            rendition_id: self.manifest.rendition_id.clone(),
            source_format: self.manifest.source_format.clone(),
        }
    }

    fn pages(&self) -> Vec<PageInfo> {
        self.manifest
            .pages
            .iter()
            .map(|page| PageInfo {
                page_id: page.page_id.clone(),
                number: page.number,
                width: page.width,
                height: page.height,
            })
            .collect()
    }

    fn text_items(&self) -> Vec<TextItem> {
        let mut items = Vec::new();
        for page in &self.manifest.pages {
            let Some(index) = self
                .indexes
                .iter()
                .find(|index| index.page_id == page.page_id)
            else {
                continue;
            };
            for element in &index.elements {
                let Some(text) = element.text.as_deref() else {
                    continue;
                };
                if element.node_type != NodeType::Text || !element.visible || text.trim().is_empty()
                {
                    continue;
                }
                items.push(TextItem {
                    page_id: page.page_id.clone(),
                    page_number: page.number,
                    element_id: element.element_id.clone(),
                    text: text.to_string(),
                    bbox: element.bbox,
                    font_size: element.font_size,
                    source_id: element.source_id.clone(),
                    locator: element.locator.clone(),
                    text_range: element.text_range,
                });
            }
        }
        items
    }

    fn page_text(&self, page_id: &str) -> Option<String> {
        self.indexes
            .iter()
            .find(|index| index.page_id == page_id)
            .map(|index| index.text.clone())
    }

    fn source_ids_identify_elements(&self) -> bool {
        crate::sdk::locator::identifies_element(&self.manifest.source_format, "x")
    }
}
