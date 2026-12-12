use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::*;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fwtrace")
        .join(name)
}

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

struct Run {
    session: Vec<u8>,
    actions: Vec<u8>,
    trace: Vec<u8>,
    symbols: Option<Vec<u8>>,
    svg: Option<Vec<u8>>,
}

impl Run {
    fn of(name: &str) -> Self {
        Self {
            session: bytes(&format!("{name}/session.json")),
            actions: bytes(&format!("{name}/actions.jsonl")),
            trace: bytes(&format!("{name}/cpu0.jsonl")),
            symbols: Some(bytes("symbols.json")),
            svg: Some(bytes("plot.svg")),
        }
    }

    fn build(&self) -> Result<TraceIndex, Vec<Refusal>> {
        self.build_with(None)
    }

    fn build_with(&self, cancel: Option<&AtomicBool>) -> Result<TraceIndex, Vec<Refusal>> {
        build_index(&IndexSources {
            session: &self.session,
            actions: &self.actions,
            instructions: vec![TraceInput {
                stream: None,
                bytes: &self.trace,
            }],
            symbols: self.symbols.as_deref(),
            svg: self.svg.as_deref(),
            cancel,
        })
    }
}

fn edit_json(text: &[u8], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut value: serde_json::Value = serde_json::from_slice(text).unwrap();
    change(&mut value);
    serde_json::to_vec_pretty(&value).unwrap()
}

fn codes(refusals: &[Refusal]) -> Vec<&str> {
    refusals.iter().map(|r| r.code.as_str()).collect()
}

fn edit(text: &[u8], from: &str, to: &str) -> Vec<u8> {
    let text = String::from_utf8(text.to_vec()).unwrap();
    assert!(text.contains(from), "{from}");
    text.replace(from, to).into_bytes()
}

#[test]
fn normal_run_links_every_operation_exactly_both_ways() {
    let index = Run::of("normal").build().unwrap();
    assert_eq!(index.status, IndexStatus::Complete);
    assert_eq!(index.source_check, "checked");
    assert_eq!(index.operations.len(), 3);
    // Each operation's spans were marked by the firmware: exact, confirmed,
    // and their times agree with the action log.
    for link in &index.links {
        assert_eq!(link.method, LinkMethod::ExactId);
        assert_eq!(link.status, LinkStatus::Confirmed);
        assert_eq!(link.time_check, TimeCheck::Consistent);
    }
    // Element → operation → plot_line and step_axis.
    let result = query_element(&index, "stroke-b", &QueryOptions::default());
    assert_eq!(result.status, QueryStatus::Found);
    assert_eq!(result.operations[0].operation_id, "op-2");
    let functions: Vec<_> = result
        .spans
        .iter()
        .filter_map(|s| s.function.as_deref())
        .collect();
    assert_eq!(functions, ["plot_line", "step_axis", "plot_line"]);
    // Inlined code is named with the function it was inlined into.
    let plot = &result.spans[0];
    assert_eq!(plot.symbol, SymbolStatus::Inlined);
    assert_eq!(plot.inlined, ["clamp_step"]);
    assert!(plot.source.iter().any(|s| s.file == "src/motion.h"));
    // Code → spans → operations → elements.
    let back = query(
        &index,
        &Query::Code {
            pc: None,
            range: None,
            function: Some("step_axis".into()),
            line: None,
            build_id: Some("fw-xy-1.4.0+a1b2c3".into()),
        },
        &QueryOptions::default(),
    );
    assert_eq!(back.elements, ["stroke-a", "stroke-b", "stroke-c"]);
    let line = query(
        &index,
        &Query::Code {
            pc: None,
            range: None,
            function: None,
            line: Some(SourceLine {
                file: "motion.c".into(),
                line: 51,
            }),
            build_id: None,
        },
        &QueryOptions::default(),
    );
    assert_eq!(line.status, QueryStatus::Found);
    // main ran before any operation: not linked, and said why.
    assert!(
        index
            .unresolved
            .iter()
            .any(|u| u.subject == "cpu0:0:0" && u.reason == "no_operation_in_window")
    );
    // The drawing's border was never worked on: empty, with the reason.
    let border = query_element(&index, "border", &QueryOptions::default());
    assert_eq!(border.status, QueryStatus::Empty);
    assert_eq!(border.reasons[0].code, "no_operations");
    // Same inputs, same bytes.
    assert_eq!(
        index.to_json().unwrap(),
        Run::of("normal").build().unwrap().to_json().unwrap()
    );
    // The host wrote op-2's lines before op-1's: put back in sequence order.
    assert!(index.flags.iter().any(|f| f.code == "reordered"));
    assert_eq!(index.operations[0].operation_id, "op-1");
}

#[test]
fn a_stop_leads_to_the_interrupt_and_the_interrupt_back_to_the_stroke() {
    let index = Run::of("stop").build().unwrap();
    let stroke = query_element(&index, "stroke-b", &QueryOptions::default());
    assert_eq!(stroke.operations[0].status, OperationStatus::Stopped);
    assert_eq!(stroke.events[0].kind, "stop");
    assert_eq!(stroke.events[0].path_at, Some(0.6));
    let functions: Vec<_> = stroke
        .spans
        .iter()
        .filter_map(|s| s.function.as_deref())
        .collect();
    assert!(functions.contains(&"limit_switch_isr"));
    assert!(functions.contains(&"halt_axes"));
    let isr = query(
        &index,
        &Query::Code {
            pc: None,
            range: None,
            function: Some("limit_switch_isr".into()),
            line: None,
            build_id: None,
        },
        &QueryOptions::default(),
    );
    assert_eq!(isr.elements, ["stroke-b"]);
    assert_eq!(isr.links[0].status, LinkStatus::Confirmed);
    let by_pc = query_address(
        &index,
        "0x80000304".parse().unwrap(),
        None,
        &QueryOptions::default(),
    );
    assert_eq!(by_pc.elements, ["stroke-b"]);
    // stroke-c was never started: an empty answer and why, nothing near in
    // time put in its place.
    let never = query_element(&index, "stroke-c", &QueryOptions::default());
    assert_eq!(never.status, QueryStatus::Empty);
    assert!(never.spans.is_empty());
    assert_eq!(never.reasons[0].code, "no_operations");
    // Code no symbol covers keeps its address and no name.
    let unknown = query_address(
        &index,
        "0x80000504".parse().unwrap(),
        None,
        &QueryOptions::default(),
    );
    assert_eq!(unknown.spans[0].symbol, SymbolStatus::UnknownSymbol);
    assert!(unknown.spans[0].function.is_none());
    assert!(unknown.links.is_empty());
    assert!(
        unknown
            .reasons
            .iter()
            .any(|r| r.code == "no_operation_in_window")
    );
    // Time → what ran then.
    let at = query_time(&index, None, 3.07, 3.095, &QueryOptions::default());
    assert_eq!(at.elements, ["stroke-b"]);
    assert_eq!(at.spans.len(), 2);
}

#[test]
fn builds_symbols_and_addresses_are_kept_apart() {
    // A trace of another build with the same addresses is refused.
    let mut run = Run::of("normal");
    run.trace = bytes("normal/cpu0-other-build.jsonl");
    assert_eq!(codes(&run.build().unwrap_err()), ["build_id_mismatch"]);
    // An address asked for in another build is refused.
    let index = Run::of("normal").build().unwrap();
    let other = query_address(
        &index,
        "0x80000100".parse().unwrap(),
        Some("fw-xy-1.3.9+ffff00"),
        &QueryOptions::default(),
    );
    assert_eq!(other.status, QueryStatus::Refused);
    assert_eq!(other.refusals[0].code, "build_id_mismatch");
    // A symbol table of another build names nothing; addresses stay.
    let mut run = Run::of("normal");
    run.symbols = Some(bytes("symbols-other-build.json"));
    let index = run.build().unwrap();
    assert!(index.flags.iter().any(|f| f.code == "symbols_mismatch"));
    assert!(index.spans.iter().all(|s| s.function.is_none()
        && s.symbol == SymbolStatus::SymbolsMismatch
        && !s.pcs.is_empty()));
    let by_name = query(
        &index,
        &Query::Code {
            pc: None,
            range: None,
            function: Some("plot_line".into()),
            line: None,
            build_id: None,
        },
        &QueryOptions::default(),
    );
    assert_eq!(by_name.status, QueryStatus::Empty);
    assert!(
        by_name
            .reasons
            .iter()
            .any(|r| r.code == "symbols_unavailable")
    );
    // Symbols whose bytes differ from the digest the session names.
    let mut run = Run::of("normal");
    run.session = edit_json(&run.session, |v| {
        v["firmware"]["symbols_sha256"] = "0".repeat(64).into();
    });
    let index = run.build().unwrap();
    assert!(
        index
            .spans
            .iter()
            .all(|s| s.symbol == SymbolStatus::SymbolsMismatch)
    );
    // Stripped.
    let mut run = Run::of("normal");
    run.symbols = Some(bytes("symbols-stripped.json"));
    let index = run.build().unwrap();
    assert!(
        index
            .spans
            .iter()
            .all(|s| s.symbol == SymbolStatus::Stripped && s.function.is_none())
    );
    // No table at all.
    let mut run = Run::of("normal");
    run.symbols = None;
    let index = run.build().unwrap();
    assert!(index.flags.iter().any(|f| f.code == "no_symbols"));
}

#[test]
fn skewed_delayed_lost_and_reordered_logs_are_not_settled_by_guessing() {
    let index = Run::of("skew").build().unwrap();
    let links =
        |span: &str| -> Vec<&Link> { index.links.iter().filter(|l| l.span_id == span).collect() };
    // Device time 101.2..101.8 is sim 1.205..1.805 after offset and drift:
    // inside op-1 only.
    let first = links("cpu0:0:0");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].operation_id, "op-1");
    assert_eq!(first[0].method, LinkMethod::TimeWindow);
    assert_eq!(first[0].status, LinkStatus::Probable);
    assert!((first[0].confidence - 0.8).abs() < 1e-12);
    // Between op-1 and op-2 both windows fit: ambiguous, none chosen.
    let between = links("cpu0:0:7");
    assert_eq!(between.len(), 2);
    assert!(between.iter().all(|l| l.status == LinkStatus::Ambiguous));
    assert!(between.iter().all(|l| l.confidence == 0.0));
    // Where the action log lost records, the lost records are a candidate.
    let lost = links("cpu0:0:11");
    assert!(lost.iter().all(|l| l.status == LinkStatus::Ambiguous));
    assert!(
        lost[0]
            .provenance
            .alternatives
            .contains(&"action_log_gap".into())
    );
    // Inside an interval of lost synchronisation: not compared.
    assert!(links("cpu0:0:13").is_empty());
    assert!(
        index
            .unresolved
            .iter()
            .any(|u| u.subject == "cpu0:0:13" && u.reason == "clock_unsynced")
    );
    // Untimed instructions between two timed ones: bounded, not invented.
    let anchored = index.span("cpu0:0:17").unwrap();
    assert_eq!(anchored.time.basis, TimeBasis::Anchored);
    let inferred = links("cpu0:0:17");
    assert_eq!(inferred[0].method, LinkMethod::Inferred);
    assert_eq!(inferred[0].operation_id, "op-3");
    // The repeated line was dropped, the out-of-order one put back, the
    // lost records noted, and the host's order recorded but not used.
    let stream = &index.streams[1];
    assert_eq!(stream.duplicates, 1);
    assert_eq!(stream.reordered, 2);
    assert_eq!(stream.status, ReadStatus::Partial);
    assert!(index.flags.iter().any(|f| f.code == "host_order_differs"));
    assert!(index.flags.iter().any(|f| f.code == "sync_lost"));
    assert!(index.span("cpu0:0:7").unwrap().partial);
    assert_eq!(index.status, IndexStatus::Partial);
    // Queries say the streams were partial.
    let result = query_element(&index, "stroke-a", &QueryOptions::default());
    assert!(result.partial_streams.contains(&"cpu0".to_string()));
}

#[test]
fn an_unsynced_clock_gives_no_time_links_and_says_why() {
    let mut run = Run::of("skew");
    run.session = bytes("skew/session-unsynced.json");
    let index = run.build().unwrap();
    assert!(index.links.is_empty());
    assert!(
        index
            .flags
            .iter()
            .any(|f| f.code == "clock_unsynced" && f.subject.as_deref() == Some("mcu"))
    );
    let result = query_element(&index, "stroke-a", &QueryOptions::default());
    assert_eq!(result.status, QueryStatus::Empty);
    assert!(result.spans.is_empty());
    assert_eq!(result.reasons[0].code, "no_trace");
    // A time query on the unsynced clock is refused rather than mapped.
    let refused = query_time(&index, Some("mcu"), 101.0, 102.0, &QueryOptions::default());
    assert_eq!(refused.status, QueryStatus::Refused);
    assert_eq!(refused.refusals[0].code, "clock_unsynced");
}

#[test]
fn logs_of_another_revision_run_or_calibration_are_kept_apart() {
    let run = Run::of("normal");
    let cases = [
        (
            edit(&run.actions, "\"sha256\":\"0368", "\"sha256\":\"1368"),
            "revision_mismatch",
        ),
        (
            edit(
                &run.actions,
                "rend-af91299e29c6b6cd",
                "rend-0000000000000000",
            ),
            "revision_mismatch",
        ),
        (
            edit(&run.actions, "\"version\":\"2\"", "\"version\":\"3\""),
            "calibration_mismatch",
        ),
        (
            edit(
                &run.actions,
                "\"frame_id\":\"plotter\"",
                "\"frame_id\":\"table\"",
            ),
            "frame_mismatch",
        ),
        (
            edit(
                &run.actions,
                "\"run_id\":\"plot-normal\"",
                "\"run_id\":\"plot-other\"",
            ),
            "run_mismatch",
        ),
    ];
    for (actions, code) in cases {
        let mut changed = Run::of("normal");
        changed.actions = actions;
        assert_eq!(codes(&changed.build().unwrap_err()), [code]);
    }
    // A drawing of another revision is refused, for building and reading.
    let mut moved = Run::of("normal");
    moved.svg = Some(edit(&bytes("plot.svg"), "M20 60", "M22 60"));
    assert_eq!(codes(&moved.build().unwrap_err()), ["stale_document"]);
    let index = Run::of("normal").build().unwrap();
    assert_eq!(
        codes(&check_index(&index, moved.svg.as_deref(), None)),
        ["stale_document"]
    );
    assert!(
        overlay(
            &index,
            moved.svg.as_deref().unwrap(),
            &OverlayOptions::default()
        )
        .is_err()
    );
    // Without the drawing the index is built but says it was not checked.
    let mut unchecked = Run::of("normal");
    unchecked.svg = None;
    assert_eq!(unchecked.build().unwrap().source_check, "not_checked");
}

#[test]
fn limits_corruption_and_cancellation_keep_what_is_valid() {
    // Paging.
    let index = Run::of("normal").build().unwrap();
    let first = query_element(
        &index,
        "stroke-a",
        &QueryOptions {
            limit: Some(2),
            cursor: 0,
        },
    );
    assert_eq!((first.total, first.returned, first.omitted), (3, 2, 1));
    assert_eq!(first.next_cursor, Some(2));
    let rest = query_element(
        &index,
        "stroke-a",
        &QueryOptions {
            limit: Some(2),
            cursor: 2,
        },
    );
    assert_eq!((rest.returned, rest.next_cursor), (1, None));
    assert!(!index.chunks.is_empty());
    assert_eq!(
        index.chunks.iter().map(|c| c.span_count).sum::<usize>(),
        index.spans.len()
    );

    // A record limit stops reading and says from where.
    let mut limited = Run::of("normal");
    limited.session = edit_json(&limited.session, |v| {
        v["limits"] = serde_json::json!({"max_records": 20});
    });
    let index = limited.build().unwrap();
    assert_eq!(index.status, IndexStatus::Partial);
    let omitted = index.streams[1].omitted.as_ref().unwrap();
    assert_eq!(omitted.reason, "max_records");
    assert_eq!(index.streams[1].records, 20);

    // A span limit omits later spans.
    let mut spans = Run::of("normal");
    spans.session = edit_json(&spans.session, |v| {
        v["limits"] = serde_json::json!({"max_spans": 4});
    });
    let index = spans.build().unwrap();
    assert_eq!(index.spans.len(), 4);
    assert!(index.flags.iter().any(|f| f.code == "spans_omitted"));

    // A corrupt line in the middle and a line cut off at the end.
    let mut corrupt = Run::of("normal");
    let text = String::from_utf8(corrupt.trace.clone()).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    lines[12] = "{\"record\":\"insn\",\"epoch\":0,\"seq";
    let mut broken = lines.join("\n");
    broken.truncate(broken.len() - 10);
    corrupt.trace = broken.into_bytes();
    let index = corrupt.build().unwrap();
    let stream = &index.streams[1];
    assert_eq!(stream.corrupt[0].line, 13);
    assert_eq!(stream.omitted.as_ref().unwrap().reason, "truncated");
    assert_eq!(stream.sequence_gaps.len(), 1);
    assert!(index.spans.iter().any(|s| s.partial));
    assert_eq!(index.status, IndexStatus::Partial);

    // Cancelled while correlating: what was read is kept, and marked.
    let run = Run::of("normal");
    let session = parse_session(std::str::from_utf8(&run.session).unwrap()).unwrap();
    let actions = read_actions(&mut run.actions.as_slice(), &session.limits, None).unwrap();
    let trace = JsonlAdapter
        .read(
            &mut run.trace.as_slice(),
            ReadContext {
                session: &session,
                stream: None,
                cancel: None,
            },
        )
        .unwrap();
    let cancel = AtomicBool::new(true);
    let index = correlate(&Inputs {
        session: &session,
        session_bytes: None,
        actions: &actions,
        instructions: std::slice::from_ref(&trace),
        symbols: None,
        svg: None,
        cancel: Some(&cancel),
    })
    .unwrap();
    assert_eq!(index.status, IndexStatus::Cancelled);
    assert_eq!(index.operations.len(), 3);
    assert!(index.flags.iter().any(|f| f.code == "cancelled"));
    // Cancelled before the header: nothing valid to keep.
    let refused = Run::of("normal").build_with(Some(&cancel)).unwrap_err();
    assert_eq!(codes(&refused), ["cancelled"]);
}

#[test]
fn renode_text_needs_a_declared_build_and_stays_unlinked_without_time() {
    let session = edit_json(&bytes("normal/session.json"), |v| {
        v["streams"][1]["format"] = "renode-text".into();
        v["streams"][1]["build_id"] = "fw-xy-1.4.0+a1b2c3".into();
    });
    let renode = bytes("renode/cpu0.txt");
    let actions = bytes("normal/actions.jsonl");
    let symbols = bytes("symbols.json");
    let sources = |session: &[u8]| -> Result<TraceIndex, Vec<Refusal>> {
        build_index(&IndexSources {
            session,
            actions: &actions,
            instructions: vec![TraceInput {
                stream: Some("cpu0"),
                bytes: &renode,
            }],
            symbols: Some(&symbols),
            svg: None,
            cancel: None,
        })
    };
    let index = sources(&session).unwrap();
    for code in ["declared_build_id", "unverified_adapter"] {
        assert!(index.flags.iter().any(|f| f.code == code), "{code}");
    }
    assert!(!index.streams[1].verified);
    assert_eq!(index.spans[0].function.as_deref(), Some("main"));
    assert!(index.links.is_empty());
    assert!(index.unresolved.iter().any(|u| u.reason == "no_time"));
    // Without a declared build id the trace cannot be joined.
    let undeclared = edit_json(&session, |v| {
        v["streams"][1].as_object_mut().unwrap().remove("build_id");
    });
    assert_eq!(
        codes(&sources(&undeclared).unwrap_err()),
        ["build_id_required"]
    );
    // Written back as docsvg's JSON Lines, it reads the same.
    let parsed = parse_session(std::str::from_utf8(&session).unwrap()).unwrap();
    let imported = RenodeTextAdapter
        .read(
            &mut renode.as_slice(),
            ReadContext {
                session: &parsed,
                stream: Some("cpu0"),
                cancel: None,
            },
        )
        .unwrap();
    let again = JsonlAdapter
        .read(
            &mut to_jsonl(&imported).as_bytes(),
            ReadContext {
                session: &parsed,
                stream: Some("cpu0"),
                cancel: None,
            },
        )
        .unwrap();
    assert_eq!(again.records, imported.records);
}

#[test]
fn sessions_refuse_host_clocks_for_order_and_bad_clock_chains() {
    let host = edit_json(&bytes("normal/session.json"), |v| {
        v["streams"][1]["clock"] = "host".into();
    });
    let session = parse_session(std::str::from_utf8(&host).unwrap()).unwrap();
    assert_eq!(codes(&validate_session(&session)), ["host_clock_order"]);
    let two_roots = edit_json(&bytes("normal/session.json"), |v| {
        v["clocks"][1].as_object_mut().unwrap().remove("sync");
    });
    let session = parse_session(std::str::from_utf8(&two_roots).unwrap()).unwrap();
    assert_eq!(codes(&validate_session(&session)), ["invalid_session"]);
    let unknown = edit_json(&bytes("normal/session.json"), |v| {
        v["clocks"][1]["sync"]["to"] = "nowhere".into();
    });
    let session = parse_session(std::str::from_utf8(&unknown).unwrap()).unwrap();
    assert!(codes(&validate_session(&session)).contains(&"invalid_session"));
    assert!(
        adapter_catalog()
            .iter()
            .any(|a| a.name == "etm" && !a.implemented)
    );
}

#[test]
fn the_overlay_highlights_elements_by_firmware_activity() {
    let index = Run::of("stop").build().unwrap();
    let svg = bytes("plot.svg");
    let drawn = overlay(&index, &svg, &OverlayOptions::default()).unwrap();
    assert!(drawn.contains("data-element-id=\"stroke-b\" data-link-status=\"confirmed\""));
    assert!(drawn.contains("data-operation-id=\"op-2\""));
    assert!(drawn.contains("data-event=\"stop\""));
    assert!(!drawn.contains("data-element-id=\"border\""));
    assert_eq!(
        drawn,
        overlay(&index, &svg, &OverlayOptions::default()).unwrap()
    );
    // Only what the interrupt ran for.
    let isr = overlay(
        &index,
        &svg,
        &OverlayOptions {
            highlight: Some(Query::Code {
                pc: None,
                range: None,
                function: Some("limit_switch_isr".into()),
                line: None,
                build_id: None,
            }),
        },
    )
    .unwrap();
    assert!(isr.contains("data-element-id=\"stroke-b\""));
    assert!(!isr.contains("data-element-id=\"stroke-a\""));
    // Elements tied by time only are drawn as probable or ambiguous.
    let skew = Run::of("skew").build().unwrap();
    let drawn = overlay(&skew, &svg, &OverlayOptions::default()).unwrap();
    assert!(drawn.contains("data-link-status=\"probable\""));
}
