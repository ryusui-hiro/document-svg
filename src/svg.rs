//! Deterministic SVG serialization for the public [`crate::ir`] model.
//!
//! Normal document conversion should use [`crate::convert_path`]. Call
//! [`write_page`] directly only when an application already has an
//! [`crate::ir::Page`] that it wants to serialize.

pub mod color;
pub(crate) mod compact;
pub mod geometry;
pub mod reader;
pub(crate) mod strike;

pub use color::{ParsedStyle, parse_color, parse_color_hex, parse_style};
pub(crate) use compact::number;

/// Path data in its shortest equivalent spelling, the way the writer emits
/// it: absolute or relative per segment, whichever is shorter, `H`/`V` for
/// axis-parallel lines, repeated command letters left out and only the
/// separators a reader needs. Every point stays within half a
/// `10^-precision` step of where `d` put it.
///
/// Returns `None` when `d` cannot be parsed in full, is already written
/// without spare separators, or would not get shorter; the writer then keeps
/// `d` exactly as it is.
pub fn compact_path_data(d: &str, precision: usize) -> Option<String> {
    compact::path_data(d, precision)
}
pub use geometry::{
    Point2D, Transform2D, parse_transform, sample_cubic_bezier, sample_elliptical_arc,
    sample_quad_bezier,
};
pub use reader::{
    PathToken, SvgDocument, SvgElement, SvgPathTokenizer, SvgVectorDocument, decompose_svg_path,
    extract_embedded_source, parse_svg_elements,
};

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};

use crate::error::Result;
use crate::ir::{
    ClipPath, ImageColorEffect, LineCap, LineJoin, Matrix, Node, Page, Paint, Stroke, TextAnchor,
    TilingPatternDefinition,
};
use crate::xml_escape::{attr as escape_attr, text as escape_text};

#[derive(Debug, Clone, Copy)]
pub struct SvgOptions {
    pub include_metadata: bool,
    pub precision: usize,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            include_metadata: true,
            precision: 5,
        }
    }
}

pub fn write_page<W: Write>(page: &Page, output: W, options: SvgOptions) -> Result<()> {
    write_page_view(page, output, options, None)
}

/// Writes `page` showing only `region` (`[x, y, width, height]` in page
/// coordinates) and without the white page rectangle, for a part of a page
/// kept as its own picture. Clips, masks, patterns, gradients and transforms
/// stay in page coordinates, so they apply exactly as on the whole page.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_page_region<W: Write>(
    page: &Page,
    output: W,
    options: SvgOptions,
    region: [f64; 4],
) -> Result<()> {
    write_page_view(page, output, options, Some(region))
}

fn write_page_view<W: Write>(
    page: &Page,
    mut output: W,
    options: SvgOptions,
    region: Option<[f64; 4]>,
) -> Result<()> {
    let options = SvgOptions {
        precision: options.precision.min(12),
        ..options
    };
    let clip_parents = page
        .clips
        .iter()
        .map(|clip| (clip.id.clone(), clip.parent_id.clone()))
        .collect::<HashMap<_, _>>();
    let shared_images = shared_images(page);
    let text_defaults = text_defaults(page, options.precision);
    let context = PageContext {
        clip_parents: &clip_parents,
        images: &shared_images,
        text: &text_defaults,
    };
    writeln!(output, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    // draw.io stores a diagram's own source in a `content` attribute on the
    // root and reads it back when the SVG is opened as a diagram. Every SVG
    // renderer ignores the attribute, so carrying it costs nothing but bytes.
    let embedded_source = page
        .embedded_source
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| format!(" content=\"{}\"", escape_attr(value)))
        .unwrap_or_default();
    let [view_x, view_y, view_width, view_height] =
        region.unwrap_or([0.0, 0.0, page.width, page.height]);
    writeln!(
        output,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}pt\" height=\"{}pt\" viewBox=\"{} {} {} {}\" data-source-format=\"{}\" data-source-page=\"{}\"{}{embedded_source}>",
        number(view_width, options.precision),
        number(view_height, options.precision),
        number(view_x, options.precision),
        number(view_y, options.precision),
        number(view_width, options.precision),
        number(view_height, options.precision),
        escape_attr(&page.source_format),
        page.number,
        text_defaults.root_attributes(),
    )?;
    if !page.title.is_empty() {
        writeln!(output, "  <title>{}</title>", escape_text(&page.title))?;
    }
    if !page.description.is_empty() {
        writeln!(output, "  <desc>{}</desc>", escape_text(&page.description))?;
    }
    if options.include_metadata {
        let warnings = serde_json::to_string(&page.warnings)?;
        writeln!(
            output,
            "  <metadata id=\"docsvg-metadata\">{}</metadata>",
            escape_text(&format!(
                "{{\"page\":{},\"nodes\":{},\"warnings\":{warnings}}}",
                page.number,
                page.nodes.len()
            ))
        )?;
    }
    if region.is_none() {
        writeln!(
            output,
            "  <rect width=\"{}\" height=\"{}\" fill=\"#FFFFFF\" data-role=\"page-background\"/>",
            number(page.width, options.precision),
            number(page.height, options.precision)
        )?;
    }
    let mut gradient_use_index = 0usize;
    if !page.clips.is_empty()
        || !shared_images.is_empty()
        || !page.masks.is_empty()
        || !page.patterns.is_empty()
        || has_gradients(&page.nodes)
        || has_drawingml_effects(&page.nodes)
    {
        writeln!(output, "  <defs>")?;
        write_shared_images(&mut output, &shared_images, options.precision)?;
        let mut shadow_ids = HashSet::new();
        write_drawingml_effect_definitions(
            &mut output,
            &page.nodes,
            page.width,
            page.height,
            options.precision,
            &mut shadow_ids,
        )?;
        for clip in &page.clips {
            write_clip(&mut output, clip, options.precision)?;
        }
        let mut gradient_index = 0usize;
        for pattern in &page.patterns {
            for node in &pattern.nodes {
                write_gradient_definitions(
                    &mut output,
                    node,
                    &mut gradient_index,
                    options.precision,
                )?;
            }
            write_tiling_pattern(
                &mut output,
                pattern,
                &mut gradient_use_index,
                options.precision,
                &context,
            )?;
        }
        for mask in &page.masks {
            for node in &mask.nodes {
                write_gradient_definitions(
                    &mut output,
                    node,
                    &mut gradient_index,
                    options.precision,
                )?;
            }
        }
        for node in &page.nodes {
            write_gradient_definitions(&mut output, node, &mut gradient_index, options.precision)?;
        }
        for mask in &page.masks {
            if !mask.transfer_values.is_empty() {
                write_mask_transfer_filter(
                    &mut output,
                    mask,
                    page.width,
                    page.height,
                    options.precision,
                )?;
            }
            writeln!(
                output,
                "    <mask id=\"{}\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" style=\"mask-type:{}\">",
                escape_attr(&mask.id),
                number(page.width, options.precision),
                number(page.height, options.precision),
                escape_attr(&mask.mask_type)
            )?;
            if !mask.transfer_values.is_empty() {
                writeln!(
                    output,
                    "      <g filter=\"url(#{}-transfer)\">",
                    escape_attr(&mask.id)
                )?;
            }
            for node in &mask.nodes {
                write_node(
                    &mut output,
                    node,
                    3 + usize::from(!mask.transfer_values.is_empty()),
                    &mut gradient_use_index,
                    options.precision,
                    1.0,
                    &context,
                )?;
            }
            if !mask.transfer_values.is_empty() {
                writeln!(output, "      </g>")?;
            }
            writeln!(output, "    </mask>")?;
        }
        writeln!(output, "  </defs>")?;
    }
    let mut gradient_index = gradient_use_index;
    for node in &page.nodes {
        write_node(
            &mut output,
            node,
            1,
            &mut gradient_index,
            options.precision,
            1.0,
            &context,
        )?;
    }
    writeln!(output, "</svg>")?;
    Ok(())
}

fn write_mask_transfer_filter<W: Write>(
    output: &mut W,
    mask: &crate::ir::MaskDefinition,
    width: f64,
    height: f64,
    precision: usize,
) -> Result<()> {
    let table = mask
        .transfer_values
        .iter()
        .map(|value| number(value.clamp(0.0, 1.0), precision))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(
        output,
        "    <filter id=\"{}-transfer\" filterUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" color-interpolation-filters=\"sRGB\">",
        escape_attr(&mask.id),
        number(width, precision),
        number(height, precision)
    )?;
    if mask.mask_type == "luminance" {
        writeln!(
            output,
            "      <feColorMatrix type=\"matrix\" values=\"0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0 0 0 1 0\"/>"
        )?;
        writeln!(
            output,
            "      <feComponentTransfer><feFuncR type=\"table\" tableValues=\"{table}\"/><feFuncG type=\"table\" tableValues=\"{table}\"/><feFuncB type=\"table\" tableValues=\"{table}\"/></feComponentTransfer>"
        )?;
    } else {
        writeln!(
            output,
            "      <feComponentTransfer><feFuncA type=\"table\" tableValues=\"{table}\"/></feComponentTransfer>"
        )?;
    }
    writeln!(output, "    </filter>")?;
    Ok(())
}

fn write_tiling_pattern<W: Write>(
    output: &mut W,
    pattern: &TilingPatternDefinition,
    gradient_index: &mut usize,
    precision: usize,
    context: &PageContext<'_>,
) -> Result<()> {
    write!(
        output,
        "    <pattern id=\"{}\" patternUnits=\"userSpaceOnUse\" patternContentUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"",
        escape_attr(&pattern.id),
        number(pattern.x, precision),
        number(pattern.y, precision),
        number(pattern.width.abs().max(1e-9), precision),
        number(pattern.height.abs().max(1e-9), precision),
    )?;
    if let Some(value) = compact::transform(pattern.transform, precision) {
        write!(output, " patternTransform=\"{value}\"")?;
    }
    writeln!(output, ">")?;
    let scale = compact::matrix_scale(pattern.transform);
    for node in &pattern.nodes {
        write_node(output, node, 3, gradient_index, precision, scale, context)?;
    }
    writeln!(output, "    </pattern>")?;
    Ok(())
}

fn write_clip<W: Write>(output: &mut W, clip: &ClipPath, precision: usize) -> Result<()> {
    write!(output, "    <clipPath id=\"{}\">", escape_attr(&clip.id),)?;
    write_clip_member(output, &clip.d, clip.transform, &clip.fill_rule, precision)?;
    for member in &clip.additional_paths {
        write_clip_member(
            output,
            &member.d,
            member.transform,
            &member.fill_rule,
            precision,
        )?;
    }
    writeln!(output, "</clipPath>")?;
    Ok(())
}

fn write_clip_member<W: Write>(
    output: &mut W,
    d: &str,
    transform: Matrix,
    fill_rule: &str,
    precision: usize,
) -> Result<()> {
    write!(output, "<path")?;
    write_path_data(
        output,
        d,
        compact::local_precision(precision, compact::matrix_scale(transform)),
    )?;
    write_transform(output, transform, precision)?;
    if fill_rule != "nonzero" {
        write!(output, " clip-rule=\"{}\"", escape_attr(fill_rule))?;
    }
    write!(output, "/>")?;
    Ok(())
}

/// ` d="..."` in its shortest equivalent form, or as given when it cannot be
/// parsed in full.
fn write_path_data<W: Write>(output: &mut W, d: &str, precision: usize) -> Result<()> {
    match compact::path_data(d, precision) {
        Some(compacted) => write!(output, " d=\"{compacted}\"")?,
        None => write!(output, " d=\"{}\"", escape_attr(d))?,
    }
    Ok(())
}

/// Path data with the path's own transform applied to it, for a transform
/// that only mirrors and moves (`matrix(1 0 0 -1 0 792)`, the y flip of every
/// PDF path): the points keep their size, so the data stays as long while the
/// attribute goes, and widths and dashes of a stroke stay what they were.
/// Only flat fills and strokes qualify, since a gradient or pattern is laid
/// out in the transformed space.
///
/// Measured and left alone: a pure translation is already short to write and
/// gzip gained nothing from moving it into the points, which on a page of
/// 1,500 shadowed draw.io shapes still flipped 5 anti-aliased pixels in 67
/// million by up to 8 levels; and a scale turns the quarter-pixel integers of
/// a traced image into decimals, half again as long.
fn bake_path_transform(
    d: &str,
    transform: Matrix,
    fill: &Paint,
    stroke: &Stroke,
    precision: usize,
    scale: f64,
) -> Option<String> {
    let flat = |paint: &Paint| matches!(paint, Paint::None | Paint::Solid { .. });
    let mirror = transform[0].abs() == 1.0
        && transform[3].abs() == 1.0
        && (transform[0] < 0.0 || transform[3] < 0.0);
    if !mirror || !flat(fill) || !flat(&stroke.paint) {
        return None;
    }
    compact::baked_path_data(d, transform, compact::local_precision(precision, scale))
}

/// ` transform="..."`, left out for the identity.
fn write_transform<W: Write>(output: &mut W, transform: Matrix, precision: usize) -> Result<()> {
    if let Some(value) = compact::transform(transform, precision) {
        write!(output, " transform=\"{value}\"")?;
    }
    Ok(())
}

/// ` name="value"` unless `value` is the attribute's initial value.
/// Opens an element and writes its `id`, leaving the attribute out when the
/// node has none: `id=""` is not a valid id in SVG or XML.
fn write_element_start<W: Write>(output: &mut W, tag: &str, id: &str) -> Result<()> {
    write!(output, "<{tag}")?;
    if !id.is_empty() {
        write!(output, " id=\"{}\"", escape_attr(id))?;
    }
    Ok(())
}

fn write_unless_default<W: Write>(
    output: &mut W,
    name: &str,
    value: &str,
    default: &str,
) -> Result<()> {
    if value != default {
        write!(output, " {name}=\"{value}\"")?;
    }
    Ok(())
}

/// The page, and more where the points of `node` reach past it: a sheet that
/// is printed smaller than it is has nodes beyond the size of its paper. As
/// left, top, right and bottom.
fn effect_region(node: &Node, page_width: f64, page_height: f64) -> [f64; 4] {
    let mut region = [0.0, 0.0, page_width, page_height];
    let mut add = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            region[0] = region[0].min(x);
            region[1] = region[1].min(y);
            region[2] = region[2].max(x);
            region[3] = region[3].max(y);
        }
    };
    match node {
        Node::Path { d, .. } => {
            let mut command = 'M';
            let mut values = Vec::<f64>::new();
            for token in d.split_whitespace() {
                if let Some(letter) = token.chars().next().filter(char::is_ascii_alphabetic) {
                    command = letter;
                    values.clear();
                    continue;
                }
                let Ok(value) = token.parse::<f64>() else {
                    continue;
                };
                values.push(value);
                match (command, values.as_slice()) {
                    ('H', [x]) => add(*x, 0.0),
                    ('V', [y]) => add(0.0, *y),
                    ('A', [_, _, _, _, _, x, y]) => add(*x, *y),
                    ('H' | 'V' | 'A', _) => continue,
                    (_, [x, y]) => add(*x, *y),
                    _ => continue,
                }
                values.clear();
            }
        }
        Node::Image {
            x,
            y,
            width,
            height,
            ..
        } => {
            add(*x, *y);
            add(x + width, y + height);
        }
        Node::Text { .. } | Node::Group { .. } => {}
    }
    region
}

fn write_drawingml_effect_definitions<W: Write>(
    output: &mut W,
    nodes: &[Node],
    page_width: f64,
    page_height: f64,
    precision: usize,
    emitted: &mut HashSet<String>,
) -> Result<()> {
    for node in nodes {
        let (id, meta, children) = match node {
            Node::Path { id, meta, .. }
            | Node::Text { id, meta, .. }
            | Node::Image { id, meta, .. } => (id, meta, None),
            Node::Group {
                id, meta, nodes, ..
            } => (id, meta, Some(nodes.as_slice())),
        };
        if let Some(filter_prefix) = drawingml_filter_prefix(meta)
            && emitted.insert(id.clone())
        {
            let shadow_values = meta.outer_shadow.as_ref().map(|shadow| {
                let angle = shadow.direction_degrees.to_radians();
                let distance = shadow.distance.clamp(0.0, 4_096.0);
                let blur_radius = shadow.blur_radius.clamp(0.0, 512.0);
                (
                    blur_radius,
                    distance * angle.cos(),
                    distance * angle.sin(),
                    blur_radius * 3.0 + distance + 1.0,
                )
            });
            let glow_radius = meta
                .glow
                .as_ref()
                .map_or(0.0, |glow| glow.radius.clamp(0.0, 512.0));
            let padding = shadow_values
                .map_or(0.0, |values| values.3)
                .max(glow_radius * 3.0 + 1.0);
            let [left, top, right, bottom] = effect_region(node, page_width, page_height);
            writeln!(
                output,
                "    <filter id=\"{}-{}\" filterUnits=\"userSpaceOnUse\" primitiveUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" color-interpolation-filters=\"sRGB\">",
                filter_prefix,
                escape_attr(id),
                number(left - padding, precision),
                number(top - padding, precision),
                number(right - left + padding * 2.0, precision),
                number(bottom - top + padding * 2.0, precision),
            )?;
            let image_input = write_image_color_effects(output, &meta.image_effects, precision)?;
            let image_input = if let Some(radius) = meta.soft_edge {
                // Measured in pictures that Word exported: half is seen 0.92
                // of the radius inside the edge.
                let radius = radius.clamp(0.0, 512.0);
                writeln!(
                    output,
                    "      <feMorphology in=\"SourceAlpha\" operator=\"erode\" radius=\"{}\" result=\"soft-body\"/>",
                    number(radius * 0.92, precision)
                )?;
                writeln!(
                    output,
                    "      <feGaussianBlur in=\"soft-body\" stdDeviation=\"{}\" result=\"soft-alpha\"/>",
                    number(radius / 3.0, precision)
                )?;
                writeln!(
                    output,
                    "      <feComposite in=\"{}\" in2=\"soft-alpha\" operator=\"in\" result=\"soft-edged\"/>",
                    image_input
                )?;
                "soft-edged".to_owned()
            } else {
                image_input
            };
            let alpha_input = if meta.image_effects.is_empty() && meta.soft_edge.is_none() {
                "SourceAlpha"
            } else {
                image_input.as_str()
            };
            if let (Some(shadow), Some((blur_radius, dx, dy, _))) =
                (&meta.outer_shadow, shadow_values)
            {
                writeln!(
                    output,
                    "      <feGaussianBlur in=\"{}\" stdDeviation=\"{}\" result=\"shadow-blur\"/>",
                    alpha_input,
                    number(blur_radius / 2.0, precision)
                )?;
                writeln!(
                    output,
                    "      <feOffset in=\"shadow-blur\" dx=\"{}\" dy=\"{}\" result=\"shadow-offset\"/>",
                    number(dx, precision),
                    number(dy, precision)
                )?;
                writeln!(
                    output,
                    "      <feFlood flood-color=\"{}\" flood-opacity=\"{}\" result=\"shadow-color\"/>",
                    escape_attr(&shadow.color),
                    number(shadow.opacity.clamp(0.0, 1.0), precision)
                )?;
                writeln!(
                    output,
                    "      <feComposite in=\"shadow-color\" in2=\"shadow-offset\" operator=\"in\" result=\"shadow\"/>"
                )?;
            }
            if let Some(glow) = &meta.glow {
                // Office fills half of the radius and lets the rest fade.
                writeln!(
                    output,
                    "      <feMorphology in=\"{}\" operator=\"dilate\" radius=\"{}\" result=\"glow-body\"/>",
                    alpha_input,
                    number(glow_radius / 2.0, precision)
                )?;
                writeln!(
                    output,
                    "      <feGaussianBlur in=\"glow-body\" stdDeviation=\"{}\" result=\"glow-blur\"/>",
                    number(glow_radius / 6.0, precision)
                )?;
                writeln!(
                    output,
                    "      <feFlood flood-color=\"{}\" flood-opacity=\"{}\" result=\"glow-color\"/>",
                    escape_attr(&glow.color),
                    number(glow.opacity.clamp(0.0, 1.0), precision)
                )?;
                writeln!(
                    output,
                    "      <feComposite in=\"glow-color\" in2=\"glow-blur\" operator=\"in\" result=\"glow\"/>"
                )?;
            }
            write!(output, "      <feMerge>")?;
            if meta.outer_shadow.is_some() {
                write!(output, "<feMergeNode in=\"shadow\"/>")?;
            }
            if meta.glow.is_some() {
                write!(output, "<feMergeNode in=\"glow\"/>")?;
            }
            writeln!(output, "<feMergeNode in=\"{}\"/></feMerge>", image_input)?;
            writeln!(output, "    </filter>")?;
        }
        if let Some(children) = children {
            write_drawingml_effect_definitions(
                output,
                children,
                page_width,
                page_height,
                precision,
                emitted,
            )?;
        }
    }
    Ok(())
}

fn write_image_color_effects<W: Write>(
    output: &mut W,
    effects: &[ImageColorEffect],
    precision: usize,
) -> Result<String> {
    let mut input = "SourceGraphic".to_owned();
    for (index, effect) in effects.iter().enumerate() {
        let number_index = index + 1;
        let result = format!("image-effect-{number_index}");
        match effect {
            ImageColorEffect::Duotone { dark, light } => {
                let dark = svg_hex_rgb(dark).unwrap_or([0.0; 3]);
                let light = svg_hex_rgb(light).unwrap_or([1.0; 3]);
                let gray = format!("{result}-gray");
                writeln!(
                    output,
                    "      <feColorMatrix in=\"{}\" type=\"matrix\" values=\"0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0 0 0 1 0\" result=\"{}\"/>",
                    input, gray
                )?;
                writeln!(
                    output,
                    "      <feComponentTransfer in=\"{}\" result=\"{}\"><feFuncR type=\"linear\" slope=\"{}\" intercept=\"{}\"/><feFuncG type=\"linear\" slope=\"{}\" intercept=\"{}\"/><feFuncB type=\"linear\" slope=\"{}\" intercept=\"{}\"/></feComponentTransfer>",
                    gray,
                    result,
                    number(light[0] - dark[0], precision + 2),
                    number(dark[0], precision + 2),
                    number(light[1] - dark[1], precision + 2),
                    number(dark[1], precision + 2),
                    number(light[2] - dark[2], precision + 2),
                    number(dark[2], precision + 2),
                )?;
            }
            ImageColorEffect::Grayscale => {
                writeln!(
                    output,
                    "      <feColorMatrix in=\"{}\" type=\"matrix\" values=\"0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0 0 0 1 0\" result=\"{}\"/>",
                    input, result
                )?;
            }
            ImageColorEffect::Threshold { level } => {
                let gray = format!("{result}-gray");
                writeln!(
                    output,
                    "      <feColorMatrix in=\"{}\" type=\"matrix\" values=\"0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0.2126 0.7152 0.0722 0 0 0 0 0 1 0\" result=\"{}\"/>",
                    input, gray
                )?;
                let intercept = number(0.5 - 255.0 * level.clamp(0.0, 1.0), precision);
                let channel = |name| {
                    format!(
                        "<feFunc{name} type=\"linear\" slope=\"255\" intercept=\"{intercept}\"/>"
                    )
                };
                writeln!(
                    output,
                    "      <feComponentTransfer in=\"{}\" result=\"{}\">{}{}{}</feComponentTransfer>",
                    gray,
                    result,
                    channel("R"),
                    channel("G"),
                    channel("B")
                )?;
            }
            ImageColorEffect::Luminance {
                brightness,
                contrast,
            } => {
                // Read off pictures that Office exported with -70%, 0 and
                // 30% contrast. At 100% only black and white are left.
                let contrast = contrast.clamp(-1.0, 0.999);
                let brightness = brightness.clamp(-1.0, 1.0);
                let (slope, lift) = if contrast > 0.0 {
                    let slope = (1.0 + contrast) / (1.0 - contrast.powi(4));
                    (slope, slope)
                } else {
                    (1.0 + contrast, 1.0 + contrast / 2.0)
                };
                let intercept = 0.5 - slope * 0.5 + brightness * lift;
                writeln!(
                    output,
                    "      <feComponentTransfer in=\"{}\" result=\"{}\"><feFuncR type=\"linear\" slope=\"{}\" intercept=\"{}\"/><feFuncG type=\"linear\" slope=\"{}\" intercept=\"{}\"/><feFuncB type=\"linear\" slope=\"{}\" intercept=\"{}\"/></feComponentTransfer>",
                    input,
                    result,
                    number(slope, precision + 2),
                    number(intercept, precision + 2),
                    number(slope, precision + 2),
                    number(intercept, precision + 2),
                    number(slope, precision + 2),
                    number(intercept, precision + 2),
                )?;
            }
            ImageColorEffect::ColorChange {
                from,
                to,
                to_opacity,
            } => {
                let target = format!("{result}-target");
                let difference = format!("{result}-difference");
                let distance = format!("{result}-distance");
                let mask = format!("{result}-mask");
                let replacement_color = format!("{result}-replacement-color");
                let replacement = format!("{result}-replacement");
                let remainder = format!("{result}-remainder");
                writeln!(
                    output,
                    "      <feFlood flood-color=\"{}\" result=\"{}\"/>",
                    escape_attr(from),
                    target
                )?;
                writeln!(
                    output,
                    "      <feBlend in=\"{}\" in2=\"{}\" mode=\"difference\" result=\"{}\"/>",
                    input, target, difference
                )?;
                writeln!(
                    output,
                    "      <feColorMatrix in=\"{}\" type=\"matrix\" values=\"0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 255 255 255 0 0\" result=\"{}\"/>",
                    difference, distance
                )?;
                writeln!(
                    output,
                    "      <feComponentTransfer in=\"{}\" result=\"{}\"><feFuncA type=\"linear\" slope=\"-1\" intercept=\"1\"/></feComponentTransfer>",
                    distance, mask
                )?;
                writeln!(
                    output,
                    "      <feFlood flood-color=\"{}\" flood-opacity=\"{}\" result=\"{}\"/>",
                    escape_attr(to),
                    number(to_opacity.clamp(0.0, 1.0), precision),
                    replacement_color
                )?;
                writeln!(
                    output,
                    "      <feComposite in=\"{}\" in2=\"{}\" operator=\"in\" result=\"{}\"/>",
                    replacement_color, mask, replacement
                )?;
                writeln!(
                    output,
                    "      <feComposite in=\"{}\" in2=\"{}\" operator=\"out\" result=\"{}\"/>",
                    input, mask, remainder
                )?;
                writeln!(
                    output,
                    "      <feMerge result=\"{}\"><feMergeNode in=\"{}\"/><feMergeNode in=\"{}\"/></feMerge>",
                    result, remainder, replacement
                )?;
            }
        }
        input = result;
    }
    Ok(input)
}

fn svg_hex_rgb(color: &str) -> Option<[f64; 3]> {
    Some(color::parse_rrggbb(color)?.map(|channel| f64::from(channel) / 255.0))
}

fn drawingml_filter_prefix(meta: &crate::ir::SourceMeta) -> Option<&'static str> {
    let shadow = meta.outer_shadow.is_some();
    let glow = meta.glow.is_some();
    let image = !meta.image_effects.is_empty();
    if meta.soft_edge.is_some() {
        return Some(if shadow || glow || image {
            "drawingml-effects"
        } else {
            "soft-edge"
        });
    }
    match (shadow, glow, image) {
        (false, false, false) => None,
        (true, false, false) => Some("outer-shadow"),
        (false, true, false) => Some("glow"),
        (false, false, true) => Some("image-effects"),
        _ => Some("drawingml-effects"),
    }
}

fn write_gradient_definitions<W: Write>(
    output: &mut W,
    node: &Node,
    gradient_index: &mut usize,
    precision: usize,
) -> Result<()> {
    match node {
        Node::Path { fill, stroke, .. } => {
            write_paint_gradient(output, fill, gradient_index, precision)?;
            write_paint_gradient(output, &stroke.paint, gradient_index, precision)?;
        }
        Node::Text { runs, stroke, .. } => {
            // In the order `write_node` uses them: the text's stroke, then
            // the fill of each run. Each gradient is numbered as it is
            // written, so a definition left out here shifts every later
            // `url(#gradient-N)` onto the wrong gradient.
            write_paint_gradient(output, &stroke.paint, gradient_index, precision)?;
            for run in runs {
                write_paint_gradient(output, &run.fill, gradient_index, precision)?;
            }
        }
        Node::Group { nodes, .. } => {
            for child in nodes {
                write_gradient_definitions(output, child, gradient_index, precision)?;
            }
        }
        Node::Image { .. } => {}
    }
    Ok(())
}

fn write_paint_gradient<W: Write>(
    output: &mut W,
    paint: &Paint,
    gradient_index: &mut usize,
    precision: usize,
) -> Result<()> {
    let (stops, closing_tag) = match paint {
        Paint::LinearGradient(gradient) => {
            *gradient_index += 1;
            writeln!(
                output,
                "    <linearGradient id=\"gradient-{}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">",
                gradient_index,
                number(gradient.x1, precision),
                number(gradient.y1, precision),
                number(gradient.x2, precision),
                number(gradient.y2, precision)
            )?;
            (&gradient.stops, "linearGradient")
        }
        Paint::RadialGradient(gradient) => {
            *gradient_index += 1;
            let (cx, cy) = (
                number(gradient.cx, precision),
                number(gradient.cy, precision),
            );
            let (fx, fy) = (
                number(gradient.fx, precision),
                number(gradient.fy, precision),
            );
            write!(
                output,
                "    <radialGradient id=\"gradient-{}\" gradientUnits=\"userSpaceOnUse\"",
                gradient_index,
            )?;
            // The focus defaults to the centre and its radius to zero.
            write_unless_default(output, "fx", &fx, &cx)?;
            write_unless_default(output, "fy", &fy, &cy)?;
            write_unless_default(output, "fr", &number(gradient.fr, precision), "0")?;
            write!(
                output,
                " cx=\"{cx}\" cy=\"{cy}\" r=\"{}\"",
                number(gradient.radius, precision)
            )?;
            if let Some(value) = compact::transform(gradient.transform, precision) {
                write!(output, " gradientTransform=\"{value}\"")?;
            }
            writeln!(output, ">")?;
            (&gradient.stops, "radialGradient")
        }
        _ => return Ok(()),
    };
    for stop in stops {
        write!(
            output,
            "      <stop offset=\"{}\" stop-color=\"{}\"",
            number(stop.offset.clamp(0.0, 1.0), precision),
            escape_attr(&stop.color),
        )?;
        write_unless_default(
            output,
            "stop-opacity",
            &number(stop.opacity.clamp(0.0, 1.0), precision),
            "1",
        )?;
        writeln!(output, "/>")?;
    }
    writeln!(output, "    </{closing_tag}>")?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_node<W: Write>(
    output: &mut W,
    node: &Node,
    depth: usize,
    gradient_index: &mut usize,
    precision: usize,
    scale: f64,
    context: &PageContext<'_>,
) -> Result<()> {
    let meta = match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    };
    let has_effect_wrapper = !meta.mask_id.is_empty()
        || (!meta.blend_mode.is_empty() && meta.blend_mode != "normal")
        || meta.isolation;
    let node_clip_id = match node {
        Node::Path { clip_id, .. }
        | Node::Text { clip_id, .. }
        | Node::Image { clip_id, .. }
        | Node::Group { clip_id, .. } => clip_id.as_deref(),
    };
    let mut parent_clips = parent_clip_chain(node_clip_id, context.clip_parents);
    // The innermost clip goes on the element itself when that means the same:
    // with no transform of its own the element's user space is the wrapper's,
    // and with no mask or blend wrapper nothing sits between them. One cell of
    // a worksheet then needs no group of its own. A `<use>` is moved by its
    // `x` and `y`, and browsers move its clip along with it.
    let own_transform = match node {
        Node::Path { transform, .. }
        | Node::Text { transform, .. }
        | Node::Image { transform, .. }
        | Node::Group { transform, .. } => *transform,
    };
    let is_use = matches!(node, Node::Image { href, width, height, meta, .. }
        if context.images.id_for(href, *width, *height, &meta.image_rendering).is_some());
    let own_clip =
        (!has_effect_wrapper && !is_use && compact::writes_as_identity(own_transform, precision))
            .then(|| parent_clips.pop())
            .flatten();
    let own_clip = own_clip.as_deref();
    for (index, parent_clip) in parent_clips.iter().enumerate() {
        write_indent(output, depth + index)?;
        writeln!(
            output,
            "<g clip-path=\"url(#{})\">",
            escape_attr(parent_clip)
        )?;
    }
    let effect_depth = depth + parent_clips.len();
    if has_effect_wrapper {
        write_indent(output, effect_depth)?;
        write!(output, "<g")?;
        if !meta.mask_id.is_empty() {
            write!(output, " mask=\"url(#{})\"", escape_attr(&meta.mask_id))?;
        }
        let blend = !meta.blend_mode.is_empty() && meta.blend_mode != "normal";
        if blend || meta.isolation {
            write!(output, " style=\"")?;
            if blend {
                write!(output, "mix-blend-mode:{}", escape_attr(&meta.blend_mode))?;
            }
            if meta.isolation {
                write!(output, "{}isolation:isolate", if blend { ";" } else { "" })?;
            }
            write!(output, "\"")?;
        }
        writeln!(output, ">")?;
    }
    let content_depth = effect_depth + usize::from(has_effect_wrapper);
    match node {
        Node::Path {
            id,
            d,
            fill_rule,
            fill,
            stroke,
            transform,
            clip_id: _,
            meta,
        } => {
            write_indent(output, content_depth)?;
            write_element_start(output, "path", id)?;
            let baked = bake_path_transform(d, *transform, fill, stroke, precision, scale);
            if let Some(data) = &baked {
                write!(output, " d=\"{data}\"")?;
            } else {
                let local_scale = scale * compact::matrix_scale(*transform);
                write_path_data(output, d, compact::local_precision(precision, local_scale))?;
            }
            // An empty rule is the IR's "not set"; `fill-rule=""` is not a
            // valid value, so it is written as the default by leaving it out.
            if !fill_rule.is_empty() && fill_rule != "nonzero" {
                write!(output, " fill-rule=\"{}\"", escape_attr(fill_rule))?;
            }
            if baked.is_none() {
                write_transform(output, *transform, precision)?;
            }
            write_paint_attributes(output, fill, gradient_index, precision, "fill")?;
            write_stroke_attributes(output, stroke, gradient_index, precision)?;
            write_common_attributes(output, own_clip, meta, id)?;
            writeln!(output, "/>")?;
        }
        Node::Text {
            id,
            x,
            y,
            runs,
            anchor,
            transform,
            opacity,
            stroke,
            clip_id: _,
            meta,
        } => {
            let parts = (context.text.in_pieces)
                .then(|| half_width_parts(runs).or_else(|| parts_at_commas(runs)))
                .flatten();
            let (runs, places) = parts
                .as_ref()
                .map_or((runs, &[][..]), |(runs, places)| (runs, places.as_slice()));
            let whole = joined_width(runs);
            let (starts, anchor) = match run_starts(*x, anchor, runs) {
                _ if whole.is_some() => (None, anchor),
                Some(starts) => (Some(starts), &TextAnchor::Start),
                None => match backward_starts(*x, anchor, runs) {
                    Some(starts) => (Some(starts), &TextAnchor::End),
                    None => (None, anchor),
                },
            };
            let x = starts
                .as_ref()
                .and_then(|starts| starts.first())
                .unwrap_or(x);
            let x_value = number(*x, precision);
            let y_value = number(*y, precision);
            write_indent(output, content_depth)?;
            write_element_start(output, "text", id)?;
            write_unless_default(output, "x", &x_value, "0")?;
            write_unless_default(output, "y", &y_value, "0")?;
            match anchor {
                TextAnchor::Start => {}
                TextAnchor::Middle => write!(output, " text-anchor=\"middle\"")?,
                TextAnchor::End => write!(output, " text-anchor=\"end\"")?,
            }
            if let Some(whole) = whole {
                let whole = number(whole, precision);
                write!(
                    output,
                    " textLength=\"{whole}\" lengthAdjust=\"spacingAndGlyphs\""
                )?;
            }
            write_transform(output, *transform, precision)?;
            write_unless_default(
                output,
                "opacity",
                &number(opacity.clamp(0.0, 1.0), precision),
                "1",
            )?;
            write_stroke_attributes(output, stroke, gradient_index, precision)?;
            write_common_attributes(output, own_clip, meta, id)?;
            // A list of positions counts the spaces that `xml:space` keeps.
            // resvg counts by the element's own `xml:space`, not the
            // `<tspan>`'s: a run that starts with a space had every glyph in
            // its neighbour's place. It also drops a space at the start or the
            // end of the text by the element's own, and with it what follows
            // an equation moved to the left.
            let at_the_edge = |run: Option<&crate::ir::TextRun>, edge: fn(&str) -> bool| {
                run.is_some_and(|run| edge(&run.text))
            };
            let preserved = at_the_edge(runs.first(), |text| text.starts_with(' '))
                || at_the_edge(runs.last(), |text| text.ends_with(' '))
                || runs
                    .iter()
                    .any(|run| has_position_list(run) && needs_preserved_space(&run.text, false));
            if preserved {
                write!(output, " xml:space=\"preserve\"")?;
            }
            // The runs follow each other with nothing between them. Text
            // between `<text>`, its `<tspan>`s and `</text>` is content: with
            // the default `xml:space` a newline and indent collapse to one
            // visible space, which doubled the space at every boundary between
            // runs and moved middle- and end-anchored text by half a space.
            write!(output, ">")?;
            let glyph_precision =
                compact::local_precision(precision, scale * compact::matrix_scale(*transform));
            for (index, run) in runs.iter().enumerate() {
                let positioned = has_glyph_positions(run);
                let one_list = has_position_list(run);
                let half_width = places.get(index).copied().flatten();
                write!(output, "<tspan")?;
                if let Some(start) = half_width {
                    write!(output, " x=\"{}\"", number(start, glyph_precision))?;
                } else if let Some(start) = starts.as_ref().and_then(|starts| starts.get(index))
                    && index > 0
                {
                    write!(output, " x=\"{}\"", number(*start, precision))?;
                }
                if !preserved && needs_preserved_space(&run.text, positioned && !one_list) {
                    write!(output, " xml:space=\"preserve\"")?;
                }
                if context.text.font_family != Some(run.font_family.as_str()) {
                    write!(
                        output,
                        " font-family=\"{}\"",
                        escape_attr(&quoted_families(&run.font_family))
                    )?;
                }
                let font_size = number(run.font_size, precision);
                if context.text.font_size.as_deref() != Some(font_size.as_str()) {
                    write!(output, " font-size=\"{font_size}\"")?;
                }
                let style = stand_in_style(run, half_width.is_some());
                if !style.is_empty() {
                    write!(output, " style=\"{style}\"")?;
                }
                if run.bold {
                    write!(output, " font-weight=\"700\"")?;
                }
                if run.italic {
                    write!(output, " font-style=\"italic\"")?;
                }
                match (run.underline, run.line_through) {
                    (true, true) => write!(output, " text-decoration=\"underline line-through\"")?,
                    (true, false) => write!(output, " text-decoration=\"underline\"")?,
                    (false, true) => write!(output, " text-decoration=\"line-through\"")?,
                    (false, false) => {}
                }
                write_unless_default(
                    output,
                    "baseline-shift",
                    &number(run.baseline_shift, precision),
                    "0",
                )?;
                if !positioned && run.word_spacing.is_finite() {
                    write_unless_default(
                        output,
                        "word-spacing",
                        &number(run.word_spacing, precision),
                        "0",
                    )?;
                }
                if let Some(target_advance) = run
                    .target_advance
                    .filter(|_| whole.is_none())
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .filter(|_| run.glyph_x_offsets.is_empty())
                    // What follows a space has a place of its own.
                    .filter(|_| starts.is_none() || !run.text.trim().is_empty())
                    // A dot stretched to the width of another is an ellipse.
                    .filter(|_| !is_one_sign(&run.text))
                {
                    write!(
                        output,
                        " textLength=\"{}\" lengthAdjust=\"{}\"",
                        number(target_advance, precision),
                        // resvg measures the text without its word spacing
                        // before it scales the glyphs, and with it after.
                        if run.word_spacing == 0.0 {
                            "spacingAndGlyphs"
                        } else {
                            "spacing"
                        }
                    )?;
                }
                write_paint_attributes(output, &run.fill, gradient_index, precision, "fill")?;
                if one_list {
                    // One `x` per character on the run itself places every
                    // glyph exactly where a `<tspan>` per character did, in a
                    // fraction of the bytes, and keeps the run one piece of
                    // selectable text.
                    let mut list = String::with_capacity(run.glyph_x_offsets.len() * 7);
                    for (index, x) in run.glyph_x_offsets.iter().enumerate() {
                        if index > 0 {
                            list.push(' ');
                        }
                        compact::push_number(&mut list, *x, glyph_precision, true);
                    }
                    write!(output, " x=\"{list}\">{}</tspan>", escape_text(&run.text))?;
                } else if positioned {
                    write!(output, ">")?;
                    for (character, x) in run.text.chars().zip(&run.glyph_x_offsets) {
                        let mut buf = [0u8; 4];
                        let char_str = character.encode_utf8(&mut buf);
                        write!(
                            output,
                            "<tspan x=\"{}\" y=\"{y_value}\">{}</tspan>",
                            number(*x, glyph_precision),
                            escape_text(char_str)
                        )?;
                    }
                    write!(output, "</tspan>")?;
                } else {
                    write!(output, ">{}</tspan>", escape_text(&run.text))?;
                }
            }
            writeln!(output, "</text>")?;
        }
        Node::Image {
            id,
            href,
            x,
            y,
            width,
            height,
            transform,
            opacity,
            clip_id: _,
            meta,
        } => {
            // Only SVG 2's `href`. Repeating the data URI in `xlink:href` for
            // pre-2019 renderers doubled the largest part of every page: on
            // image-heavy decks the duplicate was 40-48% of the output.
            write_indent(output, content_depth)?;
            // A picture that appears more than once on the page is written
            // once in `<defs>`; each copy is a `<use>` that keeps its own id,
            // position, transform, opacity and data attributes. `x`/`y` on
            // `<use>` translate after `transform`, as they do on `<image>`.
            let shared = context
                .images
                .id_for(href, *width, *height, &meta.image_rendering);
            if let Some(shared) = shared {
                write_element_start(output, "use", id)?;
                write!(output, " href=\"#docsvg-image-{shared}\"")?;
            } else {
                write_element_start(output, "image", id)?;
                write!(output, " href=\"{}\"", escape_attr(href))?;
            }
            write_unless_default(output, "x", &number(*x, precision), "0")?;
            write_unless_default(output, "y", &number(*y, precision), "0")?;
            if shared.is_none() {
                write!(
                    output,
                    " width=\"{}\" height=\"{}\"",
                    number(*width, precision),
                    number(*height, precision),
                )?;
            }
            write_transform(output, *transform, precision)?;
            write_unless_default(
                output,
                "opacity",
                &number(opacity.clamp(0.0, 1.0), precision),
                "1",
            )?;
            if shared.is_none() {
                write!(output, " preserveAspectRatio=\"none\"")?;
            }
            write_common_attributes(output, own_clip, meta, id)?;
            writeln!(output, "/>")?;
        }
        Node::Group {
            id,
            nodes,
            transform,
            opacity,
            clip_id: _,
            meta,
        } => {
            write_indent(output, content_depth)?;
            write_element_start(output, "g", id)?;
            write_transform(output, *transform, precision)?;
            write_unless_default(
                output,
                "opacity",
                &number(opacity.clamp(0.0, 1.0), precision),
                "1",
            )?;
            write_common_attributes(output, own_clip, meta, id)?;
            writeln!(output, ">")?;
            let child_scale = scale * compact::matrix_scale(*transform);
            for child in nodes {
                write_node(
                    output,
                    child,
                    content_depth + 1,
                    gradient_index,
                    precision,
                    child_scale,
                    context,
                )?;
            }
            write_indent(output, content_depth)?;
            writeln!(output, "</g>")?;
        }
    }
    if has_effect_wrapper {
        write_indent(output, effect_depth)?;
        writeln!(output, "</g>")?;
    }
    for index in (0..parent_clips.len()).rev() {
        write_indent(output, depth + index)?;
        writeln!(output, "</g>")?;
    }
    Ok(())
}

fn write_indent<W: Write>(output: &mut W, depth: usize) -> Result<()> {
    const SPACES: &[u8; 64] = b"                                                                ";
    let mut remaining = depth * 2;
    while remaining > 0 {
        let chunk = remaining.min(SPACES.len());
        output.write_all(&SPACES[..chunk])?;
        remaining -= chunk;
    }
    Ok(())
}

/// Whether a run's glyph positions can go in one `x` list on the run.
///
/// An `x` list gives a position to each character, and readers count those
/// characters the same way for most text. They do not all agree on
/// characters outside the Basic Multilingual Plane (UTF-16 surrogate pairs)
/// or on marks that combine with the character before them, so a run that
/// contains any of those keeps a `<tspan>` per character.
fn positions_fit_one_list(text: &str) -> bool {
    text.chars().all(|character| {
        let code = character as u32;
        !(code > 0xFFFF
            || (0x0300..=0x036F).contains(&code)
            || (0x0483..=0x0489).contains(&code)
            || (0x0590..=0x08FF).contains(&code)
            || (0x0900..=0x0DFF).contains(&code)
            || (0x0E00..=0x0FFF).contains(&code)
            || (0x1000..=0x109F).contains(&code)
            || (0x1100..=0x11FF).contains(&code)
            || (0x1700..=0x18AF).contains(&code)
            || (0x1A00..=0x1CFF).contains(&code)
            || (0x1DC0..=0x1DFF).contains(&code)
            || (0x200B..=0x200F).contains(&code)
            || (0x202A..=0x202E).contains(&code)
            || (0x2060..=0x206F).contains(&code)
            || (0x20D0..=0x20FF).contains(&code)
            || (0x302A..=0x302F).contains(&code)
            || (0x3099..=0x309A).contains(&code)
            || (0xA000..=0xABFF).contains(&code)
            || (0xD7B0..=0xD7FF).contains(&code)
            || (0xFB1D..=0xFDFF).contains(&code)
            || (0xFE00..=0xFE0F).contains(&code)
            || (0xFE20..=0xFE2F).contains(&code)
            || (0xFE70..=0xFEFF).contains(&code))
    })
}

/// What every node on a page may need to look up while it is written.
struct PageContext<'a> {
    clip_parents: &'a HashMap<String, Option<String>>,
    images: &'a SharedImages<'a>,
    text: &'a TextDefaults<'a>,
}

/// A list of font families with quotes around those that CSS cannot read
/// without, such as `Source Sans 3` or `Helvetica 45 Light`: a word of a bare
/// name must not start with a digit. One bad name makes a browser pass over
/// the whole list, the fallback included. The fonts that are as wide as one of
/// Office's follow it.
fn quoted_families(list: &str) -> Cow<'_, str> {
    let mut quote = None;
    let names = list
        .split(|character| {
            match quote {
                Some(open) if character == open => quote = None,
                None if matches!(character, '\'' | '"') => quote = Some(character),
                _ => {}
            }
            character == ',' && quote.is_none()
        })
        .collect::<Vec<_>>();
    let is_plain = |name: &str| {
        let name = name.trim();
        name.starts_with(['\'', '"']) || name.split_whitespace().all(is_css_identifier)
    };
    let stand_ins = |name: &str| {
        let name = name.trim().trim_matches(['\'', '"']);
        STAND_INS
            .iter()
            .find(|(office, _)| office.eq_ignore_ascii_case(name))
            .map_or([].as_slice(), |(_, others)| others)
    };
    let is_named = |other: &str| names.iter().any(|name| name.trim() == other);
    if names
        .iter()
        .all(|name| is_plain(name) && stand_ins(name).iter().all(|other| is_named(other)))
    {
        return Cow::Borrowed(list);
    }
    let mut written = Vec::with_capacity(names.len() + 1);
    for name in &names {
        written.push(if is_plain(name) {
            Cow::Borrowed(name.trim())
        } else {
            let name = name.trim().replace('\\', "\\\\").replace('\'', "\\'");
            Cow::Owned(format!("'{name}'"))
        });
        for other in stand_ins(name) {
            if !is_named(other) && !written.contains(&Cow::Borrowed(*other)) {
                written.push(Cow::Borrowed(other));
            }
        }
    }
    Cow::Owned(written.join(", "))
}

/// Whether CSS reads a word as a name.
fn is_css_identifier(word: &str) -> bool {
    let starts = |character: char| {
        character.is_ascii_alphabetic() || character == '_' || !character.is_ascii()
    };
    let rest = word.strip_prefix('-').unwrap_or(word);
    (rest.starts_with(starts) || word.starts_with("--"))
        && rest
            .chars()
            .all(|character| starts(character) || character.is_ascii_digit() || character == '-')
}

/// The font family and size most runs on a page use, written once on the
/// root `<svg>` and inherited by every run that uses them. A worksheet
/// repeated a 73-byte font list on each of its cells.
#[derive(Default)]
struct TextDefaults<'a> {
    font_family: Option<&'a str>,
    font_size: Option<String>,
    /// Text of a PDF page stays in one piece.
    in_pieces: bool,
}

impl TextDefaults<'_> {
    fn root_attributes(&self) -> String {
        let mut attributes = String::new();
        if let Some(family) = self.font_family {
            attributes.push_str(&format!(
                " font-family=\"{}\"",
                escape_attr(&quoted_families(family))
            ));
        }
        if let Some(size) = &self.font_size {
            attributes.push_str(&format!(" font-size=\"{size}\""));
        }
        attributes
    }
}

fn text_defaults(page: &Page, precision: usize) -> TextDefaults<'_> {
    fn visit<'a>(
        nodes: &'a [Node],
        precision: usize,
        families: &mut Vec<(&'a str, usize)>,
        sizes: &mut Vec<(String, usize)>,
        runs: &mut usize,
    ) {
        for node in nodes {
            match node {
                Node::Text { runs: text, .. } => {
                    for run in text {
                        *runs += 1;
                        tally(families, run.font_family.as_str());
                        tally(sizes, number(run.font_size, precision));
                    }
                }
                Node::Group { nodes, .. } => visit(nodes, precision, families, sizes, runs),
                _ => {}
            }
        }
    }
    fn tally<T: PartialEq>(counts: &mut Vec<(T, usize)>, value: T) {
        match counts.iter_mut().find(|(seen, _)| *seen == value) {
            Some((_, count)) => *count += 1,
            None => counts.push((value, 1)),
        }
    }
    /// The most common value, the first seen among equals, if writing it once
    /// is shorter than writing it on every run that uses it.
    fn most_common<T>(counts: Vec<(T, usize)>) -> Option<T> {
        let mut best: Option<(T, usize)> = None;
        for (value, count) in counts {
            if best.as_ref().is_none_or(|(_, most)| count > *most) {
                best = Some((value, count));
            }
        }
        best.filter(|(_, count)| *count >= 2)
            .map(|(value, _)| value)
    }
    let mut families = Vec::new();
    let mut sizes = Vec::new();
    let mut runs = 0;
    visit(&page.nodes, precision, &mut families, &mut sizes, &mut runs);
    for mask in &page.masks {
        visit(&mask.nodes, precision, &mut families, &mut sizes, &mut runs);
    }
    for pattern in &page.patterns {
        visit(
            &pattern.nodes,
            precision,
            &mut families,
            &mut sizes,
            &mut runs,
        );
    }
    // A run with no family would inherit the page's instead of the viewer's
    // own default, so then every run keeps its own.
    let family_everywhere = families.iter().all(|(family, _)| !family.is_empty());
    TextDefaults {
        in_pieces: page.source_format != "pdf",
        font_family: most_common(families).filter(|_| family_everywhere),
        font_size: most_common(sizes),
    }
}

/// Pictures that appear at least twice on a page with the same source and
/// size, each written once in `<defs>`.
#[derive(Default)]
struct SharedImages<'a> {
    ids: HashMap<ImageKey<'a>, usize>,
    /// In order of first appearance, so the output is deterministic.
    order: Vec<ImageKey<'a>>,
}

/// Some renderers take this value from the attribute and some, resvg among
/// them, from the style only.
const PIXELATED: &str = " image-rendering=\"pixelated\" style=\"image-rendering:pixelated\"";

/// `(href, width, height, rendering)`, the sizes by their bits: two copies
/// share a definition only when they are drawn at exactly the same size and
/// enlarged the same way. Not every renderer passes `image-rendering` on from
/// the reference to the picture, so the definition says it too.
type ImageKey<'a> = (&'a str, u64, u64, &'a str);

impl SharedImages<'_> {
    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    fn id_for(&self, href: &str, width: f64, height: f64, rendering: &str) -> Option<usize> {
        if self.order.is_empty() {
            return None;
        }
        self.ids
            .get(&(href, width.to_bits(), height.to_bits(), rendering))
            .copied()
    }
}

/// A picture shorter than this costs more as a definition plus a reference
/// than it saves by being written once.
const SHARED_IMAGE_MIN_HREF: usize = 64;

/// draw.io pages that repeat one icon hundreds of times, and documents that
/// stamp one logo or bullet picture across a page, otherwise carry the same
/// data URI once per copy.
fn shared_images(page: &Page) -> SharedImages<'_> {
    fn visit<'a>(
        nodes: &'a [Node],
        counts: &mut HashMap<ImageKey<'a>, usize>,
        order: &mut Vec<ImageKey<'a>>,
    ) {
        for node in nodes {
            match node {
                Node::Image {
                    href,
                    width,
                    height,
                    meta,
                    ..
                } if href.len() >= SHARED_IMAGE_MIN_HREF => {
                    let key = (
                        href.as_str(),
                        width.to_bits(),
                        height.to_bits(),
                        meta.image_rendering.as_str(),
                    );
                    let count = counts.entry(key).or_default();
                    *count += 1;
                    if *count == 2 {
                        order.push(key);
                    }
                }
                Node::Group { nodes, .. } => visit(nodes, counts, order),
                _ => {}
            }
        }
    }
    let mut counts = HashMap::new();
    let mut order = Vec::new();
    visit(&page.nodes, &mut counts, &mut order);
    for mask in &page.masks {
        visit(&mask.nodes, &mut counts, &mut order);
    }
    for pattern in &page.patterns {
        visit(&pattern.nodes, &mut counts, &mut order);
    }
    let ids = order
        .iter()
        .enumerate()
        .map(|(index, key)| (*key, index + 1))
        .collect();
    SharedImages { ids, order }
}

fn write_shared_images<W: Write>(
    output: &mut W,
    images: &SharedImages<'_>,
    precision: usize,
) -> Result<()> {
    for (index, (href, width, height, rendering)) in images.order.iter().enumerate() {
        let rendering = if *rendering == "pixelated" {
            PIXELATED
        } else {
            ""
        };
        writeln!(
            output,
            "    <image id=\"docsvg-image-{}\" href=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\"{rendering}/>",
            index + 1,
            escape_attr(href),
            number(f64::from_bits(*width), precision),
            number(f64::from_bits(*height), precision),
        )?;
    }
    Ok(())
}

fn parent_clip_chain(
    clip_id: Option<&str>,
    clip_parents: &HashMap<String, Option<String>>,
) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = clip_id.map(str::to_owned);
    while let Some(parent) = current {
        if result.contains(&parent) || result.len() >= 256 {
            break;
        }
        current = clip_parents.get(&parent).and_then(Clone::clone);
        result.push(parent);
    }
    result.reverse();
    result
}

fn write_common_attributes<W: Write>(
    output: &mut W,
    clip_id: Option<&str>,
    meta: &crate::ir::SourceMeta,
    node_id: &str,
) -> Result<()> {
    if let Some(clip_id) = clip_id {
        write!(output, " clip-path=\"url(#{})\"", escape_attr(clip_id))?;
    }
    if !meta.kind.is_empty() {
        write!(output, " data-content-kind=\"{}\"", escape_attr(&meta.kind))?;
    }
    if !meta.source_id.is_empty() {
        write!(
            output,
            " data-source-id=\"{}\"",
            escape_attr(&meta.source_id)
        )?;
    }
    if !meta.semantic_role.is_empty() {
        write!(
            output,
            " data-semantic-role=\"{}\"",
            escape_attr(&meta.semantic_role)
        )?;
    }
    if !meta.alt_text.is_empty() {
        write!(output, " aria-label=\"{}\"", escape_attr(&meta.alt_text))?;
    }
    if let Some(actual_text) = &meta.actual_text {
        write!(output, " data-actual-text=\"{}\"", escape_attr(actual_text))?;
        if actual_text.is_empty() {
            write!(output, " aria-hidden=\"true\"")?;
        }
    }
    if meta.image_rendering == "pixelated" {
        write!(output, "{PIXELATED}")?;
    } else if !meta.image_rendering.is_empty() {
        write!(
            output,
            " image-rendering=\"{}\"",
            escape_attr(&meta.image_rendering)
        )?;
    }
    if !meta.shape_rendering.is_empty() {
        write!(
            output,
            " shape-rendering=\"{}\"",
            escape_attr(&meta.shape_rendering)
        )?;
    }
    if let Some(filter_prefix) = drawingml_filter_prefix(meta) {
        write!(
            output,
            " filter=\"url(#{}-{})\"",
            filter_prefix,
            escape_attr(node_id)
        )?;
    }
    Ok(())
}

fn write_stroke_attributes<W: Write>(
    output: &mut W,
    stroke: &Stroke,
    gradient_index: &mut usize,
    precision: usize,
) -> Result<()> {
    // `stroke` is `none` unless something sets it, so an unstroked shape
    // needs no attribute at all.
    if matches!(stroke.paint, Paint::None) {
        return Ok(());
    }
    write_paint_attributes(output, &stroke.paint, gradient_index, precision, "stroke")?;
    write_unless_default(
        output,
        "stroke-width",
        &number(stroke.width, precision),
        "1",
    )?;
    match stroke.line_cap {
        LineCap::Butt => {}
        LineCap::Round => write!(output, " stroke-linecap=\"round\"")?,
        LineCap::Square => write!(output, " stroke-linecap=\"square\"")?,
    }
    match stroke.line_join {
        LineJoin::Miter => {}
        LineJoin::Round => write!(output, " stroke-linejoin=\"round\"")?,
        LineJoin::Bevel => write!(output, " stroke-linejoin=\"bevel\"")?,
    }
    // `Stroke::default()` leaves the limit at 0, and SVG rejects any limit
    // below 1, so such a value means "not set" and keeps the default of 4.
    if stroke.miter_limit >= 1.0 {
        write_unless_default(
            output,
            "stroke-miterlimit",
            &number(stroke.miter_limit, precision),
            "4",
        )?;
    }
    if !stroke.dash_array.is_empty() {
        let mut values = String::with_capacity(stroke.dash_array.len() * 4);
        for (index, value) in stroke.dash_array.iter().enumerate() {
            if index > 0 {
                values.push(' ');
            }
            compact::push_number(&mut values, *value, precision, false);
        }
        write!(output, " stroke-dasharray=\"{values}\"")?;
        write_unless_default(
            output,
            "stroke-dashoffset",
            &number(stroke.dash_offset, precision),
            "0",
        )?;
    }
    Ok(())
}

/// Whether the text is a bullet or another sign of its own.
fn is_one_sign(text: &str) -> bool {
    let mut characters = text.trim().chars();
    characters
        .next()
        .is_some_and(|first| !first.is_alphanumeric())
        && characters.next().is_none()
}

/// Whether a run says where each of its characters goes.
/// Where each run of a text starts, if all of them have a width to keep: where
/// a program sets a run closer or wider to fill that, it may leave the next one
/// where the run would have ended without (resvg does).
fn run_starts(x: f64, anchor: &TextAnchor, runs: &[crate::ir::TextRun]) -> Option<Vec<f64>> {
    if runs.len() < 2 {
        return None;
    }
    let mut at = 0.0;
    let mut starts = Vec::with_capacity(runs.len());
    for run in runs {
        starts.push(at);
        // Runs that are read from the right follow each other the other way.
        let forwards = !run.text.chars().any(
            |character| matches!(character, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'),
        );
        at += run
            .target_advance
            .filter(|width| width.is_finite() && *width > 0.0)
            .filter(|_| forwards && run.glyph_x_offsets.is_empty())?;
    }
    let left = match anchor {
        TextAnchor::Start => x,
        TextAnchor::Middle => x - at / 2.0,
        TextAnchor::End => x - at,
    };
    starts.iter_mut().for_each(|start| *start += left);
    Some(starts)
}

/// Whether text has only letters that are read from the right, and signs and
/// digits between them.
pub(crate) fn is_all_backward(text: &str) -> bool {
    let backward = |character: char| matches!(character, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}');
    text.chars().any(backward)
        && text
            .chars()
            .all(|character| backward(character) || !character.is_alphabetic())
}

/// How wide a line with Arabic letters is, if all its runs have a width to
/// keep and have to keep it together: words in another direction change the
/// order of the runs, and letters that join can't be moved apart to make room
/// for wider spaces.
fn joined_width(runs: &[crate::ir::TextRun]) -> Option<f64> {
    let joins = |run: &crate::ir::TextRun| crate::ooxml::arabic::joins(&run.text);
    let one_by_one = |run: &crate::ir::TextRun| {
        run.word_spacing == 0.0 && (runs.len() == 1 || is_all_backward(&run.text))
    };
    if !runs.iter().any(joins) || runs.iter().all(one_by_one) {
        return None;
    }
    runs.iter()
        .map(|run| {
            run.target_advance
                .filter(|width| width.is_finite() && *width > 0.0)
                .filter(|_| run.glyph_x_offsets.is_empty())
        })
        .sum::<Option<f64>>()
}

/// Where each run of a line that is read from the right ends at its right, if
/// all of them have a width to keep and none has words in another direction.
fn backward_starts(x: f64, anchor: &TextAnchor, runs: &[crate::ir::TextRun]) -> Option<Vec<f64>> {
    if runs.len() < 2 || !runs.iter().all(|run| is_all_backward(&run.text)) {
        return None;
    }
    let widths = runs
        .iter()
        .map(|run| {
            run.target_advance
                .filter(|width| width.is_finite() && *width > 0.0)
                .filter(|_| run.glyph_x_offsets.is_empty())
        })
        .collect::<Option<Vec<f64>>>()?;
    let whole = widths.iter().sum::<f64>();
    let mut at = match anchor {
        TextAnchor::Start => x + whole,
        TextAnchor::Middle => x + whole / 2.0,
        TextAnchor::End => x,
    };
    Some(
        widths
            .iter()
            .map(|width| {
                let right = at;
                at -= width;
                right
            })
            .collect(),
    )
}

/// Fonts that set every letter as wide as one of Office's, which computers
/// without Office may have. Arial, Times New Roman and Courier New need none:
/// what a program draws for `sans-serif`, `serif` and `monospace` is as wide.
const STAND_INS: [(&str, &[&str]); 5] = [
    ("arial narrow", &["'Liberation Sans Narrow'"]),
    ("calibri", &["Carlito"]),
    ("calibri light", &["Calibri", "Carlito"]),
    ("cambria", &["Caladea"]),
    ("georgia", &["Gelasio"]),
];

/// What the font that is shown in place of a missing one needs to look like
/// it. The font itself has no such shapes and weights, and stays as it is:
/// `font-synthesis` keeps browsers from making it heavier still.
fn stand_in_style(run: &crate::ir::TextRun, half_width: bool) -> String {
    use crate::ooxml::font_metrics::{east_asian_of, is_cjk, weight_of};

    let mut style = String::new();
    if is_set_closer(run) {
        style.push_str(crate::reverse::closer::CLOSER);
    } else if half_width {
        style.push_str("font-feature-settings:'hwid'");
    }
    let font = if run.text.chars().any(is_cjk) {
        east_asian_of(&run.font_family)
    } else {
        run.font_family.split(',').next().unwrap_or_default()
    };
    if !run.bold
        && let Some(weight) = weight_of(font)
    {
        if !style.is_empty() {
            style.push(';');
        }
        style.push_str(&format!(
            "font-weight:{weight};{}",
            crate::reverse::closer::AS_IS
        ));
    }
    style
}

/// Whether a run is filled with a gradient: these are numbered run by run, so
/// no run may be taken apart.
fn has_gradient_text(runs: &[crate::ir::TextRun]) -> bool {
    runs.iter().any(|run| {
        matches!(
            run.fill,
            Paint::LinearGradient(_) | Paint::RadialGradient(_)
        )
    })
}

/// Runs with a place for each character in a font that gives every letter half
/// an em (ＭＳ ゴシック), taken apart at their words, and where these start.
/// Where that font is missing, a letter of another one is as much as twice as
/// wide and lay over the next, so each word gets a width to fill instead.
#[allow(clippy::type_complexity)]
fn half_width_parts(
    runs: &[crate::ir::TextRun],
) -> Option<(Vec<crate::ir::TextRun>, Vec<Option<f64>>)> {
    use crate::ooxml::font_metrics::FontMetrics;

    let sets_half = |run: &crate::ir::TextRun| {
        has_position_list(run)
            && run.text.contains(|c: char| c.is_ascii_alphabetic())
            && FontMetrics::of(&run.font_family).is_half_width()
    };
    if !runs.iter().any(sets_half) || has_gradient_text(runs) {
        return None;
    }
    let (mut parts, mut places) = (Vec::new(), Vec::new());
    for run in runs {
        if !sets_half(run) {
            parts.push(run.clone());
            places.push(None);
            continue;
        }
        let half = run.font_size / 2.0;
        let text = run.text.chars().collect::<Vec<_>>();
        let offsets = &run.glyph_x_offsets;
        let mut from = 0;
        while from < text.len() {
            // A word, or what stands between two.
            let is_word = text[from].is_ascii_graphic();
            let to = text[from..]
                .iter()
                .position(|character| character.is_ascii_graphic() != is_word)
                .map_or(text.len(), |length| from + length);
            let word = &text[from..to];
            // Letters set wider apart have room enough.
            let fills = is_word
                && word.iter().any(char::is_ascii_alphabetic)
                && offsets[from..to]
                    .windows(2)
                    .all(|pair| (pair[1] - pair[0] - half).abs() < half * 0.04);
            let mut part = run.clone();
            part.text = word.iter().collect();
            if fills {
                part.glyph_x_offsets = Vec::new();
                part.target_advance = Some(offsets[to - 1] - offsets[from] + half);
                part.word_spacing = 0.0;
            } else {
                part.glyph_x_offsets = offsets[from..to].to_vec();
            }
            // What needs no width of its own stays in one piece.
            match (parts.last_mut(), places.last()) {
                (Some(last), Some(None)) if !fills && from > 0 => {
                    let last: &mut crate::ir::TextRun = last;
                    last.text.push_str(&part.text);
                    last.glyph_x_offsets.extend(part.glyph_x_offsets);
                }
                _ => {
                    places.push(fills.then(|| offsets[from]));
                    parts.push(part);
                }
            }
            from = to;
        }
    }
    Some((parts, places))
}

/// Runs with a width to fill in a font that sets Japanese close, taken apart
/// at their commas and full stops. That font leaves room behind these which
/// the close shapes of another do not have: all the text of the line moved up
/// and was drawn wider instead. Each part says where it starts, so this is for
/// text whose runs all have a width.
#[allow(clippy::type_complexity)]
fn parts_at_commas(
    runs: &[crate::ir::TextRun],
) -> Option<(Vec<crate::ir::TextRun>, Vec<Option<f64>>)> {
    use crate::ooxml::font_metrics::FontMetrics;

    let is_comma = |character: char| matches!(character, '、' | '。' | '，' | '．');
    let has_room = |run: &crate::ir::TextRun| {
        let inner = run.text.trim_end_matches(is_comma);
        inner.contains(is_comma) && FontMetrics::of(&run.font_family).is_proportional()
    };
    if !runs.iter().any(has_room)
        || has_gradient_text(runs)
        || (runs.iter()).any(|run| run.target_advance.is_none() || has_glyph_positions(run))
    {
        return None;
    }
    let mut parts = Vec::new();
    for run in runs {
        if !has_room(run) {
            parts.push(run.clone());
            continue;
        }
        let metrics = (FontMetrics::of(&run.font_family).bold(run.bold)).italic(run.italic);
        // What makes the run wider than its characters is shared out.
        let natural = metrics.width(&run.text);
        let share = run.target_advance.unwrap_or_default() / natural.max(f64::EPSILON);
        for text in run.text.split_inclusive(is_comma) {
            let words = text.trim_end_matches(is_comma);
            for text in [words, &text[words.len()..]] {
                if !text.is_empty() {
                    let mut part = run.clone();
                    part.text = text.to_owned();
                    part.target_advance = Some(metrics.width(text) * share);
                    parts.push(part);
                }
            }
        }
    }
    let places = vec![None; parts.len()];
    Some((parts, places))
}

/// Whether the text is meant for a font that gives kana and brackets less
/// room than an em. Where that font is missing, one that has such shapes too
/// should use them.
fn is_set_closer(run: &crate::ir::TextRun) -> bool {
    use crate::ooxml::font_metrics::FontMetrics;

    run.text.chars().any(|character| character >= '\u{2010}')
        && FontMetrics::of(&run.font_family).is_proportional()
}

fn has_glyph_positions(run: &crate::ir::TextRun) -> bool {
    !run.glyph_x_offsets.is_empty()
        && run.text.chars().count() == run.glyph_x_offsets.len()
        && run.glyph_x_offsets.iter().all(|value| value.is_finite())
}

/// Whether those places are written as one `x` list on the run.
fn has_position_list(run: &crate::ir::TextRun) -> bool {
    has_glyph_positions(run) && positions_fit_one_list(&run.text)
}

/// Whether a run's text reads differently without `xml:space="preserve"`.
/// By default a tab or line break becomes a space, spaces next to each other
/// collapse to one and the text's leading and trailing spaces go. A run with
/// none of those, and with single spaces only between other characters,
/// reads the same either way. A run written one `<tspan>` per character keeps
/// it whenever it has any space, which would otherwise be a span of its own.
fn needs_preserved_space(text: &str, per_character: bool) -> bool {
    if per_character {
        return text.chars().any(char::is_whitespace);
    }
    text.starts_with(' ')
        || text.ends_with(' ')
        || text.contains("  ")
        || text.contains(['\t', '\n', '\r'])
}

fn write_paint_attributes<W: Write>(
    output: &mut W,
    paint: &Paint,
    gradient_index: &mut usize,
    precision: usize,
    attribute: &str,
) -> Result<()> {
    match paint {
        Paint::None => write!(output, " {attribute}=\"none\"")?,
        Paint::Solid { color, opacity } => {
            write!(output, " {attribute}=\"{}\"", escape_attr(color))?;
            write_opacity(output, attribute, *opacity, precision)?;
        }
        Paint::LinearGradient(_) | Paint::RadialGradient(_) => {
            *gradient_index += 1;
            write!(output, " {attribute}=\"url(#gradient-{gradient_index})\"")?;
        }
        Paint::PatternRef { id, opacity } => {
            write!(output, " {attribute}=\"url(#{})\"", escape_attr(id))?;
            write_opacity(output, attribute, *opacity, precision)?;
        }
    }
    Ok(())
}

/// ` fill-opacity` or ` stroke-opacity`, unless it is fully opaque.
fn write_opacity<W: Write>(
    output: &mut W,
    attribute: &str,
    opacity: f64,
    precision: usize,
) -> Result<()> {
    let value = number(opacity.clamp(0.0, 1.0), precision);
    if value != "1" {
        write!(output, " {attribute}-opacity=\"{value}\"")?;
    }
    Ok(())
}

fn has_gradients(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Path { fill, stroke, .. } => {
            matches!(fill, Paint::LinearGradient(_) | Paint::RadialGradient(_))
                || matches!(
                    stroke.paint,
                    Paint::LinearGradient(_) | Paint::RadialGradient(_)
                )
        }
        Node::Text { runs, stroke, .. } => {
            matches!(
                stroke.paint,
                Paint::LinearGradient(_) | Paint::RadialGradient(_)
            ) || runs.iter().any(|run| {
                matches!(
                    run.fill,
                    Paint::LinearGradient(_) | Paint::RadialGradient(_)
                )
            })
        }
        Node::Group { nodes, .. } => has_gradients(nodes),
        Node::Image { .. } => false,
    })
}

fn has_drawingml_effects(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Path { meta, .. } | Node::Text { meta, .. } | Node::Image { meta, .. } => {
            drawingml_filter_prefix(meta).is_some()
        }
        Node::Group { nodes, meta, .. } => {
            drawingml_filter_prefix(meta).is_some() || has_drawingml_effects(nodes)
        }
    })
}

pub(crate) fn convert(
    path: &std::path::Path,
    options: &crate::convert::ConvertOptions,
    sink: &mut dyn crate::convert::PageConsumer,
) -> Result<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut source_bytes = Vec::new();
    Read::take(&mut file, options.max_input_bytes.saturating_add(1))
        .read_to_end(&mut source_bytes)?;
    if source_bytes.len() as u64 > options.max_input_bytes {
        return Err(crate::error::Error::LimitExceeded(format!(
            "SVG input exceeds maximum bytes ({})",
            options.max_input_bytes
        )));
    }
    let bytes = if crate::svgz::is_compressed(&source_bytes) {
        crate::svgz::decompress(&source_bytes, options.max_input_bytes)?
    } else {
        source_bytes
    };
    crate::reverse::validate_svg_document(&bytes, 0)?;
    let svg_str = std::str::from_utf8(&bytes)
        .map_err(|e| crate::error::Error::InvalidInput(format!("SVG is not valid UTF-8: {e}")))?;

    let doc = parse_svg_elements(svg_str)?;
    let mut page = Page::new(1, doc.width, doc.height, "SVG");
    page.embedded_source = Some(svg_str.to_string());
    let user_to_page = root_view_box_transform(svg_str, doc.width, doc.height);
    page.source_space = Some(crate::ir::SourceSpace {
        name: "svg-user-space".into(),
        unit: "user-unit".into(),
        to_page: user_to_page,
        visible_box: None,
        rotation: 0,
    });

    for (i, elem) in doc.elements.into_iter().enumerate() {
        match elem {
            SvgElement::Line {
                p1,
                p2,
                stroke_color,
                stroke_width,
                ..
            } => {
                page.nodes.push(Node::Path {
                    id: format!("svg-line-{}", i + 1),
                    d: format!("M {} {} L {} {}", p1.x, p1.y, p2.x, p2.y),
                    fill_rule: "nonzero".into(),
                    fill: Paint::None,
                    stroke: Stroke {
                        paint: stroke_color
                            .map(|c| Paint::solid(format!("#{c:06x}")))
                            .unwrap_or_else(|| Paint::solid("#000000")),
                        width: stroke_width.max(0.1),
                        ..Stroke::default()
                    },
                    transform: crate::ir::IDENTITY,
                    clip_id: None,
                    meta: crate::ir::SourceMeta::default(),
                });
            }
            SvgElement::Rect {
                x,
                y,
                width,
                height,
                stroke_color,
                fill_color,
                ..
            } => {
                let fill = fill_color
                    .map(|c| Paint::solid(format!("#{c:06x}")))
                    .unwrap_or(Paint::None);
                let stroke = stroke_color
                    .map(|c| Stroke {
                        paint: Paint::solid(format!("#{c:06x}")),
                        width: 1.0,
                        ..Stroke::default()
                    })
                    .unwrap_or_default();
                page.nodes.push(Node::Path {
                    id: format!("svg-rect-{}", i + 1),
                    d: format!("M {x} {y} h {width} v {height} h -{width} Z"),
                    fill_rule: "nonzero".into(),
                    fill,
                    stroke,
                    transform: crate::ir::IDENTITY,
                    clip_id: None,
                    meta: crate::ir::SourceMeta::default(),
                });
            }
            SvgElement::Circle {
                center,
                radius,
                stroke_color,
                fill_color,
                ..
            } => {
                let fill = fill_color
                    .map(|c| Paint::solid(format!("#{c:06x}")))
                    .unwrap_or(Paint::None);
                let stroke = stroke_color
                    .map(|c| Stroke {
                        paint: Paint::solid(format!("#{c:06x}")),
                        width: 1.0,
                        ..Stroke::default()
                    })
                    .unwrap_or_default();
                let r = radius;
                let cx = center.x;
                let cy = center.y;
                page.nodes.push(Node::Path {
                    id: format!("svg-circle-{}", i + 1),
                    d: format!(
                        "M {} {} m -{}, 0 a {},{} 0 1,0 {},0 a {},{} 0 1,0 -{},0",
                        cx,
                        cy,
                        r,
                        r,
                        r,
                        r * 2.0,
                        r,
                        r,
                        r * 2.0
                    ),
                    fill_rule: "nonzero".into(),
                    fill,
                    stroke,
                    transform: crate::ir::IDENTITY,
                    clip_id: None,
                    meta: crate::ir::SourceMeta::default(),
                });
            }
            SvgElement::Polyline {
                points,
                is_closed,
                stroke_color,
                fill_color,
                ..
            } => {
                if points.is_empty() {
                    continue;
                }
                let mut d = format!("M {} {}", points[0].x, points[0].y);
                for pt in &points[1..] {
                    d.push_str(&format!(" L {} {}", pt.x, pt.y));
                }
                if is_closed {
                    d.push_str(" Z");
                }
                let fill = fill_color
                    .map(|c| Paint::solid(format!("#{c:06x}")))
                    .unwrap_or(Paint::None);
                let stroke = stroke_color
                    .map(|c| Stroke {
                        paint: Paint::solid(format!("#{c:06x}")),
                        width: 1.0,
                        ..Stroke::default()
                    })
                    .unwrap_or_default();
                page.nodes.push(Node::Path {
                    id: format!("svg-poly-{}", i + 1),
                    d,
                    fill_rule: "nonzero".into(),
                    fill,
                    stroke,
                    transform: crate::ir::IDENTITY,
                    clip_id: None,
                    meta: crate::ir::SourceMeta::default(),
                });
            }
            SvgElement::Text {
                pos,
                font_size,
                color,
                content,
                ..
            } => {
                let fill = color
                    .map(|c| Paint::solid(format!("#{c:06x}")))
                    .unwrap_or_else(|| Paint::solid("#000000"));
                page.nodes.push(Node::Text {
                    id: format!("svg-text-{}", i + 1),
                    x: pos.x,
                    y: pos.y,
                    runs: vec![crate::ir::TextRun {
                        text: content,
                        font_size,
                        fill,
                        ..crate::ir::TextRun::default()
                    }],
                    anchor: TextAnchor::Start,
                    transform: crate::ir::IDENTITY,
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: crate::ir::SourceMeta::default(),
                });
            }
        }
    }

    // The reader gives coordinates in the root's user space. A viewBox that
    // does not start at 0,0, or that the width and height scale, places that
    // space on the page; without this the drawing sat off the page.
    if user_to_page != crate::ir::IDENTITY {
        let nodes = std::mem::take(&mut page.nodes);
        page.nodes.push(Node::Group {
            id: "svg-view-box".into(),
            nodes,
            transform: user_to_page,
            opacity: 1.0,
            clip_id: None,
            meta: crate::ir::SourceMeta::default(),
        });
    }

    sink.consume(page)?;
    Ok(Vec::new())
}

/// The matrix the root `<svg>` element's `viewBox` and `preserveAspectRatio`
/// put between its user space and a page `width` by `height` points.
///
/// `none` stretches; every other alignment is treated as the default
/// `xMidYMid meet`, which scales uniformly and centres.
fn root_view_box_transform(svg: &str, width: f64, height: f64) -> Matrix {
    let mut reader = quick_xml::Reader::from_str(svg);
    let mut view_box = None;
    let mut stretch = false;
    loop {
        match reader.read_event() {
            Ok(
                quick_xml::events::Event::Start(element) | quick_xml::events::Event::Empty(element),
            ) => {
                if !element.local_name().as_ref().eq_ignore_ascii_case(b"svg") {
                    return crate::ir::IDENTITY;
                }
                for attribute in element.attributes().flatten() {
                    let value = String::from_utf8_lossy(&attribute.value).into_owned();
                    match attribute.key.as_ref() {
                        b"viewBox" | b"viewbox" => {
                            let parts: Vec<f64> = value
                                .split([' ', ',', '\t', '\n', '\r'])
                                .filter(|part| !part.is_empty())
                                .filter_map(|part| part.parse().ok())
                                .collect();
                            if parts.len() == 4
                                && parts.iter().all(|value| value.is_finite())
                                && parts[2] > 0.0
                                && parts[3] > 0.0
                            {
                                view_box = Some([parts[0], parts[1], parts[2], parts[3]]);
                            }
                        }
                        b"preserveAspectRatio" => {
                            stretch = value.split_whitespace().next() == Some("none");
                        }
                        _ => {}
                    }
                }
                break;
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => return crate::ir::IDENTITY,
            Ok(_) => {}
        }
    }
    let Some([min_x, min_y, box_width, box_height]) = view_box else {
        return crate::ir::IDENTITY;
    };
    let (scale_x, scale_y) = (width / box_width, height / box_height);
    if !(scale_x.is_finite() && scale_y.is_finite()) {
        return crate::ir::IDENTITY;
    }
    let matrix = if stretch {
        [
            scale_x,
            0.0,
            0.0,
            scale_y,
            -min_x * scale_x,
            -min_y * scale_y,
        ]
    } else {
        let scale = scale_x.min(scale_y);
        [
            scale,
            0.0,
            0.0,
            scale,
            (width - box_width * scale) / 2.0 - min_x * scale,
            (height - box_height * scale) / 2.0 - min_y * scale,
        ]
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
    if matrix
        .iter()
        .zip(crate::ir::IDENTITY)
        .all(|(value, identity)| near(*value, identity))
    {
        crate::ir::IDENTITY
    } else {
        matrix
    }
}

/// Rough advance width of `text` at font size `size`, from character classes
/// rather than font metrics. Used where a box around text is needed without a
/// font: checks of generated SVG, prompt text positions and DXF text bounds.
/// Built for every target, the browser included.
pub(crate) fn estimate_text_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|character| {
            if character.is_whitespace() {
                0.28
            } else if (character as u32) >= 0x1100 {
                1.0
            } else if character.is_ascii_uppercase() || "mwMW@%".contains(character) {
                0.65
            } else {
                0.52
            }
        })
        .sum::<f64>()
        * size
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IDENTITY, Node, Page, SourceMeta, TextRun};

    #[test]
    fn families_that_css_cannot_read_bare_stand_in_quotes() {
        for (list, written) in [
            ("Arial, sans-serif", "Arial, sans-serif"),
            (
                "Calibri, Carlito, sans-serif",
                "Calibri, Carlito, sans-serif",
            ),
            (
                "Calibri Light, sans-serif",
                "Calibri Light, Calibri, Carlito, sans-serif",
            ),
            ("'Cambria', serif", "'Cambria', Caladea, serif"),
            (
                "ＭＳ 明朝, 'Yu Mincho', serif",
                "ＭＳ 明朝, 'Yu Mincho', serif",
            ),
            (
                "Helvetica 45 Light, sans-serif",
                "'Helvetica 45 Light', sans-serif",
            ),
            ("Source Sans 3", "'Source Sans 3'"),
            (
                "Franklin Gothic (Body), 'A, 3', x",
                "'Franklin Gothic (Body)', 'A, 3', x",
            ),
            ("ABCDEF+Arial", "'ABCDEF+Arial'"),
            ("-apple-system, Exo2", "-apple-system, Exo2"),
            ("Joe's 3", r"'Joe\'s 3'"),
            ("", ""),
        ] {
            assert_eq!(quoted_families(list), written);
        }
    }

    #[test]
    fn a_view_box_away_from_the_origin_is_placed_on_the_page() {
        assert_eq!(
            root_view_box_transform(r#"<svg viewBox="100 50 200 100"/>"#, 200.0, 100.0),
            [1.0, 0.0, 0.0, 1.0, -100.0, -50.0]
        );
        assert_eq!(
            root_view_box_transform(
                r#"<svg width="400" height="100" viewBox="0 0 200 100"/>"#,
                400.0,
                100.0
            ),
            [1.0, 0.0, 0.0, 1.0, 100.0, 0.0]
        );
        assert_eq!(
            root_view_box_transform(
                r#"<svg preserveAspectRatio="none" viewBox="0 0 200 100"/>"#,
                400.0,
                100.0
            ),
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        );
        assert_eq!(
            root_view_box_transform(r#"<svg viewBox="0 0 10 10"/>"#, 10.0, 10.0),
            IDENTITY
        );
    }

    #[test]
    fn integer_precision_preserves_page_dimensions_and_coordinates() {
        let page = Page::new(1, 100.0, 200.0, "test");
        let mut output = Vec::new();
        write_page(
            &page,
            &mut output,
            SvgOptions {
                precision: 0,
                ..SvgOptions::default()
            },
        )
        .unwrap();
        let svg = String::from_utf8(output).unwrap();
        assert!(svg.contains("width=\"100pt\" height=\"200pt\" viewBox=\"0 0 100 200\""));
        assert_eq!(number(-120.0, 0), "-120");
        assert_eq!(number(10.4, 0), "10");
        assert_eq!(number(0.0, 0), "0");
        assert_eq!(number(100.0, usize::MAX), "100");
    }

    #[test]
    fn serializer_escapes_text_and_is_deterministic() {
        let mut page = Page::new(1, 100.0, 50.0, "test");
        page.nodes.push(Node::Text {
            id: "t1".into(),
            x: 4.0,
            y: 12.0,
            runs: vec![TextRun {
                text: "A < B & C".into(),
                ..TextRun::default()
            }],
            anchor: TextAnchor::Start,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        });
        let mut first = Vec::new();
        let mut second = Vec::new();
        write_page(&page, &mut first, SvgOptions::default()).unwrap();
        write_page(&page, &mut second, SvgOptions::default()).unwrap();
        assert_eq!(first, second);
        let svg = String::from_utf8(first).unwrap();
        assert!(svg.contains("A &lt; B &amp; C"));
    }

    fn path(id: &str, transform: Matrix, clip: Option<&str>, fill: Paint) -> Node {
        Node::Path {
            id: id.into(),
            d: "M 0 10 L 20 10 L 20 30 Z".into(),
            fill_rule: "nonzero".into(),
            fill,
            stroke: Stroke::default(),
            transform,
            clip_id: clip.map(Into::into),
            meta: SourceMeta::default(),
        }
    }

    fn solid() -> Paint {
        Paint::Solid {
            color: "#112233".into(),
            opacity: 1.0,
        }
    }

    #[test]
    fn a_gradient_stroke_on_text_is_defined_and_later_gradients_keep_their_ids() {
        let gradient = |color: &str| {
            Paint::LinearGradient(Box::new(crate::ir::LinearGradient {
                x1: 0.0,
                y1: 0.0,
                x2: 10.0,
                y2: 0.0,
                stops: vec![crate::ir::GradientStop {
                    offset: 0.0,
                    color: color.into(),
                    opacity: 1.0,
                }],
            }))
        };
        let mut page = Page::new(1, 100.0, 50.0, "test");
        page.nodes.push(Node::Text {
            id: "outlined".into(),
            x: 0.0,
            y: 20.0,
            runs: vec![TextRun {
                text: "Hi".into(),
                font_size: 12.0,
                fill: solid(),
                ..TextRun::default()
            }],
            anchor: TextAnchor::Start,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke {
                paint: gradient("#ff0000"),
                ..Stroke::default()
            },
            clip_id: None,
            meta: SourceMeta::default(),
        });
        page.nodes
            .push(path("filled", IDENTITY, None, gradient("#0000ff")));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        for index in 1..=2 {
            assert!(
                svg.contains(&format!("id=\"gradient-{index}\"")),
                "gradient-{index} is not defined: {svg}"
            );
        }
        assert!(!svg.contains("gradient-3"), "{svg}");
        let text = svg.split("<text").nth(1).unwrap();
        assert!(text.contains("stroke=\"url(#gradient-1)\""), "{svg}");
        let filled = svg.split("id=\"filled\"").nth(1).unwrap();
        assert!(filled.contains("fill=\"url(#gradient-2)\""), "{svg}");
        // gradient-2 is the blue one the rectangle was given.
        let second = svg.split("id=\"gradient-2\"").nth(1).unwrap();
        assert!(
            second
                .split("</linearGradient>")
                .next()
                .unwrap()
                .contains("#0000ff")
        );
    }

    #[test]
    fn clips_sit_on_the_element_unless_its_own_transform_or_effects_differ() {
        let mut page = Page::new(1, 100.0, 50.0, "test");
        page.clips.push(crate::ir::ClipPath {
            id: "outer".into(),
            d: "M 0 0 L 50 0 L 50 50 Z".into(),
            transform: IDENTITY,
            fill_rule: "nonzero".into(),
            parent_id: None,
            additional_paths: Vec::new(),
        });
        page.clips.push(crate::ir::ClipPath {
            id: "inner".into(),
            parent_id: Some("outer".into()),
            ..page.clips[0].clone()
        });
        page.nodes
            .push(path("plain", IDENTITY, Some("inner"), solid()));
        page.nodes.push(path(
            "moved",
            [2.0, 0.0, 0.0, 2.0, 5.0, 0.0],
            Some("outer"),
            solid(),
        ));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        // The parent clip still wraps; the element's own clip is on it.
        assert!(
            svg.contains("<g clip-path=\"url(#outer)\">\n    <path id=\"plain\" d=\"M0 10h20v20Z\" fill=\"#112233\" clip-path=\"url(#inner)\"/>"),
            "{svg}"
        );
        // A clip is drawn in the user space of the element it sits on, which
        // a transform of the element's own would move.
        assert!(
            svg.contains("<g clip-path=\"url(#outer)\">\n    <path id=\"moved\""),
            "{svg}"
        );
        assert!(!svg.contains("moved\" d=\"M0 10h20v20Z\" transform=\"matrix(2 0 0 2 5 0)\" fill=\"#112233\" clip-path"));
    }

    #[test]
    fn a_mirror_moves_into_flat_path_data_and_nothing_else_does() {
        let flip = [1.0, 0.0, 0.0, -1.0, 0.0, 50.0];
        let pattern = Paint::PatternRef {
            id: "hatch".into(),
            opacity: 1.0,
        };
        let mut page = Page::new(1, 100.0, 50.0, "test");
        page.nodes.push(path("flipped", flip, None, solid()));
        page.nodes.push(path("shaded", flip, None, pattern));
        page.nodes.push(path(
            "scaled",
            [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            None,
            solid(),
        ));
        page.nodes
            .push(path("moved", [1.0, 0.0, 0.0, 1.0, 3.0, 4.0], None, solid()));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        assert!(
            svg.contains("<path id=\"flipped\" d=\"M0 40h20V20Z\" fill=\"#112233\"/>"),
            "{svg}"
        );
        assert!(
            svg.contains("id=\"shaded\" d=\"M0 10h20v20Z\" transform=\"matrix(1 0 0 -1 0 50)\"")
        );
        assert!(svg.contains("id=\"scaled\" d=\"M0 10h20v20Z\" transform=\"scale(2)\""));
        assert!(svg.contains("id=\"moved\" d=\"M0 10h20v20Z\" transform=\"translate(3 4)\""));
    }

    #[test]
    fn huge_finite_coordinates_are_written_without_panicking() {
        // A reader that lets a coordinate such as 3.4e38 through used to
        // crash the whole conversion: numbers were formatted into a 32-byte
        // stack buffer. Every value must now come out as a well-formed page.
        for value in [1e30f64, -3.4e38, 1e300] {
            for precision in 0..=12 {
                let paint = Paint::Solid {
                    color: "#112233".into(),
                    opacity: 1.0,
                };
                let mut page = Page::new(1, value.abs(), value.abs(), "test");
                page.nodes.push(Node::Group {
                    id: "g".into(),
                    nodes: vec![Node::Path {
                        id: "p".into(),
                        d: format!("M 0 0 L {value} {value} L 1 {value} Z"),
                        fill_rule: "nonzero".into(),
                        fill: paint.clone(),
                        stroke: Stroke {
                            paint: paint.clone(),
                            width: value.abs(),
                            dash_array: vec![value.abs(), 1.0],
                            dash_offset: value,
                            ..Stroke::default()
                        },
                        transform: [1.0, 0.0, 0.0, -1.0, value, value],
                        clip_id: None,
                        meta: SourceMeta::default(),
                    }],
                    transform: [value, 0.0, 0.0, value, value, -value],
                    opacity: 1.0,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
                page.nodes.push(Node::Text {
                    id: "t".into(),
                    x: value,
                    y: -value,
                    runs: vec![TextRun {
                        text: "ab".into(),
                        font_size: value.abs(),
                        baseline_shift: value,
                        glyph_x_offsets: vec![value, -value],
                        fill: paint.clone(),
                        ..TextRun::default()
                    }],
                    anchor: TextAnchor::Start,
                    transform: [value, 0.0, 0.0, value, 0.0, 0.0],
                    opacity: 1.0,
                    stroke: Stroke::default(),
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
                page.nodes.push(Node::Image {
                    id: "i".into(),
                    href: "data:image/png;base64,AAAA".into(),
                    x: value,
                    y: value,
                    width: value.abs(),
                    height: value.abs(),
                    transform: IDENTITY,
                    opacity: 1.0,
                    clip_id: None,
                    meta: SourceMeta::default(),
                });
                let mut output = Vec::new();
                write_page(
                    &page,
                    &mut output,
                    SvgOptions {
                        precision,
                        ..SvgOptions::default()
                    },
                )
                .unwrap_or_else(|error| panic!("{value} at {precision}: {error}"));
                let svg = String::from_utf8(output).unwrap();
                let mut reader = quick_xml::Reader::from_str(&svg);
                loop {
                    match reader.read_event() {
                        Ok(quick_xml::events::Event::Eof) => break,
                        Ok(_) => {}
                        Err(error) => panic!("{value} at {precision}: {error}\n{svg}"),
                    }
                }
                assert!(svg.contains("</svg>"));
            }
        }
    }

    #[test]
    fn a_picture_repeated_on_a_page_is_defined_once_and_used() {
        let icon = format!("data:image/png;base64,{}", "iVBORw0KGgo".repeat(10));
        let other = format!("data:image/png;base64,{}", "R0lGODlh".repeat(10));
        let image = |id: &str, href: &str, x: f64, width: f64| Node::Image {
            id: id.into(),
            href: href.into(),
            x,
            y: 5.0,
            width,
            height: 48.0,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 10.0],
            opacity: 0.5,
            clip_id: None,
            meta: SourceMeta::default(),
        };
        let mut page = Page::new(1, 400.0, 100.0, "test");
        page.nodes.push(image("a", &icon, 0.0, 48.0));
        page.nodes.push(Node::Group {
            id: "g".into(),
            nodes: vec![image("b", &icon, 60.0, 48.0)],
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta::default(),
        });
        // Same picture at another size, and a picture that appears once,
        // keep their own `<image>`.
        page.nodes.push(image("c", &icon, 120.0, 24.0));
        page.nodes.push(image("d", &other, 180.0, 48.0));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();

        assert_eq!(svg.matches(icon.as_str()).count(), 2, "{svg}");
        assert_eq!(svg.matches(other.as_str()).count(), 1, "{svg}");
        assert!(svg.contains(&format!(
            "<defs>\n    <image id=\"docsvg-image-1\" href=\"{icon}\" width=\"48\" height=\"48\" preserveAspectRatio=\"none\"/>"
        )));
        assert!(svg.contains(
            "<use id=\"a\" href=\"#docsvg-image-1\" y=\"5\" transform=\"translate(0 10)\" opacity=\"0.5\""
        ), "{svg}");
        assert!(
            svg.contains("<use id=\"b\" href=\"#docsvg-image-1\" x=\"60\" y=\"5\""),
            "{svg}"
        );
        assert!(svg.contains(&format!("<image id=\"c\" href=\"{icon}\" x=\"120\"")));
        assert!(svg.contains(&format!("<image id=\"d\" href=\"{other}\" x=\"180\"")));

        // A page without repeats has no extra definitions at all.
        let mut single = Page::new(1, 100.0, 100.0, "test");
        single.nodes.push(image("a", &icon, 0.0, 48.0));
        let mut output = Vec::new();
        write_page(&single, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        assert!(!svg.contains("<defs>") && !svg.contains("<use"), "{svg}");
    }

    #[test]
    fn a_font_that_stands_in_for_a_missing_one_has_its_shapes_and_weight() {
        let style = |family: &str, text: &str, bold: bool| {
            let mut page = Page::new(1, 100.0, 50.0, "test");
            let run = TextRun {
                text: text.to_owned(),
                font_family: family.to_owned(),
                bold,
                ..TextRun::default()
            };
            page.nodes.push(Node::Text {
                id: "a".into(),
                x: 0.0,
                y: 10.0,
                runs: vec![run],
                anchor: TextAnchor::Start,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta::default(),
            });
            let mut output = Vec::new();
            write_page(&page, &mut output, SvgOptions::default()).unwrap();
            let svg = String::from_utf8(output).unwrap();
            let style = svg.split(" style=\"").nth(1)?;
            style.split('"').next().map(str::to_owned)
        };
        let style = |family, text, bold| style(family, text, bold).unwrap_or_default();
        let closer = "font-feature-settings:'palt'";
        assert_eq!(
            style("ＭＳ Ｐゴシック, sans-serif", "「図」", false),
            closer
        );
        // Not Latin text, nor a font that gives each character an em.
        assert_eq!(style("ＭＳ Ｐゴシック, sans-serif", "Total 1", false), "");
        assert_eq!(style("ＭＳ ゴシック, sans-serif", "「図」", false), "");
        // The weight is that of the font which sets the text.
        let heavy = "font-weight:700;font-synthesis:none";
        let list = "Arial, HGPｺﾞｼｯｸE, sans-serif";
        assert_eq!(style(list, "「図」", false), format!("{closer};{heavy}"));
        assert_eq!(style(list, "Total 1", false), "");
        assert_eq!(style("ＨＧ明朝Ｅ, serif", "図", false), heavy);
        assert_eq!(
            style("Calibri Light, sans-serif", "Total 1", false),
            "font-weight:300;font-synthesis:none"
        );
        // Bold text says so itself.
        assert_eq!(style(list, "「図」", true), closer);
    }

    #[test]
    fn a_word_in_a_font_of_half_width_letters_fills_its_width() {
        let written = |family: &str, text: &str| {
            let mut page = Page::new(1, 100.0, 50.0, "test");
            let mut x = 10.0;
            let offsets = text.chars().map(|character| {
                let start = x;
                x += if character.is_ascii() { 5.0 } else { 10.0 };
                start
            });
            let run = TextRun {
                glyph_x_offsets: offsets.collect(),
                text: text.to_owned(),
                font_family: family.to_owned(),
                font_size: 10.0,
                ..TextRun::default()
            };
            page.nodes.push(Node::Text {
                id: "a".into(),
                x: 10.0,
                y: 10.0,
                runs: vec![run],
                anchor: TextAnchor::Start,
                transform: IDENTITY,
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta::default(),
            });
            let mut output = Vec::new();
            write_page(&page, &mut output, SvgOptions::default()).unwrap();
            let svg = String::from_utf8(output).unwrap();
            svg.split("<tspan").skip(1).map(str::to_owned).collect()
        };
        let gothic = "ＭＳ ゴシック, sans-serif";
        let parts: Vec<String> = written(gothic, "平成H19年 5月");
        assert_eq!(parts.len(), 3, "{parts:?}");
        assert!(parts[0].contains(r#" x="10 20">平成<"#), "{parts:?}");
        for part in [r#" x="30""#, "'hwid'", r#" textLength="15""#, ">H19<"] {
            assert!(parts[1].contains(part), "{part} {parts:?}");
        }
        assert!(
            parts[2].contains(r#" x="45 55 60 65">年 5月<"#),
            "{parts:?}"
        );
        // Digits fit as they are, and other fonts have other letters.
        let whole: Vec<String> = written(gothic, "平成19年");
        assert_eq!(whole.len(), 1, "{whole:?}");
        let other: Vec<String> = written("Arial, sans-serif", "H19");
        assert_eq!(other.len(), 1, "{other:?}");
    }

    #[test]
    fn a_sign_of_its_own_is_not_stretched() {
        for (text, one) in [
            ("•", true),
            (" ● ", true),
            ("••", false),
            ("a", false),
            ("", false),
        ] {
            assert_eq!(is_one_sign(text), one, "{text}");
        }
    }

    #[test]
    fn commas_keep_their_room_in_a_font_that_sets_japanese_close() {
        let run = |family: &str, text: &str, width: f64| TextRun {
            text: text.to_owned(),
            font_family: family.to_owned(),
            font_size: 10.0,
            target_advance: Some(width),
            ..TextRun::default()
        };
        let parts = |runs: &[TextRun]| -> Option<Vec<(String, f64)>> {
            let (parts, _) = parts_at_commas(runs)?;
            let width = |part: &TextRun| (part.target_advance.unwrap() * 100.0).round() / 100.0;
            Some((parts.iter().map(|part| (part.text.clone(), width(part)))).collect())
        };
        let close = "ＭＳ Ｐゴシック, sans-serif";
        // Two kanji, a comma of 170 / 256 em, two kanji and a full stop.
        let line = run(close, "今日、明日。", 53.28);
        let wanted = [("今日", 20.0), ("、", 6.64), ("明日", 20.0), ("。", 6.64)];
        let wanted = wanted.map(|(text, width)| (text.to_owned(), width));
        assert_eq!(parts(std::slice::from_ref(&line)).unwrap(), wanted);
        // Nothing follows the only sign, or the font gives it a full em.
        assert!(parts(&[run(close, "今日。", 26.6)]).is_none());
        assert!(parts(&[run("ＭＳ ゴシック, sans-serif", "今日、明日", 50.0)]).is_none());
        // The places of all runs have to be known.
        let open = TextRun {
            target_advance: None,
            ..line.clone()
        };
        assert!(parts(&[line, open]).is_none());
    }

    #[test]
    fn the_common_font_is_written_once_and_spaces_are_preserved_only_where_they_matter() {
        let run = |text: &str, family: &str, size: f64| TextRun {
            text: text.into(),
            font_family: family.into(),
            font_size: size,
            ..TextRun::default()
        };
        let text = |id: &str, runs: Vec<TextRun>| Node::Text {
            id: id.into(),
            x: 0.0,
            y: 10.0,
            runs,
            anchor: TextAnchor::Start,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        };
        let calibri = "Calibri, 'Yu Gothic', sans-serif";
        let mut page = Page::new(1, 100.0, 50.0, "test");
        page.nodes
            .push(text("a", vec![run("Item 1", calibri, 11.0)]));
        page.nodes
            .push(text("b", vec![run("1065.57", calibri, 11.0)]));
        page.nodes
            .push(text("c", vec![run("  indented", calibri, 14.0)]));
        page.nodes
            .push(text("d", vec![run("Title", "Georgia", 11.0)]));
        page.nodes.push(text(
            "e",
            vec![run("a  b", calibri, 11.0), run("tab\there", calibri, 11.0)],
        ));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();

        assert!(
            svg.contains(
                " font-family=\"Calibri, Carlito, &apos;Yu Gothic&apos;, sans-serif\" font-size=\"11\">"
            ),
            "{svg}"
        );
        assert_eq!(svg.matches("Calibri").count(), 1, "{svg}");
        assert!(
            svg.contains("><tspan fill=\"#000000\">Item 1</tspan>"),
            "{svg}"
        );
        assert!(
            svg.contains("><tspan fill=\"#000000\">1065.57</tspan>"),
            "{svg}"
        );
        assert!(
            svg.contains(
                " xml:space=\"preserve\"><tspan font-size=\"14\" fill=\"#000000\">  indented</tspan>"
            ),
            "{svg}"
        );
        assert!(
            svg.contains("<tspan font-family=\"Georgia, Gelasio\" fill=\"#000000\">Title</tspan>"),
            "{svg}"
        );
        assert!(
            svg.contains("<tspan xml:space=\"preserve\" fill=\"#000000\">a  b</tspan>"),
            "{svg}"
        );
        assert!(
            svg.contains("<tspan xml:space=\"preserve\" fill=\"#000000\">tab\there</tspan>"),
            "{svg}"
        );

        // A run with no family of its own would take the page's, so then no
        // family moves to the root.
        page.nodes.push(text("f", vec![run("x", "", 11.0)]));
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        assert_eq!(svg.matches("Calibri").count(), 5, "{svg}");
        assert!(
            svg.contains("<tspan font-family=\"\" fill=\"#000000\">x</tspan>"),
            "{svg}"
        );
    }

    #[test]
    fn spaces_need_preserving_only_at_the_ends_in_runs_or_as_control_characters() {
        for plain in ["", "a", "Item 1", "a b c", "日本 語"] {
            assert!(!needs_preserved_space(plain, false), "{plain:?}");
        }
        for spaced in [" a", "a ", "a  b", "a\tb", "a\nb", "a\rb", " "] {
            assert!(needs_preserved_space(spaced, false), "{spaced:?}");
        }
        assert!(needs_preserved_space("a b", true));
        assert!(!needs_preserved_space("ab", true));
    }

    #[test]
    fn runs_of_one_text_carry_no_whitespace_between_them() {
        let mut page = Page::new(1, 100.0, 50.0, "test");
        let run = |text: &str| TextRun {
            text: text.into(),
            ..TextRun::default()
        };
        page.nodes.push(Node::Text {
            id: "t1".into(),
            x: 50.0,
            y: 20.0,
            runs: vec![run("a"), run(" b"), run(" c")],
            anchor: TextAnchor::Middle,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: SourceMeta::default(),
        });
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        let start = svg.find("<text ").unwrap();
        let end = svg[start..].find("</text>").unwrap() + start;
        let inner = &svg[svg[start..].find('>').unwrap() + start + 1..end];
        assert!(inner.starts_with("<tspan "), "{inner:?}");
        assert!(inner.ends_with("</tspan>"), "{inner:?}");
        assert_eq!(inner.matches("</tspan><tspan ").count(), 2, "{inner:?}");
        // The character data of the element, tags removed, is exactly the
        // runs' text: one space at each boundary, none before or after.
        let mut content = String::new();
        let mut in_tag = false;
        for character in inner.chars() {
            match character {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => content.push(character),
                _ => {}
            }
        }
        assert_eq!(content, "a b c");
    }
}

#[cfg(test)]
mod writer_benchmark {
    use super::*;
    use crate::ir::{IDENTITY, Node, Page, SourceMeta, TextRun};

    /// A page as heavy as a dense PDF or worksheet: text runs with a position
    /// per glyph, stroked and filled paths in converter spelling, and groups.
    fn heavy_page() -> Page {
        let mut page = Page::new(1, 612.0, 792.0, "pdf");
        for index in 0..4000 {
            let y = 20.0 + (index % 60) as f64 * 12.4;
            let text = format!(
                "Line {index}: quarterly figure {} units, variance",
                index * 13
            );
            let offsets = (0..text.chars().count())
                .map(|glyph| glyph as f64 * 5.2817 + 0.0001 * index as f64)
                .collect();
            page.nodes.push(Node::Text {
                id: format!("pdf-text-1-{index}"),
                x: 0.0,
                y: 0.0,
                runs: vec![TextRun {
                    text,
                    font_size: 9.5,
                    glyph_x_offsets: offsets,
                    ..TextRun::default()
                }],
                anchor: TextAnchor::Start,
                transform: [1.0, 0.0, 0.0, 1.0, 40.0, y],
                opacity: 1.0,
                stroke: Stroke::default(),
                clip_id: None,
                meta: SourceMeta {
                    kind: "text".into(),
                    source_id: "page:1:font:F1".into(),
                    semantic_role: "text".into(),
                    ..SourceMeta::default()
                },
            });
        }
        let mut group = Vec::new();
        for index in 0..8000 {
            let x = (index % 40) as f64 * 15.25;
            let y = (index / 40) as f64 * 3.5;
            group.push(Node::Path {
                id: format!("cell-border-{index}"),
                d: format!(
                    "M {x} {y} L {} {y} L {} {} L {x} {} Z",
                    x + 15.25,
                    x + 15.25,
                    y + 3.5,
                    y + 3.5
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::solid("#F4F4F4"),
                stroke: Stroke {
                    paint: Paint::solid("#D5DDE5"),
                    width: 0.5,
                    miter_limit: 10.0,
                    ..Stroke::default()
                },
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "cell-border".into(),
                    source_id: format!("A{index}"),
                    ..SourceMeta::default()
                },
            });
        }
        page.nodes.push(Node::Group {
            id: "grid".into(),
            nodes: group,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, -30.0],
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta::default(),
        });
        page
    }

    #[test]
    #[ignore = "benchmark: cargo test --release --lib writer_benchmark -- --ignored --nocapture"]
    fn time_the_writer_on_a_heavy_page() {
        let page = heavy_page();
        let mut best = f64::INFINITY;
        let mut bytes = 0;
        for _ in 0..7 {
            let mut output = Vec::with_capacity(8 << 20);
            let started = std::time::Instant::now();
            write_page(&page, &mut output, SvgOptions::default()).unwrap();
            best = best.min(started.elapsed().as_secs_f64());
            bytes = output.len();
        }
        println!("writer: {:.2} ms for {bytes} bytes", best * 1000.0);
    }
}

#[cfg(test)]
mod unset_attribute_tests {
    use super::*;
    use crate::ir::{IDENTITY, Node, Page, SourceMeta};

    /// Table grids and formula drawings build nodes with no id, an empty fill
    /// rule and `Stroke::default()`. None of those may reach the SVG as an
    /// invalid attribute.
    #[test]
    fn unset_id_fill_rule_and_miter_limit_are_left_out() {
        let mut page = Page::new(1, 100.0, 100.0, "csv");
        page.nodes.push(Node::Path {
            id: String::new(),
            d: "M0 0H10".into(),
            fill_rule: String::new(),
            fill: Paint::None,
            stroke: Stroke {
                paint: Paint::solid("#e2e8f0"),
                width: 1.0,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta::default(),
        });
        let mut output = Vec::new();
        write_page(&page, &mut output, SvgOptions::default()).unwrap();
        let svg = String::from_utf8(output).unwrap();
        let path = svg
            .split("<path")
            .nth(1)
            .and_then(|rest| rest.split("/>").next())
            .unwrap();
        assert!(!path.contains("id="), "{path}");
        assert!(!path.contains("fill-rule"), "{path}");
        assert!(!path.contains("stroke-miterlimit"), "{path}");
        assert!(path.contains("stroke=\"#e2e8f0\""), "{path}");
    }
}
