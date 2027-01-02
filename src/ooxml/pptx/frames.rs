//! Graphic frames on a slide that hold something other than a shape: charts,
//! embedded OLE objects and SmartArt diagrams.

use std::collections::HashMap;
use std::io::{Read, Seek};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{
    EMU_PER_POINT, FrameNodes, PresentationTextStyles, Theme, deduplicate, parse_slide,
    rectangle_path, relationship_target_of_type, xml_contains_local_element,
};
use crate::error::{Error, Result};
use crate::ir::{
    ClipPath, IDENTITY, MaskDefinition, Node, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
    TilingPatternDefinition,
};
use crate::ooxml::chart::{ChartTheme, not_drawn, read_chart, render_chart};
use crate::ooxml::{Relationships, ZipPackage, attribute, local_name, parse_i64};

#[derive(Default)]
struct PptxChartFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    relationship_id: String,
    name: String,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_pptx_chart_frames(
    xml: &[u8],
    page_number: usize,
    theme: &Theme,
    relationships: &Relationships,
    slide_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
) -> Result<(FrameNodes, Vec<String>)> {
    if !xml_contains_local_element(xml, b"chart") {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut frame = None::<PptxChartFrame>;
    let mut nodes = Vec::new();
    let mut warnings = Vec::new();
    let mut frame_index = 0usize;
    let mut events = 0usize;
    let mut ordinal = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "slide chart frames exceed {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "graphicFrame" {
                    ordinal += 1;
                    frame = Some(PptxChartFrame::default());
                } else {
                    apply_pptx_chart_frame_event(&start, &name, &stack, frame.as_mut());
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_pptx_chart_frame_event(&start, &name, &stack, frame.as_mut());
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"graphicFrame"
                    && let Some(frame) = frame.take()
                    && !frame.relationship_id.is_empty()
                {
                    frame_index += 1;
                    if let Some(chart_part) =
                        relationships.target(&frame.relationship_id, slide_part)
                    {
                        if let Some(chart_xml) = package.read_optional(&chart_part)? {
                            if let Some(reason) = not_drawn(&chart_xml) {
                                warnings.push(format!("chart {} {reason}", frame.name));
                                stack.pop();
                                buffer.clear();
                                continue;
                            }
                            let chart = read_chart(
                                &chart_part,
                                &chart_xml,
                                // Text with no size of its own is that of a text box.
                                &ChartTheme::of(theme, false, 18.0),
                                package,
                                max_events,
                            )?;
                            warnings.extend(chart.warning());
                            nodes.push((
                                ordinal - 1,
                                render_chart(
                                    &chart,
                                    frame.x,
                                    frame.y,
                                    frame.width,
                                    frame.height,
                                    &format!("pptx-chart-{page_number}-{frame_index}"),
                                ),
                            ));
                        } else {
                            warnings.push(format!("chart part {chart_part} is missing"));
                        }
                    } else {
                        warnings.push(format!(
                            "chart relationship {} is missing",
                            frame.relationship_id
                        ));
                    }
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok((nodes, deduplicate(warnings)))
}

fn apply_pptx_chart_frame_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    frame: Option<&mut PptxChartFrame>,
) {
    let Some(frame) = frame else {
        return;
    };
    match name {
        "off" if stack.iter().any(|item| item == "xfrm") => {
            frame.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            frame.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext" if stack.iter().any(|item| item == "xfrm") => {
            frame.width = parse_i64(attribute(start, b"cx"), 0).max(0) as f64 / EMU_PER_POINT;
            frame.height = parse_i64(attribute(start, b"cy"), 0).max(0) as f64 / EMU_PER_POINT;
        }
        "cNvPr" => frame.name = attribute(start, b"name").unwrap_or_default(),
        "chart" => frame.relationship_id = attribute(start, b"id").unwrap_or_default(),
        _ => {}
    }
}

#[derive(Default)]
struct EmbeddedObjectFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    relationship_id: String,
    preview_relationship_id: String,
    name: String,
    program_id: String,
}

pub(super) fn parse_pptx_embedded_frames(
    xml: &[u8],
    page_number: usize,
    relationships: &Relationships,
    slide_part: &str,
    max_events: usize,
) -> Result<(FrameNodes, Vec<String>)> {
    if !xml_contains_local_element(xml, b"oleObj") {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut frame = None::<EmbeddedObjectFrame>;
    let mut nodes = Vec::new();
    let mut warnings = Vec::new();
    let mut frame_index = 0usize;
    let mut events = 0usize;
    let mut ordinal = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "slide embedded-object frames exceed {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "graphicFrame" {
                    ordinal += 1;
                    frame = Some(EmbeddedObjectFrame::default());
                } else {
                    apply_embedded_object_frame_event(&start, &name, &stack, frame.as_mut());
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_embedded_object_frame_event(&start, &name, &stack, frame.as_mut());
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"graphicFrame"
                    && let Some(frame) = frame.take()
                    && (!frame.relationship_id.is_empty() || !frame.program_id.is_empty())
                {
                    frame_index += 1;
                    let has_preview = !frame.preview_relationship_id.is_empty()
                        && (relationships
                            .target(&frame.preview_relationship_id, slide_part)
                            .is_some()
                            || relationships
                                .external_target(&frame.preview_relationship_id)
                                .is_some());
                    let label = if !frame.name.is_empty() {
                        frame.name.clone()
                    } else if !frame.program_id.is_empty() {
                        frame.program_id.clone()
                    } else {
                        "Embedded object".into()
                    };
                    if let Some(part) = relationships.target(&frame.relationship_id, slide_part) {
                        warnings.push(format!(
                            "embedded object {part} was rendered as a static {}; activation is unavailable in SVG",
                            if has_preview { "preview" } else { "placeholder" }
                        ));
                    } else if let Some(target) =
                        relationships.external_target(&frame.relationship_id)
                    {
                        warnings.push(format!(
                            "external embedded object {target} was rendered as a static {}; activation is unavailable in SVG",
                            if has_preview { "preview" } else { "placeholder" }
                        ));
                    } else {
                        warnings.push(format!(
                            "embedded-object relationship {} is missing; a static placeholder was rendered",
                            frame.relationship_id
                        ));
                    }
                    if !has_preview {
                        let width = frame.width.max(144.0);
                        let height = frame.height.max(72.0);
                        let meta = SourceMeta {
                            kind: "embedded-object-placeholder".into(),
                            source_id: label.clone(),
                            semantic_role: "embedded-object".into(),
                            alt_text: frame.program_id.clone(),
                            ..SourceMeta::default()
                        };
                        let mut drawn = vec![Node::Path {
                            id: format!("pptx-ole-{page_number}-{frame_index}"),
                            d: rectangle_path(frame.x, frame.y, width, height),
                            fill_rule: "nonzero".into(),
                            fill: Paint::solid("#F2F2F2"),
                            stroke: Stroke {
                                paint: Paint::solid("#7A7A7A"),
                                width: 1.0,
                                miter_limit: 10.0,
                                ..Stroke::default()
                            },
                            transform: IDENTITY,
                            clip_id: None,
                            meta: meta.clone(),
                        }];
                        drawn.push(Node::Text {
                            id: format!("pptx-ole-{page_number}-{frame_index}-label"),
                            x: frame.x + width / 2.0,
                            y: frame.y + height / 2.0 + 4.0,
                            runs: vec![TextRun {
                                text: label,
                                font_family: "Arial, sans-serif".into(),
                                font_size: 12.0,
                                fill: Paint::solid("#333333"),
                                ..TextRun::default()
                            }],
                            anchor: TextAnchor::Middle,
                            transform: IDENTITY,
                            opacity: 1.0,
                            stroke: Stroke::default(),
                            clip_id: None,
                            meta: SourceMeta {
                                kind: "embedded-object-placeholder-label".into(),
                                ..meta
                            },
                        });
                        nodes.push((ordinal - 1, drawn));
                    }
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok((nodes, deduplicate(warnings)))
}

fn apply_embedded_object_frame_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    frame: Option<&mut EmbeddedObjectFrame>,
) {
    let Some(frame) = frame else {
        return;
    };
    match name {
        "off"
            if stack.iter().any(|item| item == "xfrm")
                && !stack.iter().any(|item| item == "pic") =>
        {
            frame.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            frame.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext"
            if stack.iter().any(|item| item == "xfrm")
                && !stack.iter().any(|item| item == "pic") =>
        {
            frame.width = parse_i64(attribute(start, b"cx"), 0).max(0) as f64 / EMU_PER_POINT;
            frame.height = parse_i64(attribute(start, b"cy"), 0).max(0) as f64 / EMU_PER_POINT;
        }
        "cNvPr" if !stack.iter().any(|item| item == "pic") => {
            frame.name = attribute(start, b"name").unwrap_or_default();
        }
        "oleObj" => {
            frame.relationship_id = attribute(start, b"id").unwrap_or_default();
            frame.name = attribute(start, b"name").unwrap_or_else(|| frame.name.clone());
            frame.program_id = attribute(start, b"progId").unwrap_or_default();
        }
        "blip" if stack.iter().any(|item| item == "oleObj") => {
            frame.preview_relationship_id = attribute(start, b"embed").unwrap_or_default();
        }
        _ => {}
    }
}

#[derive(Default)]
struct SmartArtFrame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    data_relationship_id: String,
    name: String,
}

type SmartArtRender = (
    FrameNodes,
    Vec<ClipPath>,
    Vec<MaskDefinition>,
    Vec<TilingPatternDefinition>,
    Vec<String>,
);

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_pptx_smartart_frames(
    xml: &[u8],
    page_number: usize,
    theme: &Theme,
    text_styles: &PresentationTextStyles,
    relationships: &Relationships,
    slide_part: &str,
    package: &mut ZipPackage<impl Read + Seek>,
    max_events: usize,
) -> Result<SmartArtRender> {
    if !xml_contains_local_element(xml, b"relIds") {
        return Ok((Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()));
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack = Vec::<String>::new();
    let mut frame = None::<SmartArtFrame>;
    let mut frames = Vec::new();
    let mut events = 0usize;
    let mut ordinal = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "PPTX SmartArt frame event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                if name == "graphicFrame" {
                    ordinal += 1;
                    frame = Some(SmartArtFrame::default());
                } else {
                    apply_smartart_frame_event(&start, &name, &stack, frame.as_mut());
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_smartart_frame_event(&start, &name, &stack, frame.as_mut());
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"graphicFrame"
                    && let Some(frame) = frame.take()
                    && !frame.data_relationship_id.is_empty()
                {
                    frames.push((ordinal - 1, frame));
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    let mut nodes = Vec::new();
    let mut clips = Vec::new();
    let mut masks = Vec::new();
    let mut patterns = Vec::new();
    let mut warnings = Vec::new();
    for (index, (ordinal, frame)) in frames.into_iter().enumerate() {
        let Some(data_part) = relationships.target(&frame.data_relationship_id, slide_part) else {
            warnings.push(format!(
                "SmartArt data relationship {} is missing",
                frame.data_relationship_id
            ));
            continue;
        };
        let Some(data_xml) = package.read_optional(&data_part)? else {
            warnings.push(format!("SmartArt data part {data_part} is missing"));
            continue;
        };
        let drawing_relationship_id =
            parse_smartart_drawing_relationship_id(&data_xml, max_events)?;
        let drawing_part = drawing_relationship_id
            .as_deref()
            .and_then(|id| relationships.target(id, slide_part))
            .or_else(|| relationship_target_of_type(relationships, slide_part, "/diagramDrawing"));
        let Some(drawing_part) = drawing_part else {
            warnings.push(format!(
                "SmartArt {} has no cached diagramDrawing relationship",
                frame.name
            ));
            continue;
        };
        let Some(drawing_xml) = package.read_optional(&drawing_part)? else {
            warnings.push(format!("SmartArt cached drawing {drawing_part} is missing"));
            continue;
        };
        let drawing_relationships = package.relationships(&drawing_part, max_events)?;
        let mut drawing_page = parse_slide(
            &drawing_xml,
            page_number,
            frame.width.max(1.0),
            frame.height.max(1.0),
            theme,
            &drawing_relationships,
            &drawing_part,
            package,
            max_events,
            &format!("smartart-{}", index + 1),
            &HashMap::new(),
            text_styles,
            &mut Vec::new(),
        )?;
        let translation = [1.0, 0.0, 0.0, 1.0, frame.x, frame.y];
        let group = Node::Group {
            id: format!("pptx-smartart-{page_number}-{}", index + 1),
            nodes: std::mem::take(&mut drawing_page.nodes),
            transform: translation,
            opacity: 1.0,
            clip_id: None,
            meta: SourceMeta {
                kind: "smartart".into(),
                source_id: if frame.name.is_empty() {
                    drawing_part.clone()
                } else {
                    frame.name
                },
                semantic_role: "diagram".into(),
                ..SourceMeta::default()
            },
        };
        nodes.push((ordinal, vec![group]));
        clips.append(&mut drawing_page.clips);
        masks.append(&mut drawing_page.masks);
        patterns.append(&mut drawing_page.patterns);
        warnings.extend(
            drawing_page
                .warnings
                .into_iter()
                .map(|warning| format!("SmartArt: {warning}")),
        );
    }
    Ok((nodes, clips, masks, patterns, deduplicate(warnings)))
}

fn apply_smartart_frame_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    frame: Option<&mut SmartArtFrame>,
) {
    let Some(frame) = frame else {
        return;
    };
    match name {
        "off" if stack.iter().any(|item| item == "xfrm") => {
            frame.x = parse_i64(attribute(start, b"x"), 0) as f64 / EMU_PER_POINT;
            frame.y = parse_i64(attribute(start, b"y"), 0) as f64 / EMU_PER_POINT;
        }
        "ext" if stack.iter().any(|item| item == "xfrm") => {
            frame.width = parse_i64(attribute(start, b"cx"), 0).max(0) as f64 / EMU_PER_POINT;
            frame.height = parse_i64(attribute(start, b"cy"), 0).max(0) as f64 / EMU_PER_POINT;
        }
        "cNvPr" => frame.name = attribute(start, b"name").unwrap_or_default(),
        "relIds" => frame.data_relationship_id = attribute(start, b"dm").unwrap_or_default(),
        _ => {}
    }
}

fn parse_smartart_drawing_relationship_id(xml: &[u8], max_events: usize) -> Result<Option<String>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    for event_index in 0..max_events {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start)
                if local_name(start.name().as_ref()) == b"dataModelExt" =>
            {
                return Ok(attribute(&start, b"relId"));
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
        buffer.clear();
        if event_index + 1 == max_events {
            return Err(Error::LimitExceeded(
                "PPTX SmartArt data event limit exceeded".into(),
            ));
        }
    }
    Ok(None)
}
