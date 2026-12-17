//! The tools for SVG an agent wrote or edited: check_svg looks for what
//! generated SVG gets wrong and compares an edit with the SVG before it,
//! and render_svg draws the SVG as a picture, scored against a reference
//! when one is given.
//!
//! Their schemas live beside them, and [`super::tools`] lists them where
//! they have always been. Other tool groups read their SVG argument through
//! `svg_bytes` here.

use std::path::PathBuf;

use base64::Engine;
use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, Server};
use crate::check::check_svg;

impl Server {
    pub(super) fn svg_bytes(
        &self,
        arguments: &Value,
    ) -> Result<(Vec<u8>, Option<PathBuf>), String> {
        if let Some(svg) = arguments["svg"].as_str() {
            if svg.len() > MAX_LINE_BYTES {
                return Err("the SVG is too large".into());
            }
            return Ok((svg.as_bytes().to_vec(), None));
        }
        let path = self.allowed(
            arguments["path"]
                .as_str()
                .ok_or("give svg (markup) or path")?,
        )?;
        let bytes =
            std::fs::read(&path).map_err(|problem| format!("{}: {problem}", path.display()))?;
        let bytes = if crate::svgz::is_compressed(&bytes) {
            crate::svgz::decompress(&bytes, crate::prompt::MAX_EXPANDED_PAGE)
                .map_err(|problem| problem.to_string())?
        } else {
            bytes
        };
        Ok((bytes, Some(path)))
    }

    pub(super) fn check(&self, arguments: &Value) -> Result<Value, String> {
        let (bytes, _) = self.svg_bytes(arguments)?;
        let report = check_svg(&bytes);
        let mut summary = if report.ok() {
            format!(
                "No issues found ({} elements, {} lines of text). Text widths are estimated; render_svg shows the result.",
                report.elements, report.text_lines
            )
        } else {
            let mut text = format!("{} issue(s):\n", report.issues.len());
            for issue in &report.issues {
                text.push_str(&format!("- {}: {}", issue.kind, issue.message));
                if let Some(subject) = &issue.subject {
                    text.push_str(&format!(" [{subject}]"));
                }
                text.push('\n');
            }
            text
        };
        if report.layers.is_media() {
            summary.push_str(&format!(
                "\nMedia: {}. render_svg and every PNG, PDF or Office copy show one still frame with no sound.",
                report.layers.summary()
            ));
        }
        let before = match (
            arguments["before_svg"].as_str(),
            arguments["before_path"].as_str(),
        ) {
            (Some(svg), _) => Some(svg.to_string()),
            (None, Some(path)) => {
                let path = self.allowed(path)?;
                Some(
                    std::fs::read_to_string(&path)
                        .map_err(|problem| format!("{}: {problem}", path.display()))?,
                )
            }
            (None, None) => None,
        };
        let protect = arguments["protect"].as_bool().unwrap_or(false);
        let protect_options = if protect {
            if before.is_none() {
                return Err("protect needs before_svg or before_path".into());
            }
            Some(crate::check::ProtectOptions {
                approved: approved_regions(&arguments["approve"])?,
                tolerance: match &arguments["protect_tolerance"] {
                    Value::Null => 0,
                    value => value
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("protect_tolerance is a whole number from 0 to 255")?,
                },
            })
        } else if !arguments["approve"].is_null() || !arguments["protect_tolerance"].is_null() {
            return Err("approve and protect_tolerance need protect: true".into());
        } else {
            None
        };
        let mut edits_value = Value::Null;
        let mut unexpected_edits = Value::Null;
        let mut protected_value = Value::Null;
        if let Some(before) = &before {
            let edits = crate::check::compare_edits(before, &String::from_utf8_lossy(&bytes));
            let allowed: Vec<&str> = arguments["allow"]
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            summary.push_str(&format!(
                "\nEdits by id: {} changed, {} added, {} removed, {} unchanged.",
                edits.changed.len(),
                edits.added.len(),
                edits.removed.len(),
                edits.unchanged
            ));
            for (id, what) in &edits.changed {
                summary.push_str(&format!("\n- changed {id}: {}", what.join(", ")));
            }
            for id in &edits.added {
                summary.push_str(&format!("\n- added {id}"));
            }
            for id in &edits.removed {
                summary.push_str(&format!("\n- removed {id}"));
            }
            for id in &edits.duplicates {
                summary.push_str(&format!(
                    "\n- the id {id} is used more than once; only the first was compared"
                ));
            }
            if let Some(message) = &edits.comparison_issue {
                summary.push_str(&format!(
                    "\nEdit comparison could not be verified: {message}"
                ));
            } else if !allowed.is_empty() {
                let unexpected: Vec<&String> = edits
                    .changed
                    .iter()
                    .map(|(id, _)| id)
                    .chain(&edits.added)
                    .chain(&edits.removed)
                    .filter(|id| !allowed.contains(&id.as_str()))
                    .collect();
                if unexpected.is_empty() {
                    summary.push_str("\nNo changes outside allowed named scopes were detected by the source comparison. Use render_svg to check visual preservation.");
                } else {
                    summary.push_str(&format!(
                        "\nUnexpected edits, not in allow: {}. Undo them unless the user asked for them.",
                        unexpected
                            .iter()
                            .map(|id| id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                unexpected_edits = json!(unexpected);
            }
            edits_value = serde_json::to_value(&edits).unwrap_or_default();
        }
        if let (Some(before), Some(options)) = (&before, &protect_options) {
            let protected =
                crate::check::compare_protected(before, &String::from_utf8_lossy(&bytes), options);
            summary.push_str(&protected_summary(&protected));
            protected_value = serde_json::to_value(&protected).unwrap_or_default();
        }
        Ok(json!([
            {"type": "text", "text": summary},
            {"type": "text", "text": serde_json::to_string(&json!({"report": report, "edits": edits_value, "unexpected_edits": unexpected_edits, "protected": protected_value})).unwrap_or_default()}
        ]))
    }

    pub(super) fn render(&self, arguments: &Value) -> Result<Value, String> {
        let (bytes, _) = self.svg_bytes(arguments)?;
        let report = check_svg(&bytes);
        if report.issues.iter().any(|issue| issue.kind == "malformed") {
            return Err("the SVG does not parse; check_svg says where".into());
        }
        let folder = tempfile::tempdir().map_err(|problem| problem.to_string())?;
        let svg = folder.path().join("page.svg");
        let png = folder.path().join("page.png");
        // A file that moves or plays sound is drawn as the frame a browser
        // shows at `at` seconds: the renderer refuses scripts and animation.
        let at = match &arguments["at"] {
            Value::Null => None,
            value => Some(
                value
                    .as_f64()
                    .filter(|t| t.is_finite() && *t >= 0.0)
                    .ok_or("at is a number of seconds from 0")?,
            ),
        };
        let still = report.layers.is_media() || report.layers.scripts > 0 || at.is_some();
        let mut frame_notes = Vec::new();
        let bytes = if still {
            let (svg, notes) =
                crate::timeline::drawable(&String::from_utf8_lossy(&bytes), at.unwrap_or(0.0));
            frame_notes = notes;
            svg.into_bytes()
        } else {
            bytes
        };
        std::fs::write(&svg, &bytes).map_err(|problem| problem.to_string())?;
        crate::svg_to_document(&svg, &png, &crate::ReverseOptions::default())
            .map_err(|problem| format!("could not draw the SVG: {problem}"))?;
        let image = std::fs::read(&png).map_err(|problem| problem.to_string())?;
        if let Some(reference) = arguments["reference"].as_str() {
            let reference = self.allowed(reference)?;
            let target = crate::similarity::open_reference(&reference)?;
            let drawing = image::load_from_memory(&image)
                .map_err(|problem| problem.to_string())?
                .to_rgba8();
            let (score, alpha) = crate::similarity::compare_with_alpha(&drawing, &target)
                .ok_or("one of the pictures is empty")?;
            let mut diff = Vec::new();
            crate::similarity::difference_image(&drawing, &target)
                .write_to(
                    &mut std::io::Cursor::new(&mut diff),
                    image::ImageFormat::Png,
                )
                .map_err(|problem| problem.to_string())?;
            let mut text = format!(
                "Similarity to the reference at {} × {}: pixels {:.3}, structure {:.3}, edges {:.3} over white; alpha {:.3} before compositing (1 is identical). The SVG is about {} tokens. The second image shows the differences in red.",
                score.width,
                score.height,
                score.pixels,
                score.structure,
                score.edges,
                alpha,
                crate::prompt::approx_tokens(&String::from_utf8_lossy(&bytes))
            );
            if still {
                text.push_str(&format!(
                    " The comparison uses the drawn frame at {} s, without scripts or audio.",
                    at.unwrap_or(0.0)
                ));
                for note in &frame_notes {
                    text.push_str(&format!(" Frame note: {note}."));
                }
            }
            for note in &score.notes {
                text.push_str(&format!(" Note: {note}."));
            }
            return Ok(json!([
                {"type": "image", "mimeType": "image/png",
                 "data": base64::engine::general_purpose::STANDARD.encode(image)},
                {"type": "image", "mimeType": "image/png",
                 "data": base64::engine::general_purpose::STANDARD.encode(diff)},
                {"type": "text", "text": text}
            ]));
        }
        Ok(json!([
            {"type": "image", "mimeType": "image/png",
             "data": base64::engine::general_purpose::STANDARD.encode(image)},
            {"type": "text", "text": if still {
                let mut text = format!(
                    "{} × {} drawn as PNG: the frame at {} s, without its scripts and audio. play_media lists captions and sound and draws other moments.",
                    report.width, report.height, at.unwrap_or(0.0)
                );
                for note in &frame_notes {
                    text.push_str(&format!(" Note: {note}."));
                }
                text
            } else {
                format!("{} × {} drawn as PNG.", report.width, report.height)
            }}
        ]))
    }
}

/// `approve` as page rectangles: each `{x, y, width, height}` or
/// `[x, y, width, height]`.
fn approved_regions(value: &Value) -> Result<Vec<crate::check::PageRect>, String> {
    let Some(list) = value.as_array() else {
        return match value {
            Value::Null => Ok(Vec::new()),
            _ => Err("approve is a list of {x, y, width, height} rectangles".into()),
        };
    };
    list.iter()
        .enumerate()
        .map(|(index, item)| {
            let numbers: Option<Vec<f64>> = match item {
                Value::Array(values) => values.iter().map(Value::as_f64).collect(),
                Value::Object(_) => ["x", "y", "width", "height"]
                    .iter()
                    .map(|key| item[*key].as_f64())
                    .collect(),
                _ => None,
            };
            let Some([x, y, width, height]) = numbers.and_then(|n| <[f64; 4]>::try_from(n).ok())
            else {
                return Err(format!("approve[{index}] is not {{x, y, width, height}}"));
            };
            crate::check::PageRect::new(x, y, width, height)
                .map_err(|problem| format!("approve[{index}]: {problem}"))
        })
        .collect()
}

/// The protected render check in words: preservation first, then the
/// requested change, kept apart.
fn protected_summary(report: &crate::check::ProtectedReport) -> String {
    use crate::check::Preservation;
    let place = |change: &crate::check::PixelChange| {
        change
            .damage
            .map(|rect| {
                format!(
                    " within x {}, y {}, width {}, height {}",
                    rect.x, rect.y, rect.width, rect.height
                )
            })
            .unwrap_or_default()
    };
    let mut text = match (&report.status, &report.preservation) {
        (Preservation::Unverified, _) | (_, None) => format!(
            "\nPreservation UNVERIFIED (this is not a pass): {}.",
            report.unverified.as_deref().unwrap_or("not checked")
        ),
        (status, Some(kept)) => format!(
            "\nPreservation (both drawn at {} × {} px, tolerance {}): {}: {} of {} protected pixel(s) changed outside the approved regions{}.{}",
            report.width,
            report.height,
            report.tolerance,
            if *status == Preservation::Preserved {
                "preserved"
            } else {
                "changed"
            },
            kept.changed_pixels,
            kept.pixels,
            place(kept),
            if *status == Preservation::Changed {
                " Undo what changed there unless the user asked for it."
            } else {
                ""
            }
        ),
    };
    if let Some(requested) = &report.requested_change {
        text.push_str(&format!(
            "\nRequested change: {} of {} approved pixel(s) changed{}.",
            requested.changed_pixels,
            requested.pixels,
            place(requested)
        ));
    }
    for note in &report.notes {
        text.push_str(&format!("\nNote: {note}."));
    }
    text
}

pub(super) fn check_svg_tool(read_only: &Value) -> Value {
    json!({
            "name": "check_svg",
            "title": "Check SVG",
            "description": "Check SVG markup or a file for what generated SVG gets wrong: markup that does not parse, no page size, scripts or event handlers, external references, shapes off the page, text running off the page or out of its box, and labels drawn over each other. For SVG that moves or plays sound as code (Qwen-SVG style: SMIL or @keyframes motion, <cosine>/<band> audio decoded by a script) it also says how long it moves, how much audio it carries, and whether the audio elements are well formed. Text widths are estimated, so treat findings as places to look.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file."},
                    "before_svg": {"type": "string", "description": "The SVG before your edit, to list what changed, element by id."},
                    "before_path": {"type": "string", "description": "Or a path to it."},
                    "allow": {"type": "array", "items": {"type": "string"}, "description": "With before_*: the named scopes you meant to change. Reports unexpected changes within checked scopes, including unnamed children. This is not a render comparison; protect is."},
                    "protect": {"type": "boolean", "description": "With before_*: also draw both still SVGs at the same page size and scale and count pixels changed outside the approve regions (preservation), apart from the requested change inside them. A different page, motion, a script or a failed drawing is reported as unverified, never as preserved."},
                    "approve": {"type": "array", "maxItems": crate::check::MAX_APPROVED_REGIONS, "items": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"]}, "description": "With protect: the regions your edit may change, in the SVG's viewBox units (the boxes read_pages mode outline shows). Everything else is protected; none protects the whole page."},
                    "protect_tolerance": {"type": "integer", "minimum": 0, "maximum": 255, "description": "With protect: how far a pixel's colour or opacity may move before it counts as changed. Default 0."}
                }
            },
            "annotations": read_only
    })
}

pub(super) fn render_svg_tool(read_only: &Value) -> Value {
    json!({
            "name": "render_svg",
            "title": "Draw SVG as an image",
            "description": "Draw SVG markup or a file as a PNG image, to see what it looks like. Use it after check_svg when you wrote or edited SVG. With reference (a PNG or JPEG the SVG should look like, such as the picture it was traced from) it also scores pixel, structural (SSIM) and edge similarity from 0 to 1 and returns an image of the differences in red: draw, compare, fix the part that differs, about two rounds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "svg": {"type": "string", "description": "SVG markup."},
                    "path": {"type": "string", "description": "Or a path to an SVG file."},
                    "reference": {"type": "string", "description": "Path to a PNG or JPEG to compare the drawing with."},
                    "at": {"type": "number", "minimum": 0, "description": "For SVG that moves: draw it as a browser shows it this many seconds in. Default: the start."}
                }
            },
            "annotations": read_only
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{call, session};

    #[test]
    fn checks_renders_and_reads_svg() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect x="2" y="2" width="40" height="20" fill="#eee"/><text x="4" y="16" font-size="10">A label that is too long</text></svg>"##;
        std::fs::write(folder.path().join("a.svg"), svg).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "check_svg", json!({"svg": svg})),
                call(2, "render_svg", json!({"path": "a.svg"})),
                call(3, "read_pages", json!({"input": "a.svg"})),
            ],
        );
        let check = &replies[0]["result"];
        assert_eq!(check["isError"], false);
        assert!(
            check["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("text-overflow")
        );
        let render = &replies[1]["result"]["content"][0];
        assert_eq!(render["type"], "image");
        assert!(render["data"].as_str().unwrap().starts_with("iVBOR"));
        let read = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(read.contains("(4, 16) A label that is too long"), "{read}");
    }
}
