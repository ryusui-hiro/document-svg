//! A result drawn back over the drawing it came from.

use std::fmt::Write;

use base64::Engine;

use super::evaluate::Trace;
use super::model::{Contract, Geometry, Point, TestResult, TraceRecord, Verdict, YAxis};
use crate::error::{Error, Result};

/// The id of the group the result is drawn in.
pub const OVERLAY_GROUP_ID: &str = "docsvg-simtest";

pub(crate) struct Root {
    pub(crate) width: Option<String>,
    pub(crate) height: Option<String>,
    pub(crate) view_box: Option<[f64; 4]>,
    pub(crate) aspect: Option<String>,
}

pub(crate) fn read_root(svg: &[u8]) -> Result<Root> {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut reader = Reader::from_reader(svg);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => {
                if start.local_name().as_ref() != b"svg" {
                    return Err(Error::InvalidInput("the root element is not <svg>".into()));
                }
                let mut root = Root {
                    width: None,
                    height: None,
                    view_box: None,
                    aspect: None,
                };
                for attribute in start.attributes().flatten() {
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|v| v.into_owned())
                        .unwrap_or_default();
                    match attribute.key.as_ref() {
                        b"width" => root.width = Some(value),
                        b"height" => root.height = Some(value),
                        b"preserveAspectRatio" => root.aspect = Some(value),
                        b"viewBox" => {
                            let numbers: Vec<f64> = value
                                .split(|c: char| c == ',' || c.is_whitespace())
                                .filter(|part| !part.is_empty())
                                .filter_map(|part| part.parse().ok())
                                .collect();
                            if let [x, y, w, h] = numbers[..]
                                && w > 0.0
                                && h > 0.0
                            {
                                root.view_box = Some([x, y, w, h]);
                            }
                        }
                        _ => {}
                    }
                }
                return Ok(root);
            }
            Event::Eof => return Err(Error::InvalidInput("the SVG has no root element".into())),
            _ => {}
        }
        buffer.clear();
    }
}

/// Draws the result over the drawing, as one SVG the size of the drawing:
/// the drawing's bytes embedded unchanged as a picture and, in the group
/// [`OVERLAY_GROUP_ID`] above it, every condition outlined in the colour of
/// its worst verdict (red fail, amber unknown, green pass, grey not
/// judged), the path the model took, where each event fired and where each
/// assertion's evidence is. Each mark carries `data-condition`,
/// `data-element-id` or `data-assertion` so a viewer can link it back.
///
/// # Errors
///
/// When the drawing is not SVG, or the contract has no scale to draw with.
pub fn overlay(
    contract: &Contract,
    result: &TestResult,
    trace: Option<&Trace>,
    svg: &[u8],
) -> Result<String> {
    crate::reverse::validate_svg_document(svg, 0)?;
    let root = read_root(svg)?;
    let scale = contract
        .frame
        .scale
        .filter(|s| s.is_finite() && *s > 0.0)
        .ok_or_else(|| Error::InvalidInput("the contract has no frame scale".into()))?;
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
    let y_axis = contract.frame.y_axis;
    let to_user = |[x, y]: Point| -> Point {
        match y_axis {
            YAxis::Down => [x / scale, y / scale],
            YAxis::Up => [x / scale, -y / scale],
        }
    };
    let n = |value: f64| number(value);
    let pair = |p: Point| {
        let [x, y] = to_user(p);
        format!("{},{}", n(x), n(y))
    };
    let stroke = vw.max(vh) / 400.0;
    let mark = stroke * 3.0;
    let font = stroke * 9.0;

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
        " data-contract-id=\"{}\" data-run-status=\"{}\">",
        escape(&contract.id),
        match result.run.status {
            super::model::RunStatus::Complete => "complete",
            super::model::RunStatus::Partial => "partial",
            super::model::RunStatus::Refused => "refused",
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
        "  <g id=\"{OVERLAY_GROUP_ID}\" fill=\"none\" stroke-width=\"{}\" font-family=\"sans-serif\" font-size=\"{}\">",
        n(stroke),
        n(font)
    );

    // Conditions, coloured by the worst verdict of the assertions that use
    // them.
    for condition in &contract.conditions {
        let Some(geometry) = &condition.geometry else {
            continue;
        };
        let verdicts: Vec<Verdict> = result
            .assertions
            .iter()
            .filter(|a| {
                a.evidence
                    .sources
                    .iter()
                    .any(|s| s.condition == condition.id)
            })
            .map(|a| a.verdict)
            .collect();
        let (color, verdict) = if verdicts.contains(&Verdict::Fail) {
            ("#cf222e", "fail")
        } else if verdicts.contains(&Verdict::Unknown) {
            ("#bf8700", "unknown")
        } else if verdicts.contains(&Verdict::Pass) {
            ("#1a7f37", "pass")
        } else {
            ("#8c959f", "not-judged")
        };
        let _ = write!(
            out,
            "    <g data-condition=\"{}\" data-element-id=\"{}\" data-verdict=\"{verdict}\" stroke=\"{color}\" stroke-dasharray=\"{} {}\">",
            escape(&condition.id),
            escape(&condition.source.element_id),
            n(stroke * 4.0),
            n(stroke * 2.0)
        );
        match geometry {
            Geometry::Polygon { points } => {
                let _ = write!(
                    out,
                    "<polygon points=\"{}\"/>",
                    points
                        .iter()
                        .map(|p| pair(*p))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            Geometry::Polyline { points } => {
                let _ = write!(
                    out,
                    "<polyline points=\"{}\"/>",
                    points
                        .iter()
                        .map(|p| pair(*p))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            Geometry::Point { point } => {
                let [x, y] = to_user(*point);
                let _ = write!(
                    out,
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                    n(x),
                    n(y),
                    n(mark * 2.0)
                );
            }
        }
        out.push_str("</g>\n");
    }

    // The path taken.
    if let Some(trace) = trace {
        let points: Vec<String> = trace
            .records
            .iter()
            .filter_map(|record| match record {
                TraceRecord::Sample { pose, .. } => Some(pair([pose.x, pose.y])),
                _ => None,
            })
            .collect();
        if !points.is_empty() {
            let _ = writeln!(
                out,
                "    <polyline data-run-id=\"{}\" stroke=\"#0969da\" points=\"{}\"/>",
                escape(&trace.header.run_id),
                points.join(" ")
            );
        }
    }

    // Events.
    for event in &result.events {
        if !(event.position[0].is_finite() && event.position[1].is_finite()) {
            continue;
        }
        let [x, y] = to_user(event.position);
        let _ = writeln!(
            out,
            "    <g data-event=\"{}\" data-t=\"{}\"><path d=\"M{} {}L{} {}L{} {}L{} {}Z\" fill=\"#8250df\" stroke=\"none\"/><text x=\"{}\" y=\"{}\" fill=\"#8250df\" stroke=\"none\">{} {} s</text></g>",
            escape(&event.event),
            n(event.t),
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
            escape(&event.event),
            n(event.t)
        );
    }

    // Evidence of each assertion.
    for assertion in &result.assertions {
        let Some(at) = &assertion.evidence.at else {
            continue;
        };
        let color = match assertion.verdict {
            Verdict::Pass => "#1a7f37",
            Verdict::Fail => "#cf222e",
            Verdict::Unknown => "#bf8700",
        };
        let verdict = match assertion.verdict {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Unknown => "unknown",
        };
        let [x, y] = to_user(at.position);
        let elements: Vec<&str> = assertion
            .evidence
            .sources
            .iter()
            .map(|s| s.element_id.as_str())
            .collect();
        let _ = writeln!(
            out,
            "    <g data-assertion=\"{}\" data-verdict=\"{verdict}\" data-element-id=\"{}\" data-t=\"{}\"><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{color}\" stroke=\"none\"/><text x=\"{}\" y=\"{}\" fill=\"{color}\" stroke=\"#ffffff\" stroke-width=\"{}\" paint-order=\"stroke\">{}: {verdict}</text></g>",
            escape(&assertion.id),
            escape(&elements.join(" ")),
            n(at.t),
            n(x),
            n(y),
            n(mark),
            n(x + mark * 1.5),
            n(y + font),
            n(stroke),
            escape(&assertion.id)
        );
    }
    out.push_str("  </g>\n</svg>\n");
    Ok(out)
}

pub(crate) fn number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    if text == "-0" { "0".into() } else { text }
}

pub(crate) fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(' '),
            character if character < ' ' || matches!(character, '\u{fffe}' | '\u{ffff}') => {}
            character => escaped.push(character),
        }
    }
    escaped
}
