//! Robot work cards (RFC #315): evidence from as-built drawings and
//! procedures, connected to the steps a robot would carry out.
//!
//! A [`WorkCard`] is JSON: the task, the objects and locations it handles,
//! preconditions, safety holds, steps with their order, parameters,
//! capabilities and expected results, a person's review and sign-off, and
//! for every step the [`SourceEvidence`] it rests on (document id, source
//! SHA-256, display revision, page, SDK selectors and annotation ids, the
//! quoted text and the typed value with its unit). The pieces, in the
//! order a client uses them:
//!
//! 1. [`generate()`]: a [`CardSpec`] filled from documents, the evidence
//!    found by an inspection recipe ([`crate::sdk::recipe`]) or an
//!    annotation sidecar ([`crate::sdk::annotation`]). Missing or ambiguous
//!    evidence generates nothing.
//! 2. [`validate()`]: the card's own consistency (references, the same name
//!    for two objects, goals that contradict each other, cycles in the step
//!    order), every piece of evidence resolved again on the documents as
//!    they are now (resolved, orphaned, ambiguous, changed; a card made on
//!    another revision is stale and blocked, never re-pointed), the review
//!    and the capabilities of an adapter.
//! 3. [`review()`] and [`sign_off`]: approval bound to the card's digest and
//!    to a current validation; holds released by the role named.
//! 4. [`render`]: the printable card (SVG and PDF through the production
//!    templates, [`crate::templates`]) with an evidence crop per step,
//!    outlined by the SDK overlay, and a bundle of the JSON and its files.
//! 5. [`execute`]: the adapter boundary. [`evaluate()`] decides expected
//!    results on a fixed observation; [`run()`] sends steps to a
//!    [`RobotAdapter`] with operation ids that stay the same across resends
//!    and resumes. Only [`FakeAdapter`] ships: no robot, simulator or model
//!    is driven by this crate.
//!
//! The JSON Schema is `schemas/1.0/work-card.schema.json`.

pub mod execute;
pub mod generate;
pub mod model;
pub mod render;
pub mod review;
pub mod validate;

pub use execute::{
    AdapterCapabilities, AdapterKind, AdapterReport, CheckOutcome, CheckStatus, Evaluation,
    FakeAdapter, FakeScript, ObservationSet, ObservedObject, RobotAdapter, RunOptions, StepRequest,
    StepResult, StepRunStatus, WorkRun, WorkRunStatus, evaluate, operation_id, run,
};
pub use generate::{GenerationReport, GenerationStatus, SourceDocument, generate};
pub use model::{Action, CardSpec, Check, ReviewState, SourceEvidence, WorkCard, WorkStep};
pub use render::{
    Bundle, RenderDocument, RenderedCard, card_from_svg, export_bundle, load_bundle, render_card,
};
pub use review::{Decision, ReviewAction, review, sign_off};
pub use validate::{
    CardStatus, CardValidation, CurrentDocument, EvidenceStatus, ValidateOptions, validate,
    validate_value,
};
