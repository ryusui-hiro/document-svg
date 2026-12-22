//! Hypotheses made into counterexample specifications, run and sorted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::model::{
    BaseVerdict, CaseCounts, CheckedEvidence, Failure, Hypotheses, Hypothesis, Outcome,
    RecordingInfo, Report, ReportFile, Tested, Threshold, VariableInfo,
};
use super::recording::Recording;
use super::{
    HYPOTHESES_SCHEMA, MAX_HYPOTHESES, REPORT_SCHEMA, Refusal, SCHEMA_VERSION, compare, context,
    is_id, micro, refusal, report,
};
use crate::counterexample::{
    Case, CaseOrigin, Dataset, Generator, Inputs, ParameterInfo, Prepared, Proposal,
    ProposalOrigin, Search, Spec, Strategy, boundary, check, generate,
};
use crate::fwtrace::TraceIndex;
use crate::sdk::DocumentManifest;
use crate::sdk::annotation::AnnotationSet;
use crate::sdk::manifest::sha256_hex;
use crate::simtest::{SimAdapter, Verdict, evaluate, run};

/// What the outcomes mean, as every report states it.
pub(super) const MEANING: &str = "reproduced means that changing this one variable makes the simulated run fail the same expectations; another condition may do so too, so it is not the cause. not_reproduced is about the values tried on this adapter. inexpressible hypotheses are not refuted: the specification has no variable or value for them. The adapter's own limits apply to all of them.";

/// Everything a test is made with.
pub struct Setting<'a> {
    pub spec: &'a Spec,
    /// SHA-256 of the specification's file.
    pub spec_sha256: &'a str,
    pub inputs: &'a Inputs,
    pub adapter: &'a dyn SimAdapter,
    pub recording: &'a Recording,
    /// Of the same drawing as the specification.
    pub drawing: &'a DocumentManifest,
    pub trace: Option<&'a TraceIndex>,
    /// The second of the recording the run starts at, from a person.
    pub start_seconds: Option<f64>,
    /// The expectations the recording fails, from a person: they replace
    /// the model's.
    pub expectations: &'a [String],
    /// The folder of the calibrated map the robot was localised on.
    pub map: Option<&'a Path>,
}

/// A report and every file of its folder, by relative path.
#[derive(Clone, Debug)]
pub struct Examination {
    pub report: Report,
    /// One per hypothesis on the drawing, undecided, for
    /// `docsvg annotate compare` and a person's review.
    pub annotations: AnnotationSet,
    pub files: BTreeMap<String, Vec<u8>>,
}

fn check_answer(
    setting: &Setting,
    answer: &Hypotheses,
    prepared: &Prepared,
) -> Result<Vec<String>, Vec<Refusal>> {
    let mut refusals = Vec::new();
    let mut refuse = |code: &str, subject: &str, message: String| {
        refusals.push(refusal(code, Some(subject), message));
    };
    if answer.schema != HYPOTHESES_SCHEMA || answer.schema_version != SCHEMA_VERSION {
        refuse(
            "invalid_hypotheses",
            "schema",
            format!("the answer is not {HYPOTHESES_SCHEMA} {SCHEMA_VERSION}"),
        );
    }
    for (name, given, wanted) in [
        ("spec_id", &answer.spec_id, setting.spec.id.as_str()),
        ("spec_sha256", &answer.spec_sha256, setting.spec_sha256),
        ("video_id", &answer.video_id, &setting.recording.video_id),
        ("revision", &answer.revision, &setting.recording.revision),
    ] {
        if given != wanted {
            refuse(
                "stale_hypotheses",
                name,
                format!("the hypotheses are about {given}, not {wanted}"),
            );
        }
    }
    if !(answer.failure.at_seconds.is_finite() && answer.failure.at_seconds >= 0.0) {
        refuse(
            "invalid_hypotheses",
            "failure.at_seconds",
            "the failure is at a second of the recording, 0 or later".into(),
        );
    }
    if let Some(start) = setting.start_seconds
        && !start.is_finite()
    {
        refuse(
            "invalid_hypotheses",
            "start",
            "the start is a second of the recording".into(),
        );
    }
    if answer.hypotheses.is_empty() || answer.hypotheses.len() > MAX_HYPOTHESES {
        refuse(
            "invalid_hypotheses",
            "hypotheses",
            format!("give 1 to {MAX_HYPOTHESES} hypotheses"),
        );
    }
    // Folder names, on file systems that do not tell case apart too.
    let mut seen = BTreeSet::new();
    for hypothesis in &answer.hypotheses {
        if !is_id(&hypothesis.id) {
            refuse(
                "invalid_hypotheses",
                &hypothesis.id,
                "a hypothesis id is 1 to 48 letters, digits, '-', '_' or '.', not starting or ending with '.'".into(),
            );
        } else if !seen.insert(hypothesis.id.to_ascii_lowercase()) {
            refuse(
                "invalid_hypotheses",
                &hypothesis.id,
                "another hypothesis has this id".into(),
            );
        }
        if hypothesis.text.trim().is_empty() {
            refuse(
                "invalid_hypotheses",
                &hypothesis.id,
                "a hypothesis says what is thought to have happened".into(),
            );
        }
    }
    let mut observed: Vec<String> = Vec::new();
    let given = if setting.expectations.is_empty() {
        &answer.failure.expectations
    } else {
        setting.expectations
    };
    for id in given {
        if !prepared.base.expectations.iter().any(|e| e.id() == id) {
            refuse(
                "unknown_expectation",
                id,
                format!(
                    "the contract has no expectation {id:?}; it has {}",
                    prepared
                        .base
                        .expectations
                        .iter()
                        .map(|e| e.id())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        } else if !observed.contains(id) {
            observed.push(id.clone());
        }
    }
    if given.is_empty() {
        refuse(
            "invalid_hypotheses",
            "failure.expectations",
            "which expectations the recorded run does not meet is needed to tell a reproduction"
                .into(),
        );
    }
    if refusals.is_empty() {
        Ok(observed)
    } else {
        Err(refusals)
    }
}

/// The base scene, which has to pass what the recording fails.
fn base_verdicts(
    prepared: &Prepared,
    adapter: &dyn SimAdapter,
    observed: &[String],
) -> Result<Vec<BaseVerdict>, Vec<Refusal>> {
    let done = run(&prepared.base, adapter)?;
    let result = evaluate(&prepared.base, &done.trace);
    let verdicts: Vec<BaseVerdict> = result
        .assertions
        .iter()
        .map(|assertion| BaseVerdict {
            expectation: assertion.id.clone(),
            kind: assertion.kind.clone(),
            verdict: assertion.verdict,
            observed_to_fail: observed.contains(&assertion.id),
        })
        .collect();
    let refusals: Vec<Refusal> = verdicts
        .iter()
        .filter(|v| v.observed_to_fail && v.verdict != Verdict::Pass)
        .map(|v| {
            refusal(
                "base_does_not_pass",
                Some(&v.expectation),
                "the unchanged scene does not pass this expectation in the simulation, so failing it with a variable changed would say nothing",
            )
        })
        .collect();
    if refusals.is_empty() {
        Ok(verdicts)
    } else {
        Err(refusals)
    }
}

/// Why a hypothesis cannot be said with the specification.
struct Unsaid {
    reason: &'static str,
    message: String,
}

fn info(resolved: &ParameterInfo) -> VariableInfo {
    VariableInfo {
        id: resolved.id.clone(),
        kind: resolved.kind.clone(),
        unit: resolved.unit.clone(),
        base: resolved.base,
        range: resolved.range,
    }
}

/// Whether the variable takes the value.
fn takes(variable: &ParameterInfo, value: f64) -> Result<(), Unsaid> {
    let [low, high] = variable.range;
    let unit = &variable.unit;
    let (reason, message) = if !(value.is_finite() && value >= low && value <= high) {
        (
            "outside_range",
            format!(
                "{value} {unit} is outside the range {low} to {high} the specification declares; it is not moved into it"
            ),
        )
    } else if variable.integer && value.fract() != 0.0 {
        (
            "not_integer",
            format!("{} is whole numbers, and {value} is not one", variable.id),
        )
    } else if value == variable.base {
        (
            "base_value",
            format!("{value} {unit} is the value the scene already has, so nothing would change"),
        )
    } else {
        return Ok(());
    };
    Err(Unsaid { reason, message })
}

/// The specification that varies one variable around a hypothesis.
fn specification(
    setting: &Setting,
    prepared: &Prepared,
    index: usize,
    hypothesis: &Hypothesis,
    observed: &[String],
    by: Option<&str>,
) -> Spec {
    let resolved = &prepared.parameters[index];
    let mut parameter = resolved.parameter.clone();
    let mut proposals = Vec::new();
    if let Some(value) = hypothesis.value {
        let info = &resolved.info;
        let [low, high] = info.range;
        // A twentieth of the range, on the variable's grid.
        let step = ((high - low) / 20.0).max(info.resolution);
        let step = if info.integer { step.ceil() } else { step };
        let mut levels: Vec<f64> = [-2.0, -1.0, 1.0, 2.0]
            .into_iter()
            .map(|k| value + k * step)
            .filter(|v| (low..=high).contains(v))
            .map(|v| resolved.snap(v))
            // Not past the base: that would be the opposite change.
            .filter(|v| (v - info.base) * (value - info.base) > 0.0 && *v != value)
            .collect();
        levels.dedup();
        if levels.is_empty() {
            levels.push(value);
        }
        parameter.levels = Some(levels);
        parameter.steps = None;
        proposals.push(Proposal {
            id: hypothesis.id.clone(),
            origin: ProposalOrigin::Ai,
            by: by.map(str::to_owned),
            note: Some(hypothesis.text.clone()),
            values: BTreeMap::from([(info.id.clone(), value)]),
        });
    }
    let mut scene = setting.spec.scene.clone();
    scene.drawing.sha256 = Some(prepared.scene.drawing_sha256.clone());
    scene.contract.sha256 = Some(prepared.scene.contract_file_sha256.clone());
    Spec {
        schema: None,
        format: setting.spec.format.clone(),
        version: setting.spec.version.clone(),
        id: format!("hypothesis-{}", hypothesis.id),
        title: Some(format!(
            "{} of {} around a hypothesis",
            resolved.info.id, setting.spec.id
        )),
        scene,
        generator: Generator {
            strategy: Strategy::OneAtATime,
            seed: setting.spec.generator.seed,
            count: None,
            max_cases: None,
        },
        parameters: vec![parameter],
        constraints: setting.spec.constraints.clone(),
        proposals,
        physics: setting.spec.physics.clone(),
        search: Some(Search {
            expectations: observed.to_vec(),
            ..setting
                .spec
                .search
                .clone()
                .map_or_else(Search::default, |s| Search { shrink: true, ..s })
        }),
    }
}

/// The value a case of a one-variable dataset has.
fn case_value(case: &Case) -> f64 {
    case.values.first().and_then(|v| v.adopted).unwrap_or(0.0)
}

fn reproduces(case: &Case, observed: &[String]) -> bool {
    observed.iter().all(|id| case.falsified.contains(id))
}

/// Where each expectation begins to fail, on either side of the base.
fn thresholds(
    derived: &Prepared,
    adapter: &dyn SimAdapter,
    dataset: &Dataset,
    observed: &[String],
) -> Vec<Threshold> {
    let Some(base) = derived.parameters.first().map(|p| p.info.base) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for id in observed {
        for side in [-1.0, 1.0] {
            let away = |value: f64| (value - base) * side;
            let nearest = dataset
                .cases
                .iter()
                .filter(|case| case.falsified.contains(id))
                .map(case_value)
                .filter(|value| away(*value) > 0.0)
                .min_by(|a, b| away(*a).total_cmp(&away(*b)));
            if let Some(boundary) = nearest.and_then(|value| boundary(derived, adapter, value, id))
            {
                found.push(Threshold {
                    expectation: id.clone(),
                    fails_at: boundary.failing,
                    // The base passes, or nothing would have been tried.
                    holds_at: boundary.passing.unwrap_or(base),
                    unit: boundary.unit,
                });
            }
        }
    }
    found
}

/// Sorts the cases of a hypothesis into its outcome.
fn sort(tested: &mut Tested, dataset: &Dataset, observed: &[String]) {
    let changed: Vec<&Case> = dataset
        .cases
        .iter()
        .filter(|case| case.origin != CaseOrigin::Shrink && case.values.iter().any(|v| v.varied))
        .collect();
    let judged = |case: &Case| {
        observed.iter().all(|id| {
            case.assertions
                .iter()
                .any(|a| &a.id == id && a.verdict != Verdict::Unknown)
        })
    };
    let counts = &mut tested.cases;
    counts.total = changed.len();
    let mut partly = BTreeSet::new();
    let mut best: Option<&Case> = None;
    for case in &changed {
        if !judged(case) {
            counts.not_judged += 1;
            continue;
        }
        if !reproduces(case, observed) {
            counts.other += 1;
            partly.extend(observed.iter().filter(|id| case.falsified.contains(id)));
            continue;
        }
        counts.reproducing += 1;
        let away = |case: &Case| {
            tested
                .value
                .map_or(0.0, |value| (case_value(case) - value).abs())
        };
        if best.is_none_or(|b| away(case) < away(b)) {
            best = Some(case);
        }
    }
    let unit = tested
        .variable
        .as_ref()
        .map_or_else(String::new, |v| v.unit.clone());
    let id = tested.named.clone().unwrap_or_default();
    if let Some(case) = best {
        let value = case_value(case);
        tested.outcome = Outcome::Reproduced;
        tested.reason = "failure_reproduced".into();
        tested.at_value = tested.value.map(|given| given == value);
        tested.case = Some(case.id.clone());
        tested.case_value = Some(value);
        tested.message = match tested.at_value {
            Some(false) => format!(
                "not at the value given, but at {id} = {value} {unit} the run fails {}",
                observed.join(" and ")
            ),
            _ => format!(
                "at {id} = {value} {unit} the run fails {}",
                observed.join(" and ")
            ),
        };
    } else if counts.other > 0 {
        tested.outcome = Outcome::NotReproduced;
        let (reason, message) = if partly.is_empty() {
            (
                "failure_absent",
                format!(
                    "none of the {} value(s) of {id} tried makes the run fail {}",
                    counts.other,
                    observed.join(" and ")
                ),
            )
        } else {
            (
                "failure_partly",
                format!(
                    "{id} makes the run fail {} but never all of {} in one run",
                    partly
                        .iter()
                        .map(|id| id.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    observed.join(", ")
                ),
            )
        };
        tested.reason = reason.into();
        tested.message = message;
    } else {
        tested.outcome = Outcome::Untested;
        tested.reason = "no_case_judged".into();
        let why: BTreeSet<String> = changed
            .iter()
            .flat_map(|case| &case.violations)
            .map(|violation| violation.message.clone())
            .take(3)
            .collect();
        tested.message = format!(
            "none of the {} case(s) could be judged{}",
            counts.total,
            if why.is_empty() {
                String::new()
            } else {
                format!(": {}", why.into_iter().collect::<Vec<_>>().join("; "))
            }
        );
    }
}

/// Tries every hypothesis and writes the report.
///
/// # Errors
///
/// The refusals of the specification, an answer about another specification
/// or recording, an unknown expectation, a base scene that does not pass
/// what the recording fails, or a map or trace of another drawing. Nothing
/// is run for a refused answer.
pub fn test(setting: &Setting, answer: &Hypotheses) -> Result<Examination, Vec<Refusal>> {
    let prepared = check(setting.spec, setting.inputs, setting.adapter)?;
    let observed = check_answer(setting, answer, &prepared)?;
    if setting.drawing.source_sha256 != prepared.scene.drawing_sha256 {
        return Err(vec![refusal(
            "stale_document",
            Some("drawing"),
            "the drawing given is not the specification's",
        )]);
    }
    if let Some(trace) = setting.trace {
        context::check_trace(trace, &prepared.scene.drawing_sha256).map_err(|r| vec![r])?;
    }
    let places = setting
        .map
        .map(|map| compare::Places::open(map, &prepared, setting.recording))
        .transpose()
        .map_err(|r| vec![r])?;
    let base = base_verdicts(&prepared, setting.adapter, &observed)?;

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut frames = Frames::default();
    let mut hypotheses = Vec::new();
    let mut runs = Vec::new();
    for hypothesis in &answer.hypotheses {
        let evidence = look_up(setting, hypothesis, &mut frames, &mut files);
        let mut tested = Tested {
            id: hypothesis.id.clone(),
            text: hypothesis.text.clone(),
            outcome: Outcome::Inexpressible,
            reason: String::new(),
            message: String::new(),
            named: hypothesis.variable.clone(),
            variable: None,
            value: hypothesis.value.filter(|value| value.is_finite()),
            confidence: hypothesis.confidence.filter(|value| value.is_finite()),
            evidence_found: evidence.iter().any(|one| one.status == "found"),
            evidence,
            cases: CaseCounts::default(),
            case: None,
            case_value: None,
            at_value: None,
            thresholds: Vec::new(),
            dataset: None,
            comparison: None,
            comparison_missing: None,
        };
        let index = hypothesis.variable.as_ref().and_then(|variable| {
            prepared
                .parameters
                .iter()
                .position(|resolved| &resolved.info.id == variable)
        });
        tested.variable = index.map(|index| info(&prepared.parameters[index].info));
        let said = match (&hypothesis.variable, index) {
            (None, _) => Err(Unsaid {
                reason: "no_variable",
                message: "no variable of the specification stands for this condition".into(),
            }),
            (Some(variable), None) => Err(Unsaid {
                reason: "unknown_variable",
                message: format!("the specification declares no variable {variable:?}"),
            }),
            (_, Some(index)) => hypothesis
                .value
                .map_or(Ok(()), |value| {
                    takes(&prepared.parameters[index].info, value)
                })
                .map(|()| index),
        };
        match said {
            Err(unsaid) => {
                tested.reason = unsaid.reason.into();
                tested.message = unsaid.message;
            }
            Ok(index) => {
                let spec = specification(
                    setting,
                    &prepared,
                    index,
                    hypothesis,
                    &observed,
                    answer.origin.model.as_deref(),
                );
                let dataset = generate(&spec, setting.inputs, setting.adapter)?;
                sort(&mut tested, &dataset, &observed);
                let folder = format!("hypotheses/{}", hypothesis.id);
                if let Some(id) = &tested.case {
                    let derived = check(&spec, setting.inputs, setting.adapter)?;
                    tested.thresholds = thresholds(&derived, setting.adapter, &dataset, &observed);
                    let failure = Failure {
                        expectations: observed.clone(),
                        ..answer.failure.clone()
                    };
                    match compare::compare(
                        setting,
                        &failure,
                        &dataset,
                        id,
                        places.as_ref(),
                        &format!("{folder}/comparison"),
                        &mut frames,
                        &mut files,
                    ) {
                        Ok((comparison, path)) => {
                            runs.push((hypothesis.id.clone(), path));
                            tested.comparison = Some(comparison);
                        }
                        Err(why) => tested.comparison_missing = Some(why),
                    }
                }
                tested.dataset = Some(format!("{folder}/dataset"));
                for (path, bytes) in dataset.files {
                    files.insert(format!("{folder}/dataset/{path}"), bytes);
                }
            }
        }
        hypotheses.push(tested);
    }

    let mut report = Report {
        schema: REPORT_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        meaning: MEANING.into(),
        spec_id: setting.spec.id.clone(),
        spec_sha256: setting.spec_sha256.into(),
        drawing_sha256: prepared.scene.drawing_sha256.clone(),
        contract_sha256: prepared.scene.contract_sha256.clone(),
        adapter: format!(
            "{} {}",
            prepared.capabilities.adapter, prepared.capabilities.version
        ),
        recording: RecordingInfo {
            video_id: setting.recording.video_id.clone(),
            revision: setting.recording.revision.clone(),
            kind: setting.recording.kind.into(),
            frames: setting.recording.frames.len(),
            reads_ignored: setting.recording.ignored,
        },
        trace_run_id: setting.trace.map(|trace| trace.run_id.clone()),
        origin: answer.origin.clone(),
        failure: Failure {
            at_seconds: micro(answer.failure.at_seconds),
            expectations: observed,
            text: answer.failure.text.clone(),
        },
        expectations_from: if setting.expectations.is_empty() {
            "model"
        } else {
            "person"
        }
        .into(),
        base,
        hypotheses,
        files: Vec::new(),
    };
    let overlay = report::overlay(
        &prepared,
        &setting.inputs.drawing,
        &report,
        &runs,
        places.as_ref(),
        setting.recording,
    )
    .map_err(|problem| vec![refusal("overlay", None, problem.to_string())])?;
    files.insert("overlay.svg".into(), overlay.into_bytes());
    let annotations = report::annotations(&prepared, setting, &report);
    files.insert("annotations.json".into(), report::pretty(&annotations));
    files.insert(
        "report.md".into(),
        report::markdown(&report, &prepared.scene.unit).into_bytes(),
    );
    report.files = files
        .iter()
        .map(|(path, bytes)| ReportFile {
            path: path.clone(),
            sha256: sha256_hex(bytes),
            bytes: bytes.len() as u64,
        })
        .collect();
    files.insert("report.json".into(), report::pretty(&report));
    Ok(Examination {
        report,
        annotations,
        files,
    })
}

/// Recorded frames copied into the report, each once.
#[derive(Default)]
pub(super) struct Frames(BTreeMap<usize, String>);

impl Frames {
    pub fn copy(
        &mut self,
        recording: &Recording,
        index: usize,
        files: &mut BTreeMap<String, Vec<u8>>,
    ) -> String {
        self.0
            .entry(index)
            .or_insert_with(|| {
                let frame = &recording.frames[index];
                let name = format!("frames/recorded-{:04}-{:.3}s.png", index + 1, frame.seconds);
                files.insert(name.clone(), frame.png.clone());
                name
            })
            .clone()
    }
}

/// Whether the evidence a hypothesis cites is there.
fn look_up(
    setting: &Setting,
    hypothesis: &Hypothesis,
    frames: &mut Frames,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Vec<CheckedEvidence> {
    hypothesis
        .evidence
        .iter()
        .map(|given| {
            let shown = given
                .frame_seconds
                .map(|seconds| setting.recording.at(seconds));
            let traced = given.trace_id.as_ref().map(|id| {
                setting
                    .trace
                    .map(|trace| trace.operation(id).is_some() || trace.span(id).is_some())
            });
            // Everything cited has to be there.
            let status = match (shown, traced) {
                (Some(None), _) => "not_shown",
                (_, Some(None)) => "no_trace",
                (_, Some(Some(false))) => "not_in_trace",
                (None, None) => "empty",
                _ => "found",
            };
            CheckedEvidence {
                frame_seconds: given.frame_seconds.filter(|seconds| seconds.is_finite()),
                trace_id: given.trace_id.clone(),
                text: given.text.clone(),
                status: status.into(),
                frame: shown
                    .flatten()
                    .map(|index| frames.copy(setting.recording, index, files)),
            }
        })
        .collect()
}
