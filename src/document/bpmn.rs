//! Bounded BPMN 2.0 diagram previews using the model and Diagram Interchange data.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::error::{Error, Result};
use crate::geospatial::xml_tree::{XmlElement, XmlLimits, parse_xml_tree};
use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::text_advance_factor;

const BPMN_MODEL_NS: &str = "http://www.omg.org/spec/BPMN/20100524/MODEL";
const BPMN_DI_NS: &str = "http://www.omg.org/spec/BPMN/20100524/DI";
const DI_NS: &str = "http://www.omg.org/spec/DD/20100524/DI";
const DC_NS: &str = "http://www.omg.org/spec/DD/20100524/DC";

const MAX_BPMN_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BPMN_EVENTS: usize = 500_000;
const MAX_BPMN_ELEMENTS: usize = 200_000;
const MAX_BPMN_DEPTH: usize = 80;
const MAX_BPMN_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_BPMN_DIAGRAMS: usize = 100;
const MAX_RENDERED_NODES: usize = 200_000;
const MAX_COORDINATE: f64 = 10_000_000.0;

const PAGE_MARGIN: f64 = 24.0;
/// The page is as large as the diagram, one point to a diagram unit, up to
/// this side; a larger diagram is scaled down to it.
const MAX_PAGE_SIDE: f64 = 4_000.0;
/// The sizes the common editors write task names and outside labels in.
const LABEL_SIZE: f64 = 11.0;
const MAX_LABEL_LINES: usize = 12;

#[derive(Clone)]
struct ModelElement {
    id: String,
    name: String,
    kind: String,
    /// `associationDirection`, of an association only.
    direction: String,
    /// What an event waits for or sends, or `multiple`.
    event_definition: Option<String>,
}

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone)]
struct Shape {
    model_id: String,
    rect: Rect,
    /// Where the file puts the name, for a name outside the shape.
    label: Option<Rect>,
    /// `isHorizontal`, of a pool or lane.
    horizontal: Option<bool>,
}

#[derive(Clone)]
struct Waypoint {
    x: f64,
    y: f64,
}

#[derive(Clone)]
struct Edge {
    model_id: String,
    points: Vec<Waypoint>,
    label: Option<Rect>,
}

struct DiagramGeometry {
    name: String,
    shapes: Vec<Shape>,
    edges: Vec<Edge>,
    /// Shapes and edges that belong to no model element.
    unattached: usize,
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_BPMN_BYTES),
        "BPMN input",
    )?;
    let root = parse_xml_tree(
        &bytes,
        &XmlLimits {
            max_events: MAX_BPMN_EVENTS,
            max_nodes: MAX_BPMN_ELEMENTS,
            max_depth: MAX_BPMN_DEPTH,
            max_text_bytes: MAX_BPMN_TEXT_BYTES,
        },
        "BPMN",
    )?;
    if root.name != "definitions" || root.namespace.as_deref() != Some(BPMN_MODEL_NS) {
        return Err(Error::Unsupported(
            "BPMN input must have a BPMN 2.0 definitions root".into(),
        ));
    }
    let models = collect_model(&root)?;
    let diagrams = collect_diagrams(&root)?;
    if diagrams.is_empty() {
        return Err(Error::Unsupported(
            "BPMN document has no BPMN Diagram Interchange geometry to preview".into(),
        ));
    }
    if diagrams.len() > MAX_BPMN_DIAGRAMS {
        return Err(Error::LimitExceeded(format!(
            "BPMN input exceeds {MAX_BPMN_DIAGRAMS} diagrams"
        )));
    }
    if diagrams.len() > options.max_pages {
        return Err(Error::LimitExceeded(format!(
            "BPMN input contains {} diagrams; maximum is {}",
            diagrams.len(),
            options.max_pages
        )));
    }
    if options.max_pages == 0 {
        return Err(Error::LimitExceeded(
            "BPMN conversion requires at least one page; max_pages is zero".into(),
        ));
    }

    let mut warnings = Vec::new();
    for (index, diagram) in diagrams.iter().enumerate() {
        let (mut page, page_warnings) = render_diagram(index + 1, diagram, &models)?;
        for warning in &page_warnings {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
        for warning in page_warnings {
            page.warn(warning);
        }
        sink.consume(page)?;
    }
    Ok(warnings)
}

pub(crate) fn looks_like_prefix(bytes: &[u8]) -> bool {
    crate::geospatial::xml_tree::looks_like_root(
        bytes,
        b"definitions",
        Some(BPMN_MODEL_NS.as_bytes()),
    )
}

fn collect_model(root: &XmlElement) -> Result<HashMap<String, ModelElement>> {
    let mut output = HashMap::new();
    let mut nodes = Vec::new();
    collect_elements(root, &mut nodes);
    for element in nodes {
        if element.namespace.as_deref() != Some(BPMN_MODEL_NS) {
            continue;
        }
        let Some(id) = element.attribute("id") else {
            continue;
        };
        let item = ModelElement {
            id: id.to_owned(),
            name: element_name(element),
            kind: element.name.clone(),
            direction: element
                .attribute("associationDirection")
                .unwrap_or_default()
                .to_owned(),
            event_definition: event_definition(element),
        };
        if output.insert(id.to_owned(), item).is_some() {
            return Err(Error::InvalidInput(format!(
                "BPMN document contains duplicate model id {id:?}"
            )));
        }
    }
    Ok(output)
}

fn event_definition(element: &XmlElement) -> Option<String> {
    let mut definitions = element
        .children
        .iter()
        .map(|child| child.name.as_str())
        .filter(|name| name.ends_with("EventDefinition"));
    let first = definitions.next()?;
    Some(match definitions.next() {
        Some(_) => "multiple".to_owned(),
        None => first.to_owned(),
    })
}

/// What is written on an element: its name, or a text annotation's text.
fn element_name(element: &XmlElement) -> String {
    if element.name == "textAnnotation" {
        return element
            .children
            .iter()
            .find(|child| child.name == "text")
            .map(|child| child.text.trim().to_owned())
            .unwrap_or_default();
    }
    element.attribute("name").unwrap_or_default().to_owned()
}

fn collect_elements<'a>(element: &'a XmlElement, output: &mut Vec<&'a XmlElement>) {
    output.push(element);
    for child in &element.children {
        collect_elements(child, output);
    }
}

fn is_supported_node(name: &str) -> bool {
    matches!(
        name,
        "startEvent"
            | "endEvent"
            | "intermediateCatchEvent"
            | "intermediateThrowEvent"
            | "boundaryEvent"
            | "task"
            | "userTask"
            | "serviceTask"
            | "manualTask"
            | "scriptTask"
            | "sendTask"
            | "receiveTask"
            | "businessRuleTask"
            | "callActivity"
            | "subProcess"
            | "transaction"
            | "exclusiveGateway"
            | "inclusiveGateway"
            | "parallelGateway"
            | "eventBasedGateway"
            | "complexGateway"
            | "participant"
            | "lane"
    )
}

fn collect_diagrams(root: &XmlElement) -> Result<Vec<DiagramGeometry>> {
    let mut diagrams = Vec::new();
    let mut elements = Vec::new();
    collect_elements(root, &mut elements);
    for diagram in elements.into_iter().filter(|element| {
        element.name == "BPMNDiagram" && element.namespace.as_deref() == Some(BPMN_DI_NS)
    }) {
        let name = diagram.attribute("name").unwrap_or_default().to_owned();
        let plane = diagram
            .children
            .iter()
            .find(|child| {
                child.name == "BPMNPlane" && child.namespace.as_deref() == Some(BPMN_DI_NS)
            })
            .ok_or_else(|| Error::InvalidInput("BPMNDiagram has no BPMNPlane".into()))?;
        let mut shapes = Vec::new();
        let mut edges = Vec::new();
        let mut unattached = 0usize;
        for child in &plane.children {
            if child.namespace.as_deref() != Some(BPMN_DI_NS)
                || !matches!(child.name.as_str(), "BPMNShape" | "BPMNEdge")
            {
                continue;
            }
            // `bpmnElement` is optional in the schema, and editors do leave
            // it out, for a line that stands for nothing in the model.
            let Some(model_id) = child.attribute("bpmnElement") else {
                unattached += 1;
                continue;
            };
            if child.name == "BPMNShape" {
                shapes.push(parse_shape(child, model_id)?);
            } else {
                edges.push(parse_edge(child, model_id)?);
            }
        }
        if shapes.is_empty() {
            return Err(Error::InvalidInput(
                "BPMN diagram has no BPMNShape geometry".into(),
            ));
        }
        diagrams.push(DiagramGeometry {
            name,
            shapes,
            edges,
            unattached,
        });
    }
    Ok(diagrams)
}

fn parse_shape(element: &XmlElement, model_id: &str) -> Result<Shape> {
    let bounds = element
        .children
        .iter()
        .find(|child| child.name == "Bounds" && child.namespace.as_deref() == Some(DC_NS))
        .ok_or_else(|| Error::InvalidInput("BPMNShape is missing DC Bounds".into()))?;
    let rect = Rect {
        x: coordinate(bounds.attribute("x"), "x")?,
        y: coordinate(bounds.attribute("y"), "y")?,
        width: positive_dimension(bounds.attribute("width"), "width")?,
        height: positive_dimension(bounds.attribute("height"), "height")?,
    };
    Ok(Shape {
        model_id: qname_local(model_id).to_owned(),
        rect,
        label: parse_label(element)?,
        horizontal: element
            .attribute("isHorizontal")
            .map(|value| value == "true" || value == "1"),
    })
}

/// The box a shape or edge reserves for its name, when it gives one.
fn parse_label(element: &XmlElement) -> Result<Option<Rect>> {
    let Some(bounds) = element
        .children
        .iter()
        .find(|child| child.name == "BPMNLabel" && child.namespace.as_deref() == Some(BPMN_DI_NS))
        .and_then(|label| {
            label
                .children
                .iter()
                .find(|child| child.name == "Bounds" && child.namespace.as_deref() == Some(DC_NS))
        })
    else {
        return Ok(None);
    };
    let rect = Rect {
        x: coordinate(bounds.attribute("x"), "label x")?,
        y: coordinate(bounds.attribute("y"), "label y")?,
        width: coordinate(bounds.attribute("width"), "label width")?,
        height: coordinate(bounds.attribute("height"), "label height")?,
    };
    // Some editors write an empty box for a name they do not place.
    Ok((rect.width > 1.0 && rect.height > 1.0).then_some(rect))
}

fn parse_edge(element: &XmlElement, model_id: &str) -> Result<Edge> {
    let points = element
        .children
        .iter()
        .filter(|child| child.name == "waypoint" && child.namespace.as_deref() == Some(DI_NS))
        .map(|point| {
            Ok(Waypoint {
                x: coordinate(point.attribute("x"), "waypoint x")?,
                y: coordinate(point.attribute("y"), "waypoint y")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if points.len() < 2 {
        return Err(Error::InvalidInput(
            "BPMNEdge requires at least two DI waypoints".into(),
        ));
    }
    Ok(Edge {
        model_id: qname_local(model_id).to_owned(),
        points,
        label: parse_label(element)?,
    })
}

fn coordinate(value: Option<&str>, label: &str) -> Result<f64> {
    let value = value
        .ok_or_else(|| Error::InvalidInput(format!("BPMN DI is missing {label}")))?
        .parse::<f64>()
        .map_err(|_| Error::InvalidInput(format!("BPMN DI has invalid {label}")))?;
    if !value.is_finite() || value.abs() > MAX_COORDINATE {
        return Err(Error::LimitExceeded(format!(
            "BPMN DI {label} exceeds coordinate bounds"
        )));
    }
    Ok(value)
}

fn positive_dimension(value: Option<&str>, label: &str) -> Result<f64> {
    let value = coordinate(value, label)?;
    if value <= 0.0 {
        return Err(Error::InvalidInput(format!(
            "BPMN DI {label} must be positive"
        )));
    }
    Ok(value)
}

fn qname_local(value: &str) -> &str {
    value.rsplit(':').next().unwrap_or(value)
}

fn render_diagram(
    number: usize,
    diagram: &DiagramGeometry,
    model: &HashMap<String, ModelElement>,
) -> Result<(Page, Vec<String>)> {
    let DiagramGeometry {
        name,
        shapes,
        edges,
        unattached,
    } = diagram;
    let mut warnings = Vec::new();
    let (min_x, min_y, max_x, max_y) = bounds(shapes, edges)?;
    let raw_width = (max_x - min_x).max(1.0);
    let raw_height = (max_y - min_y).max(1.0);
    let scale = (MAX_PAGE_SIDE / raw_width.max(raw_height)).min(1.0);
    let map_point = |x: f64, y: f64| {
        (
            PAGE_MARGIN + (x - min_x) * scale,
            PAGE_MARGIN + (y - min_y) * scale,
        )
    };
    let mut page = Page::new(
        number,
        raw_width * scale + PAGE_MARGIN * 2.0,
        raw_height * scale + PAGE_MARGIN * 2.0,
        "bpmn",
    );
    if *unattached > 0 {
        warn_once(
            &mut warnings,
            format!(
                "{unattached} BPMN DI shape(s) or edge(s) name no model element and were omitted"
            ),
        );
    }
    page.title = if name.trim().is_empty() {
        format!("BPMN diagram {number}")
    } else {
        name.to_owned()
    };
    let unresolved_shapes = shapes
        .iter()
        .filter(|shape| !model.contains_key(&shape.model_id))
        .count();
    if unresolved_shapes > 0 {
        warn_once(
            &mut warnings,
            format!(
                "{unresolved_shapes} BPMNShape reference(s) have no model element and were omitted"
            ),
        );
    }

    // Pools, lanes and expanded subprocesses form the background: they are
    // drawn before the flows, a larger one before what it holds.
    let resolved = || {
        shapes
            .iter()
            .filter_map(|shape| Some((shape, model.get(&shape.model_id)?)))
    };
    let mut background = resolved()
        .filter(|(shape, element)| is_background(shape, element))
        .collect::<Vec<_>>();
    background.sort_by(|(left, left_element), (right, right_element)| {
        let area = |shape: &Shape| shape.rect.width * shape.rect.height;
        // A lane as large as its pool still lies on the pool.
        is_activity(left_element)
            .cmp(&is_activity(right_element))
            .then(area(right).total_cmp(&area(left)))
    });
    for (shape, element) in background {
        draw_shape(&mut page, shape, element, scale, &map_point)?;
    }
    for edge in edges {
        let Some(element) = model.get(&edge.model_id) else {
            warn_once(
                &mut warnings,
                format!(
                    "BPMN DI edge references missing model element {:?}",
                    edge.model_id
                ),
            );
            continue;
        };
        let Some(style) = edge_style(element) else {
            warn_once(
                &mut warnings,
                format!("BPMN {} edges are omitted", element.kind),
            );
            continue;
        };
        draw_edge(&mut page, edge, element, &style, scale, &map_point)?;
    }
    for (shape, element) in resolved().filter(|(shape, element)| !is_background(shape, element)) {
        draw_shape(&mut page, shape, element, scale, &map_point)?;
    }
    let rendered_ids = shapes
        .iter()
        .map(|shape| shape.model_id.as_str())
        .collect::<HashSet<_>>();
    let missing = model
        .values()
        .filter(|element| {
            is_supported_node(&element.kind) && !rendered_ids.contains(element.id.as_str())
        })
        .count();
    if missing > 0 {
        warn_once(
            &mut warnings,
            format!("{missing} BPMN model element(s) have no BPMNShape and were omitted"),
        );
    }
    Ok((page, warnings))
}

fn is_activity(element: &ModelElement) -> bool {
    !matches!(element.kind.as_str(), "participant" | "lane")
}

/// Whether other elements are drawn on top of this one: a pool, a lane, or a
/// subprocess large enough to show its steps.
fn is_background(shape: &Shape, element: &ModelElement) -> bool {
    !is_activity(element) || is_expanded(element, shape.rect.height)
}

/// Whether a subprocess `height` diagram units high shows its steps. A
/// collapsed one is drawn as large as a task, about 80 units.
fn is_expanded(element: &ModelElement, height: f64) -> bool {
    height > 100.0
        && matches!(
            element.kind.as_str(),
            "subProcess" | "adHocSubProcess" | "transaction" | "callActivity"
        )
}

fn bounds(shapes: &[Shape], edges: &[Edge]) -> Result<(f64, f64, f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let labels = edges.iter().filter_map(|edge| edge.label.as_ref());
    for rect in shapes
        .iter()
        .flat_map(|shape| std::iter::once(&shape.rect).chain(shape.label.as_ref()))
        .chain(labels)
    {
        min_x = min_x.min(rect.x);
        min_y = min_y.min(rect.y);
        max_x = max_x.max(rect.x + rect.width);
        max_y = max_y.max(rect.y + rect.height);
    }
    for edge in edges {
        for point in &edge.points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return Err(Error::InvalidInput(
            "BPMN diagram has no finite geometry".into(),
        ));
    }
    Ok((min_x, min_y, max_x, max_y))
}

fn draw_shape(
    page: &mut Page,
    shape: &Shape,
    element: &ModelElement,
    scale: f64,
    map_point: &impl Fn(f64, f64) -> (f64, f64),
) -> Result<()> {
    let rect = shape.rect;
    let (x, y) = map_point(rect.x, rect.y);
    let width = rect.width * scale;
    let height = rect.height * scale;
    let event = matches!(
        element.kind.as_str(),
        "startEvent"
            | "endEvent"
            | "intermediateCatchEvent"
            | "intermediateThrowEvent"
            | "boundaryEvent"
    );
    let gateway = element.kind.ends_with("Gateway");
    let container = matches!(element.kind.as_str(), "participant" | "lane");
    let (fill, stroke, stroke_width) = match element.kind.as_str() {
        "startEvent" => ("#D5E8D4", "#82B366", 2.0),
        "endEvent" => ("#F8CECC", "#B85450", 3.0),
        kind if kind.contains("Event") => ("#FFFFFF", "#6C8EBF", 2.0),
        kind if kind.ends_with("Gateway") => ("#FFF2CC", "#D6B656", 1.8),
        "participant" => ("#F8FAFC", "#475569", 1.4),
        "lane" => ("#FFFFFF", "#64748B", 1.0),
        kind if is_data(kind) => ("#FFFFFF", "#475569", 1.4),
        "textAnnotation" | "group" => ("", "#475569", 1.2),
        _ => ("#DAE8FC", "#6C8EBF", 1.4),
    };
    let d = if event {
        ellipse_path(x, y, width, height)
    } else if gateway {
        format!(
            "M {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2} Z",
            x + width / 2.0,
            y,
            x + width,
            y + height / 2.0,
            x + width / 2.0,
            y + height,
            x,
            y + height / 2.0
        )
    } else if element.kind == "textAnnotation" {
        // A square bracket on the left.
        let arm = (10.0 * scale).min(width);
        format!(
            "M {:.2} {:.2} H {:.2} V {:.2} H {:.2}",
            x + arm,
            y,
            x,
            y + height,
            x + arm
        )
    } else if element.kind.starts_with("dataStore") {
        data_store_path(x, y, width, height)
    } else if is_data(&element.kind) {
        data_object_path(x, y, width, height)
    } else {
        rounded_rect_path(x, y, width, height, if container { 2.0 } else { 7.0 })
    };
    let mut outline = make_stroke(stroke, stroke_width);
    if element.kind == "group" {
        outline.dash_array = vec![8.0, 4.0, 1.5, 4.0];
    }
    push_node(
        page,
        Node::Path {
            id: format!("bpmn-shape-{}-{}", safe_id(&element.id), page.nodes.len()),
            d,
            fill_rule: "nonzero".into(),
            fill: if fill.is_empty() {
                Paint::None
            } else {
                Paint::solid(fill)
            },
            stroke: outline,
            transform: IDENTITY,
            clip_id: None,
            meta: source_meta(&element.id, &element.kind),
        },
    )?;
    if matches!(
        element.kind.as_str(),
        "intermediateCatchEvent" | "intermediateThrowEvent" | "boundaryEvent"
    ) {
        let inset = 3.5 * scale.max(0.6);
        push_node(
            page,
            Node::Path {
                id: format!(
                    "bpmn-event-inner-{}-{}",
                    safe_id(&element.id),
                    page.nodes.len()
                ),
                d: ellipse_path(
                    x + inset,
                    y + inset,
                    (width - inset * 2.0).max(1.0),
                    (height - inset * 2.0).max(1.0),
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::None,
                stroke: make_stroke(stroke, 1.0),
                transform: IDENTITY,
                clip_id: None,
                meta: source_meta(&element.id, "bpmn:intermediate-event-marker"),
            },
        )?;
    }
    if event && let Some(definition) = &element.event_definition {
        // The icon is filled in the events that throw and outlined in the
        // ones that catch.
        let throws = matches!(element.kind.as_str(), "endEvent" | "intermediateThrowEvent")
            || definition == "terminateEventDefinition";
        let radius = width.min(height) * 0.28;
        push_node(
            page,
            Node::Path {
                id: format!(
                    "bpmn-event-icon-{}-{}",
                    safe_id(&element.id),
                    page.nodes.len()
                ),
                d: event_icon_path(definition, x + width / 2.0, y + height / 2.0, radius),
                fill_rule: "nonzero".into(),
                fill: if throws {
                    Paint::solid(stroke)
                } else {
                    Paint::None
                },
                stroke: make_stroke(
                    if throws && definition == "messageEventDefinition" {
                        "#FFFFFF"
                    } else {
                        stroke
                    },
                    1.2,
                ),
                transform: IDENTITY,
                clip_id: None,
                meta: source_meta(&element.id, &format!("bpmn:{definition}")),
            },
        )?;
    }
    if gateway {
        let marker = match element.kind.as_str() {
            "parallelGateway" => "+",
            "inclusiveGateway" => "○",
            "eventBasedGateway" => "◇",
            "complexGateway" => "*",
            _ => "×",
        };
        add_text(
            page,
            &element.id,
            marker,
            x + width / 2.0,
            y + height / 2.0 + 7.0 * scale,
            20.0 * scale,
            "bpmn:gateway-marker",
        )?;
    }
    if element.name.trim().is_empty() {
        return Ok(());
    }
    let label = Label {
        id: &element.id,
        text: &element.name,
        role: "bpmn:label",
        size: LABEL_SIZE * scale,
    };
    let outside = event || gateway || is_data(&element.kind);
    if let Some(rect) = shape.label.filter(|_| outside) {
        let (label_x, label_y) = map_point(rect.x, rect.y);
        return add_label_in_box(
            page,
            &label,
            Rect {
                x: label_x,
                y: label_y,
                width: rect.width * scale,
                height: rect.height * scale,
            },
        );
    }
    if outside {
        // Below the shape, as the editors put a name they give no box for,
        // but above a gateway, whose flows leave to the side and down.
        let lines = wrap_label(&element.name, 18, 3);
        let first_baseline = if gateway {
            y - 5.0 - (lines.len() - 1) as f64 * label.size * LINE_HEIGHT
        } else {
            y + height + label.size * 1.2
        };
        return add_lines(
            page,
            &label,
            &lines,
            x + width / 2.0,
            first_baseline,
            TextAnchor::Middle,
        );
    }
    if container {
        return add_band_label(
            page,
            &label,
            shape,
            Rect {
                x,
                y,
                width,
                height,
            },
            scale,
        );
    }
    let units = (width / (label.size * 0.55)).floor() as usize;
    if element.kind == "textAnnotation" {
        let lines = wrap_label(&element.name, units.max(4), MAX_LABEL_LINES);
        return add_lines(
            page,
            &label,
            &lines,
            x + label.size * 0.5,
            y + label.size * 1.3,
            TextAnchor::Start,
        );
    }
    let room = ((height / (label.size * LINE_HEIGHT)).floor() as usize).clamp(1, MAX_LABEL_LINES);
    let expanded = is_expanded(element, shape.rect.height);
    let lines = wrap_label(&element.name, units.clamp(4, 200), room);
    // An expanded subprocess has its steps in the middle and its name on top.
    let first = if expanded || element.kind == "group" {
        y + label.size * 1.4
    } else {
        y + height / 2.0 - (lines.len() - 1) as f64 * label.size * LINE_HEIGHT / 2.0
            + label.size * 0.35
    };
    add_lines(
        page,
        &label,
        &lines,
        x + width / 2.0,
        first,
        TextAnchor::Middle,
    )
}

const LINE_HEIGHT: f64 = 1.2;

struct Label<'a> {
    id: &'a str,
    text: &'a str,
    role: &'a str,
    size: f64,
}

fn is_data(kind: &str) -> bool {
    matches!(
        kind,
        "dataObject"
            | "dataObjectReference"
            | "dataInput"
            | "dataOutput"
            | "dataStore"
            | "dataStoreReference"
    )
}

/// Writes a name centred in the box the file reserves for it.
fn add_label_in_box(page: &mut Page, label: &Label<'_>, rect: Rect) -> Result<()> {
    // The box is as wide as the text in the editor's font, so leave a little
    // room before breaking a line.
    let units = (rect.width * 1.15 / (label.size * 0.5)).ceil() as usize;
    let lines = wrap_label(label.text, units.max(4), MAX_LABEL_LINES);
    let height = lines.len() as f64 * label.size * LINE_HEIGHT;
    // More lines than the box holds start at its top and run on below.
    let first = rect.y + ((rect.height - height) / 2.0).max(0.0) + label.size;
    add_lines(
        page,
        label,
        &lines,
        rect.x + rect.width / 2.0,
        first,
        TextAnchor::Middle,
    )
}

/// Writes a pool's or lane's name along its left edge, bottom to top, or
/// across the top of a vertical one.
fn add_band_label(
    page: &mut Page,
    label: &Label<'_>,
    shape: &Shape,
    rect: Rect,
    scale: f64,
) -> Result<()> {
    let band = 30.0 * scale;
    let horizontal = shape
        .horizontal
        .unwrap_or(shape.rect.width >= shape.rect.height);
    let length = if horizontal { rect.height } else { rect.width };
    let units = ((length / (label.size * 0.55)).floor() as usize).max(4);
    let lines = wrap_label(label.text, units, 2);
    let offset =
        band / 2.0 + label.size * 0.35 - (lines.len() - 1) as f64 * label.size * LINE_HEIGHT / 2.0;
    if !horizontal {
        return add_lines(
            page,
            label,
            &lines,
            rect.x + rect.width / 2.0,
            rect.y + offset,
            TextAnchor::Middle,
        );
    }
    let first_node = page.nodes.len();
    add_lines(page, label, &lines, 0.0, offset, TextAnchor::Middle)?;
    // A quarter turn to the left around the middle of the left edge.
    let turn = [0.0, -1.0, 1.0, 0.0, rect.x, rect.y + rect.height / 2.0];
    for node in &mut page.nodes[first_node..] {
        if let Node::Text { transform, .. } = node {
            *transform = turn;
        }
    }
    Ok(())
}

fn add_lines(
    page: &mut Page,
    label: &Label<'_>,
    lines: &[String],
    x: f64,
    first_baseline: f64,
    anchor: TextAnchor,
) -> Result<()> {
    for (index, line) in lines.iter().enumerate() {
        add_anchored_text(
            page,
            label.id,
            line,
            x,
            first_baseline + index as f64 * label.size * LINE_HEIGHT,
            label.size,
            label.role,
            anchor,
        )?;
    }
    Ok(())
}

/// How an edge is drawn: its dashes, its end, and what its start carries.
struct EdgeStyle {
    role: &'static str,
    dash: Vec<f64>,
    arrow: Arrow,
    arrow_at_start: bool,
    circle_at_start: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arrow {
    None,
    Filled,
    /// A white triangle, as message flows end in.
    Hollow,
    /// Two strokes, as associations end in.
    Open,
}

fn edge_style(element: &ModelElement) -> Option<EdgeStyle> {
    let plain = |role, dash, arrow| EdgeStyle {
        role,
        dash,
        arrow,
        arrow_at_start: false,
        circle_at_start: false,
    };
    let dots = vec![1.5, 4.0];
    Some(match element.kind.as_str() {
        "sequenceFlow" => plain("sequence-flow", Vec::new(), Arrow::Filled),
        "messageFlow" => EdgeStyle {
            circle_at_start: true,
            ..plain("message-flow", vec![7.0, 4.0], Arrow::Hollow)
        },
        "association" => {
            let arrow = match element.direction.as_str() {
                "One" | "Both" => Arrow::Open,
                _ => Arrow::None,
            };
            EdgeStyle {
                arrow_at_start: element.direction == "Both",
                ..plain("association", dots, arrow)
            }
        }
        "dataInputAssociation" | "dataOutputAssociation" => {
            plain("data-association", dots, Arrow::Open)
        }
        "conversationLink" => plain("conversation-link", Vec::new(), Arrow::None),
        _ => return None,
    })
}

fn draw_edge(
    page: &mut Page,
    edge: &Edge,
    element: &ModelElement,
    style: &EdgeStyle,
    scale: f64,
    map_point: &impl Fn(f64, f64) -> (f64, f64),
) -> Result<()> {
    let points = edge
        .points
        .iter()
        .map(|point| map_point(point.x, point.y))
        .collect::<Vec<_>>();
    let mut d = format!("M {:.2} {:.2}", points[0].0, points[0].1);
    for point in points.iter().skip(1) {
        d.push_str(&format!(" L {:.2} {:.2}", point.0, point.1));
    }
    let color = "#64748B";
    let mut stroke = make_stroke(color, 1.4);
    stroke.dash_array.clone_from(&style.dash);
    push_node(
        page,
        Node::Path {
            id: format!("bpmn-flow-{}-{}", safe_id(&element.id), page.nodes.len()),
            d,
            fill_rule: "nonzero".into(),
            fill: Paint::None,
            stroke,
            transform: IDENTITY,
            clip_id: None,
            meta: source_meta(&element.id, &format!("bpmn:{}", style.role)),
        },
    )?;
    if let [.., previous, tip] = points.as_slice() {
        draw_arrow(page, element, style, *previous, *tip, scale)?;
    }
    if style.arrow_at_start && points.len() > 1 {
        draw_arrow(page, element, style, points[1], points[0], scale)?;
    }
    if style.circle_at_start {
        let radius = 4.0 * scale;
        push_node(
            page,
            Node::Path {
                id: format!(
                    "bpmn-flow-start-{}-{}",
                    safe_id(&element.id),
                    page.nodes.len()
                ),
                d: ellipse_path(
                    points[0].0 - radius,
                    points[0].1 - radius,
                    radius * 2.0,
                    radius * 2.0,
                ),
                fill_rule: "nonzero".into(),
                fill: Paint::solid("#FFFFFF"),
                stroke: make_stroke(color, 1.2),
                transform: IDENTITY,
                clip_id: None,
                meta: source_meta(&element.id, &format!("bpmn:{}-start", style.role)),
            },
        )?;
    }
    if element.name.trim().is_empty() {
        return Ok(());
    }
    let label = Label {
        id: &element.id,
        text: &element.name,
        role: "bpmn:flow-label",
        size: LABEL_SIZE * scale,
    };
    if let Some(rect) = edge.label {
        let (x, y) = map_point(rect.x, rect.y);
        return add_label_in_box(
            page,
            &label,
            Rect {
                x,
                y,
                width: rect.width * scale,
                height: rect.height * scale,
            },
        );
    }
    let ((x, y), down) = label_place(&points);
    let lines = wrap_label(&element.name, 24, 3);
    let rise = (lines.len() - 1) as f64 * label.size * LINE_HEIGHT;
    if down {
        let baseline = y + label.size * 0.35 - rise / 2.0;
        return add_lines(page, &label, &lines, x + 6.0, baseline, TextAnchor::Start);
    }
    add_lines(page, &label, &lines, x, y - rise - 5.0, TextAnchor::Middle)
}

/// The middle of the longest segment of a line, and whether that segment
/// runs down the page rather than across it.
fn label_place(points: &[(f64, f64)]) -> ((f64, f64), bool) {
    let length = |pair: &[(f64, f64)]| (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
    points
        .windows(2)
        .max_by(|left, right| length(left).total_cmp(&length(right)))
        .map_or((points[0], false), |pair| {
            (
                (
                    f64::midpoint(pair[0].0, pair[1].0),
                    f64::midpoint(pair[0].1, pair[1].1),
                ),
                (pair[1].1 - pair[0].1).abs() > (pair[1].0 - pair[0].0).abs(),
            )
        })
}

fn draw_arrow(
    page: &mut Page,
    element: &ModelElement,
    style: &EdgeStyle,
    previous: (f64, f64),
    tip: (f64, f64),
    scale: f64,
) -> Result<()> {
    if style.arrow == Arrow::None {
        return Ok(());
    }
    let color = "#64748B";
    let dx = tip.0 - previous.0;
    let dy = tip.1 - previous.1;
    let length = dx.hypot(dy).max(0.001);
    let ux = dx / length;
    let uy = dy / length;
    let arrow_length = 9.0 * scale;
    let half_width = 4.0 * scale;
    let base_x = tip.0 - ux * arrow_length;
    let base_y = tip.1 - uy * arrow_length;
    let left = (base_x - uy * half_width, base_y + ux * half_width);
    let right = (base_x + uy * half_width, base_y - ux * half_width);
    let open = style.arrow == Arrow::Open;
    push_node(
        page,
        Node::Path {
            id: format!(
                "bpmn-flow-arrow-{}-{}",
                safe_id(&element.id),
                page.nodes.len()
            ),
            d: if open {
                format!(
                    "M {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2}",
                    left.0, left.1, tip.0, tip.1, right.0, right.1
                )
            } else {
                format!(
                    "M {:.2} {:.2} L {:.2} {:.2} L {:.2} {:.2} Z",
                    tip.0, tip.1, left.0, left.1, right.0, right.1
                )
            },
            fill_rule: "nonzero".into(),
            fill: match style.arrow {
                Arrow::Filled => Paint::solid(color),
                Arrow::Hollow => Paint::solid("#FFFFFF"),
                Arrow::Open | Arrow::None => Paint::None,
            },
            stroke: if style.arrow == Arrow::Filled {
                Stroke::default()
            } else {
                make_stroke(color, 1.2)
            },
            transform: IDENTITY,
            clip_id: None,
            meta: source_meta(&element.id, &format!("bpmn:{}-arrow", style.role)),
        },
    )
}

/// A sheet with its top right corner folded over.
/// The icon that tells what an event waits for or sends, in a square of
/// twice `radius` around the centre.
fn event_icon_path(definition: &str, x: f64, y: f64, radius: f64) -> String {
    let points = |points: &[(f64, f64)], close: bool| {
        let mut path = String::new();
        for (index, (dx, dy)) in points.iter().enumerate() {
            path.push_str(&format!(
                "{} {:.2} {:.2} ",
                if index == 0 { "M" } else { "L" },
                x + dx * radius,
                y + dy * radius
            ));
        }
        path.push_str(if close { "Z " } else { "" });
        path
    };
    let circle = |share: f64| {
        let radius = radius * share;
        ellipse_path(x - radius, y - radius, radius * 2.0, radius * 2.0)
    };
    let path = match definition {
        "messageEventDefinition" => {
            points(&[(-1.0, -0.7), (1.0, -0.7), (1.0, 0.7), (-1.0, 0.7)], true)
                + &points(&[(-1.0, -0.7), (0.0, 0.1), (1.0, -0.7)], false)
        }
        "timerEventDefinition" => {
            format!(
                "{} {}",
                circle(1.0),
                points(&[(0.0, -0.7), (0.0, 0.0), (0.5, 0.25)], false)
            )
        }
        "signalEventDefinition" => points(&[(0.0, -1.0), (1.0, 0.75), (-1.0, 0.75)], true),
        "errorEventDefinition" => points(
            &[
                (-0.9, 0.9),
                (-0.35, -0.8),
                (0.3, 0.1),
                (0.9, -0.9),
                (0.4, 0.8),
                (-0.25, -0.05),
            ],
            true,
        ),
        "escalationEventDefinition" => {
            points(&[(0.0, -1.0), (0.8, 0.9), (0.0, 0.1), (-0.8, 0.9)], true)
        }
        "conditionalEventDefinition" => {
            let mut path = points(&[(-0.8, -1.0), (0.8, -1.0), (0.8, 1.0), (-0.8, 1.0)], true);
            for row in [-0.5, 0.0, 0.5] {
                path += &points(&[(-0.5, row), (0.5, row)], false);
            }
            path
        }
        "linkEventDefinition" => points(
            &[
                (-1.0, -0.4),
                (0.2, -0.4),
                (0.2, -0.9),
                (1.0, 0.0),
                (0.2, 0.9),
                (0.2, 0.4),
                (-1.0, 0.4),
            ],
            true,
        ),
        "compensateEventDefinition" => {
            points(&[(-1.0, 0.0), (0.0, -0.8), (0.0, 0.8)], true)
                + &points(&[(0.0, 0.0), (1.0, -0.8), (1.0, 0.8)], true)
        }
        "cancelEventDefinition" => {
            points(&[(-0.8, -0.8), (0.8, 0.8)], false) + &points(&[(0.8, -0.8), (-0.8, 0.8)], false)
        }
        "terminateEventDefinition" => circle(1.0),
        // More than one definition.
        _ => points(
            &[
                (0.0, -1.0),
                (0.95, -0.31),
                (0.59, 0.81),
                (-0.59, 0.81),
                (-0.95, -0.31),
            ],
            true,
        ),
    };
    path.trim_end().to_owned()
}

fn data_object_path(x: f64, y: f64, width: f64, height: f64) -> String {
    let fold = width.min(height) * 0.3;
    format!(
        "M {:.2} {:.2} H {:.2} L {:.2} {:.2} V {:.2} H {:.2} Z M {:.2} {:.2} V {:.2} H {:.2}",
        x,
        y,
        x + width - fold,
        x + width,
        y + fold,
        y + height,
        x,
        x + width - fold,
        y,
        y + fold,
        x + width
    )
}

/// A cylinder.
fn data_store_path(x: f64, y: f64, width: f64, height: f64) -> String {
    let (rx, ry) = (width / 2.0, (height * 0.12).min(width / 4.0));
    format!(
        "M {:.2} {:.2} A {rx:.2} {ry:.2} 0 0 1 {:.2} {:.2} V {:.2} A {rx:.2} {ry:.2} 0 0 1 {:.2} {:.2} Z M {:.2} {:.2} A {rx:.2} {ry:.2} 0 0 0 {:.2} {:.2}",
        x,
        y + ry,
        x + width,
        y + ry,
        y + height - ry,
        x,
        y + height - ry,
        x,
        y + ry,
        x + width,
        y + ry
    )
}

fn rounded_rect_path(x: f64, y: f64, width: f64, height: f64, radius: f64) -> String {
    let r = radius.min(width / 2.0).min(height / 2.0);
    format!(
        "M {:.2} {:.2} H {:.2} Q {:.2} {:.2} {:.2} {:.2} V {:.2} Q {:.2} {:.2} {:.2} {:.2} H {:.2} Q {:.2} {:.2} {:.2} {:.2} V {:.2} Q {:.2} {:.2} {:.2} {:.2} Z",
        x + r,
        y,
        x + width - r,
        x + width,
        y,
        x + width,
        y + r,
        y + height - r,
        x + width,
        y + height,
        x + width - r,
        y + height,
        x + r,
        x,
        y + height,
        x,
        y + height - r,
        y + r,
        x,
        y,
        x + r,
        y
    )
}

fn ellipse_path(x: f64, y: f64, width: f64, height: f64) -> String {
    let rx = width / 2.0;
    let ry = height / 2.0;
    let cx = x + rx;
    let cy = y + ry;
    let k = 0.552_284_749_8;
    format!(
        "M {:.2} {:.2} C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} Z",
        cx + rx,
        cy,
        cx + rx,
        cy + k * ry,
        cx + k * rx,
        cy + ry,
        cx,
        cy + ry,
        cx - k * rx,
        cy + ry,
        cx - rx,
        cy + k * ry,
        cx - rx,
        cy,
        cx - rx,
        cy - k * ry,
        cx - k * rx,
        cy - ry,
        cx,
        cy - ry,
        cx + k * rx,
        cy - ry,
        cx + rx,
        cy - k * ry,
        cx + rx,
        cy
    )
}

fn make_stroke(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        miter_limit: 4.0,
        ..Stroke::default()
    }
}

fn source_meta(id: &str, role: &str) -> SourceMeta {
    SourceMeta {
        kind: "bpmn".into(),
        source_id: id.into(),
        semantic_role: role.into(),
        ..SourceMeta::default()
    }
}

fn add_text(
    page: &mut Page,
    source_id: &str,
    text: &str,
    x: f64,
    y: f64,
    font_size: f64,
    role: &str,
) -> Result<()> {
    add_anchored_text(
        page,
        source_id,
        text,
        x,
        y,
        font_size,
        role,
        TextAnchor::Middle,
    )
}

#[allow(clippy::too_many_arguments)]
fn add_anchored_text(
    page: &mut Page,
    source_id: &str,
    text: &str,
    x: f64,
    y: f64,
    font_size: f64,
    role: &str,
    anchor: TextAnchor,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    push_node(
        page,
        Node::Text {
            id: format!("bpmn-text-{}-{}", safe_id(source_id), page.nodes.len()),
            x,
            y,
            runs: vec![TextRun {
                text: text.to_owned(),
                font_size,
                fill: Paint::solid("#1E293B"),
                ..TextRun::default()
            }],
            anchor,
            transform: IDENTITY,
            opacity: 1.0,
            stroke: Stroke::default(),
            clip_id: None,
            meta: source_meta(source_id, role),
        },
    )
}

fn push_node(page: &mut Page, node: Node) -> Result<()> {
    if page.nodes.len() >= MAX_RENDERED_NODES {
        return Err(Error::LimitExceeded(format!(
            "BPMN page exceeds {MAX_RENDERED_NODES} rendered nodes"
        )));
    }
    page.nodes.push(node);
    Ok(())
}

/// Breaks a name into at most `max_lines` lines of `max_units`, where a
/// Japanese or Chinese character counts as two units. Such text has no spaces
/// and may be broken between any two characters.
fn wrap_label(label: &str, max_units: usize, max_lines: usize) -> Vec<String> {
    let max_units = max_units.max(2);
    let mut lines = vec![String::new()];
    let mut used = 0usize;
    let mut cut = false;
    'words: for word in label.split_whitespace() {
        let units = word.chars().map(character_units).sum::<usize>();
        let separator = usize::from(used > 0);
        if used + separator + units > max_units && used > 0 && !word.chars().any(is_wide) {
            if lines.len() == max_lines {
                cut = true;
                break;
            }
            lines.push(String::new());
            used = 0;
        } else if separator == 1 && used < max_units {
            lines.last_mut().expect("starts with a line").push(' ');
            used += 1;
        }
        for character in word.chars() {
            let width = character_units(character);
            if used + width > max_units {
                // One unbroken word of thousands of characters takes
                // renderers tens of seconds to lay out, and overflows the
                // shape anyway.
                if !word.chars().any(is_wide) || lines.len() == max_lines {
                    cut = true;
                    break 'words;
                }
                lines.push(String::new());
                used = 0;
            }
            lines
                .last_mut()
                .expect("starts with a line")
                .push(character);
            used += width;
        }
    }
    let last = lines.last_mut().expect("starts with a line");
    if cut {
        if last.chars().map(character_units).sum::<usize>() >= max_units {
            last.pop();
        }
        last.push('\u{2026}');
    }
    for line in &mut lines {
        line.truncate(line.trim_end().len());
    }
    lines
}

fn is_wide(character: char) -> bool {
    text_advance_factor(character) >= 1.0
}

fn character_units(character: char) -> usize {
    if is_wide(character) { 2 } else { 1 }
}

fn safe_id(value: &str) -> String {
    let mut output = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if output.is_empty() {
        output.push('x');
    }
    output
}

fn warn_once(warnings: &mut Vec<String>, warning: String) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_bpmn_20_definitions_roots() {
        let bpmn = format!("<definitions xmlns=\"{BPMN_MODEL_NS}\"/>");
        assert!(looks_like_prefix(bpmn.as_bytes()));
        assert!(!looks_like_prefix(b"<definitions/>"));
    }

    #[test]
    fn wraps_labels_without_losing_words() {
        let lines = wrap_label("Review and approve request", 12, 3);
        assert_eq!(lines, ["Review and", "approve", "request"]);
    }

    #[test]
    fn breaks_text_without_spaces_and_marks_what_does_not_fit() {
        assert_eq!(
            wrap_label("請求書を受け取る", 8, 3),
            ["請求書を", "受け取る"]
        );
        assert_eq!(wrap_label("請求書を受け取る", 8, 1), ["請求書\u{2026}"]);
        assert_eq!(wrap_label("One two three", 5, 1), ["One\u{2026}"]);
        assert_eq!(wrap_label("Unbreakable", 6, 2), ["Unbre\u{2026}"]);
    }
}
