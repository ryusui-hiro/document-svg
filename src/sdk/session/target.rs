//! What a session's targets rest on: the display revision, the digest of a
//! command, selectors converted to page points, and whether a target
//! resolves to exactly one place.

use serde_json::Value;

use crate::sdk::SCHEMA_VERSION;
use crate::sdk::annotation::{
    Annotation, AnnotationSet, Body, Origin, Review, ReviewStatus, Target,
};
use crate::sdk::geometry::{
    CoordinateSpace, Point, Rect, apply as apply_matrix, space_to_page, view_to_page,
};
use crate::sdk::manifest::{DocumentManifest, ElementIndex, PageManifest, sha256_hex};
use crate::sdk::resolve::resolve;
use crate::sdk::selector::{
    Frame, PointSelector, PolygonSelector, PolylineSelector, QuadSelector, RectSelector, Selector,
};

use super::{
    Action, Actor, ActorKind, Command, DocumentSession, SessionDocument, TargetCheck, View,
};

/// The display revision of a document: `sha256:` and the hash of what a
/// selector can land on (source hash; each page's size, `viewBox`, SVG
/// matrix and text; each element's id, parent, type, role, box, quad, text,
/// text range and visibility, numbers to 0.001 pt). The converter's version
/// and options are not part of it.
///
/// # Errors
///
/// When a page of the manifest has no element index.
pub fn display_revision(
    manifest: &DocumentManifest,
    indexes: &[ElementIndex],
) -> Result<String, String> {
    let number = |value: f64| -> Value {
        let rounded = (value * 1000.0).round() / 1000.0 + 0.0;
        Value::String(format!("{rounded:.3}"))
    };
    let numbers = |values: &[f64]| -> Value { values.iter().map(|value| number(*value)).collect() };
    let mut pages = Vec::new();
    for page in &manifest.pages {
        let index = indexes
            .iter()
            .find(|index| index.page_id == page.page_id)
            .ok_or_else(|| format!("no element index for {}", page.page_id))?;
        let elements: Vec<Value> = index
            .elements
            .iter()
            .map(|element| {
                Value::Array(vec![
                    Value::String(element.element_id.clone()),
                    element.parent_id.clone().map_or(Value::Null, Value::String),
                    serde_json::to_value(element.node_type).unwrap_or(Value::Null),
                    Value::String(element.role.clone()),
                    element
                        .bbox
                        .map_or(Value::Null, |b| numbers(&[b.x, b.y, b.width, b.height])),
                    element.quad.map_or(Value::Null, |quad| {
                        numbers(&quad.iter().flatten().copied().collect::<Vec<_>>())
                    }),
                    element.text.clone().map_or(Value::Null, Value::String),
                    element.text_range.map_or(Value::Null, |[start, end]| {
                        Value::Array(vec![start.into(), end.into()])
                    }),
                    Value::Bool(element.visible),
                ])
            })
            .collect();
        pages.push(Value::Array(vec![
            Value::String(page.page_id.clone()),
            numbers(&[page.width, page.height]),
            numbers(&page.view_box),
            numbers(&page.transforms.svg_user_to_page),
            Value::String(index.text.clone()),
            Value::Bool(index.truncated),
            Value::Array(elements),
        ]));
    }
    let layout = Value::Array(vec![
        Value::String("document-svg/display/1".into()),
        Value::String(manifest.source_sha256.clone()),
        Value::Array(pages),
    ]);
    let text = serde_json::to_string(&layout).map_err(|error| error.to_string())?;
    Ok(format!("sha256:{}", sha256_hex(text.as_bytes())))
}

/// Canonical JSON: object keys sorted, no spaces.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical(&map[key])
                    )
                })
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `sha256:` of a command as canonical JSON: two commands with the same
/// content have the same digest whatever the order of their keys.
#[must_use]
pub fn command_digest(command: &Command) -> String {
    let value = serde_json::to_value(command).unwrap_or(Value::Null);
    format!("sha256:{}", sha256_hex(canonical(&value).as_bytes()))
}

/// `propose` commands that put every annotation of `set` into `session`'s
/// review queue, one per annotation, against the session's current
/// annotation revision and display, sent by the rule `actor`. Request ids
/// are `<request_prefix>-r<revision>-<annotation id>`. A host applies them
/// in order (`docsvg session replay`); a person then approves or rejects
/// each one. Proposals never overwrite what a person made or decided.
///
/// # Errors
///
/// When the session is for another document, revision or rendition than
/// `set`.
pub fn propose_commands(
    set: &AnnotationSet,
    session: &DocumentSession,
    actor: &str,
    request_prefix: &str,
) -> Result<Vec<Command>, String> {
    let set_source = set.source_sha256.as_deref().unwrap_or("");
    let set_rendition = set.rendition_id.as_deref().unwrap_or("");
    if session.source.document_id != set.document_id
        || session.source.source_sha256 != set_source
        || session.display.rendition_id != set_rendition
    {
        return Err(format!(
            "the session is for {} at {} (rendition {}), the annotations for {} at {} (rendition {})",
            session.source.document_id,
            session.source.source_sha256,
            session.display.rendition_id,
            set.document_id,
            set_source,
            set_rendition
        ));
    }
    let revision = session.annotations.revision;
    Ok(set
        .annotations
        .iter()
        .enumerate()
        .map(|(position, annotation)| Command {
            schema_version: SCHEMA_VERSION.into(),
            request_id: format!("{request_prefix}-r{revision}-{}", annotation.id),
            session_id: session.session_id.clone(),
            document_id: session.source.document_id.clone(),
            expected_revision: Some(revision + position as u64),
            expected_display_revision: Some(session.display.display_revision.clone()),
            actor: Some(Actor {
                id: actor.into(),
                kind: ActorKind::Rule,
            }),
            at: None,
            action: Action::Propose {
                annotation: annotation.clone(),
            },
        })
        .collect())
}

/// Milliseconds since 1970 of an RFC 3339 time.
pub(super) fn instant(text: &str, what: &str) -> Result<i64, String> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.timestamp_millis())
        .map_err(|error| format!("{what} {text:?} is not an RFC 3339 time: {error}"))
}

fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0 + 0.0
}

fn round_point(point: Point) -> Point {
    [round(point[0]), round(point[1])]
}

/// `selector` in page points, when it is written in pixels, 0..1 or SVG
/// user units; other selectors as they are. Numbers to 0.001 pt, so the
/// same place taken at any zoom is the same selector.
pub(super) fn to_page_points(selector: &Selector, page: &PageManifest) -> Result<Selector, String> {
    let Some(frame) = selector.frame() else {
        return Ok(selector.clone());
    };
    if matches!(
        frame.space,
        CoordinateSpace::PagePt | CoordinateSpace::Source
    ) {
        return Ok(selector.clone());
    }
    let matrix = space_to_page(page, frame.space, frame.viewport.as_ref())?;
    let map = |point: Point| round_point(apply_matrix(matrix, point));
    let maps = |points: &[Point]| points.iter().map(|point| map(*point)).collect::<Vec<_>>();
    Ok(match selector {
        Selector::Rect(rect) => {
            let corners = [
                map([rect.x, rect.y]),
                map([rect.x + rect.width, rect.y]),
                map([rect.x + rect.width, rect.y + rect.height]),
                map([rect.x, rect.y + rect.height]),
            ];
            if matrix[1] == 0.0 && matrix[2] == 0.0 {
                rect_selector(Rect::around(&corners).unwrap_or(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                }))
            } else {
                Selector::Quad(QuadSelector {
                    frame: Frame::page(),
                    points: corners,
                })
            }
        }
        Selector::Point(point) => {
            let [x, y] = map([point.x, point.y]);
            Selector::Point(PointSelector {
                frame: Frame::page(),
                x,
                y,
            })
        }
        Selector::Polygon(polygon) => Selector::Polygon(PolygonSelector {
            frame: Frame::page(),
            points: maps(&polygon.points),
        }),
        Selector::Polyline(polyline) => Selector::Polyline(PolylineSelector {
            frame: Frame::page(),
            points: maps(&polyline.points),
        }),
        Selector::Quad(quad) => Selector::Quad(QuadSelector {
            frame: Frame::page(),
            points: [
                map(quad.points[0]),
                map(quad.points[1]),
                map(quad.points[2]),
                map(quad.points[3]),
            ],
        }),
        other => other.clone(),
    })
}

fn rect_selector(rect: Rect) -> Selector {
    Selector::Rect(RectSelector {
        frame: Frame::page(),
        x: round(rect.x),
        y: round(rect.y),
        width: round(rect.width),
        height: round(rect.height),
    })
}

/// The selector for a region drawn in device pixels of `view` on a page of
/// `width` x `height` points.
///
/// # Errors
///
/// When the view has no usable viewport or turn, or there are no points.
pub fn region_selector(
    width: f64,
    height: f64,
    view: &View,
    points: &[Point],
) -> Result<Selector, String> {
    let viewport = view
        .viewport
        .as_ref()
        .ok_or("a region needs a view with a viewport")?;
    let matrix = view_to_page(width, height, viewport, view.rotation)?;
    let points: Vec<Point> = points
        .iter()
        .map(|point| round_point(apply_matrix(matrix, *point)))
        .collect();
    if points.iter().flatten().any(|value| !value.is_finite()) {
        return Err("a region's points must be finite numbers".into());
    }
    match points.as_slice() {
        [] => Err("a region needs at least one point".into()),
        [point] => Ok(Selector::Point(PointSelector {
            frame: Frame::page(),
            x: point[0],
            y: point[1],
        })),
        [a, b] => Ok(rect_selector(Rect::from_corners(a[0], a[1], b[0], b[1]))),
        _ => Ok(Selector::Polygon(PolygonSelector {
            frame: Frame::page(),
            points,
        })),
    }
}

/// An annotation that only carries `selectors`, to resolve a selection.
pub(super) fn probe(document_id: &str, page_id: &str, selectors: Vec<Selector>) -> Annotation {
    Annotation {
        schema_version: SCHEMA_VERSION.into(),
        id: "selection".into(),
        target: Target {
            document_id: document_id.into(),
            source_sha256: None,
            rendition_id: None,
            page_id: page_id.into(),
            selectors,
        },
        body: Body::default(),
        origin: Origin::manual("session"),
        review: Review {
            status: ReviewStatus::Proposed,
            requires_review: false,
            history: Vec::new(),
        },
        revision: 1,
        created: None,
        modified: None,
        conflicts_with: Vec::new(),
        reanchored: None,
    }
}

/// Where `annotation` resolves on `document`.
#[must_use]
pub fn check_target(annotation: &Annotation, document: &SessionDocument) -> TargetCheck {
    let resolution = resolve(annotation, &document.manifest, &document.indexes);
    let text: Vec<String> = document
        .indexes
        .iter()
        .find(|index| index.page_id == annotation.target.page_id)
        .map(|index| {
            index
                .elements
                .iter()
                .filter(|element| resolution.element_ids.contains(&element.element_id))
                .filter_map(|element| element.text.clone())
                .collect()
        })
        .unwrap_or_default();
    TargetCheck {
        display_revision: document.display_revision.clone(),
        status: resolution.status,
        bbox: resolution.bbox,
        element_ids: resolution.element_ids,
        text: (!text.is_empty()).then(|| text.join(" ")),
        notes: resolution.notes,
    }
}
