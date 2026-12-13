//! Measuring a goal's items and judging them against a baseline scorecard.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::model::{
    BaselineRef, CheckScore, Cost, FileRef, Generator, Goal, GoalItem, GoalRef, ItemScore, Metric,
    Scorecard, Summary,
};
use super::{
    GOAL_FORMAT, MAX_GOAL_BYTES, MAX_ITEMS, MAX_NAMED, MAX_REFERENCES, SCORECARD_FORMAT, VERSION,
    scorecard_digest,
};
use crate::kernel_eval::{Kernel, Refusal};
use crate::sdk::manifest::sha256_hex;
use crate::{ConversionReport, ConvertOptions};

/// Converts one corpus file into a folder of SVG pages and
/// `conversion.json`. The command line uses [`DefaultConverter`]; tests plug
/// in others to stand for a change of the converter.
pub trait Converter {
    /// Converts `input` into `output`, a folder that does not exist yet.
    ///
    /// # Errors
    ///
    /// Whatever the conversion fails with; the item is then measured as
    /// `failed`.
    fn convert(&self, input: &Path, output: &Path) -> crate::Result<ConversionReport>;
}

/// [`crate::convert_path`] with the default options: the default output.
pub struct DefaultConverter;

impl Converter for DefaultConverter {
    fn convert(&self, input: &Path, output: &Path) -> crate::Result<ConversionReport> {
        crate::convert_path(input, output, &ConvertOptions::default())
    }
}

/// What measures the items.
pub struct Measurer<'a> {
    pub converter: &'a dyn Converter,
    /// The kernels a kernel-eval plan may name.
    pub kernels: &'a [Box<dyn Kernel>],
    /// Where conversions are written, one folder per item; a temporary
    /// folder that is removed afterwards when absent.
    pub work_dir: Option<&'a Path>,
}

/// What only the caller knows: the change's name, the results of the
/// required checks it ran and the tokens it spent.
#[derive(Clone, Debug, Default)]
pub struct CallerInputs {
    pub label: Option<String>,
    /// Check id to `passed` or `failed`.
    pub checks: BTreeMap<String, String>,
    pub tokens: Option<u64>,
}

const NOT_VERIFIED: [&str; 4] = [
    "required checks are recorded as the caller reported them; docsvg runs no command a goal names",
    "tokens are recorded as the caller reported them; docsvg neither counts nor estimates them and calls no model",
    "similarity scores compare drawings rendered by this build with the reference pictures; they are not a person's judgement of the page",
    "kernel costs are abstract counts from docsvg kernel-eval, not time on a CPU",
];

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn valid_sha(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `path` is a relative path of plain `/`-separated names, so it
/// stays inside the goal's folder on every system.
fn valid_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.contains('\\')
        && !path.contains(':')
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Reads and checks a goal file.
///
/// # Errors
///
/// Every problem found, before anything is measured.
pub fn parse_goal(text: &str) -> Result<Goal, Vec<Refusal>> {
    if text.len() > MAX_GOAL_BYTES {
        return Err(vec![Refusal::new(
            "invalid_goal",
            "$",
            format!("larger than {MAX_GOAL_BYTES} bytes"),
        )]);
    }
    let goal: Goal = serde_json::from_str(text)
        .map_err(|problem| vec![Refusal::new("invalid_goal", "$", problem.to_string())])?;
    let mut refusals = Vec::new();
    let mut refuse = |at: String, message: String| {
        refusals.push(Refusal::new("invalid_goal", at, message));
    };
    if goal.format != GOAL_FORMAT || goal.version != VERSION {
        refuse(
            "format".into(),
            format!("not a {GOAL_FORMAT} {VERSION} document"),
        );
    }
    if goal.id.is_empty() || goal.id.len() > 128 {
        refuse("id".into(), "1 to 128 characters".into());
    }
    if goal.items.is_empty() || goal.items.len() > MAX_ITEMS {
        refuse("items".into(), format!("1 to {MAX_ITEMS} items"));
    }
    let mut ids = BTreeSet::new();
    let mut safety = 0;
    for (k, item) in goal.items.iter().enumerate() {
        let at = |field: &str| format!("items[{k}].{field}");
        if !valid_id(&item.id) {
            refuse(at("id"), "1 to 64 letters, digits, '_', '-' or '.'".into());
        } else if !ids.insert(item.id.clone()) {
            refuse(at("id"), format!("{:?} is used twice", item.id));
        }
        if item.role != "target" && item.role != "guard" {
            refuse(at("role"), "target or guard".into());
        }
        if let Some(sha) = &item.sha256
            && !valid_sha(sha)
        {
            refuse(at("sha256"), "64 lowercase hexadecimal digits".into());
        }
        let conversion_only = !item.references.is_empty()
            || !item.warning_kinds.is_empty()
            || item.unchanged_output
            || item.similarity_tolerance.is_some()
            || item.done_when.is_some();
        let kernel_only = item.base_kernel.is_some()
            || item.candidate_kernel.is_some()
            || item.base_report.is_some();
        match item.kind.as_str() {
            "conversion" => {
                match &item.input {
                    Some(path) if valid_relative(path) => {}
                    Some(_) => refuse(
                        at("input"),
                        "a relative path of '/'-separated names, without '.' or '..'".into(),
                    ),
                    None => refuse(at("input"), "a conversion item names its input".into()),
                }
                if item.plan.is_some() || kernel_only {
                    refuse(
                        at("kind"),
                        "plan, base_kernel, candidate_kernel and base_report belong to kernel_eval items".into(),
                    );
                }
                if item.references.len() > MAX_REFERENCES {
                    refuse(
                        at("references"),
                        format!("at most {MAX_REFERENCES} references"),
                    );
                }
                let mut pages = BTreeSet::new();
                for (r, reference) in item.references.iter().enumerate() {
                    if reference.page == 0 || !pages.insert(reference.page) {
                        refuse(
                            at(&format!("references[{r}].page")),
                            "a page number from 1, once per item".into(),
                        );
                    }
                    if !valid_relative(&reference.png) {
                        refuse(
                            at(&format!("references[{r}].png")),
                            "a relative path of '/'-separated names, without '.' or '..'".into(),
                        );
                    }
                    if let Some(sha) = &reference.sha256
                        && !valid_sha(sha)
                    {
                        refuse(
                            at(&format!("references[{r}].sha256")),
                            "64 lowercase hexadecimal digits".into(),
                        );
                    }
                }
                let mut kinds = BTreeSet::new();
                if item.warning_kinds.len() > MAX_NAMED {
                    refuse(at("warning_kinds"), format!("at most {MAX_NAMED} kinds"));
                }
                for (w, kind) in item.warning_kinds.iter().enumerate() {
                    if !valid_id(&kind.id)
                        || kind.id == "total"
                        || kind.id == "other"
                        || !kinds.insert(kind.id.clone())
                    {
                        refuse(
                            at(&format!("warning_kinds[{w}].id")),
                            "a unique id other than total and other".into(),
                        );
                    }
                    if kind.contains.is_empty() {
                        refuse(
                            at(&format!("warning_kinds[{w}].contains")),
                            "the text the warnings of this kind contain".into(),
                        );
                    }
                }
                if let Some(tolerance) = item.similarity_tolerance
                    && !(tolerance.is_finite() && (0.0..=1.0).contains(&tolerance))
                {
                    refuse(at("similarity_tolerance"), "from 0 to 1".into());
                }
                if let Some(done) = &item.done_when {
                    for (name, value) in [
                        ("min_pixels", done.min_pixels),
                        ("min_structure", done.min_structure),
                        ("min_edges", done.min_edges),
                    ] {
                        if let Some(value) = value
                            && !(value.is_finite() && (0.0..=1.0).contains(&value))
                        {
                            refuse(at(&format!("done_when.{name}")), "from 0 to 1".into());
                        }
                    }
                }
            }
            "kernel_eval" => {
                match &item.plan {
                    Some(path) if valid_relative(path) => {}
                    Some(_) => refuse(
                        at("plan"),
                        "a relative path of '/'-separated names, without '.' or '..'".into(),
                    ),
                    None => refuse(at("plan"), "a kernel_eval item names its plan".into()),
                }
                if let Some(path) = &item.base_report
                    && !valid_relative(path)
                {
                    refuse(
                        at("base_report"),
                        "a relative path of '/'-separated names, without '.' or '..'".into(),
                    );
                }
                if item.input.is_some() || conversion_only {
                    refuse(
                        at("kind"),
                        "input, references, warning_kinds, unchanged_output, similarity_tolerance and done_when belong to conversion items".into(),
                    );
                }
            }
            "safety_limits" => {
                safety += 1;
                if item.role != "guard" {
                    refuse(at("role"), "safety limits can only be a guard".into());
                }
                if item.input.is_some()
                    || item.plan.is_some()
                    || item.sha256.is_some()
                    || conversion_only
                    || kernel_only
                {
                    refuse(
                        at("kind"),
                        "a safety_limits item takes only id and role".into(),
                    );
                }
            }
            _ => refuse(
                at("kind"),
                "conversion, kernel_eval or safety_limits".into(),
            ),
        }
    }
    if safety > 1 {
        refuse("items".into(), "at most one safety_limits item".into());
    }
    if goal.required_checks.len() > MAX_NAMED {
        refuse(
            "required_checks".into(),
            format!("at most {MAX_NAMED} checks"),
        );
    }
    let mut checks = BTreeSet::new();
    for (k, check) in goal.required_checks.iter().enumerate() {
        if !valid_id(&check.id) || !checks.insert(check.id.clone()) {
            refuse(
                format!("required_checks[{k}].id"),
                "a unique id of letters, digits, '_', '-' or '.'".into(),
            );
        }
    }
    if refusals.is_empty() {
        Ok(goal)
    } else {
        Err(refusals)
    }
}

/// A file of the goal, read and pinned.
struct Loaded {
    role: &'static str,
    path: String,
    full: PathBuf,
    bytes: Vec<u8>,
    sha256: String,
}

/// Reads `relative` under `root`, refusing anything that leaves it.
fn read_under(root: &Path, relative: &str, limit: u64) -> Result<(PathBuf, Vec<u8>), String> {
    if !valid_relative(relative) {
        return Err(format!(
            "{relative}: not a relative path of '/'-separated names"
        ));
    }
    let joined = relative
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part));
    let full = joined
        .canonicalize()
        .map_err(|problem| format!("{relative}: {problem}"))?;
    if !full.starts_with(root) {
        return Err(format!("{relative}: leaves the goal's folder"));
    }
    let metadata = std::fs::metadata(&full).map_err(|problem| format!("{relative}: {problem}"))?;
    if !metadata.is_file() {
        return Err(format!("{relative}: not a file"));
    }
    if metadata.len() > limit {
        return Err(format!("{relative}: larger than {limit} bytes"));
    }
    let bytes = std::fs::read(&full).map_err(|problem| format!("{relative}: {problem}"))?;
    Ok((full, bytes))
}

fn load(
    root: &Path,
    role: &'static str,
    relative: &str,
    pinned: Option<&String>,
    limit: u64,
    at: String,
    refusals: &mut Vec<Refusal>,
) -> Option<Loaded> {
    match read_under(root, relative, limit) {
        Ok((full, bytes)) => {
            let sha256 = sha256_hex(&bytes);
            if let Some(pin) = pinned
                && *pin != sha256
            {
                refusals.push(Refusal::new(
                    "revision_mismatch",
                    at,
                    format!("{relative} is revision {sha256}, the goal pins {pin}"),
                ));
                return None;
            }
            Some(Loaded {
                role,
                path: relative.into(),
                full,
                bytes,
                sha256,
            })
        }
        Err(problem) => {
            refusals.push(Refusal::new("unreadable_file", at, problem));
            None
        }
    }
}

/// The files of one item.
fn item_files(
    root: &Path,
    k: usize,
    item: &GoalItem,
    refusals: &mut Vec<Refusal>,
) -> Vec<Option<Loaded>> {
    let at = |field: &str| format!("items[{k}].{field}");
    let mut files = Vec::new();
    match item.kind.as_str() {
        "conversion" => {
            if let Some(input) = &item.input {
                files.push(load(
                    root,
                    "input",
                    input,
                    item.sha256.as_ref(),
                    ConvertOptions::default().max_input_bytes,
                    at("input"),
                    refusals,
                ));
            }
            let mut references: Vec<_> = item.references.iter().collect();
            references.sort_by_key(|r| r.page);
            for reference in references {
                files.push(load(
                    root,
                    "reference",
                    &reference.png,
                    reference.sha256.as_ref(),
                    64 * 1024 * 1024,
                    at(&format!("references.page_{}", reference.page)),
                    refusals,
                ));
            }
        }
        "kernel_eval" => {
            if let Some(plan) = &item.plan {
                files.push(load(
                    root,
                    "plan",
                    plan,
                    item.sha256.as_ref(),
                    crate::kernel_eval::MAX_DOCUMENT_BYTES as u64,
                    at("plan"),
                    refusals,
                ));
            }
            if let Some(report) = &item.base_report {
                files.push(load(
                    root,
                    "base_report",
                    report,
                    None,
                    crate::kernel_eval::MAX_DOCUMENT_BYTES as u64,
                    at("base_report"),
                    refusals,
                ));
            }
        }
        _ => {}
    }
    files
}

fn round6(value: f64) -> f64 {
    let rounded = (value * 1e6).round() / 1e6;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn number(value: f64) -> Value {
    serde_json::Number::from_f64(round6(value)).map_or(Value::Null, Value::Number)
}

/// What one item measured, before it is judged.
#[derive(Default)]
struct Measured {
    metrics: Vec<(String, &'static str, Value)>,
    reasons: Vec<String>,
    done: Option<bool>,
}

impl Measured {
    fn push(&mut self, name: impl Into<String>, rule: &'static str, value: Value) {
        self.metrics.push((name.into(), rule, value));
    }
}

/// Removes the folders of this run from a message, so it reads the same
/// wherever the goal was scored.
fn scrub(message: &str, replacements: &[(&Path, &str)]) -> String {
    let mut text = message.to_string();
    for (path, with) in replacements {
        let shown = path.display().to_string();
        if !shown.is_empty() {
            text = text.replace(&shown, with);
        }
    }
    text
}

fn measure_conversion(
    item: &GoalItem,
    files: &[Loaded],
    out: &Path,
    root: &Path,
    converter: &dyn Converter,
) -> Measured {
    let mut measured = Measured::default();
    let input = &files[0];
    let replacements: [(&Path, &str); 3] = [
        (&input.full, &input.path),
        (out, "<output>"),
        (root, "<goal>"),
    ];
    let report = match converter.convert(&input.full, out) {
        Ok(report) => report,
        Err(problem) => {
            measured.push(
                "conversion.status",
                "conversion_status",
                Value::from("failed"),
            );
            measured.reasons.push(format!(
                "the conversion failed: {}",
                scrub(&problem.to_string(), &replacements)
            ));
            if item.done_when.is_some() {
                measured.done = Some(false);
            }
            return measured;
        }
    };
    measured.push("conversion.status", "conversion_status", Value::from("ok"));
    measured.push(
        "source_format",
        "must_not_change",
        serde_json::to_value(report.source_format).unwrap_or(Value::Null),
    );
    measured.push("pages", "must_not_change", Value::from(report.page_count));
    measured.push(
        "warnings.total",
        "lower_is_better",
        Value::from(report.warnings.len()),
    );
    if !item.warning_kinds.is_empty() {
        let mut counts: Vec<u64> = vec![0; item.warning_kinds.len() + 1];
        for warning in &report.warnings {
            let kind = item
                .warning_kinds
                .iter()
                .position(|kind| warning.contains(&kind.contains))
                .unwrap_or(item.warning_kinds.len());
            counts[kind] += 1;
        }
        for (kind, count) in item.warning_kinds.iter().zip(&counts) {
            measured.push(
                format!("warnings.{}", kind.id),
                "lower_is_better",
                Value::from(*count),
            );
        }
        measured.push(
            "warnings.other",
            "lower_is_better",
            Value::from(counts[item.warning_kinds.len()]),
        );
    }
    // The pages as written, by name and content.
    let mut listing = String::new();
    let mut pages = BTreeMap::new();
    for page in &report.pages {
        let name = Path::new(&page.svg)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::read(out.join(&name)) {
            Ok(bytes) => {
                listing.push_str(&format!("{name} {}\n", sha256_hex(&bytes)));
                pages.insert(page.number, bytes);
            }
            Err(problem) => {
                listing.push_str(&format!("{name} unreadable\n"));
                measured.reasons.push(format!("{name}: {problem}"));
            }
        }
    }
    measured.push(
        "output.sha256",
        if item.unchanged_output {
            "must_not_change"
        } else {
            "recorded"
        },
        Value::from(sha256_hex(listing.as_bytes())),
    );
    let mut lowest: BTreeMap<&str, Option<f64>> = BTreeMap::new();
    for (reference, file) in {
        let mut references: Vec<_> = item.references.iter().collect();
        references.sort_by_key(|r| r.page);
        references
    }
    .into_iter()
    .zip(&files[1..])
    {
        let scores = match pages.get(&reference.page) {
            Some(svg) => crate::review::similarity(
                svg,
                crate::review::Reference::Bytes(&file.bytes),
                &crate::review::SimilarityOptions::default(),
            )
            .map(|s| [s.pixels, s.structure, s.edges, s.alpha])
            .map_err(|problem| scrub(&problem.to_string(), &replacements)),
            None => Err(format!(
                "the output has no page {} ({} pages)",
                reference.page, report.page_count
            )),
        };
        let scores = match scores {
            Ok(scores) => Some(scores.map(round6)),
            Err(problem) => {
                measured
                    .reasons
                    .push(format!("page {}: {problem}", reference.page));
                None
            }
        };
        for (k, name) in ["pixels", "structure", "edges", "alpha"].iter().enumerate() {
            let value = scores.map(|s| s[k]);
            measured.push(
                format!("page.{}.{name}", reference.page),
                "higher_is_better",
                value.map_or(Value::Null, number),
            );
            let entry = lowest.entry(name).or_insert(Some(f64::INFINITY));
            *entry = match (*entry, value) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => None,
            };
        }
    }
    if let Some(done) = &item.done_when {
        let mut met = true;
        if let Some(max) = done.max_warnings {
            met &= report.warnings.len() as u64 <= max;
        }
        for (name, min) in [
            ("pixels", done.min_pixels),
            ("structure", done.min_structure),
            ("edges", done.min_edges),
        ] {
            if let Some(min) = min {
                met &= matches!(lowest.get(name), Some(Some(value)) if *value >= min);
            }
        }
        measured.done = Some(met);
    }
    measured
}

fn measure_kernel(
    item: &GoalItem,
    files: &[Loaded],
    root: &Path,
    kernels: &[Box<dyn Kernel>],
) -> Measured {
    let mut measured = Measured::default();
    let plan = &files[0];
    let refused = |measured: &mut Measured, refusals: &[Refusal]| {
        measured.push(
            "kernel_eval.status",
            "kernel_eval_status",
            Value::from("refused"),
        );
        for refusal in refusals {
            measured.reasons.push(format!(
                "kernel-eval refused: {}",
                scrub(&refusal.to_string(), &[(root, "<goal>")])
            ));
        }
        measured.done = Some(false);
    };
    let Ok(text) = std::str::from_utf8(&plan.bytes) else {
        refused(
            &mut measured,
            &[Refusal::new("invalid_plan", "$", "the plan is not UTF-8")],
        );
        return measured;
    };
    let folder = plan
        .path
        .rsplit_once('/')
        .map(|(folder, _)| format!("{folder}/"))
        .unwrap_or_default();
    let read = |path: &str| -> Result<Vec<u8>, String> {
        read_under(
            root,
            &format!("{folder}{path}"),
            crate::fabrication::MAX_SOURCE_BYTES,
        )
        .map(|(_, bytes)| bytes)
    };
    let report = match crate::kernel_eval::evaluate_with(text, &read, kernels) {
        Ok(report) => report,
        Err(refusals) => {
            refused(&mut measured, &refusals);
            return measured;
        }
    };
    let base = match files.get(1) {
        Some(file) => {
            match std::str::from_utf8(&file.bytes)
                .map_err(|_| Refusal::new("invalid_report", "$", "not UTF-8"))
                .and_then(crate::kernel_eval::parse_report)
            {
                Ok(base) => base,
                Err(refusal) => {
                    refused(&mut measured, &[refusal]);
                    return measured;
                }
            }
        }
        None => report.clone(),
    };
    let comparison = match crate::kernel_eval::compare(
        &base,
        &report,
        item.base_kernel.as_deref(),
        item.candidate_kernel.as_deref(),
    ) {
        Ok(comparison) => comparison,
        Err(refusals) => {
            refused(&mut measured, &refusals);
            return measured;
        }
    };
    measured.push(
        "kernel_eval.status",
        "kernel_eval_status",
        Value::from(comparison.status.clone()),
    );
    measured.push(
        "kernel_eval.mode",
        "recorded",
        Value::from(comparison.mode.clone()),
    );
    let mut verdicts: BTreeMap<&str, u64> = BTreeMap::new();
    for pair in &comparison.pairs {
        *verdicts.entry(pair.verdict.as_str()).or_default() += 1;
    }
    for (verdict, count) in verdicts {
        measured.push(
            format!("kernel_eval.pairs.{verdict}"),
            "recorded",
            Value::from(count),
        );
    }
    measured.push(
        "kernel_eval.report_digest",
        "recorded",
        Value::from(report.digest.clone()),
    );
    measured.reasons.extend(
        comparison
            .reasons
            .iter()
            .map(|reason| format!("kernel-eval {}: {reason}", comparison.status)),
    );
    measured.done = Some(comparison.status == "accepted");
    measured
}

fn measure_safety() -> Measured {
    let mut measured = Measured::default();
    for runtime in crate::Runtime::ALL {
        for limit in crate::capabilities(runtime).limits {
            let at = format!("limits.{}.{}", runtime.name(), limit.name);
            measured.push(
                format!("{at}.default"),
                "must_not_increase",
                Value::from(limit.default),
            );
            measured.push(
                format!("{at}.hard_maximum"),
                "must_not_increase",
                limit.hard_maximum.map_or(Value::Null, Value::from),
            );
        }
    }
    let defaults = ConvertOptions::default();
    for (name, value) in [
        ("max_input_bytes", defaults.max_input_bytes),
        ("max_zip_entry_bytes", defaults.max_zip_entry_bytes),
        ("max_pages", defaults.max_pages as u64),
        ("max_xml_events", defaults.max_xml_events as u64),
    ] {
        measured.push(
            format!("convert_options.{name}"),
            "must_not_increase",
            Value::from(value),
        );
    }
    for (name, value) in [
        (
            "outline_embedded_pdf_text",
            defaults.outline_embedded_pdf_text,
        ),
        ("embed_drawio_source", defaults.embed_drawio_source),
    ] {
        measured.push(
            format!("convert_options.{name}"),
            "must_not_change",
            Value::from(value),
        );
    }
    measured
}

/// An order on values where a missing value (`null`) is the worst: largest
/// when `lower` is better, smallest otherwise.
fn as_number(value: &Value, lower: bool) -> f64 {
    value.as_f64().unwrap_or(if lower {
        f64::INFINITY
    } else {
        f64::NEG_INFINITY
    })
}

fn rank_kernel(status: &str) -> u8 {
    match status {
        "accepted" => 3,
        "no_change" => 2,
        "rejected" => 1,
        _ => 0,
    }
}

/// How `current` moved from `baseline` under `rule`.
fn judge(rule: &str, current: &Value, baseline: Option<&Value>, tolerance: f64) -> &'static str {
    if rule == "kernel_eval_status" {
        let now = rank_kernel(current.as_str().unwrap_or(""));
        // A candidate the comparison rejects is never kept, baseline or not.
        if now <= 1 {
            return "worse";
        }
        return match baseline {
            None => "new",
            Some(before) => {
                let before = rank_kernel(before.as_str().unwrap_or(""));
                match now.cmp(&before) {
                    std::cmp::Ordering::Greater => "improved",
                    std::cmp::Ordering::Equal => "unchanged",
                    std::cmp::Ordering::Less => "worse",
                }
            }
        };
    }
    let Some(before) = baseline else {
        return "new";
    };
    match rule {
        "conversion_status" => match (before.as_str(), current.as_str()) {
            (a, b) if a == b => "unchanged",
            (_, Some("ok")) => "improved",
            _ => "worse",
        },
        "lower_is_better" | "higher_is_better" => {
            let lower = rule == "lower_is_better";
            let (b, c) = (as_number(before, lower), as_number(current, lower));
            if b == c || (c - b).abs() <= tolerance {
                "unchanged"
            } else if (c < b) == lower {
                "improved"
            } else {
                "worse"
            }
        }
        "must_not_change" => {
            if current == before {
                "unchanged"
            } else {
                "worse"
            }
        }
        "must_not_increase" => {
            let (b, c) = (as_number(before, true), as_number(current, true));
            if b == c {
                "unchanged"
            } else if c > b {
                "worse"
            } else {
                "changed"
            }
        }
        _ => {
            if current == before {
                "unchanged"
            } else {
                "changed"
            }
        }
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Measures `goal_text` (the goal file's bytes as text) with the default
/// converter and the built-in kernels, and judges it against `baseline`.
/// Paths in the goal are relative to `root`, the goal file's folder.
///
/// # Errors
///
/// The refusals when the goal is invalid, a file is missing, outside the
/// goal's folder or not the revision pinned by the goal or the baseline,
/// the baseline belongs to another goal, or a check result names no
/// required check. Nothing is measured then.
pub fn score(
    goal_text: &str,
    root: &Path,
    baseline: Option<&Scorecard>,
    inputs: &CallerInputs,
    work_dir: Option<&Path>,
) -> Result<Scorecard, Vec<Refusal>> {
    let kernels = crate::kernel_eval::builtin_kernels();
    score_with(
        goal_text,
        root,
        baseline,
        inputs,
        &Measurer {
            converter: &DefaultConverter,
            kernels: &kernels,
            work_dir,
        },
    )
}

/// [`score`] with another converter, other kernels or a kept work folder.
///
/// # Errors
///
/// As [`score`].
pub fn score_with(
    goal_text: &str,
    root: &Path,
    baseline: Option<&Scorecard>,
    inputs: &CallerInputs,
    measurer: &Measurer<'_>,
) -> Result<Scorecard, Vec<Refusal>> {
    let goal = parse_goal(goal_text)?;
    let goal_sha = sha256_hex(goal_text.as_bytes());
    let root = root
        .canonicalize()
        .map_err(|problem| vec![Refusal::new("unreadable_file", "$", problem.to_string())])?;
    let mut refusals = Vec::new();
    if let Some(base) = baseline
        && base.goal.sha256 != goal_sha
    {
        refusals.push(Refusal::new(
            "goal_mismatch",
            "baseline.goal",
            format!(
                "the baseline scorecard was made for goal {} revision {}, not this goal file ({goal_sha}); score the baseline again with this goal",
                base.goal.id, base.goal.sha256
            ),
        ));
    }
    let required: BTreeSet<&str> = goal.required_checks.iter().map(|c| c.id.as_str()).collect();
    for (id, status) in &inputs.checks {
        if !required.contains(id.as_str()) {
            refusals.push(Refusal::new(
                "unknown_check",
                format!("checks.{id}"),
                format!("the goal requires no check {id:?}"),
            ));
        }
        if status != "passed" && status != "failed" {
            refusals.push(Refusal::new(
                "invalid_check",
                format!("checks.{id}"),
                "a check is passed or failed",
            ));
        }
    }
    if let Some(label) = &inputs.label
        && (label.len() > 256 || label.chars().any(char::is_control))
    {
        refusals.push(Refusal::new(
            "invalid_label",
            "label",
            "at most 256 characters, without control characters",
        ));
    }
    let mut loaded = Vec::new();
    for (k, item) in goal.items.iter().enumerate() {
        let files = item_files(&root, k, item, &mut refusals);
        if let Some(base) = baseline.and_then(|b| b.items.iter().find(|i| i.id == item.id)) {
            for file in files.iter().flatten() {
                if let Some(before) = base
                    .files
                    .iter()
                    .find(|f| f.role == file.role && f.path == file.path)
                    && before.sha256 != file.sha256
                {
                    refusals.push(Refusal::new(
                        "input_changed",
                        format!("items[{k}].{}", file.role),
                        format!(
                            "{} is revision {} but the baseline measured {}; a change must not edit the corpus, references or plans",
                            file.path, file.sha256, before.sha256
                        ),
                    ));
                }
            }
        }
        loaded.push(files);
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    let loaded: Vec<Vec<Loaded>> = loaded
        .into_iter()
        .map(|files| files.into_iter().flatten().collect())
        .collect();

    let temporary;
    let work_root = match measurer.work_dir {
        Some(dir) => dir.to_path_buf(),
        None => {
            temporary = tempfile::Builder::new()
                .prefix("docsvg-goal-")
                .tempdir()
                .map_err(|problem| vec![Refusal::new("work_dir", "$", problem.to_string())])?;
            temporary.path().to_path_buf()
        }
    };

    let mut items = Vec::new();
    for (item, files) in goal.items.iter().zip(&loaded) {
        let measured = match item.kind.as_str() {
            "conversion" => {
                let out = work_root.join(&item.id);
                if out.exists() {
                    return Err(vec![Refusal::new(
                        "work_dir",
                        format!("items.{}", item.id),
                        format!("{} already exists in the work folder", item.id),
                    )]);
                }
                measure_conversion(item, files, &out, &root, measurer.converter)
            }
            "kernel_eval" => measure_kernel(item, files, &root, measurer.kernels),
            _ => measure_safety(),
        };
        items.push(judge_item(item, files, measured, baseline));
    }

    let mut checks = Vec::new();
    for check in &goal.required_checks {
        checks.push(CheckScore {
            id: check.id.clone(),
            status: inputs
                .checks
                .get(&check.id)
                .cloned()
                .unwrap_or_else(|| "not_reported".into()),
            reported_by: "caller".into(),
        });
    }

    let mut summary = Summary::default();
    for item in &items {
        match item.verdict.as_str() {
            "improved" => summary.improved += 1,
            "worse" => summary.worse += 1,
            "new" => summary.new += 1,
            _ => summary.unchanged += 1,
        }
    }
    let mut reasons = Vec::new();
    for item in items.iter().filter(|i| i.verdict == "worse") {
        let moved: Vec<String> = item
            .metrics
            .iter()
            .filter(|m| m.verdict == "worse")
            .map(|m| match &m.baseline {
                Some(before) => format!("{} {} -> {}", m.name, show(before), show(&m.current)),
                None => format!("{} {}", m.name, show(&m.current)),
            })
            .collect();
        reasons.push(format!(
            "{} {} got worse: {}",
            item.role,
            item.id,
            if moved.is_empty() {
                item.reasons.join("; ")
            } else {
                moved.join(", ")
            }
        ));
    }
    for check in checks.iter().filter(|c| c.status == "failed") {
        reasons.push(format!("required check {} failed", check.id));
    }
    let missing: Vec<&str> = checks
        .iter()
        .filter(|c| c.status == "not_reported")
        .map(|c| c.id.as_str())
        .collect();
    let status = if !reasons.is_empty() {
        "rejected"
    } else if baseline.is_none() {
        reasons.push("no baseline: every value is recorded as the first measurement".into());
        "baseline"
    } else if !missing.is_empty() {
        reasons.push(format!(
            "required checks not reported: {}",
            missing.join(", ")
        ));
        "incomplete"
    } else if summary.improved > 0 {
        let improved: Vec<&str> = items
            .iter()
            .filter(|i| i.verdict == "improved")
            .map(|i| i.id.as_str())
            .collect();
        reasons.push(format!(
            "improved with nothing worse: {}",
            improved.join(", ")
        ));
        "accepted"
    } else {
        reasons.push("nothing improved and nothing got worse".into());
        "no_change"
    };
    let targets: Vec<&ItemScore> = items
        .iter()
        .filter(|i| i.role == "target" && i.done.is_some())
        .collect();
    let done = !targets.is_empty() && targets.iter().all(|i| i.done == Some(true));
    let improvements = if status == "accepted" {
        summary.improved
    } else {
        0
    };
    let cost = Cost {
        tokens: inputs.tokens,
        improvements,
        tokens_per_improvement: inputs
            .tokens
            .filter(|_| improvements > 0)
            .map(|tokens| round6(tokens as f64 / improvements as f64)),
        reported_by: "caller".into(),
    };
    let mut card = Scorecard {
        format: SCORECARD_FORMAT.into(),
        version: VERSION.into(),
        goal: GoalRef {
            id: goal.id.clone(),
            sha256: goal_sha,
        },
        generator: Generator {
            name: "docsvg".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        label: inputs.label.clone(),
        baseline: baseline.map(|b| BaselineRef {
            digest: b.digest.clone(),
            label: b.label.clone(),
        }),
        status: status.into(),
        reasons,
        summary,
        done,
        items,
        checks,
        cost,
        not_verified: NOT_VERIFIED.iter().map(|s| s.to_string()).collect(),
        digest: String::new(),
    };
    card.digest = scorecard_digest(&card);
    Ok(card)
}

fn judge_item(
    item: &GoalItem,
    files: &[Loaded],
    measured: Measured,
    baseline: Option<&Scorecard>,
) -> ItemScore {
    let before = baseline.and_then(|b| b.items.iter().find(|i| i.id == item.id));
    let tolerance = item.similarity_tolerance.unwrap_or(0.0);
    let mut reasons = measured.reasons;
    let mut metrics = Vec::new();
    for (name, rule, current) in measured.metrics {
        let previous = before
            .and_then(|b| b.metrics.iter().find(|m| m.name == name))
            .map(|m| m.current.clone());
        let slack = if name.starts_with("page.") {
            tolerance
        } else {
            0.0
        };
        let verdict = judge(rule, &current, previous.as_ref(), slack);
        metrics.push(Metric {
            name,
            rule: rule.into(),
            current,
            baseline: previous,
            verdict: verdict.into(),
        });
    }
    let mut lost = false;
    if let Some(before) = before {
        for metric in before.metrics.iter().filter(|m| m.rule != "recorded") {
            if !metrics.iter().any(|m| m.name == metric.name) {
                lost = true;
                reasons.push(format!(
                    "{} was measured in the baseline and is not now",
                    metric.name
                ));
            }
        }
    }
    let verdict = if lost || metrics.iter().any(|m| m.verdict == "worse") {
        "worse"
    } else if before.is_none() {
        "new"
    } else if metrics.iter().any(|m| m.verdict == "improved") {
        "improved"
    } else {
        "unchanged"
    };
    ItemScore {
        id: item.id.clone(),
        kind: item.kind.clone(),
        role: item.role.clone(),
        verdict: verdict.into(),
        reasons,
        files: files
            .iter()
            .map(|file| FileRef {
                role: file.role.into(),
                path: file.path.clone(),
                sha256: file.sha256.clone(),
            })
            .collect(),
        metrics,
        done: measured.done,
    }
}

#[cfg(test)]
pub(super) fn judge_for_tests(
    rule: &str,
    current: &Value,
    baseline: Option<&Value>,
    tolerance: f64,
) -> &'static str {
    judge(rule, current, baseline, tolerance)
}
