//! Exports of a layered asset, each with what stayed a picture.

use std::path::Path;

use serde::Serialize;

use super::compose::{LayerReport, compose, pixel_size, render_png};
use super::{DEFAULT_REVIEW_THRESHOLD, LayerKind, LayeredAsset, Limits, Review, Structure, review};
use crate::{EditableSummary, Error, Result, ReverseOptions, svg_to_document};

/// What an export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// One SVG with a group per layer, pictures embedded.
    Svg,
    /// Pixels with transparency.
    Png,
    /// Through the editable reverse path: text boxes and shapes where the
    /// drawing allows, pictures elsewhere.
    Pptx,
    Docx,
    Xlsx,
    Drawio,
    /// Vector art and text; pictures stay pictures.
    Pdf,
}

impl ExportFormat {
    pub const NAMES: [&'static str; 7] = ["svg", "png", "pptx", "docx", "xlsx", "drawio", "pdf"];

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "svg" => Self::Svg,
            "png" => Self::Png,
            "pptx" => Self::Pptx,
            "docx" => Self::Docx,
            "xlsx" => Self::Xlsx,
            "drawio" | "dio" => Self::Drawio,
            "pdf" => Self::Pdf,
            _ => return None,
        })
    }

    /// The format an output's extension names.
    pub fn from_path(path: &Path) -> Result<Self> {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        Self::from_name(extension).ok_or_else(|| {
            Error::InvalidInput(format!(
                "{} does not end in one of .{}",
                path.display(),
                Self::NAMES.join(", .")
            ))
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Svg => "SVG",
            Self::Png => "PNG",
            Self::Pptx => "PPTX",
            Self::Docx => "DOCX",
            Self::Xlsx => "XLSX",
            Self::Drawio => "draw.io",
            Self::Pdf => "PDF",
        }
    }
}

/// What an export wrote and what in it is a picture.
#[derive(Clone, Debug, Serialize)]
pub struct ExportReport {
    pub format: ExportFormat,
    pub output: String,
    pub structure: Structure,
    /// No layer in the output is a picture. Always false for PNG, and false
    /// whenever an RGBA or PNG picture is placed in the output.
    pub fully_vectorized: bool,
    /// Layers that stay pictures in this output.
    pub picture_layers: Vec<String>,
    pub hidden_layers: Vec<String>,
    pub layers: Vec<LayerReport>,
    /// For PPTX, DOCX, XLSX and draw.io: what the editable reverse path
    /// rebuilt and what stayed a picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub office: Option<EditableSummary>,
    pub notes: Vec<String>,
    pub review: Review,
}

/// Compose `asset` and write it to `output` in `format` (by default the one
/// its extension names). An existing file is never overwritten. `scale` is
/// pixels per canvas unit for PNG.
pub fn export(
    asset: &LayeredAsset,
    output: &Path,
    format: Option<ExportFormat>,
    scale: f64,
    limits: &Limits,
) -> Result<ExportReport> {
    if output.exists() {
        return Err(Error::InvalidInput(format!(
            "{} already exists; exports never overwrite a file",
            output.display()
        )));
    }
    let format = match format {
        Some(format) => format,
        None => ExportFormat::from_path(output)?,
    };
    if !(scale.is_finite() && scale > 0.0) {
        return Err(Error::InvalidInput("scale must be above 0".into()));
    }
    let composition = compose(asset, limits)?;
    let mut notes = composition.notes.clone();
    let mut picture_layers = composition.picture_layers.clone();
    let mut fully_vectorized = composition.fully_vectorized;
    let mut office = None;
    match format {
        ExportFormat::Svg => std::fs::write(output, &composition.svg)?,
        ExportFormat::Png => {
            let (w, h) = pixel_size(composition.view_box, scale);
            let png = render_png(&composition.svg, w, h, limits)?;
            std::fs::write(output, png)?;
            fully_vectorized = false;
            picture_layers = composition
                .layers
                .iter()
                .filter(|r| r.visible && r.kind != LayerKind::Group)
                .map(|r| r.id.clone())
                .collect();
            notes.insert(
                0,
                "PNG is a picture: every layer is pixels in this file".into(),
            );
        }
        _ => {
            let folder = tempfile::tempdir()?;
            let page = folder.path().join("layers.svg");
            std::fs::write(&page, &composition.svg)?;
            let editable = format != ExportFormat::Pdf;
            let report = svg_to_document(
                &page,
                output,
                &ReverseOptions {
                    editable,
                    ..ReverseOptions::default()
                },
            )?;
            for warning in report.warnings {
                // The reverse path counts a placed picture as an editable
                // object; here what matters is that its pixels stay pixels.
                if warning.starts_with("nothing stayed a picture") && !picture_layers.is_empty() {
                    continue;
                }
                notes.push(warning);
            }
            if !picture_layers.is_empty() {
                notes.push(format!(
                    "in {} these layers are picture objects, pixels rather than shapes: {}",
                    format.name(),
                    picture_layers.join(", ")
                ));
            }
            if editable {
                notes.push(format!(
                    "{} is rebuilt from the composed SVG as text boxes, shapes and pictures; it does not hold the layers as the source application would",
                    format.name()
                ));
                if let Some(summary) = &report.editable
                    && summary.pictures() > 0
                {
                    fully_vectorized = false;
                }
            } else {
                notes.push("PDF keeps vector art and text; pictures stay pictures".into());
            }
            office = report.editable;
        }
    }
    Ok(ExportReport {
        format,
        output: output.display().to_string(),
        structure: composition.structure,
        fully_vectorized,
        picture_layers,
        hidden_layers: composition.hidden_layers,
        layers: composition.layers,
        office,
        notes,
        review: review(asset, DEFAULT_REVIEW_THRESHOLD),
    })
}
