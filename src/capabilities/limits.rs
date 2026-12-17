//! The limits table: the defaults and hard maxima each runtime enforces, and
//! the browser build's own values.

use super::{Limit, Runtime};

/// Defaults and hard maxima of the browser build. The WebAssembly binding
/// enforces these values; [`capabilities`] reports them for
/// [`Runtime::Wasm`].
pub mod browser {
    pub const DEFAULT_MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;
    pub const DEFAULT_MAX_ZIP_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
    pub const DEFAULT_MAX_PAGES: u64 = 1_000;
    pub const DEFAULT_MAX_XML_EVENTS: u64 = 2_000_000;
    pub const DEFAULT_MAX_PAGE_SVG_BYTES: u64 = 16 * 1024 * 1024;
    pub const DEFAULT_MAX_TOTAL_SVG_BYTES: u64 = 128 * 1024 * 1024;
    pub const DEFAULT_MAX_PAGE_TEXT_SPANS: u64 = 5_000;
    pub const DEFAULT_MAX_TOTAL_TEXT_SPANS: u64 = 50_000;
    pub const DEFAULT_MAX_TOTAL_TEXT_BYTES: u64 = 8 * 1024 * 1024;

    pub const HARD_MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;
    pub const HARD_MAX_ZIP_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
    pub const HARD_MAX_PAGES: u64 = 10_000;
    pub const HARD_MAX_XML_EVENTS: u64 = 5_000_000;
    pub const HARD_MAX_PAGE_SVG_BYTES: u64 = 64 * 1024 * 1024;
    pub const HARD_MAX_TOTAL_SVG_BYTES: u64 = 256 * 1024 * 1024;
    pub const HARD_MAX_PAGE_TEXT_SPANS: u64 = 50_000;
    pub const HARD_MAX_TOTAL_TEXT_SPANS: u64 = 500_000;
    pub const HARD_MAX_TOTAL_TEXT_BYTES: u64 = 64 * 1024 * 1024;
}

/// Defaults of the in-memory preview of the Node.js and Python bindings.
pub const PREVIEW_MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;
pub const PREVIEW_MAX_TOTAL_SVG_BYTES: u64 = 256 * 1024 * 1024;

pub(super) fn limits(runtime: Runtime) -> Vec<Limit> {
    let convert_ops: &[&str] = match runtime {
        Runtime::Wasm => &["convert_bytes"],
        Runtime::Cli | Runtime::Mcp => &["convert_path", "prompt"],
        _ => &["convert_path", "convert_bytes", "preview", "prompt"],
    };
    let bytes_ops: &[&str] = match runtime {
        Runtime::Node | Runtime::Python => &["convert_bytes", "preview"],
        _ => &["convert_bytes"],
    };
    let limit = |name, default, hard_maximum, unit, applies_to: &[&'static str]| Limit {
        name,
        default,
        hard_maximum,
        unit,
        applies_to: applies_to.to_vec(),
    };
    if runtime == Runtime::Wasm {
        use browser::*;
        return vec![
            limit(
                "max_input_bytes",
                DEFAULT_MAX_INPUT_BYTES,
                Some(HARD_MAX_INPUT_BYTES),
                "bytes",
                convert_ops,
            ),
            limit(
                "max_zip_entry_bytes",
                DEFAULT_MAX_ZIP_ENTRY_BYTES,
                Some(HARD_MAX_ZIP_ENTRY_BYTES),
                "bytes",
                convert_ops,
            ),
            limit(
                "max_pages",
                DEFAULT_MAX_PAGES,
                Some(HARD_MAX_PAGES),
                "pages",
                convert_ops,
            ),
            limit(
                "max_xml_events",
                DEFAULT_MAX_XML_EVENTS,
                Some(HARD_MAX_XML_EVENTS),
                "events",
                convert_ops,
            ),
            limit(
                "max_page_svg_bytes",
                DEFAULT_MAX_PAGE_SVG_BYTES,
                Some(HARD_MAX_PAGE_SVG_BYTES),
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_total_svg_bytes",
                DEFAULT_MAX_TOTAL_SVG_BYTES,
                Some(HARD_MAX_TOTAL_SVG_BYTES),
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_page_text_spans",
                DEFAULT_MAX_PAGE_TEXT_SPANS,
                Some(HARD_MAX_PAGE_TEXT_SPANS),
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_spans",
                DEFAULT_MAX_TOTAL_TEXT_SPANS,
                Some(HARD_MAX_TOTAL_TEXT_SPANS),
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_bytes",
                DEFAULT_MAX_TOTAL_TEXT_BYTES,
                Some(HARD_MAX_TOTAL_TEXT_BYTES),
                "bytes",
                bytes_ops,
            ),
        ];
    }
    let options = crate::ConvertOptions::default();
    let bytes = crate::ByteConvertLimits::default();
    let mut limits = vec![
        limit(
            "max_input_bytes",
            options.max_input_bytes,
            None,
            "bytes",
            convert_ops,
        ),
        limit(
            "max_zip_entry_bytes",
            options.max_zip_entry_bytes,
            None,
            "bytes",
            convert_ops,
        ),
        limit(
            "max_pages",
            options.max_pages as u64,
            None,
            "pages",
            convert_ops,
        ),
        limit(
            "max_xml_events",
            options.max_xml_events as u64,
            None,
            "events",
            convert_ops,
        ),
    ];
    if matches!(runtime, Runtime::Native | Runtime::Node | Runtime::Python) {
        limits.extend([
            limit(
                "max_page_svg_bytes",
                bytes.max_page_svg_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_total_svg_bytes",
                bytes.max_total_svg_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
            limit(
                "max_page_text_spans",
                bytes.max_page_text_spans as u64,
                None,
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_spans",
                bytes.max_total_text_spans as u64,
                None,
                "spans",
                bytes_ops,
            ),
            limit(
                "max_total_text_bytes",
                bytes.max_total_text_bytes as u64,
                None,
                "bytes",
                bytes_ops,
            ),
        ]);
    }
    if matches!(runtime, Runtime::Node | Runtime::Python) {
        limits.extend([
            limit(
                "max_svg_bytes",
                PREVIEW_MAX_SVG_BYTES,
                None,
                "bytes",
                &["preview"],
            ),
            limit(
                "max_total_svg_bytes",
                PREVIEW_MAX_TOTAL_SVG_BYTES,
                None,
                "bytes",
                &["preview"],
            ),
        ]);
    }
    limits
}
