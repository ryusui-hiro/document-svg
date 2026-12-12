//! The re-observation ledger: requests and the results returned for them,
//! matched by request id, so a request sent twice is one request, a result
//! reported twice is one result, and no result or evidence is ever dropped.

use serde::{Deserialize, Serialize};

use super::model::{
    BindingDocument, Dispatch, LEDGER_FORMAT, ReobserveRequest, ReobserveResult, ResultStatus,
    VERSION,
};

/// Where a request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// Waiting to be carried out (or for a result).
    Open,
    /// Waiting, but not to be sent: see the request's `held_because`.
    Held,
    /// A result brought at least one observation.
    Fulfilled,
    /// Every result so far says it could not be done.
    Failed,
    /// The binding changed (another revision, another drawing, or it is
    /// gone) after the request was made: it is not sent, and a result for
    /// it does not count for the new mapping.
    Superseded,
}

/// One request and everything returned for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub request: ReobserveRequest,
    pub status: RequestStatus,
    /// Every distinct result, in the order they were reported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<ReobserveResult>,
    /// Results that repeated one already recorded.
    #[serde(default)]
    pub duplicate_results: usize,
    /// Times the same request was submitted again.
    #[serde(default)]
    pub resubmitted: usize,
    /// Every observation returned for the request, from every result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observation_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Requests and results of one site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    pub format: String,
    pub version: String,
    pub site: String,
    pub entries: Vec<LedgerEntry>,
    /// Results that name no request in the ledger. Kept, not guessed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmatched_results: Vec<ReobserveResult>,
}

impl Ledger {
    #[must_use]
    pub fn new(site: &str) -> Self {
        Self {
            format: LEDGER_FORMAT.into(),
            version: VERSION.into(),
            site: site.into(),
            entries: Vec::new(),
            unmatched_results: Vec::new(),
        }
    }

    #[must_use]
    pub fn entry(&self, request_id: &str) -> Option<&LedgerEntry> {
        self.entries
            .iter()
            .find(|entry| entry.request.request_id == request_id)
    }

    /// The requests an executor may be given now: open and not held.
    #[must_use]
    pub fn dispatchable(&self) -> Vec<&ReobserveRequest> {
        self.entries
            .iter()
            .filter(|entry| entry.status == RequestStatus::Open)
            .map(|entry| &entry.request)
            .collect()
    }
}

/// Two reports are the same result: the same executor id, or, without one,
/// the same status, observations, time and reason.
fn same_result(a: &ReobserveResult, b: &ReobserveResult) -> bool {
    match (&a.result_id, &b.result_id) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Adds `requests` and `results` to `ledger` (a new one for the document's
/// site when `None`) and works out where each request stands against the
/// current `document`.
///
/// A request already in the ledger is not added again; a result already
/// recorded is counted as a duplicate; a different result for the same
/// request is appended, and when it disagrees with an earlier completed
/// one, both are kept and a note says so. A request whose binding is gone,
/// or now has another revision or drawing, is `superseded` and is never
/// dispatched; results that arrive for it are still recorded, with their
/// evidence. A result made for another binding revision does not fulfil a
/// request.
///
/// # Errors
///
/// When the ledger or a request belongs to another site, or the ledger
/// has another format.
pub fn reconcile(
    ledger: Option<Ledger>,
    requests: &[ReobserveRequest],
    results: &[ReobserveResult],
    document: &BindingDocument,
) -> crate::Result<Ledger> {
    let mut ledger = ledger.unwrap_or_else(|| Ledger::new(&document.site));
    if ledger.format != LEDGER_FORMAT {
        return Err(crate::Error::InvalidInput(format!(
            "the ledger's format is {:?}, not {LEDGER_FORMAT:?}",
            ledger.format
        )));
    }
    if ledger.site != document.site {
        return Err(crate::Error::InvalidInput(format!(
            "the ledger is for site {}, the bindings for {}",
            ledger.site, document.site
        )));
    }
    for request in requests {
        if request.site != ledger.site {
            return Err(crate::Error::InvalidInput(format!(
                "request {} is for site {}, the ledger for {}",
                request.request_id, request.site, ledger.site
            )));
        }
        match ledger
            .entries
            .iter_mut()
            .find(|entry| entry.request.request_id == request.request_id)
        {
            Some(entry) => {
                // The same request again: its id is the same, but whether it
                // may be sent can have changed (a capability was added).
                entry.resubmitted += 1;
                entry.request.dispatch = request.dispatch;
                entry.request.held_because.clone_from(&request.held_because);
            }
            None => ledger.entries.push(LedgerEntry {
                request: request.clone(),
                status: RequestStatus::Open,
                results: Vec::new(),
                duplicate_results: 0,
                resubmitted: 0,
                observation_ids: Vec::new(),
                notes: Vec::new(),
            }),
        }
    }
    for result in results {
        let Some(entry) = ledger
            .entries
            .iter_mut()
            .find(|entry| entry.request.request_id == result.request_id)
        else {
            if !ledger
                .unmatched_results
                .iter()
                .any(|known| same_result(known, result))
            {
                ledger.unmatched_results.push(result.clone());
            }
            continue;
        };
        if entry.results.iter().any(|known| same_result(known, result)) {
            entry.duplicate_results += 1;
            continue;
        }
        entry.results.push(result.clone());
        for id in &result.observation_ids {
            if !entry.observation_ids.contains(id) {
                entry.observation_ids.push(id.clone());
            }
        }
    }
    for entry in &mut ledger.entries {
        entry.notes.clear();
        let request = &entry.request;
        let binding = document
            .bindings
            .iter()
            .find(|binding| binding.binding_id == request.binding_id);
        let superseded = match binding {
            None => Some("the binding is no longer in the document".to_string()),
            Some(binding)
                if binding.equipment_id != request.equipment_id
                    || binding.point_id != request.point_id =>
            {
                Some(format!(
                    "the binding now points at {} {}",
                    binding.equipment_id, binding.point_id
                ))
            }
            Some(binding) if binding.revision != request.expected_binding_revision => {
                Some(format!(
                    "made for binding revision {}, the binding is at {}",
                    request.expected_binding_revision, binding.revision
                ))
            }
            Some(_) if request.drawing_sha256 != document.drawing.source_sha256 => {
                Some("made on another revision of the drawing".to_string())
            }
            Some(_) => None,
        };
        let counting: Vec<&ReobserveResult> = entry
            .results
            .iter()
            .filter(|result| {
                result
                    .binding_revision
                    .is_none_or(|revision| revision == request.expected_binding_revision)
            })
            .collect();
        let other_revision = entry.results.len() - counting.len();
        if other_revision > 0 {
            entry.notes.push(format!(
                "{other_revision} result(s) were made for another binding revision and do not count"
            ));
        }
        let completed: Vec<&&ReobserveResult> = counting
            .iter()
            .filter(|result| {
                result.status == ResultStatus::Completed && !result.observation_ids.is_empty()
            })
            .collect();
        if completed.len() > 1 {
            let first = &completed[0].observation_ids;
            if completed
                .iter()
                .skip(1)
                .any(|result| result.observation_ids != *first)
            {
                entry
                    .notes
                    .push("completed results disagree about the observations; all are kept".into());
            }
        }
        if counting.iter().any(|result| {
            result.status == ResultStatus::Completed && result.observation_ids.is_empty()
        }) {
            entry
                .notes
                .push("a result says completed but names no observation".into());
        }
        entry.status = if let Some(reason) = superseded {
            entry.notes.insert(0, reason);
            RequestStatus::Superseded
        } else if !completed.is_empty() {
            RequestStatus::Fulfilled
        } else if counting
            .iter()
            .any(|result| result.status != ResultStatus::Completed)
        {
            RequestStatus::Failed
        } else if request.dispatch == Dispatch::Held {
            RequestStatus::Held
        } else {
            RequestStatus::Open
        };
    }
    Ok(ledger)
}
