//! Cases drawn back over the drawing: each case over the `docsvg simtest`
//! overlay of its run, and every case's outcome over the base scene.

use std::fmt::Write;

use super::generate::Prepared;
use super::model::{Case, CaseStatus, DatasetSummary, Falsification};
use super::vary::{anchor, start};
use crate::error::{Error, Result};
use crate::simtest::{Contract, Geometry, Point, TestResult, YAxis, overlay, read_trace};

/// The id of the group a case's changes are drawn in.
pub const CASE_GROUP_ID: &str = "docsvg-counterexample";
/// The id of the group the dataset's outcomes are drawn in.
pub const SUMMARY_GROUP_ID: &str = "docsvg-counterexample-summary";

struct Pen {
    scale: f64,
    y_axis: YAxis,
    stroke: f64,
    font: f64,
    origin: [f64; 2],
}

impl Pen {
    fn new(drawn: &str, contract: &Contract) -> Result<Self> {
        let scale = contract
            .frame
            .scale
            .filter(|s| s.is_finite() && *s > 0.0)
            .ok_or_else(|| Error::InvalidInput("the contract has no frame scale".into()))?;
        let view_box = drawn
            .split_once("viewBox=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(numbers, _)| {
                numbers
                    .split_whitespace()
                    .filter_map(|n| n.parse::<f64>().ok())
                    .collect::<Vec<_>>()
            })
            .filter(|numbers| numbers.len() == 4)
            .ok_or_else(|| Error::InvalidInput("the overlay has no viewBox".into()))?;
        let stroke = view_box[2].max(view_box[3]) / 400.0;
        Ok(Self {
            scale,
            y_axis: contract.frame.y_axis,
            stroke,
            font: stroke * 9.0,
            origin: [view_box[0], view_box[1]],
        })
    }

    fn user(&self, [x, y]: Point) -> Point {
        match self.y_axis {
            YAxis::Down => [x / self.scale, y / self.scale],
            YAxis::Up => [x / self.scale, -y / self.scale],
        }
    }

    fn pair(&self, point: Point) -> String {
        let [x, y] = self.user(point);
        format!("{},{}", number(x), number(y))
    }

    fn shape(&self, geometry: &Geometry) -> String {
        match geometry {
            Geometry::Polygon { points } => format!(
                "<polygon points=\"{}\"/>",
                points
                    .iter()
                    .map(|p| self.pair(*p))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Geometry::Polyline { points } => format!(
                "<polyline points=\"{}\"/>",
                points
                    .iter()
                    .map(|p| self.pair(*p))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            Geometry::Point { point } => {
                let [x, y] = self.user(*point);
                format!(
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>",
                    number(x),
                    number(y),
                    number(self.stroke * 6.0)
                )
            }
        }
    }

    fn text_line(&self, line: usize) -> Point {
        [
            self.origin[0] + self.font * 0.5,
            self.origin[1] + self.font * (1.2 + line as f64 * 1.2),
        ]
    }
}

fn colour(status: CaseStatus) -> &'static str {
    match status {
        CaseStatus::Pass => "#1a7f37",
        CaseStatus::Fail => "#cf222e",
        CaseStatus::Invalid => "#6e7781",
        CaseStatus::Excluded => "#8c959f",
        CaseStatus::Incomplete => "#bf8700",
    }
}

fn insert(drawn: &str, group: &str) -> Result<String> {
    let at = drawn
        .rfind("</svg>")
        .ok_or_else(|| Error::InvalidInput("the overlay has no end".into()))?;
    let mut out = String::with_capacity(drawn.len() + group.len());
    out.push_str(&drawn[..at]);
    out.push_str(group);
    out.push_str(&drawn[at..]);
    Ok(out)
}

fn describe(case: &Case) -> String {
    let varied: Vec<String> = case
        .values
        .iter()
        .filter(|v| v.varied || v.adopted.is_none())
        .map(|v| match v.adopted {
            Some(value) => format!(
                "{} = {} {} (base {})",
                v.parameter,
                number(value),
                v.unit,
                number(v.base)
            ),
            None => format!(
                "{} not adopted (proposed {})",
                v.parameter,
                v.proposed.map_or_else(|| "-".into(), number)
            ),
        })
        .collect();
    if varied.is_empty() {
        "base scene".into()
    } else {
        varied.join(", ")
    }
}

/// A case drawn over the drawing: the simtest overlay of its contract and
/// run (varied conditions where the case put them, the path taken, where
/// each expectation was judged), and in the group [`CASE_GROUP_ID`] the
/// base position of every moved condition and start, an arrow to where the
/// case put it, the stop position, and the case's values, status and any
/// violation.
pub(crate) fn case_overlay(
    prepared: &Prepared,
    contract: &Contract,
    case: &Case,
    result: &TestResult,
    trace: Option<&str>,
    svg: &[u8],
) -> Result<String> {
    let parsed = trace.and_then(|text| read_trace(text).ok());
    let drawn = overlay(contract, result, parsed.as_ref(), svg)?;
    let pen = Pen::new(&drawn, contract)?;
    let base = &prepared.base;
    let colour = colour(case.status);
    let mut group = String::new();
    let _ = writeln!(
        group,
        "  <g id=\"{CASE_GROUP_ID}\" data-case=\"{}\" data-status=\"{}\" fill=\"none\" stroke-width=\"{}\" font-family=\"sans-serif\" font-size=\"{}\">",
        escape(&case.id),
        case.status.name(),
        number(pen.stroke),
        number(pen.font)
    );
    // Moved conditions: where they were, and where the case put them.
    for condition in &base.conditions {
        let (Some(before), Some(after)) = (
            condition.geometry.as_ref(),
            contract
                .condition(&condition.id)
                .and_then(|c| c.geometry.as_ref()),
        ) else {
            continue;
        };
        if before == after {
            continue;
        }
        let parameters: Vec<&str> = case
            .provenance
            .iter()
            .filter(|p| p.target == "condition" && p.id == condition.id)
            .map(|p| p.parameter.as_str())
            .collect();
        let [ax, ay] = pen.user(anchor(before));
        let [bx, by] = pen.user(anchor(after));
        let _ = writeln!(
            group,
            "    <g data-base-of=\"{}\" data-element-id=\"{}\" data-parameter=\"{}\" stroke=\"#6e7781\" stroke-dasharray=\"{} {}\">{}<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{colour}\" stroke-dasharray=\"none\"/><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{colour}\" stroke=\"none\"/></g>",
            escape(&condition.id),
            escape(&condition.source.element_id),
            escape(&parameters.join(" ")),
            number(pen.stroke),
            number(pen.stroke * 2.0),
            pen.shape(before),
            number(ax),
            number(ay),
            number(bx),
            number(by),
            number(bx),
            number(by),
            number(pen.stroke * 2.5)
        );
    }
    // A moved start.
    let (before, after) = (start(base), start(contract));
    if before != after {
        let [ax, ay] = pen.user(before);
        let [bx, by] = pen.user(after);
        let _ = writeln!(
            group,
            "    <g data-base-of=\"start\" stroke=\"#6e7781\"><circle cx=\"{}\" cy=\"{}\" r=\"{}\"/><line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{colour}\"/></g>",
            number(ax),
            number(ay),
            number(pen.stroke * 4.0),
            number(ax),
            number(ay),
            number(bx),
            number(by)
        );
    }
    // Where the run stopped.
    if let Some(run) = &case.run
        && let Some(stop) = run.stop
    {
        let [x, y] = pen.user(stop);
        let size = pen.stroke * 6.0;
        let _ = writeln!(
            group,
            "    <rect data-stop=\"{}\" data-final-state=\"{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{colour}\" stroke=\"#ffffff\"/>",
            pen.pair(stop),
            escape(run.final_state.as_deref().unwrap_or("")),
            number(x - size / 2.0),
            number(y - size / 2.0),
            number(size),
            number(size)
        );
    }
    // The caption: case, status, values, violations.
    let mut lines = vec![format!(
        "{} {}: {}",
        case.id,
        case.status.name(),
        describe(case)
    )];
    if !case.falsified.is_empty() {
        lines.push(format!("falsified: {}", case.falsified.join(", ")));
    }
    for violation in &case.violations {
        lines.push(format!("{}: {}", violation.code, violation.message));
    }
    for (index, line) in lines.iter().enumerate() {
        let [x, y] = pen.text_line(index);
        let _ = writeln!(
            group,
            "    <text x=\"{}\" y=\"{}\" fill=\"{colour}\" stroke=\"#ffffff\" stroke-width=\"{}\" paint-order=\"stroke\">{}</text>",
            number(x),
            number(y),
            number(pen.stroke),
            escape(line)
        );
    }
    group.push_str("  </g>\n");
    insert(&drawn, &group)
}

/// Every case over the base case's overlay: in the group
/// [`SUMMARY_GROUP_ID`], each run's stop position in the colour of its
/// status, and the counts and falsifications as text.
pub(crate) fn summary_overlay(
    base_overlay: &str,
    prepared: &Prepared,
    cases: &[Case],
    summary: &DatasetSummary,
    falsifications: &[Falsification],
) -> Result<String> {
    let pen = Pen::new(base_overlay, &prepared.base)?;
    let mut group = String::new();
    let _ = writeln!(
        group,
        "  <g id=\"{SUMMARY_GROUP_ID}\" data-spec=\"{}\" stroke-width=\"{}\" font-family=\"sans-serif\" font-size=\"{}\">",
        escape(&prepared.spec.id),
        number(pen.stroke),
        number(pen.font)
    );
    for case in cases {
        let Some(stop) = case.run.as_ref().and_then(|run| run.stop) else {
            continue;
        };
        let [x, y] = pen.user(stop);
        let size = pen.stroke * 4.0;
        let _ = writeln!(
            group,
            "    <rect data-case=\"{}\" data-status=\"{}\" data-origin=\"{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\" stroke=\"#ffffff\"><title>{}</title></rect>",
            escape(&case.id),
            case.status.name(),
            match case.origin {
                super::model::CaseOrigin::Generator => "generator",
                super::model::CaseOrigin::Proposal => "proposal",
                super::model::CaseOrigin::Shrink => "shrink",
            },
            number(x - size / 2.0),
            number(y - size / 2.0),
            number(size),
            number(size),
            colour(case.status),
            escape(&format!(
                "{} {}: {}",
                case.id,
                case.status.name(),
                describe(case)
            ))
        );
    }
    let mut lines = vec![format!(
        "{} cases: {} pass, {} fail, {} invalid, {} excluded, {} incomplete; {} shrunk",
        summary.total,
        summary.pass,
        summary.fail,
        summary.invalid,
        summary.excluded,
        summary.incomplete,
        summary.shrunk
    )];
    for falsification in falsifications {
        let mut line = format!(
            "{} fails in {} case(s), varying {}",
            falsification.expectation,
            falsification.cases.len(),
            falsification.parameters.join(", ")
        );
        if let Some(minimal) = falsification
            .minimal
            .as_ref()
            .and_then(|id| cases.iter().find(|c| &c.id == id))
            && let Some(shrink) = &minimal.shrink
        {
            for boundary in &shrink.boundaries {
                let _ = write!(
                    line,
                    "; {} fails at {} {}, holds at {}",
                    boundary.parameter,
                    number(boundary.failing),
                    boundary.unit,
                    boundary.passing.map_or_else(|| "-".into(), number)
                );
            }
        }
        lines.push(line);
    }
    for (index, line) in lines.iter().enumerate() {
        // Smaller than a case caption, below the base case's caption.
        let x = pen.origin[0] + pen.font * 0.5;
        let y = pen.origin[1] + pen.font * 2.6 + pen.font * 0.7 * index as f64;
        let _ = writeln!(
            group,
            "    <text x=\"{}\" y=\"{}\" font-size=\"{}\" fill=\"#1f2328\" stroke=\"#ffffff\" stroke-width=\"{}\" paint-order=\"stroke\">{}</text>",
            number(x),
            number(y),
            number(pen.font * 0.6),
            number(pen.stroke),
            escape(line)
        );
    }
    group.push_str("  </g>\n");
    // The base case's own caption stays; the summary group follows it.
    insert(base_overlay, &group)
}

fn number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    if text == "-0" { "0".into() } else { text }
}

fn escape(value: &str) -> String {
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
