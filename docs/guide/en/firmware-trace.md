# Drawing elements and firmware traces

`docsvg trace` builds an index that links the elements of an SVG drawing, the action log of a machine that worked on them, and the firmware instruction traces of the same run, so that a stop on a stroke leads to the operation, the functions and the addresses that ran then, and a function or address leads back to the strokes it ran for.

The index keeps apart what was observed and what was only correlated. A link made because the firmware marked its instructions with the operation's id is confirmed; a link made because the instructions ran inside one operation's time window is probable; a span that fits several operations is ambiguous and none is chosen. Every link carries its evidence. The index says which things happened around the same time on the same run; it does not say what caused a fault.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- The drawing, with an `id` on each element the machine works on, and its document and display revisions (`docsvg simtest bind` records them; see [Simulation tests](simtest.md)).
- Recorded logs of one run: an action log of operations on those element ids, one instruction trace per core, and a symbol table exported from the firmware's ELF (for example with `llvm-objdump` or `nm` and `addr2line`). docsvg reads these files only: it never runs the firmware, an emulator, a debugger or a disassembler.
- `docsvg trace schema` prints the JSON Schema, which is also [`schemas/fwtrace-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/fwtrace-1.0.schema.json) in the repository.

## Index a run and ask it {#quick}

<!-- tabs -->
### Command line

```bash
# Build the index; refused (exit status 3) for another drawing revision, run, calibration or build
docsvg trace index stop/session.json --actions stop/actions.jsonl --instructions stop/cpu0.jsonl \
  --symbols symbols.json --svg plot.svg --output index.json

# From a drawing element to the operation, its events and the firmware spans
docsvg trace query index.json --element stroke-b

# From code back to operations and elements
docsvg trace query index.json --function limit_switch_isr --build-id fw-xy-1.4.0+a1b2c3
docsvg trace query index.json --pc 0x80000304
docsvg trace query index.json --time 3.07..3.095

# The drawing with the elements a function ran for
docsvg trace overlay index.json --svg plot.svg --output overlay.svg --function limit_switch_isr
```

### Rust

```rust
use document_svg::fwtrace::{build_index, query_element, IndexSources, QueryOptions, TraceInput};

let (session, actions, trace) = (std::fs::read("session.json")?, std::fs::read("actions.jsonl")?, std::fs::read("cpu0.jsonl")?);
let (symbols, svg) = (std::fs::read("symbols.json")?, std::fs::read("plot.svg")?);
let index = build_index(&IndexSources {
    session: &session, actions: &actions,
    instructions: vec![TraceInput { stream: None, bytes: &trace }],
    symbols: Some(&symbols), svg: Some(&svg), cancel: None,
}).map_err(|refusals| format!("{refusals:?}"))?;
let answer = query_element(&index, "stroke-b", &QueryOptions::default());
for link in &answer.links {
    println!("{} {:?} {:?} {}", link.span_id, link.method, link.status, link.provenance.evidence);
}
```
<!-- /tabs -->

On the repository's stop fixture, where a limit switch stopped the second stroke at 60 % of its length:

```text
Run plot-stop (complete): 2 operations on 2 elements, 7 spans from 1 instruction stream, drawing checked
6 confirmed, 0 probable, 0 ambiguous links; 1 unresolved
```

`query --function limit_switch_isr` answers `stroke-b` through operation `op-2`, with the stop event at `path_at` 0.6 and one span linked `exact_id`, `confirmed`, confidence 1. `query --element stroke-c` answers `empty` with the reason `no_operations`: the machine never started that stroke, and nothing that ran near that time is offered instead. The fixtures are in `tests/fixtures/fwtrace/`: `normal/`, `stop/` and `skew/` (a device clock 100 s ahead with drift, no operation markers, a lost part of the action log, an interval of lost synchronisation, a repeated and a reordered line).

## The inputs {#inputs}

| Input | What it holds |
|---|---|
| Session (`session.json`) | `run_id`; the drawing's `source` (`sha256`, `rendition`) and an optional `scene_revision`; the `robot`; the `firmware` (`build_id`, optional `binary_sha256` and `symbols_sha256`, `isa`, `target`); the `geometry` (`frame_id`, `unit`, a `transform` reference and the `calibration`); the `clocks`; the `streams`; the `correlation` window and the `limits` |
| Clocks | Each `simulation`, `device_monotonic` or `host_receive`. Exactly one has no `sync`: the reference clock. The others map to it as `offset + t × (1 + drift_ppm × 10⁻⁶)` within ± `error` seconds, with `status` `synced`, `estimated` or `unsynced`, and `lost` intervals during which they do not map |
| Action log (JSON Lines) | A header naming the run, stream, clock, drawing revision, frame and calibration; then `operation` records (`operation_id`, `element_id`, the `path` part from 0 to 1, `start`, `end`, `status` `done`, `stopped`, `aborted` or `running`), `event` records (`kind`, `t`, `path_at`, an optional frame `position`) and `gap` records for lost parts |
| Instruction trace (JSON Lines) | A header naming the run, stream, core, `build_id` and clock; then `insn` (`pc`, optional `opcode`, `t`, `cycle`, `instret`), `marker` (`operation_id`, `edge` `begin` or `end`) and `gap` records |
| Symbol table | The `build_id`, whether the binary was `stripped`, and functions by address range with source lines and inlined ranges |

Every log record carries `epoch` and `sequence`. Records are put in order by `epoch`, then `sequence`, never by the order a host received them: `host_t` is kept and never used. A sequence rises by one per record, so a missing number is a gap; identical repeats are dropped and counted, a repeat with other content is refused. A sequence orders one stream and says nothing about the order of two streams, and times of different epochs are not compared.

## How links are made {#links}

Each instruction trace is cut into spans: a run of instructions in one function and one operation context, with no gap inside. A span keeps its addresses (up to 256 distinct ones, then its range), its function and source lines, its sequence, cycle and instruction counters, and its time:

- `measured` when every instruction carries a time;
- `anchored` when it is only bounded by the nearest timed records before and after it in the stream: no instruction time is made up;
- `none` without either.

Links are made in this order:

| Method | Status | When |
|---|---|---|
| `exact_id` | `confirmed`, confidence 1 | The firmware's `marker` records put the span inside an operation with this id. `time_check` says whether its time agrees with the logged interval |
| `time_window` | `probable`, 0.8 (0.6 when the clocks' error and the window were needed) | The span's measured time, on the reference clock, lies inside exactly one operation's interval widened by both clocks' `error` and the session's `correlation.window` |
| `inferred` | `probable`, 0.4 (or 0.3) | The same with an anchored time |
| any | `ambiguous`, 0 | Several operations fit, or the span overlaps a `gap` of the action log (`action_log_gap` is then one of the `alternatives`): one link per candidate, none chosen |

An estimated clock mapping lowers a probable link by 0.2. A span on an unsynced clock, inside a `lost` interval, without time, or fitting only operations of another epoch is not linked, and the index lists it under `unresolved` with the reason (`clock_unsynced`, `no_time`, `no_operation_in_window`, `action_log_gap`, `epoch_mismatch`). An operation with no linked span is `no_trace`; an element the drawing does not have is `missing_element`.

## Queries {#queries}

| Query | Command line | Answers |
|---|---|---|
| Element (queryGeometry) | `--element ID` | Its operations and events, the spans linked to them and each link |
| Operation (queryOperation) | `--operation ID` | Its element, events, spans and links |
| Time (queryTimeRange) | `--time FROM..TO [--clock ID]` | Operations, events and spans that overlap the interval, on the reference clock by default; a clock that does not map is refused |
| Code (queryInstruction) | `--pc`, `--range LOW..HIGH`, `--function`, `--line FILE:LINE`, with `--build-id` | Spans that ran it, their links, operations and elements |

Spans are paged: `total`, `returned`, `omitted` and `next_cursor` (`--limit`, `--cursor`; at most the session's `max_results`). An answer without spans is `empty` with its `reasons`; streams read only in part are listed in `partial_streams`. In Rust: `query`, `query_element`, `query_operation`, `query_time` and `query_address`. AI agents get the same as the read-only `firmware_trace` tool of `docsvg mcp`.

## Refusals and what is kept apart {#refusals}

| Refusal | When |
|---|---|
| `run_mismatch`, `revision_mismatch`, `calibration_mismatch`, `frame_mismatch` | The action log or a trace is of another run, drawing revision (`source.sha256`, `source.rendition`, `scene_revision`), calibration or frame: index it as its own run to compare the two |
| `build_id_mismatch` | A trace of another build, or a query for an address of another build: the same address in another build is other code |
| `stale_document`, `stale_display` | With `--svg`: the drawing is another revision than the session (or the index) names |
| `host_clock_order`, `clock_mismatch`, `unknown_stream`, `duplicate_stream` | A stream on a host receive clock, on another clock than declared, undeclared, or given twice |
| `build_id_required`, `stream_required`, `unsupported_format` | A format without a build id whose stream declares none, a format without a stream name given without `STREAM=`, an adapter this build does not have |

A symbol table of another build, or with other bytes than the session's `symbols_sha256`, is not refused: it is not used, the spans keep their addresses with `symbol` `symbols_mismatch`, and no function name is made up. `stripped`, `unknown_symbol` (no symbol covers the address) and `inlined` (with the inlined function's name and line) are reported the same way.

## Limits, partial input and cancellation {#limits}

The session's `limits` bound the bytes read per file (`max_input_bytes`), the records per stream (`max_records`), the spans kept (`max_spans`) and the spans per answer (`max_results`). Reading stops at a limit and the stream report says from which line and why (`omitted`). A corrupt line is skipped and listed (`corrupt`), a last line cut off mid-write is `truncated`, and the sequence numbers they leave out are `sequence_gaps`; spans next to them are `partial`. The index is then `partial` (exit status 1) and keeps every valid record. The Rust API takes an `AtomicBool` to cancel: what was read is kept and the index is `cancelled`. Spans are grouped in `chunks` by stream and epoch with their sequence and reference-time ranges, so a time query skips chunks outside the interval.

## Adapters {#adapters}

`InstructionAdapter` reads one trace format into instruction records. `docsvg trace adapters` lists them:

| Adapter | State |
|---|---|
| `jsonl` | docsvg's own format above; implemented and tested |
| `renode-text` | Renode execution tracing in `PC` or `PCAndOpcode` mode (`0xPC: 0xOPCODE` per line). Unverified: written from Renode's documentation and not checked against Renode output. It records no build id, time or marker, so the session's stream declares `format` and `build_id`, the index flags `declared_build_id` and `unverified_adapter`, and its spans are not linked by time |
| `itm-swo`, `etm`, `qemu-exec` | Documented, not implemented |

`docsvg trace import TRACE --session SESSION --stream ID --output FILE` writes any adapter's reading as docsvg's JSON Lines with the stream report. To link by exact id, have the firmware emit a marker (for example an ITM stimulus write or a semihosting call) with the operation id it was given at the start and end of each operation, and convert it to `marker` records.

## Pitfalls {#pitfalls}

> [!WARNING]
> A link is a correspondence, not a cause. A `probable` link means the instructions ran within one operation's time window; it does not mean they made the machine stop.

> [!WARNING]
> Clocks must be declared with their error bounds. An unsynced device clock gives no time links at all; a mapping declared too tight turns ambiguous cases into wrong probable ones.

> [!WARNING]
> Logs of another drawing revision, calibration or firmware build are refused, not converted. Index them as a separate run and compare the two indexes.

> [!WARNING]
> The Renode adapter is unverified. Check its stream report and spans against a run you know before relying on it.

## Related pages {#related}

- [Simulation tests](simtest.md): test contracts from the same drawing, and its document and display revisions.
- [Anchors and annotations](annotations.md): element ids, selectors and revisions of converted documents.
- [SVG for AI prompts](ai.md): the MCP server and its other tools.
- [Capabilities](capabilities.md): what each runtime offers.
