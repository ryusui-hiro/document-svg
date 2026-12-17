//! The workspace tools: `workspace_render`, `workspace_query` and
//! `workspace_apply`, with their schemas next to the code that serves them.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};

use super::Server;

impl Server {
    /// The workspace a call names: `workspace` inline (an object or JSON
    /// text) or `path`, a file inside the roots.
    pub(super) fn workspace_input(
        &self,
        arguments: &Value,
    ) -> Result<(crate::workspace::Workspace, Option<PathBuf>), String> {
        use crate::workspace::parse_workspace;
        let findings = |diagnostics: Vec<crate::visual_spec::Diagnostic>| {
            let mut text = String::from("The workspace cannot be read:");
            for diagnostic in diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            text
        };
        match (&arguments["workspace"], arguments["path"].as_str()) {
            (Value::Object(_), _) => Ok((
                parse_workspace(&arguments["workspace"].to_string()).map_err(findings)?,
                None,
            )),
            (Value::String(text), _) => Ok((parse_workspace(text).map_err(findings)?, None)),
            (Value::Null, Some(path)) => {
                let path = self.allowed(path)?;
                let size = std::fs::metadata(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?
                    .len();
                if size > crate::workspace::MAX_WORKSPACE_BYTES as u64 {
                    return Err(format!("{} is too large to read", path.display()));
                }
                let text = std::fs::read_to_string(&path)
                    .map_err(|problem| format!("{}: {problem}", path.display()))?;
                Ok((parse_workspace(&text).map_err(findings)?, Some(path)))
            }
            _ => {
                Err("give path (a workspace file) or workspace (the workspace as an object)".into())
            }
        }
    }

    /// Draws the scene and lists its structure. Changes nothing.
    pub(super) fn workspace_render(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workspace::{DEFAULT_ELEMENT_LIMIT, RenderOptions, render};
        let (workspace, _) = self.workspace_input(arguments)?;
        let region = match &arguments["region"] {
            Value::Null => None,
            value => Some(
                serde_json::from_value::<crate::visual_spec::Frame>(value.clone())
                    .map_err(|_| "region is {x, y, width, height} in the scene's units")?,
            ),
        };
        let image = arguments["image"].as_str().unwrap_or("png");
        if !["png", "svg", "none"].contains(&image) {
            return Err("image is png, svg or none".into());
        }
        let options = RenderOptions {
            region,
            image: image != "none",
            structure: arguments["structure"].as_bool().unwrap_or(true),
            limit: arguments["limit"]
                .as_u64()
                .map_or(DEFAULT_ELEMENT_LIMIT, |limit| limit as usize),
            ..RenderOptions::default()
        };
        let mut view = render(&workspace, &options).map_err(|diagnostics| {
            let mut text = String::from("The scene was not drawn:");
            for diagnostic in diagnostics {
                text.push_str(&format!("\n- {diagnostic}"));
            }
            text
        })?;
        let svg = view.svg.take();
        let mut content = Vec::new();
        if let Some(svg) = svg {
            if image == "png" {
                let drawn = crate::review::render_png(
                    svg.as_bytes(),
                    &crate::review::RenderOptions::default(),
                )
                .map_err(|problem| format!("could not draw the scene: {problem}"))?;
                content.push(json!({"type": "image", "mimeType": "image/png",
                    "data": base64::engine::general_purpose::STANDARD.encode(drawn.png)}));
            } else {
                content.push(json!({"type": "text", "text": svg}));
            }
        }
        let text = serde_json::to_string(&view).map_err(|problem| problem.to_string())?;
        content.push(json!({"type": "text", "text": text}));
        Ok(Value::Array(content))
    }

    /// Answers geometry queries. Changes nothing.
    pub(super) fn workspace_query(&self, arguments: &Value) -> Result<Value, String> {
        let (workspace, _) = self.workspace_input(arguments)?;
        let queries = match &arguments["queries"] {
            Value::String(text) => text.clone(),
            Value::Null => return Err("queries (a list of {\"query\": ...}) is required".into()),
            value => value.to_string(),
        };
        let queries = crate::workspace::parse_queries(&queries).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let answers = workspace.query(&queries).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let text = serde_json::to_string(&answers).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": format!(
            "Revision {}. Measured by docsvg from the drawn geometry (exactness exact, approximate or unknown; reasons say why):\n{text}",
            workspace.revision
        )}]))
    }

    /// Applies one call on the revision it names.
    pub(super) fn workspace_apply(&self, arguments: &Value) -> Result<Value, String> {
        use crate::workspace::{ApplyError, parse_request};
        let (workspace, path) = self.workspace_input(arguments)?;
        let call = match &arguments["call"] {
            Value::String(text) => text.clone(),
            Value::Null => {
                return Err("call ({expected_revision, units, actor, ops}) is required".into());
            }
            value => value.to_string(),
        };
        let request = parse_request(&call).map_err(|diagnostics| {
            diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let refused = |error: ApplyError| {
            format!(
                "{error}\n{}",
                serde_json::to_string(&error).unwrap_or_default()
            )
        };
        let applied = workspace.apply(&request).map_err(refused)?;
        let target = match arguments["output"].as_str() {
            Some(output) => Some(self.allowed(output)?),
            None => path.clone(),
        };
        let json_text = applied
            .workspace
            .to_json()
            .map_err(|problem| problem.to_string())?;
        if let Some(target) = &target {
            if path.as_ref() == Some(target) {
                // The file may have moved on since it was read.
                let (now, _) = self.workspace_input(&json!({"path": target.to_string_lossy()}))?;
                if now.revision != workspace.revision {
                    return Err(refused(now.apply(&request).err().unwrap_or_else(|| {
                        unreachable!("a call on an older revision is a conflict")
                    })));
                }
            }
            let folder = target.parent().unwrap_or(Path::new("."));
            let mut file =
                tempfile::NamedTempFile::new_in(folder).map_err(|problem| problem.to_string())?;
            std::io::Write::write_all(&mut file, json_text.as_bytes())
                .map_err(|problem| problem.to_string())?;
            if let Ok(existing) = std::fs::metadata(target) {
                std::fs::set_permissions(file.path(), existing.permissions())
                    .map_err(|problem| problem.to_string())?;
            }
            file.persist(target)
                .map_err(|problem| format!("{}: {problem}", target.display()))?;
        }
        let mut result = serde_json::to_value(&applied).map_err(|problem| problem.to_string())?;
        if target.is_none() {
            result["workspace"] =
                serde_json::to_value(&applied.workspace).map_err(|problem| problem.to_string())?;
        }
        let summary = format!(
            "Applied as revision {}{}: {} added, {} removed, {} changed.{}",
            applied.revision,
            target
                .as_ref()
                .map(|target| format!(" and written to {}", target.display()))
                .unwrap_or_default(),
            applied.diff.added.len(),
            applied.diff.removed.len(),
            applied.diff.changed.len(),
            applied
                .task
                .as_ref()
                .map(|task| format!(" Task solved: {}.", task.solved))
                .unwrap_or_default()
        );
        Ok(json!([
            {"type": "text", "text": summary},
            {"type": "text", "text": result.to_string()}
        ]))
    }
}

/// The schemas of the workspace tools, listed after compose_visual.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "workspace_render",
            "title": "Look at a workspace scene",
            "description": "Draw a visual workspace (docsvg workspace 1.0: an editable one-page scene of rectangles, text, lines, groups and connectors with a revision, a log and an optional task) as a PNG (or SVG text), optionally cropped to a region, with its revision, the elements whose box meets the region (ids, types, frames, line points, exactness; at most limit) and the task's report. Read the revision here before workspace_apply. Changes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "A workspace file inside the folders the server may use."},
                    "workspace": {"type": "object", "description": "Or the workspace itself."},
                    "region": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number", "exclusiveMinimum": 0}, "height": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "width", "height"], "description": "Only this part of the canvas, in the scene's units."},
                    "image": {"type": "string", "enum": ["png", "svg", "none"], "description": "Default png; none for the structure only."},
                    "structure": {"type": "boolean", "description": "List elements and the task report. Default true."},
                    "limit": {"type": "integer", "minimum": 0, "maximum": crate::workspace::MAX_ELEMENT_LIMIT, "description": "Most elements listed. Default 200."}
                }
            },
            "annotations": read_only.clone()
        }),
        json!({
            "name": "workspace_query",
            "title": "Measure a workspace scene",
            "description": "Answer geometry questions about a workspace scene exactly, from the drawn outlines, instead of estimating from a picture: bbox, distance (with nearest points), intersect (disjoint, touching, overlapping, crossing, contains, within, equal; overlap box and area for boxes), contains (with the margin on each side), angle between two straight lines (and where they meet), length, area, connected (through connectors and relations), overlaps (every overlapping pair), elements (in a region, limit at a time) and task (the task's report). Each answer says exact, approximate (ellipses, rounded corners, curves, text boxes, groups as boxes) or unknown, with the reasons. Lengths are in the scene's units; tolerance defaults to 0.001. Changes nothing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "workspace": {"type": "object"},
                    "queries": {"type": "array", "maxItems": crate::workspace::MAX_QUERIES_PER_CALL, "items": {"type": "object"}, "description": "Each {\"query\": \"distance\", \"a\": \"id1\", \"b\": \"id2\"} and so on; see schemas/workspace-1.0.schema.json $defs/query."}
                },
                "required": ["queries"]
            },
            "annotations": read_only.clone()
        }),
        json!({
            "name": "workspace_apply",
            "title": "Change a workspace scene",
            "description": "Apply one call to a workspace: typed operations in order, all or none, deterministic. call is {expected_revision, units, actor, author, ops}: expected_revision is the revision you last read (a different one is refused as a conflict that lists who changed what since, and nothing is overwritten: read again and retry); units must be the scene's units; actor is ai for a model. ops: add_rect, add_text, add_line (auxiliary lines), connect, group, ungroup, move_by, move_to, resize, remove, set_text, set_style, snapshot, restore, set_task, note (a judgement you want kept; it is not a measurement). Coordinates are canvas coordinates, also inside groups. With path the file is updated in place (or output is written); with workspace the new workspace is returned. Returns the new revision, the diff by element id, layout warnings and the task's report. No code in the scene or the call is run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "A workspace file inside the folders the server may use; it is updated in place unless output is given."},
                    "workspace": {"type": "object", "description": "Or the workspace itself; the result then holds the new workspace."},
                    "call": {"type": "object", "description": "{\"expected_revision\": 3, \"units\": \"px\", \"actor\": \"ai\", \"ops\": [{\"op\": \"move_to\", \"id\": \"a\", \"x\": 60, \"y\": 50}]}"},
                    "output": {"type": "string", "description": "Write the new workspace here instead."}
                },
                "required": ["call"]
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
        }),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn workspace_tools_look_measure_and_apply_on_a_revision() {
        let folder = tempfile::tempdir().unwrap();
        let scene = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace/sheet.scene.json"),
        )
        .unwrap();
        let workspace = crate::workspace::Workspace::from_scene_json(&scene, None).unwrap();
        let path = folder.path().join("plan.workspace.json");
        std::fs::write(&path, workspace.to_json().unwrap()).unwrap();
        let path = path.to_str().unwrap();
        let call_on = |revision: u64, x: f64| {
            json!({"expected_revision": revision, "units": "px", "actor": "ai",
                   "ops": [{"op": "move_to", "id": "a", "x": x, "y": 50}]})
        };
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "workspace_render",
                    json!({"path": path, "image": "none"}),
                ),
                call(
                    2,
                    "workspace_query",
                    json!({"path": path, "queries": [
                        {"query": "intersect", "a": "b", "b": "c"},
                        {"query": "contains", "outer": "sheet", "inner": "a"}
                    ]}),
                ),
                call(
                    3,
                    "workspace_apply",
                    json!({"path": path, "call": call_on(0, 60.0)}),
                ),
                call(
                    4,
                    "workspace_apply",
                    json!({"path": path, "call": call_on(0, 90.0)}),
                ),
                call(5, "workspace_render", json!({"path": path})),
                call(
                    6,
                    "workspace_apply",
                    json!({"path": "/etc/passwd", "call": call_on(0, 1.0)}),
                ),
            ],
        );
        let text = |reply: &Value, index: usize| {
            reply["result"]["content"][index]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        };
        assert_eq!(replies[0]["result"]["isError"], false);
        let view: Value = serde_json::from_str(&text(&replies[0], 0)).unwrap();
        assert_eq!(view["revision"], 0);
        assert!(view.get("svg").is_none());
        assert_eq!(view["elements"].as_array().unwrap().len(), 4);
        let measured = text(&replies[1], 0);
        assert!(
            measured.contains(r#""relation":"overlapping""#),
            "{measured}"
        );
        assert!(measured.contains(r#""contains":false"#), "{measured}");
        assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
        assert!(text(&replies[2], 0).contains("revision 1"));
        // The second call was made on revision 0 too: a conflict, and the
        // first call's move stays.
        assert_eq!(replies[3]["result"]["isError"], true);
        assert!(text(&replies[3], 0).contains("conflict"), "{}", replies[3]);
        let saved =
            crate::workspace::parse_workspace(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.scene.placement["a"].x, Some(60.0));
        assert_eq!(replies[4]["result"]["content"][0]["type"], "image");
        assert_eq!(replies[5]["result"]["isError"], true);
    }
}
