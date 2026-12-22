//! Approval decks (稟議): a model writes only each page's visual spec,
//! docsvg measures it, sends back what to fix, and finishes an editable
//! PowerPoint.
//!
//! A [`Deck`] lists the pages (purpose, current state, proposal, cost,
//! effect, risk, approval items), the data fields the numbers come from and
//! the company look. For each page, [`compose_deck`] asks a
//! [`SpecProvider`](crate::visual_spec::SpecProvider) — the app's model, or [`RecordedAnswers`] offline — for
//! a [visual spec](crate::visual_spec) and checks the answer:
//!
//! - **numbers from the data only**: text the model wrote that holds a
//!   number, date or amount of its own (see [`number_literals`] for exactly
//!   what counts) is sent back; values are `{{field}}` bindings filled from
//!   the data as a [production template](crate::templates) fills them, with
//!   every value's source in the report;
//! - **the drawing**: text that runs out of its box or is cut, characters
//!   no installed font draws, pictures that cannot be read;
//! - **the geometry**, measured with the [workspace](crate::workspace)
//!   queries: boxes that partly overlap, text and pictures inside the
//!   margin, edges almost but not lined up.
//!
//! A refused answer goes back through the same retry loop as
//! [`crate::visual_spec::generate`], with each finding's hint as what to do
//! and the page drawn as a PNG ([`ProviderRequest::rendered_png`](crate::visual_spec::ProviderRequest::rendered_png)). When
//! every page passes, the pages are written as SVG, PNG and sidecars, and
//! the deck as one PPTX rebuilt as shapes, text boxes and tables
//! PowerPoint edits (`reverse --editable`) and one PDF. The [`DeckReport`]
//! separates what stayed editable from what became a picture and lists
//! what the files do not do ([`KNOWN_LIMITS`]), such as PowerPoint
//! connectors not being glued to their shapes.
//!
//! [`page_request`] and [`check_page`] give the same request and checks one
//! answer at a time, for an app that calls its model itself;
//! [`extract_style`] reads colours and fonts out of a company slide
//! converted to SVG, so only those values need to leave.
//!
//! [`revise_deck`] applies accepted remarks to a finished deck: the model
//! answers with changes to the elements a remark names, every other element
//! and page is shown to be as it was, and a change record ties each remark
//! to its change and to who accepted it.
//!
//! The core never calls a model and runs offline: the same deck, data and
//! answers give the same files, report included.

mod check;
mod kinds;
mod literals;
mod model;
mod remarks;
mod revise;
mod run;
mod style;

pub use check::{Example, MAX_EXAMPLE_BYTES, MAX_GEOMETRY_FINDINGS, UsedValue};
pub use kinds::{guidance, starter};
pub use literals::number_literals;
pub use model::{
    BUILT_IN_FIELDS, DECK_VERSION, DEFAULT_ALIGN_TOLERANCE, DEFAULT_CANVAS, DEFAULT_MARGIN, Deck,
    DeckPage, PageKind, RecordedAnswers,
};
pub use remarks::{
    AnnotationRequests, LeftAnnotation, applied_annotations, requests_from_annotations,
};
pub use revise::{
    ElementChange, MAX_REVISION_REQUESTS, PageRevision, REVISION_FILE, REVISION_FORMAT,
    REVISION_LIMITS, REVISION_SCHEMA, REVISION_TEXT_FILE, REVISION_VERSION, RequestOutcome,
    Revision, RevisionReport, RevisionRequest, check_revision, revise_deck, revision_request,
};
pub use run::{
    Attempt, DeckOptions, DeckOutput, DeckReport, Drawing, EditableParts, KNOWN_LIMITS, PageCheck,
    PageReport, PictureParts, REPORT_FILE, REPORT_FORMAT, REPORT_VERSION, check_page, compose_deck,
    compose_deck_files, page_request, read_deck_data, read_deck_files,
};
pub use style::{ColorUse, FontUse, StyleSample, extract_style};

/// The JSON Schema of deck version 1.0.
pub const SCHEMA: &str = include_str!("../../schemas/deck-1.0.schema.json");
