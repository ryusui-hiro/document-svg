mod camera;
mod color;
pub(super) mod embedded;
mod frames;
mod geometry;
mod hidden;
mod presets;
mod reflection;
mod style;
mod table;
mod table_style;
mod text;
mod theme;

use std::collections::HashMap;
use std::f64::consts::PI;
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use quick_xml::events::Event;
use quick_xml::{NsReader, Reader};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, GlowEffect, GradientStop, Hyperlink, IDENTITY, ImageColorEffect, LineCap, LineJoin,
    LinearGradient, Matrix, Node, OuterShadow, Page, Paint, RadialGradient, SourceMeta, Stroke,
    TextAnchor, TextRun, TilingPatternDefinition, compose,
};
use crate::ooxml::compound_line;
use crate::ooxml::font_metrics::with_fallback;
use crate::ooxml::gradient::blended_stops;
use crate::ooxml::line_end::{LineEnd, end_shapes, without_ends};
use crate::ooxml::{
    Relationships, ZipPackage, attribute, color_from_hex, decode_xml_reference, local_name,
    parse_i64, relationship_attribute,
};
use camera::Camera;
pub(in crate::ooxml) use color::drawingml_preset_color;
use color::{
    apply_color, apply_drawingml_color_transform, apply_paint_opacity, paint_target,
    transformed_alpha,
};
pub(crate) use color::{start_color, transformed_color, transformed_drawingml_color, word_color};
use frames::{parse_pptx_chart_frames, parse_pptx_embedded_frames, parse_pptx_smartart_frames};
use geometry::{custom_geometry_path, preset_path, rectangle_path};
use presets::{preset_shade, shape_layers, text_rectangle};
use reflection::Reflection;
use style::{
    ShapeStyle, StyleReference, apply_shape_style, apply_shape_style_event, apply_theme_fill,
    drawingml_color, transform_color,
};
use table::parse_pptx_table_frames;
use table_style::TableStyles;
use text::{Bullet, CellText, Run, TextFrame, draw_text, lay_out_text};
pub(crate) use theme::Theme;
use theme::parse_master_text_styles;

const EMU_PER_POINT: f64 = 12_700.0;
const DEFAULT_SLIDE_WIDTH: f64 = 720.0;
const DEFAULT_SLIDE_HEIGHT: f64 = 540.0;
const MAX_METAFILE_BYTES: usize = 12 * 1024 * 1024;
/// Lines one paragraph may wrap to: 60,000 points of 12-point text, far past
/// any slide. Each line is a text node, so a long word in a box narrower than
/// a character drew a node per character, a million for a megabyte of text.
const MAX_PPTX_PARAGRAPH_LINES: usize = 5_000;
const MAX_TAB_STOPS: usize = 64;

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::open(path, options.max_zip_entry_bytes)?;
    convert_package(package, options, sink)
}

pub(crate) fn convert_bytes(
    bytes: &[u8],
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let package = ZipPackage::from_bytes(bytes, options.max_zip_entry_bytes)?;
    convert_package(package, options, sink)
}

fn convert_package<R: Read + Seek>(
    mut package: ZipPackage<R>,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let presentation_part = "ppt/presentation.xml";
    if !package.contains(presentation_part) {
        return Err(Error::InvalidInput(
            "PPTX is missing ppt/presentation.xml".into(),
        ));
    }
    let presentation = package.read(presentation_part)?;
    let presentation_relationships =
        package.relationships(presentation_part, options.max_xml_events)?;
    let (width, height, slide_ids) = parse_presentation(&presentation, options.max_xml_events)?;
    if slide_ids.is_empty() {
        return Err(Error::InvalidInput(
            "PPTX declares no slides; ppt/presentation.xml has an empty p:sldIdLst".into(),
        ));
    }
    if slide_ids.len() > options.max_pages {
        return Err(Error::LimitExceeded(format!(
            "PPTX contains {} slides; maximum is {}",
            slide_ids.len(),
            options.max_pages
        )));
    }
    let theme_part =
        relationship_target_of_type(&presentation_relationships, presentation_part, "/theme")
            .unwrap_or_else(|| "ppt/theme/theme1.xml".into());
    // PowerPoint marks the text of a Japanese presentation, its default text
    // styles included.
    let japanese = [&b"ja-JP"[..], b"kumimoji=\"1\""]
        .into_iter()
        .any(|mark| presentation.windows(mark.len()).any(|part| part == mark));
    let mut theme = package
        .read_optional(&theme_part)?
        .map(|xml| Theme::parse(&xml, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    if japanese {
        theme.use_japanese_fonts();
    }
    let table_styles = package
        .read_optional("ppt/tableStyles.xml")?
        .map(|xml| TableStyles::parse(&xml, options.max_xml_events))
        .transpose()?
        .unwrap_or_default();
    let mut theme_cache = HashMap::from([(theme_part, theme.clone())]);
    let mut warnings = Vec::new();
    // PowerPoint leaves hidden slides (`<p:sld show="0">`) out of a slide
    // show, a print and a PDF export. Do the same, unless every slide is
    // hidden, in which case there would be nothing to show.
    let mut hidden_slides = Vec::new();
    for (index, relationship_id) in slide_ids.iter().enumerate() {
        if let Some(slide_part) =
            presentation_relationships.target(relationship_id, presentation_part)
            && package
                .read_optional(&slide_part)?
                .is_some_and(|xml| slide_is_hidden(&xml))
        {
            hidden_slides.push(index + 1);
        }
    }
    if hidden_slides.len() == slide_ids.len() {
        hidden_slides.clear();
    } else if !hidden_slides.is_empty() {
        warnings.push(format!(
            "PPTX hidden slide(s) {} were left out, as PowerPoint does when it prints or exports",
            hidden_slides
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut emitted_pages = 0usize;
    for (index, relationship_id) in slide_ids.iter().enumerate() {
        if hidden_slides.contains(&(index + 1)) {
            continue;
        }
        let Some(slide_part) =
            presentation_relationships.target(relationship_id, presentation_part)
        else {
            return Err(Error::InvalidInput(format!(
                "PPTX slide relationship {relationship_id} is missing or external"
            )));
        };
        let slide_xml = hidden::without_hidden(package.read(&slide_part)?, false);
        let mut layout_shows_master = true;
        let relationships = package.relationships(&slide_part, options.max_xml_events)?;
        let empty_placeholders = HashMap::new();
        let mut master_page = None::<Page>;
        let mut layout_page = None::<Page>;
        let mut inherited_placeholders = HashMap::new();
        // The parts whose colours are read anew where a slide maps them.
        let (mut slide_layout_xml, mut slide_master_xml) = (None, None);
        let mut text_styles = PresentationTextStyles::default();
        let mut slide_theme = theme.clone();
        if let Some(layout_part) =
            relationship_target_of_type(&relationships, &slide_part, "/slideLayout")
        {
            let layout_xml = hidden::without_hidden(package.read(&layout_part)?, true);
            layout_shows_master = shows_inherited_shapes(&layout_xml);
            let layout_relationships =
                package.relationships(&layout_part, options.max_xml_events)?;
            let mut master_placeholders = HashMap::new();
            if let Some(master_part) =
                relationship_target_of_type(&layout_relationships, &layout_part, "/slideMaster")
            {
                let master_xml = hidden::without_hidden(package.read(&master_part)?, true);
                let master_relationships =
                    package.relationships(&master_part, options.max_xml_events)?;
                if let Some(master_theme_part) =
                    relationship_target_of_type(&master_relationships, &master_part, "/theme")
                {
                    slide_theme = if let Some(cached) = theme_cache.get(&master_theme_part) {
                        cached.clone()
                    } else {
                        let mut parsed = package
                            .read_optional(&master_theme_part)?
                            .map(|xml| Theme::parse(&xml, options.max_xml_events))
                            .transpose()?
                            .unwrap_or_else(|| theme.clone());
                        if japanese {
                            parsed.use_japanese_fonts();
                        }
                        theme_cache.insert(master_theme_part, parsed.clone());
                        parsed
                    };
                }
                slide_theme.map_colors(&master_xml, "clrMap");
                text_styles = text_styles_of(
                    &master_xml,
                    &presentation,
                    &slide_theme,
                    options.max_xml_events,
                )?;
                master_placeholders = parse_placeholder_geometries(
                    &master_xml,
                    None,
                    &slide_theme,
                    &master_relationships,
                    &master_part,
                    options.max_xml_events,
                )?;
                let mut parsed_master = parse_slide(
                    &master_xml,
                    index + 1,
                    width,
                    height,
                    &slide_theme,
                    &master_relationships,
                    &master_part,
                    &mut package,
                    options.max_xml_events,
                    "master",
                    &empty_placeholders,
                    &text_styles,
                    &mut Vec::new(),
                )?;
                remove_placeholder_nodes(&mut parsed_master);
                master_page = Some(parsed_master);
                slide_master_xml = Some((master_xml, master_relationships, master_part));
            }
            let mut layout_theme = slide_theme.clone();
            layout_theme.map_colors(&layout_xml, "overrideClrMapping");
            inherited_placeholders = parse_placeholder_geometries(
                &layout_xml,
                Some(&master_placeholders),
                &layout_theme,
                &layout_relationships,
                &layout_part,
                options.max_xml_events,
            )?;
            let mut parsed_layout = parse_slide(
                &layout_xml,
                index + 1,
                width,
                height,
                &layout_theme,
                &layout_relationships,
                &layout_part,
                &mut package,
                options.max_xml_events,
                "layout",
                &master_placeholders,
                &text_styles,
                &mut Vec::new(),
            )?;
            remove_placeholder_nodes(&mut parsed_layout);
            layout_page = Some(parsed_layout);
            slide_layout_xml = Some((layout_xml, layout_relationships, layout_part));
        }
        if slide_theme.map_colors(&slide_xml, "overrideClrMapping")
            && let (
                Some((layout_xml, layout_relationships, layout_part)),
                Some((master_xml, master_relationships, master_part)),
            ) = (slide_layout_xml, slide_master_xml)
        {
            text_styles = text_styles_of(
                &master_xml,
                &presentation,
                &slide_theme,
                options.max_xml_events,
            )?;
            let master_placeholders = parse_placeholder_geometries(
                &master_xml,
                None,
                &slide_theme,
                &master_relationships,
                &master_part,
                options.max_xml_events,
            )?;
            inherited_placeholders = parse_placeholder_geometries(
                &layout_xml,
                Some(&master_placeholders),
                &slide_theme,
                &layout_relationships,
                &layout_part,
                options.max_xml_events,
            )?;
        }
        let mut frame_slots = Vec::new();
        let mut slide_page = parse_slide(
            &slide_xml,
            index + 1,
            width,
            height,
            &slide_theme,
            &relationships,
            &slide_part,
            &mut package,
            options.max_xml_events,
            "slide",
            &inherited_placeholders,
            &text_styles,
            &mut frame_slots,
        )?;
        let (chart_nodes, chart_warnings) = parse_pptx_chart_frames(
            &slide_xml,
            index + 1,
            &slide_theme,
            &relationships,
            &slide_part,
            &mut package,
            options.max_xml_events,
        )?;
        let mut frames = chart_nodes;
        for warning in chart_warnings {
            slide_page.warn(warning);
        }
        let (table_nodes, table_clips, table_warnings) = parse_pptx_table_frames(
            &slide_xml,
            index + 1,
            &slide_theme,
            &text_styles,
            &table_styles,
            options.max_xml_events,
        )?;
        frames.extend(table_nodes);
        slide_page.clips.extend(table_clips);
        for warning in table_warnings {
            slide_page.warn(warning);
        }
        let (smartart_nodes, smartart_clips, smartart_masks, smartart_patterns, smartart_warnings) =
            parse_pptx_smartart_frames(
                &slide_xml,
                index + 1,
                &slide_theme,
                &text_styles,
                &relationships,
                &slide_part,
                &mut package,
                options.max_xml_events,
            )?;
        frames.extend(smartart_nodes);
        slide_page.clips.extend(smartart_clips);
        slide_page.masks.extend(smartart_masks);
        slide_page.patterns.extend(smartart_patterns);
        for warning in smartart_warnings {
            slide_page.warn(warning);
        }
        let (embedded_nodes, embedded_warnings) = parse_pptx_embedded_frames(
            &slide_xml,
            index + 1,
            &relationships,
            &slide_part,
            options.max_xml_events,
        )?;
        frames.extend(embedded_nodes);
        slide_page.nodes =
            place_frames(std::mem::take(&mut slide_page.nodes), &frame_slots, frames);
        for warning in embedded_warnings {
            slide_page.warn(warning);
        }
        let page = merge_page_layers(
            master_page,
            layout_page,
            slide_page,
            InheritedShapes {
                layout_shows_master,
                slide_shows_layout: shows_inherited_shapes(&slide_xml),
            },
        );
        let mut page = page;
        emitted_pages += 1;
        page.number = emitted_pages;
        warnings.extend(page.warnings.iter().cloned());
        sink.consume(page)?;
    }
    Ok(deduplicate(warnings))
}

/// What a chart, table, SmartArt or embedded object draws, with the position
/// of its `<p:graphicFrame>` among those of the slide.
type FrameNodes = Vec<(usize, Vec<Node>)>;

/// Puts what the graphic frames draw between the shapes, where the frames
/// stand in the slide: a label written over a table comes after it.
fn place_frames(shapes: Vec<Node>, slots: &[usize], mut frames: FrameNodes) -> Vec<Node> {
    if frames.is_empty() {
        return shapes;
    }
    frames.sort_by_key(|(frame, _)| *frame);
    let mut frames = frames.into_iter().peekable();
    let mut nodes = Vec::new();
    let last = shapes.len();
    for (position, shape) in shapes.into_iter().map(Some).chain([None]).enumerate() {
        while let Some((_, mut drawn)) = frames.next_if(|(frame, _)| {
            position == last || slots.get(*frame).is_some_and(|slot| *slot <= position)
        }) {
            nodes.append(&mut drawn);
        }
        nodes.extend(shape);
    }
    nodes
}

fn relationship_target_of_type(
    relationships: &Relationships,
    owner_part: &str,
    suffix: &str,
) -> Option<String> {
    relationships
        .ids_of_type(suffix)
        .next()
        .and_then(|(id, _)| relationships.target(id, owner_part))
}

fn xml_contains_local_element(xml: &[u8], expected: &[u8]) -> bool {
    let mut cursor = 0usize;
    while cursor < xml.len() {
        if xml[cursor] != b'<' {
            cursor += 1;
            continue;
        }
        let mut start = cursor + 1;
        if xml.get(start) == Some(&b'/') {
            start += 1;
        }
        if !xml
            .get(start)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            cursor = start.saturating_add(1);
            continue;
        }
        let mut end = start;
        while xml
            .get(end)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(*byte, b'/' | b'>'))
        {
            end += 1;
        }
        let qualified = &xml[start..end];
        let local = qualified
            .iter()
            .rposition(|byte| *byte == b':')
            .map_or(qualified, |index| &qualified[index + 1..]);
        if local == expected {
            return true;
        }
        cursor = end.max(cursor + 1);
    }
    false
}

fn drawingml_outer_shadow(start: &quick_xml::events::BytesStart<'_>) -> (OuterShadow, bool) {
    (
        OuterShadow {
            color: "#000000".into(),
            opacity: 1.0,
            blur_radius: (parse_i64(attribute(start, b"blurRad"), 0).max(0) as f64 / EMU_PER_POINT)
                .min(512.0),
            distance: (parse_i64(attribute(start, b"dist"), 0).max(0) as f64 / EMU_PER_POINT)
                .min(4_096.0),
            direction_degrees: parse_i64(attribute(start, b"dir"), 0) as f64 / 60_000.0,
        },
        !attribute(start, b"rotWithShape").is_some_and(|value| value == "0" || value == "false"),
    )
}

fn drawingml_glow(start: &quick_xml::events::BytesStart<'_>) -> GlowEffect {
    GlowEffect {
        color: "#000000".into(),
        opacity: 1.0,
        radius: (parse_i64(attribute(start, b"rad"), 0).max(0) as f64 / EMU_PER_POINT).min(512.0),
    }
}

fn apply_glow_color_transform(glow: &mut GlowEffect, operation: &str, raw_value: f64) {
    if matches!(operation, "alphaOff" | "alphaMod") {
        glow.opacity = transformed_alpha(glow.opacity, operation, raw_value);
    } else {
        glow.color = transformed_drawingml_color(&glow.color, operation, raw_value);
    }
}

fn remove_placeholder_nodes(page: &mut Page) {
    page.nodes
        .retain(|node| node_meta(node).semantic_role != "placeholder");
}

fn node_meta(node: &Node) -> &SourceMeta {
    match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    }
}

fn node_meta_mut(node: &mut Node) -> &mut SourceMeta {
    match node {
        Node::Path { meta, .. }
        | Node::Text { meta, .. }
        | Node::Image { meta, .. }
        | Node::Group { meta, .. } => meta,
    }
}

/// Whether `xml`'s root element asks for the shapes it inherits to be drawn.
///
/// `showMasterSp="0"` on a layout hides the master's own shapes, and on a slide
/// hides the layout's and the master's. A template that repeats a footer on
/// both the master and the layout relies on this: honouring it is the
/// difference between one footer and two.
fn slide_is_hidden(xml: &[u8]) -> bool {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(start) | Event::Empty(start)) => {
                return matches!(attribute(&start, b"show").as_deref(), Some("0" | "false"));
            }
            Ok(Event::Eof) | Err(_) => return false,
            _ => buffer.clear(),
        }
    }
}

fn shows_inherited_shapes(xml: &[u8]) -> bool {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(start)) => {
                return attribute(&start, b"showMasterSp").as_deref() != Some("0");
            }
            Ok(Event::Eof) | Err(_) => return true,
            _ => buffer.clear(),
        }
    }
}

/// The text styles of a master. Text outside placeholders has those of the
/// presentation; the master's own `otherStyle` is not used by PowerPoint.
fn text_styles_of(
    master_xml: &[u8],
    presentation_xml: &[u8],
    theme: &Theme,
    max_events: usize,
) -> Result<PresentationTextStyles> {
    let mut styles = parse_master_text_styles(master_xml, theme, max_events)?;
    let standard = parse_master_text_styles(presentation_xml, theme, max_events)?.other;
    if !standard.is_empty() {
        styles.other = standard;
    }
    Ok(styles)
}

/// What stands for the fill of a shape with `useBgFill` until the background
/// of its slide is known.
const BACKGROUND_FILL: &str = "slide-background";

/// Gives the shapes that are filled with the background of the slide their
/// fill, now that it is settled which background that is.
fn fill_with_background(
    nodes: &mut Vec<Node>,
    clips: &mut Vec<ClipPath>,
    background: Option<&Node>,
) {
    let mut index = 0;
    while index < nodes.len() {
        if let Node::Group { nodes, .. } = &mut nodes[index] {
            fill_with_background(nodes, clips, background);
        }
        let Node::Path {
            id,
            d,
            fill,
            fill_rule,
            transform,
            ..
        } = &mut nodes[index]
        else {
            index += 1;
            continue;
        };
        if !matches!(fill, Paint::Solid { color, .. } if color == BACKGROUND_FILL) {
            index += 1;
            continue;
        }
        match background {
            None => *fill = Paint::solid("#FFFFFF"),
            Some(Node::Path {
                fill: paint @ (Paint::Solid { .. } | Paint::LinearGradient(_)),
                transform: IDENTITY,
                ..
            }) if matches!(paint, Paint::Solid { .. }) || *transform == IDENTITY => {
                *fill = paint.clone();
            }
            Some(background) => {
                // A picture shows through a hole in the shape of the shape.
                *fill = Paint::None;
                let clip = format!("{id}-background-clip");
                clips.push(ClipPath {
                    id: clip.clone(),
                    d: d.clone(),
                    transform: *transform,
                    fill_rule: fill_rule.clone(),
                    parent_id: None,
                    additional_paths: Vec::new(),
                });
                let part = Node::Group {
                    id: format!("{id}-background"),
                    nodes: vec![background.clone()],
                    transform: IDENTITY,
                    opacity: 1.0,
                    clip_id: Some(clip),
                    meta: SourceMeta {
                        kind: "vector".into(),
                        ..SourceMeta::default()
                    },
                };
                nodes.insert(index, part);
                index += 1;
            }
        }
        index += 1;
    }
}

fn take_background(page: &mut Page) -> Option<Node> {
    page.nodes
        .iter()
        .position(|node| node_meta(node).kind == "background")
        .map(|index| page.nodes.remove(index))
}

/// Whether a background is the opaque white a page has anyway. Nearly every
/// master names one.
fn is_plain_white(background: &Node) -> bool {
    matches!(
        background,
        Node::Path { fill: Paint::Solid { color, opacity }, .. }
            if color.eq_ignore_ascii_case("#FFFFFF") && *opacity >= 1.0
    )
}

fn merge_page_layers(
    mut master: Option<Page>,
    mut layout: Option<Page>,
    mut slide: Page,
    inherit: InheritedShapes,
) -> Page {
    if !inherit.slide_shows_layout {
        layout = None;
    }
    if !inherit.slide_shows_layout || !inherit.layout_shows_master {
        master = None;
    }
    let master_background = master.as_mut().and_then(take_background);
    let layout_background = layout.as_mut().and_then(take_background);
    let slide_background = take_background(&mut slide);
    let mut nodes = Vec::new();
    let background = slide_background.or(layout_background).or(master_background);
    if let Some(background) = background.as_ref().filter(|node| !is_plain_white(node)) {
        nodes.push(background.clone());
    }
    if let Some(mut master) = master {
        nodes.append(&mut master.nodes);
        slide.clips.append(&mut master.clips);
        slide.masks.append(&mut master.masks);
        slide.patterns.append(&mut master.patterns);
        for warning in master.warnings {
            slide.warn(format!("master: {warning}"));
        }
    }
    if let Some(mut layout) = layout {
        nodes.append(&mut layout.nodes);
        slide.clips.append(&mut layout.clips);
        slide.masks.append(&mut layout.masks);
        slide.patterns.append(&mut layout.patterns);
        for warning in layout.warnings {
            slide.warn(format!("layout: {warning}"));
        }
    }
    nodes.append(&mut slide.nodes);
    fill_with_background(&mut nodes, &mut slide.clips, background.as_ref());
    slide.nodes = nodes;
    slide
}

/// Which inherited layers a slide asks to display.
#[derive(Clone, Copy, Debug)]
struct InheritedShapes {
    layout_shows_master: bool,
    slide_shows_layout: bool,
}

fn parse_presentation(xml: &[u8], max_events: usize) -> Result<(f64, f64, Vec<String>)> {
    // Namespace-aware, because a slide's reference is the relationships
    // namespace's `id`, whatever prefix the part binds it to, and `p:sldId`
    // also carries an unrelated, unprefixed numeric `id`.
    let mut reader = NsReader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut width = DEFAULT_SLIDE_WIDTH;
    let mut height = DEFAULT_SLIDE_HEIGHT;
    let mut slides = Vec::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "presentation.xml event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => match local_name(start.name().as_ref()) {
                b"sldSz" => {
                    width = parse_i64(attribute(&start, b"cx"), 9_144_000) as f64 / EMU_PER_POINT;
                    height = parse_i64(attribute(&start, b"cy"), 6_858_000) as f64 / EMU_PER_POINT;
                }
                b"sldId" => {
                    if let Some(id) = relationship_attribute(reader.resolver(), &start, b"id") {
                        slides.push(id);
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok((width, height, slides))
}

fn text_level(name: &str) -> Option<usize> {
    let digits = name.strip_prefix("lvl")?.strip_suffix("pPr")?;
    digits.parse::<usize>().ok()?.checked_sub(1)
}

#[derive(Clone, Debug, Default)]
struct Shape {
    /// Paragraph formatting per level from the `<a:lstStyle>` of this
    /// placeholder on the layout and master, applied over the master's
    /// title/body/other text styles.
    list_style: Vec<LevelOverride>,
    kind: ShapeKind,
    id: String,
    name: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    text_x: Option<f64>,
    text_y: Option<f64>,
    text_width: Option<f64>,
    text_height: Option<f64>,
    text_rotation: f64,
    text_margin_left: Option<f64>,
    text_margin_right: Option<f64>,
    text_margin_top: Option<f64>,
    text_margin_bottom: Option<f64>,
    rotation: f64,
    preset: String,
    fill: Paint,
    stroke: Stroke,
    paragraphs: Vec<Paragraph>,
    picture_relationship_id: String,
    /// The part of a picture that fills the shape as its layout says: its
    /// relationship is the layout's.
    picture_part: Option<String>,
    /// Whether an `<a:stretch>` says to draw the picture of a fill once.
    image_stretched: bool,
    media_relationship_id: String,
    /// The outside target of the shape's own `<a:hlinkClick>`, never followed.
    link_target: String,
    media_kind: String,
    embedded_object_preview: bool,
    alt_text: String,
    custom_geometry: bool,
    custom_paths: Vec<CustomGeometryPath>,
    custom_guides: HashMap<String, String>,
    preset_adjustments: HashMap<String, f64>,
    placeholder_key: String,
    placeholder_type: String,
    has_explicit_transform: bool,
    /// `useBgFill`: the shape shows the background of the slide.
    background_fill: bool,
    vertical_anchor: String,
    /// `<a:bodyPr vert>`: `vert`, `vert270` or `eaVert` for vertical text.
    text_vertical: String,
    /// `<a:bodyPr vertOverflow="clip">`.
    text_clipped: bool,
    gradient: GradientFill,
    line_gradient: GradientFill,
    group_transform: Option<Matrix>,
    outer_shadow: Option<ShapeShadow>,
    text_outer_shadow: Option<OuterShadow>,
    glow: Option<GlowEffect>,
    soft_edge: Option<f64>,
    reflection: Option<Reflection>,
    text_glow: Option<GlowEffect>,
    has_direct_shape_effects: bool,
    /// `<p:style>`: the theme fill, line and text colour that stand in for
    /// whatever `<p:spPr>` leaves out.
    style: ShapeStyle,
    has_direct_fill: bool,
    /// `<a:grpFill>`: the fill is the one of the group around the shape.
    takes_group_fill: bool,
    has_direct_line_paint: bool,
    has_direct_line_width: bool,
    has_direct_dash: bool,
    /// How the line turns corners and ends, where the shape, its placeholder
    /// or its style says so.
    line_join: Option<LineJoin>,
    line_cap: Option<LineCap>,
    /// `<a:scene3d>`, and an `<a:sp3d>` whose edges are raised or have a
    /// contour: Office draws only the two together in depth.
    lit: bool,
    raised: bool,
    /// What looks at the shape, and at the text of one without its own.
    camera: Option<Camera>,
    text_camera: Option<Camera>,
    /// `flipH` and `flipV` on the shape's own `<a:xfrm>`.
    flip_horizontal: bool,
    flip_vertical: bool,
    /// `<a:normAutofit>`: the share of the text size PowerPoint shrank the
    /// text to, and how much of the line spacing it took away.
    text_scale: Option<f64>,
    line_spacing_reduction: f64,
    /// `<a:bodyPr anchorCtr="1">`: the text as a block stands in the middle.
    centered_block: Option<bool>,
    /// `<a:bodyPr wrap="none">`.
    no_wrap: Option<bool>,
    /// `<a:spAutoFit>`: the shape is as tall as its text.
    fits_text: bool,
    /// The text is stretched over its box, as most WordArt is.
    text_stretched: bool,
    /// `numCol` and `spcCol` of `<a:bodyPr>`; one column is said too, as it
    /// overrides those of a layout.
    text_columns: Option<(usize, f64)>,
    /// The text box of a Word document that this shape holds, laid out by the
    /// Word reader: see [`embedded`].
    text_box: Option<usize>,
    /// What a table's style gives the text of the cell this stands for.
    cell_text: Option<CellText>,
    image_crop: Option<ImageCrop>,
    /// `<a:fillRect>`: how far inside of the shape the edges of its picture
    /// are, or outside.
    image_place: Option<ImageCrop>,
    image_tile: Option<ImageTile>,
    pattern_fill: Option<DrawingPatternFill>,
    image_effects: Vec<ImageColorEffect>,
    duotone_color_index: usize,
    /// The colour of a run before its link took it.
    fill_before_link: Option<Paint>,
    /// How much of the picture is seen through: 1 less `a:alphaModFix`.
    image_transparency: f64,
    /// The line's `a:headEnd` and `a:tailEnd`.
    head_end: Option<LineEnd>,
    /// `cmpd` of its `<a:ln>`: a line of two or three strokes.
    compound_line: String,
    tail_end: Option<LineEnd>,
}

/// `<a:tile>`: a picture that is repeated rather than stretched.
#[derive(Clone, Debug)]
struct ImageTile {
    /// How far the first one is moved, in points.
    shift: (f64, f64),
    scale: (f64, f64),
    /// The corner, side or middle of the shape the tiles are laid from.
    align: String,
}

impl ImageTile {
    fn read(start: &quick_xml::events::BytesStart<'_>) -> Self {
        let points = |name| parse_i64(attribute(start, name), 0) as f64 / EMU_PER_POINT;
        let share = |name| {
            let value = parse_i64(attribute(start, name), 100_000) as f64 / 100_000.0;
            if value > 0.0 { value } else { 1.0 }
        };
        Self {
            shift: (points(b"tx"), points(b"ty")),
            scale: (share(b"sx"), share(b"sy")),
            align: attribute(start, b"algn").unwrap_or_else(|| "tl".into()),
        }
    }

    /// How a picture fills a shape that says neither to stretch nor to tile it.
    fn plain() -> Self {
        Self {
            shift: (0.0, 0.0),
            scale: (1.0, 1.0),
            align: "tl".into(),
        }
    }

    /// Fills `shape` with a picture of `width` by `height` points at 100 %.
    fn fill(&self, page: &mut Page, shape: &mut Shape, href: String, (width, height): (f64, f64)) {
        let (width, height) = (width * self.scale.0, height * self.scale.1);
        // Smaller tiles would take a viewer minutes.
        let (width, height) = (width.max(0.5), height.max(0.5));
        let along = |low: &str, high: &str, room: f64| {
            if self.align == "ctr" || !self.align.contains([low, high].map(char_of)) {
                room / 2.0
            } else if self.align.contains(high) {
                room
            } else {
                0.0
            }
        };
        let x = shape.x + self.shift.0 + along("l", "r", shape.width - width);
        let y = shape.y + self.shift.1 + along("t", "b", shape.height - height);
        let id = format!("pptx-tile-{}-{}", shape.id, page.patterns.len() + 1);
        page.patterns.push(TilingPatternDefinition {
            id: id.clone(),
            x,
            y,
            width,
            height,
            transform: IDENTITY,
            nodes: vec![Node::Image {
                id: format!("{id}-image"),
                href,
                x: 0.0,
                y: 0.0,
                width,
                height,
                transform: IDENTITY,
                opacity: 1.0,
                clip_id: None,
                meta: SourceMeta {
                    kind: "shape-image".into(),
                    source_id: shape.name.clone(),
                    ..SourceMeta::default()
                },
            }],
        });
        shape.fill = Paint::PatternRef {
            id,
            opacity: 1.0 - shape.image_transparency,
        };
    }
}

fn char_of(text: &str) -> char {
    text.chars().next().unwrap_or(' ')
}

/// The size a picture is printed at, in points: by the resolution it states,
/// or 96 dots to the inch.
pub(crate) fn printed_size(bytes: &[u8]) -> Option<(f64, f64)> {
    let (width, height) = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    let (across, down) = stated_resolution(bytes)
        .filter(|(across, down)| *across >= 1.0 && *down >= 1.0)
        .unwrap_or((96.0, 96.0));
    Some((
        f64::from(width) * 72.0 / across,
        f64::from(height) * 72.0 / down,
    ))
}

/// The dots to the inch a PNG (`pHYs`) or a JPEG (`JFIF`) states.
fn stated_resolution(bytes: &[u8]) -> Option<(f64, f64)> {
    let find = |needle: &[u8]| {
        let head = &bytes[..bytes.len().min(4096)];
        let at = head.windows(needle.len()).position(|part| part == needle)?;
        bytes.get(at + needle.len()..)
    };
    if bytes.starts_with(b"\x89PNG") {
        let data = find(b"pHYs")?;
        let number = |at: usize| {
            let part = data.get(at..at + 4)?;
            Some(f64::from(u32::from_be_bytes(part.try_into().ok()?)))
        };
        return (*data.get(8)? == 1).then_some((number(0)? * 0.0254, number(4)? * 0.0254));
    }
    let data = find(b"JFIF\0")?;
    let number = |at: usize| {
        Some(f64::from(u16::from_be_bytes([
            *data.get(at)?,
            *data.get(at + 1)?,
        ])))
    };
    let inches = match data.get(2)? {
        1 => 1.0,
        2 => 2.54,
        _ => return None,
    };
    Some((number(3)? * inches, number(5)? * inches))
}

#[derive(Clone, Copy, Debug, Default)]
struct ImageCrop {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

/// An `<a:gradFill>` as it is read.
#[derive(Clone, Debug, Default)]
struct GradientFill {
    stops: Vec<GradientStop>,
    /// Where the colour that is read next stands.
    offset: Option<f64>,
    angle: f64,
    /// `scaled="1"`: the angle is that of a square stretched to the shape.
    scaled: bool,
    /// `linear`, or the `path` of a gradient that runs outwards.
    kind: String,
    /// The middle of `<a:fillToRect>`, as shares of the width and height.
    center: Option<(f64, f64)>,
}

impl GradientFill {
    /// The paint of the box at `x` and `y`; `None` without any colour.
    fn paint(&mut self, [x, y, width, height]: [f64; 4]) -> Option<Paint> {
        if self.stops.is_empty() {
            return None;
        }
        let mut stops = std::mem::take(&mut self.stops);
        stops.sort_by(|left, right| left.offset.total_cmp(&right.offset));
        if stops.len() == 1 {
            let mut second = stops[0].clone();
            second.offset = 1.0;
            stops.push(second);
        }
        let stops = blended_stops(stops);
        if matches!(self.kind.as_str(), "circle" | "rect" | "shape") {
            let (across, down) = self.center.unwrap_or((0.5, 0.5));
            let (cx, cy) = (x + width * across, y + height * down);
            let reach = (
                width * across.max(1.0 - across),
                height * down.max(1.0 - down),
            );
            // A circle ends in the farthest corner, a rectangle at the sides.
            let radius = if self.kind == "circle" {
                reach.0.hypot(reach.1)
            } else {
                reach.0.max(reach.1)
            };
            return Some(Paint::RadialGradient(Box::new(RadialGradient {
                fx: cx,
                fy: cy,
                fr: 0.0,
                cx,
                cy,
                radius,
                transform: IDENTITY,
                stops,
            })));
        }
        let (mut down, mut across) = self.angle.to_radians().sin_cos();
        if self.scaled && width > 0.0 && height > 0.0 {
            (down, across) = (down * width, across * height);
            let length = down.hypot(across);
            (down, across) = (down / length, across / length);
        }
        let half = across.abs() * width / 2.0 + down.abs() * height / 2.0;
        let (center_x, center_y) = (x + width / 2.0, y + height / 2.0);
        Some(Paint::LinearGradient(Box::new(LinearGradient {
            x1: center_x - across * half,
            y1: center_y - down * half,
            x2: center_x + across * half,
            y2: center_y + down * half,
            stops,
        })))
    }
}

/// The gradient that the event at hand is a part of.
fn active_gradient<'a>(
    shape: Option<&'a mut Shape>,
    run: Option<&'a mut Run>,
    target: PaintTarget,
) -> Option<&'a mut GradientFill> {
    match target {
        PaintTarget::ShapeFill => shape.map(|shape| &mut shape.gradient),
        PaintTarget::ShapeStroke => shape.map(|shape| &mut shape.line_gradient),
        PaintTarget::Text => run.map(|run| &mut run.gradient),
        PaintTarget::TextOutline => None,
    }
}

#[derive(Clone, Debug)]
struct DrawingPatternFill {
    preset: String,
    foreground: PatternColor,
    background: PatternColor,
}

#[derive(Clone, Debug)]
struct PatternColor {
    color: String,
    opacity: f64,
}

impl DrawingPatternFill {
    fn new(preset: String) -> Self {
        Self {
            preset,
            foreground: PatternColor {
                color: "#000000".into(),
                opacity: 1.0,
            },
            background: PatternColor {
                color: "#FFFFFF".into(),
                opacity: 1.0,
            },
        }
    }
}

impl Shape {
    /// Whether Office draws the edges of the shape in depth.
    fn has_depth(&self) -> bool {
        self.lit && self.raised
    }
}

#[derive(Clone, Debug)]
struct ShapeShadow {
    effect: OuterShadow,
    rotate_with_shape: bool,
}

#[derive(Clone, Debug)]
struct GroupTransform {
    /// A stand-in that reads the group's own fill, for the shapes in it that
    /// ask for `<a:grpFill>`.
    fill: Box<Shape>,
    offset_x: f64,
    offset_y: f64,
    extent_x: f64,
    extent_y: f64,
    child_offset_x: f64,
    child_offset_y: f64,
    child_extent_x: f64,
    child_extent_y: f64,
    rotation: f64,
    flip_horizontal: bool,
    flip_vertical: bool,
}

impl Default for GroupTransform {
    fn default() -> Self {
        Self {
            fill: Box::default(),
            offset_x: 0.0,
            offset_y: 0.0,
            extent_x: 1.0,
            extent_y: 1.0,
            child_offset_x: 0.0,
            child_offset_y: 0.0,
            child_extent_x: 1.0,
            child_extent_y: 1.0,
            rotation: 0.0,
            flip_horizontal: false,
            flip_vertical: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct CustomGeometryPath {
    /// The size of the path's own coordinates; 0 when it names none.
    width: f64,
    height: f64,
    /// `fill="none"`: drawn as a line only.
    unfilled: bool,
    /// `stroke="0"`: drawn without a line.
    unstroked: bool,
    /// How much lighter than the fill of the shape it is, or below zero
    /// how much darker.
    shade: f64,
    commands: Vec<CustomGeometryCommand>,
}

#[derive(Clone, Debug)]
enum CustomGeometryCommand {
    Move(Vec<(String, String)>),
    Line(Vec<(String, String)>),
    Cubic(Vec<(String, String)>),
    Quadratic(Vec<(String, String)>),
    Arc {
        width_radius: String,
        height_radius: String,
        start_angle: String,
        sweep_angle: String,
    },
    Close,
}

/// The outline of a preset shape in the box `[x, y, width, height]`, or
/// `None` for one that is not known.
pub(super) fn preset_outline(
    preset: &str,
    adjustments: &HashMap<String, f64>,
    [x, y, width, height]: [f64; 4],
) -> Option<String> {
    let (path, known) = preset_path(&Shape {
        preset: preset.to_owned(),
        preset_adjustments: adjustments.clone(),
        x,
        y,
        width,
        height,
        ..Shape::default()
    });
    known.then_some(path)
}

#[derive(Clone, Debug, Default)]
struct ShapeGeometry {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rotation: f64,
    preset: String,
    vertical_anchor: String,
    text_vertical: String,
    /// `lIns`, `rIns`, `tIns` and `bIns`.
    text_margins: [Option<f64>; 4],
    centered_block: Option<bool>,
    no_wrap: Option<bool>,
    text_columns: Option<(usize, f64)>,
    list_style: Vec<LevelOverride>,
    /// The fill and the line of its `<p:spPr>`.
    look: Option<Arc<Shape>>,
}

/// One level (`<a:lvlNpPr>`) of a placeholder's `<a:lstStyle>`. Only what
/// the level sets is kept, so a layout can change the alignment of a level
/// and still take its size from the master.
#[derive(Clone, Debug, Default, PartialEq)]
struct LevelOverride {
    alignment: Option<TextAnchor>,
    spread: Option<Spread>,
    tabs: TabStops,
    margin_left: Option<f64>,
    bullet: Option<Bullet>,
    font_size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    capitals: Option<String>,
    indent: Option<f64>,
    latin: Option<String>,
    east_asian: Option<String>,
    fill: Option<Paint>,
    bullet_font: Option<String>,
    bullet_color: Option<Paint>,
    bullet_size: Option<BulletSize>,
    spacing: ParagraphSpacing,
    letter_spacing: Option<f64>,
    /// From what size on pairs of letters are kerned.
    kerned_from: Option<f64>,
}

impl LevelOverride {
    /// Fills what this level leaves unset from `base`, the same level one
    /// step further up the layout → master chain.
    fn inherit(&mut self, base: &LevelOverride) {
        if self.alignment.is_none() {
            self.alignment = base.alignment;
            self.spread = base.spread;
        }
        self.tabs.inherit(&base.tabs);
        if self.margin_left.is_none() {
            self.margin_left = base.margin_left;
        }
        if self.bullet.is_none() {
            self.bullet.clone_from(&base.bullet);
        }
        if self.font_size.is_none() {
            self.font_size = base.font_size;
        }
        if self.bold.is_none() {
            self.bold = base.bold;
        }
        if self.italic.is_none() {
            self.italic = base.italic;
        }
        if self.capitals.is_none() {
            self.capitals.clone_from(&base.capitals);
        }
        if self.indent.is_none() {
            self.indent = base.indent;
        }
        if self.latin.is_none() {
            self.latin.clone_from(&base.latin);
        }
        if self.east_asian.is_none() {
            self.east_asian.clone_from(&base.east_asian);
        }
        if self.fill.is_none() {
            self.fill.clone_from(&base.fill);
        }
        if self.bullet_font.is_none() {
            self.bullet_font.clone_from(&base.bullet_font);
        }
        if self.bullet_size.is_none() {
            self.bullet_size = base.bullet_size;
        }
        if self.bullet_color.is_none() {
            self.bullet_color.clone_from(&base.bullet_color);
        }
        self.spacing = self.spacing.or(base.spacing);
        self.letter_spacing = self.letter_spacing.or(base.letter_spacing);
        self.kerned_from = self.kerned_from.or(base.kerned_from);
    }

    fn apply_to(&self, style: &mut PptxTextStyle) {
        if self.alignment.is_some() {
            style.alignment = self.alignment;
            style.spread = self.spread;
        }
        let mut tabs = self.tabs.clone();
        tabs.inherit(&style.tabs);
        style.tabs = tabs;
        if let Some(margin_left) = self.margin_left {
            style.margin_left = margin_left;
        }
        if let Some(bullet) = &self.bullet {
            style.bullet.clone_from(bullet);
        }
        if let Some(font_size) = self.font_size {
            style.font_size = font_size;
        }
        if let Some(bold) = self.bold {
            style.bold = bold;
        }
        if let Some(italic) = self.italic {
            style.italic = italic;
        }
        if self.capitals.is_some() {
            style.capitals.clone_from(&self.capitals);
        }
        if let Some(indent) = self.indent {
            style.indent = indent;
        }
        if self.latin.is_some() {
            style.latin.clone_from(&self.latin);
        }
        if self.east_asian.is_some() {
            style.east_asian.clone_from(&self.east_asian);
        }
        if self.fill.is_some() {
            style.fill.clone_from(&self.fill);
        }
        if self.bullet_font.is_some() {
            style.bullet_font.clone_from(&self.bullet_font);
        }
        if self.bullet_size.is_some() {
            style.bullet_size = self.bullet_size;
        }
        if self.bullet_color.is_some() {
            style.bullet_color.clone_from(&self.bullet_color);
        }
        style.spacing = self.spacing.or(style.spacing);
        style.letter_spacing = self.letter_spacing.or(style.letter_spacing);
        style.kerned_from = self.kerned_from.or(style.kerned_from);
    }
}

fn inherit_list_style(list_style: &mut Vec<LevelOverride>, base: &[LevelOverride]) {
    if list_style.len() < base.len() {
        list_style.resize(base.len(), LevelOverride::default());
    }
    for (level, inherited) in list_style.iter_mut().zip(base) {
        level.inherit(inherited);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ShapeKind {
    #[default]
    Shape,
    Picture,
    Connector,
}

#[derive(Clone, Debug, Default)]
struct Paragraph {
    runs: Vec<Run>,
    alignment: Option<TextAnchor>,
    spread: Option<Spread>,
    tabs: TabStops,
    level: usize,
    /// `<a:buChar>`, `<a:buAutoNum>` or `<a:buNone>` written on the paragraph
    /// itself, which overrides whatever the master's text style for this
    /// level says.
    bullet: Option<Bullet>,
    /// `<a:buFont>` written on the paragraph itself.
    bullet_font: Option<String>,
    /// `marL`: where the paragraph's text starts, in points.
    margin_left: Option<f64>,
    /// `indent`: the first line's offset from `marL`. Negative for the hanging
    /// indent that puts a bullet to the left of its text.
    indent: Option<f64>,
    /// `<a:buClr>`: the bullet's own colour. Without it the bullet takes the
    /// colour of the paragraph's first run, as PowerPoint does.
    bullet_color: Option<Paint>,
    bullet_size: Option<BulletSize>,
    /// `<a:spcBef>`, `<a:spcAft>` and `<a:lnSpc>`.
    spacing: ParagraphSpacing,
    /// `<a:endParaRPr sz>`: the size an empty paragraph's line is set in.
    end_font_size: Option<f64>,
}

/// How the text of a line is spread over its width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spread {
    /// `algn="just"`: the lines that run on into the next one are filled.
    Justified,
    /// `algn="dist"`: every line is filled, between all its characters.
    Distributed,
}

impl Spread {
    fn read(start: &quick_xml::events::BytesStart<'_>) -> Option<Self> {
        match attribute(start, b"algn").as_deref() {
            Some("just" | "justLow") => Some(Self::Justified),
            Some("dist" | "thaiDist") => Some(Self::Distributed),
            _ => None,
        }
    }
}

/// `<a:tabLst>` and `defTabSz`, in points from the edge of the text.
#[derive(Clone, Debug, Default, PartialEq)]
struct TabStops {
    stops: Option<Vec<(f64, TextAnchor)>>,
    /// The distance of the stops after the last one of the list.
    every: Option<f64>,
}

impl TabStops {
    fn read_every(&mut self, start: &quick_xml::events::BytesStart<'_>) {
        if let Some(size) = attribute(start, b"defTabSz") {
            self.every = Some(parse_i64(Some(size), 914_400).max(0) as f64 / EMU_PER_POINT);
        }
    }

    fn push(&mut self, start: &quick_xml::events::BytesStart<'_>) {
        let stops = self.stops.get_or_insert_default();
        if stops.len() < MAX_TAB_STOPS {
            let anchor = match attribute(start, b"algn").as_deref() {
                Some("ctr") => TextAnchor::Middle,
                Some("r" | "dec") => TextAnchor::End,
                _ => TextAnchor::Start,
            };
            let position = parse_i64(attribute(start, b"pos"), 0) as f64 / EMU_PER_POINT;
            stops.push((position, anchor));
        }
    }

    fn inherit(&mut self, base: &Self) {
        if self.stops.is_none() {
            self.stops.clone_from(&base.stops);
        }
        self.every = self.every.or(base.every);
    }
}

/// How tall a single-spaced line is, as a fraction of the font size.
const PPTX_LINE_HEIGHT: f64 = 1.2;

/// One `<a:spcPct>` or `<a:spcPts>` value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TextSpacing {
    /// A share of single line spacing (`spcPct` 100000 is 1.0).
    Percent(f64),
    /// An absolute distance in points (`spcPts` is in hundredths of a point).
    Points(f64),
}

impl TextSpacing {
    /// The height this spacing gives a line set in `size` points.
    fn line_height(self, size: f64) -> f64 {
        match self {
            Self::Percent(share) => size * PPTX_LINE_HEIGHT * share,
            Self::Points(points) => points,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ParagraphSpacing {
    before: Option<TextSpacing>,
    after: Option<TextSpacing>,
    line: Option<TextSpacing>,
}

impl ParagraphSpacing {
    fn or(self, fallback: Self) -> Self {
        Self {
            before: self.before.or(fallback.before),
            after: self.after.or(fallback.after),
            line: self.line.or(fallback.line),
        }
    }

    /// Records a `spcPct`/`spcPts` element under whichever of `spcBef`,
    /// `spcAft` or `lnSpc` is open on `stack`.
    fn apply(&mut self, start: &quick_xml::events::BytesStart<'_>, name: &str, stack: &[String]) {
        let value = parse_i64(attribute(start, b"val"), 0) as f64;
        let spacing = match name {
            "spcPct" => TextSpacing::Percent((value / 100_000.0).clamp(0.0, 10.0)),
            "spcPts" => TextSpacing::Points((value / 100.0).clamp(0.0, 1_584.0)),
            _ => return,
        };
        let slot = match stack
            .iter()
            .rev()
            .find(|item| matches!(item.as_str(), "spcBef" | "spcAft" | "lnSpc"))
            .map(String::as_str)
        {
            Some("spcBef") => &mut self.before,
            Some("spcAft") => &mut self.after,
            Some("lnSpc") => &mut self.line,
            _ => return,
        };
        *slot = Some(spacing);
    }
}

#[derive(Clone, Debug, Default)]
struct PptxTextStyle {
    latin: Option<String>,
    east_asian: Option<String>,
    font_size: f64,
    bold: bool,
    italic: bool,
    /// `cap`: `all` or `small`.
    capitals: Option<String>,
    fill: Option<Paint>,
    alignment: Option<TextAnchor>,
    spread: Option<Spread>,
    tabs: TabStops,
    margin_left: f64,
    /// `indent`: the first line's offset from `margin_left`.
    indent: f64,
    bullet: Bullet,
    /// `<a:buFont>`: the font the bullet is drawn in, such as Wingdings.
    bullet_font: Option<String>,
    bullet_color: Option<Paint>,
    bullet_size: Option<BulletSize>,
    spacing: ParagraphSpacing,
    letter_spacing: Option<f64>,
    /// From what size on pairs of letters are kerned.
    kerned_from: Option<f64>,
}

#[derive(Clone, Debug, Default)]
struct PresentationTextStyles {
    title: Vec<PptxTextStyle>,
    body: Vec<PptxTextStyle>,
    other: Vec<PptxTextStyle>,
    /// Whether the shapes are on an Excel sheet, where a line is as high as
    /// its font makes it.
    on_sheet: bool,
}

impl PresentationTextStyles {
    /// The master's style for a placeholder of this type; an empty type is a
    /// shape that is no placeholder.
    fn style(&self, placeholder_type: &str, level: usize) -> PptxTextStyle {
        let styles = match placeholder_type {
            "title" | "ctrTitle" => &self.title,
            "" | "dt" | "ftr" | "sldNum" | "hdr" => &self.other,
            _ => &self.body,
        };
        styles
            .get(level)
            .or_else(|| styles.first())
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaintTarget {
    ShapeFill,
    ShapeStroke,
    Text,
    /// The outline of a run's letters (`<a:ln>` inside `<a:rPr>`), which is
    /// not drawn and must not be taken for the outline of the shape.
    TextOutline,
}

#[derive(Clone, Copy, Debug, Default)]
struct AlternateContentState {
    parent_active: bool,
    branch_active: bool,
    selected: bool,
}

fn alternate_choice_is_supported(start: &quick_xml::events::BytesStart<'_>) -> bool {
    attribute(start, b"Requires").is_some_and(|value| {
        let mut requirements = value.split_whitespace();
        let Some(first) = requirements.next() else {
            return false;
        };
        first == "asvg" && requirements.all(|requirement| requirement == "asvg")
    })
}

fn alternate_content_is_active(states: &[AlternateContentState]) -> bool {
    states.last().is_none_or(|state| state.branch_active)
}

#[allow(clippy::too_many_arguments)]
fn parse_slide(
    xml: &[u8],
    page_number: usize,
    width: f64,
    height: f64,
    theme: &Theme,
    relationships: &Relationships,
    slide_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
    id_namespace: &str,
    inherited_placeholders: &HashMap<String, ShapeGeometry>,
    text_styles: &PresentationTextStyles,
    frame_slots: &mut Vec<usize>,
) -> Result<Page> {
    let mut page = Page::new(page_number, width, height, "pptx");
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut shape: Option<Shape> = None;
    let mut current_run: Option<Run> = None;
    let mut current_paragraph: Option<Paragraph> = None;
    let mut text_buffer = String::new();
    let mut slide_number_field = false;
    // A run's `<a:hlinkClick>` target, and whether the run before it in the
    // paragraph was linked, so one link split over runs stays one link.
    let mut run_link: Option<String> = None;
    let mut previous_run_linked = false;
    let mut events = 0usize;
    let mut shape_counter = 0usize;
    let mut background = None::<String>;
    let mut background_style = None::<StyleReference>;
    // `<p:bgPr>` carries the same fill grammar as a shape. Routing it through a
    // page-sized stand-in shape reuses the gradient stop, angle and kind
    // handling instead of collapsing a gradient to whichever colour came last.
    let mut background_shape = Shape {
        x: 0.0,
        y: 0.0,
        width,
        height,
        ..Shape::default()
    };
    let mut group_stack = Vec::<GroupTransform>::new();
    let mut alternate_content = Vec::<AlternateContentState>::new();
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "slide {page_number} exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = embedded::element_name(local_name(start.name().as_ref()));
                if name == "graphicFrame" {
                    frame_slots.push(page.nodes.len());
                }
                if name == "AlternateContent" {
                    alternate_content.push(AlternateContentState {
                        parent_active: alternate_content_is_active(&alternate_content),
                        ..AlternateContentState::default()
                    });
                    stack.push(name);
                    buffer.clear();
                    continue;
                }
                if name == "Choice" {
                    if let Some(state) = alternate_content.last_mut() {
                        state.branch_active = state.parent_active
                            && !state.selected
                            && (alternate_choice_is_supported(&start)
                                || crate::ooxml::chart::choice_is_drawn(
                                    xml,
                                    usize::try_from(reader.buffer_position()).unwrap_or(xml.len()),
                                    relationships,
                                    slide_part,
                                    package,
                                ));
                        state.selected |= state.branch_active;
                    }
                    stack.push(name);
                    buffer.clear();
                    continue;
                }
                if name == "Fallback" {
                    if let Some(state) = alternate_content.last_mut() {
                        state.branch_active = state.parent_active && !state.selected;
                        state.selected |= state.branch_active;
                    }
                    stack.push(name);
                    buffer.clear();
                    continue;
                }
                if !alternate_content_is_active(&alternate_content) {
                    stack.push(name);
                    buffer.clear();
                    continue;
                }
                if name == "hlinkClick" {
                    note_hyperlink(
                        &start,
                        &stack,
                        relationships,
                        shape.as_mut(),
                        current_run.is_some(),
                        &mut run_link,
                    );
                }
                if name == "grpSp" {
                    group_stack.push(GroupTransform::default());
                } else if shape.is_none()
                    && let Some(group) = group_stack.last_mut()
                {
                    apply_group_transform_event(&start, &name, &stack, group);
                }
                let group_transform = current_group_transform(&group_stack);
                note_background_style(&start, &name, &stack, &mut background_style, theme);
                match name.as_str() {
                    "sp" => {
                        shape_counter += 1;
                        shape = Some(Shape {
                            id: format!("pptx-{id_namespace}-{page_number}-{shape_counter}"),
                            fill: Paint::None,
                            stroke: Stroke {
                                paint: Paint::None,
                                width: 1.0,
                                miter_limit: 10.0,
                                ..Stroke::default()
                            },
                            background_fill: attribute(&start, b"useBgFill")
                                .is_some_and(|value| value == "1" || value == "true"),
                            group_transform,
                            ..Shape::default()
                        });
                    }
                    "pic" => {
                        shape_counter += 1;
                        shape = Some(Shape {
                            kind: ShapeKind::Picture,
                            id: format!("pptx-{id_namespace}-{page_number}-{shape_counter}"),
                            embedded_object_preview: stack.iter().any(|item| item == "oleObj"),
                            group_transform,
                            ..Shape::default()
                        });
                    }
                    "cxnSp" => {
                        shape_counter += 1;
                        shape = Some(Shape {
                            kind: ShapeKind::Connector,
                            id: format!("pptx-{id_namespace}-{page_number}-{shape_counter}"),
                            fill: Paint::None,
                            stroke: Stroke {
                                paint: Paint::solid("#000000"),
                                width: 1.0,
                                miter_limit: 10.0,
                                ..Stroke::default()
                            },
                            preset: "line".into(),
                            group_transform,
                            ..Shape::default()
                        });
                    }
                    "p" if shape.is_some() && stack.iter().any(|item| item == "txBody") => {
                        current_paragraph = Some(Paragraph::default());
                    }
                    "br" if current_paragraph.is_some() && current_run.is_none() => {
                        current_run = Some(line_break());
                    }
                    "r" | "fld" if shape.is_some() && stack.iter().any(|item| item == "txBody") => {
                        // A slide-number field carries the placeholder PowerPoint
                        // last rendered ("<#>") as its cached text, so the cached
                        // text is never what the reader should see.
                        slide_number_field = name == "fld"
                            && attribute(&start, b"type").as_deref() == Some("slidenum");
                        current_run = Some(Run::default());
                    }
                    "t" if shape.is_some() && stack.iter().any(|item| item == "txBody") => {
                        text_buffer.clear();
                    }
                    _ => apply_start(
                        &start,
                        &name,
                        &stack,
                        shape.as_mut().or_else(|| {
                            fill_stand_in(&stack, &mut background_shape, &mut group_stack)
                        }),
                        current_run.as_mut(),
                        current_paragraph.as_mut(),
                        theme,
                        &mut background,
                    ),
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if !alternate_content_is_active(&alternate_content) {
                    buffer.clear();
                    continue;
                }
                if name == "hlinkClick" {
                    note_hyperlink(
                        &start,
                        &stack,
                        relationships,
                        shape.as_mut(),
                        current_run.is_some(),
                        &mut run_link,
                    );
                }
                if shape.is_none()
                    && let Some(group) = group_stack.last_mut()
                {
                    apply_group_transform_event(&start, &name, &stack, group);
                }
                note_background_style(&start, &name, &stack, &mut background_style, theme);
                if name == embedded::TEXT_BOX_ELEMENT {
                    if let Some(shape) = shape.as_mut() {
                        shape.text_box = embedded::text_box_index(&start);
                    }
                } else if name == "br" {
                    push_line_break(current_run.as_mut(), current_paragraph.as_mut());
                } else {
                    apply_start(
                        &start,
                        &name,
                        &stack,
                        shape.as_mut().or_else(|| {
                            fill_stand_in(&stack, &mut background_shape, &mut group_stack)
                        }),
                        current_run.as_mut(),
                        current_paragraph.as_mut(),
                        theme,
                        &mut background,
                    );
                }
            }
            Event::Text(text) => {
                if alternate_content_is_active(&alternate_content)
                    && stack.last().is_some_and(|item| item == "t")
                {
                    text_buffer.push_str(&text.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid slide text: {error}"))
                    })?);
                }
            }
            Event::GeneralRef(reference) => {
                if alternate_content_is_active(&alternate_content)
                    && stack.last().is_some_and(|item| item == "t")
                {
                    text_buffer.push_str(&decode_xml_reference(&reference, "slide text")?);
                }
            }
            Event::End(end) => {
                let name = embedded::element_name(local_name(end.name().as_ref()));
                if name == "AlternateContent" {
                    alternate_content.pop();
                    stack.pop();
                    buffer.clear();
                    continue;
                }
                if matches!(name.as_str(), "Choice" | "Fallback") {
                    if let Some(state) = alternate_content.last_mut() {
                        state.branch_active = false;
                    }
                    stack.pop();
                    buffer.clear();
                    continue;
                }
                if !alternate_content_is_active(&alternate_content) {
                    stack.pop();
                    buffer.clear();
                    continue;
                }
                match name.as_str() {
                    "t" => {
                        if current_run.is_none() {
                            current_run = Some(Run::default());
                        }
                        if let Some(run) = current_run.as_mut() {
                            if slide_number_field {
                                run.text.push_str(&page_number.to_string());
                            } else {
                                run.text.push_str(&text_buffer);
                            }
                        }
                        text_buffer.clear();
                    }
                    "r" | "fld" | "br" => {
                        slide_number_field = false;
                        let link = run_link.take();
                        if let (Some(href), Some(run)) = (link.as_ref(), current_run.as_ref()) {
                            let source_id = shape.as_ref().map(shape_source_id).unwrap_or_default();
                            record_run_link(
                                &mut page,
                                href,
                                &run.text,
                                source_id,
                                previous_run_linked,
                            );
                        }
                        previous_run_linked = link.is_some();
                        if let (Some(paragraph), Some(run)) =
                            (current_paragraph.as_mut(), current_run.take())
                        {
                            paragraph.runs.push(run);
                        }
                    }
                    "p" => {
                        previous_run_linked = false;
                        if let Some(run) = current_run.take() {
                            current_paragraph
                                .get_or_insert_with(Paragraph::default)
                                .runs
                                .push(run);
                        }
                        if let (Some(shape), Some(paragraph)) =
                            (shape.as_mut(), current_paragraph.take())
                        {
                            shape.paragraphs.push(paragraph);
                        }
                    }
                    "gradFill" => {
                        if let Some(shape) = shape.as_mut() {
                            shape.gradient.offset = None;
                        }
                    }
                    "sp" | "pic" | "cxnSp" => {
                        if let Some(mut finished) = shape.take() {
                            if !finished.link_target.is_empty() {
                                let text = finished
                                    .paragraphs
                                    .iter()
                                    .map(|paragraph| {
                                        paragraph
                                            .runs
                                            .iter()
                                            .map(|run| run.text.as_str())
                                            .collect::<String>()
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                page.links.push(Hyperlink {
                                    href: std::mem::take(&mut finished.link_target),
                                    text: text.trim().to_owned(),
                                    source_id: shape_source_id(&finished),
                                    rect: None,
                                });
                            }
                            inherit_shape_geometry(&mut finished, inherited_placeholders);
                            take_group_fill(&mut finished, &group_stack);
                            append_shape(
                                &mut page,
                                finished,
                                relationships,
                                slide_part,
                                package,
                                theme,
                                text_styles,
                                id_namespace,
                            )?;
                        }
                    }
                    "grpSp" => {
                        group_stack.pop();
                    }
                    _ => {}
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if let Some(reference) = &background_style {
        apply_theme_fill(&mut background_shape, reference, theme);
        if let Paint::Solid { color, .. } = &background_shape.fill {
            background = Some(color.clone());
        }
    }
    if !background_shape.picture_relationship_id.is_empty()
        || background_shape.pattern_fill.is_some()
    {
        let before = page.nodes.len();
        background_shape.id = format!("pptx-{id_namespace}-{page_number}-background");
        background_shape.name = "Slide background image".into();
        background_shape.alt_text = background_shape.name.clone();
        background_shape.has_explicit_transform = true;
        if background_shape.image_tile.is_none() && background_shape.pattern_fill.is_none() {
            background_shape.id.push_str("-image");
            background_shape.kind = ShapeKind::Picture;
        }
        append_shape(
            &mut page,
            std::mem::take(&mut background_shape),
            relationships,
            slide_part,
            package,
            theme,
            text_styles,
            id_namespace,
        )?;
        let drawn = page.nodes.split_off(before).into_iter().next();
        if let Some(mut node) = drawn {
            let meta = node_meta_mut(&mut node);
            meta.kind = "background".into();
            meta.semantic_role = "background".into();
            meta.source_id = slide_part.into();
            for slot in frame_slots.iter_mut() {
                *slot += 1;
            }
            page.nodes.insert(0, node);
            background = None;
        }
    }
    finalize_shape_gradient(&mut background_shape);
    let background_paint = match background_shape.fill {
        // A gradient survived; a lone solid colour is still tracked separately
        // because `<p:bg>` can also name one through a style reference.
        fill @ (Paint::LinearGradient(_) | Paint::RadialGradient(_)) => Some(fill),
        _ => background.map(Paint::solid),
    };
    if let Some(fill) = background_paint {
        for slot in frame_slots.iter_mut() {
            *slot += 1;
        }
        page.nodes.insert(
            0,
            Node::Path {
                id: format!("pptx-{id_namespace}-{page_number}-background"),
                d: format!("M 0 0 H {} V {} H 0 Z", fmt(width), fmt(height)),
                fill_rule: "nonzero".into(),
                fill,
                stroke: Stroke::default(),
                transform: IDENTITY,
                clip_id: None,
                meta: SourceMeta {
                    kind: "background".into(),
                    source_id: slide_part.into(),
                    ..SourceMeta::default()
                },
            },
        );
    }
    page.title = page
        .nodes
        .iter()
        .find_map(|node| match node {
            Node::Text { runs, .. } => {
                let value = runs.iter().map(|run| run.text.as_str()).collect::<String>();
                (!value.trim().is_empty()).then(|| value.trim().to_owned())
            }
            _ => None,
        })
        .unwrap_or_default();
    Ok(page)
}

/// Adds the line break of an `<a:br>` to the run it stands in, or to the
/// paragraph as a run of its own.
fn push_line_break(run: Option<&mut Run>, paragraph: Option<&mut Paragraph>) {
    if let Some(run) = run {
        run.text.push('\n');
    } else if let Some(paragraph) = paragraph {
        paragraph.runs.push(line_break());
    }
}

/// An `<a:br>` as a run of its own; its `<a:rPr>` gives the size of a line
/// that holds nothing else.
fn line_break() -> Run {
    let mut run = Run::default();
    run.text.push('\n');
    run
}

/// The page-sized or group-sized stand-in that reads a fill written outside
/// any shape, on `<p:bgPr>` or `<p:grpSpPr>`.
fn fill_stand_in<'a>(
    stack: &[String],
    background: &'a mut Shape,
    groups: &'a mut [GroupTransform],
) -> Option<&'a mut Shape> {
    if stack.iter().any(|item| item == "bgPr") {
        Some(background)
    } else if stack.iter().any(|item| item == "grpSpPr") {
        groups.last_mut().map(|group| group.fill.as_mut())
    } else {
        None
    }
}

/// Moves the scale and the mirroring of the groups around a shape into the
/// shape itself. A group that was resized stretches the shapes in it, but
/// neither their text, insets and line widths nor their shadows, and a
/// mirrored group does not mirror the text.
fn take_group_scale(shape: &mut Shape) {
    let Some([a, b, c, d, e, f]) = shape.group_transform else {
        return;
    };
    let (scale_x, scale_y) = (a.hypot(b), c.hypot(d));
    if !(scale_x.is_finite() && scale_y.is_finite() && scale_x > 1e-9 && scale_y > 1e-9) {
        return;
    }
    // On its side, a shape's width runs along the group's height.
    let on_its_side = (shape.rotation.rem_euclid(180.0) - 90.0).abs() < 45.0;
    let resize = |x: &mut f64, y: &mut f64, width: &mut f64, height: &mut f64| {
        let center_x = (*x + *width / 2.0) * scale_x;
        let center_y = (*y + *height / 2.0) * scale_y;
        let (along, across) = if on_its_side {
            (scale_y, scale_x)
        } else {
            (scale_x, scale_y)
        };
        *width *= along;
        *height *= across;
        *x = center_x - *width / 2.0;
        *y = center_y - *height / 2.0;
    };
    resize(
        &mut shape.x,
        &mut shape.y,
        &mut shape.width,
        &mut shape.height,
    );
    if let (Some(x), Some(y), Some(width), Some(height)) = (
        &mut shape.text_x,
        &mut shape.text_y,
        &mut shape.text_width,
        &mut shape.text_height,
    ) {
        resize(x, y, width, height);
    }
    let mut group = [a / scale_x, b / scale_x, c / scale_y, d / scale_y, e, f];
    let center = |shape: &Shape| (shape.x + shape.width / 2.0, shape.y + shape.height / 2.0);
    if a * d - b * c < 0.0 {
        let (center_x, center_y) = center(shape);
        group = compose(group, flip_matrix(true, false, center_x, center_y));
        shape.rotation = -shape.rotation;
        shape.flip_horizontal = !shape.flip_horizontal;
    }
    // What is left turns and moves the shape. In coordinates of the page,
    // the area kept for its shadow is on the page too.
    let (from_x, from_y) = center(shape);
    let to_x = group[0] * from_x + group[2] * from_y + group[4];
    let to_y = group[1] * from_x + group[3] * from_y + group[5];
    let (move_x, move_y) = (to_x - from_x, to_y - from_y);
    shape.x += move_x;
    shape.y += move_y;
    shape.text_x = shape.text_x.map(|x| x + move_x);
    shape.text_y = shape.text_y.map(|y| y + move_y);
    shape.rotation += group[1].atan2(group[0]).to_degrees();
    shape.group_transform = None;
}

/// Gives a shape filled with `<a:grpFill>` the fill of the nearest group that
/// has one of its own.
fn take_group_fill(shape: &mut Shape, groups: &[GroupTransform]) {
    if !shape.takes_group_fill {
        return;
    }
    let Some(group) = groups
        .iter()
        .rev()
        .map(|group| &group.fill)
        .find(|fill| fill.has_direct_fill && !fill.takes_group_fill)
    else {
        return;
    };
    shape.fill = group.fill.clone();
    shape.gradient.clone_from(&group.gradient);
    shape.pattern_fill.clone_from(&group.pattern_fill);
}

/// Reads a `<p:bgRef>` and the colour inside it.
fn note_background_style(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    reference: &mut Option<StyleReference>,
    theme: &Theme,
) {
    if name == "bgRef" {
        *reference = Some(StyleReference::read(start));
    } else if let Some(reference) = reference
        && stack.iter().any(|item| item == "bgRef")
    {
        reference.apply(start, name, theme);
    }
}

fn apply_group_transform_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    group: &mut GroupTransform,
) {
    match name {
        "xfrm" if stack.iter().any(|item| item == "grpSpPr") => {
            group.rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0;
            group.flip_horizontal =
                attribute(start, b"flipH").is_some_and(|value| value == "1" || value == "true");
            group.flip_vertical =
                attribute(start, b"flipV").is_some_and(|value| value == "1" || value == "true");
        }
        "off" if stack.iter().any(|item| item == "xfrm") => {
            group.offset_x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            group.offset_y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext" if stack.iter().any(|item| item == "xfrm") => {
            group.extent_x =
                parse_i64(attribute(start, b"cx"), 12_700).max(1) as f64 / EMU_PER_POINT;
            group.extent_y =
                parse_i64(attribute(start, b"cy"), 12_700).max(1) as f64 / EMU_PER_POINT;
        }
        "chOff" if stack.iter().any(|item| item == "xfrm") => {
            group.child_offset_x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            group.child_offset_y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "chExt" if stack.iter().any(|item| item == "xfrm") => {
            group.child_extent_x =
                parse_i64(attribute(start, b"cx"), 12_700).max(1) as f64 / EMU_PER_POINT;
            group.child_extent_y =
                parse_i64(attribute(start, b"cy"), 12_700).max(1) as f64 / EMU_PER_POINT;
        }
        _ => {}
    }
}

fn current_group_transform(groups: &[GroupTransform]) -> Option<Matrix> {
    (!groups.is_empty()).then(|| {
        groups
            .iter()
            .fold(IDENTITY, |matrix, group| compose(matrix, group.matrix()))
    })
}

impl GroupTransform {
    fn matrix(&self) -> Matrix {
        let scale_x = self.extent_x / self.child_extent_x.max(1e-12);
        let scale_y = self.extent_y / self.child_extent_y.max(1e-12);
        let base = [
            scale_x,
            0.0,
            0.0,
            scale_y,
            self.offset_x - self.child_offset_x * scale_x,
            self.offset_y - self.child_offset_y * scale_y,
        ];
        let center_x = self.offset_x + self.extent_x / 2.0;
        let center_y = self.offset_y + self.extent_y / 2.0;
        let horizontal = if self.flip_horizontal { -1.0 } else { 1.0 };
        let vertical = if self.flip_vertical { -1.0 } else { 1.0 };
        let flip = [
            horizontal,
            0.0,
            0.0,
            vertical,
            center_x * (1.0 - horizontal),
            center_y * (1.0 - vertical),
        ];
        compose(
            rotation_matrix(self.rotation, center_x, center_y),
            compose(flip, base),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_start(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    shape: Option<&mut Shape>,
    current_run: Option<&mut Run>,
    current_paragraph: Option<&mut Paragraph>,
    theme: &Theme,
    background: &mut Option<String>,
) {
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "hiddenFill" | "hiddenLine" | "hiddenEffects"))
    {
        return;
    }
    let mut shape = shape;
    if stack.iter().any(|item| item == "lstStyle") {
        if let Some(shape) = shape {
            apply_list_style_event(start, name, stack, &mut shape.list_style, theme);
        }
        return;
    }
    if name != "effectRef" && stack.iter().any(|item| item == "style") {
        if let Some(shape) = shape {
            apply_shape_style_event(start, name, stack, shape, theme);
        }
        return;
    }
    let in_background = stack.iter().any(|item| item == "bgPr");
    let target = paint_target(stack);
    let parent = stack.last().map_or("", String::as_str);
    let line_of_shape = parent == "ln" && stack.iter().rev().nth(1).is_some_and(|i| i == "spPr");
    if let Some(shape) = shape.as_deref_mut()
        && matches!(
            name,
            "noFill" | "solidFill" | "gradFill" | "blipFill" | "pattFill" | "grpFill"
        )
    {
        if matches!(parent, "spPr" | "grpSpPr") {
            shape.has_direct_fill = true;
            shape.takes_group_fill = name == "grpFill";
        }
        shape.has_direct_line_paint |= line_of_shape;
    }
    match name {
        "cNvPr" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.name = attribute(start, b"name").unwrap_or_default();
                shape.alt_text = attribute(start, b"descr").unwrap_or_default();
            }
        }
        "off" if stack.iter().any(|item| item == "txXfrm") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.text_x = Some(parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT);
                shape.text_y = Some(parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT);
            }
        }
        "ext" if stack.iter().any(|item| item == "txXfrm") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.text_width =
                    Some(parse_i64(attribute(start, b"cx"), 0).max(0) as f64 / EMU_PER_POINT);
                shape.text_height =
                    Some(parse_i64(attribute(start, b"cy"), 0).max(0) as f64 / EMU_PER_POINT);
            }
        }
        "off" if stack.iter().any(|item| item == "xfrm") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.has_explicit_transform = true;
                shape.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
                shape.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
            }
        }
        "ext" if stack.iter().any(|item| item == "xfrm") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.has_explicit_transform = true;
                // `cx`/`cy` are unsigned in the schema, but generators do emit a
                // negative extent and PowerPoint still shows the shape. Reading
                // the magnitude keeps the text on the slide; dropping the shape
                // would lose it outright.
                shape.width = (parse_i64(attribute(start, b"cx"), 0) as f64).abs() / EMU_PER_POINT;
                shape.height = (parse_i64(attribute(start, b"cy"), 0) as f64).abs() / EMU_PER_POINT;
            }
        }
        "xfrm" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0;
                shape.flip_horizontal = is_true(attribute(start, b"flipH"));
                shape.flip_vertical = is_true(attribute(start, b"flipV"));
            }
        }
        "camera" if parent == "scene3d" => {
            if let Some(shape) = shape.as_deref_mut() {
                let camera = Some(Camera::preset(start));
                if stack.iter().any(|item| item == "bodyPr") {
                    shape.text_camera = camera;
                } else {
                    shape.camera = camera;
                }
            }
        }
        "rot" if parent == "camera" => {
            if let Some(shape) = shape.as_deref_mut() {
                let camera = if stack.iter().any(|item| item == "bodyPr") {
                    &mut shape.text_camera
                } else {
                    &mut shape.camera
                };
                if let Some(camera) = camera {
                    camera.turn(start);
                }
            }
        }
        "txXfrm" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.text_rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0;
            }
        }
        "prstGeom" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.preset = attribute(start, b"prst").unwrap_or_else(|| "rect".into());
            }
        }
        "custGeom" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.custom_geometry = true;
            }
        }
        "gd" if stack.iter().any(|item| item == "custGeom") => {
            if let Some(shape) = shape.as_deref_mut()
                && let (Some(guide_name), Some(formula)) =
                    (attribute(start, b"name"), attribute(start, b"fmla"))
            {
                shape.custom_guides.insert(guide_name, formula);
            }
        }
        "gd" if stack.iter().any(|item| item == "prstGeom")
            && stack.iter().any(|item| item == "avLst") =>
        {
            if let Some(shape) = shape.as_deref_mut()
                && let (Some(guide_name), Some(formula)) =
                    (attribute(start, b"name"), attribute(start, b"fmla"))
                && let Some(value) = formula
                    .strip_prefix("val ")
                    .and_then(|value| value.parse::<f64>().ok())
            {
                shape.preset_adjustments.insert(guide_name, value);
            }
        }
        "path"
            if stack.iter().any(|item| item == "pathLst")
                && stack.iter().any(|item| item == "custGeom") =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                shape.custom_paths.push(CustomGeometryPath {
                    width: attribute(start, b"w")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0.0),
                    height: attribute(start, b"h")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0.0),
                    unfilled: attribute(start, b"fill").as_deref() == Some("none"),
                    unstroked: attribute(start, b"stroke")
                        .is_some_and(|value| value == "0" || value == "false"),
                    shade: preset_shade(attribute(start, b"fill").as_deref().unwrap_or("")),
                    commands: Vec::new(),
                });
            }
        }
        "moveTo" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(
                shape.as_deref_mut(),
                CustomGeometryCommand::Move(Vec::new()),
            );
        }
        "lnTo" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(
                shape.as_deref_mut(),
                CustomGeometryCommand::Line(Vec::new()),
            );
        }
        "cubicBezTo" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(
                shape.as_deref_mut(),
                CustomGeometryCommand::Cubic(Vec::new()),
            );
        }
        "quadBezTo" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(
                shape.as_deref_mut(),
                CustomGeometryCommand::Quadratic(Vec::new()),
            );
        }
        "arcTo" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(
                shape.as_deref_mut(),
                CustomGeometryCommand::Arc {
                    width_radius: attribute(start, b"wR").unwrap_or_else(|| "0".into()),
                    height_radius: attribute(start, b"hR").unwrap_or_else(|| "0".into()),
                    start_angle: attribute(start, b"stAng").unwrap_or_else(|| "0".into()),
                    sweep_angle: attribute(start, b"swAng").unwrap_or_else(|| "0".into()),
                },
            );
        }
        "close" if stack.iter().any(|item| item == "custGeom") => {
            push_custom_geometry_command(shape.as_deref_mut(), CustomGeometryCommand::Close);
        }
        "pt" if stack.iter().any(|item| item == "custGeom") => {
            if let Some(path) = shape
                .as_deref_mut()
                .and_then(|shape| shape.custom_paths.last_mut())
            {
                let point = (
                    attribute(start, b"x").unwrap_or_else(|| "0".into()),
                    attribute(start, b"y").unwrap_or_else(|| "0".into()),
                );
                if let Some(
                    CustomGeometryCommand::Move(points)
                    | CustomGeometryCommand::Line(points)
                    | CustomGeometryCommand::Cubic(points)
                    | CustomGeometryCommand::Quadratic(points),
                ) = path.commands.last_mut()
                {
                    points.push(point);
                }
            }
        }
        "glow"
            if stack.iter().any(|item| item == "effectLst")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                let effect = drawingml_glow(start);
                if stack
                    .iter()
                    .any(|item| matches!(item.as_str(), "rPr" | "defRPr" | "endParaRPr"))
                {
                    shape.text_glow = Some(effect);
                } else if stack.iter().any(|item| item == "spPr") {
                    shape.glow = Some(effect);
                }
            }
        }
        "bodyPr" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.vertical_anchor = attribute(start, b"anchor").unwrap_or_default();
                if let Some(vertical) = attribute(start, b"vert") {
                    shape.text_vertical = vertical;
                }
                let [left, right, top, bottom] = text_margins(start);
                shape.text_margin_left = left;
                shape.text_margin_right = right;
                shape.text_margin_top = top;
                shape.text_margin_bottom = bottom;
                read_text_flow(shape, start);
            }
        }
        "prstTxWarp" => {
            if let Some(shape) = shape.as_deref_mut() {
                let warp = attribute(start, b"prst").unwrap_or_default();
                // The others set the letters along a curve.
                shape.text_stretched = !["NoShape", "Arch", "Circle", "Button", "Ring"]
                    .iter()
                    .any(|kind| warp.starts_with(&format!("text{kind}")));
            }
        }
        "spAutoFit" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.fits_text = true;
            }
        }
        "normAutofit" => {
            if let Some(shape) = shape.as_deref_mut() {
                let share = |key: &[u8], default: i64| {
                    parse_i64(attribute(start, key), default) as f64 / 100_000.0
                };
                shape.text_scale = Some(share(b"fontScale", 100_000).clamp(0.01, 1.0));
                shape.line_spacing_reduction = share(b"lnSpcReduction", 0).clamp(0.0, 0.9);
            }
        }
        "ph" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.placeholder_key = placeholder_key(start);
                shape.placeholder_type = attribute(start, b"type").unwrap_or_else(|| "body".into());
            }
        }
        "ln" if target != PaintTarget::Text => {
            if let Some(shape) = shape.as_deref_mut() {
                let width = attribute(start, b"w");
                shape.has_direct_line_width = width.is_some();
                shape.stroke.width = parse_i64(width, 12_700) as f64 / EMU_PER_POINT;
                shape.compound_line = attribute(start, b"cmpd").unwrap_or_default();
                shape.line_cap = attribute(start, b"cap").map(|cap| line_cap(&cap));
            }
        }
        "custDash" if target == PaintTarget::ShapeStroke => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.has_direct_dash = true;
                shape.stroke.dash_array.clear();
            }
        }
        // Dash and gap lengths in thousandths of a percent of the line width.
        "ds" if target == PaintTarget::ShapeStroke && parent == "custDash" => {
            if let Some(shape) = shape.as_deref_mut() {
                let width = shape.stroke.width.max(0.25);
                for key in [&b"d"[..], b"sp"] {
                    let value = parse_i64(attribute(start, key), 100_000).max(1) as f64;
                    shape.stroke.dash_array.push(value / 100_000.0 * width);
                }
            }
        }
        "headEnd" | "tailEnd"
            if stack.iter().any(|item| item == "ln")
                && !stack.iter().any(|item| {
                    matches!(
                        item.as_str(),
                        "rPr" | "defRPr" | "endParaRPr" | "style" | "tcPr"
                    )
                }) =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                let end = LineEnd::read(
                    attribute(start, b"type"),
                    attribute(start, b"w"),
                    attribute(start, b"len"),
                );
                if name == "headEnd" {
                    shape.head_end = end;
                } else {
                    shape.tail_end = end;
                }
            }
        }
        "prstDash" if target == PaintTarget::ShapeStroke => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.has_direct_dash = true;
                shape.stroke.dash_array =
                    preset_dash(attribute(start, b"val").as_deref(), shape.stroke.width);
            }
        }
        "effectLst"
            if stack.iter().any(|item| item == "spPr")
                && !stack.iter().any(|item| {
                    matches!(
                        item.as_str(),
                        "style" | "rPr" | "defRPr" | "endParaRPr" | "hiddenEffects"
                    )
                }) =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                shape.has_direct_shape_effects = true;
            }
        }
        "softEdge" | "reflection"
            if stack.iter().any(|item| item == "effectLst")
                && stack.iter().any(|item| item == "spPr")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                if name == "softEdge" {
                    let radius = parse_i64(attribute(start, b"rad"), 0) as f64 / EMU_PER_POINT;
                    shape.soft_edge = (radius > 0.0).then_some(radius);
                } else {
                    shape.reflection = Some(Reflection::read(start));
                }
            }
        }
        "outerShdw"
            if stack.iter().any(|item| item == "effectLst")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                let (effect, rotate_with_shape) = drawingml_outer_shadow(start);
                if stack
                    .iter()
                    .any(|item| matches!(item.as_str(), "rPr" | "defRPr" | "endParaRPr"))
                {
                    shape.text_outer_shadow = Some(effect);
                } else if stack.iter().any(|item| item == "spPr") {
                    shape.outer_shadow = Some(ShapeShadow {
                        effect,
                        rotate_with_shape,
                    });
                }
            }
        }
        "effectRef" if stack.iter().any(|item| item == "style") => {
            if let Some(shape) = shape.as_deref_mut()
                && !shape.has_direct_shape_effects
                && let Some(style) =
                    theme.effect_style(parse_i64(attribute(start, b"idx"), 0).max(0) as usize)
            {
                if shape.outer_shadow.is_none() {
                    shape.outer_shadow.clone_from(&style.outer_shadow);
                }
                if shape.glow.is_none() {
                    shape.glow.clone_from(&style.glow);
                }
            }
        }
        "round" if target == PaintTarget::ShapeStroke => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.line_join = Some(LineJoin::Round);
            }
        }
        "miter" if target == PaintTarget::ShapeStroke => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.line_join = Some(LineJoin::Miter);
            }
        }
        "scene3d" if parent == "spPr" => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.lit = true;
            }
        }
        "bevelT" | "bevelB" | "contourClr"
            if parent == "sp3d" && stack.iter().any(|item| item == "spPr") =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                shape.raised = true;
            }
        }
        "bevel" if target == PaintTarget::ShapeStroke => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.line_join = Some(LineJoin::Bevel);
            }
        }
        "pattFill" if target == PaintTarget::ShapeFill => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.pattern_fill = Some(DrawingPatternFill::new(
                    attribute(start, b"prst").unwrap_or_default(),
                ));
            }
        }
        "gs" if stack.iter().any(|item| item == "gradFill") => {
            if let Some(gradient) = active_gradient(shape.as_deref_mut(), current_run, target) {
                gradient.offset = Some(parse_i64(attribute(start, b"pos"), 0) as f64 / 100_000.0);
            }
        }
        "lin" if stack.iter().any(|item| item == "gradFill") => {
            if let Some(gradient) = active_gradient(shape.as_deref_mut(), current_run, target) {
                gradient.scaled = is_true(attribute(start, b"scaled"));
                gradient.angle = parse_i64(attribute(start, b"ang"), 0) as f64 / 60_000.0;
                gradient.kind = "linear".into();
            }
        }
        "path" if stack.iter().any(|item| item == "gradFill") => {
            if let Some(gradient) = active_gradient(shape.as_deref_mut(), current_run, target) {
                gradient.kind = attribute(start, b"path").unwrap_or_else(|| "circle".into());
            }
        }
        "fillToRect" if stack.iter().any(|item| item == "gradFill") => {
            if let Some(gradient) = active_gradient(shape.as_deref_mut(), current_run, target) {
                let [left, top, right, bottom] = [&b"l"[..], b"t", b"r", b"b"].map(|side| {
                    (parse_i64(attribute(start, side), 0) as f64 / 100_000.0).clamp(0.0, 1.0)
                });
                let middle = |low: f64, high: f64| ((low + 1.0 - high) / 2.0).clamp(0.0, 1.0);
                gradient.center = Some((middle(left, right), middle(top, bottom)));
            }
        }
        "alpha"
            if stack
                .iter()
                .any(|item| matches!(item.as_str(), "duotone" | "clrChange")) =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                apply_image_effect_alpha(
                    shape,
                    stack,
                    parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0,
                );
            }
        }
        "alpha" if stack.iter().any(|item| item == "gradFill") => {
            if let Some(gradient) = active_gradient(shape.as_deref_mut(), current_run, target)
                && let Some(stop) = gradient.stops.last_mut()
            {
                stop.opacity = parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0;
            }
        }
        "alpha" if stack.iter().any(|item| item == "pattFill") => {
            if let Some(color) = shape
                .as_deref_mut()
                .and_then(|shape| active_pattern_color_mut(shape, stack))
            {
                color.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
        }
        "alpha"
            if stack.iter().any(|item| item == "outerShdw")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(shadow) = shape
                .as_deref_mut()
                .and_then(|shape| active_outer_shadow_mut(shape, stack))
            {
                shadow.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
        }
        "alpha"
            if stack.iter().any(|item| item == "glow")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(glow) = shape
                .as_deref_mut()
                .and_then(|shape| active_glow_mut(shape, stack))
            {
                glow.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack
                .iter()
                .any(|item| matches!(item.as_str(), "duotone" | "clrChange")) =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                apply_image_effect_color_transform(
                    shape,
                    stack,
                    name,
                    parse_i64(attribute(start, b"val"), 0) as f64,
                );
            }
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack.iter().any(|item| item == "pattFill") =>
        {
            if let Some(color) = shape
                .as_deref_mut()
                .and_then(|shape| active_pattern_color_mut(shape, stack))
            {
                let raw_value = parse_i64(attribute(start, b"val"), 0) as f64;
                if matches!(name, "alphaOff" | "alphaMod") {
                    color.opacity = transformed_alpha(color.opacity, name, raw_value);
                } else {
                    color.color = transformed_drawingml_color(&color.color, name, raw_value);
                }
            }
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack.iter().any(|item| item == "glow")
                && !stack.iter().any(|item| item == "hiddenEffects") =>
        {
            if let Some(glow) = shape
                .as_deref_mut()
                .and_then(|shape| active_glow_mut(shape, stack))
            {
                apply_glow_color_transform(
                    glow,
                    name,
                    parse_i64(attribute(start, b"val"), 0) as f64,
                );
            }
        }
        "srgbClr" | "sysClr" | "schemeClr" | "prstClr"
            if stack
                .iter()
                .any(|item| matches!(item.as_str(), "duotone" | "clrChange")) =>
        {
            if let Some(shape) = shape.as_deref_mut() {
                let color = match name {
                    "schemeClr" => theme.color(&attribute(start, b"val").unwrap_or_default()),
                    "sysClr" => color_from_hex(
                        &attribute(start, b"lastClr")
                            .or_else(|| attribute(start, b"val"))
                            .unwrap_or_default(),
                        "#000000",
                    ),
                    "prstClr" => {
                        drawingml_preset_color(&attribute(start, b"val").unwrap_or_default())
                    }
                    _ => color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000"),
                };
                set_image_effect_color(shape, stack, color);
            }
        }
        "srgbClr" | "sysClr" | "schemeClr" if stack.iter().any(|item| item == "pattFill") => {
            if let Some(color) = shape
                .as_deref_mut()
                .and_then(|shape| active_pattern_color_mut(shape, stack))
            {
                color.color = match name {
                    "schemeClr" => theme.color(&attribute(start, b"val").unwrap_or_default()),
                    "sysClr" => color_from_hex(
                        &attribute(start, b"lastClr")
                            .or_else(|| attribute(start, b"val"))
                            .unwrap_or_default(),
                        "#000000",
                    ),
                    _ => color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000"),
                };
            }
        }
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr"
            if stack.iter().any(|item| item == "outerShdw") =>
        {
            if let Some(shadow) = shape
                .as_deref_mut()
                .and_then(|shape| active_outer_shadow_mut(shape, stack))
                && let Some(color) = drawingml_color(start, name, theme)
            {
                shadow.color = color;
            }
        }
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr"
            if stack.iter().any(|item| item == "glow") =>
        {
            if let Some(glow) = shape
                .as_deref_mut()
                .and_then(|shape| active_glow_mut(shape, stack))
                && let Some(color) = drawingml_color(start, name, theme)
            {
                glow.color = color;
            }
        }
        // Colours of effects that are not drawn must not repaint the shape.
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr" | "alpha" | "alphaOff" | "alphaMod"
        | "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
            if stack.iter().any(|item| {
                matches!(
                    item.as_str(),
                    "effectLst" | "effectDag" | "scene3d" | "sp3d"
                )
            }) => {}
        _ if parent == "highlight"
            || stack.iter().rev().nth(1).is_some_and(|i| i == "highlight") =>
        {
            if let Some(run) = current_run {
                apply_paint_event(&mut run.highlight, start, name, theme);
            }
        }
        _ if stack.iter().any(|item| item == "buClr") => {
            if let Some(paragraph) = current_paragraph {
                apply_paint_event(&mut paragraph.bullet_color, start, name, theme);
            }
        }
        "alpha" => {
            apply_paint_opacity(
                shape.as_deref_mut(),
                current_run,
                target,
                parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0,
            );
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod" => {
            apply_drawingml_color_transform(
                shape.as_deref_mut(),
                current_run,
                target,
                name,
                parse_i64(attribute(start, b"val"), 0) as f64,
                stack.iter().any(|item| item == "gradFill"),
            );
        }
        "srgbClr" | "schemeClr" | "sysClr" | "prstClr" => {
            let Some(color) = drawingml_color(start, name, theme) else {
                return;
            };
            if stack.iter().any(|item| item == "gradFill") {
                append_gradient_stop(
                    active_gradient(shape.as_deref_mut(), current_run, target),
                    color.clone(),
                );
            } else {
                apply_color(shape.as_deref_mut(), current_run, target, color.clone());
            }
            if in_background {
                *background = Some(color);
            }
        }
        "noFill" => {
            if let Some(shape) = shape {
                match target {
                    PaintTarget::ShapeStroke => shape.stroke.paint = Paint::None,
                    PaintTarget::ShapeFill => {
                        shape.fill = Paint::None;
                        shape.gradient.stops.clear();
                    }
                    PaintTarget::Text | PaintTarget::TextOutline => {}
                }
            }
        }
        "stretch" if parent == "blipFill" && target == PaintTarget::ShapeFill => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_stretched = true;
            }
        }
        "tile" if parent == "blipFill" && target == PaintTarget::ShapeFill => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_tile = Some(ImageTile::read(start));
            }
        }
        "alphaModFix" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                let amount = attribute(start, b"amt").and_then(|value| value.parse::<f64>().ok());
                shape.image_transparency =
                    1.0 - (amount.unwrap_or(100_000.0) / 100_000.0).clamp(0.0, 1.0);
            }
        }
        "duotone" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_effects.push(ImageColorEffect::Duotone {
                    dark: "#000000".into(),
                    light: "#FFFFFF".into(),
                });
                shape.duotone_color_index = 0;
            }
        }
        "grayscl" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_effects.push(ImageColorEffect::Grayscale);
            }
        }
        "biLevel" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_effects.push(ImageColorEffect::Threshold {
                    level: parse_i64(attribute(start, b"thresh"), 50_000) as f64 / 100_000.0,
                });
            }
        }
        "lum" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_effects.push(ImageColorEffect::Luminance {
                    brightness: (parse_i64(attribute(start, b"bright"), 0) as f64 / 100_000.0)
                        .clamp(-1.0, 1.0),
                    contrast: (parse_i64(attribute(start, b"contrast"), 0) as f64 / 100_000.0)
                        .clamp(-1.0, 1.0),
                });
            }
        }
        "clrChange" if stack.iter().any(|item| item == "blip") => {
            if let Some(shape) = shape.as_deref_mut() {
                shape.image_effects.push(ImageColorEffect::ColorChange {
                    from: "#000000".into(),
                    to: "#000000".into(),
                    to_opacity: 1.0,
                });
            }
        }
        "srcRect" | "fillRect" if stack.iter().any(|item| item == "blipFill") => {
            if let Some(shape) = shape.as_deref_mut() {
                let place = if name == "srcRect" {
                    &mut shape.image_crop
                } else {
                    &mut shape.image_place
                };
                *place = Some(ImageCrop {
                    left: parse_i64(attribute(start, b"l"), 0) as f64 / 100_000.0,
                    top: parse_i64(attribute(start, b"t"), 0) as f64 / 100_000.0,
                    right: parse_i64(attribute(start, b"r"), 0) as f64 / 100_000.0,
                    bottom: parse_i64(attribute(start, b"b"), 0) as f64 / 100_000.0,
                });
            }
        }
        "blip" | "svgBlip" => {
            if let Some(shape) = shape
                && let Some(relationship_id) =
                    attribute(start, b"embed").or_else(|| attribute(start, b"link"))
                && !relationship_id.is_empty()
            {
                shape.picture_relationship_id = relationship_id;
            }
        }
        "videoFile" | "audioFile" => {
            if let Some(shape) = shape {
                shape.media_relationship_id = attribute(start, b"link").unwrap_or_default();
                shape.media_kind = name.trim_end_matches("File").into();
            }
        }
        "media" if stack.iter().any(|item| item == "nvPr") => {
            if let Some(shape) = shape
                && let Some(relationship_id) = attribute(start, b"embed")
            {
                shape.media_relationship_id = relationship_id;
                if shape.media_kind.is_empty() {
                    shape.media_kind = "video".into();
                }
            }
        }
        "rPr" | "defRPr" => {
            if let Some(run) = current_run {
                if let Some(size) = attribute(start, b"sz") {
                    run.font_size = size.parse::<f64>().unwrap_or(1_200.0) / 100.0;
                }
                if let Some(bold) = attribute(start, b"b") {
                    run.bold = Some(is_true(Some(bold)));
                }
                if let Some(italic) = attribute(start, b"i") {
                    run.italic = Some(is_true(Some(italic)));
                }
                if let Some(capitals) = attribute(start, b"cap") {
                    run.capitals = Some(capitals);
                }
                run.spacing = letter_spacing(start).or(run.spacing);
                run.kerned_from = kerned_from(start).or(run.kerned_from);
                if let Some(raised) = attribute(start, b"baseline") {
                    run.raised =
                        parse_i64(Some(raised), 0).clamp(-100_000, 100_000) as f64 / 100_000.0;
                }
                apply_drawingml_text_lines(run, start);
            }
        }
        "sym" => {
            if let Some(run) = current_run {
                run.symbol_font = attribute(start, b"typeface");
            }
        }
        "latin" | "ea" | "cs" => {
            if let Some(run) = current_run
                && let Some(font_family) = run_typeface(name, start, theme)
            {
                if name == "ea" {
                    run.east_asian = Some(font_family);
                } else {
                    run.latin = Some(font_family);
                }
            }
        }
        "pPr" => {
            if let Some(paragraph) = current_paragraph {
                paragraph.level = parse_i64(attribute(start, b"lvl"), 0).max(0) as usize;
                paragraph.alignment =
                    attribute(start, b"algn").map(|alignment| match alignment.as_str() {
                        "ctr" => TextAnchor::Middle,
                        "r" => TextAnchor::End,
                        _ => TextAnchor::Start,
                    });
                paragraph.spread = Spread::read(start);
                paragraph.tabs.read_every(start);
                paragraph.margin_left = attribute(start, b"marL")
                    .and_then(|value| value.parse::<f64>().ok())
                    .map(|value| value / EMU_PER_POINT);
                paragraph.indent = attribute(start, b"indent")
                    .and_then(|value| value.parse::<f64>().ok())
                    .map(|value| value / EMU_PER_POINT);
            }
        }
        // Self-closing children of `<a:pPr>`; `current_paragraph` is set only
        // inside `<a:p>`, so a master's `<a:lvl1pPr>` cannot reach here.
        "buChar" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.bullet = attribute(start, b"char").map(Bullet::Character);
            }
        }
        "buAutoNum" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.bullet = Some(auto_number(start));
            }
        }
        "tab" if parent == "tabLst" => {
            if let Some(paragraph) = current_paragraph {
                paragraph.tabs.push(start);
            }
        }
        "buFont" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.bullet_font = attribute(start, b"typeface");
            }
        }
        "buSzPct" | "buSzPts" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.bullet_size = BulletSize::read(start, name);
            }
        }
        "buNone" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.bullet = Some(Bullet::None);
            }
        }
        "spcPct" | "spcPts" if stack.iter().any(|item| item == "pPr") => {
            if let Some(paragraph) = current_paragraph {
                paragraph.spacing.apply(start, name, stack);
            }
        }
        "endParaRPr" => {
            if let Some(paragraph) = current_paragraph
                && let Some(size) = attribute(start, b"sz").and_then(|v| v.parse::<f64>().ok())
                && size.is_finite()
            {
                paragraph.end_font_size = Some((size / 100.0).clamp(1.0, 4_000.0));
            }
        }
        // A link that keeps the colour of its text.
        "hlinkClr" if attribute(start, b"val").as_deref() == Some("tx") => {
            if let Some(run) = current_run
                && let Some(fill) = shape.and_then(|shape| shape.fill_before_link.take())
            {
                run.fill = fill;
            }
        }
        "hlinkClick" => {
            if let Some(run) = current_run {
                if let Some(shape) = shape {
                    shape.fill_before_link = Some(run.fill.clone());
                }
                run.fill = Paint::solid(theme.color("hlink"));
                run.underline = true;
            }
        }
        _ => {}
    }
}

/// Records the outside target of an `<a:hlinkClick>`: on a run it waits in
/// `run_link` until the run ends; on a shape's `<p:cNvPr>` it is kept on the
/// shape. The target is recorded as written and never followed; a link to
/// another slide or a PowerPoint action has no outside target and is left out.
fn note_hyperlink(
    start: &quick_xml::events::BytesStart<'_>,
    stack: &[String],
    relationships: &Relationships,
    shape: Option<&mut Shape>,
    in_run: bool,
    run_link: &mut Option<String>,
) {
    let Some(target) = attribute(start, b"id")
        .and_then(|id| relationships.external_target(&id).map(str::to_owned))
    else {
        return;
    };
    if in_run {
        *run_link = Some(target);
    } else if let Some(shape) = shape
        && stack.last().is_some_and(|item| item == "cNvPr")
    {
        shape.link_target = target;
    }
}

/// The name a shape's nodes carry as [`SourceMeta::source_id`].
fn shape_source_id(shape: &Shape) -> String {
    if shape.name.is_empty() {
        shape.id.clone()
    } else {
        shape.name.clone()
    }
}

/// Adds a linked run to the page's links, joining it to the link before it
/// when the previous run carried the same target.
fn record_run_link(page: &mut Page, href: &str, text: &str, source_id: String, joined: bool) {
    if text.is_empty() {
        return;
    }
    if joined
        && let Some(last) = page.links.last_mut()
        && last.href == href
        && last.source_id == source_id
    {
        last.text.push_str(text);
        return;
    }
    page.links.push(Hyperlink {
        href: href.to_owned(),
        text: text.to_owned(),
        source_id,
        rect: None,
    });
}

fn active_outer_shadow_mut<'a>(
    shape: &'a mut Shape,
    stack: &[String],
) -> Option<&'a mut OuterShadow> {
    if stack.iter().any(|item| item == "hiddenEffects") {
        return None;
    }
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "rPr" | "defRPr" | "endParaRPr"))
    {
        shape.text_outer_shadow.as_mut()
    } else {
        shape.outer_shadow.as_mut().map(|shadow| &mut shadow.effect)
    }
}

fn active_glow_mut<'a>(shape: &'a mut Shape, stack: &[String]) -> Option<&'a mut GlowEffect> {
    if stack.iter().any(|item| item == "hiddenEffects") {
        return None;
    }
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "rPr" | "defRPr" | "endParaRPr"))
    {
        shape.text_glow.as_mut()
    } else {
        shape.glow.as_mut()
    }
}

fn active_pattern_color_mut<'a>(
    shape: &'a mut Shape,
    stack: &[String],
) -> Option<&'a mut PatternColor> {
    let pattern = shape.pattern_fill.as_mut()?;
    if stack.iter().any(|item| item == "fgClr") {
        Some(&mut pattern.foreground)
    } else if stack.iter().any(|item| item == "bgClr") {
        Some(&mut pattern.background)
    } else {
        None
    }
}

fn set_image_effect_color(shape: &mut Shape, stack: &[String], color: String) {
    if stack.iter().any(|item| item == "duotone") {
        let index = shape.duotone_color_index.min(1);
        if let Some(ImageColorEffect::Duotone { dark, light }) = shape.image_effects.last_mut() {
            if index == 0 {
                *dark = color;
            } else {
                *light = color;
            }
            shape.duotone_color_index = shape.duotone_color_index.saturating_add(1);
        }
    } else if stack.iter().any(|item| item == "clrChange")
        && let Some(ImageColorEffect::ColorChange { from, to, .. }) = shape.image_effects.last_mut()
    {
        if stack.iter().any(|item| item == "clrFrom") {
            *from = color;
        } else if stack.iter().any(|item| item == "clrTo") {
            *to = color;
        }
    }
}

fn apply_image_effect_color_transform(
    shape: &mut Shape,
    stack: &[String],
    operation: &str,
    raw_value: f64,
) {
    if stack.iter().any(|item| item == "duotone") {
        let index = shape.duotone_color_index.saturating_sub(1).min(1);
        if let Some(ImageColorEffect::Duotone { dark, light }) = shape.image_effects.last_mut() {
            let target = if index == 0 { dark } else { light };
            *target = transformed_drawingml_color(target, operation, raw_value);
        }
    } else if stack.iter().any(|item| item == "clrChange")
        && let Some(ImageColorEffect::ColorChange { from, to, .. }) = shape.image_effects.last_mut()
    {
        let target = if stack.iter().any(|item| item == "clrFrom") {
            from
        } else {
            to
        };
        *target = transformed_drawingml_color(target, operation, raw_value);
    }
}

fn apply_image_effect_alpha(shape: &mut Shape, stack: &[String], opacity: f64) {
    if stack.iter().any(|item| item == "clrTo")
        && let Some(ImageColorEffect::ColorChange { to_opacity, .. }) =
            shape.image_effects.last_mut()
    {
        *to_opacity = opacity.clamp(0.0, 1.0);
    }
}

fn push_custom_geometry_command(shape: Option<&mut Shape>, command: CustomGeometryCommand) {
    if let Some(path) = shape.and_then(|shape| shape.custom_paths.last_mut()) {
        path.commands.push(command);
    }
}

fn append_gradient_stop(gradient: Option<&mut GradientFill>, color: String) {
    let Some(gradient) = gradient else {
        return;
    };
    gradient.stops.push(GradientStop {
        offset: gradient.offset.unwrap_or(0.0).clamp(0.0, 1.0),
        color,
        opacity: 1.0,
    });
}

/// How opaque a fill is.
fn fill_opacity(fill: &Paint) -> f64 {
    match fill {
        Paint::None => 0.0,
        Paint::Solid { opacity, .. } | Paint::PatternRef { opacity, .. } => *opacity,
        Paint::LinearGradient(_) | Paint::RadialGradient(_) => 1.0,
    }
}

fn finalize_shape_gradient(shape: &mut Shape) {
    let bounds = [shape.x, shape.y, shape.width, shape.height];
    if let Some(paint) = shape.gradient.paint(bounds) {
        shape.fill = paint;
    }
    if let Some(paint) = shape.line_gradient.paint(bounds) {
        shape.stroke.paint = paint;
    }
}

/// The preset patterns: rows of eight dots, of which the set ones have the
/// foreground colour. They are the hatches of Windows, in which PowerPoint
/// prints them with three quarters of a point to a dot.
const PATTERNS: &[(&str, u64)] = &[
    ("pct5", 0x8000_0000_0800_0000),
    ("pct10", 0x8000_0800_8000_0800),
    ("pct20", 0x8800_2200_8800_2200),
    ("pct25", 0x8822_8822_8822_8822),
    ("pct30", 0xaa44_aa11_aa44_aa11),
    ("pct40", 0xaa55_aa51_aa55_aa15),
    ("pct50", 0xaa55_aa55_aa55_aa55),
    ("pct60", 0xee55_bb55_ee55_bb55),
    ("pct70", 0x77dd_77dd_77dd_77dd),
    ("pct75", 0x77ff_ddff_77ff_ddff),
    ("pct80", 0xefff_feff_efff_feff),
    ("pct90", 0xffff_fff7_ffff_ff7f),
    ("horz", 0xff00_0000_0000_0000),
    ("vert", 0x8080_8080_8080_8080),
    ("ltHorz", 0xff00_0000_ff00_0000),
    ("ltVert", 0x8888_8888_8888_8888),
    ("dkHorz", 0xffff_0000_ffff_0000),
    ("dkVert", 0xcccc_cccc_cccc_cccc),
    ("narHorz", 0xff00_ff00_ff00_ff00),
    ("narVert", 0xaaaa_aaaa_aaaa_aaaa),
    ("dashHorz", 0xf000_0000_0f00_0000),
    ("dashVert", 0x8080_8080_0808_0808),
    ("cross", 0xff80_8080_8080_8080),
    ("dnDiag", 0x8040_2010_0804_0201),
    ("upDiag", 0x0102_0408_1020_4080),
    ("ltDnDiag", 0x8844_2211_8844_2211),
    ("ltUpDiag", 0x1122_4488_1122_4488),
    ("dkDnDiag", 0xcc66_3399_cc66_3399),
    ("dkUpDiag", 0x3366_cc99_3366_cc99),
    ("wdDnDiag", 0xc1e0_7038_1c0e_0783),
    ("wdUpDiag", 0xc183_070e_1c38_70e0),
    ("dashDnDiag", 0x0000_8844_2211_0000),
    ("dashUpDiag", 0x0000_1122_4488_0000),
    ("diagCross", 0x8142_2418_1824_4281),
    ("smCheck", 0x9966_6699_9966_6699),
    ("lgCheck", 0xf0f0_f0f0_0f0f_0f0f),
    ("smGrid", 0xff88_8888_ff88_8888),
    ("lgGrid", 0xff80_8080_8080_8080),
    ("dotGrid", 0xaa00_8000_8000_8000),
    ("smConfetti", 0x8008_4002_1001_2004),
    ("lgConfetti", 0xb130_031b_d8c0_0c8d),
    ("horzBrick", 0xff80_8080_ff08_0808),
    ("diagBrick", 0x0102_0408_1824_4281),
    ("solidDmnd", 0x1038_7cfe_7c38_1000),
    ("openDmnd", 0x8244_2810_2844_8201),
    ("dotDmnd", 0x8000_2200_0800_2200),
    ("plaid", 0xaa55_aa55_f0f0_f0f0),
    ("sphere", 0x7789_8f8f_7798_f8f8),
    ("weave", 0x8854_2245_8814_2251),
    ("divot", 0x0010_0810_0080_0180),
    ("shingle", 0x0384_4830_0c02_0101),
    ("wave", 0x0018_a403_0018_a403),
    ("trellis", 0xff66_ff99_ff66_ff99),
    ("zigZag", 0x8142_2418_8142_2418),
];

/// The size of a dot of a preset pattern.
const PATTERN_DOT: f64 = 0.75;

/// The outline of the set dots of a pattern, row by row.
pub(super) fn pattern_dots(rows: u64, dot: f64) -> String {
    let mut d = String::new();
    for (y, row) in rows.to_be_bytes().into_iter().enumerate() {
        let mut x = 0u32;
        while x < 8 {
            let rest = row << x;
            let gap = rest.leading_zeros();
            if gap >= 8 - x {
                break;
            }
            let length = (rest << gap).leading_ones();
            x += gap;
            let [left, top] = [f64::from(x), y as f64].map(|at| at * dot);
            let (right, bottom) = (left + f64::from(length) * dot, top + dot);
            d.push_str(&format!("M {left} {top} H {right} V {bottom} H {left} Z "));
            x += length;
        }
    }
    d
}

fn finalize_shape_pattern(page: &mut Page, shape: &mut Shape, id_namespace: &str) {
    let Some(pattern) = shape.pattern_fill.take() else {
        return;
    };
    let pattern_id = format!(
        "pptx-pattern-{}-{}-{}",
        id_namespace,
        page.number,
        page.patterns.len() + 1
    );
    let foreground = Paint::Solid {
        color: pattern.foreground.color,
        opacity: pattern.foreground.opacity.clamp(0.0, 1.0),
    };
    let background = Paint::Solid {
        color: pattern.background.color,
        opacity: pattern.background.opacity.clamp(0.0, 1.0),
    };
    let known = PATTERNS.iter().find(|(name, _)| *name == pattern.preset);
    let Some((_, rows)) = known else {
        page.warn(format!(
            "PPTX pattern preset {} is approximated by its background color",
            pattern.preset
        ));
        shape.fill = background;
        return;
    };
    let size = 8.0 * PATTERN_DOT;
    let mut nodes = vec![
        pattern_fill_node(
            &pattern_id,
            1,
            format!("M 0 0 H {size} V {size} H 0 Z"),
            background,
        ),
        pattern_fill_node(&pattern_id, 2, pattern_dots(*rows, PATTERN_DOT), foreground),
    ];
    let (width, height) = (size, size);
    for node in &mut nodes {
        match node {
            Node::Path { meta, .. }
            | Node::Text { meta, .. }
            | Node::Image { meta, .. }
            | Node::Group { meta, .. } => {
                meta.source_id.clone_from(&shape.name);
            }
        }
    }
    page.patterns.push(TilingPatternDefinition {
        id: pattern_id.clone(),
        x: shape.x,
        y: shape.y,
        width,
        height,
        transform: IDENTITY,
        nodes,
    });
    shape.fill = Paint::PatternRef {
        id: pattern_id,
        opacity: 1.0,
    };
}

/// A gradient whose colours run from its middle to the four sides, as
/// rectangles in one another: one gradient from the top to the bottom, and
/// over it, left and right of the middle, one from side to side.
fn square_gradient(page: &mut Page, shape: &mut Shape, id_namespace: &str) {
    let Paint::RadialGradient(gradient) = &shape.fill else {
        return;
    };
    let (width, height) = (shape.width, shape.height);
    // The outline of a rectangle is one too.
    let square = match shape.gradient.kind.as_str() {
        "rect" => true,
        "shape" => !shape.custom_geometry && matches!(shape.preset.as_str(), "" | "rect"),
        _ => false,
    };
    if !square || width <= 0.0 || height <= 0.0 {
        return;
    }
    let id = format!("{id_namespace}-gradient-{}", page.patterns.len() + 1);
    let (x, y) = (gradient.cx - shape.x, gradient.cy - shape.y);
    // Out from the middle both ways.
    let both_ways = |middle: f64| {
        let at = |share: f64, stop: &GradientStop| GradientStop {
            offset: share.clamp(0.0, 1.0),
            ..stop.clone()
        };
        let middle = middle.clamp(0.0, 1.0);
        let back = gradient
            .stops
            .iter()
            .rev()
            .map(|stop| at(middle * (1.0 - stop.offset), stop));
        let on = gradient
            .stops
            .iter()
            .map(|stop| at(middle + (1.0 - middle) * stop.offset, stop));
        back.chain(on).collect::<Vec<_>>()
    };
    let linear = |x2: f64, y2: f64, stops: Vec<GradientStop>| {
        Paint::LinearGradient(Box::new(LinearGradient {
            x1: 0.0,
            y1: 0.0,
            x2,
            y2,
            stops,
        }))
    };
    let nodes = vec![
        pattern_fill_node(
            &id,
            1,
            format!("M 0 0 H {width} V {height} H 0 Z"),
            linear(0.0, height, both_ways(y / height)),
        ),
        pattern_fill_node(
            &id,
            2,
            format!("M 0 0 L {x} {y} L {width} 0 V {height} L {x} {y} L 0 {height} Z"),
            linear(width, 0.0, both_ways(x / width)),
        ),
    ];
    page.patterns.push(TilingPatternDefinition {
        id: id.clone(),
        x: shape.x,
        y: shape.y,
        width,
        height,
        transform: IDENTITY,
        nodes,
    });
    shape.fill = Paint::PatternRef { id, opacity: 1.0 };
}

fn pattern_fill_node(id: &str, index: usize, d: String, fill: Paint) -> Node {
    Node::Path {
        id: format!("{id}-cell-{index}"),
        d,
        fill_rule: "nonzero".into(),
        fill,
        stroke: Stroke::default(),
        transform: IDENTITY,
        clip_id: None,
        meta: SourceMeta {
            kind: "drawingml-pattern-cell".into(),
            ..SourceMeta::default()
        },
    }
}

fn placeholder_key(start: &quick_xml::events::BytesStart<'_>) -> String {
    if let Some(index) = attribute(start, b"idx")
        && !index.is_empty()
    {
        return format!("idx:{index}");
    }
    format!(
        "type:{}",
        attribute(start, b"type").unwrap_or_else(|| "body".into())
    )
}

/// The one of the five placeholders a master can have that a placeholder of
/// a layout takes after, whatever the numbers of the two are.
fn master_placeholder_key(placeholder_type: &str) -> String {
    let own = match placeholder_type {
        "title" | "ctrTitle" => "title",
        "dt" | "ftr" | "sldNum" => placeholder_type,
        _ => "body",
    };
    format!("master:{own}")
}

fn inherit_shape_geometry(
    shape: &mut Shape,
    inherited_placeholders: &HashMap<String, ShapeGeometry>,
) {
    if shape.placeholder_key.is_empty() {
        return;
    }
    let geometry = inherited_placeholders
        .get(&shape.placeholder_key)
        .or_else(|| {
            matches!(
                shape.placeholder_type.as_str(),
                "title" | "ctrTitle" | "subTitle" | "ftr" | "sldNum" | "dt"
            )
            .then(|| inherited_placeholders.get(&format!("type:{}", shape.placeholder_type)))
            .flatten()
        });
    if let Some(geometry) = geometry {
        inherit_from(shape, geometry);
    }
}

fn inherit_from(shape: &mut Shape, geometry: &ShapeGeometry) {
    if !shape.has_explicit_transform {
        shape.x = geometry.x;
        shape.y = geometry.y;
        shape.width = geometry.width;
        shape.height = geometry.height;
        shape.rotation = geometry.rotation;
    } else {
        if shape.width <= 0.0 {
            shape.width = geometry.width;
        }
        if shape.height <= 0.0 {
            shape.height = geometry.height;
        }
    }
    if shape.preset.is_empty() {
        shape.preset.clone_from(&geometry.preset);
    }
    if shape.vertical_anchor.is_empty() {
        shape.vertical_anchor.clone_from(&geometry.vertical_anchor);
    }
    if shape.text_vertical.is_empty() {
        shape.text_vertical.clone_from(&geometry.text_vertical);
    }
    let [left, right, top, bottom] = geometry.text_margins;
    shape.text_margin_left = shape.text_margin_left.or(left);
    shape.text_margin_right = shape.text_margin_right.or(right);
    shape.text_margin_top = shape.text_margin_top.or(top);
    shape.text_margin_bottom = shape.text_margin_bottom.or(bottom);
    shape.centered_block = shape.centered_block.or(geometry.centered_block);
    shape.no_wrap = shape.no_wrap.or(geometry.no_wrap);
    shape.text_columns = shape.text_columns.or(geometry.text_columns);
    inherit_list_style(&mut shape.list_style, &geometry.list_style);
    let Some(look) = &geometry.look else {
        return;
    };
    if look.has_direct_fill && !shape.has_direct_fill {
        shape.has_direct_fill = true;
        shape.fill = look.fill.clone();
        shape.gradient.clone_from(&look.gradient);
        shape.pattern_fill.clone_from(&look.pattern_fill);
        if shape.kind == ShapeKind::Shape && look.picture_part.is_some() {
            shape
                .picture_relationship_id
                .clone_from(&look.picture_relationship_id);
            shape.picture_part.clone_from(&look.picture_part);
            shape.image_stretched = look.image_stretched;
            shape.image_tile.clone_from(&look.image_tile);
            shape.image_crop = look.image_crop;
            shape.image_place = look.image_place;
            shape.image_transparency = look.image_transparency;
            shape.image_effects.clone_from(&look.image_effects);
        }
    }
    if look.has_direct_shape_effects && !shape.has_direct_shape_effects {
        shape.has_direct_shape_effects = true;
        shape.outer_shadow.clone_from(&look.outer_shadow);
        shape.glow.clone_from(&look.glow);
        shape.soft_edge = look.soft_edge;
        shape.reflection.clone_from(&look.reflection);
    }
    if shape.camera.is_none() && !shape.raised {
        shape.camera = look.camera;
        shape.lit |= look.lit;
        shape.raised = look.raised;
    }
    if look.has_direct_line_paint && !shape.has_direct_line_paint {
        shape.has_direct_line_paint = true;
        shape.stroke.paint = look.stroke.paint.clone();
        shape.line_gradient.clone_from(&look.line_gradient);
    }
    if look.has_direct_line_width && !shape.has_direct_line_width {
        shape.has_direct_line_width = true;
        shape.stroke.width = look.stroke.width;
    }
    if look.has_direct_dash && !shape.has_direct_dash {
        shape.has_direct_dash = true;
        shape.stroke.dash_array.clone_from(&look.stroke.dash_array);
    }
    shape.line_join = shape.line_join.or(look.line_join);
    shape.line_cap = shape.line_cap.or(look.line_cap);
}

/// `lIns`, `rIns`, `tIns` and `bIns` of an `<a:bodyPr>`, in points.
fn text_margins(start: &quick_xml::events::BytesStart<'_>) -> [Option<f64>; 4] {
    [&b"lIns"[..], b"rIns", b"tIns", b"bIns"].map(|name| {
        attribute(start, name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(|value| value / EMU_PER_POINT)
    })
}

/// `wrap`, `anchorCtr`, `numCol` and `spcCol` of an `<a:bodyPr>`.
fn read_text_flow(shape: &mut Shape, start: &quick_xml::events::BytesStart<'_>) {
    shape.no_wrap = attribute(start, b"wrap").map(|wrap| wrap == "none");
    shape.text_clipped = attribute(start, b"vertOverflow").as_deref() == Some("clip");
    let centered = attribute(start, b"anchorCtr");
    shape.centered_block = centered.map(|value| is_true(Some(value)));
    shape.text_columns = attribute(start, b"numCol").map(|columns| {
        let columns = parse_i64(Some(columns), 1).clamp(1, 16) as usize;
        let gap = parse_i64(attribute(start, b"spcCol"), 0).max(0);
        (columns, gap as f64 / EMU_PER_POINT)
    });
}

/// `<a:buSzPct>` as a share of the text's size, or `<a:buSzPts>`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BulletSize {
    OfText(f64),
    Points(f64),
}

impl BulletSize {
    fn read(start: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<Self> {
        let value = attribute(start, b"val")?;
        let value = match value.strip_suffix('%') {
            Some(percent) => percent.parse::<f64>().ok()? * 1_000.0,
            None => value.parse::<f64>().ok()?,
        };
        if !value.is_finite() || value <= 0.0 {
            return None;
        }
        Some(if name == "buSzPct" {
            Self::OfText((value / 100_000.0).clamp(0.25, 4.0))
        } else {
            Self::Points((value / 100.0).min(4_000.0))
        })
    }

    fn points(self, text_size: f64) -> f64 {
        match self {
            Self::OfText(share) => text_size * share,
            Self::Points(points) => points,
        }
    }
}

/// `spc` of `<a:rPr>` or `<a:defRPr>`: points added after each character.
/// It is in hundredths of a point, or has its unit with it.
fn letter_spacing(start: &quick_xml::events::BytesStart<'_>) -> Option<f64> {
    let value = attribute(start, b"spc")?;
    let points = match value.parse::<f64>() {
        Ok(hundredths) => hundredths / 100.0,
        Err(_) => value.strip_suffix("pt")?.trim().parse::<f64>().ok()?,
    };
    // The range of ST_TextPoint.
    points.is_finite().then(|| points.clamp(-4_000.0, 4_000.0))
}

/// `kern` of `<a:rPr>` or `<a:defRPr>`: the size in points from which on pairs
/// of letters are kerned. Text that says nothing of it always is.
fn kerned_from(start: &quick_xml::events::BytesStart<'_>) -> Option<f64> {
    let hundredths = attribute(start, b"kern")?.parse::<f64>().ok()?;
    hundredths.is_finite().then_some(hundredths / 100.0)
}

/// `<a:buAutoNum type startAt>`.
fn auto_number(start: &quick_xml::events::BytesStart<'_>) -> Bullet {
    Bullet::Number {
        scheme: attribute(start, b"type").unwrap_or_else(|| "arabicPeriod".into()),
        start: parse_i64(attribute(start, b"startAt"), 1).clamp(0, 32_767) as usize,
    }
}

/// Reads one event inside a placeholder's `<a:lstStyle>` on a layout or
/// master into the level it belongs to.
fn apply_list_style_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    list_style: &mut Vec<LevelOverride>,
    theme: &Theme,
) {
    let level = text_level(name).or_else(|| stack.iter().rev().find_map(|item| text_level(item)));
    let Some(level) = level.filter(|level| *level < 9) else {
        return;
    };
    if list_style.len() <= level {
        list_style.resize(level + 1, LevelOverride::default());
    }
    let style = &mut list_style[level];
    if text_level(name).is_some() {
        if let Some(alignment) = attribute(start, b"algn") {
            style.alignment = Some(match alignment.as_str() {
                "ctr" => TextAnchor::Middle,
                "r" => TextAnchor::End,
                _ => TextAnchor::Start,
            });
            style.spread = Spread::read(start);
        }
        style.tabs.read_every(start);
        if let Some(margin_left) = attribute(start, b"marL") {
            style.margin_left = Some(parse_i64(Some(margin_left), 0) as f64 / EMU_PER_POINT);
        }
        if let Some(indent) = attribute(start, b"indent") {
            style.indent = Some(parse_i64(Some(indent), 0) as f64 / EMU_PER_POINT);
        }
        return;
    }
    // The outline or shadow of the letters, not their colour.
    if stack
        .iter()
        .any(|item| matches!(item.as_str(), "ln" | "effectLst"))
    {
        return;
    }
    match name {
        "tab" => style.tabs.push(start),
        "latin" => style.latin = run_typeface(name, start, theme).or(style.latin.take()),
        "ea" => style.east_asian = run_typeface(name, start, theme).or(style.east_asian.take()),
        "buFont" => style.bullet_font = attribute(start, b"typeface"),
        "buSzPct" | "buSzPts" => style.bullet_size = BulletSize::read(start, name),
        "spcPct" | "spcPts" => style.spacing.apply(start, name, stack),
        "buNone" => style.bullet = Some(Bullet::None),
        "buChar" => style.bullet = attribute(start, b"char").map(Bullet::Character),
        "buAutoNum" => style.bullet = Some(auto_number(start)),
        "defRPr" => {
            if let Some(size) = attribute(start, b"sz") {
                style.font_size = Some(size.parse::<f64>().unwrap_or(0.0) / 100.0);
            }
            if let Some(bold) = attribute(start, b"b") {
                style.bold = Some(bold == "1" || bold == "true");
            }
            if let Some(italic) = attribute(start, b"i") {
                style.italic = Some(italic == "1" || italic == "true");
            }
            style.capitals = attribute(start, b"cap").or(style.capitals.take());
            style.letter_spacing = letter_spacing(start).or(style.letter_spacing);
            style.kerned_from = kerned_from(start).or(style.kerned_from);
        }
        _ => {
            let paint = if stack.iter().any(|item| item == "buClr") {
                &mut style.bullet_color
            } else {
                &mut style.fill
            };
            apply_paint_event(paint, start, name, theme);
        }
    }
}

/// Reads a colour, or a transform of the colour read before it, into `paint`.
fn apply_paint_event(
    paint: &mut Option<Paint>,
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    theme: &Theme,
) {
    if let Some(color) = drawingml_color(start, name, theme) {
        *paint = Some(Paint::solid(color));
    } else if let Some(Paint::Solid { color, opacity }) = paint {
        transform_color(color, opacity, start, name);
    }
}

fn is_true(value: Option<String>) -> bool {
    value.is_some_and(|value| value == "1" || value == "true")
}

/// The dashes of a `prstDash` on a line `width` points wide
/// (ECMA-376 20.1.10.49).
pub(in crate::ooxml) fn preset_dash(name: Option<&str>, width: f64) -> Vec<f64> {
    let pattern: &[f64] = match name {
        Some("dash") => &[4.0, 3.0],
        Some("dot") => &[1.0, 3.0],
        Some("dashDot") => &[4.0, 3.0, 1.0, 3.0],
        Some("lgDash") => &[8.0, 3.0],
        Some("lgDashDot") => &[8.0, 3.0, 1.0, 3.0],
        Some("lgDashDotDot") => &[8.0, 3.0, 1.0, 3.0, 1.0, 3.0],
        Some("sysDash") => &[3.0, 1.0],
        Some("sysDot") => &[1.0, 1.0],
        Some("sysDashDot") => &[3.0, 1.0, 1.0, 1.0],
        Some("sysDashDotDot") => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => &[],
    };
    pattern.iter().map(|part| part * width.max(0.25)).collect()
}

/// `cap` of an `<a:ln>`.
pub(in crate::ooxml) fn line_cap(name: &str) -> LineCap {
    match name {
        "rnd" => LineCap::Round,
        "sq" => LineCap::Square,
        _ => LineCap::Butt,
    }
}

/// What the ends of its dashes add to a line comes off the dashes, so that
/// round dots stay apart.
pub(in crate::ooxml) fn shorten_dashes(stroke: &mut Stroke) {
    if stroke.line_cap == LineCap::Butt {
        return;
    }
    for pair in stroke.dash_array.chunks_exact_mut(2) {
        let cut = stroke.width.min(pair[0] - 0.01).max(0.0);
        pair[0] -= cut;
        pair[1] += cut;
    }
}

/// The placeholders of a master, or those of a layout with what they take
/// after its `master`.
fn parse_placeholder_geometries(
    xml: &[u8],
    master: Option<&HashMap<String, ShapeGeometry>>,
    theme: &Theme,
    relationships: &Relationships,
    part: &str,
    max_events: usize,
) -> Result<HashMap<String, ShapeGeometry>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut current = None::<Shape>;
    let mut result = master.cloned().unwrap_or_default();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "PPTX placeholder geometry event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "sp" {
                    current = Some(Shape::default());
                } else {
                    apply_placeholder_geometry_event(
                        &start,
                        &name,
                        &stack,
                        current.as_mut(),
                        theme,
                    );
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_placeholder_geometry_event(&start, &name, &stack, current.as_mut(), theme);
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"sp"
                    && let Some(mut shape) = current.take()
                    && !shape.placeholder_key.is_empty()
                {
                    shape.picture_part = relationships.target(&shape.picture_relationship_id, part);
                    let master_key = master_placeholder_key(&shape.placeholder_type);
                    if let Some(geometry) = master.and_then(|master| master.get(&master_key)) {
                        inherit_from(&mut shape, geometry);
                    }
                    let (placeholder_key, placeholder_type) = (
                        shape.placeholder_key.clone(),
                        shape.placeholder_type.clone(),
                    );
                    let geometry = ShapeGeometry {
                        x: shape.x,
                        y: shape.y,
                        width: shape.width,
                        height: shape.height,
                        rotation: shape.rotation,
                        preset: shape.preset.clone(),
                        vertical_anchor: shape.vertical_anchor.clone(),
                        text_vertical: shape.text_vertical.clone(),
                        text_margins: [
                            shape.text_margin_left,
                            shape.text_margin_right,
                            shape.text_margin_top,
                            shape.text_margin_bottom,
                        ],
                        centered_block: shape.centered_block,
                        no_wrap: shape.no_wrap,
                        text_columns: shape.text_columns,
                        list_style: std::mem::take(&mut shape.list_style),
                        look: (shape.has_direct_fill
                            || shape.has_direct_line_paint
                            || shape.has_direct_line_width
                            || shape.has_direct_shape_effects
                            || shape.camera.is_some())
                        .then(|| Arc::new(shape.clone())),
                    };
                    if matches!(
                        placeholder_type.as_str(),
                        "title" | "ctrTitle" | "subTitle" | "ftr" | "sldNum" | "dt"
                    ) && geometry.width > 0.0
                        && geometry.height > 0.0
                    {
                        result
                            .entry(format!("type:{placeholder_type}"))
                            .or_insert_with(|| geometry.clone());
                    }
                    let key = if master.is_none() {
                        master_key
                    } else {
                        placeholder_key
                    };
                    result.insert(key, geometry);
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(result)
}

fn apply_placeholder_geometry_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    shape: Option<&mut Shape>,
    theme: &Theme,
) {
    let Some(shape) = shape else {
        return;
    };
    match name {
        "ph" => {
            shape.placeholder_key = placeholder_key(start);
            shape.placeholder_type = attribute(start, b"type").unwrap_or_else(|| "body".into());
        }
        "off" if stack.iter().any(|item| item == "xfrm") => {
            shape.has_explicit_transform = true;
            shape.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            shape.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext" if stack.iter().any(|item| item == "xfrm") => {
            shape.has_explicit_transform = true;
            shape.width = parse_i64(attribute(start, b"cx"), 0) as f64 / EMU_PER_POINT;
            shape.height = parse_i64(attribute(start, b"cy"), 0) as f64 / EMU_PER_POINT;
        }
        "xfrm" => {
            shape.rotation = parse_i64(attribute(start, b"rot"), 0) as f64 / 60_000.0;
        }
        "prstGeom" => {
            shape.preset = attribute(start, b"prst").unwrap_or_else(|| "rect".into());
        }
        _ if stack.iter().any(|item| item == "spPr") => {
            apply_start(
                start,
                name,
                stack,
                Some(shape),
                None,
                None,
                theme,
                &mut None,
            );
        }
        "bodyPr" => {
            shape.vertical_anchor = attribute(start, b"anchor").unwrap_or_default();
            if let Some(vertical) = attribute(start, b"vert") {
                shape.text_vertical = vertical;
            }
            let [left, right, top, bottom] = text_margins(start);
            shape.text_margin_left = left;
            shape.text_margin_right = right;
            shape.text_margin_top = top;
            shape.text_margin_bottom = bottom;
            read_text_flow(shape, start);
        }
        _ if stack.iter().any(|item| item == "lstStyle") => {
            apply_list_style_event(start, name, stack, &mut shape.list_style, theme);
        }
        _ => {}
    }
}

#[derive(Clone, Copy, Debug)]
struct ImageGeometry {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    cropped: bool,
    opacity: f64,
}

/// Gives a picture and the line around it one shadow and one glow: they are
/// those of both, not of the picture under the line.
fn share_effects(page: &mut Page, first: usize, id: &str) {
    let mut effects = SourceMeta::default();
    for node in &mut page.nodes[first..] {
        let (Node::Image { meta, .. } | Node::Group { meta, .. }) = node else {
            continue;
        };
        if meta.outer_shadow.is_some() || meta.glow.is_some() {
            effects.outer_shadow = meta.outer_shadow.take();
            effects.glow = meta.glow.take();
        }
    }
    if effects != SourceMeta::default() {
        let nodes = page.nodes.split_off(first);
        page.nodes.push(Node::Group {
            id: format!("{id}-framed"),
            nodes,
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: effects,
        });
    }
}

fn resolve_image_geometry(shape: &Shape) -> std::result::Result<ImageGeometry, String> {
    let mut whole = ImageGeometry {
        x: shape.x,
        y: shape.y,
        width: shape.width,
        height: shape.height,
        cropped: false,
        opacity: 1.0 - shape.image_transparency,
    };
    if let Some(place) = shape.image_place {
        let sides = [place.left, place.top, place.right, place.bottom];
        let (across, down) = (
            1.0 - place.left - place.right,
            1.0 - place.top - place.bottom,
        );
        if sides
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 10.0)
            && sides.iter().any(|value| value.abs() > 1e-12)
            && across > 1e-4
            && down > 1e-4
        {
            whole.x += shape.width * place.left;
            whole.y += shape.height * place.top;
            whole.width *= across;
            whole.height *= down;
            whole.cropped = sides.iter().any(|value| *value < 0.0);
        }
    }
    let Some(crop) = shape.image_crop else {
        return Ok(whole);
    };
    if [crop.left, crop.top, crop.right, crop.bottom]
        .iter()
        .all(|value| value.abs() <= 1e-12)
    {
        return Ok(whole);
    }
    if [crop.left, crop.top, crop.right, crop.bottom]
        .iter()
        .any(|value| !value.is_finite() || value.abs() > 10.0)
    {
        return Err("srcRect crop value exceeds the bounded ±1000% range".into());
    }
    let visible_width = 1.0 - crop.left - crop.right;
    let visible_height = 1.0 - crop.top - crop.bottom;
    if visible_width <= 1e-4 || visible_height <= 1e-4 {
        return Err("srcRect leaves less than 0.01% visible image area".into());
    }
    let geometry = ImageGeometry {
        x: whole.x - whole.width * crop.left / visible_width,
        y: whole.y - whole.height * crop.top / visible_height,
        width: whole.width / visible_width,
        height: whole.height / visible_height,
        cropped: true,
        opacity: 1.0 - shape.image_transparency,
    };
    if [geometry.x, geometry.y, geometry.width, geometry.height]
        .iter()
        .any(|value| !value.is_finite() || value.abs() > 1e9)
    {
        return Err("srcRect produces unbounded image geometry".into());
    }
    Ok(geometry)
}

fn push_pptx_image_node(
    page: &mut Page,
    id: &str,
    href: String,
    geometry: ImageGeometry,
    transform: Matrix,
    clip_id: Option<String>,
    meta: &SourceMeta,
) {
    let has_effect = meta.outer_shadow.is_some()
        || meta.glow.is_some()
        || meta.soft_edge.is_some()
        || !meta.image_effects.is_empty();
    if clip_id.is_some() && has_effect {
        let mut source_meta = meta.clone();
        source_meta.outer_shadow = None;
        source_meta.glow = None;
        source_meta.soft_edge = None;
        source_meta.image_effects.clear();
        page.nodes.push(Node::Group {
            id: id.into(),
            nodes: vec![Node::Image {
                id: format!("{id}-source"),
                href,
                x: geometry.x,
                y: geometry.y,
                width: geometry.width,
                height: geometry.height,
                transform,
                opacity: geometry.opacity,
                clip_id,
                meta: source_meta,
            }],
            transform: IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: meta.clone(),
        });
    } else {
        page.nodes.push(Node::Image {
            id: id.into(),
            href,
            x: geometry.x,
            y: geometry.y,
            width: geometry.width,
            height: geometry.height,
            transform,
            opacity: geometry.opacity,
            clip_id,
            meta: meta.clone(),
        });
    }
}

fn shape_has_visible_text(shape: &Shape) -> bool {
    shape
        .paragraphs
        .iter()
        .any(|paragraph| paragraph.runs.iter().any(|run| !run.text.trim().is_empty()))
}

fn apply_default_placeholder_geometry(
    shape: &mut Shape,
    page_width: f64,
    page_height: f64,
) -> bool {
    let (x, y, width, height): (f64, f64, f64, f64) = match shape.placeholder_type.as_str() {
        "sldNum" => (page_width - 78.0, page_height - 24.0, 60.0, 16.0),
        "ftr" => (18.0, page_height - 24.0, page_width * 0.65, 16.0),
        "dt" => (18.0, page_height - 24.0, 120.0, 16.0),
        _ => return false,
    };
    shape.x = x;
    shape.y = y;
    shape.width = width.max(1.0);
    shape.height = height.max(1.0);
    shape.has_explicit_transform = true;
    true
}

#[allow(clippy::too_many_arguments)]
fn append_shape(
    page: &mut Page,
    shape: Shape,
    relationships: &Relationships,
    slide_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    theme: &Theme,
    text_styles: &PresentationTextStyles,
    id_namespace: &str,
) -> Result<()> {
    let reflection = shape.reflection.clone().map(|reflection| {
        let turned = compose(
            shape.group_transform.unwrap_or(IDENTITY),
            rotation_matrix(
                shape.rotation,
                shape.x + shape.width / 2.0,
                shape.y + shape.height / 2.0,
            ),
        );
        // The line is reflected too.
        let line = if matches!(shape.stroke.paint, Paint::None) {
            0.0
        } else if shape.kind == ShapeKind::Picture && !shape.has_depth() {
            shape.stroke.width
        } else {
            shape.stroke.width / 2.0
        };
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| {
            crate::ir::transform_point(
                turned,
                shape.x - line + (shape.width + 2.0 * line) * x,
                shape.y - line + (shape.height + 2.0 * line) * y,
            )
        });
        (reflection, corners, shape.id.clone())
    });
    let (nodes, clips) = (page.nodes.len(), page.clips.len());
    append_shape_itself(
        page,
        shape,
        relationships,
        slide_part,
        package,
        theme,
        text_styles,
        id_namespace,
    )?;
    if let Some((reflection, corners, id)) = reflection {
        reflection.draw(page, (nodes, clips), corners, &id);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_shape_itself(
    page: &mut Page,
    mut shape: Shape,
    relationships: &Relationships,
    slide_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    theme: &Theme,
    text_styles: &PresentationTextStyles,
    id_namespace: &str,
) -> Result<()> {
    apply_shape_style(&mut shape, theme);
    if shape.background_fill {
        shape.fill = Paint::solid(BACKGROUND_FILL);
    }
    // Where neither the slide nor its layout says what shape a placeholder
    // has, there is its text and nothing else.
    if shape.kind == ShapeKind::Shape
        && !shape.placeholder_key.is_empty()
        && shape.preset.is_empty()
        && !shape.custom_geometry
    {
        shape.fill = Paint::None;
        shape.gradient.stops.clear();
        shape.pattern_fill = None;
        shape.picture_relationship_id.clear();
        shape.stroke.paint = Paint::None;
    }
    // A shape drawn as a line, with only one side of zero length, still shows
    // its outline and its text.
    let flat = shape.kind == ShapeKind::Shape
        && shape.width.max(shape.height) > 0.0
        && (shape.stroke.paint != Paint::None || shape_has_visible_text(&shape));
    if (shape.width <= 0.0 || shape.height <= 0.0) && shape.kind != ShapeKind::Connector && !flat {
        let visible_text = shape_has_visible_text(&shape);
        let recovered = id_namespace == "slide"
            && visible_text
            && apply_default_placeholder_geometry(&mut shape, page.width, page.height);
        if !recovered {
            if id_namespace == "slide" && visible_text {
                page.warn(if shape.has_explicit_transform {
                    format!(
                        "shape {} has a zero-sized transform and no placeholder geometry to fall back on",
                        shape.name
                    )
                } else {
                    format!(
                        "shape {} has no explicit transform; placeholder inheritance is pending",
                        shape.name
                    )
                });
            }
            return Ok(());
        }
    }
    take_group_scale(&mut shape);
    finalize_shape_gradient(&mut shape);
    finalize_shape_pattern(page, &mut shape, id_namespace);
    square_gradient(page, &mut shape, id_namespace);
    shape.stroke.line_join = shape.line_join.unwrap_or(LineJoin::Round);
    shape.stroke.line_cap = shape.line_cap.unwrap_or_default();
    shorten_dashes(&mut shape.stroke);
    let (center_x, center_y) = (shape.x + shape.width / 2.0, shape.y + shape.height / 2.0);
    // Text turns with the shape, but is never mirrored: PowerPoint writes it
    // upside down in a shape flipped top to bottom, and as usual in one
    // flipped left to right.
    let seen_by = |camera: Option<Camera>| {
        compose(
            shape.group_transform.unwrap_or(IDENTITY),
            compose(
                camera.map_or(IDENTITY, |camera| camera.matrix(center_x, center_y)),
                rotation_matrix(shape.rotation, center_x, center_y),
            ),
        )
    };
    if shape
        .camera
        .or(shape.text_camera)
        .is_some_and(|camera| camera.narrows())
    {
        page.warn(format!(
            "PPTX shape {} is turned in depth with perspective; it is drawn turned, but without the perspective",
            shape.id
        ));
    }
    let unflipped = seen_by(shape.camera);
    let text_unflipped = seen_by(shape.camera.or(shape.text_camera));
    let transform = compose(
        unflipped,
        flip_matrix(
            shape.flip_horizontal,
            shape.flip_vertical,
            center_x,
            center_y,
        ),
    );
    let mut meta = SourceMeta {
        kind: match shape.kind {
            ShapeKind::Picture => "image",
            ShapeKind::Connector | ShapeKind::Shape => "vector",
        }
        .into(),
        source_id: if shape.name.is_empty() {
            shape.id.clone()
        } else {
            shape.name.clone()
        },
        semantic_role: if shape.placeholder_key.is_empty() {
            String::new()
        } else {
            "placeholder".into()
        },
        alt_text: shape.alt_text.clone(),
        ..SourceMeta::default()
    };
    if let Some(mut shadow) = shape
        .outer_shadow
        .as_ref()
        .map(|shadow| shadow.effect.clone())
    {
        if shape
            .outer_shadow
            .as_ref()
            .is_some_and(|shadow| shadow.rotate_with_shape)
        {
            shadow.direction_degrees += shape.rotation;
        }
        meta.outer_shadow = Some(shadow);
    }
    meta.glow.clone_from(&shape.glow);
    meta.soft_edge = shape.soft_edge;
    meta.image_effects.clone_from(&shape.image_effects);
    if shape.kind == ShapeKind::Picture {
        if shape.embedded_object_preview {
            meta.kind = "embedded-object-preview".into();
            meta.semantic_role = "embedded-object".into();
        } else if !shape.media_kind.is_empty() {
            meta.kind = format!("{}-poster", shape.media_kind);
            meta.semantic_role.clone_from(&shape.media_kind);
        }
        let image_geometry = match resolve_image_geometry(&shape) {
            Ok(geometry) => geometry,
            Err(reason) => {
                page.warn(format!("picture {} crop was ignored: {reason}", shape.name));
                ImageGeometry {
                    x: shape.x,
                    y: shape.y,
                    width: shape.width,
                    height: shape.height,
                    cropped: false,
                    opacity: 1.0 - shape.image_transparency,
                }
            }
        };
        let outline = if shape.custom_geometry {
            custom_geometry_path(&shape)
        } else if matches!(shape.preset.as_str(), "" | "rect") {
            None
        } else {
            let (path, supported) = preset_path(&shape);
            supported.then_some(path)
        };
        // A picture has a border like any other shape, over the image.
        let outline_path = outline
            .clone()
            .unwrap_or_else(|| rectangle_path(shape.x, shape.y, shape.width, shape.height));
        let border = |id: &str, fill: Paint, stroke: Stroke| Node::Path {
            id: format!("{}-{id}", shape.id),
            d: outline_path.clone(),
            fill_rule: "nonzero".into(),
            fill,
            stroke,
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: "vector".into(),
                source_id: meta.source_id.clone(),
                ..SourceMeta::default()
            },
        };
        let first = page.nodes.len();
        if !matches!(shape.fill, Paint::None) {
            page.nodes
                .push(border("backdrop", shape.fill.clone(), Stroke::default()));
        }
        let border = (!matches!(shape.stroke.paint, Paint::None))
            .then(|| border("border", Paint::None, shape.stroke.clone()))
            .map(|mut node| {
                // It lies all outside the picture, unless that is raised.
                if let Node::Path { d, .. } = &mut node
                    && !shape.has_depth()
                    && let Some(around) = compound_line::around(d, shape.stroke.width / 2.0)
                {
                    *d = around;
                }
                node
            });
        let crop_clip_id = (image_geometry.cropped || outline.is_some()).then(|| {
            let clip_id = format!(
                "pptx-picture-crop-{}-{}",
                id_namespace,
                page.clips.len() + 1
            );
            page.clips.push(ClipPath {
                id: clip_id.clone(),
                d: outline_path.clone(),
                transform,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            clip_id
        });
        let mut poster_rendered = false;
        if let Some(part) = (!shape.picture_relationship_id.is_empty())
            .then(|| relationships.target(&shape.picture_relationship_id, slide_part))
            .flatten()
        {
            if let Some(bytes) = package.read_optional(&part)? {
                if let Some(label) = unsupported_metafile_label(&part) {
                    if bytes.len() <= MAX_METAFILE_BYTES {
                        match crate::metafile::metafile_to_svg(&bytes) {
                            Ok(svg) => {
                                let mut metafile_meta = meta.clone();
                                metafile_meta.kind = "converted-metafile-image".into();
                                push_pptx_image_node(
                                    page,
                                    &shape.id,
                                    format!(
                                        "data:image/svg+xml;base64,{}",
                                        base64::engine::general_purpose::STANDARD.encode(svg)
                                    ),
                                    image_geometry,
                                    transform,
                                    crop_clip_id,
                                    &metafile_meta,
                                );
                            }
                            Err(error) => {
                                page.warn(format!(
                                    "picture {part} uses {label} but conversion failed ({error}); a static placeholder was rendered"
                                ));
                                append_unsupported_image_placeholder(
                                    page, &shape, transform, &meta, label,
                                );
                            }
                        }
                    } else {
                        page.warn(format!(
                            "picture {part} uses {label} and exceeds the {MAX_METAFILE_BYTES}-byte conversion limit; a static placeholder was rendered"
                        ));
                        append_unsupported_image_placeholder(page, &shape, transform, &meta, label);
                    }
                } else {
                    push_pptx_image_node(
                        page,
                        &shape.id,
                        browser_image(&part, bytes),
                        image_geometry,
                        transform,
                        crop_clip_id,
                        &meta,
                    );
                }
                poster_rendered = true;
            } else {
                page.warn(format!("picture part {part} is missing"));
            }
        } else if let Some(target) = relationships.external_target(&shape.picture_relationship_id) {
            page.warn(format!("external picture {target} was not fetched"));
        } else if shape.media_relationship_id.is_empty() {
            page.warn(format!(
                "picture relationship {} is missing",
                shape.picture_relationship_id
            ));
        }
        if !shape.media_relationship_id.is_empty() {
            let media_kind = if shape.media_kind.is_empty() {
                "media"
            } else {
                &shape.media_kind
            };
            if let Some(part) = relationships.target(&shape.media_relationship_id, slide_part) {
                page.warn(format!(
                    "embedded {media_kind} {part} was rendered as a static poster; playback is unavailable in SVG"
                ));
            } else if let Some(target) = relationships.external_target(&shape.media_relationship_id)
            {
                page.warn(format!(
                    "external {media_kind} {target} was rendered as a static poster; playback is unavailable in SVG"
                ));
            } else {
                page.warn(format!(
                    "{media_kind} relationship {} is missing; a static placeholder was rendered",
                    shape.media_relationship_id
                ));
            }
            if !poster_rendered {
                append_static_media_placeholder(page, &shape, transform, &meta);
            }
        }
        if let Some(border) = border {
            page.nodes
                .extend(compound_line::split(border, &shape.compound_line));
            share_effects(page, first, &shape.id);
        }
        return Ok(());
    }
    if !shape.picture_relationship_id.is_empty() {
        let part = shape
            .picture_part
            .clone()
            .or_else(|| relationships.target(&shape.picture_relationship_id, slide_part));
        if let Some(part) = part {
            let bytes = package.read_optional(&part)?;
            if !shape.image_stretched && shape.image_tile.is_none() {
                shape.image_tile = Some(ImageTile::plain());
            }
            let tile = shape
                .image_tile
                .take()
                .zip(bytes.as_deref().and_then(printed_size));
            if let (Some((tile, size)), Some(bytes)) = (tile, bytes.clone()) {
                let href = browser_image(&part, bytes);
                tile.fill(page, &mut shape, href, size);
            } else if let Some(bytes) = bytes {
                let (clip_path, geometry_supported) = if shape.custom_geometry {
                    custom_geometry_path(&shape).map_or_else(
                        || {
                            (
                                rectangle_path(shape.x, shape.y, shape.width, shape.height),
                                false,
                            )
                        },
                        |path| (path, true),
                    )
                } else {
                    preset_path(&shape)
                };
                if !geometry_supported {
                    page.warn(format!(
                        "image-filled shape {} uses an approximated clip geometry",
                        shape.name
                    ));
                }
                let clip_id = format!(
                    "pptx-image-shape-clip-{}-{}",
                    id_namespace,
                    page.clips.len() + 1
                );
                page.clips.push(ClipPath {
                    id: clip_id.clone(),
                    d: clip_path,
                    transform,
                    fill_rule: "nonzero".into(),
                    parent_id: None,
                    additional_paths: Vec::new(),
                });
                let mut image_meta = meta.clone();
                image_meta.kind = "shape-image".into();
                let image_geometry = match resolve_image_geometry(&shape) {
                    Ok(geometry) => geometry,
                    Err(reason) => {
                        page.warn(format!(
                            "shape image {} crop was ignored: {reason}",
                            shape.name
                        ));
                        ImageGeometry {
                            x: shape.x,
                            y: shape.y,
                            width: shape.width,
                            height: shape.height,
                            cropped: false,
                            opacity: 1.0 - shape.image_transparency,
                        }
                    }
                };
                let image_id = format!("{}-image", shape.id);
                let image_has_effect = image_meta.outer_shadow.is_some()
                    || image_meta.glow.is_some()
                    || image_meta.soft_edge.is_some()
                    || !image_meta.image_effects.is_empty();
                push_pptx_image_node(
                    page,
                    &image_id,
                    browser_image(&part, bytes),
                    image_geometry,
                    transform,
                    Some(clip_id),
                    &image_meta,
                );
                if image_has_effect {
                    meta.outer_shadow = None;
                    meta.glow = None;
                    meta.soft_edge = None;
                    meta.image_effects.clear();
                }
                shape.fill = Paint::None;
            } else {
                page.warn(format!("shape image part {part} is missing"));
            }
        } else {
            page.warn(format!(
                "shape image relationship {} is missing",
                shape.picture_relationship_id
            ));
        }
    }
    if shape.custom_geometry
        && !shape.custom_paths.is_empty()
        && shape.custom_paths.iter().all(|path| path.unfilled)
    {
        shape.fill = Paint::None;
    }
    if matches!(shape.fill, Paint::None)
        && matches!(shape.stroke.paint, Paint::None)
        && shape.paragraphs.is_empty()
        && shape.text_box.is_none()
    {
        return Ok(());
    }
    if !matches!(shape.fill, Paint::None) || !matches!(shape.stroke.paint, Paint::None) {
        let (path_data, geometry_supported) = if shape.custom_geometry {
            custom_geometry_path(&shape).map_or_else(
                || {
                    (
                        rectangle_path(shape.x, shape.y, shape.width, shape.height),
                        false,
                    )
                },
                |path| (path, true),
            )
        } else {
            preset_path(&shape)
        };
        if !geometry_supported && shape.custom_geometry {
            page.warn(format!(
                "custom geometry {} is approximated by its bounding box",
                shape.name
            ));
        } else if !geometry_supported && !shape.preset.is_empty() {
            page.warn(format!(
                "preset geometry {} ({}) is approximated by its bounding box",
                shape.name, shape.preset
            ));
        }
        let ends = end_shapes(
            &path_data,
            &shape.stroke,
            shape.head_end.as_ref(),
            shape.tail_end.as_ref(),
        );
        // The parts of one shape: its body, what is lighter or darker, and an
        // outline that is not that of the body.
        let node = |part: &str, d: String, fill: Paint, stroke: Stroke| Node::Path {
            id: format!("{}{part}", shape.id),
            d,
            fill_rule: "nonzero".into(),
            fill,
            stroke,
            transform,
            clip_id: None,
            meta: SourceMeta {
                kind: if part.is_empty() {
                    meta.kind.clone()
                } else {
                    "shape-part".into()
                },
                ..meta.clone()
            },
        };
        let outlined = |node| compound_line::split(node, &shape.compound_line);
        let mut layers = shape_layers(&shape);
        if layers.filled.as_deref() == Some("") {
            shape.fill = Paint::None;
        }
        if layers.shades.is_empty()
            && (layers.outline.is_none() || matches!(shape.fill, Paint::None))
        {
            let line = layers.outline.take().unwrap_or(path_data);
            let open = matches!(shape.fill, Paint::None).then(|| {
                without_ends(
                    &line,
                    &shape.stroke,
                    shape.head_end.as_ref(),
                    shape.tail_end.as_ref(),
                )
            });
            page.nodes.extend(outlined(node(
                "",
                open.flatten().unwrap_or(line),
                shape.fill.clone(),
                shape.stroke.clone(),
            )));
        } else {
            page.nodes.push(node(
                "",
                layers.filled.unwrap_or_else(|| path_data.clone()),
                shape.fill.clone(),
                Stroke::default(),
            ));
            if !matches!(shape.fill, Paint::None) {
                for (index, (d, shade)) in layers.shades.into_iter().enumerate() {
                    let color = if shade < 0.0 { "#000000" } else { "#FFFFFF" };
                    let fill = Paint::Solid {
                        color: color.into(),
                        opacity: shade.abs() * fill_opacity(&shape.fill),
                    };
                    let part = format!("-shade-{}", index + 1);
                    page.nodes.push(node(&part, d, fill, Stroke::default()));
                }
            }
            if !matches!(shape.stroke.paint, Paint::None) {
                page.nodes.extend(outlined(node(
                    "-outline",
                    layers.outline.unwrap_or(path_data),
                    Paint::None,
                    shape.stroke.clone(),
                )));
            }
        }
        for (index, end) in ends.into_iter().enumerate() {
            page.nodes.push(Node::Path {
                id: format!("{}-end-{}", shape.id, index + 1),
                d: end.d,
                fill_rule: "nonzero".into(),
                fill: end.fill,
                stroke: end.stroke,
                transform,
                clip_id: None,
                meta: meta.clone(),
            });
        }
    }
    let (text_left, text_top, text_right, text_bottom) =
        text_rectangle(&shape).unwrap_or((0.0, 0.0, shape.width, shape.height));
    let mut text_x = shape.text_x.unwrap_or(shape.x + text_left);
    let mut text_y = shape.text_y.unwrap_or(shape.y + text_top);
    let mut text_width = shape.text_width.unwrap_or(text_right - text_left).max(1.0);
    let mut text_height = shape.text_height.unwrap_or(text_bottom - text_top).max(1.0);
    // Vertical text is laid out in the box turned on its side and then
    // turned back: `vert` and `eaVert` run top to bottom with lines from right
    // to left, `vert270` bottom to top. `eaVert` also stands Japanese and
    // Chinese characters upright again, one by one.
    let vertical_turn = match shape.text_vertical.as_str() {
        "vert" | "eaVert" | "mongolianVert" | "wordArtVertRtl" => 90.0,
        "vert270" => -90.0,
        _ => 0.0,
    };
    let east_asian_vertical = shape.text_vertical == "eaVert";
    if vertical_turn != 0.0 {
        let (center_x, center_y) = (text_x + text_width / 2.0, text_y + text_height / 2.0);
        std::mem::swap(&mut text_width, &mut text_height);
        text_x = center_x - text_width / 2.0;
        text_y = center_y - text_height / 2.0;
    }
    let flip_turn = if shape.flip_vertical { 180.0 } else { 0.0 };
    let text_transform = compose(
        compose(
            text_unflipped,
            rotation_matrix(flip_turn, center_x, center_y),
        ),
        rotation_matrix(
            shape.text_rotation + vertical_turn,
            text_x + text_width / 2.0,
            text_y + text_height / 2.0,
        ),
    );
    let left_inset = shape.text_margin_left.unwrap_or(7.2);
    let right_inset = shape.text_margin_right.unwrap_or(7.2);
    let top_inset = shape.text_margin_top.unwrap_or(3.6);
    let bottom_inset = shape.text_margin_bottom.unwrap_or(3.6);
    // The insets are those of the box as it stands, not of the turned text.
    let (left_inset, top_inset, right_inset, bottom_inset) = if vertical_turn > 0.0 {
        (top_inset, right_inset, bottom_inset, left_inset)
    } else if vertical_turn < 0.0 {
        (bottom_inset, left_inset, top_inset, right_inset)
    } else {
        (left_inset, top_inset, right_inset, bottom_inset)
    };
    if let Some(index) = shape.text_box {
        // Word keeps text clear of the half of the outline that is inside,
        // and of one that has a width but no paint.
        let line = match shape.stroke.paint {
            Paint::None if !shape.has_direct_line_width && !shape.style.has_line() => 0.0,
            _ => shape.stroke.width,
        };
        page.nodes.push(embedded::text_box_place(
            &shape,
            index,
            [text_x, text_y, text_width, text_height],
            [left_inset, top_inset, right_inset, bottom_inset].map(|inset| inset + line / 2.0),
            text_transform,
        ));
        return Ok(());
    }
    let mut width = (text_width - left_inset - right_inset).max(6.0);
    let columns = shape.text_columns.filter(|(columns, _)| *columns > 1);
    let columns = columns.map(|(columns, gap)| {
        #[allow(clippy::cast_precision_loss)]
        let count = columns as f64;
        width = ((width - gap * (count - 1.0)) / count).max(6.0);
        (columns, gap, text_height - top_inset - bottom_inset)
    });
    // SmartArt gives a text box of its own, in which PowerPoint has already
    // fitted the text: allow for another font's being a little wider.
    if shape.text_width.is_some() {
        width *= 1.03;
    }
    let mut text = lay_out_text(&shape, theme, text_styles, width);
    if text.truncated {
        page.warn(format!(
            "PPTX shape {} has a paragraph that wraps to more than {MAX_PPTX_PARAGRAPH_LINES} lines; the rest is omitted",
            shape.id
        ));
    }
    let mut left = text_x + left_inset;
    if shape.centered_block == Some(true) && columns.is_none() {
        left += text.gather() / 2.0;
    }
    let room = text_height - top_inset - bottom_inset;
    // Excel draws no line that is cut, and makes a box that fits its text
    // high enough.
    let cuts = text_styles.on_sheet && shape.text_clipped && !shape.fits_text;
    if cuts && columns.is_none() && text.cut(room) {
        page.warn(format!(
            "shape {} is too low for its text: the lines that do not fit are left out, as Excel leaves them out",
            shape.name
        ));
    }
    let top = match shape.vertical_anchor.as_str() {
        _ if columns.is_some() => text_y + top_inset,
        "ctr" => text_y + top_inset + (room - text.height) / 2.0,
        "b" => text_y + text_height - bottom_inset - text.height,
        // A box with no height, drawn as a line, takes a bottom margin to
        // write its text above the line.
        _ if shape.height <= 0.0 && bottom_inset > top_inset => text_y - text.height,
        _ => text_y + top_inset,
    };
    let mut text_meta = meta;
    text_meta.outer_shadow.clone_from(&shape.text_outer_shadow);
    text_meta.glow.clone_from(&shape.text_glow);
    let frame = TextFrame {
        id: shape.id,
        left,
        top,
        transform: text_transform,
        clip_id: None,
        kind: "text",
        upright: east_asian_vertical,
        columns,
    };
    draw_text(text, &frame, &text_meta, &mut page.nodes);
    Ok(())
}

fn append_static_media_placeholder(
    page: &mut Page,
    shape: &Shape,
    transform: Matrix,
    meta: &SourceMeta,
) {
    page.nodes.push(Node::Path {
        id: format!("{}-placeholder", shape.id),
        d: rectangle_path(shape.x, shape.y, shape.width, shape.height),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#E6E6E6"),
        stroke: Stroke {
            paint: Paint::solid("#7A7A7A"),
            width: 1.0,
            miter_limit: 10.0,
            ..Stroke::default()
        },
        transform,
        clip_id: None,
        meta: SourceMeta {
            kind: format!("{}-placeholder", shape.media_kind),
            ..meta.clone()
        },
    });
    page.nodes.push(Node::Text {
        id: format!("{}-placeholder-label", shape.id),
        x: shape.x + shape.width / 2.0,
        y: shape.y + shape.height / 2.0 + 4.0,
        runs: vec![TextRun {
            text: if shape.media_kind.eq_ignore_ascii_case("audio") {
                "Audio".into()
            } else {
                "Video".into()
            },
            font_family: "Arial, sans-serif".into(),
            font_size: 12.0,
            fill: Paint::solid("#333333"),
            ..TextRun::default()
        }],
        anchor: TextAnchor::Middle,
        transform,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            kind: "media-placeholder-label".into(),
            ..meta.clone()
        },
    });
}

fn append_unsupported_image_placeholder(
    page: &mut Page,
    shape: &Shape,
    transform: Matrix,
    meta: &SourceMeta,
    label: &str,
) {
    page.nodes.push(Node::Path {
        id: format!("{}-unsupported-image-placeholder", shape.id),
        d: rectangle_path(shape.x, shape.y, shape.width, shape.height),
        fill_rule: "nonzero".into(),
        fill: Paint::solid("#F3F4F6"),
        stroke: Stroke {
            paint: Paint::solid("#9CA3AF"),
            width: 1.0,
            miter_limit: 10.0,
            dash_array: vec![4.0, 3.0],
            ..Stroke::default()
        },
        transform,
        clip_id: None,
        meta: SourceMeta {
            kind: "unsupported-vector-image-placeholder".into(),
            ..meta.clone()
        },
    });
    page.nodes.push(Node::Text {
        id: format!("{}-unsupported-image-label", shape.id),
        x: shape.x + shape.width / 2.0,
        y: shape.y + shape.height / 2.0 + 4.0,
        runs: vec![TextRun {
            text: format!("{label} preview unavailable"),
            font_family: "Arial, sans-serif".into(),
            font_size: shape.height.clamp(6.0, 12.0),
            fill: Paint::solid("#4B5563"),
            ..TextRun::default()
        }],
        anchor: TextAnchor::Middle,
        transform,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            kind: "unsupported-vector-image-placeholder-label".into(),
            ..meta.clone()
        },
    });
}

fn flip_matrix(horizontal: bool, vertical: bool, center_x: f64, center_y: f64) -> Matrix {
    let sign = |flipped: bool| if flipped { -1.0 } else { 1.0 };
    let (x, y) = (sign(horizontal), sign(vertical));
    [x, 0.0, 0.0, y, center_x * (1.0 - x), center_y * (1.0 - y)]
}

fn rotation_matrix(degrees: f64, center_x: f64, center_y: f64) -> Matrix {
    if degrees.abs() < 1e-9 {
        return IDENTITY;
    }
    let radians = degrees * PI / 180.0;
    let cosine = radians.cos();
    let sine = radians.sin();
    [
        cosine,
        sine,
        -sine,
        cosine,
        center_x - cosine * center_x + sine * center_y,
        center_y - sine * center_x - cosine * center_y,
    ]
}

/// The font an `<a:latin>`, `<a:ea>` or `<a:cs>` of a run's properties sets,
/// or `None` when it leaves the inherited font as it is.
///
/// `<a:cs>` names the font for complex scripts (Arabic, Hebrew, Thai and the
/// like) and comes after `<a:latin>` and `<a:ea>`, so it does not replace
/// their font: PowerPoint's own templates set it to `+mn-cs`. The theme
/// references `+mj-…` and `+mn-…` take the theme's major and minor font. An
/// empty typeface and an unknown `+` reference keep the inherited font.
fn run_typeface(
    element: &str,
    start: &quick_xml::events::BytesStart<'_>,
    theme: &Theme,
) -> Option<String> {
    if element == "cs" {
        return None;
    }
    let typeface = attribute(start, b"typeface")?;
    match typeface.trim() {
        "" => None,
        "+mj-lt" => Some(theme.major_font.clone()),
        "+mn-lt" => Some(theme.minor_font.clone()),
        "+mj-ea" => Some(theme.major_east_asian_font.clone()),
        "+mn-ea" => Some(theme.minor_east_asian_font.clone()),
        reference if reference.starts_with('+') => None,
        name => Some(office_font_stack(name)),
    }
}

fn office_font_stack(typeface: &str) -> String {
    let normalized = typeface.trim();
    if normalized.contains("ヒラギノ角ゴ") || normalized.to_ascii_lowercase().contains("hiragino")
    {
        return "'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif".into();
    }
    if normalized.eq_ignore_ascii_case("meiryo") || normalized.contains("メイリオ") {
        return "Meiryo, 'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif".into();
    }
    if normalized.to_ascii_lowercase().contains("yu gothic") || normalized.contains("游ゴシック")
    {
        return "'Yu Gothic', YuGothic, 'Hiragino Sans', sans-serif".into();
    }
    with_fallback(normalized)
}

/// A picture as a `data:` URI, in a format a browser shows.
fn browser_image(part: &str, bytes: Vec<u8>) -> String {
    super::xlsx_drawing::picture_from_bytes(part, bytes)
        .map_or_else(|_| String::new(), |picture| picture.href)
}

fn unsupported_metafile_label(path: &str) -> Option<&'static str> {
    match Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("emf" | "emz") => Some("EMF"),
        Some("wmf" | "wmz") => Some("WMF"),
        _ => None,
    }
}

fn fmt(value: f64) -> String {
    crate::svg::number(value, 5)
}

fn deduplicate(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
}

/// DrawingML `u` (any underline but `none`) and `strike` (`sngStrike` or
/// `dblStrike`) on `<a:rPr>` and `<a:defRPr>`.
fn apply_drawingml_text_lines(run: &mut TextRun, start: &quick_xml::events::BytesStart<'_>) {
    if let Some(underline) = attribute(start, b"u") {
        run.underline = underline != "none";
    }
    if let Some(strike) = attribute(start, b"strike") {
        run.line_through = strike != "noStrike";
    }
}

#[cfg(test)]
mod tests {
    use super::parse_presentation;

    fn slide_ids(xml: &str) -> Vec<String> {
        parse_presentation(xml.as_bytes(), 10_000).unwrap().2
    }

    #[test]
    fn finds_slide_references_by_relationships_namespace_not_prefix() {
        for namespace in [
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ] {
            for prefix in ["r", "rel"] {
                let xml = format!(
                    r#"<p:presentation xmlns:p="urn:p" xmlns:{prefix}="{namespace}"><p:sldIdLst><p:sldId id="256" {prefix}:id="rId7"/><p:sldId id="257" {prefix}:id="rId3"/></p:sldIdLst></p:presentation>"#
                );
                assert_eq!(slide_ids(&xml), ["rId7", "rId3"], "{prefix} -> {namespace}");
            }
        }
        // The binding may also sit on the element itself.
        assert_eq!(
            slide_ids(
                r#"<p:presentation xmlns:p="urn:p"><p:sldIdLst><p:sldId xmlns:x="http://purl.oclc.org/ooxml/officeDocument/relationships" id="256" x:id="rId2"/></p:sldIdLst></p:presentation>"#
            ),
            ["rId2"]
        );
    }

    #[test]
    fn ignores_an_id_outside_the_relationships_namespace() {
        // An `id` in another namespace, even one written `r:`, and the
        // unprefixed numeric `id` are not slide references.
        let xml = r#"<p:presentation xmlns:p="urn:p" xmlns:o="urn:other" xmlns:rel="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" o:id="rId9" rel:id="rId2"/><p:sldId xmlns:r="urn:not-relationships" id="257" r:id="rId8"/></p:sldIdLst></p:presentation>"#;
        assert_eq!(slide_ids(xml), ["rId2"]);
        // An undeclared prefix is not the relationships namespace either.
        assert!(
            parse_presentation(
                br#"<p:presentation xmlns:p="urn:p"><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#,
                10_000
            )
            .unwrap()
            .2
            .is_empty()
        );
    }
}
