//! Anchors and annotations: a model-independent, headless SDK for pointing
//! at parts of a converted document, annotating them by hand or by model,
//! and checking those annotations without any model.
//!
//! The pieces, in the order a client uses them:
//!
//! 1. [`manifest`]: [`index_path`] or [`index_bytes`] converts a document
//!    and returns a [`DocumentManifest`] (source hash, converter version
//!    and options digest, page sizes, `viewBox`es, the matrices between
//!    coordinate spaces, warnings, what source references exist) and one
//!    [`ElementIndex`] per page (stable element ids, parents, paint order,
//!    roles, source ids, page-space boxes, text). Both come from the same
//!    [`crate::ir::Page`] the SVG is written from.
//! 2. [`selector`] and [`annotation`]: the JSON contract. An
//!    [`Annotation`] targets one page with one or more [`Selector`]s
//!    (element, source id, rectangle, polygon, polyline, quad, point, text
//!    quote, text position, several regions; experimental time and layer),
//!    and records its [`Origin`] (manual, model, imported, rule) and
//!    [`Review`]. An [`AnnotationSet`] is the sidecar file.
//! 3. [`annotation::validate`], [`resolve::resolve`], [`resolve::hit_test`],
//!    [`resolve::reanchor`]: deterministic checks that need no model.
//!    Re-anchoring to a new revision answers resolved, orphaned or
//!    ambiguous; it does not guess.
//! 4. [`overlay`] and [`export`]: a safe overlay SVG, and JSON Lines, W3C
//!    Web Annotation, COCO and YOLO exports that say what they lose.
//!
//! 5. [`session`]: a document opened for a host with the permissions it
//!    grants, typed commands applied by a deterministic reducer, and events
//!    for the host; source, display and annotation revisions kept apart.
//!
//! [`recipe`] keeps a procedure demonstrated on one document (find,
//! extract, compare, annotate) as typed JSON and runs it deterministically
//! on other documents of the same family: validate, plan or dry-run, then
//! apply its proposals under the caller's permissions.
//!
//! [`grounding`] (native builds only) checks a model's answer about a
//! document claim by claim: each citation's page, quote, elements and box
//! are resolved on the revision at hand, and evidence that is not there is
//! dropped with its reason.
//!
//! [`compare`] (native builds only) matches the annotations and grounded
//! answers of several models by place on one revision and sorts them into
//! agree, disagree, only in some inputs, unresolved and set apart (another
//! revision); only the disagreements and one-sided findings go to a
//! session's review queue, and nothing is decided by majority.
//!
//! [`remarks`] (native builds only) turns a model's remarks from a meeting
//! recording into annotations: the page is decided by comparing the
//! recording's frames with the pages' drawings, the place by finding the
//! quote, and what neither confirms is kept apart with the reason.
//!
//! [`media`] (experimental, native builds only) anchors to moments and
//! layers of SVG that moves and plays sound as code.
//!
//! Coordinates are page points from the top-left corner, y down, unless a
//! selector names another [`CoordinateSpace`]; `docs/SDK_ANCHORS_ADR.md`
//! explains the spaces, the identities and what this SDK is not responsible
//! for, and `docs/SDK_SESSIONS_ADR.md` the session contract. The JSON
//! Schemas are in `schemas/1.0/`.

pub mod annotation;
#[cfg(not(target_arch = "wasm32"))]
pub mod bench;
#[cfg(not(target_arch = "wasm32"))]
pub mod compare;
pub mod export;
pub mod geometry;
#[cfg(not(target_arch = "wasm32"))]
pub mod grounding;
pub mod json;
pub mod locator;
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod media;
pub mod overlay;
pub mod recipe;
#[cfg(not(target_arch = "wasm32"))]
pub mod remarks;
pub mod resolve;
pub mod selector;
pub mod session;

/// The version of the manifest, element index, selector and annotation
/// schemas this crate writes and reads.
pub const SCHEMA_VERSION: &str = "1.0";

pub use annotation::{
    Annotation, AnnotationSet, Body, MergeReport, Origin, OriginType, Review, ReviewStatus, Target,
    ValidationReport, merge_candidates, validate, validate_set,
};
pub use export::{Export, ExportFormat, export};
pub use geometry::{CoordinateSpace, Point, Rect, Viewport, page_to_space, space_to_page};
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::index_path;
pub use manifest::{
    DocumentIndexer, DocumentManifest, ElementEntry, ElementIndex, IndexOptions, IndexedDocument,
    PageManifest, SourceDescription, index_bytes, index_pages,
};
pub use overlay::{OverlayOptions, compose, render_overlay};
pub use resolve::{
    AnnotationResolution, Hit, HitTestOptions, ReanchorResult, ResolutionStatus, hit_test,
    query_region, reanchor, reanchor_all, resolve, resolve_all,
};
pub use selector::Selector;
pub use session::{
    AccessLevel, Command, DocumentSession, Event, OpenOptions, Outcome, Permissions,
    SessionDocument, display_revision,
};
