//! Views of the scene: the drawing, cropped and bounded, and its structure.

use serde::{Deserialize, Serialize};

use crate::visual_spec::{Diagnostic, Frame, Severity};

use super::geometry::{ElementInfo, measure};
use super::model::Workspace;
use super::task::{TaskReport, evaluate_measured};
use super::{DEFAULT_ELEMENT_LIMIT, DEFAULT_MAX_SVG_BYTES, MAX_ELEMENT_LIMIT};

/// What a view holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RenderOptions {
    /// The part of the canvas to show, in the scene's units. Default: all.
    pub region: Option<Frame>,
    /// Include the SVG.
    pub image: bool,
    /// Include the element list and the task's report.
    pub structure: bool,
    /// Most elements listed.
    pub limit: usize,
    /// Leave the SVG out, and say so, when it is larger than this.
    pub max_svg_bytes: usize,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            region: None,
            image: true,
            structure: true,
            limit: DEFAULT_ELEMENT_LIMIT,
            max_svg_bytes: DEFAULT_MAX_SVG_BYTES,
        }
    }
}

/// The scene at one revision, as a picture, as structure, or both.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub revision: u64,
    pub units: &'static str,
    pub canvas: Frame,
    /// The part shown.
    pub region: Frame,
    /// The drawing, its `viewBox` set to the region. The `id` of each
    /// element's `<g>` is its element id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    /// Why the SVG was left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub svg_omitted: Option<String>,
    /// Elements whose box meets the region, in paint order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elements: Option<Vec<ElementInfo>>,
    /// Elements that meet the region, before the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_elements: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskReport>,
    /// Warnings about the scene's layout.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
}

fn refused(path: &str, message: String) -> Vec<Diagnostic> {
    vec![Diagnostic {
        severity: Severity::Error,
        code: "invalid-region",
        path: path.into(),
        element: None,
        message,
        hint: None,
    }]
}

/// Sets the root `<svg>`'s size and `viewBox` to `region`, in points.
fn crop(svg: &str, region: Frame, unit: f64) -> String {
    let Some(start) = svg.find("<svg ") else {
        return svg.to_owned();
    };
    let Some(width_at) = svg[start..].find(" width=\"").map(|at| start + at) else {
        return svg.to_owned();
    };
    let Some(end) = svg[width_at..]
        .find(" data-source-format=")
        .map(|at| width_at + at)
    else {
        return svg.to_owned();
    };
    let number = |value: f64| {
        let value = (value * unit * 1000.0).round() / 1000.0;
        if value == 0.0 {
            "0".to_owned()
        } else {
            format!("{value}")
        }
    };
    format!(
        "{} width=\"{}pt\" height=\"{}pt\" viewBox=\"{} {} {} {}\"{}",
        &svg[..width_at],
        number(region.width),
        number(region.height),
        number(region.x),
        number(region.y),
        number(region.width),
        number(region.height),
        &svg[end..]
    )
}

/// The scene drawn, cropped to `options.region`, with its structure.
///
/// # Errors
///
/// When the region is not a positive box or the scene cannot be laid out.
pub fn render(workspace: &Workspace, options: &RenderOptions) -> Result<View, Vec<Diagnostic>> {
    let measured = measure(&workspace.scene)?;
    let canvas = measured.canvas;
    let region = match options.region {
        None => canvas,
        Some(region) => {
            let values = [region.x, region.y, region.width, region.height];
            if values.iter().any(|value| !value.is_finite())
                || region.width <= 0.0
                || region.height <= 0.0
            {
                return Err(refused(
                    "/region",
                    "the region needs finite x and y and a width and height greater than 0".into(),
                ));
            }
            region
        }
    };
    let (svg, svg_omitted) = if options.image {
        let svg = if options.region.is_some() {
            crop(&measured.svg, region, workspace.scene.units.points())
        } else {
            measured.svg.clone()
        };
        if svg.len() > options.max_svg_bytes {
            (
                None,
                Some(format!(
                    "the SVG is {} bytes, more than the {} allowed; ask for a smaller region or the structure only",
                    svg.len(),
                    options.max_svg_bytes
                )),
            )
        } else {
            (Some(svg), None)
        }
    } else {
        (None, None)
    };
    let (elements, total, truncated, task) = if options.structure {
        let limit = options.limit.min(MAX_ELEMENT_LIMIT);
        let (elements, total) = measured.list(options.region.as_ref(), limit, 0);
        let truncated = elements.len() < total;
        let task = workspace
            .task
            .as_ref()
            .map(|task| evaluate_measured(&measured, task));
        (Some(elements), Some(total), truncated, task)
    } else {
        (None, None, false, None)
    };
    Ok(View {
        revision: workspace.revision,
        units: measured.units,
        canvas,
        region,
        svg,
        svg_omitted,
        elements,
        total_elements: total,
        truncated,
        task,
        diagnostics: measured.diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropping_sets_the_view_box_in_points() {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"300pt\" height=\"150pt\" viewBox=\"0 0 300 150\" data-source-format=\"visual-spec\" data-source-page=\"1\">\n</svg>";
        let cropped = crop(
            svg,
            Frame {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 40.0,
            },
            0.75,
        );
        assert!(
            cropped.contains(
                r#"width="75pt" height="30pt" viewBox="7.5 15 75 30" data-source-format"#
            ),
            "{cropped}"
        );
    }
}
