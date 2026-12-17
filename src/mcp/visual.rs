//! The tools that draw from a description: compose_visual draws a visual
//! spec into SVG, PNG, PDF and PPTX, and render_template fills one
//! production template from rows of data at several sizes.
//!
//! Their schemas live beside them, and [`super::tools`] lists them where
//! they have always been.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Server, string_list};

impl Server {
    /// Draws a visual spec into the formats asked for, or only checks it.
    pub(super) fn compose_visual(&self, arguments: &Value) -> Result<Value, String> {
        use crate::visual_spec::{
            ComposeOptions, Diagnostic, ExportOptions, FolderAssets, OutputFormat, apply_changes,
            compose_spec_files, has_errors, parse_changes, parse_spec, validate,
        };
        let findings = |diagnostics: &[Diagnostic]| {
            let mut text = format!(
                "The visual spec was not drawn: {} finding(s). Fix the errors and call compose_visual again.\n",
                diagnostics.len()
            );
            for diagnostic in diagnostics {
                text.push_str(&format!("- {diagnostic}\n"));
            }
            text
        };
        let (spec_text, base) = match (&arguments["spec"], arguments["path"].as_str()) {
            (Value::Object(_), _) => (arguments["spec"].to_string(), None),
            (Value::String(text), _) => (text.clone(), None),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                (text, path.parent().map(Path::to_path_buf))
            }
            _ => {
                return Err(
                    "give spec (the visual spec as an object) or path (a spec file)".into(),
                );
            }
        };
        let base = match base.or_else(|| self.roots.first().cloned()) {
            Some(base) => base,
            None => return Err("the server has no folder to read pictures from".into()),
        };
        let resolver = FolderAssets::new(&base);
        let spec = parse_spec(&spec_text).map_err(|diagnostics| findings(&diagnostics))?;
        let changes = match &arguments["changes"] {
            Value::Null => Vec::new(),
            value => {
                parse_changes(&value.to_string()).map_err(|diagnostics| findings(&diagnostics))?
            }
        };
        let options = ComposeOptions {
            allow_missing_assets: arguments["allow_missing_assets"].as_bool().unwrap_or(false),
            ..ComposeOptions::default()
        };
        if arguments["check_only"].as_bool().unwrap_or(false) {
            let spec =
                apply_changes(&spec, &changes).map_err(|diagnostics| findings(&diagnostics))?;
            let diagnostics = validate(&spec, &resolver, &options);
            if has_errors(&diagnostics) {
                return Err(findings(&diagnostics));
            }
            let mut text = format!(
                "The visual spec is valid ({} warning(s)).",
                diagnostics.len()
            );
            for diagnostic in &diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            return Ok(json!([{"type": "text", "text": text}]));
        }
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder for the files) is required unless check_only is true")?,
        )?;
        let formats = match arguments["formats"].as_array() {
            None => OutputFormat::ALL.to_vec(),
            Some(names) => names
                .iter()
                .map(|name| {
                    name.as_str()
                        .and_then(OutputFormat::from_name)
                        .ok_or_else(|| format!("formats are svg, png, pdf and pptx, not {name}"))
                })
                .collect::<Result<_, _>>()?,
        };
        let report = compose_spec_files(
            &spec,
            &resolver,
            &output,
            &changes,
            &options,
            &ExportOptions {
                formats,
                stem: arguments["name"].as_str().unwrap_or("diagram").to_owned(),
            },
        )
        .map_err(|rejected| findings(&rejected.diagnostics))?;
        let mut text = format!(
            "Drew {} element(s) and {} connector(s) into {}.",
            report.elements,
            report.connectors,
            output.display()
        );
        for item in &report.outputs {
            let counts = item.editable;
            text.push_str(&format!(
                "\n- {:?} {} ({}): {} text, {} shapes, {} connectors, {} images editable; {} picture(s). {}",
                item.format,
                item.path,
                item.fidelity,
                counts.text,
                counts.shapes,
                counts.connectors,
                counts.images,
                counts.pictures,
                item.connectors
            ));
        }
        text.push_str(&format!(
            "\nSidecar (ids, relations, connector ends, data): {}. Missing glyphs: {}; lines out of their frame: {}; unresolved assets: {}; warnings: {}.",
            report.sidecar,
            report.text.missing_glyphs.len(),
            report.text.overflow.len(),
            report.unresolved_assets.len(),
            report.diagnostics.len()
        ));
        if !report.text.missing_glyphs.is_empty() || !report.text.overflow.is_empty() {
            text.push_str(" Check the PNG with render_svg or fix the text the report names.");
        }
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&report).unwrap_or_default()}
        ]))
    }

    /// Fills a production template from data and draws every record and
    /// channel, or only checks them.
    pub(super) fn render_template(&self, arguments: &Value) -> Result<Value, String> {
        use crate::templates::{
            CopyProvider, CopySet, DataKind, NoCopy, RenderOptions, SourceInfo, Sources,
            check_records, check_template, parse_template, read_data, read_json_value, render,
            sha256_hex,
        };
        use crate::visual_spec::{Diagnostic, OutputFormat, has_errors};
        let findings = |diagnostics: &[Diagnostic]| {
            let mut text = format!(
                "The template was not drawn: {} finding(s). Fix the errors and call render_template again.\n",
                diagnostics.len()
            );
            for diagnostic in diagnostics {
                text.push_str(&format!("- {diagnostic}\n"));
            }
            text
        };
        let first_root = || {
            self.roots
                .first()
                .cloned()
                .ok_or_else(|| "the server has no folder to read pictures from".to_owned())
        };
        let folder = |path: &Path| {
            path.parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
        };
        let (template_text, template_info, template_folder) = match &arguments["template"] {
            Value::String(path) => {
                let path = self.allowed(path)?;
                let bytes = std::fs::read(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                (
                    String::from_utf8_lossy(&bytes).into_owned(),
                    SourceInfo {
                        path: path.to_string_lossy().into_owned(),
                        sha256: sha256_hex(&bytes),
                    },
                    folder(&path),
                )
            }
            Value::Object(_) => {
                let text = arguments["template"].to_string();
                let info = SourceInfo {
                    path: "(inline)".into(),
                    sha256: sha256_hex(text.as_bytes()),
                };
                (text, info, first_root()?)
            }
            _ => {
                return Err(
                    "template (a template file, or the template as an object) is required".into(),
                );
            }
        };
        let template =
            parse_template(&template_text).map_err(|diagnostics| findings(&diagnostics))?;
        let copy = match &arguments["copy"] {
            Value::Null => None,
            value => Some(
                serde_json::from_value::<CopySet>(value.clone())
                    .map_err(|problem| format!("copy is not a copy set: {problem}"))?,
            ),
        };
        let provider: &dyn CopyProvider = match &copy {
            Some(copy) => copy,
            None => &NoCopy,
        };
        let data = match &arguments["data"] {
            Value::Null => None,
            Value::String(path) => {
                let path = self.allowed(path)?;
                let kind = DataKind::from_path(&path)
                    .ok_or_else(|| format!("{} is not .csv or .json", path.display()))?;
                let bytes = std::fs::read(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                let text = String::from_utf8(bytes.clone())
                    .map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
                let rows = read_data(&text, kind).map_err(|diagnostics| findings(&diagnostics))?;
                let info = SourceInfo {
                    path: path.to_string_lossy().into_owned(),
                    sha256: sha256_hex(&bytes),
                };
                Some((rows, info, kind, folder(&path)))
            }
            value => {
                let text = value.to_string();
                let rows =
                    read_json_value(value.clone()).map_err(|diagnostics| findings(&diagnostics))?;
                let info = SourceInfo {
                    path: "(inline)".into(),
                    sha256: sha256_hex(text.as_bytes()),
                };
                Some((rows, info, DataKind::Json, template_folder.clone()))
            }
        };
        if arguments["check_only"].as_bool().unwrap_or(false) {
            let diagnostics = match &data {
                Some((rows, ..)) => check_records(&template, rows, provider),
                None => check_template(&template),
            };
            if has_errors(&diagnostics) {
                return Err(findings(&diagnostics));
            }
            let mut text = format!("The template is valid ({} warning(s)).", diagnostics.len());
            for diagnostic in &diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            return Ok(json!([{"type": "text", "text": text}]));
        }
        let Some((rows, data_info, data_kind, data_folder)) = data else {
            return Err("data (a .csv or .json file, or the records as an array) is required unless check_only is true".into());
        };
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder for the files) is required unless check_only is true")?,
        )?;
        let formats = match arguments["formats"].as_array() {
            None => Vec::new(),
            Some(names) => names
                .iter()
                .map(|name| {
                    name.as_str()
                        .and_then(OutputFormat::from_name)
                        .ok_or_else(|| format!("formats are svg, png, pdf and pptx, not {name}"))
                })
                .collect::<Result<_, _>>()?,
        };
        let manifest = render(
            &template,
            &Sources {
                template: template_info,
                template_folder,
                data: data_info,
                data_kind,
                data_folder,
            },
            &rows,
            &output,
            &RenderOptions {
                channels: string_list(&arguments["channels"]),
                records: string_list(&arguments["records"]),
                formats,
                incremental: arguments["changed"].as_bool().unwrap_or(false),
            },
            provider,
        )
        .map_err(|rejected| findings(&rejected.diagnostics))?;
        let summary = &manifest.summary;
        let mut text = format!(
            "{} record(s), {} output(s): {} written, {} unchanged, {} skipped, {} failed, {} with findings. Manifest: {}.",
            summary.records,
            summary.outputs,
            summary.written,
            summary.unchanged,
            summary.skipped,
            summary.failed,
            summary.with_findings,
            output.join(crate::templates::MANIFEST_FILE).display()
        );
        for entry in manifest.outputs.iter().filter(|entry| entry.has_findings()) {
            text.push_str(&format!(
                "\n- {} {} ({:?}): missing fields {:?}, cut text {}, dropped list items {}, lines out of their frame {}, missing glyphs {}, unresolved pictures {:?}, errors {}",
                entry.record_id,
                entry.channel,
                entry.status,
                entry.missing_fields,
                entry.truncated.len(),
                entry.dropped.iter().filter(|d| d.kind == "beyond-max").count(),
                entry.overflow.len(),
                entry.missing_glyphs.len(),
                entry.unresolved_assets,
                entry.diagnostics.iter().filter(|d| d.severity == crate::visual_spec::Severity::Error).count()
            ));
        }
        text.push_str("\nSVG and PPTX keep text and shapes editable; PNG and PDF keep the appearance only (one picture per page).");
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&manifest).unwrap_or_default()}
        ]))
    }
}

/// The drawing tool schemas, listed after validate_work_card.
pub(super) fn tools() -> Vec<Value> {
    let tools = json!([
    {
        "name": "compose_visual",
        "title": "Draw a diagram from a visual spec",
        "description": "Draw a one-page explanatory diagram from a visual spec (JSON: canvas, theme, assets, elements of type text, shape, image, group and connector, relations, placement, data; the schema is schemas/visual-spec-1.0.schema.json, also printed by `docsvg compose --schema`) into SVG, PNG, PDF and PPTX in the output folder, with a sidecar JSON of ids, relations, connector ends and data. Errors (undefined ids, unresolved assets, invalid coordinates) come back with where and why; fix them and call again. The report says per format what stayed editable text and shapes and what became a picture, and which characters no installed font draws and which lines run out of their frame. changes applies edits first (set_text, set_style, set_theme, add_element, remove_element, set_placement, set_data, set_relation, set_asset), so one edit regenerates every format.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "spec": {"type": "object", "description": "The visual spec. Asset paths are read relative to the first folder the server may use."},
                "path": {"type": "string", "description": "Or a spec file; asset paths are relative to its folder."},
                "output": {"type": "string", "description": "Folder for NAME.svg/.png/.pdf/.pptx, NAME.sidecar.json, NAME.spec.json and NAME.report.json. Files of the same names are replaced."},
                "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png", "pdf", "pptx"]}, "description": "Default: all four."},
                "changes": {"type": "array", "items": {"type": "object"}, "description": "Edits to apply first, each {\"op\": ...}."},
                "name": {"type": "string", "description": "File name without extension. Default diagram."},
                "allow_missing_assets": {"type": "boolean", "description": "Draw a marked placeholder for a picture that cannot be loaded instead of refusing."},
                "check_only": {"type": "boolean", "description": "Only check the spec and the changes."}
            }
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    },
    {
        "name": "render_template",
        "title": "Fill a production template from data",
        "description": "Fill a production template (JSON: a visual spec with {{field}} bindings, typed fields for text, numbers, money, dates, booleans, pictures and lists, declarative rules for visibility, repeats and text limits, and channels such as an A4 flyer, a banner, a square card and a 16:9 slide; the schema is schemas/template-1.0.schema.json, also printed by `docsvg template schema`) from CSV or JSON rows, and draw every record at every channel into OUTPUT/RECORD_ID/CHANNEL.svg/.png/.pdf/.pptx with a sidecar, plus OUTPUT/manifest.json: input hashes, template revision, pictures, fonts, locale, what each format keeps editable (SVG, PPTX) or only shows (PNG, PDF), and per output the missing fields, dropped elements and list items, cut, shrunk or overflowing text, missing glyphs and unresolved pictures. A record missing a required field or with a value of the wrong type is not drawn and says why. changed draws only records whose inputs changed. Prices, codes and dates always come from the data; copy gives candidates for generated text fields.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "template": {"description": "A template file, or the template as an object (pictures then read from the first folder the server may use)."},
                "data": {"description": "A .csv or .json file, or the records as an array of objects."},
                "output": {"type": "string", "description": "Folder for one folder per record and manifest.json. Files of the same names are replaced."},
                "channels": {"type": "array", "items": {"type": "string"}, "description": "Default: every channel."},
                "records": {"type": "array", "items": {"type": "string"}, "description": "Record ids. Default: every record."},
                "formats": {"type": "array", "items": {"type": "string", "enum": ["svg", "png", "pdf", "pptx"]}, "description": "Over each channel's own formats."},
                "changed": {"type": "boolean", "description": "Draw only what changed since the manifest in the output folder."},
                "copy": {"type": "object", "description": "Copy candidates: {\"provider\": \"...\", \"records\": {\"ID\": {\"field\": \"text\"}}}."},
                "check_only": {"type": "boolean", "description": "Only check the template and, with data, every record."}
            },
            "required": ["template"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    },
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the drawing tools are a list"),
    }
}
