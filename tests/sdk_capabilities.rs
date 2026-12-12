//! The capability table against the shared SDK contract in
//! tests/fixtures/sdk-capabilities, for every runtime, and through the
//! `docsvg capabilities` command.

use std::path::Path;
use std::process::Command;

use document_svg::capabilities::{
    BYTES_FORMATS, ERROR_CODES, Runtime, capabilities, error_code_of_message,
};
use document_svg::{ByteConvertLimits, ConvertOptions, Error, convert_bytes};
use serde_json::Value;

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn contract() -> Value {
    let text =
        std::fs::read_to_string(repository().join("tests/fixtures/sdk-capabilities/contract.json"))
            .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn runtimes_support_levels_and_operations_follow_the_contract() {
    let contract = contract();
    assert_eq!(
        strings(&contract["runtimes"]),
        Runtime::NAMES
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>()
    );
    let levels = strings(&contract["support_levels"]);
    let operations = strings(&contract["operations"]);
    let native_only = strings(&contract["native_only_operations"]);
    for runtime in Runtime::ALL {
        let table = capabilities(runtime);
        let json = serde_json::to_value(&table).unwrap();
        assert_eq!(json["schema"], contract["capabilities"]["schema"]);
        assert_eq!(
            json["schema_version"],
            contract["capabilities"]["schema_version"]
        );
        assert_eq!(json["runtime"], runtime.name());
        let ids: Vec<String> = table
            .operations
            .iter()
            .map(|operation| operation.id.to_owned())
            .collect();
        assert_eq!(ids, operations, "{runtime:?}");
        for operation in json["operations"].as_array().unwrap() {
            let status = operation["status"].as_str().unwrap();
            assert!(levels.iter().any(|level| level == status));
            if status == "unsupported" {
                assert_eq!(operation["access"], "none", "{runtime:?} {operation}");
                assert!(operation["reason"].is_string(), "{runtime:?} {operation}");
            } else {
                assert!(
                    operation["entry_point"].is_string(),
                    "{runtime:?} {operation}"
                );
            }
            assert!(
                !operation["alternatives"]
                    .as_array()
                    .unwrap()
                    .contains(&Value::from(runtime.name())),
                "an operation does not name its own runtime as an alternative"
            );
        }
        for format in json["input_formats"].as_array().unwrap() {
            assert_ne!(format["text_positions"], "supported", "{format}");
            assert!(
                levels
                    .iter()
                    .any(|level| format["convertible"] == level.as_str())
            );
        }
        if runtime == Runtime::Wasm {
            for id in &native_only {
                let operation = table.operation(id).unwrap();
                assert!(!table.supports(id), "{id} in the browser");
                assert!(operation.reason.is_some(), "{id}");
                assert!(!operation.alternatives.is_empty(), "{id}");
            }
        }
    }
}

#[test]
fn bytes_formats_are_the_formats_convert_bytes_reads() {
    let contract = contract();
    let listed: Vec<(String, Vec<String>)> = contract["bytes_formats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|format| {
            (
                format["source_format"].as_str().unwrap().to_owned(),
                strings(&format["extensions"]),
            )
        })
        .collect();
    let declared: Vec<(String, Vec<String>)> = BYTES_FORMATS
        .iter()
        .map(|format| {
            (
                format.source_format.to_owned(),
                format
                    .extensions
                    .iter()
                    .map(|ext| ext.to_string())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(listed, declared);

    // Every runtime that reads from memory lists exactly these, first and in
    // this order, under the source_format name the report uses.
    for runtime in [
        Runtime::Native,
        Runtime::Node,
        Runtime::Python,
        Runtime::Wasm,
    ] {
        let table = capabilities(runtime);
        let bytes: Vec<(String, Vec<String>)> = table
            .input_formats
            .iter()
            .filter(|format| serde_json::to_value(&format.routes).unwrap()["bytes"] == "supported")
            .map(|format| (format.id.clone(), format.extensions.clone()))
            .collect();
        assert_eq!(bytes, declared, "{runtime:?}");
    }

    // The source_format a conversion reports is the id listed. A PDF is
    // enough to check the name; the format tests cover the others.
    let pdf = std::fs::read(repository().join("tests/fixtures/sample_browser.pdf")).unwrap();
    let report = convert_bytes(
        "sample_browser.pdf",
        &pdf,
        &ConvertOptions::default(),
        ByteConvertLimits::default(),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        report.source_format.to_string().to_ascii_lowercase(),
        BYTES_FORMATS[0].source_format
    );

    // Anything else is refused as unsupported, not read some other way.
    let error = convert_bytes(
        "drawing.dxf",
        b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n",
        &ConvertOptions::default(),
        ByteConvertLimits::default(),
        |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(error.code(), "unsupported_input", "{error}");
}

#[test]
fn error_codes_match_the_contract_and_the_core_messages() {
    let contract = contract();
    let listed: Vec<(String, Option<String>)> = contract["error_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|code| {
            (
                code["code"].as_str().unwrap().to_owned(),
                code["message_prefix"].as_str().map(str::to_owned),
            )
        })
        .collect();
    let declared: Vec<(String, Option<String>)> = ERROR_CODES
        .iter()
        .map(|(code, prefix, _)| (code.to_string(), prefix.map(str::to_owned)))
        .collect();
    assert_eq!(listed, declared);

    let samples = [
        Error::InvalidInput("x".into()),
        Error::Unsupported("x".into()),
        Error::LimitExceeded("x".into()),
        Error::Io(std::io::Error::other("x")),
    ];
    for error in samples {
        let message = error.to_string();
        assert_eq!(error_code_of_message(&message), error.code(), "{message}");
        let (_, prefix, _) = ERROR_CODES
            .iter()
            .find(|(code, _, _)| *code == error.code())
            .unwrap();
        assert!(message.starts_with(prefix.unwrap()), "{message}");
    }
    assert_eq!(error_code_of_message("something else"), "internal");
}

#[test]
fn provenance_partial_and_host_events_are_described() {
    let contract = contract();
    assert_eq!(
        strings(&contract["provenance"]["text_span_origins"]),
        ["converter", "svg-estimate"]
    );
    assert_eq!(
        strings(&contract["host_events"]["names"]),
        ["ready", "page", "done", "error", "close", "replace"]
    );
    let viewer =
        std::fs::read_to_string(repository().join("bindings/wasm/web/docsvg-viewer.js")).unwrap();
    for name in strings(&contract["host_events"]["names"]) {
        assert!(
            viewer.contains(&format!("#emit('{name}'")) || name == "error",
            "the viewer dispatches docsvg-{name}"
        );
    }
}

#[test]
fn the_command_prints_the_same_table() {
    for runtime in ["cli", "node", "wasm"] {
        let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .args(["capabilities", "--runtime", runtime, "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let printed: Value = serde_json::from_slice(&output.stdout).unwrap();
        let expected =
            serde_json::to_value(capabilities(Runtime::from_name(runtime).unwrap())).unwrap();
        assert_eq!(printed, expected, "{runtime}");
    }
    let human = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .arg("capabilities")
        .output()
        .unwrap();
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("convert_bytes"), "{text}");
    let refused = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["capabilities", "--runtime", "fortran"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
}
