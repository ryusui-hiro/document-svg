use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::kernel_eval::{
    FlattenAdaptive, Kernel, KernelDescriptor, KernelInput, KernelRun, builtin_kernels,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/goal")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A copy of the fixture goal whose kernel item compares the kernels of the
/// build at hand with a report recorded before any change, as a run that
/// improves a kernel does.
struct Workspace {
    folder: tempfile::TempDir,
    goal: String,
}

impl Workspace {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        copy_tree(&fixtures(), folder.path());
        let plan = std::fs::read_to_string(folder.path().join("kernel/plan.json")).unwrap();
        let report = crate::kernel_eval::evaluate(&plan, &folder.path().join("kernel")).unwrap();
        std::fs::write(
            folder.path().join("kernel/base-report.json"),
            crate::kernel_eval::to_json(&report),
        )
        .unwrap();
        let mut goal: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(folder.path().join("goal.json")).unwrap(),
        )
        .unwrap();
        goal["items"][2]["base_report"] = "kernel/base-report.json".into();
        Self {
            folder,
            goal: to_json(&goal),
        }
    }

    fn root(&self) -> &Path {
        self.folder.path()
    }
}

const LAMBDA: &str = "<path d=\"M174 72l13-42h8l13 42h-8l-9-28-9 28Z\" fill=\"#FFFFFF\"/>";
const S3: &str = "<path d=\"M292 34h36l-5 34h-26Z\" fill=\"#FFFFFF\"/>";

/// The default converter with a fake change applied to what it writes: the
/// library shapes drawn as the reference shows them, or the CSV page
/// changed, or the CSV refused.
#[derive(Default)]
struct Changed {
    draw_lambda: bool,
    draw_s3: bool,
    touch_csv: bool,
    fail_csv: bool,
}

impl Converter for Changed {
    fn convert(&self, input: &Path, output: &Path) -> crate::Result<crate::ConversionReport> {
        let csv = input.extension().is_some_and(|e| e == "csv");
        if csv && self.fail_csv {
            return Err(crate::Error::InvalidInput(format!(
                "{} could not be read",
                input.display()
            )));
        }
        let mut report = DefaultConverter.convert(input, output)?;
        let page = output.join("page-0001.svg");
        let mut svg = std::fs::read_to_string(&page).unwrap();
        let mut drop = Vec::new();
        if !csv {
            for (on, shape, glyph) in [
                (self.draw_lambda, "mxgraph.aws4.lambda", LAMBDA),
                (self.draw_s3, "mxgraph.aws4.s3", S3),
            ] {
                if on {
                    let marker = format!("data-semantic-role=\"{shape}\"/>");
                    svg = svg.replacen(&marker, &format!("{marker}\n    {glyph}"), 1);
                    drop.push(shape);
                }
            }
        } else if self.touch_csv {
            svg = svg.replace("</svg>", "<!-- changed -->\n</svg>");
        }
        std::fs::write(&page, svg).unwrap();
        let keep = |w: &String| !drop.iter().any(|shape| w.contains(shape));
        report.warnings.retain(keep);
        for page in &mut report.pages {
            page.warnings.retain(keep);
            page.warning_count = page.warnings.len();
        }
        Ok(report)
    }
}

/// flatten.adaptive@1 rebuilt to flatten four times as coarsely as asked:
/// fewer points and instructions, larger deviation.
struct Coarser;

impl Kernel for Coarser {
    fn descriptor(&self) -> KernelDescriptor {
        let mut descriptor = FlattenAdaptive.descriptor();
        descriptor.build_id = "candidate-build".into();
        descriptor
    }

    fn run(
        &self,
        input: &KernelInput,
        parameters: &BTreeMap<String, f64>,
    ) -> Result<KernelRun, String> {
        let mut coarse = parameters.clone();
        if let Some(tolerance) = coarse.get_mut("tolerance") {
            *tolerance *= 4.0;
        }
        FlattenAdaptive.run(input, &coarse)
    }
}

fn kernels(coarser: bool) -> Vec<Box<dyn Kernel>> {
    let mut kernels = builtin_kernels();
    if coarser {
        kernels.retain(|k| k.descriptor().id != "flatten.adaptive");
        kernels.push(Box::new(Coarser));
    }
    kernels
}

fn run(
    workspace: &Workspace,
    change: &Changed,
    coarser: bool,
    baseline: Option<&Scorecard>,
    label: &str,
    tokens: Option<u64>,
) -> Scorecard {
    let kernels = kernels(coarser);
    let inputs = CallerInputs {
        label: Some(label.into()),
        checks: [("unit-tests".to_string(), "passed".to_string())].into(),
        tokens,
    };
    let card = score_with(
        &workspace.goal,
        workspace.root(),
        baseline,
        &inputs,
        &Measurer {
            converter: change,
            kernels: &kernels,
            work_dir: None,
        },
    )
    .unwrap();
    // Every scorecard reads back as written.
    assert_eq!(parse_scorecard(&to_json(&card)).unwrap(), card);
    card
}

fn item<'c>(card: &'c Scorecard, id: &str) -> &'c ItemScore {
    card.items.iter().find(|i| i.id == id).unwrap()
}

fn metric<'c>(card: &'c Scorecard, id: &str, name: &str) -> &'c Metric {
    item(card, id)
        .metrics
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("{id} has no {name}"))
}

#[test]
fn the_same_goal_and_build_give_the_same_bytes() {
    let workspace = Workspace::new();
    let first = run(&workspace, &Changed::default(), false, None, "base", None);
    let again = run(&workspace, &Changed::default(), false, None, "base", None);
    assert_eq!(to_json(&first), to_json(&again));
    let text = to_json(&first);
    let root = workspace.root().display().to_string();
    assert!(!text.contains(&root), "{text}");
    assert!(!text.contains(&std::env::temp_dir().display().to_string()));
    // And against a baseline.
    let next = run(
        &workspace,
        &Changed::default(),
        false,
        Some(&first),
        "same",
        Some(10),
    );
    let next_again = run(
        &workspace,
        &Changed::default(),
        false,
        Some(&first),
        "same",
        Some(10),
    );
    assert_eq!(to_json(&next), to_json(&next_again));
    assert_eq!(next.status, "no_change");
    assert_eq!(next.cost.improvements, 0);
    assert_eq!(next.cost.tokens_per_improvement, None);
}

#[test]
fn a_fake_sequence_of_changes_gives_the_expected_scorecards_and_history() {
    let workspace = Workspace::new();
    let base = run(&workspace, &Changed::default(), false, None, "base", None);
    assert_eq!(base.status, "baseline");
    assert_eq!(
        metric(&base, "flow-drawio", "warnings.library_shape").current,
        2
    );
    assert_eq!(
        metric(&base, "flatten", "kernel_eval.status").current,
        "no_change"
    );
    assert!(!base.done);

    // 1: one library shape is drawn. The target improves, nothing else moves.
    let lambda = Changed {
        draw_lambda: true,
        ..Changed::default()
    };
    let first = run(
        &workspace,
        &lambda,
        false,
        Some(&base),
        "draw lambda",
        Some(1200),
    );
    assert_eq!(first.status, "accepted", "{:?}", first.reasons);
    assert_eq!(item(&first, "flow-drawio").verdict, "improved");
    assert_eq!(
        metric(&first, "flow-drawio", "warnings.total").verdict,
        "improved"
    );
    assert_eq!(
        metric(&first, "flow-drawio", "page.1.structure").verdict,
        "improved"
    );
    assert_eq!(
        metric(&first, "flow-drawio", "output.sha256").verdict,
        "changed"
    );
    for guard in ["parts-csv", "flatten", "limits"] {
        assert_eq!(item(&first, guard).verdict, "unchanged", "{guard}");
    }
    assert_eq!(first.cost.improvements, 1);
    assert_eq!(first.cost.tokens_per_improvement, Some(1200.0));

    // 2: the other shape too, but the CSV output changes: one format better,
    // another worse, so rejected.
    let both_and_csv = Changed {
        draw_lambda: true,
        draw_s3: true,
        touch_csv: true,
        ..Changed::default()
    };
    let second = run(
        &workspace,
        &both_and_csv,
        false,
        Some(&first),
        "both, csv touched",
        Some(900),
    );
    assert_eq!(second.status, "rejected");
    assert_eq!(item(&second, "flow-drawio").verdict, "improved");
    assert_eq!(item(&second, "parts-csv").verdict, "worse");
    assert_eq!(
        metric(&second, "parts-csv", "output.sha256").verdict,
        "worse"
    );
    assert!(
        second
            .reasons
            .iter()
            .any(|r| r.contains("guard parts-csv got worse"))
    );
    assert_eq!(second.cost.improvements, 0);

    // 3: a flattening kernel that is cheaper only by being coarser is
    // rejected by kernel-eval's own rule.
    let third = run(
        &workspace,
        &lambda,
        true,
        Some(&first),
        "coarser flattening",
        Some(700),
    );
    assert_eq!(third.status, "rejected");
    assert_eq!(
        metric(&third, "flatten", "kernel_eval.status").current,
        "rejected"
    );
    assert_eq!(
        metric(&third, "flatten", "kernel_eval.status").verdict,
        "worse"
    );
    assert!(
        item(&third, "flatten")
            .metrics
            .iter()
            .any(|m| m.name == "kernel_eval.pairs.faster_but_lower_quality"),
        "{:?}",
        item(&third, "flatten").metrics
    );

    // 4: the CSV refuses to convert: worse.
    let broken = Changed {
        draw_lambda: true,
        fail_csv: true,
        ..Changed::default()
    };
    let fourth = run(
        &workspace,
        &broken,
        false,
        Some(&first),
        "csv broken",
        Some(300),
    );
    assert_eq!(fourth.status, "rejected");
    assert_eq!(
        metric(&fourth, "parts-csv", "conversion.status").verdict,
        "worse"
    );
    assert!(
        item(&fourth, "parts-csv")
            .reasons
            .iter()
            .any(|r| r.contains("corpus/parts.csv could not be read")),
        "{:?}",
        item(&fourth, "parts-csv").reasons
    );

    // 5: both shapes drawn as the reference shows them, nothing else moves:
    // accepted, and the target is done.
    let both = Changed {
        draw_lambda: true,
        draw_s3: true,
        ..Changed::default()
    };
    let fifth = run(&workspace, &both, false, Some(&first), "draw s3", Some(800));
    assert_eq!(fifth.status, "accepted", "{:?}", fifth.reasons);
    assert_eq!(metric(&fifth, "flow-drawio", "warnings.total").current, 0);
    assert_eq!(
        metric(&fifth, "flow-drawio", "page.1.structure").current,
        1.0
    );
    assert!(fifth.done);

    let cards = [base, first, second, third, fourth, fifth];
    let trend = history(&workspace.goal, &cards).unwrap();
    let statuses: Vec<&str> = trend.steps.iter().map(|s| s.status.as_str()).collect();
    assert_eq!(
        statuses,
        [
            "baseline", "accepted", "rejected", "rejected", "rejected", "accepted"
        ]
    );
    assert!(trend.steps.iter().all(|s| s.chained), "{:?}", trend.steps);
    let flow = trend.trends.iter().find(|t| t.id == "flow-drawio").unwrap();
    assert_eq!(
        flow.verdicts,
        [
            "new",
            "improved",
            "improved",
            "unchanged",
            "unchanged",
            "improved"
        ]
    );
    let csv = trend.trends.iter().find(|t| t.id == "parts-csv").unwrap();
    assert_eq!(
        csv.verdicts,
        [
            "new",
            "unchanged",
            "worse",
            "unchanged",
            "worse",
            "unchanged"
        ]
    );
    assert_eq!(trend.totals.changes, 5);
    assert_eq!(trend.totals.accepted, 2);
    assert_eq!(trend.totals.rejected, 3);
    assert_eq!(trend.totals.improvements, 2);
    assert_eq!(trend.totals.tokens, Some(3900));
    assert_eq!(trend.totals.steps_without_tokens, 1);
    assert_eq!(trend.totals.tokens_per_improvement, Some(1950.0));
    assert!(trend.stop.stop);
    assert!(trend.stop.reasons[0].contains("every target is done"));

    // Before the last step: three rejections in a row stop the run
    // (max_consecutive_rejections 3).
    let partial = history(&workspace.goal, &cards[..5]).unwrap();
    assert!(partial.stop.stop);
    assert_eq!(partial.stop.reasons.len(), 1);
    assert!(partial.stop.reasons[0].contains("3 rejected changes in a row"));
    let shorter = history(&workspace.goal, &cards[..4]).unwrap();
    assert!(!shorter.stop.stop, "{:?}", shorter.stop);

    // A history out of order says so.
    let shuffled = [cards[0].clone(), cards[2].clone(), cards[1].clone()];
    let shuffled = history(&workspace.goal, &shuffled).unwrap();
    assert!(!shuffled.steps[1].chained);
    // A scorecard of another goal is refused.
    let mut other = workspace.goal.clone();
    other.push(' ');
    assert_eq!(
        history(&other, &cards).unwrap_err()[0].code,
        "goal_mismatch"
    );

    let markdown = table(&cards[2]);
    assert!(markdown.contains("**rejected**"));
    assert!(markdown.contains("| parts-csv | guard | output.sha256 |"));
    assert!(markdown.contains("Tokens (as reported by the caller): 900"));
}

#[test]
fn required_checks_are_taken_as_reported() {
    let workspace = Workspace::new();
    let kernels = kernels(false);
    let measurer = Measurer {
        converter: &DefaultConverter,
        kernels: &kernels,
        work_dir: None,
    };
    let base = score_with(
        &workspace.goal,
        workspace.root(),
        None,
        &CallerInputs::default(),
        &measurer,
    )
    .unwrap();
    let mut inputs = CallerInputs::default();
    let unreported = score_with(
        &workspace.goal,
        workspace.root(),
        Some(&base),
        &inputs,
        &measurer,
    )
    .unwrap();
    assert_eq!(unreported.status, "incomplete");
    assert_eq!(unreported.checks[0].status, "not_reported");
    inputs.checks.insert("unit-tests".into(), "failed".into());
    let failed = score_with(
        &workspace.goal,
        workspace.root(),
        Some(&base),
        &inputs,
        &measurer,
    )
    .unwrap();
    assert_eq!(failed.status, "rejected");
    assert!(
        failed
            .reasons
            .iter()
            .any(|r| r.contains("unit-tests failed"))
    );
    inputs.checks.insert("lint".into(), "passed".into());
    let refused = score_with(
        &workspace.goal,
        workspace.root(),
        Some(&base),
        &inputs,
        &measurer,
    )
    .unwrap_err();
    assert_eq!(refused[0].code, "unknown_check");
    inputs.checks.remove("lint");
    inputs.checks.insert("unit-tests".into(), "green".into());
    let refused = score_with(
        &workspace.goal,
        workspace.root(),
        Some(&base),
        &inputs,
        &measurer,
    )
    .unwrap_err();
    assert_eq!(refused[0].code, "invalid_check");
}

fn codes(result: Result<Scorecard, Vec<crate::kernel_eval::Refusal>>) -> Vec<String> {
    result.unwrap_err().into_iter().map(|r| r.code).collect()
}

#[test]
fn goals_that_leave_their_folder_or_change_their_corpus_are_refused() {
    let workspace = Workspace::new();
    let edit = |change: &dyn Fn(&mut serde_json::Value)| -> String {
        let mut goal: serde_json::Value = serde_json::from_str(&workspace.goal).unwrap();
        change(&mut goal);
        to_json(&goal)
    };
    let refused = |text: &str| -> Vec<String> {
        codes(score(
            text,
            workspace.root(),
            None,
            &CallerInputs::default(),
            None,
        ))
    };
    for bad in [
        "../goal.json",
        "/etc/hosts",
        "corpus/./flow.drawio",
        "C:/x",
        "corpus\\flow.drawio",
        "",
    ] {
        let text = edit(&|goal| goal["items"][0]["input"] = bad.into());
        assert_eq!(refused(&text), ["invalid_goal"], "{bad}");
    }
    let text = edit(&|goal| goal["items"][1]["id"] = "flow-drawio".into());
    assert_eq!(refused(&text), ["invalid_goal"]);
    let text = edit(&|goal| goal["items"][3]["role"] = "target".into());
    assert_eq!(refused(&text), ["invalid_goal"]);
    let text = edit(&|goal| goal["items"][0]["kind"] = "shell".into());
    assert_eq!(refused(&text), ["invalid_goal"]);
    let text = edit(&|goal| goal["items"][0]["command"] = "cargo test".into());
    assert_eq!(refused(&text), ["invalid_goal"]);
    let text = edit(&|goal| goal["items"][1]["sha256"] = "0".repeat(64).into());
    assert_eq!(refused(&text), ["revision_mismatch"]);
    let text = edit(&|goal| goal["items"][1]["input"] = "corpus/missing.csv".into());
    assert_eq!(refused(&text), ["unreadable_file"]);
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.csv"), "a,b\n1,2\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.csv"),
            workspace.root().join("corpus/link.csv"),
        )
        .unwrap();
        let text = edit(&|goal| goal["items"][1]["input"] = "corpus/link.csv".into());
        assert_eq!(refused(&text), ["unreadable_file"]);
    }

    let base = score(
        &workspace.goal,
        workspace.root(),
        None,
        &CallerInputs::default(),
        None,
    )
    .unwrap();
    // A baseline of another goal revision is refused.
    let mut other = workspace.goal.clone();
    other.push('\n');
    assert_eq!(
        codes(score(
            &other,
            workspace.root(),
            Some(&base),
            &CallerInputs::default(),
            None
        )),
        ["goal_mismatch"]
    );
    // So is a change that edits the corpus instead of the converter.
    std::fs::write(workspace.root().join("corpus/parts.csv"), "part,count\n").unwrap();
    assert_eq!(
        codes(score(
            &workspace.goal,
            workspace.root(),
            Some(&base),
            &CallerInputs::default(),
            None
        )),
        ["input_changed"]
    );
    // A scorecard changed after it was written is refused.
    let tampered =
        to_json(&base).replacen("\"status\": \"baseline\"", "\"status\": \"accepted\"", 1);
    assert_eq!(
        parse_scorecard(&tampered).unwrap_err().code,
        "invalid_scorecard"
    );
}

#[test]
fn limits_may_not_be_raised_and_missing_values_are_the_worst() {
    use super::score::judge_for_tests as judge;
    let n = |v: u64| serde_json::Value::from(v);
    let null = serde_json::Value::Null;
    assert_eq!(
        judge("must_not_increase", &n(10), Some(&n(5)), 0.0),
        "worse"
    );
    assert_eq!(
        judge("must_not_increase", &n(5), Some(&n(10)), 0.0),
        "changed"
    );
    assert_eq!(
        judge("must_not_increase", &null, Some(&n(10)), 0.0),
        "worse"
    );
    assert_eq!(
        judge("must_not_increase", &null, Some(&null), 0.0),
        "unchanged"
    );
    assert_eq!(
        judge("higher_is_better", &null, Some(&0.5.into()), 0.0),
        "worse"
    );
    assert_eq!(
        judge("higher_is_better", &0.5.into(), Some(&null), 0.0),
        "improved"
    );
    assert_eq!(
        judge("higher_is_better", &0.501.into(), Some(&0.5.into()), 0.002),
        "unchanged"
    );
    assert_eq!(judge("lower_is_better", &n(3), Some(&n(2)), 0.0), "worse");
    assert_eq!(
        judge("kernel_eval_status", &"rejected".into(), None, 0.0),
        "worse"
    );
    assert_eq!(
        judge(
            "kernel_eval_status",
            &"refused".into(),
            Some(&"accepted".into()),
            0.0
        ),
        "worse"
    );
    assert_eq!(
        judge(
            "kernel_eval_status",
            &"no_change".into(),
            Some(&"accepted".into()),
            0.0
        ),
        "worse"
    );
    assert_eq!(
        judge(
            "kernel_eval_status",
            &"accepted".into(),
            Some(&"no_change".into()),
            0.0
        ),
        "improved"
    );
    assert_eq!(
        judge(
            "conversion_status",
            &"ok".into(),
            Some(&"failed".into()),
            0.0
        ),
        "improved"
    );
    assert_eq!(judge("recorded", &n(1), Some(&n(2)), 0.0), "changed");
}

#[test]
fn the_fixture_goal_parses_and_the_kept_work_folder_holds_the_pages() {
    let text = std::fs::read_to_string(fixtures().join("goal.json")).unwrap();
    let goal = parse_goal(&text).unwrap();
    assert_eq!(goal.items.len(), 4);
    let work = tempfile::tempdir().unwrap();
    let card = score(
        &text,
        &fixtures(),
        None,
        &CallerInputs::default(),
        Some(work.path()),
    )
    .unwrap();
    assert!(work.path().join("flow-drawio/conversion.json").is_file());
    assert!(work.path().join("parts-csv/page-0001.svg").is_file());
    // Kept or temporary, the scorecard is the same.
    let temporary = score(&text, &fixtures(), None, &CallerInputs::default(), None).unwrap();
    assert_eq!(to_json(&card), to_json(&temporary));
    // A work folder already used is refused rather than overwritten.
    assert_eq!(
        codes(score(
            &text,
            &fixtures(),
            None,
            &CallerInputs::default(),
            Some(work.path())
        )),
        ["work_dir"]
    );
}
