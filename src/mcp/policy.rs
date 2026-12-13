//! Which tools a `docsvg mcp` server offers, and how much a result sends.
//!
//! Every transport (standard input and output, Streamable HTTP and the
//! Responses function-tool bridge) goes through [`ToolPolicy`], so a server
//! started read-only refuses a writing tool the same way whichever way the
//! call arrives. A tool writes unless its annotations say `readOnlyHint`.

use serde_json::{Value, json};

use crate::prompt::approx_tokens;

/// The tools a server offers and whether results say how much they send.
#[derive(Clone, Debug, Default)]
pub struct ToolPolicy {
    /// Offer only the tools annotated read-only, plus those in `allow`.
    pub read_only: bool,
    /// Tools that write but are offered even when `read_only` is set.
    pub allow: Vec<String>,
    /// Add `_meta["docsvg/sent"]` to every tool result: the characters, the
    /// estimated tokens, the pages and the pictures and sound it holds.
    pub report_size: bool,
}

impl ToolPolicy {
    /// Refuses names in `allow` that are not tools of this server.
    pub fn validate(&self) -> Result<(), String> {
        let tools = super::tools();
        for name in &self.allow {
            if find(&tools, name).is_none() {
                return Err(format!(
                    "--allow-tool {name}: docsvg mcp has no tool of that name"
                ));
            }
        }
        Ok(())
    }

    /// The tools in `allow` that write.
    pub fn allowed_writers(&self) -> Vec<String> {
        let tools = super::tools();
        self.allow
            .iter()
            .filter(|name| find(&tools, name).is_some_and(writes))
            .cloned()
            .collect()
    }

    /// Whether this policy offers `tool` (an entry of the tool list).
    pub(super) fn permits(&self, tool: &Value) -> bool {
        !self.read_only
            || !writes(tool)
            || self
                .allow
                .iter()
                .any(|name| tool["name"].as_str() == Some(name.as_str()))
    }

    /// The entries of `tools` this policy offers, in their order.
    pub(super) fn offered(&self, tools: Value) -> Value {
        match tools {
            Value::Array(list) => {
                Value::Array(list.into_iter().filter(|tool| self.permits(tool)).collect())
            }
            other => other,
        }
    }

    /// A `tools/call` result: `run` answers it unless the tool is not
    /// offered, and the result gets its size when `report_size` is set.
    pub(super) fn call(&self, params: &Value, run: impl FnOnce(&Value) -> Value) -> Value {
        let name = params["name"].as_str().unwrap_or("");
        let tools = super::tools();
        let mut result = match find(&tools, name) {
            Some(tool) if !self.permits(tool) => json!({
                "content": [{"type": "text", "text": format!(
                    "{name} writes files and this server was started read-only; start it with --allow-tool {name} to offer it"
                )}],
                "isError": true
            }),
            _ => run(params),
        };
        if self.report_size {
            result["_meta"] = json!({"docsvg/sent": sent(&result["content"])});
        }
        result
    }
}

/// The tool named `name` in the tool list.
pub(super) fn find<'a>(tools: &'a Value, name: &str) -> Option<&'a Value> {
    tools
        .as_array()?
        .iter()
        .find(|tool| tool["name"].as_str() == Some(name))
}

/// Whether a tool may write: every tool not annotated read-only.
pub(super) fn writes(tool: &Value) -> bool {
    tool["annotations"]["readOnlyHint"] != Value::Bool(true)
}

/// What a tool result's content would give a model: characters and
/// estimated tokens of its text (characters / 3, as `docsvg prompt`
/// counts), the pages it holds, and the pictures and sound with their size.
pub(super) fn sent(content: &Value) -> Value {
    let mut characters = 0;
    let mut tokens = 0;
    let mut pages = 0;
    let mut images = 0;
    let mut image_bytes = 0;
    let mut audio = 0;
    let mut audio_bytes = 0;
    for part in content.as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("text") => {
                let text = part["text"].as_str().unwrap_or("");
                characters += text.chars().count();
                tokens += approx_tokens(text);
                pages += page_count(text);
            }
            Some("image") => {
                images += 1;
                image_bytes += decoded_len(&part["data"]);
            }
            Some("audio") => {
                audio += 1;
                audio_bytes += decoded_len(&part["data"]);
            }
            _ => {}
        }
    }
    json!({
        "characters": characters,
        "estimated_tokens": tokens,
        "token_estimate": "characters / 3",
        "pages": pages,
        "images": images,
        "image_bytes": image_bytes,
        "audio": audio,
        "audio_bytes": audio_bytes,
    })
}

/// Pages in `read_pages` text: one `<page number=` tag each.
fn page_count(text: &str) -> usize {
    text.matches("<page number=").count()
}

/// The size of base64 `data` once decoded.
pub(super) fn decoded_len(data: &Value) -> usize {
    let text = data.as_str().unwrap_or("");
    let padding = text.bytes().rev().take_while(|&byte| byte == b'=').count();
    (text.len() / 4 * 3).saturating_sub(padding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_offers_read_only_tools_and_the_allowed_writers() {
        let policy = ToolPolicy {
            read_only: true,
            allow: vec!["convert_document".into()],
            report_size: false,
        };
        assert!(policy.validate().is_ok());
        let offered = policy.offered(super::super::tools());
        let names: Vec<&str> = offered
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"read_pages"));
        assert!(names.contains(&"convert_document"));
        assert!(!names.contains(&"compose_visual"), "{names:?}");
        assert!(!names.contains(&"workspace_apply"), "{names:?}");
        assert_eq!(policy.allowed_writers(), ["convert_document"]);

        let refused = policy.call(&json!({"name": "compose_visual"}), |_| unreachable!());
        assert_eq!(refused["isError"], true);
        assert!(
            refused["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("--allow-tool compose_visual")
        );
    }

    #[test]
    fn unknown_allowed_tools_are_refused() {
        let policy = ToolPolicy {
            allow: vec!["delete_everything".into()],
            ..ToolPolicy::default()
        };
        assert!(policy.validate().unwrap_err().contains("delete_everything"));
    }

    #[test]
    fn the_size_of_a_result_is_counted() {
        let content = json!([
            {"type": "text", "text": "<page number=\"1\">abcdef</page><page number=\"2\"></page>"},
            {"type": "image", "mimeType": "image/png", "data": "AAAA"},
            {"type": "image", "mimeType": "image/png", "data": "AA=="}
        ]);
        let size = sent(&content);
        assert_eq!(size["pages"], 2);
        assert_eq!(size["images"], 2);
        assert_eq!(size["image_bytes"], 4);
        assert_eq!(size["characters"], 54);
        assert_eq!(
            size["estimated_tokens"],
            approx_tokens(content[0]["text"].as_str().unwrap())
        );
    }
}
