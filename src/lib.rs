//! Bounded conversion of PDF, Office, web, text, diagram, CAD/CAM/3D, simulation,
//! raster, chart, table, and math documents to deterministic SVG pages, plus SVG
//! transforms and reverse packaging into Office, CAD, diagram, data, and UI-code formats.
//!
//! Use [`convert_path`] for normal file conversion. It detects supported inputs
//! from their extensions or a bounded content prefix, writes one SVG per output
//! page, and writes `conversion.json` beside the SVG files.
//!
//! Use the public [`cad`], [`ir`] and [`svg`] modules when working directly with
//! CAD entities or constructing a page from custom drawing data.
//!
//! Call [`svg_to_document`] with one SVG or a directory of SVG pages to package
//! Office, draw.io, CAD/CAM/3D, simulation, diagram, table, math, image, or UI-code
//! output. Office exports preserve page appearance; they do not reconstruct the
//! source application's paragraphs, cells, formulas, or editable shapes.

// The MCP tool list is one `serde_json::json!` literal, whose macro recursion
// grows with every tool.
#![recursion_limit = "256"]
#![cfg_attr(target_arch = "wasm32", allow(dead_code, unused_imports))]

#[cfg(not(target_arch = "wasm32"))]
pub mod action_sketch;
#[cfg(not(target_arch = "wasm32"))]
pub mod binding;
pub mod cad;
pub mod capabilities;
pub mod chart;
#[cfg(not(target_arch = "wasm32"))]
pub mod check;
pub mod code;
#[cfg(not(target_arch = "wasm32"))]
pub mod codeaudio;
#[cfg(not(target_arch = "wasm32"))]
pub mod condition;
mod convert;
#[cfg(not(target_arch = "wasm32"))]
pub mod counterexample;
#[cfg(not(target_arch = "wasm32"))]
pub mod deck;
#[cfg(not(target_arch = "wasm32"))]
pub mod demonstration;
pub mod diagram;
mod digest;
pub mod document;
mod drawio;
mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod fabrication;
#[cfg(not(target_arch = "wasm32"))]
pub mod failure;
#[cfg(not(target_arch = "wasm32"))]
pub mod fwtrace;
mod geospatial;
#[cfg(not(target_arch = "wasm32"))]
pub mod goal;
pub mod ir;
mod jpeg2000;
#[cfg(not(target_arch = "wasm32"))]
pub mod kernel_eval;
#[cfg(not(target_arch = "wasm32"))]
pub mod labelled;
#[cfg(not(target_arch = "wasm32"))]
pub mod layered;
#[cfg(not(target_arch = "wasm32"))]
pub mod layers;
#[cfg(not(target_arch = "wasm32"))]
pub mod library;
mod local_resource;
pub mod math;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
pub mod metafile;
#[cfg(not(target_arch = "wasm32"))]
pub mod motion;
mod ooxml;
mod pdf;
mod pdf_base14;
mod picture_contents;
#[cfg(all(feature = "format-plugins", not(target_arch = "wasm32")))]
pub mod plugin;
#[cfg(not(target_arch = "wasm32"))]
pub mod prompt;
pub mod qr;
#[cfg(not(target_arch = "wasm32"))]
pub mod redraw;
mod reverse;
#[cfg(not(target_arch = "wasm32"))]
pub mod review;
#[cfg(not(target_arch = "wasm32"))]
pub mod robotlog;
#[cfg(not(target_arch = "wasm32"))]
pub mod scout;
pub mod sdk;
#[cfg(not(target_arch = "wasm32"))]
pub mod similarity;
#[cfg(not(target_arch = "wasm32"))]
pub mod simtest;
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial;
pub mod svg;
pub mod svgz;
pub mod table;
pub mod templates;
mod text_encoding;
#[cfg(not(target_arch = "wasm32"))]
pub mod timeline;
pub mod transform;
pub mod vectorize;
pub mod visual_spec;
#[cfg(not(target_arch = "wasm32"))]
pub mod web;
#[cfg(not(target_arch = "wasm32"))]
pub mod work_ir;
#[cfg(not(target_arch = "wasm32"))]
pub mod workcard;
pub mod workspace;
mod xml_escape;

pub use capabilities::{Capabilities, Runtime, capabilities};
pub use convert::{
    ByteConversionReport, ByteConvertLimits, ConvertOptions, SourceFormat, SvgPage, TextSpan,
    convert_bytes,
};
#[cfg(not(target_arch = "wasm32"))]
pub use convert::{ConversionReport, PageReport, convert_path};
pub use error::{Error, Result};
/// Former name of [`ReverseFormat`], kept so existing callers still compile.
#[cfg(not(target_arch = "wasm32"))]
pub use reverse::ReverseFormat as OpenXmlFormat;
/// Former name of [`svg_to_document`], kept so existing callers still compile.
#[cfg(not(target_arch = "wasm32"))]
pub use reverse::svg_to_document as svg_to_openxml;
#[cfg(not(target_arch = "wasm32"))]
pub use reverse::{
    DEFAULT_MESH_THICKNESS_MM, EditableSummary, ReverseFormat, ReverseOptions, ReverseReport,
    svg_to_document,
};
pub use transform::{TransformOptions, transform_svg};
pub use vectorize::RasterFidelity;
