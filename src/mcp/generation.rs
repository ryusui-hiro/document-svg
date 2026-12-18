//! The tools that work with pictures made by image models or split into
//! layers: condition_export draws an SVG layout's conditions (outlines,
//! masks, an ID mask) for an image generation model, condition_composite
//! puts protected text and logos back on a generated picture, and
//! layered_asset checks, previews, edits and exports a layer document.
//!
//! Their schemas live beside them, and [`super::tools`] lists them where
//! they have always been.

use base64::Engine;
use serde_json::{Value, json};

use super::{Server, string_list};

impl Server {
    /// Draw an SVG layout's conditions for image generation into a folder.
    pub(super) fn condition_export(&self, arguments: &Value) -> Result<Value, String> {
        use crate::condition::{ConditionOptions, Fit, RectRegion, export};
        let (bytes, path) = self.svg_bytes(arguments)?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a folder) is required")?,
        )?;
        let defaults = ConditionOptions::default();
        let size = |name: &str, default: u32| match &arguments[name] {
            Value::Null => Ok(default),
            value => value
                .as_u64()
                .filter(|value| (1..=u64::from(crate::condition::MAX_SIDE)).contains(value))
                .map(|value| value as u32)
                .ok_or(format!(
                    "{name} is a number of pixels from 1 to {}",
                    crate::condition::MAX_SIDE
                )),
        };
        let regions = match &arguments["regions"] {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    let name = item["name"].as_str().ok_or("each region needs a name")?;
                    let rect = page_rect(item)?;
                    Ok(RectRegion {
                        name: name.to_string(),
                        rect,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?,
            _ => return Err("regions is a list of {name, x, y, width, height}".into()),
        };
        let fit = match arguments["fit"].as_str() {
            Some(name) => Fit::from_name(name)
                .ok_or_else(|| format!("fit is one of {}", Fit::NAMES.join(", ")))?,
            None => Fit::Contain,
        };
        let crop = match &arguments["crop"] {
            Value::Null => None,
            value => Some(page_rect(value)?),
        };
        let options = ConditionOptions {
            select: string_list(&arguments["select"]),
            regions,
            protect: string_list(&arguments["protect"]),
            width: size("width", defaults.width)?,
            height: size("height", defaults.height)?,
            fit,
            crop,
            padding: arguments["padding"].as_f64().unwrap_or(0.0),
            threshold: match &arguments["threshold"] {
                Value::Null => defaults.threshold,
                value => value
                    .as_u64()
                    .filter(|value| (1..=255).contains(value))
                    .ok_or("threshold is from 1 to 255")? as u8,
            },
        };
        let source = path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let set =
            export(&bytes, &options, source.as_deref()).map_err(|problem| problem.to_string())?;
        set.write(&output).map_err(|problem| problem.to_string())?;
        let manifest = &set.manifest;
        let mut text = format!(
            "Wrote outline.png, mask.png, id-mask.png{} and manifest.json ({} x {}) to {}. ID mask values: {}.",
            if manifest.foreground.is_some() {
                ", foreground.png"
            } else {
                ""
            },
            manifest.frame.width,
            manifest.frame.height,
            output.display(),
            manifest
                .regions
                .iter()
                .map(|region| format!(
                    "{} = {}",
                    region.value,
                    region.id.as_deref().unwrap_or("page")
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        text.push_str(
            " These are conditions for a model, not a guarantee that its picture follows them.",
        );
        for warning in &manifest.warnings {
            text.push_str(&format!("\nWarning: {warning}"));
        }
        let outline =
            crate::condition::encode_png(&set.outline).map_err(|problem| problem.to_string())?;
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(outline)},
            {"type": "text", "text": serde_json::to_string(manifest).unwrap_or_default()}
        ]))
    }

    /// Lay the protected foreground over a generated picture.
    pub(super) fn condition_composite(&self, arguments: &Value) -> Result<Value, String> {
        use crate::condition::{CompositeOptions, Fit, MANIFEST_FILE, Manifest, composite};
        let conditions = self.allowed(
            arguments["conditions"]
                .as_str()
                .ok_or("conditions (the exported folder or its manifest.json) is required")?,
        )?;
        let manifest_path = if conditions.is_dir() {
            conditions.join(MANIFEST_FILE)
        } else {
            conditions
        };
        let manifest = Manifest::from_json(
            &std::fs::read_to_string(&manifest_path)
                .map_err(|problem| format!("{}: {problem}", manifest_path.display()))?,
        )
        .map_err(|problem| problem.to_string())?;
        let svg_path = match arguments["svg"]
            .as_str()
            .or(manifest.source.path.as_deref())
        {
            Some(path) => self.allowed(path)?,
            None => return Err("the manifest records no SVG path; give svg".into()),
        };
        let svg = std::fs::read(&svg_path)
            .map_err(|problem| format!("{}: {problem}", svg_path.display()))?;
        let svg = if crate::svgz::is_compressed(&svg) {
            crate::svgz::decompress(&svg, crate::prompt::MAX_EXPANDED_PAGE)
                .map_err(|problem| problem.to_string())?
        } else {
            svg
        };
        let generated = self.allowed(
            arguments["generated"]
                .as_str()
                .ok_or("generated (a PNG or JPEG) is required")?,
        )?;
        let picture = crate::similarity::open_reference(&generated)?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output (a PNG path) is required")?,
        )?;
        let fit = match arguments["fit"].as_str() {
            Some(name) => Some(
                Fit::from_name(name)
                    .ok_or_else(|| format!("fit is one of {}", Fit::NAMES.join(", ")))?,
            ),
            None => None,
        };
        let result = composite(&svg, &manifest, &picture, &CompositeOptions { fit })
            .map_err(|problem| problem.to_string())?;
        result
            .image
            .save_with_format(&output, image::ImageFormat::Png)
            .map_err(|problem| format!("{}: {problem}", output.display()))?;
        let mut text = format!(
            "Laid {} protected element(s) over the {} x {} picture ({:?}) into {}.",
            result.report.protected.len(),
            result.report.width,
            result.report.height,
            result.report.fit,
            output.display()
        );
        for warning in &result.report.warnings {
            text.push_str(&format!("\nWarning: {warning}"));
        }
        Ok(json!([
            {"type": "text", "text": text},
            {"type": "text", "text": serde_json::to_string(&result.report).unwrap_or_default()}
        ]))
    }

    /// Validate, review, preview, extract or export a layered design asset.
    /// Nothing is written unless an export names an output inside the
    /// server's folders; the source picture is never written.
    pub(super) fn layered_asset(&self, arguments: &Value) -> Result<Value, String> {
        use crate::layered::{
            self, DEFAULT_REVIEW_THRESHOLD, Edit, ExportFormat, Folder, LayerDocument,
            LayeredAsset, Limits,
        };
        let limits = Limits::default();
        let asset = match (&arguments["document"], arguments["path"].as_str()) {
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                LayeredAsset::open(&path, &limits).map_err(|problem| problem.to_string())?
            }
            (Value::Null, None) => return Err("give document (a layer document) or path".into()),
            (document, _) => {
                let text = match document {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if text.len() > limits.max_document_bytes {
                    return Err("the layer document is too large".into());
                }
                let document =
                    LayerDocument::from_json(&text).map_err(|problem| problem.to_string())?;
                let base = self
                    .roots
                    .first()
                    .ok_or("the server has no folder to read assets from")?;
                let mut asset = LayeredAsset::load(document, &Folder(base), &limits);
                asset.base = Some(base.clone());
                asset
            }
        };
        let edits: Vec<Edit> = match &arguments["edits"] {
            Value::Null => Vec::new(),
            value => serde_json::from_value(value.clone())
                .map_err(|problem| format!("edits: {problem}"))?,
        };
        let (asset, mut lines) = if edits.is_empty() {
            (asset, Vec::new())
        } else {
            layered::apply(&asset, &edits, &limits).map_err(|problem| problem.to_string())?
        };
        let image = |png: &[u8]| {
            json!({"type": "image", "mimeType": "image/png",
                "data": base64::engine::general_purpose::STANDARD.encode(png)})
        };
        let pictures = |fully: bool, layers: &[String]| {
            if fully {
                "Every layer is vector art or text.".to_string()
            } else {
                format!(
                    "Stays a picture (not vectorized): {}.",
                    if layers.is_empty() {
                        "the whole output".to_string()
                    } else {
                        layers.join(", ")
                    }
                )
            }
        };
        let mut content = Vec::new();
        match arguments["action"].as_str().unwrap_or("validate") {
            "validate" => {
                let report = asset.validate(&limits);
                lines.insert(
                    0,
                    format!(
                        "{} layer(s), {} structure; {}.",
                        asset.document.walk().len(),
                        asset.document.structure.name(),
                        if report.ok() { "valid" } else { "not valid" }
                    ),
                );
                lines.extend(report.issues.iter().map(ToString::to_string));
            }
            "review" => {
                let threshold = arguments["threshold"]
                    .as_f64()
                    .unwrap_or(DEFAULT_REVIEW_THRESHOLD);
                lines.push(
                    serde_json::to_string(&layered::review(&asset, threshold))
                        .map_err(|problem| problem.to_string())?,
                );
            }
            "preview" => {
                let preview =
                    layered::preview(&asset, &limits).map_err(|problem| problem.to_string())?;
                lines.insert(
                    0,
                    "The source (left) and the composed layers (right):".into(),
                );
                if let Some(m) = &preview.visual_match {
                    lines.push(format!(
                        "Looks like the source: pixels {:.3}, structure {:.3}, edges {:.3}.",
                        m.pixels, m.structure, m.edges
                    ));
                }
                lines.push(pictures(
                    preview.composition.fully_vectorized,
                    &preview.composition.picture_layers,
                ));
                lines.extend(
                    preview
                        .composition
                        .notes
                        .iter()
                        .map(|n| format!("Note: {n}.")),
                );
                content.push(image(&preview.png));
            }
            "extract" => {
                let id = arguments["id"]
                    .as_str()
                    .ok_or("extract needs the layer id")?;
                let part = layered::extract(
                    &asset,
                    id,
                    arguments["fit"].as_bool().unwrap_or(false),
                    &limits,
                )
                .map_err(|problem| problem.to_string())?;
                lines.insert(0, format!("{id} on its own, self-contained SVG:"));
                lines.push(pictures(part.fully_vectorized, &part.picture_layers));
                lines.extend(part.notes.iter().map(|n| format!("Note: {n}.")));
                content.push(json!({"type": "text", "text": part.svg}));
            }
            "export" => {
                let format = match arguments["format"].as_str() {
                    Some(name) => Some(
                        ExportFormat::from_name(name)
                            .ok_or(format!("format {name:?} is not known"))?,
                    ),
                    None => None,
                };
                match arguments["output"].as_str() {
                    Some(output) => {
                        let output = self.allowed(output)?;
                        let report = layered::export(&asset, &output, format, 1.0, &limits)
                            .map_err(|problem| problem.to_string())?;
                        lines.insert(0, format!("Wrote {}.", output.display()));
                        lines.push(pictures(report.fully_vectorized, &report.picture_layers));
                        lines.extend(report.notes.iter().map(|n| format!("Note: {n}.")));
                    }
                    None => {
                        let composition = layered::compose(&asset, &limits)
                            .map_err(|problem| problem.to_string())?;
                        if format == Some(ExportFormat::Png) {
                            let canvas = &asset.document.canvas;
                            let png = layered::render_png(
                                &composition.svg,
                                canvas.width.round().max(1.0) as u32,
                                canvas.height.round().max(1.0) as u32,
                                &limits,
                            )
                            .map_err(|problem| problem.to_string())?;
                            lines.insert(0, "PNG of the composed layers; PNG is a picture.".into());
                            content.push(image(&png));
                        } else if format.is_none() || format == Some(ExportFormat::Svg) {
                            lines.insert(0, "SVG of the composed layers:".into());
                            lines.push(pictures(
                                composition.fully_vectorized,
                                &composition.picture_layers,
                            ));
                            content.push(json!({"type": "text", "text": composition.svg}));
                        } else {
                            return Err("give output (a new file in the server's folders) for PPTX, DOCX, XLSX, draw.io or PDF".into());
                        }
                        lines.extend(composition.notes.iter().map(|n| format!("Note: {n}.")));
                    }
                }
            }
            other => {
                return Err(format!(
                    "action {other:?} is not one of validate, review, preview, extract, export"
                ));
            }
        }
        content.insert(0, json!({"type": "text", "text": lines.join("\n")}));
        Ok(Value::Array(content))
    }
}

/// A `{x, y, width, height}` object as a page rectangle.
fn page_rect(value: &Value) -> Result<crate::check::PageRect, String> {
    let number = |name: &str| {
        value[name]
            .as_f64()
            .ok_or(format!("a rectangle needs a number {name}"))
    };
    crate::check::PageRect::new(
        number("x")?,
        number("y")?,
        number("width")?,
        number("height")?,
    )
}

/// The condition tool schemas, listed after capabilities.
pub(super) fn tools() -> Vec<Value> {
    let tools = json!([
    {
        "name": "condition_export",
        "title": "Make image generation conditions from an SVG layout",
        "description": "Draw chosen elements of an SVG layout (by id, or the whole page) as spatial conditions for an image generation model, into a folder: outline.png (edges), mask.png (binary), id-mask.png (one value per element or named rectangle) and, for protected ids such as a product name, price or logo, foreground.png, with manifest.json recording the size, viewBox, crop, padding, the page-to-pixel matrix and the id-to-value table. No model is called; how closely a generated picture follows the conditions is not guaranteed. ID mask values are not semantic class labels.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "svg": {"type": "string", "description": "SVG markup."},
                "path": {"type": "string", "description": "Or a path to an SVG file (recorded in the manifest for condition_composite)."},
                "output": {"type": "string", "description": "Folder to write the pictures and manifest.json into."},
                "select": {"type": "array", "items": {"type": "string"}, "description": "Ids of the elements that become regions, in value order. None and no regions: the whole page."},
                "regions": {"type": "array", "maxItems": 255, "items": {"type": "object", "properties": {"name": {"type": "string"}, "x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["name", "x", "y", "width", "height"]}, "description": "Named rectangles in viewBox units that become regions whatever is painted there, such as room left for a price."},
                "protect": {"type": "array", "items": {"type": "string"}, "description": "Ids drawn into the protected foreground that condition_composite puts back."},
                "width": {"type": "integer", "minimum": 1, "maximum": crate::condition::MAX_SIDE, "description": "Pixels. Default 1024."},
                "height": {"type": "integer", "minimum": 1, "maximum": crate::condition::MAX_SIDE, "description": "Pixels. Default 1024."},
                "fit": {"type": "string", "enum": crate::condition::Fit::NAMES, "description": "Placing the page in a frame of other proportions. Default contain (letterbox)."},
                "crop": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"], "description": "Draw only this part of the page, in viewBox units."},
                "padding": {"type": "number", "minimum": 0, "description": "viewBox units added around the page or crop."},
                "threshold": {"type": "integer", "minimum": 1, "maximum": 255, "description": "Opacity from which a pixel counts as covered. Default 128."}
            },
            "required": ["output"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    },
    {
        "name": "condition_composite",
        "title": "Put protected text and logos back on a generated picture",
        "description": "Draw the protected elements of a condition_export again from the SVG at a generated picture's resolution and lay them over it, so names, prices and logos are exact. A picture of other proportions than the conditions needs fit: contain (letterbox), cover (crop) or stretch. Reports where each element landed, any that were cut off, and fonts or pictures that could not be drawn.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "generated": {"type": "string", "description": "Path to the generated PNG or JPEG."},
                "conditions": {"type": "string", "description": "The folder condition_export wrote, or its manifest.json."},
                "svg": {"type": "string", "description": "Path to the layout SVG. Default: the path the manifest records."},
                "output": {"type": "string", "description": "Path of the composite PNG to write."},
                "fit": {"type": "string", "enum": crate::condition::Fit::NAMES}
            },
            "required": ["generated", "conditions", "output"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false}
    }
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the condition tools are a list"),
    }
}

/// The layer document tool, listed after read_motion_video.
pub(super) fn layered_asset_tool() -> Value {
    json!({
        "name": "layered_asset",
        "title": "Layered design asset from a picture",
        "description": "Work with a layer document (docsvg layer asset 1.0: text, RGBA pictures and SVG fragments as layers with ids, paint order, transforms, opacity, clips and masks, made from one source picture whose hash it records; `docsvg layered schema` prints the schema). action validate checks it and its assets (undefined assets, malformed or active SVG, external references); review returns low-confidence text, fonts not installed, inferred layers and splits and painted-in regions; preview shows the source beside the composed layers with how alike they look; extract returns one layer as self-contained SVG; export returns SVG text or a PNG, or writes output (SVG, PNG, PPTX, DOCX, XLSX, draw.io, PDF) to a new file. Every answer says which layers stay pictures; an embedded PNG is never called vectorized. edits (move, hide, show, recolor, replaceText, trace) apply for this call only.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["validate", "review", "preview", "extract", "export"], "description": "Default validate."},
                "path": {"type": "string", "description": "The layer document; asset paths are relative to its folder."},
                "document": {"description": "Or the document itself, as an object or JSON text; asset paths are relative to the first folder the server may use.", "type": ["object", "string"]},
                "edits": {"type": "array", "items": {"type": "object"}, "description": "Each {\"op\": \"move\", \"id\", \"dx\", \"dy\"}, {\"op\": \"hide\"|\"show\"|\"trace\", \"id\"}, {\"op\": \"recolor\", \"id\", \"from\"?, \"to\"} or {\"op\": \"replaceText\", \"id\", \"text\"}."},
                "id": {"type": "string", "description": "The layer, for extract."},
                "fit": {"type": "boolean", "description": "For extract: crop to the part."},
                "format": {"type": "string", "enum": ["svg", "png", "pptx", "docx", "xlsx", "drawio", "pdf"], "description": "For export. Default svg, or from output's extension."},
                "output": {"type": "string", "description": "For export: a new file inside the server's folders. Without it SVG comes back as text and PNG as an image."},
                "threshold": {"type": "number", "minimum": 0, "maximum": 1, "description": "For review: text below this confidence is listed. Default 0.8."}
            }
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::super::tests::{call, session};

    #[test]
    fn works_with_a_layered_asset_inside_its_folders() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/layered/icon");
        for name in ["icon.layers.json", "icon.png", "ring.svg", "spark.png"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "layered_asset", json!({"path": "icon.layers.json"})),
                call(
                    2,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "preview"}),
                ),
                call(
                    3,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "extract", "id": "ring", "fit": true}),
                ),
                call(
                    4,
                    "layered_asset",
                    json!({"path": "icon.layers.json", "action": "export", "output": "icon.pptx",
                    "edits": [{"op": "recolor", "id": "plate", "to": "#073b4c"}]}),
                ),
                call(
                    5,
                    "layered_asset",
                    json!({"path": "../outside.layers.json"}),
                ),
                call(
                    6,
                    "layered_asset",
                    json!({"document": {"layerAsset": "1.0", "canvas": {"width": 4, "height": 4},
                    "structure": "authored", "assets": {"far": {"kind": "raster", "href": "https://example.com/a.png", "role": "authored"}},
                    "layers": [{"id": "a", "kind": "image", "asset": "far"}]}}),
                ),
            ],
        );
        let text = |i: usize| {
            replies[i]["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert!(
            text(0).contains("5 layer(s), inferred structure; valid"),
            "{}",
            text(0)
        );
        assert_eq!(replies[1]["result"]["content"][1]["type"], "image");
        assert!(
            text(1).contains("Stays a picture (not vectorized): spark"),
            "{}",
            text(1)
        );
        assert!(
            replies[2]["result"]["content"][1]["text"]
                .as_str()
                .unwrap()
                .contains("ring--fill")
        );
        assert!(text(3).contains("Wrote"), "{}", text(3));
        assert!(folder.path().join("icon.pptx").exists());
        assert_eq!(replies[4]["result"]["isError"], true);
        assert!(text(5).contains("external-reference"), "{}", text(5));
        // The source picture is untouched.
        assert_eq!(
            std::fs::read(folder.path().join("icon.png")).unwrap(),
            std::fs::read(fixtures.join("icon.png")).unwrap()
        );
    }

    #[test]
    fn exports_conditions_and_composites_inside_the_roots() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 50"><rect id="product" x="40" y="10" width="20" height="30" fill="#963"/><rect id="logo" x="2" y="2" width="10" height="6" fill="#0a5"/></svg>"##;
        std::fs::write(folder.path().join("layout.svg"), svg).unwrap();
        image::RgbaImage::from_pixel(200, 100, image::Rgba([9, 9, 9, 255]))
            .save(folder.path().join("generated.png"))
            .unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "condition_export",
                    json!({"path": "layout.svg", "output": "cond", "select": ["product"],
                     "regions": [{"name": "margin", "x": 70, "y": 30, "width": 25, "height": 15}],
                     "protect": ["logo"], "width": 100, "height": 50}),
                ),
                call(
                    2,
                    "condition_composite",
                    json!({"generated": "generated.png", "conditions": "cond", "output": "final.png"}),
                ),
                call(
                    3,
                    "condition_export",
                    json!({"path": "layout.svg", "output": "/elsewhere/cond"}),
                ),
            ],
        );
        let export = &replies[0]["result"];
        assert_eq!(export["isError"], false, "{export}");
        let text = export["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("1 = product, 2 = margin"), "{text}");
        assert_eq!(export["content"][1]["type"], "image");
        assert!(folder.path().join("cond/id-mask.png").is_file());
        let composite = &replies[1]["result"];
        assert_eq!(composite["isError"], false, "{composite}");
        let picture = image::open(folder.path().join("final.png"))
            .unwrap()
            .to_rgba8();
        assert_eq!(*picture.get_pixel(10, 8), image::Rgba([0, 170, 85, 255]));
        assert_eq!(*picture.get_pixel(100, 50), image::Rgba([9, 9, 9, 255]));
        assert_eq!(replies[2]["result"]["isError"], true);
    }
}
