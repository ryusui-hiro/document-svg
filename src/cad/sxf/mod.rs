//! SXF (P21) drawings: ISO 10303-21 files in the AP202 schema
//! `ASSOCIATIVE_DRAUGHTING`, the CAD exchange format of Japanese public-works
//! electronic delivery.
//!
//! A drawing is not a mechanical model: it has sheets of a paper size, views
//! placed on them at a scale and angle, layers and draughting text. The
//! mechanical STEP reader projects 3D wireframes and refuses this schema;
//! files that declare it are routed here instead ([`declares_draughting`]),
//! read losslessly ([`part21`]), and drawn only when a sheet with a paper
//! size and unit can be resolved ([`drawing`]). Everything else is an error
//! that writes nothing, and every item that is not drawn is reported by
//! entity type, count and sheet.
//!
//! [`inspect_p21`] is the read-only inventory behind `docsvg inspect-p21`: it
//! counts entities and resolves sheet sizes and units without drawing, and
//! keeps its own JSON contract (`rendering: "unsupported"`).
//! [`inspect_polylines`] is its opt-in `--polyline-preview` diagnostic: a
//! marked overlay of direct sheet polylines, kept apart from conversion.
//! [`inspect_text`] is its opt-in `--text` listing of source literals, with
//! its own strict decoder (a null text and an issue code for any form it
//! does not accept); the drawing reader decodes literals with `strings`.
//!
//! The scope is what the hand-written fixtures in `tests/cli_sxf.rs` check.
//! It is not a claim of SXF conformance, OCF certification or electronic
//! delivery compliance. SFC files (the feature-comment physical file) are
//! read by [`sfc`] into the same drawing path; writing SXF is not supported.

mod drawing;
mod geometry;
mod inspect;
mod part21;
mod preview;
pub(crate) mod sfc;
mod strings;
mod text;

pub use inspect::{Inventory, MAX_P21_BYTES, Sheet, inspect_p21};
pub use preview::inspect_polylines;
pub use text::{SourceLiteral, TextInspection, inspect_text};

use std::io::Read;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};

/// Largest SXF file read.
pub(crate) const MAX_SXF_BYTES: u64 = 128 * 1024 * 1024;
/// Bytes read to find FILE_SCHEMA when routing a Part 21 file.
const HEADER_SNIFF_BYTES: u64 = 256 * 1024;

const REFUSAL: &str = "SXF (P21) / STEP AP202 drawing (ASSOCIATIVE_DRAUGHTING) was not converted";

/// Whether the Part 21 file at `path` declares `ASSOCIATIVE_DRAUGHTING` in
/// its header, so it is a drawing for this reader and not a mechanical model.
pub(crate) fn declares_draughting(path: &Path) -> Result<bool> {
    let mut bytes = Vec::new();
    Read::take(std::fs::File::open(path)?, HEADER_SNIFF_BYTES).read_to_end(&mut bytes)?;
    Ok(crate::cad::step::header_declares_draughting(&bytes))
}

/// Whether the Part 21 file at `path` is an SFC file: a draughting header
/// and SXF feature comments in its DATA section.
pub(crate) fn declares_sfc(path: &Path) -> Result<bool> {
    let mut bytes = Vec::new();
    Read::take(std::fs::File::open(path)?, HEADER_SNIFF_BYTES).read_to_end(&mut bytes)?;
    Ok(crate::cad::step::header_declares_draughting(&bytes) && sfc::looks_like_sfc_prefix(&bytes))
}

fn refuse(reason: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!(
        "{REFUSAL}: {reason}; use docsvg inspect-p21 FILE for an inventory or export a PDF or DXF from an application that supports the drawing"
    ))
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let limit = options.max_input_bytes.min(MAX_SXF_BYTES);
    let mut bytes = Vec::new();
    Read::take(std::fs::File::open(path)?, limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::LimitExceeded(format!(
            "SXF input exceeds {limit} bytes"
        )));
    }
    convert_bytes(&bytes, sink)
}

fn convert_bytes(bytes: &[u8], sink: &mut dyn PageConsumer) -> Result<Vec<String>> {
    let exchange = match part21::parse(bytes) {
        Ok(exchange) => exchange,
        Err(Error::InvalidInput(message)) => return Err(refuse(message)),
        Err(other) => return Err(other),
    };
    let schemas = part21::schema_names(&exchange);
    if !schemas.iter().any(|name| name == "ASSOCIATIVE_DRAUGHTING") {
        return Err(refuse(format!(
            "FILE_SCHEMA names {schemas:?}, not ASSOCIATIVE_DRAUGHTING"
        )));
    }
    let drawn = drawing::draw(&exchange).map_err(refuse)?;
    let mut warnings = drawn.warnings;
    if schemas.len() > 1 {
        warnings.push(format!(
            "FILE_SCHEMA names more than one schema ({}); only AP202 draughting entities are read",
            schemas.join(", ")
        ));
    }
    for page in drawn.pages {
        sink.consume(page)?;
    }
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::FnPageConsumer;
    use crate::ir::Page;

    fn pages(source: &str) -> Result<(Vec<Page>, Vec<String>)> {
        let mut pages = Vec::new();
        let warnings = convert_bytes(
            source.as_bytes(),
            &mut FnPageConsumer(|page: Page| {
                pages.push(page);
                Ok(())
            }),
        )?;
        Ok((pages, warnings))
    }

    const UNITS: &str = "\
#900=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#901=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#902=(GEOMETRIC_REPRESENTATION_CONTEXT(2)GLOBAL_UNIT_ASSIGNED_CONTEXT((#900,#901))REPRESENTATION_CONTEXT('sheet','2D'));
#903=CARTESIAN_POINT('',(0.,0.));
#904=AXIS2_PLACEMENT_2D('',#903,$);
";

    fn file(body: &str) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('t','',(''),(''),'','','');\nFILE_SCHEMA(('ASSOCIATIVE_DRAUGHTING'));\nENDSEC;\nDATA;\n{UNITS}{body}ENDSEC;\nEND-ISO-10303-21;\n"
        )
    }

    #[test]
    fn a_sheet_line_lands_on_paper_millimetres() {
        let body = "\
#1=CARTESIAN_POINT('',(10.,20.));
#2=CARTESIAN_POINT('',(110.,20.));
#3=POLYLINE('',(#1,#2));
#4=COLOUR_RGB('',1.,0.,0.);
#5=CURVE_STYLE('',$,POSITIVE_LENGTH_MEASURE(0.5),#4);
#6=PRESENTATION_STYLE_ASSIGNMENT((#5));
#7=ANNOTATION_CURVE_OCCURRENCE('',(#6),#3);
#10=DRAWING_SHEET_REVISION('A3',(#7),#902,'1');
#11=PLANAR_BOX('',420.,297.,#904);
#12=PRESENTATION_SIZE(#10,#11);
";
        let (pages, warnings) = pages(&file(body)).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let page = &pages[0];
        let k = 72.0 / 25.4;
        assert!((page.width - 420.0 * k).abs() < 1e-9);
        assert!((page.height - 297.0 * k).abs() < 1e-9);
        let report = page.source_report.as_ref().unwrap();
        assert_eq!(report["partial"], false);
        assert_eq!(report["drawn"]["lines"], 1);
        let svg = serde_json::to_string(&page.nodes).unwrap();
        assert!(svg.contains("#FF0000"), "{svg}");
    }

    #[test]
    fn nothing_resolvable_is_refused() {
        for body in [
            "#1=CARTESIAN_POINT('',(0.,0.));\n",
            "#10=DRAWING_SHEET_REVISION('A3',(),#902,'1');\n#11=PLANAR_BOX('',420.,297.,#904);\n#12=PRESENTATION_SIZE(#10,#11);\n",
            "#10=DRAWING_SHEET_REVISION('A3',(#99),#902,'1');\n#11=PLANAR_BOX('',420.,297.,#904);\n#12=PRESENTATION_SIZE(#10,#11);\n",
        ] {
            let error = pages(&file(body)).unwrap_err().to_string();
            assert!(error.contains("ASSOCIATIVE_DRAUGHTING"), "{error}");
        }
    }
}
