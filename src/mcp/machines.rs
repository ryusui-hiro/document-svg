//! The tools for machines and the geometry behind them: make a plate from
//! outlines (fabricate_profile), test a simulation contract and look for
//! counterexamples (simtest, counterexample), link firmware traces to a
//! drawing (firmware_trace), sweep geometry kernels (kernel_eval), turn a
//! floor plan into a robot map (spatial_map) and plan work for a two-axis
//! machine (plan_work).
//!
//! No robot, ROS or machine is driven from here. Their schemas live beside
//! them, and [`super::tools`] lists them where they have always been.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, Server};

impl Server {
    /// Builds an index between SVG elements, an action log and firmware
    /// instruction traces in memory, or reads one, and answers a query of
    /// it. Nothing is written and nothing is run.
    pub(super) fn firmware_trace(&self, arguments: &Value) -> Result<Value, String> {
        use crate::fwtrace::{
            IndexSources, MAX_DOCUMENT_BYTES, Query, QueryOptions, TraceInput, build_index,
            check_index, parse_index, query,
        };
        let read = |path: &str| -> Result<Vec<u8>, String> {
            let path = self.allowed(path)?;
            let size = std::fs::metadata(&path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > MAX_DOCUMENT_BYTES as u64 {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(&path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let svg = arguments["svg"].as_str().map(read).transpose()?;
        let index = if let Some(path) = arguments["index"].as_str() {
            let text = String::from_utf8(read(path)?).map_err(|_| "the index is not UTF-8")?;
            let index = parse_index(&text).map_err(|refusal| refusal.to_string())?;
            let refusals = check_index(&index, svg.as_deref(), None);
            if !refusals.is_empty() {
                return Ok(json!([{"type": "text", "text": format!(
                    "Refused: the index is not of this drawing:\n{}",
                    json!({"ok": false, "refusals": refusals})
                )}]));
            }
            index
        } else {
            let session = read(
                arguments["session"]
                    .as_str()
                    .ok_or("give index (an index file) or session, actions and instructions")?,
            )?;
            let actions = read(arguments["actions"].as_str().ok_or("actions is required")?)?;
            let symbols = arguments["symbols"].as_str().map(read).transpose()?;
            let given: Vec<String> = match &arguments["instructions"] {
                Value::String(one) => vec![one.clone()],
                Value::Array(many) => many
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or("instructions are paths")
                    })
                    .collect::<Result<_, _>>()?,
                _ => {
                    return Err(
                        "instructions is required: a path or a list of [STREAM=]paths".into(),
                    );
                }
            };
            let mut traces = Vec::new();
            for item in &given {
                let (stream, path) = match item.split_once('=') {
                    Some((stream, path)) if !stream.is_empty() && !stream.contains('/') => {
                        (Some(stream.to_string()), path)
                    }
                    _ => (None, item.as_str()),
                };
                traces.push((stream, read(path)?));
            }
            match build_index(&IndexSources {
                session: &session,
                actions: &actions,
                instructions: traces
                    .iter()
                    .map(|(stream, bytes)| TraceInput {
                        stream: stream.as_deref(),
                        bytes,
                    })
                    .collect(),
                symbols: symbols.as_deref(),
                svg: svg.as_deref(),
                cancel: None,
            }) {
                Ok(index) => index,
                Err(refusals) => {
                    return Ok(json!([{"type": "text", "text": format!(
                        "Refused: the logs are not joined (another run, revision, calibration, frame or build):\n{}",
                        json!({"ok": false, "refusals": refusals})
                    )}]));
                }
            }
        };
        if arguments["query"].is_null() {
            let count = |status: crate::fwtrace::LinkStatus| {
                index.links.iter().filter(|l| l.status == status).count()
            };
            let summary = json!({
                "run_id": index.run_id,
                "status": index.status,
                "source_check": index.source_check,
                "build_id": index.firmware.build_id,
                "elements": index.elements,
                "operations": index.operations.len(),
                "spans": index.spans.len(),
                "links": {
                    "confirmed": count(crate::fwtrace::LinkStatus::Confirmed),
                    "probable": count(crate::fwtrace::LinkStatus::Probable),
                    "ambiguous": count(crate::fwtrace::LinkStatus::Ambiguous),
                },
                "unresolved": index.unresolved,
                "flags": index.flags,
                "streams": index.streams,
            });
            return Ok(json!([{"type": "text", "text": format!(
                "The index of the run (links are correspondences with evidence, not causes); give query to ask it:\n{summary}"
            )}]));
        }
        let question: Query = serde_json::from_value(arguments["query"].clone())
            .map_err(|problem| format!("query: {problem}"))?;
        let options = QueryOptions {
            limit: arguments["limit"].as_u64().map(|n| n as usize),
            cursor: arguments["cursor"].as_u64().unwrap_or(0) as usize,
        };
        let result = query(&index, &question, &options);
        let body = serde_json::to_value(&result).map_err(|problem| problem.to_string())?;
        Ok(json!([{"type": "text", "text": format!(
            "Related records with each link's method, status, confidence and evidence; an empty answer says why:\n{body}"
        )}]))
    }

    /// Checks a simulation test contract before running, runs it on the
    /// built-in kinematic adapter, or judges a recorded trace against it.
    /// Nothing is written; the result comes back as JSON.
    pub(super) fn simtest(&self, arguments: &Value) -> Result<Value, String> {
        use crate::simtest::{
            Calibration, KinematicAdapter, MAX_DOCUMENT_BYTES, SimAdapter, check_source, evaluate,
            parse_contract, preflight, simulate,
        };
        let read = |key: &str, limit: u64| -> Result<Option<Vec<u8>>, String> {
            let Some(path) = arguments[key].as_str() else {
                return Ok(None);
            };
            let path = self.allowed(path)?;
            let size = std::fs::metadata(&path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(&path)
                .map(Some)
                .map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let text = match (&arguments["contract"], arguments["path"].as_str()) {
            (Value::Object(_), _) => arguments["contract"].to_string(),
            (Value::String(text), _) => text.clone(),
            (Value::Null, Some(_)) => {
                let bytes = read("path", MAX_DOCUMENT_BYTES as u64)?.unwrap_or_default();
                String::from_utf8(bytes).map_err(|_| "the contract is not UTF-8".to_string())?
            }
            _ => {
                return Err("give path (a contract file) or contract (the contract itself)".into());
            }
        };
        let contract = parse_contract(&text).map_err(|refusal| refusal.to_string())?;
        let svg = read("svg", crate::fabrication::MAX_SOURCE_BYTES)?;
        let adapter = match arguments["calibration"].as_str() {
            None => KinematicAdapter::new(),
            Some(text) => {
                let (id, version) = text
                    .split_once('@')
                    .filter(|(id, version)| !id.is_empty() && !version.is_empty())
                    .ok_or("calibration is ID@VERSION")?;
                KinematicAdapter::with_calibration(Calibration {
                    id: id.into(),
                    version: version.into(),
                })
            }
        };
        let action = arguments["action"].as_str().unwrap_or("check");
        let (preface, body) = match action {
            "check" => {
                let mut refusals = preflight(&contract, &adapter.capabilities());
                if let Some(svg) = &svg {
                    refusals.extend(check_source(&contract, svg));
                }
                (
                    if refusals.is_empty() {
                        "The contract can run on the kinematic adapter; nothing was run."
                    } else {
                        "Refused before running; nothing was run:"
                    },
                    json!({"ok": refusals.is_empty(), "source_check": if svg.is_some() { "checked" } else { "not_checked" }, "refusals": refusals}),
                )
            }
            "run" => {
                let (_, result) = simulate(&contract, &adapter, svg.as_deref());
                (
                    "Run on the built-in kinematic adapter, a fake (not a virtual MCU or physics engine), in virtual time:",
                    serde_json::to_value(&result).map_err(|problem| problem.to_string())?,
                )
            }
            "evaluate" => {
                let trace = read("trace", MAX_DOCUMENT_BYTES as u64)?
                    .ok_or("evaluate needs trace, a JSON Lines trace file")?;
                let trace =
                    String::from_utf8(trace).map_err(|_| "the trace is not UTF-8".to_string())?;
                let mut result = evaluate(&contract, &trace);
                if let Some(svg) = &svg {
                    let stale = check_source(&contract, svg);
                    if !stale.is_empty() {
                        result.refusals.extend(stale);
                        result.run.status = crate::simtest::RunStatus::Refused;
                        result.assertions.clear();
                        result.summary = Default::default();
                    }
                    result.source_check = "checked".into();
                }
                (
                    "The recorded trace judged against the contract, in virtual time:",
                    serde_json::to_value(&result).map_err(|problem| problem.to_string())?,
                )
            }
            other => return Err(format!("action is check, run or evaluate, not {other:?}")),
        };
        Ok(json!([{"type": "text", "text": format!("{preface}\n{body}")}]))
    }

    /// Checks a counterexample specification against its scene, or
    /// generates and judges its cases in memory and returns the manifest
    /// and the cases. Nothing is written.
    pub(super) fn counterexample(&self, arguments: &Value) -> Result<Value, String> {
        use crate::counterexample::{Inputs, MAX_SPEC_BYTES, check, generate, parse_spec};
        use crate::simtest::KinematicAdapter;
        let read = |path: &Path, limit: u64| -> Result<Vec<u8>, String> {
            let size = std::fs::metadata(path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let spec_path = self.allowed(
            arguments["path"]
                .as_str()
                .ok_or("give path, a counterexample specification file")?,
        )?;
        let text = String::from_utf8(read(&spec_path, MAX_SPEC_BYTES as u64)?)
            .map_err(|_| "the specification is not UTF-8".to_string())?;
        let spec = parse_spec(&text).map_err(|refusal| refusal.to_string())?;
        let folder = spec_path.parent().unwrap_or(Path::new("."));
        let beside = |relative: &str| -> Result<PathBuf, String> {
            self.allowed(&folder.join(relative).to_string_lossy())
        };
        let limit = crate::fabrication::MAX_SOURCE_BYTES;
        let mut inputs = Inputs {
            drawing: read(&beside(&spec.scene.drawing.path)?, limit)?,
            contract: read(
                &beside(&spec.scene.contract.path)?,
                crate::simtest::MAX_DOCUMENT_BYTES as u64,
            )?,
            assets: std::collections::BTreeMap::new(),
        };
        for asset in &spec.scene.assets {
            if let Ok(path) = beside(&asset.path)
                && let Ok(bytes) = read(&path, limit)
            {
                inputs.assets.insert(asset.id.clone(), bytes);
            }
        }
        let adapter = KinematicAdapter::new();
        match arguments["action"].as_str().unwrap_or("check") {
            "check" => {
                let body = match check(&spec, &inputs, &adapter) {
                    Ok(prepared) => {
                        json!({"ok": true, "scene": prepared.scene, "omitted": prepared.omitted, "refusals": []})
                    }
                    Err(refusals) => json!({"ok": false, "refusals": refusals}),
                };
                Ok(
                    json!([{"type": "text", "text": format!("Checked against the scene; nothing was generated or run.\n{body}")}]),
                )
            }
            "generate" => {
                let body = match generate(&spec, &inputs, &adapter) {
                    Ok(dataset) => {
                        json!({"ok": true, "manifest": dataset.manifest, "cases": dataset.cases})
                    }
                    Err(refusals) => json!({"ok": false, "refusals": refusals}),
                };
                Ok(
                    json!([{"type": "text", "text": format!("Cases generated and run in memory on the built-in kinematic adapter, a fake in virtual time; nothing was written (docsvg counterexample generate writes the dataset).\n{body}")}]),
                )
            }
            other => Err(format!("action is check or generate, not {other:?}")),
        }
    }

    /// Runs a kernel evaluation plan, compares two kernels or attaches an
    /// external measurement trace, returning the result without writing.
    pub(super) fn kernel_eval(&self, arguments: &Value) -> Result<Value, String> {
        use crate::kernel_eval::{
            ImportOptions, MAX_DOCUMENT_BYTES, builtin_kernels, compare, evaluate_with,
            import_trace, parse_report, to_json,
        };
        let read = |path: &Path, limit: u64| -> Result<Vec<u8>, String> {
            let size = std::fs::metadata(path)
                .map_err(|problem| format!("{}: {problem}", path.display()))?
                .len();
            if size > limit {
                return Err(format!("{} is too large to read", path.display()));
            }
            std::fs::read(path).map_err(|problem| format!("{}: {problem}", path.display()))
        };
        let text_of = |key: &str| -> Result<String, String> {
            let path = self.allowed(
                arguments[key]
                    .as_str()
                    .ok_or(format!("give {key}, a file"))?,
            )?;
            String::from_utf8(read(&path, MAX_DOCUMENT_BYTES as u64)?)
                .map_err(|_| format!("{key} is not UTF-8"))
        };
        let report_of = |key: &str| -> Result<crate::kernel_eval::Report, String> {
            parse_report(&text_of(key)?).map_err(|refusal| refusal.to_string())
        };
        let refused = |refusals: &[crate::kernel_eval::Refusal]| json!([{"type": "text", "text": format!("Refused; nothing was run, imported or ranked:\n{}", json!({"ok": false, "refusals": refusals}))}]);
        match arguments["action"].as_str().unwrap_or("run") {
            "run" => {
                let plan_path = self.allowed(
                    arguments["path"]
                        .as_str()
                        .ok_or("give path, a kernel evaluation plan file")?,
                )?;
                let text = String::from_utf8(read(&plan_path, MAX_DOCUMENT_BYTES as u64)?)
                    .map_err(|_| "the plan is not UTF-8".to_string())?;
                let folder = plan_path.parent().unwrap_or(Path::new(".")).to_path_buf();
                let case = |relative: &str| -> Result<Vec<u8>, String> {
                    let path = self.allowed(&folder.join(relative).to_string_lossy())?;
                    read(&path, crate::fabrication::MAX_SOURCE_BYTES)
                };
                Ok(match evaluate_with(&text, &case, &builtin_kernels()) {
                    Ok(report) => {
                        json!([{"type": "text", "text": format!("Evaluated in memory; costs are counted by docsvg (abstract instructions, points, bytes, pixels), not measured on a CPU. Nothing was written (docsvg kernel-eval run writes report.json and pareto.svg).\n{}", to_json(&report))}])
                    }
                    Err(refusals) => refused(&refusals),
                })
            }
            "compare" => {
                let base = report_of("report")?;
                let candidate = if arguments["candidate"].is_string() {
                    report_of("candidate")?
                } else {
                    base.clone()
                };
                Ok(
                    match compare(
                        &base,
                        &candidate,
                        arguments["base_kernel"].as_str(),
                        arguments["candidate_kernel"].as_str(),
                    ) {
                        Ok(comparison) => {
                            json!([{"type": "text", "text": format!("Quality is judged first: a candidate that is cheaper only by losing quality is rejected.\n{}", to_json(&comparison))}])
                        }
                        Err(refusals) => refused(&refusals),
                    },
                )
            }
            "import" => {
                let report = report_of("report")?;
                let trace = text_of("trace")?;
                let options = ImportOptions {
                    expected_build: arguments["expect_build"].as_str().map(str::to_string),
                };
                Ok(match import_trace(&report, &trace, &options) {
                    Ok(updated) => {
                        json!([{"type": "text", "text": format!("Imported in memory; the numbers are the trace's own, not verified by docsvg. Nothing was written.\n{}", to_json(&updated))}])
                    }
                    Err(refusals) => refused(&refusals),
                })
            }
            other => Err(format!("action is run, compare or import, not {other:?}")),
        }
    }

    /// A JSON object given inline under `key`, or read from `key_path`.
    fn object_argument(&self, arguments: &Value, key: &str) -> Result<Value, String> {
        match (&arguments[key], arguments[format!("{key}_path")].as_str()) {
            (Value::Object(_), _) => Ok(arguments[key].clone()),
            (Value::String(text), _) => serde_json::from_str(text)
                .map_err(|problem| format!("{key} is not JSON: {problem}")),
            (_, Some(path)) => {
                let path = self.allowed(path)?;
                let bytes = crate::convert::read_limited_file(&path, MAX_LINE_BYTES as u64, key)
                    .map_err(|problem| problem.to_string())?;
                serde_json::from_slice(&bytes)
                    .map_err(|problem| format!("{} is not JSON: {problem}", path.display()))
            }
            _ => Err(format!("give {key} (the JSON) or {key}_path")),
        }
    }

    /// Plans physical work from an SVG and checks it against the machine;
    /// sends nothing and writes nothing.
    pub(super) fn plan_work(&self, arguments: &Value) -> Result<Value, String> {
        use crate::work_ir::{self, MachineProfile, WorkDocument, WorkJob};
        let input = self.allowed(
            arguments["input"]
                .as_str()
                .ok_or("input is required: the SVG drawing")?,
        )?;
        let job: WorkJob = serde_json::from_value(self.object_argument(arguments, "job")?)
            .map_err(|problem| format!("job is not a work job: {problem}"))?;
        let profile: MachineProfile =
            serde_json::from_value(self.object_argument(arguments, "profile")?)
                .map_err(|problem| format!("profile is not a machine profile: {problem}"))?;
        let document = WorkDocument::open(
            &input,
            arguments["document_id"].as_str().map(str::to_string),
        )
        .map_err(|problem| problem.to_string())?;
        let plan = work_ir::plan(&document, &job, &profile);
        let adapter = arguments["adapter"].as_str().unwrap_or("simulation");
        let options = work_ir::ExecuteOptions {
            display_revision: arguments["display_revision"].as_str().map(str::to_string),
            allow_draft: adapter == "simulation",
            ..work_ir::ExecuteOptions::default()
        };
        let check = if plan.status == crate::sdk::recipe::RunStatus::Planned {
            let result = match adapter {
                "gcode" => work_ir::preflight(
                    &plan,
                    &profile,
                    &work_ir::gcode::GcodeCapabilities,
                    &options,
                ),
                "simulation" => {
                    let simulation = work_ir::SimulationAdapter::new(&profile, &plan, None);
                    work_ir::preflight(&plan, &profile, &simulation, &options)
                }
                other => return Err(format!("adapter is simulation or gcode, not {other:?}")),
            };
            match result {
                Ok(()) => format!("ready for {adapter}"),
                Err(refusal) => format!("refused for {adapter}: {refusal}"),
            }
        } else {
            format!("{}: {}", plan.status.name(), plan.reasons.join("; "))
        };
        let summary = &plan.summary;
        Ok(json!([{"type": "text", "text": format!(
            "{} {}; {check}. {} operation(s): {} trace(s) ({} closed), {} move(s), {} capture(s), {} skipped; largest flattening deviation {} {}. Simulate, write G-code and resume runs with docsvg work.\n{}",
            plan.plan_id,
            plan.status.name(),
            summary.operations,
            summary.traces,
            summary.closed_contours,
            summary.moves,
            summary.captures,
            summary.skipped,
            summary.max_deviation,
            plan.units.length,
            serde_json::to_string_pretty(&plan).unwrap_or_default()
        )}]))
    }

    /// Make a plate with through holes from the closed outlines of an SVG
    /// or DXF drawing, or again from a fabrication.json with changed
    /// parameters. A proposal is recorded, and applied only on request; code
    /// in it is never run.
    pub(super) fn fabricate(&self, arguments: &Value) -> Result<Value, String> {
        use crate::fabrication::{self, ExportFormat, HoleSpec, Origin, PlanOptions, Status, Unit};
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output is required: the folder for fabrication.json and the files")?,
        )?;
        let formats = match &arguments["formats"] {
            Value::Null => None,
            Value::Array(list) => Some(
                list.iter()
                    .map(|item| {
                        item.as_str()
                            .and_then(ExportFormat::from_name)
                            .ok_or_else(|| {
                                format!("formats are among {}", ExportFormat::NAMES.join(", "))
                            })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            ),
            _ => return Err("formats is a list such as [\"stl\", \"dxf\"]".into()),
        };
        let number = |key: &str| -> Result<Option<f64>, String> {
            match &arguments[key] {
                Value::Null => Ok(None),
                value => value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or_else(|| format!("{key} is a number")),
            }
        };
        let mut document = if let Some(plan) = arguments["plan"].as_str() {
            let plan = self.allowed(plan)?;
            let mut document = fabrication::load(&fabrication::document_path(&plan))
                .map_err(|problem| format!("could not read the plan: {problem}"))?;
            if let Some(formats) = formats {
                document.exports = formats;
            }
            document
        } else {
            let input = self.allowed(
                arguments["input"]
                    .as_str()
                    .ok_or("give input (an SVG or DXF drawing) or plan (a fabrication.json)")?,
            )?;
            let mut options = PlanOptions::default();
            if let Some(unit) = arguments["unit"].as_str() {
                options.unit = Unit::from_name(unit)
                    .ok_or_else(|| format!("unit is one of {}", Unit::NAMES.join(", ")))?;
            }
            if let Some(origin) = arguments["origin"].as_str() {
                options.origin = Origin::from_name(origin)
                    .ok_or_else(|| format!("origin is one of {}", Origin::NAMES.join(", ")))?;
            }
            options.scale = number("scale")?;
            options.width = number("width")?;
            options.tolerance = number("tolerance")?;
            options.min_feature = number("min_feature")?;
            options.rotate_deg = number("rotate_deg")?;
            if let Some(thickness) = number("thickness")? {
                options.thickness = thickness;
            }
            options.assume_css_units = arguments["assume_css_units"].as_bool().unwrap_or(false);
            options.skip_unusable = arguments["skip_unusable"].as_bool().unwrap_or(false);
            if let Some(list) = arguments["holes"].as_array() {
                for (index, hole) in list.iter().enumerate() {
                    let field = |key: &str| hole[key].as_f64().filter(|v| v.is_finite());
                    let (Some(x), Some(y), Some(diameter)) =
                        (field("x"), field("y"), field("diameter"))
                    else {
                        return Err(format!("holes[{index}] is not {{x, y, diameter}}"));
                    };
                    options.holes.push(HoleSpec { x, y, diameter });
                }
            }
            if let Some(formats) = formats {
                options.exports = formats;
            }
            fabrication::plan(&input, &options).map_err(|problem| {
                format!(
                    "could not read the outline of {}: {problem}",
                    input.display()
                )
            })?
        };
        if let Some(proposal) = arguments.get("proposal").filter(|value| !value.is_null()) {
            let apply = arguments["accept_proposal"].as_bool().unwrap_or(false);
            fabrication::attach_proposal(&mut document, proposal, apply)
                .map_err(|problem| problem.to_string())?;
        }
        if let Some(changes) = arguments["set"].as_object() {
            for (name, value) in changes {
                let value = value
                    .as_f64()
                    .ok_or_else(|| format!("set.{name} is not a number"))?;
                fabrication::set_parameter(&mut document, name, value)
                    .map_err(|problem| problem.to_string())?;
            }
        }
        let document = fabrication::execute(&document, &output)
            .map_err(|problem| format!("could not write into {}: {problem}", output.display()))?;
        let result = document.result.as_ref().ok_or("no result")?;
        let summary = json!({
            "status": result.status,
            "reasons": result.reasons,
            "folder": output,
            "frame": {"unit": document.frame.unit, "scale_status": document.frame.scale_status, "scale_basis": document.frame.scale_basis},
            "model": result.model,
            "outputs": result.outputs.iter().map(|out| json!({
                "path": out.path, "capability": out.capability, "editable": out.editable,
                "readback_passed": out.readback.as_ref().map(|r| r.passed),
            })).collect::<Vec<_>>(),
            "parameters": document.parameters,
            "proposal": document.proposal.as_ref().map(|p| json!({"status": p.status, "reasons": p.reasons})),
        });
        let text = format!(
            "{}\nChange a parameter and make the part again with plan {:?} and set.\n{}",
            fabrication::describe(&document),
            output.join("fabrication.json"),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        if result.status == Status::Ok {
            Ok(json!([{"type": "text", "text": text}]))
        } else {
            Err(text)
        }
    }

    /// Turn a calibrated SVG or DXF floor plan into a Nav2 map, keepout mask
    /// and zones, read back; refusals come back as errors with reasons.
    pub(super) fn spatial_map(&self, arguments: &Value) -> Result<Value, String> {
        use crate::spatial::{self, Status};
        let input = self.allowed(
            arguments["input"]
                .as_str()
                .ok_or("input is required: an SVG or DXF floor plan")?,
        )?;
        let output = self.allowed(
            arguments["output"]
                .as_str()
                .ok_or("output is required: the folder for the map files")?,
        )?;
        let spec = match &arguments["spec"] {
            Value::String(path) => spatial::load_spec(&self.allowed(path)?)
                .map_err(|problem| format!("could not read the specification: {problem}"))?,
            value @ Value::Object(_) => {
                spatial::parse_spec(&value.to_string()).map_err(|problem| problem.to_string())?
            }
            _ => {
                return Err(
                    "spec is required: a specification JSON file or object (schema document-svg/spatial-spec)"
                        .into(),
                );
            }
        };
        let manifest = spatial::build(&input, &spec, &output)
            .map_err(|problem| format!("could not read {}: {problem}", input.display()))?;
        let summary = json!({
            "status": manifest.status,
            "reasons": manifest.reasons,
            "folder": output,
            "revision": manifest.revision,
            "calibration": {
                "status": manifest.calibration.status,
                "scale_m_per_unit": manifest.calibration.scale_m_per_unit,
                "max_residual_m": manifest.calibration.max_residual_m,
            },
            "raster": manifest.raster.as_ref().map(|r| json!({
                "resolution": r.resolution, "origin": r.origin, "width": r.width, "height": r.height,
                "counts": r.counts, "keepout_cells": r.keepout_cells,
            })),
            "files": manifest.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
            "checks": manifest.checks.iter().filter(|c| c.severity != spatial::Severity::Info).collect::<Vec<_>>(),
        });
        let text = format!(
            "{}\n{}",
            spatial::describe(&manifest),
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
        if manifest.status == Status::Ok {
            Ok(json!([{"type": "text", "text": text}]))
        } else {
            Err(text)
        }
    }
}

/// The machine tool schemas, listed after plan_recipe.
pub(super) fn tools(read_only: &Value) -> Vec<Value> {
    let tools = json!([
    {
        "name": "fabricate_profile",
        "title": "Make a plate from outlines",
        "description": "Turn the closed outlines of an SVG or DXF drawing into a plate of a given thickness with round through holes, in real units, and write fabrication.json (the operation history: source reference, unit, scale, axes, origin, tolerance, the outline, parameters, any proposal and the operations profile/extrude/hole/placement), a mesh (STL, OBJ), the 2D cutting profile as DXF and a preview SVG (picture only). Every mesh and DXF is read back and its width, thickness and hole positions and diameters compared with the specification. Open contours, self-intersections, crossing contours, holes off the material and walls thinner than min_feature are refused with reasons. The size is taken from the drawing only when it declares one (SVG width in mm/cm/in, DXF $INSUNITS); otherwise give scale or width. To change the part, call again with plan (the fabrication.json) and set, e.g. {\"thickness\": 5}: the drawing is not read again. A proposal is data; code in it is never run.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "input": {"type": "string", "description": "SVG or DXF drawing, inside the folders the server may use."},
                "plan": {"type": "string", "description": "Instead of input: a fabrication.json, or the folder that holds it, to make again."},
                "output": {"type": "string", "description": "Folder for fabrication.json and the files."},
                "unit": {"type": "string", "enum": crate::fabrication::Unit::NAMES},
                "scale": {"type": "number", "exclusiveMinimum": 0, "description": "Part units per drawing unit."},
                "width": {"type": "number", "exclusiveMinimum": 0, "description": "Scale the profile uniformly to this width, in part units."},
                "assume_css_units": {"type": "boolean", "description": "Take px/pt/unitless SVG lengths at 96 px per inch; the size is marked estimated."},
                "thickness": {"type": "number", "exclusiveMinimum": 0, "description": "Default 3."},
                "holes": {"type": "array", "items": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "diameter": {"type": "number", "exclusiveMinimum": 0}}, "required": ["x", "y", "diameter"]}, "description": "Round through holes, in part units from the origin (default: lower left of the profile, +y up)."},
                "origin": {"type": "string", "enum": crate::fabrication::Origin::NAMES},
                "tolerance": {"type": "number", "exclusiveMinimum": 0, "description": "Default 0.01 mm."},
                "min_feature": {"type": "number", "minimum": 0, "description": "Thinnest wall or gap accepted. Default 0.5 mm; 0 turns the check off."},
                "rotate_deg": {"type": "number", "description": "Turn the finished part about +z."},
                "skip_unusable": {"type": "boolean", "description": "Leave out open contours, text, images, splines and blocks (listed) instead of refusing."},
                "formats": {"type": "array", "items": {"type": "string", "enum": crate::fabrication::ExportFormat::NAMES}, "description": "Default stl, dxf, svg."},
                "set": {"type": "object", "additionalProperties": {"type": "number"}, "description": "Parameters to change, such as thickness, width, scale, hole1.diameter."},
                "proposal": {"type": "object", "description": "A proposal to record: origin, prompt, summary, parameters, operations (profile, extrude, hole, placement)."},
                "accept_proposal": {"type": "boolean", "description": "Use the proposal's parameters and operations."}
            },
            "required": ["output"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    },
    {
        "name": "simtest",
        "title": "Check or run a simulation test contract",
        "description": "Work with a simulation test contract (docsvg simtest 1.0: conditions read from SVG elements by id with the drawing's document and display revisions, a frame with unit, scale, direction of +y and calibration, sensor channels with unit, range and interface, a scenario of time and region triggers with set_sensor, delay_response and observe, expectations reach, avoid, stay_within, enter, follow and state, an adapter, seed, virtual clock step and limits; `docsvg simtest schema` prints the schema). action check refuses before running: unit, frame or calibration mismatches, a stale drawing (with svg), unsupported channels, interfaces, triggers or actions. run runs it on the built-in kinematic adapter (a fake waypoint follower and point or differential-drive model, deterministic for a seed) and returns the result: each expectation pass, fail or unknown with evidence back to the SVG element ids; a run stopped by a fault or a limit is partial and leaves unknown what it does not settle. evaluate judges a recorded JSON Lines trace. Times are virtual time, not host time or hardware timing. Nothing is written; bind and overlay are in `docsvg simtest`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["check", "run", "evaluate"], "description": "Default check."},
                "path": {"type": "string", "description": "A bound contract file inside the folders the server may use."},
                "contract": {"description": "Or the contract itself.", "type": ["object", "string"]},
                "svg": {"type": "string", "description": "The drawing, to refuse a contract bound to another revision of it."},
                "trace": {"type": "string", "description": "For evaluate: a JSON Lines trace file."},
                "calibration": {"type": "string", "description": "ID@VERSION the kinematic model is calibrated as."}
            }
        },
        "annotations": read_only
    },
    {
        "name": "counterexample",
        "title": "Counterexample scenarios from an SVG scene",
        "description": "Work with a counterexample specification (docsvg counterexample 1.0: a base scene of an SVG drawing and a docsvg simtest contract made from it, the frame its numbers are in, declarative parameters translate, gap, initial_offset, sensor_dropout, sensor_noise, sensor_delay, controller_speed and run_seed with ranges or levels, a generator strategy and seed, placement constraints, proposed cases and physical properties; `docsvg counterexample schema` prints the schema). action check refuses before generating: unit, frame or calibration mismatches, a stale drawing or contract, missing or changed assets, unsupported parameters or required physical properties. generate enumerates the cases, checks each placement, runs the valid ones on the built-in kinematic adapter (a fake in virtual time), judges them with the contract's expectations, shrinks the first failure of each falsified expectation to a boundary and returns the manifest and cases: pass, fail, invalid, excluded and incomplete all counted. Nothing is written; the dataset files and overlays are written by `docsvg counterexample generate`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["check", "generate"], "description": "Default check."},
                "path": {"type": "string", "description": "The specification file inside the folders the server may use; the drawing, contract and assets it names are read beside it."}
            },
            "required": ["path"]
        },
        "annotations": read_only
    },
    {
        "name": "firmware_trace",
        "title": "Link SVG elements to firmware instruction traces",
        "description": "Index one run of a machine (docsvg trace 1.0, `docsvg trace schema`): a session (drawing revisions, robot, firmware build id, frame, calibration, clock domains with offset, drift, error and lost intervals, streams), an action log of operations on SVG element ids, JSON Lines instruction traces (or another adapter's format bound as STREAM=path) and a symbol table. Spans of instructions link to operations by the ids the firmware marked (exact_id, confirmed), else by a bounded time window on the reference clock (time_window or inferred, probable); a span that fits several operations or a lost part of the log is ambiguous and none is chosen; unsynced clocks, missing time and missing symbols are reported, never filled in. Logs of another run, drawing revision, calibration, frame or build are refused. Without query: a summary. query is {kind: element, element_id} | {kind: operation, operation_id} | {kind: time, from, to, clock?} | {kind: code, pc | range | function | line: {file, line}, build_id?}; spans are paged with limit and cursor; an empty answer says why. Nothing is written or executed; the overlay is in `docsvg trace overlay`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "index": {"type": "string", "description": "An index file written by docsvg trace index."},
                "session": {"type": "string", "description": "Or a session file, to build the index in memory."},
                "actions": {"type": "string", "description": "The action log (JSON Lines)."},
                "instructions": {"description": "Instruction traces: a path or a list of [STREAM=]paths.", "type": ["string", "array"], "items": {"type": "string"}},
                "symbols": {"type": "string", "description": "The symbol table."},
                "svg": {"type": "string", "description": "The drawing, to refuse another revision of it."},
                "query": {"type": "object", "description": "The question; omit for a summary."},
                "limit": {"type": "integer", "minimum": 1},
                "cursor": {"type": "integer", "minimum": 0}
            }
        },
        "annotations": read_only
    },
    {
        "name": "kernel_eval",
        "title": "Kernel output quality against cost",
        "description": "Evaluate geometry kernels (docsvg kernel-eval 1.0; `docsvg kernel-eval schema` prints the schema). action run reads a plan file: SVG cases pinned to their SHA-256, kernels (flatten.adaptive, flatten.uniform, flatten.work_ir, simplify.rdp, compact.path_data, raster.resvg) with parameter sweeps (tolerance, steps, epsilon, precision, pitch) in the plan's physical unit, the reference and acceptance limits; it returns the report: per row and per element the Hausdorff distance, area and length error, topology changes, raster IoU and non-finite coordinates against an independent reference, deterministic costs (abstract instructions from instrumented twins checked against the kernel, points, bytes, pixels), and Pareto fronts with the cheapest passing row. Stale cases, unit mismatches, unknown kernels, versions or builds are refused before anything runs. action compare (report, optional candidate, base_kernel, candidate_kernel as ID@VERSION) judges a candidate kernel against a baseline: a candidate cheaper only by losing quality is rejected; external times are ranked only on the same target, clock and tool. action import (report, trace, expect_build) attaches a JSON Lines trace of measured, virtual or static_estimate numbers, keeping every sample, outliers and an unsupported CPU model, and refusing another build, kernel version, case revision or unit. No CPU is measured here and nothing is written.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["run", "compare", "import"], "description": "Default run."},
                "path": {"type": "string", "description": "For run: the plan file; its cases are read beside it."},
                "report": {"type": "string", "description": "For compare and import: a report written by docsvg kernel-eval run."},
                "candidate": {"type": "string", "description": "For compare: the candidate's report (default: the same report)."},
                "base_kernel": {"type": "string", "description": "ID@VERSION of the baseline."},
                "candidate_kernel": {"type": "string", "description": "ID@VERSION of the candidate."},
                "trace": {"type": "string", "description": "For import: a JSON Lines measurement trace."},
                "expect_build": {"type": "string", "description": "For import: refuse a trace of another build."}
            }
        },
        "annotations": read_only
    },
    {
        "name": "spatial_map",
        "title": "Floor plan to a Nav2 map",
        "description": "Turn a calibrated SVG or DXF floor plan into a Nav2 occupancy map (map.pgm + map.yaml for map_server, trinary), a keepout filter mask, zones.json (zones, work cells, docks and waypoints in metres in the map frame, each with its drawing element) and spatial.json (source hash, calibration with residuals, transform, rasterisation rules, checks, read-back). The specification (schema document-svg/spatial-spec) gives the calibration (control points, or the drawing's declared unit with a drawing scale and an anchor) and rules that pick elements by id, id prefix, SVG group or DXF layer as free, unknown, wall, opening, obstacle, keepout, work_cell, dock or waypoint; colours never decide. A missing, stale or insufficient calibration, residuals above the limit, unit mismatches, open outlines used as areas and oversized maps are refused with reasons and no map is written. Every file is read back by an independent parser and probe cells traced back to their drawing elements. Nothing is loaded in ROS or Nav2.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "input": {"type": "string", "description": "SVG or DXF floor plan, inside the folders the server may use."},
                "spec": {"description": "The specification: a JSON file path, or the object itself.", "type": ["string", "object"]},
                "output": {"type": "string", "description": "Folder for spatial.json, map.pgm, map.yaml, keepout_mask.* and zones.json."}
            },
            "required": ["input", "spec", "output"]
        },
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
    },
    ]);
    match tools {
        Value::Array(tools) => tools,
        _ => unreachable!("the machine tools are a list"),
    }
}

/// The work plan tool, listed after spatial_map.
pub(super) fn plan_work_tool(read_only: &Value) -> Value {
    json!({
        "name": "plan_work",
        "title": "Plan drawing and capture work from an SVG",
        "description": "Turn the lines, circles and curves of an SVG into a work plan (a MotionRecipe: tracePath, moveWithoutDrawing and captureAtPoint operations in machine units for a calibrated two-axis machine, each with its operation id, the element id and segment it came from, tool state, speed, pre- and post-conditions and an input digest) and check it against the machine as it is now. The job places the drawing on the work surface by the size the SVG declares in mm, cm or in, by a scale or by measured points (document pt and px are never read as millimetres); the machine profile's calibration places the surface on the machine. Curves are flattened to the job's tolerance in machine units within a point limit; closed contours, duplicate lines and moves are told apart, and drawing order is kept beside work order. A missing physical size, another unit, a stale or poor calibration, an unknown tool, text or pictures, targets out of reach, too many points or a stale display revision give a blocked plan with reasons. Sends nothing and writes nothing: simulate, write G-code, resume and reconcile runs with docsvg work.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "input": {"type": "string", "description": "The SVG drawing, inside the folders the server may use."},
                "job": {"type": "object", "description": "The work job (document-svg/work-job, schemas/1.0/work-recipe.schema.json#/$defs/job)."},
                "job_path": {"type": "string"},
                "profile": {"type": "object", "description": "The machine profile (document-svg/machine-profile): axes, tools, calibration."},
                "profile_path": {"type": "string"},
                "display_revision": {"type": "string", "description": "The display revision the application shows; a plan on another is refused."},
                "adapter": {"type": "string", "enum": ["simulation", "gcode"], "description": "Whose tools to check. Default simulation."},
                "document_id": {"type": "string"}
            },
            "required": ["input"]
        },
        "annotations": read_only
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::super::tests::{call, session};

    #[test]
    fn simtest_checks_runs_and_judges_a_contract_without_writing() {
        use crate::simtest::{BindOptions, KinematicAdapter, bind, parse_contract, run};
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/simtest");
        let svg = std::fs::read(fixtures.join("cell.svg")).unwrap();
        std::fs::write(folder.path().join("cell.svg"), &svg).unwrap();
        let draft =
            parse_contract(&std::fs::read_to_string(fixtures.join("dropout.json")).unwrap())
                .unwrap();
        let contract = bind(&draft, &svg, &BindOptions::default()).unwrap();
        std::fs::write(
            folder.path().join("contract.json"),
            contract.to_json().unwrap(),
        )
        .unwrap();
        let trace = run(&contract, &KinematicAdapter::new()).unwrap().trace;
        std::fs::write(folder.path().join("trace.jsonl"), &trace).unwrap();
        let moved = String::from_utf8(svg)
            .unwrap()
            .replace("cx=\"180\"", "cx=\"175\"");
        std::fs::write(folder.path().join("moved.svg"), moved).unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "simtest",
                    json!({"path": "contract.json", "svg": "cell.svg"}),
                ),
                call(
                    2,
                    "simtest",
                    json!({"path": "contract.json", "svg": "moved.svg"}),
                ),
                call(
                    3,
                    "simtest",
                    json!({"action": "run", "path": "contract.json"}),
                ),
                call(
                    4,
                    "simtest",
                    json!({"action": "evaluate", "path": "contract.json", "trace": "trace.jsonl"}),
                ),
                call(5, "simtest", json!({"contract": {"format": "nope"}})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains("\"ok\":true"), "{}", text(0));
        assert!(text(1).contains("stale_document"), "{}", text(1));
        assert!(text(2).contains("\"status\":\"complete\""), "{}", text(2));
        assert!(text(2).contains("\"pass\":5"), "{}", text(2));
        assert!(text(3).contains("\"pass\":5"), "{}", text(3));
        assert_eq!(replies[4]["result"]["isError"], true);
        // Nothing was written.
        assert_eq!(names(), before);
    }

    #[test]
    fn kernel_eval_runs_compares_and_imports_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kernel-eval");
        for name in ["small.svg", "boundary.svg", "dense.svg"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut plan: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("plan.json")).unwrap())
                .unwrap();
        plan["kernels"] = json!([
            {"id": "flatten.adaptive", "version": "1", "sweep": {"tolerance": {"values": [0.02], "unit": "mm"}}},
            {"id": "flatten.uniform", "version": "1", "sweep": {"steps": {"values": [8], "unit": "count"}}}
        ]);
        std::fs::write(folder.path().join("plan.json"), plan.to_string()).unwrap();
        plan["kernels"][0]["sweep"]["tolerance"]["unit"] = "in".into();
        std::fs::write(folder.path().join("inches.json"), plan.to_string()).unwrap();
        let report = crate::kernel_eval::evaluate(
            &std::fs::read_to_string(folder.path().join("plan.json")).unwrap(),
            folder.path(),
        )
        .unwrap();
        std::fs::write(
            folder.path().join("report.json"),
            crate::kernel_eval::to_json(&report),
        )
        .unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "kernel_eval", json!({"path": "plan.json"})),
                call(2, "kernel_eval", json!({"path": "inches.json"})),
                call(
                    3,
                    "kernel_eval",
                    json!({"action": "compare", "report": "report.json", "base_kernel": "flatten.uniform@1", "candidate_kernel": "flatten.adaptive@1"}),
                ),
                call(4, "kernel_eval", json!({"path": "../outside.json"})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains(&report.digest), "{}", text(0));
        assert!(text(1).contains("unit_mismatch"), "{}", text(1));
        assert!(
            text(2).contains("\"mode\": \"at_equal_quality\""),
            "{}",
            text(2)
        );
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(names(), before);
    }

    #[test]
    fn counterexample_checks_and_generates_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/counterexample");
        for name in ["aisle.json", "warehouse.svg", "warehouse.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut metres: Value =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("aisle.json")).unwrap())
                .unwrap();
        metres["scene"]["frame"]["unit"] = "m".into();
        std::fs::write(folder.path().join("metres.json"), metres.to_string()).unwrap();
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "counterexample", json!({"path": "aisle.json"})),
                call(2, "counterexample", json!({"path": "metres.json"})),
                call(
                    3,
                    "counterexample",
                    json!({"action": "generate", "path": "aisle.json"}),
                ),
                call(4, "counterexample", json!({"path": "../outside.json"})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"].as_str().unwrap().to_string()
        };
        assert!(text(0).contains("\"ok\":true"), "{}", text(0));
        assert!(text(1).contains("unit_mismatch"), "{}", text(1));
        assert!(text(2).contains("\"total\":20"), "{}", text(2));
        assert!(text(2).contains("\"minimal\""), "{}", text(2));
        assert_eq!(replies[3]["result"]["isError"], true);
        // Nothing was written.
        assert_eq!(names(), before);
    }

    #[test]
    fn firmware_trace_indexes_and_queries_without_writing() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fwtrace");
        for (from, to) in [
            ("stop/session.json", "session.json"),
            ("stop/actions.jsonl", "actions.jsonl"),
            ("stop/cpu0.jsonl", "cpu0.jsonl"),
            ("normal/cpu0-other-build.jsonl", "other.jsonl"),
            ("symbols.json", "symbols.json"),
            ("plot.svg", "plot.svg"),
        ] {
            std::fs::copy(fixtures.join(from), folder.path().join(to)).unwrap();
        }
        let names = || {
            let mut names: Vec<_> = std::fs::read_dir(folder.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "library")
                .collect();
            names.sort();
            names
        };
        let before = names();
        let inputs = json!({"session": "session.json", "actions": "actions.jsonl", "instructions": ["cpu0.jsonl"], "symbols": "symbols.json", "svg": "plot.svg"});
        let with = |extra: Value| {
            let mut arguments = inputs.clone();
            for (key, value) in extra.as_object().unwrap() {
                arguments[key] = value.clone();
            }
            arguments
        };
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(1, "firmware_trace", inputs.clone()),
                call(
                    2,
                    "firmware_trace",
                    with(json!({"query": {"kind": "code", "function": "limit_switch_isr"}})),
                ),
                call(
                    3,
                    "firmware_trace",
                    with(json!({"query": {"kind": "element", "element_id": "stroke-c"}})),
                ),
                call(
                    4,
                    "firmware_trace",
                    with(json!({"instructions": "other.jsonl"})),
                ),
                call(5, "firmware_trace", json!({"query": {"kind": "element"}})),
            ],
        );
        let text = |index: usize| {
            let result = &replies[index]["result"];
            result["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert!(text(0).contains("\"confirmed\":6"), "{}", text(0));
        assert!(
            text(1).contains("\"elements\":[\"stroke-b\"]"),
            "{}",
            text(1)
        );
        assert!(text(2).contains("\"status\":\"empty\""), "{}", text(2));
        assert!(text(3).contains("build_id_mismatch"), "{}", text(3));
        assert_eq!(replies[4]["result"]["isError"], true);
        assert_eq!(names(), before);
    }

    #[test]
    fn fabricate_profile_makes_and_regenerates_a_plate() {
        let folder = tempfile::tempdir().unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><rect width="40" height="20"/></svg>"#;
        std::fs::write(folder.path().join("plate.svg"), svg).unwrap();
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "fabricate_profile",
                    json!({"input": "plate.svg", "output": "out", "thickness": 2,
                           "holes": [{"x": 10, "y": 10, "diameter": 4}], "formats": ["stl", "dxf"]}),
                ),
                call(
                    2,
                    "fabricate_profile",
                    json!({"plan": "out", "output": "out5", "set": {"thickness": 5}}),
                ),
                call(
                    3,
                    "fabricate_profile",
                    json!({"input": "plate.svg", "output": "out-code",
                           "proposal": {"origin": "test", "code": "import os"}, "accept_proposal": true}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("40.0000 x 20.0000 x 2.0000 mm"), "{text}");
        let second = &replies[1]["result"];
        assert_eq!(second["isError"], false, "{second}");
        assert!(
            second["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("x 5.0000 mm")
        );
        assert_eq!(replies[2]["result"]["isError"], true);
        assert!(
            replies[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("never runs CAD code")
        );
        assert!(folder.path().join("out5/part.stl").is_file());
    }

    #[test]
    fn spatial_map_writes_a_checked_map_and_refuses_without_calibration() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spatial");
        for name in ["floor-mm.svg", "floor-mm.spec.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let mut uncalibrated: Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join("floor-mm.spec.json")).unwrap(),
        )
        .unwrap();
        uncalibrated["calibration"] = Value::Null;
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "spatial_map",
                    json!({"input": "floor-mm.svg", "spec": "floor-mm.spec.json", "output": "map"}),
                ),
                call(
                    2,
                    "spatial_map",
                    json!({"input": "floor-mm.svg", "spec": uncalibrated, "output": "none"}),
                ),
                call(
                    3,
                    "spatial_map",
                    json!({"input": "../outside.svg", "spec": "floor-mm.spec.json", "output": "map"}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        assert!(folder.path().join("map/map.pgm").is_file());
        assert!(folder.path().join("map/map.yaml").is_file());
        let second = &replies[1]["result"];
        assert_eq!(second["isError"], true);
        assert!(
            second["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("calibration-missing")
        );
        assert!(!folder.path().join("none/map.pgm").exists());
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    #[test]
    fn plan_work_plans_and_refuses_without_sending_anything() {
        let folder = tempfile::tempdir().unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/work");
        for name in ["drawing.svg", "drawing-px.svg", "job.json", "profile.json"] {
            std::fs::copy(fixtures.join(name), folder.path().join(name)).unwrap();
        }
        let replies = session(
            folder.path(),
            &folder.path().join("library"),
            &[
                call(
                    1,
                    "plan_work",
                    json!({"input": "drawing.svg", "job_path": "job.json", "profile_path": "profile.json", "adapter": "gcode"}),
                ),
                call(
                    2,
                    "plan_work",
                    json!({"input": "drawing-px.svg", "job_path": "job.json", "profile_path": "profile.json"}),
                ),
                call(
                    3,
                    "plan_work",
                    json!({"input": "../elsewhere.svg", "job_path": "job.json", "profile_path": "profile.json"}),
                ),
            ],
        );
        let first = &replies[0]["result"];
        assert_eq!(first["isError"], false, "{first}");
        let text = first["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("planned; ready for gcode"), "{text}");
        assert!(text.contains("\"elementId\": \"svg-line-1\""), "{text}");
        let second = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(second.contains("unit_not_physical"), "{second}");
        assert_eq!(replies[2]["result"]["isError"], true);
        let names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 4, "plan_work writes nothing: {names:?}");
    }
}
