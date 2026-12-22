//! Checking a specification against its scene, enumerating cases, running
//! them, shrinking failures and writing the dataset.

use std::collections::BTreeMap;

use super::model::Boundary;
use super::model::{
    AssetInfo, Case, CaseAssertion, CaseFiles, CaseOrigin, CaseRun, CaseStatus, CaseValue,
    DatasetReproducibility, DatasetSummary, Environment, EvaluationInfo, ExpectationCount,
    ExpectationInfo, Falsification, FileEntry, GeneratorInfo, Manifest, Omitted, PhysicsInfo,
    PolicyInfo, ProposalInfo, SceneInfo, SearchInfo, ShrinkInfo, Spec, Strategy, pretty,
};
use super::vary::{self, Resolved, check_id, make_contract, placement};
use super::{DATASET_FORMAT, GENERATOR, GENERATOR_VERSION, VERSION};
use crate::sdk::manifest::sha256_hex;
use crate::simtest::{
    BindOptions, Capabilities, Contract, Pose, Refusal, RunStatus, SimAdapter, TestResult,
    TraceRecord, Verdict, bind, check_source, contract_sha256, display_revision, evaluate,
    parse_contract, preflight, read_trace, run,
};

/// The files of a scene, read by the caller from the paths the
/// specification gives.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// The drawing's bytes.
    pub drawing: Vec<u8>,
    /// The base contract file's bytes.
    pub contract: Vec<u8>,
    /// Other assets, by their id in the specification. A missing one is
    /// refused.
    pub assets: BTreeMap<String, Vec<u8>>,
}

/// A specification checked against its scene and adapter, ready to
/// generate from.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub spec: Spec,
    /// The base contract, bound to the drawing.
    pub base: Contract,
    pub scene: SceneInfo,
    pub assets: Vec<AssetInfo>,
    pub omitted: Vec<Omitted>,
    pub capabilities: Capabilities,
    pub(crate) parameters: Vec<Resolved>,
}

/// A generated dataset: the manifest, the cases and every file to write,
/// by path relative to the dataset folder.
#[derive(Clone, Debug)]
pub struct Dataset {
    pub manifest: Manifest,
    pub cases: Vec<Case>,
    pub files: BTreeMap<String, Vec<u8>>,
}

const DEFAULT_MAX_CASES: u32 = 1000;
const MAX_CASES: u32 = 10_000;
const DEFAULT_MAX_TRIALS: u32 = 200;
const DEFAULT_MAX_STEPS: u32 = 16;

fn file_name(path: &str) -> Option<String> {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Checks a specification against its scene and the adapter before
/// anything is generated: the pinned revisions of the drawing, the base
/// contract and every asset; the base contract bound to the drawing (or,
/// when already bound, unchanged since); the frame, unit and calibration;
/// the physical properties asked for; the base contract's preflight on the
/// adapter; every parameter, constraint and proposal; and the number of
/// cases.
///
/// # Errors
///
/// Every refusal found. Nothing is generated from a refused
/// specification.
pub fn check(
    spec: &Spec,
    inputs: &Inputs,
    adapter: &dyn SimAdapter,
) -> Result<Prepared, Vec<Refusal>> {
    let mut refusals = Vec::new();
    if spec.format != super::SPEC_FORMAT || spec.version != VERSION {
        refusals.push(Refusal::new(
            "invalid_spec",
            Some("format"),
            format!("this build reads {} {VERSION}", super::SPEC_FORMAT),
        ));
    }
    check_id("specification", &spec.id, &mut refusals);
    for proposal in &spec.proposals {
        check_id("proposal", &proposal.id, &mut refusals);
    }
    for asset in &spec.scene.assets {
        check_id("asset", &asset.id, &mut refusals);
    }
    let mut refuse = |code: &str, subject: Option<&str>, message: String| {
        refusals.push(Refusal::new(code, subject, message));
    };

    // Pinned revisions and assets.
    let drawing_sha = sha256_hex(&inputs.drawing);
    if let Some(pinned) = &spec.scene.drawing.sha256
        && *pinned != drawing_sha
    {
        refuse(
            "stale_document",
            Some("scene.drawing.sha256"),
            format!("the drawing is revision {drawing_sha}, the specification names {pinned}"),
        );
    }
    let contract_file_sha = sha256_hex(&inputs.contract);
    if let Some(pinned) = &spec.scene.contract.sha256
        && *pinned != contract_file_sha
    {
        refuse(
            "stale_contract",
            Some("scene.contract.sha256"),
            format!("the base contract is {contract_file_sha}, the specification names {pinned}"),
        );
    }
    let mut assets = vec![
        AssetInfo {
            id: "drawing".into(),
            path: spec.scene.drawing.path.clone(),
            sha256: drawing_sha.clone(),
            role: Some("scene".into()),
        },
        AssetInfo {
            id: "contract".into(),
            path: spec.scene.contract.path.clone(),
            sha256: contract_file_sha.clone(),
            role: Some("base simtest contract".into()),
        },
    ];
    for asset in &spec.scene.assets {
        if matches!(asset.id.as_str(), "drawing" | "contract")
            || spec
                .scene
                .assets
                .iter()
                .filter(|a| a.id == asset.id)
                .count()
                > 1
        {
            refuse(
                "invalid_spec",
                Some(&asset.id),
                format!("asset id {:?} is used twice", asset.id),
            );
            continue;
        }
        match inputs.assets.get(&asset.id) {
            None => refuse(
                "missing_asset",
                Some(&asset.id),
                format!(
                    "asset {} ({}) is missing; it is not replaced by a default",
                    asset.id, asset.path
                ),
            ),
            Some(bytes) => {
                let sha = sha256_hex(bytes);
                if let Some(pinned) = &asset.sha256
                    && *pinned != sha
                {
                    refuse(
                        "stale_asset",
                        Some(&asset.id),
                        format!(
                            "asset {} is {sha}, the specification names {pinned}",
                            asset.id
                        ),
                    );
                }
                assets.push(AssetInfo {
                    id: asset.id.clone(),
                    path: asset.path.clone(),
                    sha256: sha,
                    role: asset.role.clone(),
                });
            }
        }
    }

    // The base contract, bound to the drawing.
    let text = match std::str::from_utf8(&inputs.contract) {
        Ok(text) => text,
        Err(_) => {
            refuse(
                "invalid_contract",
                Some("scene.contract"),
                "the base contract is not UTF-8".into(),
            );
            return Err(refusals);
        }
    };
    let draft = match parse_contract(text) {
        Ok(draft) => draft,
        Err(refusal) => {
            refusals.push(refusal);
            return Err(refusals);
        }
    };
    let bound = draft.frame.scale.is_some()
        && draft.source.sha256.is_some()
        && draft.conditions.iter().all(|c| c.geometry.is_some());
    let base = if bound {
        let stale = check_source(&draft, &inputs.drawing);
        if !stale.is_empty() {
            refusals.extend(stale);
            return Err(refusals);
        }
        draft
    } else {
        let options = BindOptions {
            scale: spec.scene.scale,
            file_name: file_name(&spec.scene.drawing.path),
        };
        match bind(&draft, &inputs.drawing, &options) {
            Ok(bound) => bound,
            Err(more) => {
                refusals.extend(more);
                return Err(refusals);
            }
        }
    };
    let mut refuse = |code: &str, subject: Option<&str>, message: String| {
        refusals.push(Refusal::new(code, subject, message));
    };

    // The frame the specification's numbers are in.
    let frame = &spec.scene.frame;
    if frame.unit != base.frame.unit {
        refuse(
            "unit_mismatch",
            Some("scene.frame.unit"),
            format!(
                "the specification is in {}, the base contract in {}; numbers are not converted",
                frame.unit.name(),
                base.frame.unit.name()
            ),
        );
    }
    if frame.id != base.frame.id || frame.y_axis != base.frame.y_axis {
        refuse(
            "frame_mismatch",
            Some("scene.frame"),
            format!(
                "the specification's frame is {} with +y {}, the base contract's {} with +y {}",
                frame.id,
                frame.y_axis.name(),
                base.frame.id,
                base.frame.y_axis.name()
            ),
        );
    }
    if frame.calibration != base.frame.calibration {
        let show = |c: &Option<crate::simtest::Calibration>| {
            c.as_ref()
                .map_or_else(|| "none".to_string(), |c| format!("{}@{}", c.id, c.version))
        };
        refuse(
            "calibration_mismatch",
            Some("scene.frame.calibration"),
            format!(
                "the specification assumes calibration {}, the base contract {}",
                show(&frame.calibration),
                show(&base.frame.calibration)
            ),
        );
    }

    // Physical properties: the simtest adapters model none beyond the
    // contract's kinematic limits.
    let mut omitted = vec![Omitted {
        name: "contact".into(),
        reason: "the kinematic model does not collide: keep-out areas are judged from the path, they do not stop the model".into(),
    }];
    for property in &spec.physics {
        if property.required {
            refuse(
                "unsupported_property",
                Some(&property.name),
                format!(
                    "adapter {} {} does not model {}; it is not assumed or approximated",
                    adapter.capabilities().adapter,
                    adapter.capabilities().version,
                    property.name
                ),
            );
        } else {
            omitted.push(Omitted {
                name: property.name.clone(),
                reason:
                    "asked for as optional; the adapter does not model it, so no case depends on it"
                        .into(),
            });
        }
    }

    // The base scene must run as it is.
    let capabilities = adapter.capabilities();
    refusals.extend(preflight(&base, &capabilities));
    let parameters = match vary::resolve(spec, &base) {
        Ok(parameters) => parameters,
        Err(more) => {
            refusals.extend(more);
            Vec::new()
        }
    };
    refusals.extend(vary::check_constraints(spec, &base));
    for proposal in &spec.proposals {
        for name in proposal.values.keys() {
            if spec.parameter(name).is_none() {
                refusals.push(Refusal::new(
                    "invalid_spec",
                    Some(&proposal.id),
                    format!(
                        "proposal {} sets {name:?}, which is not a parameter",
                        proposal.id
                    ),
                ));
            }
        }
        if spec
            .proposals
            .iter()
            .filter(|p| p.id == proposal.id)
            .count()
            > 1
        {
            refusals.push(Refusal::new(
                "invalid_spec",
                Some(&proposal.id),
                format!("proposal id {:?} is used twice", proposal.id),
            ));
        }
    }
    if let Some(search) = &spec.search {
        for id in &search.expectations {
            if !base.expectations.iter().any(|e| e.id() == id) {
                refusals.push(Refusal::new(
                    "invalid_spec",
                    Some(id),
                    format!("the base contract has no expectation {id:?} to search for"),
                ));
            }
        }
    }
    let generator = &spec.generator;
    match (generator.strategy, generator.count) {
        (Strategy::Random, None | Some(0)) => refusals.push(Refusal::new(
            "invalid_spec",
            Some("generator.count"),
            "the random strategy needs a count of one or more",
        )),
        (Strategy::OneAtATime | Strategy::Grid, Some(_)) => refusals.push(Refusal::new(
            "invalid_spec",
            Some("generator.count"),
            "count is for the random strategy",
        )),
        _ => {}
    }
    let max_cases = generator.max_cases.unwrap_or(DEFAULT_MAX_CASES);
    if max_cases > MAX_CASES {
        refusals.push(Refusal::new(
            "invalid_spec",
            Some("generator.max_cases"),
            format!("max_cases is at most {MAX_CASES}"),
        ));
    }
    if refusals.is_empty() {
        let planned = planned_count(spec, &parameters);
        if planned > u128::from(max_cases.min(MAX_CASES)) {
            refusals.push(Refusal::new(
                "too_many_cases",
                Some("generator"),
                format!("the specification plans {planned} cases, more than max_cases {max_cases}"),
            ));
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let (sha256, rendition) = display_revision(&inputs.drawing);
    let scene = SceneInfo {
        drawing_sha256: sha256,
        rendition,
        contract_file_sha256: contract_file_sha,
        contract_sha256: contract_sha256(&base),
        frame_id: base.frame.id.clone(),
        unit: base.frame.unit.name().into(),
        y_axis: base.frame.y_axis.name().into(),
        scale: base.frame.scale.unwrap_or(1.0),
        calibration: base.frame.calibration.clone(),
    };
    Ok(Prepared {
        spec: spec.clone(),
        base,
        scene,
        assets,
        omitted,
        capabilities,
        parameters,
    })
}

fn planned_count(spec: &Spec, parameters: &[Resolved]) -> u128 {
    let levels = parameters.iter().map(|p| p.info.levels.len() as u128);
    let generated = match spec.generator.strategy {
        Strategy::OneAtATime => 1 + levels.sum::<u128>(),
        Strategy::Grid => 1 + levels.fold(1u128, |product, n| product.saturating_mul(n)),
        Strategy::Random => 1 + u128::from(spec.generator.count.unwrap_or(0)),
    };
    generated + spec.proposals.len() as u128
}

/// Deterministic pseudo-random numbers (SplitMix64).
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `0..=n`, without modulo bias.
    fn below_or_equal(&mut self, n: u64) -> u64 {
        if n == u64::MAX {
            return self.next();
        }
        let range = n + 1;
        let zone = u64::MAX - (u64::MAX % range);
        loop {
            let value = self.next();
            if value < zone {
                return value % range;
            }
        }
    }
}

/// One case to make: the adopted values (none for a value that was not
/// adopted), the proposed ones, and violations found before making it.
struct Planned {
    origin: CaseOrigin,
    proposal: Option<ProposalInfo>,
    adopted: Vec<Option<f64>>,
    proposed: Vec<Option<f64>>,
    violations: Vec<Refusal>,
}

fn plan(prepared: &Prepared) -> Vec<Planned> {
    let spec = &prepared.spec;
    let parameters = &prepared.parameters;
    let base: Vec<f64> = parameters.iter().map(Resolved::base).collect();
    let generated = |values: Vec<f64>| Planned {
        origin: CaseOrigin::Generator,
        proposal: None,
        adopted: values.into_iter().map(Some).collect(),
        proposed: vec![None; parameters.len()],
        violations: Vec::new(),
    };
    let mut planned = vec![generated(base.clone())];
    match spec.generator.strategy {
        Strategy::OneAtATime => {
            for (index, parameter) in parameters.iter().enumerate() {
                for &level in &parameter.info.levels {
                    if level == base[index] {
                        continue;
                    }
                    let mut values = base.clone();
                    values[index] = level;
                    planned.push(generated(values));
                }
            }
        }
        Strategy::Grid => {
            let mut indices = vec![0usize; parameters.len()];
            if parameters.iter().all(|p| !p.info.levels.is_empty()) {
                loop {
                    let values: Vec<f64> = indices
                        .iter()
                        .zip(parameters)
                        .map(|(&i, p)| p.info.levels[i])
                        .collect();
                    if values != base {
                        planned.push(generated(values));
                    }
                    // The last parameter varies fastest.
                    let mut position = parameters.len();
                    loop {
                        if position == 0 {
                            break;
                        }
                        position -= 1;
                        indices[position] += 1;
                        if indices[position] < parameters[position].info.levels.len() {
                            break;
                        }
                        indices[position] = 0;
                        if position == 0 {
                            position = usize::MAX;
                            break;
                        }
                    }
                    if position == usize::MAX || parameters.is_empty() {
                        break;
                    }
                }
            }
        }
        Strategy::Random => {
            let mut draws = Draws(spec.generator.seed);
            for _ in 0..spec.generator.count.unwrap_or(0) {
                let values = parameters
                    .iter()
                    .map(|p| p.grid(draws.below_or_equal(p.grid_size())))
                    .collect();
                planned.push(generated(values));
            }
        }
    }
    for proposal in &spec.proposals {
        let mut adopted = Vec::new();
        let mut proposed = Vec::new();
        let mut violations = Vec::new();
        for parameter in parameters {
            let Some(&value) = proposal.values.get(&parameter.info.id) else {
                adopted.push(Some(parameter.base()));
                proposed.push(None);
                continue;
            };
            proposed.push(Some(value));
            let [low, high] = parameter.info.range;
            if !(value.is_finite() && value >= low && value <= high) {
                violations.push(Refusal::new(
                    "outside_range",
                    Some(&parameter.info.id),
                    format!(
                        "proposal {} asks for {value}, outside the range {low}..{high}; it is not clamped",
                        proposal.id
                    ),
                ));
                adopted.push(None);
            } else if parameter.info.integer && value.fract() != 0.0 {
                violations.push(Refusal::new(
                    "not_integer",
                    Some(&parameter.info.id),
                    format!(
                        "proposal {} asks for {value}, which is not a whole number",
                        proposal.id
                    ),
                ));
                adopted.push(None);
            } else {
                adopted.push(Some(value));
            }
        }
        planned.push(Planned {
            origin: CaseOrigin::Proposal,
            proposal: Some(ProposalInfo {
                id: proposal.id.clone(),
                origin: proposal.origin,
                by: proposal.by.clone(),
                note: proposal.note.clone(),
            }),
            adopted,
            proposed,
            violations,
        });
    }
    planned
}

/// A case's contract made, checked and, when valid, run and judged.
struct Attempt {
    contract: Contract,
    status: CaseStatus,
    violations: Vec<Refusal>,
    outcome: Option<(String, TestResult)>,
}

impl Attempt {
    fn fails(&self, expectation: &str) -> bool {
        self.outcome.as_ref().is_some_and(|(_, result)| {
            result
                .assertions
                .iter()
                .any(|a| a.id == expectation && a.verdict == Verdict::Fail)
        })
    }
}

fn attempt(prepared: &Prepared, adapter: &dyn SimAdapter, values: &[f64]) -> Attempt {
    let contract = make_contract(&prepared.base, &prepared.parameters, values);
    let (invalid, excluded) = placement(&contract, &prepared.spec.constraints);
    if !invalid.is_empty() {
        let mut violations = invalid;
        violations.extend(excluded);
        return Attempt {
            contract,
            status: CaseStatus::Invalid,
            violations,
            outcome: None,
        };
    }
    if !excluded.is_empty() {
        return Attempt {
            contract,
            status: CaseStatus::Excluded,
            violations: excluded,
            outcome: None,
        };
    }
    match run(&contract, adapter) {
        Err(refusals) => Attempt {
            contract,
            status: CaseStatus::Invalid,
            violations: refusals,
            outcome: None,
        },
        Ok(done) => {
            let result = evaluate(&contract, &done.trace);
            let status = status_of(&result);
            Attempt {
                contract,
                status,
                violations: Vec::new(),
                outcome: Some((done.trace, result)),
            }
        }
    }
}

pub(crate) fn status_of(result: &TestResult) -> CaseStatus {
    match result.run.status {
        RunStatus::Refused => CaseStatus::Invalid,
        RunStatus::Partial => CaseStatus::Incomplete,
        RunStatus::Complete => {
            if result.summary.unknown > 0 {
                CaseStatus::Incomplete
            } else if result.summary.fail > 0 {
                CaseStatus::Fail
            } else {
                CaseStatus::Pass
            }
        }
    }
}

/// The last sample's position and controller state.
pub(crate) fn stop_of(trace: &str) -> (Option<[f64; 2]>, Option<String>) {
    let Ok(trace) = read_trace(trace) else {
        return (None, None);
    };
    trace
        .records
        .iter()
        .rev()
        .find_map(|record| match record {
            TraceRecord::Sample { pose, state, .. } => {
                Some((Some([pose.x, pose.y]), Some(state.clone())))
            }
            _ => None,
        })
        .unwrap_or((None, None))
}

pub(crate) fn assertions_of(result: &TestResult) -> Vec<CaseAssertion> {
    result
        .assertions
        .iter()
        .map(|assertion| CaseAssertion {
            id: assertion.id.clone(),
            kind: assertion.kind.clone(),
            verdict: assertion.verdict,
            reason: assertion.reason.clone(),
            t: assertion.evidence.at.as_ref().map(|at| at.t),
            position: assertion.evidence.at.as_ref().map(|at| at.position),
            elements: assertion
                .evidence
                .sources
                .iter()
                .map(|s| s.element_id.clone())
                .collect(),
        })
        .collect()
}

pub(crate) fn case_values(
    parameters: &[Resolved],
    adopted: &[Option<f64>],
    proposed: &[Option<f64>],
) -> (Vec<CaseValue>, Vec<String>) {
    let mut values = Vec::new();
    let mut fixed = Vec::new();
    for ((parameter, adopted), proposed) in parameters.iter().zip(adopted).zip(proposed) {
        let varied = adopted.is_some_and(|value| value != parameter.base());
        if adopted.is_some() && !varied {
            fixed.push(parameter.info.id.clone());
        }
        values.push(CaseValue {
            parameter: parameter.info.id.clone(),
            kind: parameter.info.kind.clone(),
            effect: parameter.info.effect.clone(),
            unit: parameter.info.unit.clone(),
            base: parameter.base(),
            adopted: *adopted,
            proposed: *proposed,
            varied,
        });
    }
    (values, fixed)
}

/// The JSON of a contract, for diffs.
pub(crate) fn contract_value(contract: &Contract) -> serde_json::Value {
    serde_json::to_value(contract).unwrap_or(serde_json::Value::Null)
}

struct Built {
    case: Case,
    attempt: Option<Attempt>,
}

#[allow(clippy::too_many_arguments)]
fn build_case(
    prepared: &Prepared,
    index: usize,
    origin: CaseOrigin,
    proposal: Option<ProposalInfo>,
    adopted: &[Option<f64>],
    proposed: &[Option<f64>],
    violations: Vec<Refusal>,
    made: Option<Attempt>,
) -> Built {
    let id = format!("case-{index:04}");
    let (values, fixed) = case_values(&prepared.parameters, adopted, proposed);
    let base_value = contract_value(&prepared.base);
    let mut case = Case {
        id: id.clone(),
        index,
        origin,
        proposal,
        shrink: None,
        values,
        fixed,
        changes: Vec::new(),
        provenance: Vec::new(),
        expected: "pass".into(),
        contract_sha256: None,
        status: CaseStatus::Invalid,
        violations,
        run: None,
        assertions: Vec::new(),
        falsified: Vec::new(),
        files: CaseFiles::default(),
    };
    for (parameter, value) in case.values.iter().zip(&prepared.parameters) {
        if parameter.varied || parameter.proposed.is_some() {
            case.provenance.extend(value.provenance.iter().cloned());
        }
    }
    let Some(made) = made else {
        return Built {
            case,
            attempt: None,
        };
    };
    case.changes = vary::diff(&base_value, &contract_value(&made.contract));
    case.contract_sha256 = Some(contract_sha256(&made.contract));
    case.status = made.status;
    case.violations.extend(made.violations.iter().cloned());
    case.files.contract = Some(format!("cases/{id}/contract.json"));
    case.files.overlay = Some(format!("cases/{id}/overlay.svg"));
    if let Some((trace, result)) = &made.outcome {
        let (stop, final_state) = stop_of(trace);
        let result_json = result.to_json().unwrap_or_default();
        case.run = Some(CaseRun {
            origin: "run".into(),
            run_id: result.run.run_id.clone().unwrap_or_default(),
            status: result.run.status,
            reason: result.run.reason.clone(),
            steps: result.run.steps,
            end_time: result.run.end_time,
            stop,
            final_state,
            trace_sha256: sha256_hex(trace.as_bytes()),
            result_sha256: sha256_hex(result_json.as_bytes()),
        });
        case.assertions = assertions_of(result);
        case.falsified = result
            .assertions
            .iter()
            .filter(|a| a.verdict == Verdict::Fail)
            .map(|a| a.id.clone())
            .collect();
        case.files.trace = Some(format!("cases/{id}/trace.jsonl"));
        case.files.result = Some(format!("cases/{id}/result.json"));
    }
    Built {
        case,
        attempt: Some(made),
    }
}

/// Shrinks `values`, which fail `expectation`, towards the base: each
/// varied parameter is first reset to its base value, and if the failure
/// goes with it, bisected on its grid between the base and the failing
/// value. Returns the shrunk values, the reset parameters, the boundaries
/// and the number of runs made.
fn shrink(
    prepared: &Prepared,
    adapter: &dyn SimAdapter,
    values: &[f64],
    expectation: &str,
    budget: &mut u32,
    max_steps: u32,
) -> (Vec<f64>, Vec<String>, Vec<Boundary>, u32, bool) {
    let mut current = values.to_vec();
    let mut reset = Vec::new();
    let mut boundaries = Vec::new();
    let mut trials = 0u32;
    let mut exhausted = false;
    let try_values = |candidate: &[f64], trials: &mut u32, budget: &mut u32| -> Option<bool> {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        *trials += 1;
        Some(attempt(prepared, adapter, candidate).fails(expectation))
    };
    for (index, parameter) in prepared.parameters.iter().enumerate() {
        let base = parameter.base();
        if current[index] == base {
            continue;
        }
        let mut candidate = current.clone();
        candidate[index] = base;
        match try_values(&candidate, &mut trials, budget) {
            None => {
                exhausted = true;
                break;
            }
            Some(true) => {
                current = candidate;
                reset.push(parameter.info.id.clone());
                continue;
            }
            Some(false) => {}
        }
        let (mut holds, mut fails) = (base, current[index]);
        for _ in 0..max_steps {
            // Adjacent grid values give a middle equal to one of them.
            let middle = if parameter.info.integer {
                ((holds + fails) / 2.0).floor()
            } else {
                parameter.snap((holds + fails) / 2.0)
            };
            if middle == holds || middle == fails {
                break;
            }
            let mut candidate = current.clone();
            candidate[index] = middle;
            match try_values(&candidate, &mut trials, budget) {
                None => {
                    exhausted = true;
                    break;
                }
                Some(true) => fails = middle,
                Some(false) => holds = middle,
            }
        }
        current[index] = fails;
        boundaries.push(Boundary {
            parameter: parameter.info.id.clone(),
            passing: Some(holds),
            failing: fails,
            unit: parameter.info.unit.clone(),
        });
        if exhausted {
            break;
        }
    }
    (current, reset, boundaries, trials, exhausted)
}

/// Where `expectation` begins to fail between the base of the only
/// parameter of `prepared` and `failing`, by the same bisection as the search.
pub(crate) fn boundary(
    prepared: &Prepared,
    adapter: &dyn SimAdapter,
    failing: f64,
    expectation: &str,
) -> Option<Boundary> {
    let search = prepared.spec.search.clone().unwrap_or_default();
    let mut budget = search.max_trials.unwrap_or(DEFAULT_MAX_TRIALS);
    let steps = search.max_steps.unwrap_or(DEFAULT_MAX_STEPS);
    shrink(
        prepared,
        adapter,
        &[failing],
        expectation,
        &mut budget,
        steps,
    )
    .2
    .pop()
}

/// Checks the specification, generates and runs every case, shrinks the
/// failures and returns the dataset with every file to write.
///
/// # Errors
///
/// The refusals of [`check`]; nothing is generated then.
pub fn generate(
    spec: &Spec,
    inputs: &Inputs,
    adapter: &dyn SimAdapter,
) -> Result<Dataset, Vec<Refusal>> {
    let prepared = check(spec, inputs, adapter)?;
    let planned = plan(&prepared);
    let mut built: Vec<Built> = Vec::new();
    for (index, item) in planned.into_iter().enumerate() {
        let made = if item.violations.is_empty() {
            let values: Vec<f64> = item.adopted.iter().map(|v| v.unwrap_or(0.0)).collect();
            Some(attempt(&prepared, adapter, &values))
        } else {
            None
        };
        built.push(build_case(
            &prepared,
            index,
            item.origin,
            item.proposal,
            &item.adopted,
            &item.proposed,
            item.violations,
            made,
        ));
    }
    let counted = built.len();

    // The falsification search.
    let search = spec.search.clone().unwrap_or_default();
    let max_trials = search.max_trials.unwrap_or(DEFAULT_MAX_TRIALS);
    let max_steps = search.max_steps.unwrap_or(DEFAULT_MAX_STEPS);
    let mut budget = max_trials;
    let mut minimal: BTreeMap<String, String> = BTreeMap::new();
    if search.shrink {
        for expectation in &prepared.base.expectations {
            let id = expectation.id();
            if !search.expectations.is_empty() && !search.expectations.iter().any(|e| e == id) {
                continue;
            }
            let Some(first) = built[..counted].iter().find(|b| {
                b.case.falsified.iter().any(|f| f == id)
                    && b.case.values.iter().all(|v| v.adopted.is_some())
            }) else {
                continue;
            };
            let values: Vec<f64> = first
                .case
                .values
                .iter()
                .map(|v| v.adopted.unwrap_or(0.0))
                .collect();
            let from = first.case.id.clone();
            let (shrunk, reset, boundaries, trials, exhausted) =
                shrink(&prepared, adapter, &values, id, &mut budget, max_steps);
            if shrunk == values {
                minimal.insert(id.to_string(), from);
                continue;
            }
            // Another expectation may shrink to the same scene.
            if let Some(same) = built[counted..].iter().find(|b| {
                b.case.falsified.iter().any(|f| f == id)
                    && b.case
                        .values
                        .iter()
                        .zip(&shrunk)
                        .all(|(v, s)| v.adopted == Some(*s))
            }) {
                minimal.insert(id.to_string(), same.case.id.clone());
                continue;
            }
            let made = attempt(&prepared, adapter, &shrunk);
            if !made.fails(id) {
                continue;
            }
            let index = built.len();
            let adopted: Vec<Option<f64>> = shrunk.iter().copied().map(Some).collect();
            let mut case = build_case(
                &prepared,
                index,
                CaseOrigin::Shrink,
                None,
                &adopted,
                &vec![None; adopted.len()],
                Vec::new(),
                Some(made),
            );
            case.case.shrink = Some(ShrinkInfo {
                from,
                expectation: id.to_string(),
                trials,
                reset,
                boundaries,
                exhausted,
            });
            minimal.insert(id.to_string(), case.case.id.clone());
            built.push(case);
        }
    }

    // Files and the manifest.
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let spec_json = pretty(spec).unwrap_or_default();
    let spec_sha256 = sha256_hex(spec_json.as_bytes());
    files.insert("spec.json".into(), spec_json.into_bytes());
    files.insert(
        "base.contract.json".into(),
        prepared.base.to_json().unwrap_or_default().into_bytes(),
    );
    for item in &built {
        let Some(made) = &item.attempt else {
            continue;
        };
        let case = &item.case;
        if let Some(path) = &case.files.contract {
            files.insert(
                path.clone(),
                made.contract.to_json().unwrap_or_default().into_bytes(),
            );
        }
        let refused;
        let (trace, result) = match &made.outcome {
            Some((trace, result)) => (Some(trace.as_str()), result),
            None => {
                refused = crate::simtest::refused(&made.contract, case.violations.clone());
                (None, &refused)
            }
        };
        if let (Some(path), Some(trace)) = (&case.files.trace, trace) {
            files.insert(path.clone(), trace.as_bytes().to_vec());
        }
        if let Some(path) = &case.files.result {
            files.insert(
                path.clone(),
                result.to_json().unwrap_or_default().into_bytes(),
            );
        }
        if let Some(path) = &case.files.overlay
            && let Ok(drawn) = super::overlay::case_overlay(
                &prepared,
                &made.contract,
                case,
                result,
                trace,
                &inputs.drawing,
            )
        {
            files.insert(path.clone(), drawn.into_bytes());
        }
    }
    let cases: Vec<Case> = built.into_iter().map(|b| b.case).collect();
    let mut lines = String::new();
    for case in &cases {
        lines.push_str(&serde_json::to_string(case).unwrap_or_default());
        lines.push('\n');
    }
    files.insert("cases.jsonl".into(), lines.into_bytes());

    let summary = summarise(&prepared, &cases[..counted], cases.len() - counted);
    let falsifications = falsifications(&prepared, &cases[..counted], &minimal);
    if let Some(base_overlay) = files.get(&format!("cases/{}/overlay.svg", cases[0].id))
        && let Ok(text) = std::str::from_utf8(base_overlay)
        && let Ok(drawn) =
            super::overlay::summary_overlay(text, &prepared, &cases, &summary, &falsifications)
    {
        files.insert("overlay.svg".into(), drawn.into_bytes());
    }
    let manifest = Manifest {
        format: DATASET_FORMAT.into(),
        version: VERSION.into(),
        spec_id: spec.id.clone(),
        title: spec.title.clone(),
        spec_sha256,
        generator: GeneratorInfo {
            name: GENERATOR.into(),
            version: GENERATOR_VERSION.into(),
            build: env!("CARGO_PKG_VERSION").into(),
            strategy: spec.generator.strategy,
            seed: spec.generator.seed,
            count: spec.generator.count,
        },
        scene: prepared.scene.clone(),
        environment: environment(&prepared),
        parameters: prepared.parameters.iter().map(|p| p.info.clone()).collect(),
        summary,
        falsifications,
        search: SearchInfo {
            shrink: search.shrink,
            max_trials,
            max_steps,
            trials: max_trials - budget,
            note: "bisection assumes an expectation changes once between the base value and the failing one; a boundary is the one found on the parameter's grid, not proven unique".into(),
        },
        files: files
            .iter()
            .map(|(path, bytes)| FileEntry {
                path: path.clone(),
                sha256: sha256_hex(bytes),
                bytes: bytes.len() as u64,
            })
            .collect(),
        reproducibility: reproducibility(&prepared),
    };
    files.insert(
        "manifest.json".into(),
        manifest.to_json().unwrap_or_default().into_bytes(),
    );
    Ok(Dataset {
        manifest,
        cases,
        files,
    })
}

fn summarise(prepared: &Prepared, counted: &[Case], shrunk: usize) -> DatasetSummary {
    let mut summary = DatasetSummary {
        total: counted.len(),
        shrunk,
        ..DatasetSummary::default()
    };
    for expectation in &prepared.base.expectations {
        summary
            .expectations
            .insert(expectation.id().to_string(), ExpectationCount::default());
    }
    for case in counted {
        match case.origin {
            CaseOrigin::Proposal => summary.proposed += 1,
            _ => summary.generated += 1,
        }
        match case.status {
            CaseStatus::Pass => summary.pass += 1,
            CaseStatus::Fail => summary.fail += 1,
            CaseStatus::Invalid => summary.invalid += 1,
            CaseStatus::Excluded => summary.excluded += 1,
            CaseStatus::Incomplete => summary.incomplete += 1,
        }
        if case.run.is_some() {
            summary.runs += 1;
        }
        for (id, count) in &mut summary.expectations {
            match case.assertions.iter().find(|a| &a.id == id) {
                None => count.not_run += 1,
                Some(assertion) => match assertion.verdict {
                    Verdict::Pass => count.pass += 1,
                    Verdict::Fail => count.fail += 1,
                    Verdict::Unknown => count.unknown += 1,
                },
            }
        }
    }
    summary
}

fn falsifications(
    prepared: &Prepared,
    counted: &[Case],
    minimal: &BTreeMap<String, String>,
) -> Vec<Falsification> {
    prepared
        .base
        .expectations
        .iter()
        .filter_map(|expectation| {
            let id = expectation.id();
            let cases: Vec<&Case> = counted
                .iter()
                .filter(|case| case.falsified.iter().any(|f| f == id))
                .collect();
            if cases.is_empty() {
                return None;
            }
            let mut parameters: Vec<String> = Vec::new();
            for case in &cases {
                for value in &case.values {
                    if value.varied && !parameters.contains(&value.parameter) {
                        parameters.push(value.parameter.clone());
                    }
                }
            }
            Some(Falsification {
                expectation: id.into(),
                kind: expectation.name().into(),
                cases: cases.iter().map(|case| case.id.clone()).collect(),
                parameters,
                minimal: minimal.get(id).cloned(),
            })
        })
        .collect()
}

fn environment(prepared: &Prepared) -> Environment {
    let base = &prepared.base;
    let capabilities = &prepared.capabilities;
    let start = vary::start(base);
    let mut modelled = vec!["max_speed".to_string()];
    if base.scenario.model.kind == crate::simtest::ModelKind::DifferentialDrive {
        modelled.push("max_turn_rate".into());
    }
    let mut omitted = prepared.omitted.clone();
    for name in ["mass", "friction", "inertia", "sensor_field_of_view"] {
        if !omitted.iter().any(|o| o.name == name) {
            omitted.push(Omitted {
                name: name.into(),
                reason: format!(
                    "adapter {} {} is kinematic and does not model it",
                    capabilities.adapter, capabilities.version
                ),
            });
        }
    }
    Environment {
        adapter: crate::simtest::TraceAdapter {
            name: capabilities.adapter.clone(),
            version: capabilities.version.clone(),
            participants: capabilities.participants.clone(),
            deterministic: capabilities.deterministic,
            reproducibility_limits: capabilities.reproducibility_limits.clone(),
        },
        policy: PolicyInfo {
            kind: base.scenario.controller.kind.clone(),
            firmware: base.scenario.controller.firmware.name.clone(),
            build: base.scenario.controller.firmware.build.clone(),
        },
        physics: PhysicsInfo {
            model: base.scenario.model.kind.name().into(),
            model_version: base.scenario.model.version.clone(),
            modelled,
            omitted,
        },
        initial: Pose {
            x: start[0],
            y: start[1],
            heading: base.scenario.initial.heading,
        },
        clock: base.run.clock.clone(),
        output_formats: vec![
            "cases.jsonl: document-svg/counterexample-dataset 1.0 cases, JSON Lines".into(),
            "cases/*/contract.json: document-svg/simtest 1.0".into(),
            "cases/*/trace.jsonl: document-svg/simtest-trace 1.0, JSON Lines".into(),
            "cases/*/result.json: document-svg/simtest-result 1.0".into(),
            "cases/*/overlay.svg and overlay.svg: SVG over the unchanged drawing".into(),
        ],
        assets: prepared.assets.clone(),
        evaluation: EvaluationInfo {
            expectations: base
                .expectations
                .iter()
                .map(|e| ExpectationInfo {
                    id: e.id().into(),
                    kind: e.name().into(),
                })
                .collect(),
            judged_by: "the base contract's simtest expectations, judged on each case's trace in virtual time".into(),
            visual_similarity: false,
        },
    }
}

fn reproducibility(prepared: &Prepared) -> DatasetReproducibility {
    let mut limits = prepared.capabilities.reproducibility_limits.clone();
    limits.push("only the built-in deterministic kinematic adapter was run; an adapter with a physics solver or a GPU may not give bit-identical traces, and that was not verified".into());
    limits.push("a replay judges recorded traces again; it is not a new run of the policy".into());
    DatasetReproducibility {
        requires: vec![
            "the same spec.json bytes (spec_sha256), including the generator seed".into(),
            "the same drawing and base contract bytes (scene hashes) and assets".into(),
            format!("generator {GENERATOR} {GENERATOR_VERSION}"),
            format!(
                "adapter {} {}",
                prepared.capabilities.adapter, prepared.capabilities.version
            ),
        ],
        limits,
    }
}
