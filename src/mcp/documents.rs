//! The tools that bring a document in and hand it to a model:
//! convert_document converts a file into the library, read_pages gives its
//! pages as text or compact SVG within a token budget, library_search finds
//! what was already converted, and web_page builds a responsive web project
//! from one page.
//!
//! Their schemas live beside them, and [`super::tools`] lists them where
//! they have always been.

use serde_json::{Value, json};

use super::{Server, string_list};
use crate::library::{AddOptions, EntryLabels};
use crate::prompt::{PreparedPrompt, PromptFormat, PromptMode, PromptOptions, parse_pages, render};

impl Server {
    pub(super) fn convert_document(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.allowed(arguments["input"].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let labels = EntryLabels {
            title: arguments["title"].as_str().map(str::to_string),
            add_tags: string_list(&arguments["tags"]),
            remove_tags: Vec::new(),
        };
        let outcome = self
            .options
            .library
            .add(
                &input,
                &self.options.convert,
                &AddOptions {
                    labels,
                    keep_source: false,
                    refresh: arguments["refresh"].as_bool().unwrap_or(false),
                },
            )
            .map_err(|problem| format!("could not convert {}: {problem}", input.display()))?;
        let entry = &outcome.entry;
        let warnings = outcome
            .report
            .as_ref()
            .map(|report| report.warnings.clone())
            .unwrap_or_default();
        let summary = json!({
            "id": entry.id,
            "title": entry.title,
            "format": entry.source_format,
            "pages": entry.page_count,
            "warnings": entry.warning_count,
            "reused": outcome.reused,
            "folder": outcome.directory,
            "first_warnings": warnings.iter().take(5).collect::<Vec<_>>(),
        });
        Ok(json!([{"type": "text", "text": format!(
            "{} entry {} ({} page(s), {} warning(s)){}. Read it with read_pages and input {:?}.\n{}",
            if outcome.reused { "Reused" } else { "Converted into" },
            entry.id,
            entry.page_count,
            entry.warning_count,
            if entry.warning_count > 0 { "; the pages are approximate where the warnings say so" } else { "" },
            entry.id,
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    pub(super) fn web_page(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.allowed(arguments["input"].as_str().unwrap_or(""))?;
        if !input.is_file() {
            return Err(format!("{} is not a file", input.display()));
        }
        let output = self.allowed(arguments["output"].as_str().ok_or("output is required")?)?;
        let mut options = crate::web::WebOptions {
            convert: self.options.convert.clone(),
            ..crate::web::WebOptions::default()
        };
        if let Some(widths) = arguments["widths"].as_array() {
            options.widths = widths
                .iter()
                .map(|width| {
                    width
                        .as_u64()
                        .and_then(|width| u32::try_from(width).ok())
                        .ok_or_else(|| "widths are whole numbers of CSS pixels".to_owned())
                })
                .collect::<Result<_, _>>()?;
        }
        if let Some(page) = arguments["page"].as_u64() {
            options.page = usize::try_from(page).map_err(|_| "page is too large".to_owned())?;
        }
        options.lang = arguments["lang"].as_str().map(str::to_owned);
        options.title = arguments["title"].as_str().map(str::to_owned);
        if !arguments["behavior"].is_null() {
            options.behavior =
                serde_json::from_value(arguments["behavior"].clone()).map_err(|problem| {
                    format!("behavior is not a behaviour specification: {problem}")
                })?;
        }
        let project = crate::web::generate(&input, &output, &options).map_err(|problem| {
            format!(
                "could not build a web page from {}: {problem}",
                input.display()
            )
        })?;
        let layouts = project
            .project
            .layouts
            .iter()
            .map(|layout| {
                json!({
                    "width": layout.width,
                    "columns": layout.rows.iter().map(|row| row.columns).collect::<Vec<_>>(),
                    "horizontal_overflow": layout.horizontal_overflow,
                    "overlaps": layout.overlaps.len(),
                })
            })
            .collect::<Vec<_>>();
        let summary = json!({
            "folder": output,
            "files": project.project.files,
            "components": project.project.components,
            "unimplemented": project.page.unimplemented.iter().map(|item| &item.label).collect::<Vec<_>>(),
            "unresolved": project.project.unresolved.iter().map(|item| format!("{}: {}", item.kind, item.message)).collect::<Vec<_>>(),
            "layouts": layouts,
            "validation": project.validation,
            "warnings": project.warnings,
        });
        Ok(json!([{"type": "text", "text": format!(
            "Wrote index.html, styles.css, assets and web.json into {}. Buttons listed as unimplemented are shown as text until a behavior gives what they do. web.json has the scene manifest, the page structure and what is left open.\n{}",
            output.display(),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        )}]))
    }

    pub(super) fn read_pages(&self, arguments: &Value) -> Result<Value, String> {
        let input = self.input(&arguments["input"])?;
        let mode = match arguments["mode"].as_str() {
            Some(name) => PromptMode::from_name(name)
                .ok_or_else(|| format!("mode is one of {}", PromptMode::NAMES.join(", ")))?,
            None => PromptMode::Text,
        };
        let pages = match &arguments["pages"] {
            Value::String(spec) => Some(parse_pages(spec).map_err(|problem| problem.to_string())?),
            Value::Number(number) => Some(vec![number.as_u64().unwrap_or(0) as usize]),
            _ => None,
        };
        let max_tokens = arguments["max_tokens"]
            .as_u64()
            .map(|value| value as usize)
            .or(Some(20_000));
        let options = PromptOptions {
            mode,
            precision: arguments["precision"].as_u64().unwrap_or(1).min(6) as usize,
            pages,
            max_tokens,
            keep_audio: arguments["keep_audio"].as_bool().unwrap_or(false),
        };
        let bundle = PreparedPrompt::load(&input, &self.options.convert, &options)
            .and_then(PreparedPrompt::build)
            .map_err(|problem| problem.to_string())?;
        let text = render(&bundle, PromptFormat::Xml).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": text}]))
    }

    pub(super) fn library_search(&self, arguments: &Value) -> Result<Value, String> {
        let query = arguments["query"].as_str().unwrap_or("");
        let entries = if query.is_empty() {
            self.options.library.list().map(|(entries, _)| entries)
        } else {
            self.options.library.search(query)
        }
        .map_err(|problem| problem.to_string())?;
        let limit = arguments["limit"].as_u64().unwrap_or(20).clamp(1, 200) as usize;
        let rows: Vec<Value> = entries
            .iter()
            .take(limit)
            .map(|entry| {
                json!({
                    "id": entry.id, "title": entry.title, "tags": entry.tags,
                    "source": entry.source.name, "format": entry.source_format,
                    "pages": entry.page_count, "warnings": entry.warning_count,
                    "converted_at": entry.converted_at,
                })
            })
            .collect();
        Ok(json!([{"type": "text", "text": format!(
            "{} of {} entr{} in the library.\n{}",
            rows.len(),
            entries.len(),
            if entries.len() == 1 { "y" } else { "ies" },
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        )}]))
    }
}

pub(super) fn convert_document_tool() -> Value {
    json!({
            "name": "convert_document",
            "title": "Convert a document to SVG pages",
            "description": "Convert a PDF, DOCX, XLSX, PPTX, draw.io, Visio, BPMN, Graphviz, Mermaid or other supported file into SVG pages kept in the docsvg library. The same file with the same options is reused, not converted again. Returns the entry id to pass to read_pages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the file, inside the folders the server may use."},
                    "title": {"type": "string", "description": "A title to find it by later."},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "refresh": {"type": "boolean", "description": "Convert again even if the library has it."}
                },
                "required": ["input"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    })
}

pub(super) fn read_pages_tool(read_only: &Value) -> Value {
    json!({
            "name": "read_pages",
            "title": "Read pages for the model",
            "description": "Pages of a document as text lines with their (x, y) positions in reading order, and optionally the page drawn as compact SVG, within a token budget. input is a library entry id, a folder of pages, one SVG, or a document (converted on the fly). Pages that do not fit are listed in an <omitted> tag.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Library entry id or path."},
                    "pages": {"type": "string", "description": "Pages such as 1,3-5. Default: all that fit."},
                    "mode": {"type": "string", "enum": PromptMode::NAMES, "description": "text (default, cheapest), svg, both, or outline (text plus the parts that have an id, each with its box on the page: ask for changes to named parts without the drawing)."},
                    "max_tokens": {"type": "integer", "minimum": 1, "description": "Estimated token budget. Default 20000."},
                    "precision": {"type": "integer", "minimum": 0, "maximum": 6, "description": "Decimal places in coordinates. Default 1."},
                    "keep_audio": {"type": "boolean", "description": "Keep <cosine>/<band> audio coefficients of an SVG that plays sound as code (Qwen-SVG style). Default false: they are left out and summed up in a <media> line."}
                },
                "required": ["input"]
            },
            "annotations": read_only
    })
}

pub(super) fn web_page_tool() -> Value {
    json!({
            "name": "web_page",
            "title": "Build a responsive web page from a document page",
            "description": "Turn one page of a PDF, PPTX, DOCX or other supported document into a web project: native HTML headings, paragraphs, lists, links and figures (no script), a mobile-first style sheet that reflows into the source's columns where they fit, the document's pictures and drawings as assets, and web.json with the scene manifest (text, shapes, colours, images, positions; what is missing or estimated), the page structure, layouts checked at each width, unresolved items and a check of the code. Buttons whose behaviour is unknown are shown as text and listed as unimplemented unless behavior says what they do. Nothing in the document is run or fetched.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "Path to the document, inside the folders the server may use."},
                    "output": {"type": "string", "description": "Folder to write the project into; it must not exist or be empty."},
                    "page": {"type": "integer", "minimum": 1, "description": "Page of the document. Default 1."},
                    "widths": {"type": "array", "items": {"type": "integer", "minimum": 200, "maximum": 4000}, "minItems": 1, "maxItems": 8, "description": "Viewport widths in CSS pixels to lay out and check at. Default [375, 1280]."},
                    "behavior": {"type": "object", "description": "Behaviour specification (schemas/web-page-1.0.schema.json#/$defs/behavior): actions [{target, type: link|button|form, href | event | action, method, fields, submit_label}] and alt [{target, alt}]."},
                    "lang": {"type": "string", "description": "Language of the text, such as en or ja. Detected when omitted."},
                    "title": {"type": "string", "description": "Page title."}
                },
                "required": ["input", "output"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
    })
}

pub(super) fn library_search_tool(read_only: &Value) -> Value {
    json!({
            "name": "library_search",
            "title": "Search converted documents",
            "description": "List documents already converted into the docsvg library, newest first, optionally only those whose title, tags or file name contain the query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200}
                }
            },
            "annotations": read_only
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::super::tests::{call, session};

    #[test]
    fn builds_a_web_page_inside_the_roots_only() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("work");
        std::fs::create_dir(&root).unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/web/event-flyer.pdf");
        std::fs::copy(&fixture, root.join("flyer.pdf")).unwrap();
        let replies = session(
            &root,
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "site", "widths": [360, 1024],
                           "behavior": {"alt": []}}),
                ),
                call(
                    2,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "../elsewhere"}),
                ),
                call(
                    3,
                    "web_page",
                    json!({"input": "flyer.pdf", "output": "site2", "behavior": {"actions": 3}}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("\"passed\": true"), "{text}");
        assert!(root.join("site/index.html").is_file());
        assert!(root.join("site/web.json").is_file());
        assert_eq!(replies[1]["result"]["isError"], true);
        assert!(!folder.path().join("elsewhere").exists());
        assert_eq!(replies[2]["result"]["isError"], true);
    }
}
