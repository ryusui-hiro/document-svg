//! The quality-versus-cost chart of a report as SVG: one panel per front,
//! every row a dot coloured by its acceptance, the front joined by a line.

use std::fmt::Write as _;

use super::evaluate::{cost_value, quality_value};
use super::model::{Front, Report};

const PANEL_WIDTH: f64 = 520.0;
const PANEL_HEIGHT: f64 = 280.0;
const MARGIN: f64 = 56.0;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let magnitude = value.abs();
    if (1e-3..1e6).contains(&magnitude) {
        let text = format!("{value:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{value:.3e}")
    }
}

/// The chart of every front of `report`.
#[must_use]
pub fn chart(report: &Report) -> String {
    let panels: Vec<&Front> = report.fronts.iter().collect();
    let height = PANEL_HEIGHT * panels.len().max(1) as f64;
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{PANEL_WIDTH}\" height=\"{height}\" viewBox=\"0 0 {PANEL_WIDTH} {height}\" font-family=\"sans-serif\" font-size=\"11\" data-report-digest=\"{}\">",
        escape(&report.digest)
    );
    let _ = writeln!(
        svg,
        "<title>{}</title>",
        escape(&format!(
            "Kernel evaluation {}: quality against cost",
            report.plan_id
        ))
    );
    if panels.is_empty() {
        svg.push_str("<text x=\"10\" y=\"20\">No front: no row has both metrics.</text>\n");
    }
    for (index, front) in panels.iter().enumerate() {
        panel(&mut svg, report, front, index as f64 * PANEL_HEIGHT);
    }
    svg.push_str("</svg>\n");
    svg
}

fn panel(svg: &mut String, report: &Report, front: &Front, top: f64) {
    let rows: Vec<(String, f64, f64, String)> = match &front.case {
        Some(case) => report
            .rows
            .iter()
            .filter(|r| r.family == front.family && r.case == *case && r.status == "ok")
            .filter_map(|r| {
                Some((
                    r.id.clone(),
                    cost_value(&r.cost.counters, front.cost)?,
                    quality_value(&r.quality, front.quality)?,
                    r.acceptance.status.clone(),
                ))
            })
            .collect(),
        None => front
            .points
            .iter()
            .map(|p| (p.rows.join(" + "), p.cost, p.quality, p.acceptance.clone()))
            .collect(),
    };
    let title = format!(
        "{} / {}: {} ({}) against {}",
        front.family,
        front.case.as_deref().unwrap_or("all cases"),
        serde_json::to_value(front.quality)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        report.unit,
        serde_json::to_value(front.cost)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
    );
    let _ = writeln!(
        svg,
        "<g data-family=\"{}\" data-case=\"{}\" transform=\"translate(0 {top})\">",
        escape(&front.family),
        escape(front.case.as_deref().unwrap_or(""))
    );
    let _ = writeln!(
        svg,
        "<text x=\"{MARGIN}\" y=\"18\" font-weight=\"bold\">{}</text>",
        escape(&title)
    );
    let (left, right) = (MARGIN, PANEL_WIDTH - 16.0);
    let (upper, lower) = (30.0, PANEL_HEIGHT - 36.0);
    let _ = writeln!(
        svg,
        "<path d=\"M{left} {upper}V{lower}H{right}\" fill=\"none\" stroke=\"#555\"/>"
    );
    if rows.is_empty() {
        let _ = writeln!(
            svg,
            "<text x=\"{left}\" y=\"{}\">No row has both metrics.</text>",
            upper + 20.0
        );
        svg.push_str("</g>\n");
        return;
    }
    let span = |values: &mut dyn Iterator<Item = f64>| {
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in values {
            low = low.min(v);
            high = high.max(v);
        }
        if high <= low {
            high = low + 1.0;
        }
        (low, high)
    };
    let (cost_low, cost_high) = span(&mut rows.iter().map(|r| r.1));
    let (quality_low, quality_high) = span(&mut rows.iter().map(|r| r.2));
    let x =
        |cost: f64| left + 8.0 + (cost - cost_low) / (cost_high - cost_low) * (right - left - 16.0);
    let y = |quality: f64| {
        lower
            - 8.0
            - (quality - quality_low) / (quality_high - quality_low) * (lower - upper - 16.0)
    };
    let _ = writeln!(
        svg,
        "<text x=\"{left}\" y=\"{}\">{}</text><text x=\"{right}\" y=\"{}\" text-anchor=\"end\">{}</text>",
        lower + 14.0,
        number(cost_low),
        lower + 14.0,
        number(cost_high)
    );
    let _ = writeln!(
        svg,
        "<text x=\"{}\" y=\"{}\" text-anchor=\"end\">{}</text><text x=\"{}\" y=\"{}\" text-anchor=\"end\">{}</text>",
        left - 4.0,
        lower - 8.0,
        number(quality_low),
        left - 4.0,
        upper + 8.0,
        number(quality_high)
    );
    let _ = writeln!(
        svg,
        "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\">cost (lower is cheaper)</text><text x=\"12\" y=\"{}\" transform=\"rotate(-90 12 {})\" text-anchor=\"middle\">quality loss (lower is better)</text>",
        (left + right) / 2.0,
        PANEL_HEIGHT - 8.0,
        (upper + lower) / 2.0,
        (upper + lower) / 2.0
    );
    let mut line = String::new();
    for point in &front.points {
        let _ = write!(
            line,
            "{}{} {}",
            if line.is_empty() { "M" } else { "L" },
            number(x(point.cost)),
            number(y(point.quality))
        );
    }
    if !line.is_empty() {
        let _ = writeln!(
            svg,
            "<path d=\"{line}\" fill=\"none\" stroke=\"#1f77b4\" stroke-width=\"1.5\" data-front=\"true\"/>"
        );
    }
    for (id, cost, quality, acceptance) in &rows {
        let colour = match acceptance.as_str() {
            "pass" => "#2ca02c",
            "fail" => "#d62728",
            _ => "#7f7f7f",
        };
        let _ = writeln!(
            svg,
            "<circle cx=\"{}\" cy=\"{}\" r=\"3.5\" fill=\"{colour}\" data-row=\"{}\" data-acceptance=\"{}\"><title>{}</title></circle>",
            number(x(*cost)),
            number(y(*quality)),
            escape(id),
            escape(acceptance),
            escape(&format!(
                "{id}: cost {}, quality {}, {acceptance}",
                number(*cost),
                number(*quality)
            ))
        );
    }
    svg.push_str("</g>\n");
}
