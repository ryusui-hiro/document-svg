//! The drawing with its elements highlighted by the firmware activity the
//! index links to them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use base64::Engine;

use super::model::{LinkStatus, Query, QueryOptions, TraceIndex};
use super::query::{check_index, query};
use crate::error::{Error, Result};
use crate::simtest::overlay::{escape, number, read_root};

/// The id of the group the activity is drawn in.
pub const OVERLAY_GROUP_ID: &str = "docsvg-fwtrace";

/// Choices for [`overlay`].
#[derive(Clone, Debug, Default)]
pub struct OverlayOptions {
    /// Highlight only what this query finds (such as the elements a
    /// function ran for); everything else is left undrawn.
    pub highlight: Option<Query>,
}

#[derive(Default)]
struct Activity {
    confirmed: u64,
    probable: u64,
    ambiguous: u64,
    operations: BTreeSet<String>,
}

impl Activity {
    fn status(&self) -> &'static str {
        if self.confirmed > 0 {
            "confirmed"
        } else if self.probable > 0 {
            "probable"
        } else if self.ambiguous > 0 {
            "ambiguous"
        } else {
            "no-trace"
        }
    }
}

fn style(status: &str, stroke: f64) -> (String, f64) {
    let n = number;
    match status {
        "confirmed" => ("stroke=\"#0969da\"".into(), stroke * 2.0),
        "probable" => (
            format!(
                "stroke=\"#1a7f37\" stroke-dasharray=\"{} {}\"",
                n(stroke * 4.0),
                n(stroke * 2.0)
            ),
            stroke * 1.5,
        ),
        "ambiguous" => (
            format!(
                "stroke=\"#bf8700\" stroke-dasharray=\"{} {}\"",
                n(stroke),
                n(stroke * 2.0)
            ),
            stroke * 1.5,
        ),
        _ => (
            format!(
                "stroke=\"#8c959f\" stroke-dasharray=\"{} {}\"",
                n(stroke * 2.0),
                n(stroke * 2.0)
            ),
            stroke,
        ),
    }
}

fn length(points: &[[f64; 2]], closed: bool) -> Vec<f64> {
    let mut cumulative = vec![0.0];
    let count = if closed {
        points.len()
    } else {
        points.len().saturating_sub(1)
    };
    for i in 0..count {
        let [ax, ay] = points[i];
        let [bx, by] = points[(i + 1) % points.len()];
        let last = *cumulative.last().unwrap_or(&0.0);
        cumulative.push(last + (bx - ax).hypot(by - ay));
    }
    cumulative
}

/// The part of a contour from fraction `from` to `to` of its length.
fn sub_path(points: &[[f64; 2]], closed: bool, from: f64, to: f64) -> Vec<[f64; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let cumulative = length(points, closed);
    let total = *cumulative.last().unwrap_or(&0.0);
    if total <= 0.0 {
        return vec![points[0]];
    }
    let (from, to) = (from.clamp(0.0, 1.0) * total, to.clamp(0.0, 1.0) * total);
    let at = |distance: f64| -> [f64; 2] {
        for i in 0..cumulative.len() - 1 {
            if distance <= cumulative[i + 1] || i + 2 == cumulative.len() {
                let span = cumulative[i + 1] - cumulative[i];
                let f = if span > 0.0 {
                    ((distance - cumulative[i]) / span).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let [ax, ay] = points[i];
                let [bx, by] = points[(i + 1) % points.len()];
                return [ax + (bx - ax) * f, ay + (by - ay) * f];
            }
        }
        points[0]
    };
    let mut out = vec![at(from)];
    for (i, distance) in cumulative.iter().enumerate().skip(1) {
        if *distance > from && *distance < to {
            out.push(points[i % points.len()]);
        }
    }
    out.push(at(to));
    out
}

/// Draws the drawing, embedded unchanged as a picture, with the group
/// [`OVERLAY_GROUP_ID`] above it: each element the action log names
/// outlined by the strongest link to firmware activity (blue confirmed by
/// an exact id, green dashed probable by time, amber dotted ambiguous, grey
/// dashed no trace), the part of its path each operation covered, and
/// events placed by their fraction along the element's path. Events with
/// only a position in the machine frame are not drawn: the index holds no
/// transform to the drawing. Every mark carries `data-element-id`,
/// `data-operation-id`, `data-link-status` or `data-event`, and the
/// instruction counts.
///
/// # Errors
///
/// When the drawing is not SVG, or is another revision than the index's.
#[allow(clippy::too_many_lines)]
pub fn overlay(index: &TraceIndex, svg: &[u8], options: &OverlayOptions) -> Result<String> {
    let refusals = check_index(index, Some(svg), None);
    if !refusals.is_empty() {
        return Err(Error::InvalidInput(
            refusals
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        ));
    }
    crate::reverse::validate_svg_document(svg, 0)?;
    let root = read_root(svg)?;
    let outline = crate::fabrication::svg_outline(svg, None)?;
    let [vx, vy, vw, vh] = match root.view_box {
        Some(view_box) => view_box,
        None => {
            let options = resvg::usvg::Options::default();
            let tree = resvg::usvg::Tree::from_data(svg, &options)
                .map_err(|problem| Error::InvalidInput(format!("SVG parse failed: {problem}")))?;
            let size = tree.size();
            [0.0, 0.0, f64::from(size.width()), f64::from(size.height())]
        }
    };
    let n = number;
    let stroke = vw.max(vh) / 400.0;
    let mark = stroke * 3.0;
    let font = stroke * 9.0;

    // What to draw.
    let selection = options
        .highlight
        .as_ref()
        .map(|q| query(index, q, &QueryOptions::default()));
    let spans: BTreeMap<&str, u64> = index
        .spans
        .iter()
        .map(|span| (span.id.as_str(), span.instructions))
        .collect();
    let links: Vec<_> = match &selection {
        Some(result) => result.links.iter().collect(),
        None => index.links.iter().collect(),
    };
    let mut activity: BTreeMap<String, Activity> = BTreeMap::new();
    let mut op_activity: BTreeMap<&str, (LinkStatus, u64)> = BTreeMap::new();
    for element in &index.elements {
        if selection
            .as_ref()
            .is_some_and(|r| !r.elements.contains(&element.element_id))
        {
            continue;
        }
        activity.entry(element.element_id.clone()).or_default();
    }
    for link in links {
        let count = spans.get(link.span_id.as_str()).copied().unwrap_or(0);
        let entry = op_activity
            .entry(link.operation_id.as_str())
            .or_insert((link.status, 0));
        entry.0 = entry.0.min(link.status);
        entry.1 += count;
        let Some(element) = &link.element_id else {
            continue;
        };
        let Some(record) = activity.get_mut(element) else {
            continue;
        };
        record.operations.insert(link.operation_id.clone());
        match link.status {
            LinkStatus::Confirmed => record.confirmed += count,
            LinkStatus::Probable => record.probable += count,
            LinkStatus::Ambiguous => record.ambiguous += count,
        }
    }

    let mut out = String::new();
    let _ = write!(out, "<svg xmlns=\"http://www.w3.org/2000/svg\"");
    if let Some(width) = &root.width {
        let _ = write!(out, " width=\"{}\"", escape(width));
    }
    if let Some(height) = &root.height {
        let _ = write!(out, " height=\"{}\"", escape(height));
    }
    let _ = write!(out, " viewBox=\"{} {} {} {}\"", n(vx), n(vy), n(vw), n(vh));
    if let Some(aspect) = &root.aspect {
        let _ = write!(out, " preserveAspectRatio=\"{}\"", escape(aspect));
    }
    let _ = writeln!(
        out,
        " data-run-id=\"{}\" data-build-id=\"{}\" data-index-status=\"{}\">",
        escape(&index.run_id),
        escape(&index.firmware.build_id),
        match index.status {
            super::model::IndexStatus::Complete => "complete",
            super::model::IndexStatus::Partial => "partial",
            super::model::IndexStatus::Cancelled => "cancelled",
        }
    );
    let _ = writeln!(
        out,
        "  <image id=\"docsvg-source\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"data:image/svg+xml;base64,{}\"/>",
        n(vx),
        n(vy),
        n(vw),
        n(vh),
        base64::engine::general_purpose::STANDARD.encode(svg)
    );
    let _ = writeln!(
        out,
        "  <g id=\"{OVERLAY_GROUP_ID}\" fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\" font-family=\"sans-serif\" font-size=\"{}\">",
        n(font)
    );
    let mut undrawn_elements = Vec::new();
    for (element_id, record) in &activity {
        let contours: Vec<_> = outline
            .outline
            .contours
            .iter()
            .filter(|c| {
                c.source.element_id.as_deref() == Some(element_id.as_str())
                    || c.source.groups.iter().any(|g| g == element_id)
            })
            .collect();
        if contours.is_empty() {
            undrawn_elements.push(element_id.clone());
            continue;
        }
        let status = record.status();
        let (paint, width) = style(status, stroke);
        let _ = write!(
            out,
            "    <g data-element-id=\"{}\" data-link-status=\"{status}\" data-instructions-confirmed=\"{}\" data-instructions-probable=\"{}\" data-instructions-ambiguous=\"{}\" data-operations=\"{}\" {paint} stroke-width=\"{}\" stroke-opacity=\"0.6\">",
            escape(element_id),
            record.confirmed,
            record.probable,
            record.ambiguous,
            escape(
                &record
                    .operations
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            n(width)
        );
        for contour in &contours {
            let points = contour
                .points
                .iter()
                .map(|[x, y]| format!("{},{}", n(*x), n(*y)))
                .collect::<Vec<_>>()
                .join(" ");
            let tag = if contour.closed {
                "polygon"
            } else {
                "polyline"
            };
            let _ = write!(out, "<{tag} points=\"{points}\"/>");
        }
        out.push_str("</g>\n");
        // The part of the path each operation covered.
        let first = contours[0];
        for op in index
            .operations
            .iter()
            .filter(|op| op.element_id.as_deref() == Some(element_id.as_str()))
        {
            if selection.is_some() && !record.operations.contains(&op.operation_id) {
                continue;
            }
            let Some(path) = op.path else {
                continue;
            };
            let (link_status, count) = op_activity.get(op.operation_id.as_str()).map_or(
                ("no-trace", 0),
                |(status, count)| {
                    (
                        match status {
                            LinkStatus::Confirmed => "confirmed",
                            LinkStatus::Probable => "probable",
                            LinkStatus::Ambiguous => "ambiguous",
                        },
                        *count,
                    )
                },
            );
            let (paint, width) = style(link_status, stroke);
            let points = sub_path(&first.points, first.closed, path.from, path.to)
                .iter()
                .map(|[x, y]| format!("{},{}", n(*x), n(*y)))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(
                out,
                "    <polyline data-operation-id=\"{}\" data-element-id=\"{}\" data-link-status=\"{link_status}\" data-instructions=\"{count}\" {paint} stroke-width=\"{}\" points=\"{points}\"/>",
                escape(&op.operation_id),
                escape(element_id),
                n(width * 1.5)
            );
        }
    }
    // Events placed along their element's path.
    let mut undrawn_events = 0;
    for event in &index.events {
        let element = event.element_id.clone().or_else(|| {
            event
                .operation_id
                .as_ref()
                .and_then(|op| index.operation(op))
                .and_then(|op| op.element_id.clone())
        });
        let (Some(element), Some(at)) = (element, event.path_at) else {
            undrawn_events += 1;
            continue;
        };
        if !activity.contains_key(&element) {
            continue;
        }
        let Some(contour) = outline
            .outline
            .contours
            .iter()
            .find(|c| c.source.element_id.as_deref() == Some(element.as_str()))
        else {
            undrawn_events += 1;
            continue;
        };
        let point = sub_path(&contour.points, contour.closed, at, at)[0];
        let [x, y] = point;
        let _ = writeln!(
            out,
            "    <g data-event=\"{}\" data-element-id=\"{}\" data-operation-id=\"{}\" data-t=\"{}\" data-clock=\"{}\"><path d=\"M{} {}L{} {}L{} {}L{} {}Z\" fill=\"#cf222e\" stroke=\"none\"/><text x=\"{}\" y=\"{}\" fill=\"#cf222e\" stroke=\"#ffffff\" stroke-width=\"{}\" paint-order=\"stroke\">{}</text></g>",
            escape(&event.kind),
            escape(&element),
            escape(event.operation_id.as_deref().unwrap_or("")),
            n(event.time.from.unwrap_or(0.0)),
            escape(&event.time.clock),
            n(x),
            n(y - mark),
            n(x + mark),
            n(y),
            n(x),
            n(y + mark),
            n(x - mark),
            n(y),
            n(x + mark * 1.5),
            n(y - mark * 1.5),
            n(stroke),
            escape(&event.kind)
        );
    }
    if undrawn_events > 0 || !undrawn_elements.is_empty() {
        let _ = writeln!(
            out,
            "    <desc>{} events have no place along a drawn element (positions in frame {} are not drawn without a transform); elements not in the drawing: {}</desc>",
            undrawn_events,
            escape(&index.geometry.frame_id),
            escape(&undrawn_elements.join(" "))
        );
    }
    out.push_str("  </g>\n</svg>\n");
    Ok(out)
}
