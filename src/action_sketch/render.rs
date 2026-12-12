//! The editing overlay (SVG with an element map and the sketch in its
//! metadata) and the separate picture a policy would be given.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

use super::model::{PrimitiveKind, RobotSketch};
use super::policy::PolicyProfile;
use crate::ir::Matrix;
use crate::sdk::geometry::{apply, invert};

/// The id of the `<metadata>` element that carries the sketch JSON.
pub const SKETCH_METADATA_ID: &str = "docsvg-robot-sketch";
/// The id of the group whose transform is `imageToView`.
pub const VIEW_GROUP_ID: &str = "docsvg-sketch-view";

/// How the editing overlay is drawn. Colours here never reach a policy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DisplayProfile {
    pub box_color: String,
    pub point_color: String,
    pub arrow_color: String,
    pub path_color: String,
    pub cue_color: String,
    pub relation_color: String,
    /// In view pixels.
    pub stroke_width: f64,
    pub point_radius: f64,
    pub font_size: f64,
    pub show_labels: bool,
    pub show_relations: bool,
    /// An `href` for the background picture (a data: URI or a file name);
    /// without it a frame of the source's size is drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

impl Default for DisplayProfile {
    fn default() -> Self {
        Self {
            box_color: "#1f77b4".into(),
            point_color: "#d62728".into(),
            arrow_color: "#2ca02c".into(),
            path_color: "#9467bd".into(),
            cue_color: "#ff7f0e".into(),
            relation_color: "#7f7f7f".into(),
            stroke_width: 2.0,
            point_radius: 5.0,
            font_size: 12.0,
            show_labels: true,
            show_relations: true,
            background: None,
        }
    }
}

/// Which SVG element draws which part of the sketch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementMapping {
    pub element_id: String,
    /// The primitive or relation id.
    pub sketch_id: String,
    /// `primitive`, `label` or `relation`.
    pub role: String,
    pub kind: String,
}

/// The overlay and what it corresponds to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SketchRenderBundle {
    pub svg: String,
    pub sketch_id: String,
    pub plan_revision: u64,
    pub canonical_hash: String,
    pub content_hash: String,
    pub display_asset_revision: u64,
    pub viewport_revision: u64,
    pub image_to_view: Matrix,
    pub view_box: [f64; 4],
    pub elements: Vec<ElementMapping>,
    pub warnings: Vec<String>,
}

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn matrix_text(m: Matrix) -> String {
    format!("{} {} {} {} {} {}", m[0], m[1], m[2], m[3], m[4], m[5])
}

/// The overlay's view box: the recorded view size, the size the display
/// steps end in, or the image corners through `imageToView`.
fn view_box(sketch: &RobotSketch) -> [f64; 4] {
    if let (Some(w), Some(h)) = (sketch.display.view_width, sketch.display.view_height)
        && w > 0.0
        && h > 0.0
    {
        return [0.0, 0.0, w, h];
    }
    let (w, h) = (sketch.observation.width, sketch.observation.height);
    if !sketch.display.steps.is_empty()
        && let Ok((_, [vw, vh])) = super::transform::compose_steps(&sketch.display.steps, w, h)
    {
        return [0.0, 0.0, vw, vh];
    }
    let corners =
        [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].map(|p| apply(sketch.display.image_to_view, p));
    let min_x = corners.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let min_y = corners.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_x = corners
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = corners
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    [
        min_x,
        min_y,
        (max_x - min_x).max(1.0),
        (max_y - min_y).max(1.0),
    ]
}

/// Draws the editing overlay. Primitives keep their canonical coordinates
/// inside a group whose transform is `imageToView`, so reading the SVG back
/// recovers them without going through view pixels; the sketch itself is in
/// the `<metadata>`.
///
/// # Errors
///
/// A transform that cannot be inverted or the sketch cannot be written.
pub fn render(
    sketch: &RobotSketch,
    profile: &DisplayProfile,
) -> Result<SketchRenderBundle, String> {
    let view = sketch.display.image_to_view;
    let det = (view[0] * view[3] - view[1] * view[2]).abs();
    if invert(view).is_none() || !det.is_finite() {
        return Err("display.imageToView cannot be inverted".into());
    }
    let scale = det.sqrt();
    let unit = |pixels: f64| pixels / scale;
    let json = serde_json::to_string(sketch).map_err(|e| e.to_string())?;
    let [vx, vy, vw, vh] = view_box(sketch);
    let mut elements = Vec::new();
    let mut warnings = Vec::new();
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{vw}" height="{vh}" viewBox="{vx} {vy} {vw} {vh}" data-sketch-format="{}" data-sketch-id="{}" data-plan-revision="{}">"#,
        super::model::FORMAT,
        escape(&sketch.sketch_id),
        sketch.plan_revision
    );
    let _ = writeln!(
        svg,
        r#"<title>{} revision {} ({})</title>"#,
        escape(&sketch.sketch_id),
        sketch.plan_revision,
        sketch.provenance.kind.name()
    );
    let _ = writeln!(
        svg,
        r#"<metadata id="{SKETCH_METADATA_ID}" data-content-hash="{}">{}</metadata>"#,
        super::content_hash(sketch),
        escape(&json)
    );
    let _ = writeln!(
        svg,
        r#"<defs><marker id="docsvg-sketch-head" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="context-stroke"/></marker></defs>"#
    );
    let _ = writeln!(
        svg,
        r#"<g id="{VIEW_GROUP_ID}" transform="matrix({0})" data-image-to-view="{0}" data-space="{1}" data-display-asset-revision="{2}" data-viewport-revision="{3}">"#,
        matrix_text(view),
        sketch.space.kind.name(),
        sketch.display.display_asset_revision,
        sketch.display.viewport_revision
    );
    let (w, h) = (sketch.observation.width, sketch.observation.height);
    match &profile.background {
        Some(href) => {
            let _ = writeln!(
                svg,
                r#"<image id="docsvg-sketch-background" x="0" y="0" width="{w}" height="{h}" preserveAspectRatio="none" href="{}" data-content-hash="{}"/>"#,
                escape(href),
                escape(&sketch.source.content_hash)
            );
        }
        None => {
            let _ = writeln!(
                svg,
                r##"<rect id="docsvg-sketch-frame" x="0" y="0" width="{w}" height="{h}" fill="#f4f4f4" stroke="#bbbbbb" stroke-width="1" vector-effect="non-scaling-stroke" data-content-hash="{}"/>"##,
                escape(&sketch.source.content_hash)
            );
        }
    }
    let stroke = profile.stroke_width;
    if profile.show_relations {
        let _ = writeln!(svg, r#"<g id="docsvg-sketch-relations">"#);
        for relation in &sketch.relations {
            let (Some(a), Some(b)) = (sketch.anchor(&relation.from), sketch.anchor(&relation.to))
            else {
                warnings.push(format!(
                    "relation {} is not drawn: an end has no place",
                    relation.id
                ));
                continue;
            };
            let element = format!("skr-{}", relation.id);
            let _ = writeln!(
                svg,
                r#"<line id="{}" data-sketch-relation="{}" data-relation-kind="{}" data-from="{}" data-to="{}" x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{}" stroke-dasharray="4 3" vector-effect="non-scaling-stroke" fill="none"/>"#,
                escape(&element),
                escape(&relation.id),
                relation.kind.name(),
                escape(&relation.from),
                escape(&relation.to),
                a[0],
                a[1],
                b[0],
                b[1],
                escape(&profile.relation_color),
                stroke / 2.0
            );
            elements.push(ElementMapping {
                element_id: element,
                sketch_id: relation.id.clone(),
                role: "relation".into(),
                kind: relation.kind.name().into(),
            });
        }
        let _ = writeln!(svg, "</g>");
    }
    let _ = writeln!(svg, r#"<g id="docsvg-sketch-primitives">"#);
    for primitive in &sketch.primitives {
        let element = format!("sk-{}", primitive.id);
        let common = format!(
            r#"id="{}" data-sketch-id="{}" data-sketch-kind="{}""#,
            escape(&element),
            escape(&primitive.id),
            primitive.kind.name()
        );
        let line = |color: &str| {
            format!(
                r#"stroke="{}" stroke-width="{stroke}" vector-effect="non-scaling-stroke""#,
                escape(color)
            )
        };
        let drawn = match primitive.kind {
            PrimitiveKind::Box => primitive.xyxy.map(|[x0, y0, x1, y1]| {
                format!(
                    r#"<rect {common} x="{x0}" y="{y0}" width="{}" height="{}" fill="none" {}/>"#,
                    x1 - x0,
                    y1 - y0,
                    line(&profile.box_color)
                )
            }),
            PrimitiveKind::Point => primitive.xy.map(|[x, y]| {
                format!(
                    r#"<circle {common} cx="{x}" cy="{y}" r="{}" fill="{}" fill-opacity="0.85"/>"#,
                    unit(profile.point_radius),
                    escape(&profile.point_color)
                )
            }),
            PrimitiveKind::TranslationArrow => sketch.arrow_ends(primitive).map(|(a, b)| {
                let refs = match (&primitive.from_point_id, &primitive.to_point_id) {
                    (Some(from), Some(to)) => format!(
                        r#" data-from-point="{}" data-to-point="{}""#,
                        escape(from),
                        escape(to)
                    ),
                    _ => String::new(),
                };
                format!(
                    r#"<line {common}{refs} x1="{}" y1="{}" x2="{}" y2="{}" fill="none" {} marker-end="url(#docsvg-sketch-head)"/>"#,
                    a[0],
                    a[1],
                    b[0],
                    b[1],
                    line(&profile.arrow_color)
                )
            }),
            PrimitiveKind::Path => primitive.points.as_ref().map(|points| {
                let list: Vec<String> = points.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
                let tag = if primitive.closed == Some(true) { "polygon" } else { "polyline" };
                format!(
                    r#"<{tag} {common} points="{}" fill="none" {}/>"#,
                    list.join(" "),
                    line(&profile.path_color)
                )
            }),
            PrimitiveKind::RotationCue => sketch.cue_center(primitive).map(|[cx, cy]| {
                let r = unit(profile.point_radius * 3.0);
                let sweep = if primitive.direction == Some(super::model::Turn::Ccw) { 0 } else { 1 };
                let center = primitive
                    .center_point_id
                    .as_ref()
                    .map(|id| format!(r#" data-center-point="{}""#, escape(id)))
                    .unwrap_or_default();
                format!(
                    r#"<path {common}{center} data-cx="{cx}" data-cy="{cy}" data-axis="{}" data-axis-frame="{}" data-direction="{}" d="M{} {cy} A{r} {r} 0 1 {sweep} {cx} {}" fill="none" {} marker-end="url(#docsvg-sketch-head)"/>"#,
                    primitive.axis.map_or("", |a| a.name()),
                    escape(primitive.axis_frame.as_deref().unwrap_or("")),
                    primitive.direction.map_or("", |d| d.name()),
                    cx + r,
                    cy - r,
                    line(&profile.cue_color)
                )
            }),
        };
        match drawn {
            Some(text) => {
                let _ = writeln!(svg, "{text}");
                elements.push(ElementMapping {
                    element_id: element.clone(),
                    sketch_id: primitive.id.clone(),
                    role: "primitive".into(),
                    kind: primitive.kind.name().into(),
                });
            }
            None => warnings.push(format!(
                "{} is not drawn: its geometry is missing",
                primitive.id
            )),
        }
        if profile.show_labels
            && let (Some(label), Some([x, y])) = (&primitive.label, sketch.anchor(&primitive.id))
        {
            let label_id = format!("skl-{}", primitive.id);
            let _ = writeln!(
                svg,
                r##"<text id="{}" data-label-for="{}" x="{x}" y="{}" font-size="{}" font-family="sans-serif" fill="#111111" stroke="#ffffff" stroke-width="{}" paint-order="stroke">{}</text>"##,
                escape(&label_id),
                escape(&primitive.id),
                y - unit(profile.point_radius + 3.0),
                unit(profile.font_size),
                unit(2.0),
                escape(label)
            );
            elements.push(ElementMapping {
                element_id: label_id,
                sketch_id: primitive.id.clone(),
                role: "label".into(),
                kind: primitive.kind.name().into(),
            });
        }
    }
    let _ = writeln!(svg, "</g>\n</g>\n</svg>");
    Ok(SketchRenderBundle {
        svg,
        sketch_id: sketch.sketch_id.clone(),
        plan_revision: sketch.plan_revision,
        canonical_hash: super::canonical_hash(sketch),
        content_hash: super::content_hash(sketch),
        display_asset_revision: sketch.display.display_asset_revision,
        viewport_revision: sketch.display.viewport_revision,
        image_to_view: view,
        view_box: [vx, vy, vw, vh],
        elements,
        warnings,
    })
}

/// The picture a policy would be given, drawn with the profile's raster
/// settings at its input size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRaster {
    pub svg: String,
    pub profile_id: String,
    pub width: u32,
    pub height: u32,
    pub image_to_policy: Matrix,
    pub content_hash: String,
    pub drawn: Vec<String>,
    pub not_drawn: Vec<String>,
    /// Copied from the profile: whether its colours, widths and symbols
    /// were checked against the training conditions.
    pub verified_against_training: bool,
}

/// Draws the policy picture: the observation (when `background` is given)
/// with the primitives the profile accepts, in policy pixels.
///
/// # Errors
///
/// A size that is not positive.
pub fn policy_raster(
    sketch: &RobotSketch,
    profile: &PolicyProfile,
    background: Option<&str>,
) -> Result<PolicyRaster, String> {
    let raster = &profile.raster;
    let matrix = profile.image_to_policy(sketch.observation.width, sketch.observation.height)?;
    let map = |p: [f64; 2]| apply(matrix, p);
    let (w, h) = (raster.width, raster.height);
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" data-raster-profile="{}">"#,
        escape(&raster.profile_id)
    );
    let _ = writeln!(svg, r##"<rect width="{w}" height="{h}" fill="#000000"/>"##);
    if let Some(href) = background {
        let [x0, y0] = map([0.0, 0.0]);
        let [x1, y1] = map([sketch.observation.width, sketch.observation.height]);
        let _ = writeln!(
            svg,
            r#"<image x="{x0}" y="{y0}" width="{}" height="{}" preserveAspectRatio="none" href="{}"/>"#,
            x1 - x0,
            y1 - y0,
            escape(href)
        );
    }
    let (mut drawn, mut not_drawn) = (Vec::new(), Vec::new());
    let lw = raster.line_width;
    for primitive in &sketch.primitives {
        if !profile.primitives.contains(&primitive.kind) {
            not_drawn.push(format!(
                "{} ({} is not in the profile)",
                primitive.id,
                primitive.kind.name()
            ));
            continue;
        }
        let text = match primitive.kind {
            PrimitiveKind::Box => primitive.xyxy.map(|[x0, y0, x1, y1]| {
                let a = map([x0, y0]);
                let b = map([x1, y1]);
                format!(
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="{lw}"/>"#,
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    (b[0] - a[0]).abs(),
                    (b[1] - a[1]).abs(),
                    escape(&raster.box_color)
                )
            }),
            PrimitiveKind::Point => primitive.xy.map(|p| {
                let [x, y] = map(p);
                format!(
                    r#"<circle cx="{x}" cy="{y}" r="{}" fill="{}"/>"#,
                    raster.point_radius,
                    escape(&raster.point_color)
                )
            }),
            PrimitiveKind::TranslationArrow => sketch.arrow_ends(primitive).map(|(from, to)| {
                let a = map(from);
                let b = map(to);
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let length = dx.hypot(dy).max(1e-9);
                let (ux, uy) = (dx / length, dy / length);
                let head = (lw * 4.0).min(length);
                let left = [b[0] - ux * head - uy * head / 2.0, b[1] - uy * head + ux * head / 2.0];
                let right = [b[0] - ux * head + uy * head / 2.0, b[1] - uy * head - ux * head / 2.0];
                format!(
                    r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{c}" stroke-width="{lw}"/><polygon points="{},{} {},{} {},{}" fill="{c}"/>"#,
                    a[0],
                    a[1],
                    b[0],
                    b[1],
                    b[0],
                    b[1],
                    left[0],
                    left[1],
                    right[0],
                    right[1],
                    c = escape(&raster.arrow_color)
                )
            }),
            PrimitiveKind::RotationCue => sketch.cue_center(primitive).map(|p| {
                let [x, y] = map(p);
                format!(
                    r#"<circle cx="{x}" cy="{y}" r="{}" fill="none" stroke="{}" stroke-width="{lw}"/>"#,
                    raster.point_radius * 3.0,
                    escape(&raster.cue_color)
                )
            }),
            PrimitiveKind::Path => None,
        };
        match text {
            Some(text) => {
                let _ = writeln!(svg, "{text}");
                drawn.push(primitive.id.clone());
            }
            None => not_drawn.push(format!("{} (no raster symbol)", primitive.id)),
        }
    }
    let _ = writeln!(svg, "</svg>");
    Ok(PolicyRaster {
        svg,
        profile_id: raster.profile_id.clone(),
        width: w,
        height: h,
        image_to_policy: matrix,
        content_hash: super::content_hash(sketch),
        drawn,
        not_drawn,
        verified_against_training: raster.verified_against_training,
    })
}
