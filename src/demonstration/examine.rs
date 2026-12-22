//! Every step of an answer checked, and the card made of what is left.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::model::{
    CardOutcome, CheckedDocument, CheckedGround, CheckedLimit, CheckedStep, DraftedSketch, Limit,
    LimitOp, PlaceStatus, Reason, Report, Setup, Source, Step, StepSketch, StepStatus, Steps,
};
use super::place::Ground;
use super::report::{self, pretty};
use super::{
    MAX_ITEMS, MAX_STEPS, REPORT_SCHEMA, Refusal, SCHEMA_VERSION, SETUP_SCHEMA, STEPS_SCHEMA,
    is_id, is_text, plain, refusal,
};
use crate::action_sketch::{
    self, DisplayProfile, DisplayState, Intent, IntentResolution, ObservationRef, Primitive,
    PrimitiveKind, PrimitiveOrigin, Provenance, ProvenanceKind, Relation, RelationKind,
    RevisionLabel, RobotSketch, SourceKind, SourceRef, Space, SpaceKind, SpaceOrigin, Times,
};
use crate::binding::model::ClockStatus;
use crate::failure::{RecordedFrame, Recording};
use crate::motion::video::FindingsOrigin;
use crate::sdk::annotation::{Annotation, AnnotationSet, Origin};
use crate::sdk::grounding::model::{
    AnswerOrigin, Citation, Claim, ClaimKind, ClaimReport, ClaimStatus, ClaimValue, DocumentRef,
    GroundedAnswer, Quote,
};
use crate::sdk::grounding::{evidence_annotations, verify};
use crate::sdk::recipe::TypedValue;
use crate::sdk::recipe::units::{self, Quantity};
use crate::workcard::model::{
    AnnotationRef, CardLocation, CardObject, EvidenceSpec, ExpectedResult, Parameter, SPEC_KIND,
    SafetyHold, SpecDocument,
};
use crate::workcard::{
    self, Action, CardSpec, Check, CurrentDocument, EvidenceStatus, GenerationStatus,
    SourceDocument, ValidateOptions, WorkCard, WorkStep,
};

/// The parameter every step has: its seconds in the recording.
const DURATION: &str = "duration";
/// The hold of every step that touches something when no place was checked.
const KEEPOUT_HOLD: &str = "keepout-not-checked";

/// What a draft is made from.
pub struct Setting<'a> {
    pub setup: &'a Setup,
    /// SHA-256 of the setup's file.
    pub setup_sha256: &'a str,
    /// The documents of the setup, by role. Their sidecars are not read.
    pub documents: &'a [SourceDocument<'a>],
    pub recording: &'a Recording,
    /// Without it no sketch is compared with a keepout area.
    pub ground: Option<&'a Ground>,
}

/// The report, the card and every file, by its path in the draft's folder.
#[derive(Debug)]
pub struct Draft {
    pub report: Report,
    pub card: Option<WorkCard>,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Quotes looked up in their documents.
pub(super) struct Found {
    claims: BTreeMap<String, ClaimReport>,
    /// Annotations of what was found, by the role of the document.
    sidecars: BTreeMap<String, AnnotationSet>,
}

impl Found {
    fn supported(&self, id: &str) -> bool {
        self.claims
            .get(id)
            .is_some_and(|claim| claim.status == ClaimStatus::Supported)
    }
}

/// The id of the annotation of a claim: each has one citation.
fn note_of(claim: &str) -> String {
    format!("{claim}-evidence-1")
}

fn ground_id(step: &str, index: usize) -> String {
    format!("ground-{}-of-{step}", index + 1)
}

struct Wanted {
    id: String,
    subject: String,
    text: String,
    source: Source,
    values: Vec<ClaimValue>,
}

fn quantity(value: f64, unit: &str) -> ClaimValue {
    ClaimValue {
        value,
        unit: Some(unit.into()),
        text: None,
    }
}

/// Everything the setup says a document says.
fn sources(setup: &Setup) -> Vec<Wanted> {
    let mut wanted = Vec::new();
    for (index, object) in setup.objects.iter().enumerate() {
        let id = format!("object-{}", index + 1);
        for (name, property) in &object.properties {
            if let Some(source) = &property.source {
                wanted.push(Wanted {
                    id: format!("{id}-{name}"),
                    subject: format!("{} {name}", object.id),
                    text: format!("{} of {}", name, object.label),
                    source: source.clone(),
                    values: vec![quantity(property.value, &property.unit)],
                });
            }
        }
        if let Some(source) = &object.source {
            wanted.push(Wanted {
                id,
                subject: object.id.clone(),
                text: object.label.clone(),
                source: source.clone(),
                values: Vec::new(),
            });
        }
    }
    for (index, location) in setup.locations.iter().enumerate() {
        if let Some(source) = &location.source {
            wanted.push(Wanted {
                id: format!("location-{}", index + 1),
                subject: location.id.clone(),
                text: location.label.clone(),
                source: source.clone(),
                values: Vec::new(),
            });
        }
    }
    for (index, limit) in setup.limits.iter().enumerate() {
        wanted.push(Wanted {
            id: format!("limit-{}", index + 1),
            subject: limit.id.clone(),
            text: format!("limit of {}", limit.parameter),
            source: limit.source.clone(),
            values: vec![quantity(limit.value, &limit.unit)],
        });
    }
    wanted
}

/// What is wrong with a setup on its own and with its documents.
fn setup_problems(setup: &Setup, documents: &[SourceDocument<'_>]) -> Vec<Refusal> {
    let mut problems = Vec::new();
    let mut bad = |subject: &str, why: String| {
        problems.push(refusal("invalid_setup", Some(subject), why));
    };
    if setup.schema != SETUP_SCHEMA || setup.schema_version != SCHEMA_VERSION {
        bad(
            "schema",
            format!("this is not {SETUP_SCHEMA} {SCHEMA_VERSION}"),
        );
    }
    if !is_id(&setup.card_id) {
        bad(
            "card_id",
            "it is 1 to 48 letters, digits, '-', '_' or '.'".into(),
        );
    }
    for (name, text) in [
        ("title", &setup.title),
        ("camera_id", &setup.camera_id),
        ("release_role", &setup.release_role),
    ] {
        if !is_text(text) {
            bad(name, "it is empty or too long".into());
        }
    }
    let lists = [
        ("documents", setup.documents.len()),
        ("objects", setup.objects.len()),
        ("locations", setup.locations.len()),
        ("limits", setup.limits.len()),
    ];
    for (name, count) in lists {
        if count > MAX_ITEMS {
            bad(name, format!("at most {MAX_ITEMS}, not {count}"));
        }
    }
    let mut names = |list: &str, ids: Vec<(&str, &str)>| {
        let mut seen = BTreeSet::new();
        for (id, label) in ids {
            // A slash is fine here (`T-1/A`); these are never file names.
            if id.is_empty()
                || id.chars().count() > 64
                || id.contains(|c: char| c.is_whitespace() || c.is_control() || "{}".contains(c))
            {
                bad(list, format!("{id:?} is not an id"));
            }
            if !is_text(label) {
                bad(list, format!("{id}: its label is empty or too long"));
            }
            if !seen.insert(id) {
                bad(list, format!("{id} is listed twice"));
            }
        }
    };
    names(
        "documents",
        setup
            .documents
            .iter()
            .map(|d| (d.role.as_str(), d.document_id.as_str()))
            .collect(),
    );
    names(
        "objects",
        setup
            .objects
            .iter()
            .map(|o| (o.id.as_str(), o.label.as_str()))
            .collect(),
    );
    names(
        "locations",
        setup
            .locations
            .iter()
            .map(|l| (l.id.as_str(), l.label.as_str()))
            .collect(),
    );
    names(
        "limits",
        setup
            .limits
            .iter()
            .map(|l| (l.id.as_str(), l.parameter.as_str()))
            .collect(),
    );
    for document in &setup.documents {
        // The role is a file name of the draft.
        if !is_id(&document.role) {
            bad("documents", format!("{:?} is not a role", document.role));
        }
    }
    for object in &setup.objects {
        if !is_text(&object.kind) {
            bad(&object.id, "its kind is empty or too long".into());
        }
        for (name, property) in &object.properties {
            if !is_id(name) || !property.value.is_finite() {
                bad(&object.id, format!("{name:?} is not a usable property"));
            }
            if units::find(&property.unit).is_none() {
                bad(
                    &object.id,
                    format!("{:?} is not a known unit", property.unit),
                );
            }
        }
    }
    for limit in &setup.limits {
        if !limit.value.is_finite() || units::find(&limit.unit).is_none() {
            bad(
                &limit.id,
                format!(
                    "{} {:?} is not a value in a known unit",
                    limit.value, limit.unit
                ),
            );
        }
    }
    for document in &setup.documents {
        match documents.iter().find(|given| given.role == document.role) {
            None => problems.push(refusal(
                "missing_document",
                Some(&document.role),
                "no document was given for this role",
            )),
            Some(given) if given.manifest.document_id != document.document_id => {
                problems.push(refusal(
                    "other_document",
                    Some(&document.role),
                    format!(
                        "the document given is {}, not {}",
                        given.manifest.document_id, document.document_id
                    ),
                ));
            }
            Some(_) => {}
        }
    }
    problems
}

/// Looks up every quote of the setup, and of `answer` when there is one.
/// A quote of the setup that is not found refuses everything; one of the
/// answer is a finding about its step.
pub(super) fn look_up(
    setup: &Setup,
    documents: &[SourceDocument<'_>],
    answer: Option<&Steps>,
) -> Result<Found, Vec<Refusal>> {
    let mut problems = setup_problems(setup, documents);
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut wanted = sources(setup);
    let own = wanted.len();
    for step in answer.iter().flat_map(|answer| &answer.steps) {
        for (index, ground) in step.grounds.iter().enumerate() {
            wanted.push(Wanted {
                id: ground_id(&step.id, index),
                subject: step.id.clone(),
                text: ground.text.clone(),
                source: Source {
                    document: ground.document.clone(),
                    quote: ground.quote.clone(),
                    page: ground.page,
                },
                values: ground
                    .values
                    .iter()
                    .map(|value| ClaimValue {
                        value: value.value,
                        unit: value.unit.clone(),
                        text: None,
                    })
                    .collect(),
            });
        }
    }
    let origin = answer
        .map(|answer| answer.origin.clone())
        .unwrap_or_default();
    let mut found = Found {
        claims: BTreeMap::new(),
        sidecars: BTreeMap::new(),
    };
    for role in setup.documents.iter().map(|document| &document.role) {
        let Some(document) = documents.iter().find(|given| given.role == role) else {
            continue;
        };
        // Quotes are looked up on the page named; a sole page needs no name.
        let only_page = (document.manifest.page_count == 1).then_some(1);
        let grounded = GroundedAnswer {
            schema_version: crate::sdk::SCHEMA_VERSION.into(),
            question: None,
            answer_status: Default::default(),
            answer: None,
            document: DocumentRef {
                document_id: document.manifest.document_id.clone(),
                revision: None,
            },
            claims: wanted
                .iter()
                .filter(|one| one.source.document == *role)
                .map(|one| Claim {
                    id: one.id.clone(),
                    text: one.text.clone(),
                    kind: ClaimKind::Quoted,
                    citations: vec![Citation {
                        page: one.source.page.or(only_page),
                        quote: Some(Quote {
                            exact: one.source.quote.clone(),
                            prefix: None,
                            suffix: None,
                        }),
                        ..Default::default()
                    }],
                    values: one.values.clone(),
                    computation: None,
                })
                .collect(),
            origin: Some(AnswerOrigin {
                provider: origin.provider.clone(),
                model: origin.model.clone(),
                run_id: origin.run_id.clone(),
                prompt_version: origin.prompt_version.clone(),
            }),
        };
        let checked = verify(&grounded, document.manifest, document.indexes);
        let mut sidecar = evidence_annotations(&grounded, &checked, document.manifest);
        for annotation in &mut sidecar.annotations {
            // What a person wrote in the setup is not the model's.
            if wanted[..own]
                .iter()
                .any(|one| note_of(&one.id) == annotation.id)
            {
                annotation.origin = Origin::manual("demonstration-setup");
            }
        }
        found.sidecars.insert(role.clone(), sidecar);
        found
            .claims
            .extend(checked.claims.into_iter().map(|c| (c.id.clone(), c)));
    }
    for one in &wanted[..own] {
        if !found.supported(&one.id) {
            let (status, message) = verdict(found.claims.get(&one.id));
            problems.push(refusal(
                "source_not_found",
                Some(&one.subject),
                format!(
                    "{:?} of the {} document is {status}: {message}",
                    one.source.quote, one.source.document
                ),
            ));
        }
    }
    if problems.is_empty() {
        Ok(found)
    } else {
        Err(problems)
    }
}

/// What a lookup says, in a word and a sentence.
fn verdict(claim: Option<&ClaimReport>) -> (String, String) {
    match claim {
        None => (
            "wrong_document".into(),
            "the setup lists no such document".into(),
        ),
        Some(claim) => (
            claim.status.name().into(),
            claim
                .reasons
                .iter()
                .map(|reason| reason.message.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        ),
    }
}

/// What makes an answer unusable as a whole.
fn answer_problems(setting: &Setting<'_>, answer: &Steps) -> Vec<Refusal> {
    let mut problems = Vec::new();
    if answer.schema != STEPS_SCHEMA || answer.schema_version != SCHEMA_VERSION {
        problems.push(refusal(
            "invalid_answer",
            Some("schema"),
            format!("this is not {STEPS_SCHEMA} {SCHEMA_VERSION}"),
        ));
    }
    if answer.setup_sha256 != setting.setup_sha256 {
        problems.push(refusal(
            "stale_answer",
            Some("setup_sha256"),
            "the answer is about another setup",
        ));
    }
    let recording = setting.recording;
    if answer.revision != recording.revision || answer.video_id != recording.video_id {
        problems.push(refusal(
            "stale_answer",
            Some("revision"),
            "the answer is about another recording than the frames given",
        ));
    }
    if answer.steps.is_empty() || answer.steps.len() > MAX_STEPS {
        problems.push(refusal(
            "invalid_answer",
            Some("steps"),
            format!("1 to {MAX_STEPS} steps, not {}", answer.steps.len()),
        ));
    }
    let mut seen = BTreeSet::new();
    for step in &answer.steps {
        let mut bad = |why: &str| {
            problems.push(refusal("invalid_answer", Some(&step.id), why));
        };
        if !is_id(&step.id) {
            bad("a step's id is 1 to 48 letters, digits, '-', '_' or '.'");
        }
        // A file system may not tell `S1` from `s1`.
        if !seen.insert(step.id.to_ascii_lowercase()) {
            bad("another step has this id");
        }
        if !is_text(&step.text) {
            bad("the step's text is empty or too long");
        }
        let (start, end) = (step.start_seconds, step.end_seconds);
        if !(start.is_finite() && end.is_finite() && start >= 0.0 && start < end) {
            bad("a step has 0 <= start_seconds < end_seconds");
        }
        if step.grounds.len() > MAX_ITEMS || step.parameters.len() > MAX_ITEMS {
            bad("the step has too many grounds or parameters");
        }
        if step.grounds.iter().any(|g| {
            !is_text(&g.text)
                || !is_text(&g.quote)
                || g.values.iter().any(|value| !value.value.is_finite())
        }) {
            bad("a ground's text or quote is empty or too long, or a value is not a number");
        }
        let mut names = BTreeSet::new();
        if step.parameters.iter().any(|p| {
            !is_id(&p.name)
                || !p.value.is_finite()
                || p.unit.trim().is_empty()
                || !names.insert(&p.name)
        }) {
            bad("a parameter needs a name of its own, a number and a unit");
        }
    }
    problems
}

fn reason(status: StepStatus, code: &str, message: impl Into<String>) -> Reason {
    Reason {
        code: code.into(),
        message: message.into(),
        status,
    }
}

/// Checks every step of `answer` and makes a draft card of those that can
/// be on one.
///
/// # Errors
///
/// When the setup is not usable, or the answer is about another setup or
/// recording or is malformed.
pub fn draft(setting: &Setting<'_>, answer: &Steps) -> Result<Draft, Vec<Refusal>> {
    let mut problems = answer_problems(setting, answer);
    if let Some(ground) = setting.ground
        && let Err(problem) = ground.check_setup(setting.setup)
    {
        problems.push(problem);
    }
    let mut found = match look_up(setting.setup, setting.documents, Some(answer)) {
        Ok(found) if problems.is_empty() => found,
        Ok(_) => return Err(problems),
        Err(more) => {
            problems.extend(more);
            return Err(problems);
        }
    };

    let mut order: Vec<&Step> = answer.steps.iter().collect();
    order.sort_by(|a, b| {
        a.start_seconds
            .total_cmp(&b.start_seconds)
            .then(a.end_seconds.total_cmp(&b.end_seconds))
    });
    let mut files = BTreeMap::new();
    let mut steps = Vec::new();
    let mut until = f64::NEG_INFINITY;
    for step in order {
        let mut checked = check_step(setting, answer, &found, step, &mut files);
        if step.start_seconds < until - 1e-6 {
            checked.reasons.push(reason(
                StepStatus::Unconfirmed,
                "overlap",
                "it starts before an earlier step ends, so their order is not clear",
            ));
            checked.status = checked.status.max(StepStatus::Unconfirmed);
        }
        until = until.max(step.end_seconds);
        steps.push(checked);
    }
    tie_to_time(setting, answer, &mut found, &steps);

    let spec = card_spec(setting, answer, &found, &mut steps);
    let (card, outcome) = make_card(setting, &found, &spec);
    let mut documents = Vec::new();
    for (role, sidecar) in &found.sidecars {
        let file = format!("annotations/{role}.json");
        documents.push(CheckedDocument {
            role: role.clone(),
            document_id: sidecar.document_id.clone(),
            source_sha256: sidecar.source_sha256.clone().unwrap_or_default(),
            annotations: file.clone(),
        });
        files.insert(file, pretty(sidecar));
    }
    if let Some(card) = &card {
        files.insert("card.json".into(), pretty(card));
        files.insert("card.spec.json".into(), pretty(&spec));
    }
    let keepout = setting.ground.map(Ground::describe);
    let mut notes = vec![
        "a model proposed every step and sketch; nobody has reviewed them, and the card does not run until a person approves it and releases its holds".to_string(),
        "times are seconds of the recording, only as fine as the frames that were shown".to_string(),
    ];
    match &keepout {
        None => notes.push(
            "no calibration and map were given: no sketch was compared with a keepout area".into(),
        ),
        Some(check) if check.areas.is_empty() => {
            notes.push("the map has no keepout area, so every place on it is clear".into());
        }
        Some(_) => notes.push(
            "a sketch is laid flat on the calibrated plane; what stands above the plane is seen further from the camera than it is".into(),
        ),
    }
    let report = Report {
        schema: REPORT_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        setup_sha256: setting.setup_sha256.into(),
        video_id: setting.recording.video_id.clone(),
        revision: setting.recording.revision.clone(),
        origin: answer.origin.clone(),
        documents,
        keepout,
        card: outcome,
        steps,
        notes,
    };
    files.insert("report.json".into(), pretty(&report));
    files.insert(
        "report.md".into(),
        report::markdown(setting.setup, &report).into_bytes(),
    );
    Ok(Draft {
        report,
        card,
        files,
    })
}

fn check_step(
    setting: &Setting<'_>,
    answer: &Steps,
    found: &Found,
    step: &Step,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> CheckedStep {
    use StepStatus::{Rejected, Unconfirmed, Unmapped};
    let setup = setting.setup;
    let mut reasons = Vec::new();

    let within = |frame: &RecordedFrame| {
        (step.start_seconds - 0.000_5..=step.end_seconds + 0.000_5).contains(&frame.seconds)
    };
    if !setting.recording.frames.iter().any(within) {
        reasons.push(reason(
            Unconfirmed,
            "not_shown",
            "no frame of these seconds was shown to the model",
        ));
    }

    let object = step
        .object
        .as_ref()
        .and_then(|id| setup.objects.iter().find(|object| object.id == *id));
    let destination = step
        .destination
        .as_ref()
        .and_then(|id| setup.locations.iter().find(|location| location.id == *id));
    match step.action {
        None => reasons.push(reason(
            Unmapped,
            "no_action",
            "what the person does is no action of a work card",
        )),
        Some(action) => {
            for (needed, given, known, what) in [
                (
                    action.needs_object(),
                    &step.object,
                    object.is_some(),
                    "object",
                ),
                (
                    action.needs_destination(),
                    &step.destination,
                    destination.is_some(),
                    "location",
                ),
            ] {
                match given {
                    Some(id) if !known => reasons.push(reason(
                        Unmapped,
                        &format!("unknown_{what}"),
                        format!("the setup lists no {what} {id}"),
                    )),
                    None if needed => reasons.push(reason(
                        Unmapped,
                        &format!("missing_{what}"),
                        format!("a {} step names its {what}", action.name()),
                    )),
                    _ => {}
                }
            }
        }
    }

    let mut grounds = Vec::new();
    for (index, ground) in step.grounds.iter().enumerate() {
        let id = ground_id(&step.id, index);
        let supported = found.supported(&id);
        let (status, message) = verdict(found.claims.get(&id));
        if !supported {
            reasons.push(reason(
                Unconfirmed,
                &status,
                format!("{:?} in {}: {message}", ground.quote, ground.document),
            ));
        }
        grounds.push(CheckedGround {
            document: ground.document.clone(),
            quote: ground.quote.clone(),
            status,
            message: Some(message).filter(|message| !message.is_empty()),
            annotation: supported.then(|| note_of(&id)),
        });
    }
    if grounds.is_empty() {
        reasons.push(reason(Unconfirmed, "uncited", "it quotes no document"));
    }

    let mut limits = Vec::new();
    for limit in limits_of(setup, step.action) {
        check_limit(limit, step, object, &mut limits, &mut reasons);
    }

    let mut sketch = None;
    match (&step.sketch, step.action) {
        (None, Some(action)) if action.needs_object() => reasons.push(reason(
            Unconfirmed,
            "no_sketch",
            "it touches something, but no frame shows where",
        )),
        (None, _) => {}
        (Some(drawn), action) => {
            let frame = setting
                .recording
                .at(drawn.frame_seconds)
                .map(|index| &setting.recording.frames[index])
                .filter(|frame| within(frame));
            match frame {
                None => reasons.push(reason(
                    Unconfirmed,
                    "sketch_not_shown",
                    format!(
                        "no frame of the step was shown at {} s, so its sketch was not drawn",
                        drawn.frame_seconds
                    ),
                )),
                Some(frame) => match make_sketch(setting, answer, step, drawn, frame) {
                    Err(why) => {
                        reasons.push(reason(Unconfirmed, "invalid_sketch", why));
                    }
                    Ok(made) => {
                        let place = setting.ground.map(|ground| ground.place(&made));
                        if let Some(place) = &place {
                            match place.status {
                                PlaceStatus::Keepout => reasons.push(reason(
                                    Rejected,
                                    "keepout",
                                    format!(
                                        "its sketch reaches the keepout area {}",
                                        place.keepouts.join(", ")
                                    ),
                                )),
                                PlaceStatus::NotChecked => reasons.push(reason(
                                    Unconfirmed,
                                    "place_not_checked",
                                    place.why.clone().unwrap_or_default(),
                                )),
                                PlaceStatus::Clear => {}
                            }
                        }
                        let complete = match action {
                            Some(Action::Pick) => drawn.object_box.is_some(),
                            Some(Action::Place | Action::Move) => {
                                drawn.destination_box.is_some() || drawn.arrow.is_some()
                            }
                            _ => true,
                        };
                        if !complete {
                            reasons.push(reason(
                                Unconfirmed,
                                "incomplete_sketch",
                                "its sketch does not show where the robot would reach",
                            ));
                        }
                        sketch = Some((made, frame, place));
                    }
                },
            }
        }
    }

    let status = reasons
        .iter()
        .map(|reason| reason.status)
        .max()
        .unwrap_or(StepStatus::Drafted);
    let sketch = sketch.and_then(|(mut made, frame, place)| {
        if status == Rejected {
            made.review = action_sketch::Review {
                status: action_sketch::ReviewStatus::Rejected,
                by: Some("docsvg demonstration".into()),
                at: None,
                plan_revision: Some(made.plan_revision),
                content_hash: Some(action_sketch::content_hash(&made)),
                note: Some(
                    reasons
                        .iter()
                        .filter(|reason| reason.status == Rejected)
                        .map(|reason| reason.message.as_str())
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
            };
        }
        write_sketch(step, &made, frame, place, files)
    });
    CheckedStep {
        id: step.id.clone(),
        text: step.text.clone(),
        start_seconds: step.start_seconds,
        end_seconds: step.end_seconds,
        action: step.action,
        object: step.object.clone(),
        destination: step.destination.clone(),
        confidence: step.confidence,
        status,
        reasons,
        grounds,
        limits,
        sketch,
        holds: Vec::new(),
    }
}

fn limits_of(setup: &Setup, action: Option<Action>) -> impl Iterator<Item = &Limit> {
    setup.limits.iter().filter(move |limit| {
        action.is_some_and(|action| limit.actions.is_empty() || limit.actions.contains(&action))
    })
}

/// Lays every value the step has for a limit against it.
fn check_limit(
    limit: &Limit,
    step: &Step,
    object: Option<&super::SetupObject>,
    limits: &mut Vec<CheckedLimit>,
    reasons: &mut Vec<Reason>,
) {
    let mut values: Vec<(&str, Quantity)> = Vec::new();
    if limit.parameter == DURATION {
        values.push((
            "recording",
            Quantity {
                value: units::round(step.end_seconds - step.start_seconds),
                unit: "s".into(),
            },
        ));
    }
    if let Some(property) = object.and_then(|object| object.properties.get(&limit.parameter)) {
        values.push((
            "property",
            Quantity {
                value: property.value,
                unit: property.unit.clone(),
            },
        ));
    }
    if let Some(parameter) = step.parameters.iter().find(|p| p.name == limit.parameter) {
        values.push((
            "parameter",
            Quantity {
                value: parameter.value,
                unit: parameter.unit.clone(),
            },
        ));
    }
    if values.is_empty() {
        reasons.push(reason(
            StepStatus::Unconfirmed,
            "limit_not_checked",
            format!("{}: nothing gives the step's {}", limit.id, limit.parameter),
        ));
        limits.push(CheckedLimit {
            limit: limit.id.clone(),
            from: None,
            value: None,
            status: "not_checked".into(),
        });
    }
    for (from, value) in values {
        let status = match units::convert(value.value, &value.unit, &limit.unit) {
            Err(why) => {
                reasons.push(reason(
                    StepStatus::Unconfirmed,
                    "limit_not_checked",
                    format!("{}: {why}", limit.id),
                ));
                "not_checked"
            }
            Ok(converted) => {
                let slack = 1e-9 * limit.value.abs().max(1.0);
                let (within, words) = match limit.op {
                    LimitOp::AtMost => (converted <= limit.value + slack, "at most"),
                    LimitOp::AtLeast => (converted >= limit.value - slack, "at least"),
                };
                if within {
                    "within"
                } else {
                    reasons.push(reason(
                        StepStatus::Rejected,
                        "limit_broken",
                        format!(
                            "{}: the {} is {} ({from}), and {:?} of the {} document allows {words} {} {}",
                            limit.id,
                            limit.parameter,
                            value.display(),
                            limit.source.quote,
                            limit.source.document,
                            units::format_number(limit.value),
                            limit.unit
                        ),
                    ));
                    "broken"
                }
            }
        };
        limits.push(CheckedLimit {
            limit: limit.id.clone(),
            from: Some(from.into()),
            value: Some(value),
            status: status.into(),
        });
    }
}

/// A second of the recording as a time in the recording's own clock, which
/// starts at 1970 and is never compared with another.
fn clock(seconds: f64) -> Option<String> {
    let micros = (seconds * 1e6).round();
    (micros.abs() < 1e17)
        .then(|| chrono::DateTime::from_timestamp_micros(micros as i64))
        .flatten()
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
}

/// The model's boxes and arrow as an action sketch on the frame.
fn make_sketch(
    setting: &Setting<'_>,
    answer: &Steps,
    step: &Step,
    drawn: &StepSketch,
    frame: &RecordedFrame,
) -> Result<RobotSketch, String> {
    let setup = setting.setup;
    let [width, height] = frame.size.map(f64::from);
    let point = |[x, y]: [f64; 2]| {
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
            .then(|| [units::round(x * width), units::round(y * height)])
            .ok_or_else(|| format!("({x}, {y}) is not a place in the frame, from 0 to 1"))
    };
    let area = |[left, top, right, bottom]: [f64; 4]| -> Result<[f64; 4], String> {
        if !(left < right && top < bottom) {
            return Err(format!(
                "[{left}, {top}, {right}, {bottom}] is not left, top, right, bottom"
            ));
        }
        let ([x0, y0], [x1, y1]) = (point([left, top])?, point([right, bottom])?);
        Ok([x0, y0, x1, y1])
    };
    let label = |id: &Option<String>| {
        id.as_ref()
            .map(|id| id.chars().take(64).collect::<String>())
    };
    let mut primitives = Vec::new();
    for (id, given, name) in [
        ("object", drawn.object_box, &step.object),
        ("destination", drawn.destination_box, &step.destination),
    ] {
        if let Some(given) = given {
            let mut primitive = Primitive::boxed(id, area(given)?);
            primitive.label = label(name);
            primitives.push(primitive);
        }
    }
    if let Some(arrow) = &drawn.arrow {
        let mut primitive = Primitive::new("move", PrimitiveKind::TranslationArrow);
        primitive.from = Some(point(arrow.from)?);
        primitive.to = Some(point(arrow.to)?);
        primitives.push(primitive);
    }
    for primitive in &mut primitives {
        primitive.origin = Some(PrimitiveOrigin::Model);
    }
    let named = |id: &str| {
        primitives
            .iter()
            .any(|primitive| primitive.id == id)
            .then(|| id.to_string())
    };
    let (target, goal) = (named("object"), named("destination"));
    let relations = match (&target, &goal) {
        (Some(from), Some(to)) if step.action.is_some_and(Action::needs_destination) => {
            vec![Relation {
                id: "object-to-destination".into(),
                kind: RelationKind::MoveTo,
                from: from.clone(),
                to: to.clone(),
            }]
        }
        _ => Vec::new(),
    };
    let calibration = setting.ground.map(Ground::calibration);
    let FindingsOrigin { model, run_id, .. } = answer.origin.clone();
    let observation = format!("frame-{}", &frame.sha256[..16]);
    let sketch = RobotSketch {
        format: action_sketch::FORMAT.into(),
        schema_version: action_sketch::SCHEMA_VERSION.into(),
        session_id: setting.recording.video_id.clone(),
        task_id: setup.card_id.clone(),
        step_id: Some(step.id.clone()),
        sketch_id: format!("sketch-{}", step.id),
        plan_revision: 1,
        reference_observation_id: observation.clone(),
        source: SourceRef {
            kind: SourceKind::CameraFrame,
            content_hash: format!("sha256:{}", frame.sha256),
            file_name: Some(format!("{}.png", step.id)),
            document_id: None,
            page_id: None,
            display_revision: None,
        },
        observation: ObservationRef {
            id: observation,
            camera_id: Some(setup.camera_id.clone()),
            frame_id: None,
            captured_at: clock(frame.seconds).ok_or("the frame has no usable time")?,
            received_at: None,
            clock_domain: format!("seconds-of-{}", setting.recording.video_id),
            clock_status: ClockStatus::Unsynced,
            sequence: None,
            width,
            height,
            calibration_id: calibration.map(|c| c.calibration_id.clone()),
            calibration_revision: calibration.map(|c| RevisionLabel::Text(c.revision.clone())),
        },
        display: DisplayState {
            display_asset_revision: 1,
            viewport_revision: 1,
            image_to_view: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            steps: Vec::new(),
            view_width: Some(width),
            view_height: Some(height),
            viewport: None,
        },
        space: Space {
            kind: SpaceKind::ImagePixel,
            origin: SpaceOrigin::TopLeft,
            unit: None,
        },
        primitives,
        relations,
        intent: step.action.map(|action| Intent {
            operation: action.name().into(),
            target_ref: target,
            destination_ref: goal,
            resolution: IntentResolution::ImageOnly,
            instruction: Some(step.text.clone()),
            rationale: None,
        }),
        provenance: Provenance {
            kind: ProvenanceKind::ModelProposed,
            parent_revision: None,
            actor: None,
            model,
            run_id,
            patch_id: None,
            at: None,
        },
        review: Default::default(),
        times: Times::default(),
    };
    let report = action_sketch::validate(&sketch, &Default::default());
    if report.is_valid() {
        Ok(sketch)
    } else {
        Err(report
            .issues
            .iter()
            .filter(|issue| issue.is_error())
            .map(|issue| issue.message.as_str())
            .collect::<Vec<_>>()
            .join("; "))
    }
}

fn write_sketch(
    step: &Step,
    sketch: &RobotSketch,
    frame: &RecordedFrame,
    place: Option<super::place::Place>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Option<DraftedSketch> {
    use base64::Engine;
    let background = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&frame.png)
    );
    let drawn = action_sketch::render(
        sketch,
        &DisplayProfile {
            background: Some(background),
            ..Default::default()
        },
    )
    .ok()?;
    let file = format!("sketches/{}.json", step.id);
    let overlay = format!("sketches/{}.svg", step.id);
    files.insert(file.clone(), sketch.to_json().ok()?.into_bytes());
    files.insert(overlay.clone(), drawn.svg.into_bytes());
    files.insert(format!("sketches/{}.png", step.id), frame.png.clone());
    let (status, keepouts) = place.map_or((PlaceStatus::NotChecked, Vec::new()), |place| {
        (place.status, place.keepouts)
    });
    Some(DraftedSketch {
        file,
        overlay,
        frame_seconds: frame.seconds,
        frame_sha256: frame.sha256.clone(),
        content_hash: action_sketch::content_hash(sketch),
        review: sketch.review.status.name().into(),
        place: status,
        keepouts,
    })
}

/// Gives the annotation of every quote its step's seconds, and adds one per
/// step where the documents show its destination or object.
fn tie_to_time(setting: &Setting<'_>, answer: &Steps, found: &mut Found, steps: &[CheckedStep]) {
    for step in steps {
        let evidence = report::seconds(setting.recording, step);
        let value = json!({
            "step": step.id,
            "status": step.status,
            "action": step.action,
            "reasons": step.reasons.iter().map(|r| &r.code).collect::<Vec<_>>(),
            "sketch": step.sketch.as_ref().map(|sketch| &sketch.file),
        });
        for ground in &step.grounds {
            let note = found
                .sidecars
                .get_mut(&ground.document)
                .zip(ground.annotation.as_ref())
                .and_then(|(set, id)| set.annotations.iter_mut().find(|note| note.id == *id));
            if let Some(note) = note {
                note.origin.confidence = step.confidence;
                note.origin.evidence.clone_from(&evidence);
                note.body.value = Some(value.clone());
            }
        }
        let setup = setting.setup;
        let place = setup
            .locations
            .iter()
            .position(|l| step.destination.as_ref() == Some(&l.id))
            .and_then(|n| {
                Some((
                    format!("location-{}", n + 1),
                    setup.locations[n].source.as_ref()?,
                ))
            })
            .or_else(|| {
                let n = setup
                    .objects
                    .iter()
                    .position(|o| step.object.as_ref() == Some(&o.id))?;
                Some((
                    format!("object-{}", n + 1),
                    setup.objects[n].source.as_ref()?,
                ))
            });
        let Some((claim, source)) = place else {
            continue;
        };
        let Some(set) = found.sidecars.get_mut(&source.document) else {
            continue;
        };
        let Some(there) = set.get(&note_of(&claim)).cloned() else {
            continue;
        };
        let mut origin = Origin::ai("", "", "");
        origin.provider.clone_from(&answer.origin.provider);
        origin.model.clone_from(&answer.origin.model);
        origin.run_id.clone_from(&answer.origin.run_id);
        origin
            .prompt_version
            .clone_from(&answer.origin.prompt_version);
        origin.confidence = step.confidence;
        origin.evidence = evidence;
        let mut note = Annotation {
            id: format!("time-of-{}", step.id),
            origin,
            ..there
        };
        note.body.kind = "comment".into();
        note.body.label = Some(step.status.name().into());
        note.body.comment = Some(step.text.clone());
        note.body.value = Some(value);
        set.annotations.push(note);
        set.revision += 1;
    }
}

/// The card's spec: every step that is on it, in the order it was shown,
/// with a hold for whatever a person has to look at first.
fn card_spec(
    setting: &Setting<'_>,
    answer: &Steps,
    found: &Found,
    steps: &mut [CheckedStep],
) -> CardSpec {
    let setup = setting.setup;
    let sourced = |source: &Option<Source>, id: String| source.is_some().then_some(id);
    let object_evidence = |index: usize| -> Vec<String> {
        let object = &setup.objects[index];
        let id = format!("object-{}", index + 1);
        sourced(&object.source, id.clone())
            .into_iter()
            .chain(
                object
                    .properties
                    .iter()
                    .filter_map(|(name, p)| sourced(&p.source, format!("{id}-{name}"))),
            )
            .collect()
    };
    let location_evidence = |index: usize| -> Vec<String> {
        sourced(
            &setup.locations[index].source,
            format!("location-{}", index + 1),
        )
        .into_iter()
        .collect()
    };
    let mut evidence: Vec<(String, String)> = sources(setup)
        .into_iter()
        .map(|one| (one.id, one.source.document))
        .collect();
    let mut holds: Vec<SafetyHold> = Vec::new();
    let mut gaps: Vec<String> = Vec::new();
    let mut made: Vec<WorkStep> = Vec::new();
    let mut times = serde_json::Map::new();
    let hold = |id: &str, description: String| SafetyHold {
        hold_id: id.into(),
        description: plain(&description),
        release_role: plain(&setup.release_role),
        evidence: Vec::new(),
    };
    for checked in steps.iter_mut() {
        let words = checked
            .reasons
            .iter()
            .map(|reason| reason.message.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        let (Some(action), Some(step)) = (
            checked.action.filter(|_| checked.status.on_card()),
            answer.steps.iter().find(|step| step.id == checked.id),
        ) else {
            let id = format!("gap-{}", checked.id);
            holds.push(hold(
                &id,
                format!(
                    "Step {} ({}) was left out before this one: {words}",
                    checked.id, checked.text
                ),
            ));
            gaps.push(id);
            continue;
        };
        checked.holds.clone_from(&gaps);
        if checked.status == StepStatus::Unconfirmed {
            let id = format!("confirm-{}", checked.id);
            holds.push(hold(&id, format!("Step {}: {words}", checked.id)));
            checked.holds.push(id);
        }
        if setting.ground.is_none() && action.needs_object() {
            if !holds.iter().any(|hold| hold.hold_id == KEEPOUT_HOLD) {
                holds.push(hold(
                    KEEPOUT_HOLD,
                    "No place of this card was compared with a keepout area".into(),
                ));
            }
            checked.holds.push(KEEPOUT_HOLD.into());
        }
        let mut rests: Vec<String> = Vec::new();
        for (index, ground) in step.grounds.iter().enumerate() {
            let id = ground_id(&step.id, index);
            if found.supported(&id) {
                evidence.push((id.clone(), ground.document.clone()));
                rests.push(id);
            }
        }
        if let Some(index) = setup
            .objects
            .iter()
            .position(|object| step.object.as_ref() == Some(&object.id))
        {
            rests.extend(object_evidence(index));
        }
        if let Some(index) = setup
            .locations
            .iter()
            .position(|location| step.destination.as_ref() == Some(&location.id))
        {
            rests.extend(location_evidence(index));
        }
        for limit in limits_of(setup, step.action) {
            if let Some(index) = setup.limits.iter().position(|one| one.id == limit.id) {
                rests.push(format!("limit-{}", index + 1));
            }
        }
        times.insert(
            step.id.clone(),
            json!({
                "startSeconds": step.start_seconds,
                "endSeconds": step.end_seconds,
                "sketch": checked.sketch.as_ref().map(|sketch| json!({
                    "file": sketch.file,
                    "contentHash": sketch.content_hash,
                })),
            }),
        );
        let expected = match (&step.object, &step.destination) {
            (Some(object), Some(location)) if action.needs_destination() => vec![ExpectedResult {
                result_id: format!("{}-done", step.id),
                description: plain(&format!("{object} is at {location}")),
                check: Check::ObjectAt {
                    object: object.clone(),
                    location: location.clone(),
                },
            }],
            _ => Vec::new(),
        };
        made.push(WorkStep {
            step_id: step.id.clone(),
            action,
            description: plain(&step.text),
            object: step.object.clone(),
            destination: step.destination.clone(),
            parameters: step
                .parameters
                .iter()
                .map(|parameter| {
                    let value = TypedValue::Quantity {
                        value: parameter.value,
                        unit: plain(&parameter.unit),
                    };
                    (
                        parameter.name.clone(),
                        Parameter {
                            value: Some(value),
                            evidence: None,
                        },
                    )
                })
                .collect(),
            evidence: rests,
            requires: Vec::new(),
            after: made
                .last()
                .map(|before| before.step_id.clone())
                .into_iter()
                .collect(),
            preconditions: Vec::new(),
            holds: checked.holds.clone(),
            expected,
        });
    }
    CardSpec {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        kind: SPEC_KIND.into(),
        card_id: setup.card_id.clone(),
        revision: 1,
        title: setup.title.clone(),
        description: setup.description.clone(),
        recipe: None,
        documents: setup
            .documents
            .iter()
            .map(|document| SpecDocument {
                role: document.role.clone(),
                document_id: document.document_id.clone(),
                title: document.title.clone(),
            })
            .collect(),
        evidence: evidence
            .into_iter()
            .map(|(id, document)| EvidenceSpec {
                step: None,
                annotation: Some(AnnotationRef {
                    document,
                    annotation_id: note_of(&id),
                }),
                evidence_id: id,
            })
            .collect(),
        objects: setup
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| CardObject {
                object_id: object.id.clone(),
                label: plain(&object.label),
                kind: plain(&object.kind),
                equipment_tag: None,
                evidence: object_evidence(index),
                pose: None,
            })
            .collect(),
        locations: setup
            .locations
            .iter()
            .enumerate()
            .map(|(index, location)| CardLocation {
                location_id: location.id.clone(),
                label: plain(&location.label),
                evidence: location_evidence(index),
                pose: None,
            })
            .collect(),
        preconditions: Vec::new(),
        // The gap after the last step holds nothing.
        safety_holds: holds
            .into_iter()
            .filter(|hold| made.iter().any(|step| step.holds.contains(&hold.hold_id)))
            .collect(),
        steps: made,
        extensions: Some(json!({
            "demonstration": {
                "setupSha256": setting.setup_sha256,
                "videoId": setting.recording.video_id,
                "revision": setting.recording.revision,
                "steps": times,
            }
        })),
    }
}

fn make_card(
    setting: &Setting<'_>,
    found: &Found,
    spec: &CardSpec,
) -> (Option<WorkCard>, CardOutcome) {
    let none = |status: &str, problems| {
        (
            None,
            CardOutcome {
                status: status.into(),
                file: None,
                digest: None,
                problems,
            },
        )
    };
    if spec.steps.is_empty() {
        return none("no_step", Vec::new());
    }
    let documents: Vec<SourceDocument<'_>> = setting
        .documents
        .iter()
        .map(|document| SourceDocument {
            annotations: found.sidecars.get(document.role),
            ..*document
        })
        .collect();
    let generated = workcard::generate(spec, None, &documents);
    let card = match (generated.status, generated.card) {
        (GenerationStatus::Generated, Some(card)) => card,
        _ => {
            let problems = generated
                .reasons
                .into_iter()
                .chain(
                    generated
                        .issues
                        .into_iter()
                        .filter(|issue| issue.is_error())
                        .map(|issue| issue.message),
                )
                .collect();
            return none("inconsistent", problems);
        }
    };
    let current: Vec<CurrentDocument<'_>> = setting
        .documents
        .iter()
        .map(|document| CurrentDocument {
            role: document.role,
            manifest: document.manifest,
            indexes: document.indexes,
        })
        .collect();
    let validation = workcard::validate(
        &card,
        &ValidateOptions {
            documents: &current,
            recipe: None,
            adapter: None,
        },
    );
    let problems = validation
        .evidence
        .iter()
        .filter(|check| check.status != EvidenceStatus::Resolved)
        .map(|check| {
            format!(
                "{} is {} when it is looked up again, so the card cannot be approved: {}",
                check.evidence_id,
                check.status.name(),
                check.note.as_deref().unwrap_or("")
            )
        })
        .collect();
    let outcome = CardOutcome {
        status: "draft".into(),
        file: Some("card.json".into()),
        digest: Some(card.digest()),
        problems,
    };
    (Some(card), outcome)
}
