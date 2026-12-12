//! Reading the index in both directions: from a drawing element, an
//! operation or a time to firmware spans, and from code to the spans that
//! ran it, their operations and elements.

use std::collections::BTreeSet;

use super::correlate::map_time_on;
use super::model::{
    Address, Link, MappingStatus, Query, QueryOptions, QueryResult, QueryStatus, ReadStatus,
    Reason, Refusal, SourceLine, Span, SymbolStatus, TraceIndex,
};
use super::{QUERY_FORMAT, VERSION};

/// Refusals for reading `index` with this drawing or for this build: a
/// drawing of another revision (`stale_document`, `stale_display`) or
/// another build id (`build_id_mismatch`).
#[must_use]
pub fn check_index(index: &TraceIndex, svg: Option<&[u8]>, build_id: Option<&str>) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    if let Some(svg) = svg {
        let (sha256, rendition) = crate::simtest::display_revision(svg);
        if index.source.sha256.as_deref() != Some(sha256.as_str()) {
            refusals.push(Refusal::new(
                "stale_document",
                Some("source.sha256"),
                "the drawing is not the revision the index was built on",
            ));
        } else if index
            .source
            .rendition
            .as_deref()
            .is_some_and(|recorded| recorded != rendition)
        {
            refusals.push(Refusal::new(
                "stale_display",
                Some("source.rendition"),
                "the drawing displays differently with this build than when the index was built",
            ));
        }
    }
    if let Some(build_id) = build_id
        && build_id != index.firmware.build_id
    {
        refusals.push(Refusal::new(
            "build_id_mismatch",
            Some(build_id),
            format!(
                "the index is of build {:?}: an address of build {build_id:?} is other code",
                index.firmware.build_id
            ),
        ));
    }
    refusals
}

fn empty(index: &TraceIndex, query: &Query) -> QueryResult {
    QueryResult {
        format: QUERY_FORMAT.into(),
        version: VERSION.into(),
        run_id: index.run_id.clone(),
        query: query.clone(),
        status: QueryStatus::Empty,
        reasons: Vec::new(),
        refusals: Vec::new(),
        elements: Vec::new(),
        operations: Vec::new(),
        events: Vec::new(),
        spans: Vec::new(),
        links: Vec::new(),
        total: 0,
        returned: 0,
        omitted: 0,
        next_cursor: None,
        partial_streams: index
            .streams
            .iter()
            .filter(|s| s.status != ReadStatus::Complete)
            .map(|s| s.stream.clone())
            .collect(),
    }
}

fn reason(code: &str, subject: Option<&str>, message: impl Into<String>) -> Reason {
    Reason {
        code: code.into(),
        subject: subject.map(str::to_string),
        message: message.into(),
    }
}

/// Fills `result` with the page of `matched` spans (indices into
/// `index.spans`) and the links among them that `keep` accepts.
fn page(
    index: &TraceIndex,
    result: &mut QueryResult,
    matched: &[usize],
    options: &QueryOptions,
    keep: impl Fn(&Link) -> bool,
) {
    let ceiling = usize::try_from(index.limits.max_results).unwrap_or(usize::MAX);
    let limit = options.limit.unwrap_or(ceiling).min(ceiling);
    result.total = matched.len();
    let start = options.cursor.min(matched.len());
    let end = start.saturating_add(limit).min(matched.len());
    let chosen: Vec<&Span> = matched[start..end]
        .iter()
        .map(|&i| &index.spans[i])
        .collect();
    let ids: BTreeSet<&str> = chosen.iter().map(|span| span.id.as_str()).collect();
    result.links = index
        .links
        .iter()
        .filter(|link| ids.contains(link.span_id.as_str()) && keep(link))
        .cloned()
        .collect();
    result.spans = chosen.into_iter().cloned().collect();
    result.returned = result.spans.len();
    result.omitted = matched.len() - result.returned;
    if end < matched.len() {
        result.next_cursor = Some(end);
    }
    if result.returned > 0 {
        result.status = QueryStatus::Found;
    }
}

fn span_positions(index: &TraceIndex, ids: &BTreeSet<&str>) -> Vec<usize> {
    index
        .spans
        .iter()
        .enumerate()
        .filter(|(_, span)| ids.contains(span.id.as_str()))
        .map(|(i, _)| i)
        .collect()
}

/// Spans of an operation have no link: say why from what the index
/// recorded, without offering anything near in time instead.
fn why_no_trace(index: &TraceIndex, result: &mut QueryResult, operation_id: &str) {
    let mut said = false;
    for unresolved in index
        .unresolved
        .iter()
        .filter(|u| u.subject_kind == "operation" && u.subject == operation_id)
    {
        result.reasons.push(reason(
            &unresolved.reason,
            Some(operation_id),
            unresolved.message.clone(),
        ));
        said = true;
    }
    if !said {
        result.reasons.push(reason(
            "no_trace",
            Some(operation_id),
            "no firmware span is linked to this operation",
        ));
    }
}

/// Element → operations, events and firmware spans (queryGeometry).
#[must_use]
pub fn query_element(index: &TraceIndex, element_id: &str, options: &QueryOptions) -> QueryResult {
    query(
        index,
        &Query::Element {
            element_id: element_id.into(),
        },
        options,
    )
}

/// Operation → element and firmware spans (queryOperation).
#[must_use]
pub fn query_operation(
    index: &TraceIndex,
    operation_id: &str,
    options: &QueryOptions,
) -> QueryResult {
    query(
        index,
        &Query::Operation {
            operation_id: operation_id.into(),
        },
        options,
    )
}

/// Time interval → operations, events and spans in it (queryTimeRange).
#[must_use]
pub fn query_time(
    index: &TraceIndex,
    clock: Option<&str>,
    from: f64,
    to: f64,
    options: &QueryOptions,
) -> QueryResult {
    query(
        index,
        &Query::Time {
            clock: clock.map(str::to_string),
            from,
            to,
        },
        options,
    )
}

/// Address → spans that ran it, their operations and elements
/// (queryInstruction).
#[must_use]
pub fn query_address(
    index: &TraceIndex,
    pc: Address,
    build_id: Option<&str>,
    options: &QueryOptions,
) -> QueryResult {
    query(
        index,
        &Query::Code {
            pc: Some(pc),
            range: None,
            function: None,
            line: None,
            build_id: build_id.map(str::to_string),
        },
        options,
    )
}

/// Answers `query` from `index`. Every relation comes with its link's
/// method, status, confidence and evidence; an empty answer says why and
/// never offers something near instead.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn query(index: &TraceIndex, query: &Query, options: &QueryOptions) -> QueryResult {
    let mut result = empty(index, query);
    match query {
        Query::Element { element_id } => {
            let Some(element) = index.elements.iter().find(|e| e.element_id == *element_id) else {
                result.reasons.push(reason(
                    "no_operations",
                    Some(element_id),
                    "the action log has no operation or event on this element",
                ));
                return result;
            };
            if element.in_drawing == Some(false) {
                result.reasons.push(reason(
                    "missing_element",
                    Some(element_id),
                    "the drawing has no element with this id",
                ));
            }
            result.elements.push(element_id.clone());
            let ops: BTreeSet<&str> = element.operations.iter().map(String::as_str).collect();
            result.operations = index
                .operations
                .iter()
                .filter(|op| ops.contains(op.operation_id.as_str()))
                .cloned()
                .collect();
            result.events = index
                .events
                .iter()
                .filter(|event| {
                    event.element_id.as_deref() == Some(element_id.as_str())
                        || event
                            .operation_id
                            .as_deref()
                            .is_some_and(|op| ops.contains(op))
                })
                .cloned()
                .collect();
            let spans: BTreeSet<&str> = index
                .links
                .iter()
                .filter(|link| ops.contains(link.operation_id.as_str()))
                .map(|link| link.span_id.as_str())
                .collect();
            let matched = span_positions(index, &spans);
            page(index, &mut result, &matched, options, |link| {
                ops.contains(link.operation_id.as_str())
            });
            for op in &element.operations {
                if !index.links.iter().any(|link| link.operation_id == *op) {
                    why_no_trace(index, &mut result, op);
                }
            }
            if element.operations.is_empty() {
                result.reasons.push(reason(
                    "no_operations",
                    Some(element_id),
                    "the action log has events on this element but no operation",
                ));
            }
        }
        Query::Operation { operation_id } => {
            let Some(op) = index.operation(operation_id) else {
                result.reasons.push(reason(
                    "unknown_operation",
                    Some(operation_id),
                    "the action log has no operation with this id",
                ));
                return result;
            };
            result.operations.push(op.clone());
            if let Some(element) = &op.element_id {
                result.elements.push(element.clone());
            }
            result.events = index
                .events
                .iter()
                .filter(|event| event.operation_id.as_deref() == Some(operation_id.as_str()))
                .cloned()
                .collect();
            let spans: BTreeSet<&str> = index
                .links
                .iter()
                .filter(|link| link.operation_id == *operation_id)
                .map(|link| link.span_id.as_str())
                .collect();
            let matched = span_positions(index, &spans);
            page(index, &mut result, &matched, options, |link| {
                link.operation_id == *operation_id
            });
            if matched.is_empty() {
                why_no_trace(index, &mut result, operation_id);
            }
        }
        Query::Time { clock, from, to } => {
            let clock = clock
                .clone()
                .unwrap_or_else(|| index.reference_clock.clone());
            if index.clocks.iter().all(|c| c.id != clock) {
                result.status = QueryStatus::Refused;
                result.refusals.push(Refusal::new(
                    "unknown_clock",
                    Some(&clock),
                    "the index has no such clock",
                ));
                return result;
            }
            if !(from.is_finite() && to.is_finite() && to >= from) {
                result.status = QueryStatus::Refused;
                result.refusals.push(Refusal::new(
                    "invalid_query",
                    None,
                    "from and to must be finite, to not before from",
                ));
                return result;
            }
            let (_, a, error_a) = map_time_on(&index.clocks, &clock, *from);
            let (_, b, error_b) = map_time_on(&index.clocks, &clock, *to);
            let (Some(a), Some(b)) = (a, b) else {
                result.status = QueryStatus::Refused;
                result.refusals.push(Refusal::new(
                    "clock_unsynced",
                    Some(&clock),
                    "times on this clock do not map to the reference clock here",
                ));
                return result;
            };
            let error = error_a.max(error_b);
            let (qa, qb) = (a - error, b + error);
            let overlaps = |r: [f64; 2], e: f64| r[0] - e <= qb && r[1] + e >= qa;
            result.operations = index
                .operations
                .iter()
                .filter(|op| {
                    op.time
                        .reference
                        .is_some_and(|r| overlaps(r, op.time.error.unwrap_or(0.0)))
                })
                .cloned()
                .collect();
            result.events = index
                .events
                .iter()
                .filter(|ev| {
                    ev.time
                        .reference
                        .is_some_and(|r| overlaps(r, ev.time.error.unwrap_or(0.0)))
                })
                .cloned()
                .collect();
            let mut matched = Vec::new();
            let mut unmapped = 0usize;
            for chunk in &index.chunks {
                let range = chunk.first_span..chunk.first_span + chunk.span_count;
                if chunk.reference.is_none_or(|r| !overlaps(r, 0.0)) {
                    unmapped += index.spans[range]
                        .iter()
                        .filter(|s| s.time.reference.is_none())
                        .count();
                    continue;
                }
                for i in range {
                    let span = &index.spans[i];
                    match span.time.reference {
                        Some(r) if overlaps(r, span.time.error.unwrap_or(0.0)) => matched.push(i),
                        Some(_) => {}
                        None => unmapped += 1,
                    }
                }
            }
            let elements: BTreeSet<String> = result
                .operations
                .iter()
                .filter_map(|op| op.element_id.clone())
                .collect();
            result.elements = elements.into_iter().collect();
            page(index, &mut result, &matched, options, |_| true);
            if unmapped > 0 {
                result.reasons.push(reason(
                    "unmapped_spans",
                    None,
                    format!(
                        "{unmapped} spans have no time on the reference clock (no time, or an unsynced clock) and were not compared"
                    ),
                ));
            }
            if result.total == 0 {
                result.reasons.push(reason(
                    "no_span_in_interval",
                    None,
                    "no firmware span with a mapped time overlaps the interval",
                ));
            }
        }
        Query::Code {
            pc,
            range,
            function,
            line,
            build_id,
        } => {
            let refusals = check_index(index, None, build_id.as_deref());
            if !refusals.is_empty() {
                result.status = QueryStatus::Refused;
                result.refusals = refusals;
                return result;
            }
            let given = [
                pc.is_some(),
                range.is_some(),
                function.is_some(),
                line.is_some(),
            ]
            .iter()
            .filter(|g| **g)
            .count();
            if given != 1 {
                result.status = QueryStatus::Refused;
                result.refusals.push(Refusal::new(
                    "invalid_query",
                    None,
                    "give exactly one of pc, range, function or line",
                ));
                return result;
            }
            if (function.is_some() || line.is_some())
                && let Some(span) = index.spans.iter().find(|span| {
                    matches!(
                        span.symbol,
                        SymbolStatus::SymbolsMismatch
                            | SymbolStatus::Stripped
                            | SymbolStatus::NoSymbols
                    )
                })
            {
                result.reasons.push(reason(
                    "symbols_unavailable",
                    Some(&span.stream),
                    "some spans have no function names (no, stripped or mismatched symbols): search them by address",
                ));
            }
            let mut approximate = 0usize;
            let matched: Vec<usize> = index
                .spans
                .iter()
                .enumerate()
                .filter(|(_, span)| {
                    if let Some(pc) = pc {
                        if span.pcs.binary_search(pc).is_ok() {
                            return true;
                        }
                        if span.pcs_truncated && *pc >= span.pc[0] && *pc <= span.pc[1] {
                            approximate += 1;
                            return true;
                        }
                        false
                    } else if let Some([low, high]) = range {
                        if span.pcs.iter().any(|p| p >= low && p <= high) {
                            return true;
                        }
                        if span.pcs_truncated && span.pc[0] <= *high && span.pc[1] >= *low {
                            approximate += 1;
                            return true;
                        }
                        false
                    } else if let Some(name) = function {
                        span.function.as_deref() == Some(name.as_str())
                            || span.inlined.iter().any(|n| n == name)
                    } else if let Some(SourceLine { file, line }) = line {
                        span.source.iter().any(|s| {
                            s.line == *line
                                && (s.file == *file || s.file.ends_with(&format!("/{file}")))
                        })
                    } else {
                        false
                    }
                })
                .map(|(i, _)| i)
                .collect();
            if approximate > 0 {
                result.reasons.push(reason(
                    "approximate_match",
                    None,
                    format!(
                        "{approximate} spans ran more distinct addresses than are kept; they matched by their address range"
                    ),
                ));
            }
            page(index, &mut result, &matched, options, |_| true);
            let ops: BTreeSet<&str> = result
                .links
                .iter()
                .map(|link| link.operation_id.as_str())
                .collect();
            result.operations = index
                .operations
                .iter()
                .filter(|op| ops.contains(op.operation_id.as_str()))
                .cloned()
                .collect();
            result.events = index
                .events
                .iter()
                .filter(|ev| {
                    ev.operation_id
                        .as_deref()
                        .is_some_and(|op| ops.contains(op))
                })
                .cloned()
                .collect();
            let elements: BTreeSet<String> = result
                .operations
                .iter()
                .filter_map(|op| op.element_id.clone())
                .collect();
            result.elements = elements.into_iter().collect();
            for span in &result.spans {
                if !result.links.iter().any(|link| link.span_id == span.id) {
                    for unresolved in index
                        .unresolved
                        .iter()
                        .filter(|u| u.subject_kind == "span" && u.subject == span.id)
                    {
                        result.reasons.push(reason(
                            &unresolved.reason,
                            Some(&span.id),
                            unresolved.message.clone(),
                        ));
                    }
                }
            }
            if result.total == 0 {
                result.reasons.push(reason(
                    "no_span",
                    None,
                    "no span of the trace ran this code",
                ));
            }
        }
    }
    if !result.partial_streams.is_empty() && result.status != QueryStatus::Refused {
        result.reasons.push(reason(
            "partial_streams",
            None,
            format!(
                "streams {} were read only in part: the answer may miss records",
                result.partial_streams.join(", ")
            ),
        ));
    }
    if result.spans.iter().any(|span| {
        span.time.mapping == MappingStatus::Unsynced
            && span.time.basis != super::model::TimeBasis::None
    }) {
        result.reasons.push(reason(
            "clock_unsynced",
            None,
            "some spans are on a clock without a mapping to the reference clock",
        ));
    }
    result
}
