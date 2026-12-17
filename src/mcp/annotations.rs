//! The annotation tools: `index_document`, `validate_annotations`,
//! `resolve_annotations`, `hit_test`, `draw_annotations` and
//! `reanchor_annotations`, with their schemas next to the code that serves
//! them. The sidecar and document helpers here are shared with the
//! answer-checking tools in `mcp.rs`.

use base64::Engine;
use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, Server};

impl Server {
    /// The sidecar given as `annotations` (an object or JSON text) or
    /// `annotations_path`.
    pub(super) fn sidecar(&self, arguments: &Value) -> Result<Value, String> {
        match (
            &arguments["annotations"],
            arguments["annotations_path"].as_str(),
        ) {
            (Value::Object(_), _) => Ok(arguments["annotations"].clone()),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("annotations is not JSON: {problem}")),
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes =
                    crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, "annotations")
                        .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{}: {problem}", path.display()))
            }
            _ => Err("give annotations (the sidecar JSON) or annotations_path".into()),
        }
    }

    /// The document at `key`, indexed under the id given, the sidecar's,
    /// or the default.
    pub(super) fn indexed(
        &self,
        arguments: &Value,
        key: &str,
        sidecar: Option<&Value>,
        include_svg: bool,
    ) -> Result<crate::sdk::IndexedDocument, String> {
        let input = self.allowed(arguments[key].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let document_id = arguments["document_id"]
            .as_str()
            .or_else(|| sidecar.and_then(|value| value["documentId"].as_str()))
            .map(str::to_string);
        crate::sdk::index_path(
            &input,
            &self.options.convert,
            crate::sdk::IndexOptions {
                document_id,
                include_svg,
                ..crate::sdk::IndexOptions::default()
            },
        )
        .map_err(|problem| format!("could not index {}: {problem}", input.display()))
    }

    pub(super) fn annotation_set(sidecar: Value) -> Result<crate::sdk::AnnotationSet, String> {
        serde_json::from_value(sidecar).map_err(|problem| {
            format!("not an annotation sidecar ({problem}); validate_annotations says why")
        })
    }

    pub(super) fn index_document(&self, arguments: &Value) -> Result<Value, String> {
        let document = self.indexed(arguments, "input", None, false)?;
        let mut text = format!(
            "{} page(s) of {} ({}); coordinates are page points from the top left, y down.\n{}",
            document.manifest.page_count,
            document.manifest.source_name,
            document.manifest.source_format,
            serde_json::to_string_pretty(&document.manifest).unwrap_or_default()
        );
        if let Some(page) = arguments["page"].as_str().map(str::to_string).or_else(|| {
            arguments["page"]
                .as_u64()
                .map(|number| crate::sdk::manifest::page_id(number as usize))
        }) {
            let page_index = document
                .pages
                .iter()
                .find(|indexed| indexed.elements.page_id == page)
                .ok_or_else(|| format!("the document has no page {page}"))?;
            let limit = arguments["max_elements"]
                .as_u64()
                .unwrap_or(300)
                .clamp(1, 20_000) as usize;
            let mut elements = page_index.elements.clone();
            let total = elements.elements.len();
            if total > limit {
                elements.elements.truncate(limit);
                elements.truncated = true;
            }
            text.push_str(&format!(
                "\n\nElement index of {page}: {} of {total} element(s).\n{}",
                elements.elements.len(),
                serde_json::to_string(&elements).unwrap_or_default()
            ));
        }
        Ok(json!([{"type": "text", "text": text}]))
    }

    pub(super) fn validate_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = match arguments["input"].as_str() {
            Some(_) => Some(self.indexed(arguments, "input", Some(&sidecar), false)?),
            None => None,
        };
        let indexes = document
            .as_ref()
            .map(crate::sdk::IndexedDocument::indexes)
            .unwrap_or_default();
        let report = crate::sdk::validate(
            &sidecar,
            document.as_ref().map(|document| &document.manifest),
            &indexes,
        );
        Ok(json!([{"type": "text", "text": format!(
            "{} annotation(s): {} error(s), {} warning(s){}.\n{}",
            report.annotations,
            report.errors,
            report.warnings,
            if document.is_none() { "; give input to check the targets exist" } else { "" },
            serde_json::to_string_pretty(&report).unwrap_or_default()
        )}]))
    }

    pub(super) fn resolve_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = self.indexed(arguments, "input", Some(&sidecar), false)?;
        let set = Self::annotation_set(sidecar)?;
        let resolutions = crate::sdk::resolve_all(&set, &document.manifest, &document.indexes());
        let resolved = resolutions
            .iter()
            .filter(|resolution| resolution.status == crate::sdk::ResolutionStatus::Resolved)
            .count();
        Ok(json!([{"type": "text", "text": format!(
            "{resolved} of {} annotation(s) resolved; boxes are page points.\n{}",
            resolutions.len(),
            serde_json::to_string_pretty(&resolutions).unwrap_or_default()
        )}]))
    }

    pub(super) fn hit_test(&self, arguments: &Value) -> Result<Value, String> {
        let document = self.indexed(arguments, "input", None, false)?;
        let page = arguments["page"].as_str().unwrap_or("page-0001");
        let manifest_page = document
            .manifest
            .page(page)
            .ok_or_else(|| format!("the document has no page {page}"))?;
        let index = &document
            .pages
            .iter()
            .find(|indexed| indexed.elements.page_id == page)
            .ok_or_else(|| format!("the document has no page {page}"))?
            .elements;
        let (Some(x), Some(y)) = (arguments["x"].as_f64(), arguments["y"].as_f64()) else {
            return Err("x and y are required".into());
        };
        let space: crate::sdk::CoordinateSpace =
            serde_json::from_value(arguments.get("space").cloned().unwrap_or(json!("page-pt")))
                .map_err(|problem| format!("space: {problem}"))?;
        let viewport: Option<crate::sdk::Viewport> = match arguments.get("viewport") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|problem| format!("viewport: {problem}"))?,
            ),
        };
        let matrix = crate::sdk::space_to_page(manifest_page, space, viewport.as_ref())?;
        let at = crate::sdk::geometry::apply(matrix, [x, y]);
        let hits = crate::sdk::hit_test(index, at, &crate::sdk::HitTestOptions::default());
        Ok(json!([{"type": "text", "text": format!(
            "{} element(s) at {:.2}, {:.2} pt on {page}, topmost first.\n{}",
            hits.len(),
            at[0],
            at[1],
            serde_json::to_string_pretty(&hits).unwrap_or_default()
        )}]))
    }

    pub(super) fn draw_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let document = self.indexed(arguments, "input", Some(&sidecar), true)?;
        let set = Self::annotation_set(sidecar)?;
        let page = arguments["page"].as_str().unwrap_or("page-0001");
        let position = document
            .manifest
            .pages
            .iter()
            .position(|candidate| candidate.page_id == page)
            .ok_or_else(|| format!("the document has no page {page}"))?;
        let indexes = document.indexes();
        let resolutions = crate::sdk::resolve_all(&set, &document.manifest, &indexes);
        let annotations: Vec<_> = set.annotations.iter().collect();
        let page_svg = document.pages[position].svg.clone().unwrap_or_default();
        let composed = crate::sdk::compose(
            &document.manifest.pages[position],
            page_svg.as_bytes(),
            &annotations,
            &resolutions,
            &crate::sdk::OverlayOptions::default(),
        );
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("overlay.svg");
        let png = folder.path().join("overlay.png");
        std::fs::write(&svg, &composed).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the overlay: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        let on_page: Vec<_> = resolutions
            .iter()
            .filter(|resolution| resolution.page_id == page)
            .collect();
        let drawn = on_page
            .iter()
            .filter(|resolution| resolution.status == crate::sdk::ResolutionStatus::Resolved)
            .count();
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": format!(
                "{page} with {drawn} of {} annotation(s) drawn over it: manual in blue, model proposals in amber, undecided ones dashed. Unresolved annotations are not drawn; resolve_annotations says why.",
                on_page.len()
            )}
        ]))
    }

    pub(super) fn reanchor_annotations(&self, arguments: &Value) -> Result<Value, String> {
        let sidecar = self.sidecar(arguments)?;
        let before = self.indexed(arguments, "before", Some(&sidecar), false)?;
        let after = self.indexed(arguments, "after", Some(&sidecar), false)?;
        let set = Self::annotation_set(sidecar)?;
        let results = crate::sdk::reanchor_all(
            &set,
            (&before.manifest, &before.indexes()),
            (&after.manifest, &after.indexes()),
        );
        let count = |status: crate::sdk::ResolutionStatus| {
            results
                .iter()
                .filter(|result| result.status == status)
                .count()
        };
        Ok(json!([{"type": "text", "text": format!(
            "{} resolved, {} orphaned, {} ambiguous of {}. Resolved annotations come back retargeted to the new revision; orphaned and ambiguous ones need a person.\n{}",
            count(crate::sdk::ResolutionStatus::Resolved),
            count(crate::sdk::ResolutionStatus::Orphaned),
            count(crate::sdk::ResolutionStatus::Ambiguous),
            results.len(),
            serde_json::to_string_pretty(&results).unwrap_or_default()
        )}]))
    }
}

/// The schemas of the annotation tools, listed after library_search.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    let list = json!([
        {
            "name": "index_document",
            "title": "Describe a document for anchoring",
            "description": "Convert a file and return its manifest: source SHA-256, converter version and options digest, each page's size, viewBox and the matrices between page points, normalized 0..1, SVG user units and the source's own space, warnings, and which source references (cell ids, shape names, sheet cells) exist. With page, also that page's element index: stable element ids, parents, paint order, roles, source ids, boxes in page points and text. Point annotations at element ids or page points from here.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document."},
                    "page": {"type": ["string", "integer"], "description": "page-0001 or 1: include its element index."},
                    "max_elements": {"type": "integer", "minimum": 1, "maximum": 20000, "description": "Most elements returned. Default 300."},
                    "document_id": {"type": "string", "description": "Document id to record. Default: doc- and the start of the source hash."}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "validate_annotations",
            "title": "Check an annotation sidecar",
            "description": "Check annotations (schema 1.0 sidecar JSON) and, with input, that their document, pages, element ids, text ranges and regions exist. Every bad annotation is reported, not only the first. No model is used.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "annotations": {"type": ["object", "string"], "description": "The sidecar JSON."},
                    "annotations_path": {"type": "string", "description": "Or a path to it."},
                    "input": {"type": "string", "description": "The document the annotations are on."},
                    "document_id": {"type": "string"}
                }
            },
            "annotations": read_only
        },
        {
            "name": "resolve_annotations",
            "title": "Find annotations on their pages",
            "description": "Resolve each annotation's selectors on the document: its box in page points and the elements it covers, or why it is orphaned (not found), ambiguous (found in several places, or its alternative selectors disagree) or stale (made on another revision).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "hit_test",
            "title": "What is at a point",
            "description": "The elements under a point of a page, topmost first, with their ids, roles, source ids, boxes and text. The point is in page points unless space says normalized (0..1), svg-user, source, or pixel (give the viewport: the CSS size of the rendered page and devicePixelRatio).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string"},
                    "page": {"type": "string", "description": "Default page-0001."},
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "space": {"type": "string", "enum": ["page-pt", "normalized", "svg-user", "pixel", "source"]},
                    "viewport": {"type": "object", "properties": {"width": {"type": "number"}, "height": {"type": "number"}, "devicePixelRatio": {"type": "number"}}}
                },
                "required": ["input", "x", "y"]
            },
            "annotations": read_only
        },
        {
            "name": "draw_annotations",
            "title": "Draw annotations over a page",
            "description": "Draw a page with its resolved annotations over it as a PNG, to see whether they sit where they should. The page itself is not changed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string"},
                    "page": {"type": "string", "description": "Default page-0001."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["input"]
            },
            "annotations": read_only
        },
        {
            "name": "reanchor_annotations",
            "title": "Carry annotations to a new revision",
            "description": "Carry annotations made on one revision of a document to another by source ids, element ids, text and unchanged geometry, in that order. Each comes back resolved (retargeted), orphaned or ambiguous with candidates; nothing is guessed and nothing is written.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "before": {"type": "string", "description": "Path to the revision the annotations were made on."},
                    "after": {"type": "string", "description": "Path to the new revision."},
                    "annotations": {"type": ["object", "string"]},
                    "annotations_path": {"type": "string"},
                    "document_id": {"type": "string"}
                },
                "required": ["before", "after"]
            },
            "annotations": read_only
        }
    ]);
    match list {
        Value::Array(tools) => tools,
        _ => unreachable!("the annotation tools are a list"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn annotations_are_indexed_resolved_and_drawn_inside_the_roots() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk");
        std::fs::copy(
            fixtures.join("documents/report-v1.pdf"),
            folder.path().join("v1.pdf"),
        )
        .unwrap();
        std::fs::copy(
            fixtures.join("documents/report-v2.pdf"),
            folder.path().join("v2.pdf"),
        )
        .unwrap();
        let sidecar: Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("annotations/report-v1.json")).unwrap(),
        )
        .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "index_document", json!({"input": "v1.pdf", "page": 1})),
                call(
                    2,
                    "validate_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    3,
                    "resolve_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    4,
                    "hit_test",
                    json!({"input": "v1.pdf", "x": 0.1, "y": 0.135, "space": "normalized"}),
                ),
                call(
                    5,
                    "draw_annotations",
                    json!({"input": "v1.pdf", "annotations": sidecar}),
                ),
                call(
                    6,
                    "reanchor_annotations",
                    json!({"before": "v1.pdf", "after": "v2.pdf", "annotations": sidecar}),
                ),
                call(
                    7,
                    "index_document",
                    json!({"input": fixtures.join("documents/report-v1.pdf")}),
                ),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string()
        };
        assert!(
            text(&replies[0]).contains("\"elementId\":\"pdf-text-1-4\""),
            "{}",
            text(&replies[0])
        );
        assert!(
            text(&replies[1]).starts_with("5 annotation(s): 0 error(s)"),
            "{}",
            text(&replies[1])
        );
        assert!(
            text(&replies[2]).starts_with("5 of 5 annotation(s) resolved"),
            "{}",
            text(&replies[2])
        );
        assert!(
            text(&replies[3]).contains("Pump P-7"),
            "{}",
            text(&replies[3])
        );
        assert_eq!(
            replies[4]["result"]["content"][0]["type"], "image",
            "{}",
            replies[4]
        );
        assert!(
            text(&replies[5]).starts_with("3 resolved, 1 orphaned, 1 ambiguous of 5"),
            "{}",
            text(&replies[5])
        );
        assert_eq!(replies[6]["result"]["isError"], true);
        assert!(text(&replies[6]).contains("outside the folders"));
    }
}
