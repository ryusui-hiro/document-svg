//! One-page explanatory diagrams from a versioned spec, drawn into SVG and
//! exported to PNG, PDF and PPTX through the same writers as every other
//! input.
//!
//! A [`VisualSpec`] keeps a diagram's content (elements), the meaning of its
//! links (relations), its pictures (assets) and its layout (placement) apart,
//! so a label, the theme or a new element can be changed once with
//! [`apply_changes`] and every output drawn again. The JSON Schema is
//! [`SCHEMA`] (`schemas/visual-spec-1.0.schema.json` in the repository).
//!
//! [`compose`] checks the spec, lays it out and compiles it into the page
//! model ([`crate::ir::Page`]) that the SVG writer draws, with a [`Sidecar`]
//! that keeps the ids, relations, connector ends and input data the drawing
//! cannot carry. It runs in the browser build too. On native targets,
//! `export` writes PNG, PDF and PPTX from that SVG through
//! [`crate::svg_to_document`] and reports, per format, what stayed editable
//! text and shapes, what became a picture, how connectors came out, and what
//! is not supported — and which text the installed fonts cannot draw or does
//! not fit.
//!
//! The core never calls a model. [`SpecProvider`] is the seam an app puts
//! its model behind; [`generate`] validates what comes back and returns the
//! findings for another attempt; [`FakeProvider`] answers from a list.
//!
//! ```
//! use document_svg::visual_spec::{compose, ComposeOptions, InlineAssetsOnly, parse_spec};
//! let spec = parse_spec(r#"{
//!   "version": "1.0", "canvas": {"width": 400, "height": 200},
//!   "elements": [
//!     {"id": "a", "type": "shape", "text": "Web"},
//!     {"id": "b", "type": "shape", "text": "データベース"},
//!     {"id": "ab", "type": "connector", "from": "a", "to": "b"}
//!   ],
//!   "placement": {"a": {"x": 20, "y": 60}, "b": {"x": 260, "y": 60}}
//! }"#).unwrap();
//! let composition = compose(&spec, &InlineAssetsOnly, &ComposeOptions::default()).unwrap();
//! assert!(composition.svg.contains(r#"id="ab""#));
//! assert_eq!(composition.sidecar.elements[2].from.as_deref(), Some("a"));
//! ```

mod assets;
mod change;
mod compile;
#[cfg(not(target_arch = "wasm32"))]
mod export;
mod layout;
mod model;
mod provider;
mod theme;
mod validate;

#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use serde::Serialize;

#[cfg(not(target_arch = "wasm32"))]
pub use assets::FolderAssets;
pub use assets::{AssetResolver, InlineAssetsOnly, MAX_ASSET_BYTES};
pub use change::{Change, apply_changes, parse_changes};
pub use compile::{
    SIDECAR_FORMAT, SOURCE_FORMAT, Sidecar, SidecarAsset, SidecarCanvas, SidecarElement,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use export::check_text;
#[cfg(not(target_arch = "wasm32"))]
pub use export::{
    EditableCounts, ExportOptions, ExportReport, MissingGlyphs, OutputFormat, OutputReport,
    TextFinding, TextReport, compose_files, compose_spec_files, export,
};
pub use layout::Frame;
pub use model::{
    Align, Arrow, Asset, Canvas, Direction, Element, ElementKind, Endpoint, FontWeight,
    GroupLayout, ImageFit, Meta, Overflow, Placement, Relation, Routing, SPEC_VERSION, ShapeKind,
    Side, Style, Theme, ThemePreset, Units, VerticalAlign, VisualSpec,
};
pub use provider::{
    FakeProvider, GenerateFailure, GenerateOptions, Generated, ProviderRequest, SpecProvider,
    generate,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use provider::{Verdict, attempt_loop};
pub use theme::COLOR_NAMES;
pub use validate::{
    Diagnostic, MAX_CANVAS_POINTS, MAX_COORDINATE_POINTS, MAX_DEPTH, MAX_ELEMENTS, MAX_TEXT_CHARS,
    Rejected, Severity, has_errors, parse_spec, valid_id, validate_structure,
};

/// The JSON Schema of spec version 1.0.
pub const SCHEMA: &str = include_str!("../../schemas/visual-spec-1.0.schema.json");

#[derive(Clone, Copy, Debug)]
pub struct ComposeOptions {
    /// Draw a marked placeholder for a picture that cannot be loaded and
    /// report it, instead of refusing the spec.
    pub allow_missing_assets: bool,
    /// Decimal places of coordinates in the SVG.
    pub precision: usize,
    /// Write the `<metadata>` block the converter writes into every SVG.
    pub include_metadata: bool,
}

impl Default for ComposeOptions {
    fn default() -> Self {
        Self {
            allow_missing_assets: false,
            precision: 3,
            include_metadata: true,
        }
    }
}

/// How long each step took, in milliseconds.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ComposeTimings {
    pub validate_ms: f64,
    pub layout_ms: f64,
    pub svg_ms: f64,
}

/// A spec laid out and drawn.
#[derive(Clone, Debug)]
pub struct Composition {
    /// The spec that was drawn.
    pub spec: VisualSpec,
    /// The page model, for any writer.
    pub page: crate::ir::Page,
    pub svg: String,
    pub sidecar: Sidecar,
    /// Warnings about the spec and its layout; errors stop [`compose`].
    pub diagnostics: Vec<Diagnostic>,
    /// Image elements drawn as placeholders because their asset could not be
    /// loaded.
    pub placeholders: Vec<String>,
    pub timings: ComposeTimings,
    pub(crate) texts: Vec<compile::DrawnText>,
}

impl Composition {
    /// The sidecar as pretty-printed JSON.
    pub fn sidecar_json(&self) -> crate::Result<String> {
        let mut text = serde_json::to_string_pretty(&self.sidecar)?;
        text.push('\n');
        Ok(text)
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0 * 1000.0).round() / 1000.0
}

fn check(
    spec: &VisualSpec,
    resolver: &dyn AssetResolver,
    options: &ComposeOptions,
) -> (
    Vec<Diagnostic>,
    std::collections::BTreeMap<String, assets::LoadedAsset>,
) {
    let mut diagnostics = validate_structure(spec);
    let missing = if options.allow_missing_assets {
        Severity::Warning
    } else {
        Severity::Error
    };
    let (loaded, asset_problems) = assets::load_all(spec, resolver, missing);
    diagnostics.extend(asset_problems);
    (diagnostics, loaded)
}

/// Every finding about `spec`: structure, pictures, and, when those allow
/// it, the layout (text that does not fit, elements off the canvas).
#[must_use]
pub fn validate(
    spec: &VisualSpec,
    resolver: &dyn AssetResolver,
    options: &ComposeOptions,
) -> Vec<Diagnostic> {
    let (mut diagnostics, loaded) = check(spec, resolver, options);
    if !has_errors(&diagnostics) {
        let theme = theme::ResolvedTheme::new(&spec.theme, spec.units);
        diagnostics.extend(layout::Arranger::run(spec, &theme, &loaded).diagnostics);
    }
    diagnostics
}

/// Checks, lays out and draws `spec`. Pictures given as paths are read
/// through `resolver`; nothing is fetched from the network.
pub fn compose(
    spec: &VisualSpec,
    resolver: &dyn AssetResolver,
    options: &ComposeOptions,
) -> Result<Composition, Rejected> {
    let started = Instant::now();
    let (mut diagnostics, loaded) = check(spec, resolver, options);
    if has_errors(&diagnostics) {
        return Err(Rejected { diagnostics });
    }
    let validate_ms = elapsed_ms(started);
    let started = Instant::now();
    let theme = theme::ResolvedTheme::new(&spec.theme, spec.units);
    let mut layout = layout::Arranger::run(spec, &theme, &loaded);
    diagnostics.append(&mut layout.diagnostics);
    let compiled = compile::compile(spec, &theme, &layout, &loaded);
    let layout_ms = elapsed_ms(started);
    let started = Instant::now();
    let mut svg = Vec::new();
    crate::svg::write_page(
        &compiled.page,
        &mut svg,
        crate::svg::SvgOptions {
            include_metadata: options.include_metadata,
            precision: options.precision,
        },
    )
    .map_err(|problem| Rejected {
        diagnostics: vec![validate::diagnostic(
            Severity::Error,
            "render-failed",
            "",
            None,
            format!("the SVG could not be written: {problem}"),
            None,
        )],
    })?;
    let svg = String::from_utf8(svg).map_err(|_| Rejected {
        diagnostics: vec![validate::diagnostic(
            Severity::Error,
            "render-failed",
            "",
            None,
            "the SVG writer produced text that is not UTF-8",
            None,
        )],
    })?;
    let svg_ms = elapsed_ms(started);
    Ok(Composition {
        spec: spec.clone(),
        page: compiled.page,
        svg,
        sidecar: compiled.sidecar,
        diagnostics,
        placeholders: compiled.placeholders,
        timings: ComposeTimings {
            validate_ms,
            layout_ms,
            svg_ms,
        },
        texts: compiled.texts,
    })
}

/// One output format and where it can be produced.
#[derive(Clone, Debug, Serialize)]
pub struct Capability {
    pub format: &'static str,
    /// Whether this build can write it.
    pub available: bool,
    /// `everywhere`, or `native` when the browser build cannot.
    pub runs: &'static str,
    /// `vector` or `raster`.
    pub fidelity: &'static str,
    /// What a person can edit in the result.
    pub editable: &'static str,
    pub note: &'static str,
}

/// The formats a composition can be written to, and which of them this
/// build can write. The browser build draws SVG and the sidecar; PNG, PDF
/// and PPTX go through the native exporter, which reads and writes files
/// and draws text with the system's fonts.
#[must_use]
pub fn capabilities() -> Vec<Capability> {
    let native = cfg!(not(target_arch = "wasm32"));
    vec![
        Capability {
            format: "svg",
            available: true,
            runs: "everywhere",
            fidelity: "vector",
            editable: "text as <text>, shapes and connectors as paths, each element a <g> with its spec id",
            note: "fonts are not embedded; a viewer without the theme's fonts substitutes its own",
        },
        Capability {
            format: "sidecar",
            available: true,
            runs: "everywhere",
            fidelity: "data",
            editable: "ids, frames, text, relations, connector ends and routes, asset references, input data",
            note: "JSON written beside every output",
        },
        Capability {
            format: "png",
            available: native,
            runs: "native",
            fidelity: "raster",
            editable: "nothing: one picture at 96 dpi",
            note: "drawn with resvg and the system's fonts; missing glyphs are reported",
        },
        Capability {
            format: "pdf",
            available: native,
            runs: "native",
            fidelity: "raster",
            editable: "nothing: the page is one picture at 96 dpi, its text not selectable",
            note: "the current PDF exporter embeds the drawn page as an image; it does not write vector PDF",
        },
        Capability {
            format: "pptx",
            available: native,
            runs: "native",
            fidelity: "vector",
            editable: "shapes, text boxes, pictures, groups and straight connector lines",
            note: "rebuilt from the SVG by reverse --editable; connectors are not glued to shapes, and elements it cannot rebuild stay pictures and are counted",
        },
    ]
}
