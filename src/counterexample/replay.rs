//! Reading a dataset back and judging its traces again.

use super::generate::{assertions_of, contract_value, status_of};
use super::model::{Case, Manifest, ReplayCase, ReplayReport, ReplaySummary};
use super::vary::{self, diff, make_contract};
use super::{REPLAY_FORMAT, VERSION, parse_case, parse_spec};
use crate::sdk::manifest::sha256_hex;
use crate::simtest::{Refusal, contract_sha256, evaluate, parse_contract};

/// Reads a file by its path in a dataset, or a trace by case id.
pub type ReadFile<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

/// Reads a dataset back and judges its traces again, without running
/// anything:
///
/// 1. every file the manifest lists must be there with its SHA-256
///    (`missing_file`, `stale_file`), and with `drawing`, the drawing must
///    be the revision the dataset was made from (`stale_document`);
/// 2. each case's contract is made again from `base.contract.json`,
///    `spec.json` and the case's adopted values, and compared with the
///    recorded hash and changes;
/// 3. each recorded trace is judged again against that contract (origin
///    `replay`), and its result compared byte for byte with the recorded
///    one — or, with `external`, the trace another runner wrote for the
///    case id is judged instead (origin `external`) and its verdicts
///    compared with the recorded ones.
///
/// `read` returns a dataset file's bytes by its path in the dataset;
/// `external` returns another runner's trace for a case id.
///
/// # Errors
///
/// When `manifest.json` cannot be read as a manifest of this version.
pub fn replay(
    read: ReadFile<'_>,
    drawing: Option<&[u8]>,
    external: Option<ReadFile<'_>>,
) -> Result<ReplayReport, Refusal> {
    let manifest_bytes = read("manifest.json").ok_or_else(|| {
        Refusal::new(
            "missing_file",
            Some("manifest.json"),
            "the dataset has no manifest.json",
        )
    })?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        Refusal::new("invalid_dataset", Some("manifest.json"), error.to_string())
    })?;
    if manifest.format != super::DATASET_FORMAT || manifest.version != VERSION {
        return Err(Refusal::new(
            "invalid_dataset",
            Some("manifest.json"),
            format!("this build reads {} {VERSION}", super::DATASET_FORMAT),
        ));
    }
    let mut report = ReplayReport {
        format: REPLAY_FORMAT.into(),
        version: VERSION.into(),
        spec_id: manifest.spec_id.clone(),
        manifest_sha256: sha256_hex(&manifest_bytes),
        origin: if external.is_some() { "external" } else { "replay" }.into(),
        scene_check: if drawing.is_some() { "checked" } else { "not_checked" }.into(),
        files_checked: 0,
        refusals: Vec::new(),
        cases: Vec::new(),
        summary: ReplaySummary::default(),
        note: "nothing was run: recorded traces were judged again against contracts made again from the base contract; a new run of the policy would be a new dataset".into(),
    };
    for entry in &manifest.files {
        match read(&entry.path) {
            None => report.refusals.push(Refusal::new(
                "missing_file",
                Some(&entry.path),
                format!("{} is listed in the manifest but missing", entry.path),
            )),
            Some(bytes) => {
                report.files_checked += 1;
                let sha = sha256_hex(&bytes);
                if sha != entry.sha256 {
                    report.refusals.push(Refusal::new(
                        "stale_file",
                        Some(&entry.path),
                        format!(
                            "{} is {sha}, the manifest recorded {}; the dataset changed after it was written",
                            entry.path, entry.sha256
                        ),
                    ));
                }
            }
        }
    }
    if let Some(drawing) = drawing {
        let sha = sha256_hex(drawing);
        if sha != manifest.scene.drawing_sha256 {
            report.refusals.push(Refusal::new(
                "stale_document",
                Some("scene.drawing_sha256"),
                format!(
                    "the drawing is revision {sha}, the dataset was made from {}",
                    manifest.scene.drawing_sha256
                ),
            ));
        }
    }
    if !report.refusals.is_empty() {
        return Ok(report);
    }
    let text = |path: &str| -> Result<String, Refusal> {
        read(path)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or_else(|| {
                Refusal::new("missing_file", Some(path), format!("{path} cannot be read"))
            })
    };
    let prepared = (|| -> Result<_, Refusal> {
        let spec = parse_spec(&text("spec.json")?)?;
        let base = parse_contract(&text("base.contract.json")?)?;
        if contract_sha256(&base) != manifest.scene.contract_sha256 {
            return Err(Refusal::new(
                "stale_contract",
                Some("base.contract.json"),
                "the base contract is not the one the manifest records",
            ));
        }
        let parameters = vary::resolve(&spec, &base).map_err(|mut refusals| refusals.remove(0))?;
        let mut cases: Vec<Case> = Vec::new();
        for (number, line) in text("cases.jsonl")?.lines().enumerate() {
            cases.push(parse_case(line).map_err(|error| {
                Refusal::new(
                    "invalid_dataset",
                    Some("cases.jsonl"),
                    format!("line {}: {error}", number + 1),
                )
            })?);
        }
        Ok((base, parameters, cases))
    })();
    let (base, parameters, cases) = match prepared {
        Ok(prepared) => prepared,
        Err(refusal) => {
            report.refusals.push(refusal);
            return Ok(report);
        }
    };
    let base_value = contract_value(&base);
    for case in &cases {
        report.summary.cases += 1;
        let adopted: Option<Vec<f64>> = case.values.iter().map(|v| v.adopted).collect();
        let order_ok = case.values.len() == parameters.len()
            && case
                .values
                .iter()
                .zip(&parameters)
                .all(|(v, p)| v.parameter == p.info.id);
        let contract = adopted
            .filter(|_| order_ok)
            .map(|values| make_contract(&base, &parameters, &values));
        let mut replayed = ReplayCase {
            id: case.id.clone(),
            recorded_status: case.status,
            origin: "not_run".into(),
            contract: "not_made".into(),
            changes_match: case.changes.is_empty(),
            status: None,
            result: "not_run".into(),
            trace_sha256: None,
            verdicts_changed: Vec::new(),
            refusals: Vec::new(),
        };
        if let Some(contract) = &contract {
            let sha = contract_sha256(contract);
            replayed.contract = if case.contract_sha256.as_deref() == Some(sha.as_str()) {
                "same"
            } else {
                "different"
            }
            .into();
            replayed.changes_match = diff(&base_value, &contract_value(contract)) == case.changes;
        } else if case.contract_sha256.is_some() {
            replayed.contract = "different".into();
        }
        if let (Some(run), Some(contract)) = (&case.run, &contract) {
            let trace = match external {
                Some(external) => external(&case.id),
                None => case.files.trace.as_deref().and_then(read),
            };
            let Some(trace) = trace.and_then(|bytes| String::from_utf8(bytes).ok()) else {
                replayed.origin = report.origin.clone();
                replayed.result = "missing_trace".into();
                report.summary.missing_trace += 1;
                report.cases.push(replayed);
                continue;
            };
            replayed.origin = report.origin.clone();
            replayed.trace_sha256 = Some(sha256_hex(trace.as_bytes()));
            let result = evaluate(contract, &trace);
            replayed.refusals = result.refusals.clone();
            replayed.status = Some(status_of(&result));
            report.summary.judged += 1;
            let judged = assertions_of(&result);
            for recorded in &case.assertions {
                let now = judged
                    .iter()
                    .find(|a| a.id == recorded.id)
                    .map(|a| a.verdict);
                if now != Some(recorded.verdict) {
                    replayed.verdicts_changed.push(recorded.id.clone());
                }
            }
            let same = if external.is_some() {
                replayed.result = "compared_verdicts".into();
                replayed.verdicts_changed.is_empty() && replayed.status == Some(case.status)
            } else {
                let bytes = result.to_json().unwrap_or_default();
                let same = sha256_hex(bytes.as_bytes()) == run.result_sha256;
                replayed.result = if same { "same" } else { "different" }.into();
                same
            };
            if same {
                report.summary.same += 1;
            } else {
                report.summary.different += 1;
            }
        } else {
            report.summary.not_run += 1;
        }
        report.cases.push(replayed);
    }
    Ok(report)
}
