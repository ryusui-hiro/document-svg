//! The tool that describes the server: capabilities returns the capability
//! table, for this MCP server unless another runtime is asked for.
//!
//! Its schema lives beside it, and [`super::tools`] lists it where it has
//! always been.

use serde_json::{Value, json};

/// The capability table, for the MCP server unless another runtime is asked
/// for.
pub(super) fn capabilities(arguments: &Value) -> Result<Value, String> {
    use crate::capabilities::Runtime;
    let runtime = match arguments["runtime"].as_str() {
        Some(name) => Runtime::from_name(name)
            .ok_or_else(|| format!("runtime is one of {}", Runtime::NAMES.join(", ")))?,
        None => Runtime::Mcp,
    };
    let table = crate::capabilities::capabilities(runtime);
    let text = serde_json::to_string(&table).map_err(|problem| problem.to_string())?;
    Ok(json!([{"type": "text", "text": text}]))
}

pub(super) fn capabilities_tool(read_only: &Value) -> Value {
    json!({
            "name": "capabilities",
            "title": "What this server can do",
            "description": "The capability table as JSON: operations and the tool or function that runs each, input formats read by path or from memory, output formats written as a picture or as editable shapes, limits and error codes, with a reason for everything unsupported. Defaults to this MCP server; runtime asks about another (native, node, python, wasm, cli).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "runtime": {"type": "string", "enum": crate::capabilities::Runtime::NAMES}
                }
            },
            "annotations": read_only
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn capabilities_describe_the_server() {
        let folder = tempfile::tempdir().unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "capabilities", json!({})),
                call(2, "capabilities", json!({"runtime": "wasm"})),
                call(3, "capabilities", json!({"runtime": "nope"})),
            ],
        );
        let table: Value =
            serde_json::from_str(replies[0]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(table["runtime"], "mcp");
        let check = table["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|operation| operation["id"] == "check_svg")
            .unwrap();
        assert_eq!(check["access"], "tool");
        assert_eq!(check["entry_point"], "check_svg");
        let wasm: Value =
            serde_json::from_str(replies[1]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(wasm["runtime"], "wasm");
        assert_eq!(replies[2]["result"]["isError"], true);
    }
}
