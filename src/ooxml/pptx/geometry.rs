//! Outlines of DrawingML shapes: custom geometry (`<a:custGeom>`) and the
//! preset shapes (`<a:prstGeom>`), as SVG path data.

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

use super::{CustomGeometryCommand, Shape, fmt};

pub(super) fn custom_geometry_path(shape: &Shape) -> Option<String> {
    let mut output = String::new();
    for geometry in &shape.custom_paths {
        if geometry.commands.is_empty() {
            continue;
        }
        let coordinate_width = geometry.width.max(1.0);
        let coordinate_height = geometry.height.max(1.0);
        let resolve_point = |point: &(String, String)| {
            let mut visiting = HashSet::new();
            let x = custom_geometry_value(
                &point.0,
                coordinate_width,
                coordinate_height,
                &shape.custom_guides,
                &mut visiting,
                0,
            )?;
            visiting.clear();
            let y = custom_geometry_value(
                &point.1,
                coordinate_width,
                coordinate_height,
                &shape.custom_guides,
                &mut visiting,
                0,
            )?;
            Some((
                shape.x + x / coordinate_width * shape.width,
                shape.y + y / coordinate_height * shape.height,
            ))
        };
        let mut current = None::<(f64, f64)>;
        for command in &geometry.commands {
            match command {
                CustomGeometryCommand::Move(points) => {
                    let point = resolve_point(points.first()?)?;
                    output.push_str(&format!(" M {} {}", fmt(point.0), fmt(point.1)));
                    current = Some(point);
                }
                CustomGeometryCommand::Line(points) => {
                    for point in points {
                        let point = resolve_point(point)?;
                        output.push_str(&format!(" L {} {}", fmt(point.0), fmt(point.1)));
                        current = Some(point);
                    }
                }
                CustomGeometryCommand::Cubic(points) => {
                    for points in points.chunks_exact(3) {
                        let first = resolve_point(&points[0])?;
                        let second = resolve_point(&points[1])?;
                        let third = resolve_point(&points[2])?;
                        output.push_str(&format!(
                            " C {} {} {} {} {} {}",
                            fmt(first.0),
                            fmt(first.1),
                            fmt(second.0),
                            fmt(second.1),
                            fmt(third.0),
                            fmt(third.1)
                        ));
                        current = Some(third);
                    }
                }
                CustomGeometryCommand::Quadratic(points) => {
                    for points in points.chunks_exact(2) {
                        let control = resolve_point(&points[0])?;
                        let endpoint = resolve_point(&points[1])?;
                        output.push_str(&format!(
                            " Q {} {} {} {}",
                            fmt(control.0),
                            fmt(control.1),
                            fmt(endpoint.0),
                            fmt(endpoint.1)
                        ));
                        current = Some(endpoint);
                    }
                }
                CustomGeometryCommand::Arc {
                    width_radius,
                    height_radius,
                    start_angle,
                    sweep_angle,
                } => {
                    let current_point = current?;
                    let mut visiting = HashSet::new();
                    let width_radius = custom_geometry_value(
                        width_radius,
                        coordinate_width,
                        coordinate_height,
                        &shape.custom_guides,
                        &mut visiting,
                        0,
                    )?
                    .abs()
                        / coordinate_width
                        * shape.width;
                    visiting.clear();
                    let height_radius = custom_geometry_value(
                        height_radius,
                        coordinate_width,
                        coordinate_height,
                        &shape.custom_guides,
                        &mut visiting,
                        0,
                    )?
                    .abs()
                        / coordinate_height
                        * shape.height;
                    visiting.clear();
                    let start_degrees = custom_geometry_value(
                        start_angle,
                        coordinate_width,
                        coordinate_height,
                        &shape.custom_guides,
                        &mut visiting,
                        0,
                    )? / 60_000.0;
                    visiting.clear();
                    let sweep_degrees = custom_geometry_value(
                        sweep_angle,
                        coordinate_width,
                        coordinate_height,
                        &shape.custom_guides,
                        &mut visiting,
                        0,
                    )? / 60_000.0;
                    if width_radius <= 1e-12 || height_radius <= 1e-12 {
                        continue;
                    }
                    let start = start_degrees * PI / 180.0;
                    let center = (
                        current_point.0 - width_radius * start.cos(),
                        current_point.1 - height_radius * start.sin(),
                    );
                    let sweep_flag = usize::from(sweep_degrees >= 0.0);
                    if sweep_degrees.abs() >= 359.999 {
                        let middle = (start_degrees + sweep_degrees / 2.0) * PI / 180.0;
                        let middle_point = (
                            center.0 + width_radius * middle.cos(),
                            center.1 + height_radius * middle.sin(),
                        );
                        output.push_str(&format!(
                            " A {} {} 0 0 {} {} {}",
                            fmt(width_radius),
                            fmt(height_radius),
                            sweep_flag,
                            fmt(middle_point.0),
                            fmt(middle_point.1)
                        ));
                    }
                    let end = (start_degrees + sweep_degrees) * PI / 180.0;
                    let endpoint = (
                        center.0 + width_radius * end.cos(),
                        center.1 + height_radius * end.sin(),
                    );
                    output.push_str(&format!(
                        " A {} {} 0 {} {} {} {}",
                        fmt(width_radius),
                        fmt(height_radius),
                        usize::from(sweep_degrees.abs() > 180.0 && sweep_degrees.abs() < 359.999),
                        sweep_flag,
                        fmt(endpoint.0),
                        fmt(endpoint.1)
                    ));
                    current = Some(endpoint);
                }
                CustomGeometryCommand::Close => output.push_str(" Z"),
            }
        }
    }
    let output = output.trim().to_owned();
    (!output.is_empty()).then_some(output)
}

fn custom_geometry_value(
    token: &str,
    width: f64,
    height: f64,
    guides: &HashMap<String, String>,
    visiting: &mut HashSet<String>,
    depth: usize,
) -> Option<f64> {
    if depth > 32 {
        return None;
    }
    if let Ok(value) = token.parse::<f64>() {
        return Some(value);
    }
    let shortest = width.min(height);
    let longest = width.max(height);
    let builtin = match token {
        "l" | "t" => Some(0.0),
        "w" | "r" => Some(width),
        "h" | "b" => Some(height),
        "hc" => Some(width / 2.0),
        "vc" => Some(height / 2.0),
        "ss" => Some(shortest),
        "ls" => Some(longest),
        "cd2" => Some(10_800_000.0),
        "cd4" => Some(5_400_000.0),
        "cd8" => Some(2_700_000.0),
        "3cd4" => Some(16_200_000.0),
        "3cd8" => Some(8_100_000.0),
        "5cd8" => Some(13_500_000.0),
        "7cd8" => Some(18_900_000.0),
        _ => None,
    };
    if builtin.is_some() {
        return builtin;
    }
    for (prefix, value) in [
        ("wd", width),
        ("hd", height),
        ("ssd", shortest),
        ("lsd", longest),
    ] {
        if let Some(divisor) = token
            .strip_prefix(prefix)
            .and_then(|value| value.parse::<f64>().ok())
            && divisor.abs() > 1e-12
        {
            return Some(value / divisor);
        }
    }
    let formula = guides.get(token)?;
    if !visiting.insert(token.to_owned()) {
        return None;
    }
    let parts = formula.split_whitespace().collect::<Vec<_>>();
    let value =
        evaluate_custom_geometry_formula(&parts, width, height, guides, visiting, depth + 1);
    visiting.remove(token);
    value
}

fn evaluate_custom_geometry_formula(
    parts: &[&str],
    width: f64,
    height: f64,
    guides: &HashMap<String, String>,
    visiting: &mut HashSet<String>,
    depth: usize,
) -> Option<f64> {
    let value = |index: usize, visiting: &mut HashSet<String>| {
        custom_geometry_value(parts.get(index)?, width, height, guides, visiting, depth)
    };
    match *parts.first()? {
        "val" => value(1, visiting),
        "*/" => Some(value(1, visiting)? * value(2, visiting)? / value(3, visiting)?),
        "+-" => Some(value(1, visiting)? + value(2, visiting)? - value(3, visiting)?),
        "+/" => Some((value(1, visiting)? + value(2, visiting)?) / value(3, visiting)?),
        "?:" => Some(if value(1, visiting)? > 0.0 {
            value(2, visiting)?
        } else {
            value(3, visiting)?
        }),
        "abs" => Some(value(1, visiting)?.abs()),
        "sqrt" => Some(value(1, visiting)?.max(0.0).sqrt()),
        "max" => Some(value(1, visiting)?.max(value(2, visiting)?)),
        "min" => Some(value(1, visiting)?.min(value(2, visiting)?)),
        "pin" => {
            let minimum = value(1, visiting)?;
            let maximum = value(3, visiting)?;
            Some(value(2, visiting)?.clamp(minimum.min(maximum), minimum.max(maximum)))
        }
        "mod" => Some(
            (value(1, visiting)?.powi(2)
                + value(2, visiting)?.powi(2)
                + value(3, visiting)?.powi(2))
            .sqrt(),
        ),
        "sin" => Some(value(1, visiting)? * (value(2, visiting)? / 60_000.0 * PI / 180.0).sin()),
        "cos" => Some(value(1, visiting)? * (value(2, visiting)? / 60_000.0 * PI / 180.0).cos()),
        "tan" => Some(value(1, visiting)? * (value(2, visiting)? / 60_000.0 * PI / 180.0).tan()),
        "at2" => Some(value(2, visiting)?.atan2(value(1, visiting)?) * 180.0 / PI * 60_000.0),
        "cat2" => {
            let angle = value(3, visiting)?.atan2(value(2, visiting)?);
            Some(value(1, visiting)? * angle.cos())
        }
        "sat2" => {
            let angle = value(3, visiting)?.atan2(value(2, visiting)?);
            Some(value(1, visiting)? * angle.sin())
        }
        _ => None,
    }
}

pub(super) fn preset_path(shape: &Shape) -> (String, bool) {
    let x = shape.x;
    let y = shape.y;
    let width = shape.width;
    let height = shape.height;
    let result = match shape.preset.as_str() {
        "" | "rect" | "flowChartProcess" => rectangle_path(x, y, width, height),
        "ellipse" | "flowChartConnector" => {
            let cx = x + width / 2.0;
            let cy = y + height / 2.0;
            format!(
                "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z",
                fmt(cx - width / 2.0),
                fmt(cy),
                fmt(width / 2.0),
                fmt(height / 2.0),
                fmt(cx + width / 2.0),
                fmt(cy),
                fmt(width / 2.0),
                fmt(height / 2.0),
                fmt(cx - width / 2.0),
                fmt(cy)
            )
        }
        "roundRect" => {
            let radius = width.min(height) * 0.1;
            format!(
                "M {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} Z",
                fmt(x + radius),
                fmt(y),
                fmt(x + width - radius),
                fmt(radius),
                fmt(radius),
                fmt(x + width),
                fmt(y + radius),
                fmt(y + height - radius),
                fmt(radius),
                fmt(radius),
                fmt(x + width - radius),
                fmt(y + height),
                fmt(x + radius),
                fmt(radius),
                fmt(radius),
                fmt(x),
                fmt(y + height - radius),
                fmt(y + radius),
                fmt(radius),
                fmt(radius),
                fmt(x + radius),
                fmt(y)
            )
        }
        "round1Rect" => selective_round_rect_path(x, y, width, height, [true, false, false, false]),
        "round2SameRect" => {
            selective_round_rect_path(x, y, width, height, [true, true, false, false])
        }
        "round2DiagRect" => {
            selective_round_rect_path(x, y, width, height, [true, false, true, false])
        }
        "snip2SameRect" => snip_two_same_rect_path(shape),
        "corner" => corner_path(shape),
        "line" | "straightConnector1" => format!(
            "M {} {} L {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(y + height)
        ),
        "curvedConnector2" => curved_connector_path(shape, None),
        "curvedConnector3" | "curvedConnector4" | "curvedConnector5" => curved_connector_path(
            shape,
            Some(
                shape
                    .preset_adjustments
                    .get("adj1")
                    .copied()
                    .unwrap_or(50_000.0),
            ),
        ),
        "bentConnector2" => bent_connector_path(shape, 50_000.0),
        "bentConnector3" => bent_connector_path(
            shape,
            shape
                .preset_adjustments
                .get("adj1")
                .copied()
                .unwrap_or(50_000.0),
        ),
        "arc" => arc_preset_path(shape),
        "rightBrace" => brace_path(shape, false),
        "leftBrace" => brace_path(shape, true),
        "triangle" => polygon_path(&[
            (x + width / 2.0, y),
            (x + width, y + height),
            (x, y + height),
        ]),
        "rtTriangle" => polygon_path(&[(x, y), (x + width, y + height), (x, y + height)]),
        "diamond" => polygon_path(&[
            (x + width / 2.0, y),
            (x + width, y + height / 2.0),
            (x + width / 2.0, y + height),
            (x, y + height / 2.0),
        ]),
        "flowChartDecision" => polygon_path(&[
            (x + width / 2.0, y),
            (x + width, y + height / 2.0),
            (x + width / 2.0, y + height),
            (x, y + height / 2.0),
        ]),
        "flowChartManualInput" => {
            let skew = (width * 0.22).min(height * 0.48);
            polygon_path(&[
                (x + skew, y),
                (x + width, y),
                (x + width, y + height),
                (x, y + height),
            ])
        }
        "flowChartExtract" => polygon_path(&[
            (x + width / 2.0, y),
            (x + width, y + height),
            (x, y + height),
        ]),
        "flowChartCollate" => format!(
            "M {} {} H {} L {} {} H {} Z",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(x),
            fmt(y + height),
            fmt(x + width)
        ),
        "flowChartDelay" => flow_chart_delay_path(shape),
        "can" => can_path(shape),
        "cube" => cube_path(shape),
        "moon" => moon_path(shape),
        "donut" => donut_path(shape),
        "parallelogram" | "flowChartInputOutput" => polygon_path(&[
            (x + width * 0.2, y),
            (x + width, y),
            (x + width * 0.8, y + height),
            (x, y + height),
        ]),
        "trapezoid" => polygon_path(&[
            (x + width * 0.2, y),
            (x + width * 0.8, y),
            (x + width, y + height),
            (x, y + height),
        ]),
        "pentagon" => regular_polygon_path(x, y, width, height, 5, -90.0),
        "hexagon" => regular_polygon_path(x, y, width, height, 6, 0.0),
        "octagon" => regular_polygon_path(x, y, width, height, 8, 22.5),
        "chevron" => polygon_path(&[
            (x, y),
            (x + width * 0.72, y),
            (x + width, y + height / 2.0),
            (x + width * 0.72, y + height),
            (x, y + height),
            (x + width * 0.28, y + height / 2.0),
        ]),
        "rightArrow" => arrow_path(x, y, width, height, 0),
        "downArrow" => arrow_path(x, y, width, height, 1),
        "leftArrow" => arrow_path(x, y, width, height, 2),
        "upArrow" => arrow_path(x, y, width, height, 3),
        "leftRightArrow" => left_right_arrow_path(shape),
        "bentArrow" => bent_arrow_path(shape),
        "bentUpArrow" => bent_up_arrow_path(shape),
        "uturnArrow" => uturn_arrow_path(shape),
        "curvedLeftArrow" => curved_left_arrow_path(shape),
        "curvedUpArrow" => curved_up_arrow_path(shape),
        "curvedDownArrow" => curved_down_arrow_path(shape),
        "circularArrow" => circular_arrow_path(shape),
        "upDownArrow" => up_down_arrow_path(shape),
        "plus" | "mathPlus" => plus_path(x, y, width, height),
        "leftBracket" => left_bracket_path(shape),
        "rightBracket" => right_bracket_path(shape),
        "bracketPair" => bracket_pair_path(shape),
        "homePlate" => home_plate_path(shape),
        "wave" => wave_path(shape),
        "actionButtonForwardNext" => action_button_forward_path(shape),
        "irregularSeal1" => irregular_seal_path(shape, false),
        "irregularSeal2" => irregular_seal_path(shape, true),
        "star5" => star_path(x, y, width, height, 5),
        "wedgeRectCallout" => wedge_rect_callout_path(shape),
        "wedgeRoundRectCallout" => wedge_round_rect_callout_path(shape),
        "wedgeEllipseCallout" => wedge_ellipse_callout_path(shape),
        "borderCallout1" | "borderCallout2" => border_callout_path(shape),
        _ => return (rectangle_path(x, y, width, height), false),
    };
    (result, true)
}

/// A curved connector between opposite corners of the shape's box.
///
/// Without this the preset falls through to the bounding box, which draws a
/// stroked rectangle where a line should curve from one shape to another.
/// `adjustment` is `adj1` in sixty-thousandths of a percent, naming where the
/// S-curve turns; `None` is the single quarter turn of `curvedConnector2`.
fn curved_connector_path(shape: &Shape, adjustment: Option<f64>) -> String {
    let start_x = shape.x;
    let start_y = shape.y;
    let end_x = shape.x + shape.width;
    let end_y = shape.y + shape.height;
    match adjustment {
        // One bend: leave the start horizontally and arrive vertically.
        None => format!(
            "M {} {} C {} {} {} {} {} {}",
            fmt(start_x),
            fmt(start_y),
            fmt(start_x + shape.width / 2.0),
            fmt(start_y),
            fmt(end_x),
            fmt(start_y + shape.height / 2.0),
            fmt(end_x),
            fmt(end_y)
        ),
        // Two bends: an S through a turning point along the primary axis.
        Some(adjustment) => {
            let bend_x = shape.x + shape.width * adjustment.clamp(0.0, 100_000.0) / 100_000.0;
            format!(
                "M {} {} C {} {} {} {} {} {}",
                fmt(start_x),
                fmt(start_y),
                fmt(bend_x),
                fmt(start_y),
                fmt(bend_x),
                fmt(end_y),
                fmt(end_x),
                fmt(end_y)
            )
        }
    }
}

fn bent_connector_path(shape: &Shape, adjustment: f64) -> String {
    let bend_x = shape.x + shape.width * adjustment.clamp(0.0, 100_000.0) / 100_000.0;
    format!(
        "M {} {} L {} {} L {} {} L {} {}",
        fmt(shape.x),
        fmt(shape.y),
        fmt(bend_x),
        fmt(shape.y),
        fmt(bend_x),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height)
    )
}

fn arc_preset_path(shape: &Shape) -> String {
    let start_degrees = shape
        .preset_adjustments
        .get("adj1")
        .copied()
        .unwrap_or(16_200_000.0)
        / 60_000.0;
    let end_degrees = shape.preset_adjustments.get("adj2").copied().unwrap_or(0.0) / 60_000.0;
    let sweep = (end_degrees - start_degrees).rem_euclid(360.0);
    let start = start_degrees.to_radians();
    let end = end_degrees.to_radians();
    let radius_x = shape.width / 2.0;
    let radius_y = shape.height / 2.0;
    let center_x = shape.x + radius_x;
    let center_y = shape.y + radius_y;
    format!(
        "M {} {} A {} {} 0 {} 1 {} {}",
        fmt(center_x + radius_x * start.cos()),
        fmt(center_y + radius_y * start.sin()),
        fmt(radius_x),
        fmt(radius_y),
        usize::from(sweep > 180.0),
        fmt(center_x + radius_x * end.cos()),
        fmt(center_y + radius_y * end.sin())
    )
}

fn brace_path(shape: &Shape, left: bool) -> String {
    let adjustment = shape
        .preset_adjustments
        .get("adj1")
        .copied()
        .unwrap_or(8_333.0)
        .clamp(0.0, 100_000.0);
    let center_ratio = shape
        .preset_adjustments
        .get("adj2")
        .copied()
        .unwrap_or(50_000.0)
        .clamp(10_000.0, 90_000.0)
        / 100_000.0;
    let shoulder_ratio = (0.56 - 0.30 * ((adjustment - 8_333.0) / 91_667.0)).clamp(0.20, 0.78);
    let endpoint_x = if left { shape.x + shape.width } else { shape.x };
    let outer_x = if left {
        shape.x + shape.width * 0.04
    } else {
        shape.x + shape.width * 0.96
    };
    let shoulder_x = if left {
        shape.x + shape.width * (1.0 - shoulder_ratio)
    } else {
        shape.x + shape.width * shoulder_ratio
    };
    let center_y = shape.y + shape.height * center_ratio;
    let upper_y = shape.y + (center_y - shape.y) * 0.68;
    let lower_y = center_y + (shape.y + shape.height - center_y) * 0.32;
    let upper_control = shape.y + (upper_y - shape.y) * 0.53;
    let lower_control = lower_y + (shape.y + shape.height - lower_y) * 0.47;
    let cusp_gap = shape.height * 0.035;
    format!(
        "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {}",
        fmt(endpoint_x),
        fmt(shape.y),
        fmt(outer_x),
        fmt(shape.y),
        fmt(outer_x),
        fmt(upper_control),
        fmt(shoulder_x),
        fmt(upper_y),
        fmt(endpoint_x),
        fmt(upper_y + cusp_gap),
        fmt(endpoint_x),
        fmt(center_y - cusp_gap),
        fmt(shoulder_x),
        fmt(center_y),
        fmt(endpoint_x),
        fmt(center_y + cusp_gap),
        fmt(endpoint_x),
        fmt(lower_y - cusp_gap),
        fmt(shoulder_x),
        fmt(lower_y),
        fmt(outer_x),
        fmt(lower_control),
        fmt(outer_x),
        fmt(shape.y + shape.height),
        fmt(endpoint_x),
        fmt(shape.y + shape.height)
    )
}

fn can_path(shape: &Shape) -> String {
    let adjustment = shape
        .preset_adjustments
        .get("adj")
        .copied()
        .unwrap_or(25_000.0)
        .clamp(0.0, 50_000.0);
    let radius_y = (shape.height * adjustment / 200_000.0).max(shape.height * 0.02);
    let radius_x = shape.width / 2.0;
    let top_y = shape.y + radius_y;
    let bottom_y = shape.y + shape.height - radius_y;
    format!(
        "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} L {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {}",
        fmt(shape.x),
        fmt(top_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x + shape.width),
        fmt(top_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x),
        fmt(top_y),
        fmt(shape.x),
        fmt(bottom_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x + shape.width),
        fmt(bottom_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x),
        fmt(bottom_y),
        fmt(shape.x),
        fmt(top_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x + shape.width),
        fmt(top_y),
        fmt(radius_x),
        fmt(radius_y),
        fmt(shape.x),
        fmt(top_y)
    )
}

fn flow_chart_delay_path(shape: &Shape) -> String {
    let radius_x = shape.width * 0.48;
    format!(
        "M {} {} H {} A {} {} 0 0 1 {} {} H {} Z",
        fmt(shape.x),
        fmt(shape.y),
        fmt(shape.x + shape.width - radius_x),
        fmt(radius_x),
        fmt(shape.height / 2.0),
        fmt(shape.x + shape.width - radius_x),
        fmt(shape.y + shape.height),
        fmt(shape.x)
    )
}

fn moon_path(shape: &Shape) -> String {
    let adjustment = shape
        .preset_adjustments
        .get("adj")
        .copied()
        .unwrap_or(37_500.0)
        .clamp(0.0, 100_000.0);
    let start_x = shape.x + shape.width * 0.58;
    let inner_radius_x = shape.width * (0.50 + adjustment / 200_000.0).clamp(0.5, 0.9);
    format!(
        "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 0 1 {} {} Z",
        fmt(start_x),
        fmt(shape.y),
        fmt(shape.width / 2.0),
        fmt(shape.height / 2.0),
        fmt(start_x),
        fmt(shape.y + shape.height),
        fmt(inner_radius_x),
        fmt(shape.height * 0.53),
        fmt(start_x),
        fmt(shape.y)
    )
}

fn cube_path(shape: &Shape) -> String {
    let adjustment = shape
        .preset_adjustments
        .get("adj")
        .copied()
        .unwrap_or(33_333.0)
        .clamp(0.0, 100_000.0)
        / 100_000.0;
    let depth = shape.width.min(shape.height) * (0.12 + adjustment * 0.16);
    format!(
        "M {} {} L {} {} H {} V {} L {} {} H {} Z M {} {} H {} L {} {} M {} {} V {}",
        fmt(shape.x),
        fmt(shape.y + depth),
        fmt(shape.x + depth),
        fmt(shape.y),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height - depth),
        fmt(shape.x + shape.width - depth),
        fmt(shape.y + shape.height),
        fmt(shape.x),
        fmt(shape.x),
        fmt(shape.y + depth),
        fmt(shape.x + shape.width - depth),
        fmt(shape.x + shape.width),
        fmt(shape.y),
        fmt(shape.x + shape.width - depth),
        fmt(shape.y + depth),
        fmt(shape.y + shape.height)
    )
}

fn donut_path(shape: &Shape) -> String {
    let center_x = shape.x + shape.width / 2.0;
    let center_y = shape.y + shape.height / 2.0;
    let outer_x = shape.width / 2.0;
    let outer_y = shape.height / 2.0;
    let inner_x = outer_x * 0.56;
    let inner_y = outer_y * 0.56;
    format!(
        "M {} {} A {} {} 0 1 0 {} {} A {} {} 0 1 0 {} {} Z M {} {} A {} {} 0 1 1 {} {} A {} {} 0 1 1 {} {} Z",
        fmt(center_x - outer_x),
        fmt(center_y),
        fmt(outer_x),
        fmt(outer_y),
        fmt(center_x + outer_x),
        fmt(center_y),
        fmt(outer_x),
        fmt(outer_y),
        fmt(center_x - outer_x),
        fmt(center_y),
        fmt(center_x + inner_x),
        fmt(center_y),
        fmt(inner_x),
        fmt(inner_y),
        fmt(center_x - inner_x),
        fmt(center_y),
        fmt(inner_x),
        fmt(inner_y),
        fmt(center_x + inner_x),
        fmt(center_y)
    )
}

fn snip_two_same_rect_path(shape: &Shape) -> String {
    let short_side = shape.width.min(shape.height);
    let left = short_side
        * shape
            .preset_adjustments
            .get("adj1")
            .copied()
            .unwrap_or(18_000.0)
            .clamp(0.0, 50_000.0)
        / 100_000.0;
    let right = short_side
        * shape
            .preset_adjustments
            .get("adj2")
            .copied()
            .unwrap_or(18_000.0)
            .clamp(0.0, 50_000.0)
        / 100_000.0;
    polygon_path(&[
        (shape.x + left, shape.y),
        (shape.x + shape.width - right, shape.y),
        (shape.x + shape.width, shape.y + right),
        (shape.x + shape.width, shape.y + shape.height),
        (shape.x, shape.y + shape.height),
        (shape.x, shape.y + left),
    ])
}

fn corner_path(shape: &Shape) -> String {
    let arm_x = shape.width
        * shape
            .preset_adjustments
            .get("adj1")
            .copied()
            .unwrap_or(28_000.0)
            .clamp(0.0, 100_000.0)
        / 100_000.0;
    let arm_y = shape.height
        * shape
            .preset_adjustments
            .get("adj2")
            .copied()
            .unwrap_or(28_000.0)
            .clamp(0.0, 100_000.0)
        / 100_000.0;
    polygon_path(&[
        (shape.x, shape.y),
        (shape.x + arm_x, shape.y),
        (shape.x + arm_x, shape.y + shape.height - arm_y),
        (shape.x + shape.width, shape.y + shape.height - arm_y),
        (shape.x + shape.width, shape.y + shape.height),
        (shape.x, shape.y + shape.height),
    ])
}

fn left_bracket_path(shape: &Shape) -> String {
    format!(
        "M {} {} H {} V {} H {}",
        fmt(shape.x + shape.width),
        fmt(shape.y),
        fmt(shape.x),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width)
    )
}

fn right_bracket_path(shape: &Shape) -> String {
    format!(
        "M {} {} H {} V {} H {}",
        fmt(shape.x),
        fmt(shape.y),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height),
        fmt(shape.x)
    )
}

fn bracket_pair_path(shape: &Shape) -> String {
    let inset = shape.width
        * shape
            .preset_adjustments
            .get("adj")
            .copied()
            .unwrap_or(16_667.0)
            .clamp(0.0, 50_000.0)
        / 100_000.0;
    format!(
        "M {} {} H {} V {} H {} M {} {} H {} V {} H {}",
        fmt(shape.x + inset),
        fmt(shape.y),
        fmt(shape.x),
        fmt(shape.y + shape.height),
        fmt(shape.x + inset),
        fmt(shape.x + shape.width - inset),
        fmt(shape.y),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width - inset)
    )
}

fn home_plate_path(shape: &Shape) -> String {
    let tip = shape.width * 0.25;
    polygon_path(&[
        (shape.x, shape.y),
        (shape.x + shape.width - tip, shape.y),
        (shape.x + shape.width, shape.y + shape.height / 2.0),
        (shape.x + shape.width - tip, shape.y + shape.height),
        (shape.x, shape.y + shape.height),
    ])
}

fn left_right_arrow_path(shape: &Shape) -> String {
    let head_width = shape.width * 0.32;
    let shaft = shape.height * 0.24;
    let middle = shape.y + shape.height / 2.0;
    polygon_path(&[
        (shape.x, middle),
        (shape.x + head_width, shape.y),
        (shape.x + head_width, shape.y + shaft),
        (shape.x + shape.width - head_width, shape.y + shaft),
        (shape.x + shape.width - head_width, shape.y),
        (shape.x + shape.width, middle),
        (shape.x + shape.width - head_width, shape.y + shape.height),
        (
            shape.x + shape.width - head_width,
            shape.y + shape.height - shaft,
        ),
        (shape.x + head_width, shape.y + shape.height - shaft),
        (shape.x + head_width, shape.y + shape.height),
    ])
}

fn bent_arrow_path(shape: &Shape) -> String {
    let thickness = shape.width.min(shape.height) * 0.22;
    let turn_x = shape.x + shape.width * 0.62;
    let head = (shape.width * 0.38).min(shape.height * 0.38);
    polygon_path(&[
        (shape.x, shape.y + shape.height),
        (shape.x, shape.y + shape.height - thickness),
        (turn_x - thickness, shape.y + shape.height - thickness),
        (turn_x - thickness, shape.y + head),
        (turn_x - head, shape.y + head),
        (turn_x, shape.y),
        (turn_x + head, shape.y + head),
        (turn_x + thickness, shape.y + head),
        (turn_x + thickness, shape.y + shape.height),
    ])
}

fn bent_up_arrow_path(shape: &Shape) -> String {
    let thickness = shape.width.min(shape.height) * 0.22;
    let turn_y = shape.y + shape.height * 0.62;
    let head = (shape.width * 0.38).min(shape.height * 0.38);
    polygon_path(&[
        (shape.x, turn_y - thickness),
        (shape.x + shape.width - head, turn_y - thickness),
        (shape.x + shape.width - head, turn_y - head),
        (shape.x + shape.width, turn_y),
        (shape.x + shape.width - head, turn_y + head),
        (shape.x + shape.width - head, turn_y + thickness),
        (shape.x + thickness, turn_y + thickness),
        (shape.x + thickness, shape.y + shape.height),
        (shape.x, shape.y + shape.height),
    ])
}

fn uturn_arrow_path(shape: &Shape) -> String {
    let thickness = shape.width.min(shape.height) * 0.18;
    let radius = (shape.width * 0.36).min(shape.height * 0.36);
    let head = (shape.width * 0.22).min(shape.height * 0.22);
    let inner = (radius - thickness).max(0.01);
    format!(
        "M {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} H {} L {} {} L {} {} H {} V {} A {} {} 0 0 0 {} {} H {} A {} {} 0 0 0 {} {} V {} Z",
        fmt(shape.x),
        fmt(shape.y + shape.height),
        fmt(shape.y + radius),
        fmt(radius),
        fmt(radius),
        fmt(shape.x + radius),
        fmt(shape.y),
        fmt(shape.x + shape.width - radius),
        fmt(radius),
        fmt(radius),
        fmt(shape.x + shape.width),
        fmt(shape.y + radius),
        fmt(shape.y + shape.height - head),
        fmt(shape.x + shape.width - head),
        fmt(shape.x + shape.width - head / 2.0),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width - head * 2.0),
        fmt(shape.y + shape.height - head),
        fmt(shape.x + shape.width - thickness),
        fmt(shape.y + radius),
        fmt(inner),
        fmt(inner),
        fmt(shape.x + shape.width - radius),
        fmt(shape.y + thickness),
        fmt(shape.x + radius),
        fmt(inner),
        fmt(inner),
        fmt(shape.x + thickness),
        fmt(shape.y + radius),
        fmt(shape.y + shape.height)
    )
}

fn curved_left_arrow_path(shape: &Shape) -> String {
    format!(
        "M {} {} C {} {} {} {} {} {} L {} {} L {} {} L {} {} L {} {} C {} {} {} {} {} {} Z",
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height * 0.2),
        fmt(shape.x + shape.width * 0.48),
        fmt(shape.y + shape.height * 0.16),
        fmt(shape.x + shape.width * 0.34),
        fmt(shape.y + shape.height * 0.42),
        fmt(shape.x + shape.width * 0.34),
        fmt(shape.y + shape.height * 0.62),
        fmt(shape.x + shape.width * 0.58),
        fmt(shape.y + shape.height * 0.62),
        fmt(shape.x + shape.width * 0.28),
        fmt(shape.y + shape.height),
        fmt(shape.x),
        fmt(shape.y + shape.height * 0.62),
        fmt(shape.x + shape.width * 0.2),
        fmt(shape.y + shape.height * 0.62),
        fmt(shape.x + shape.width * 0.2),
        fmt(shape.y + shape.height * 0.2),
        fmt(shape.x + shape.width * 0.52),
        fmt(shape.y),
        fmt(shape.x + shape.width),
        fmt(shape.y)
    )
}

fn curved_up_arrow_path(shape: &Shape) -> String {
    format!(
        "M {} {} C {} {} {} {} {} {} L {} {} L {} {} L {} {} L {} {} C {} {} {} {} {} {} Z",
        fmt(shape.x + shape.width * 0.8),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width * 0.84),
        fmt(shape.y + shape.height * 0.48),
        fmt(shape.x + shape.width * 0.58),
        fmt(shape.y + shape.height * 0.34),
        fmt(shape.x + shape.width * 0.38),
        fmt(shape.y + shape.height * 0.34),
        fmt(shape.x + shape.width * 0.38),
        fmt(shape.y + shape.height * 0.58),
        fmt(shape.x),
        fmt(shape.y + shape.height * 0.28),
        fmt(shape.x + shape.width * 0.38),
        fmt(shape.y),
        fmt(shape.x + shape.width * 0.38),
        fmt(shape.y + shape.height * 0.2),
        fmt(shape.x + shape.width * 0.8),
        fmt(shape.y + shape.height * 0.2),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height * 0.52),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height)
    )
}

fn curved_down_arrow_path(shape: &Shape) -> String {
    format!(
        "M {} {} C {} {} {} {} {} {} L {} {} L {} {} L {} {} L {} {} C {} {} {} {} {} {} Z",
        fmt(shape.x + shape.width * 0.2),
        fmt(shape.y),
        fmt(shape.x + shape.width * 0.16),
        fmt(shape.y + shape.height * 0.52),
        fmt(shape.x + shape.width * 0.42),
        fmt(shape.y + shape.height * 0.66),
        fmt(shape.x + shape.width * 0.62),
        fmt(shape.y + shape.height * 0.66),
        fmt(shape.x + shape.width * 0.62),
        fmt(shape.y + shape.height * 0.42),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height * 0.72),
        fmt(shape.x + shape.width * 0.62),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width * 0.62),
        fmt(shape.y + shape.height * 0.8),
        fmt(shape.x + shape.width * 0.2),
        fmt(shape.y + shape.height * 0.8),
        fmt(shape.x),
        fmt(shape.y + shape.height * 0.48),
        fmt(shape.x),
        fmt(shape.y)
    )
}

fn up_down_arrow_path(shape: &Shape) -> String {
    let left = shape.x + shape.width * 0.36;
    let right = shape.x + shape.width * 0.64;
    let head = shape.height * 0.3;
    polygon_path(&[
        (shape.x + shape.width / 2.0, shape.y),
        (shape.x + shape.width, shape.y + head),
        (right, shape.y + head),
        (right, shape.y + shape.height - head),
        (shape.x + shape.width, shape.y + shape.height - head),
        (shape.x + shape.width / 2.0, shape.y + shape.height),
        (shape.x, shape.y + shape.height - head),
        (left, shape.y + shape.height - head),
        (left, shape.y + head),
        (shape.x, shape.y + head),
    ])
}

fn circular_arrow_path(shape: &Shape) -> String {
    let center_x = shape.x + shape.width / 2.0;
    let center_y = shape.y + shape.height / 2.0;
    let outer_x = shape.width * 0.48;
    let outer_y = shape.height * 0.48;
    let inner_x = shape.width * 0.28;
    let inner_y = shape.height * 0.28;
    format!(
        "M {} {} A {} {} 0 1 1 {} {} L {} {} L {} {} L {} {} L {} {} A {} {} 0 1 0 {} {} Z",
        fmt(center_x),
        fmt(center_y - outer_y),
        fmt(outer_x),
        fmt(outer_y),
        fmt(center_x - outer_x * 0.78),
        fmt(center_y + outer_y * 0.62),
        fmt(shape.x + shape.width * 0.08),
        fmt(shape.y + shape.height * 0.76),
        fmt(shape.x),
        fmt(shape.y + shape.height * 0.38),
        fmt(shape.x + shape.width * 0.38),
        fmt(shape.y + shape.height * 0.48),
        fmt(shape.x + shape.width * 0.24),
        fmt(shape.y + shape.height * 0.57),
        fmt(inner_x),
        fmt(inner_y),
        fmt(center_x),
        fmt(center_y - inner_y)
    )
}

fn irregular_seal_path(shape: &Shape, alternate: bool) -> String {
    let center_x = shape.x + shape.width / 2.0;
    let center_y = shape.y + shape.height / 2.0;
    let mut points = Vec::with_capacity(24);
    for index in 0..24 {
        let angle = -PI / 2.0 + index as f64 * 2.0 * PI / 24.0;
        let radius = if alternate {
            [1.0, 0.73, 0.92, 0.81][index % 4]
        } else {
            [1.0, 0.82, 0.95, 0.76][index % 4]
        };
        points.push((
            center_x + shape.width / 2.0 * radius * angle.cos(),
            center_y + shape.height / 2.0 * radius * angle.sin(),
        ));
    }
    polygon_path(&points)
}

fn wave_path(shape: &Shape) -> String {
    let adjustment = shape
        .preset_adjustments
        .get("adj1")
        .copied()
        .unwrap_or(6_000.0)
        .clamp(0.0, 25_000.0)
        / 100_000.0;
    let amplitude = shape.height * (0.12 + adjustment);
    format!(
        "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} L {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} Z",
        fmt(shape.x),
        fmt(shape.y + amplitude),
        fmt(shape.x + shape.width * 0.25),
        fmt(shape.y - amplitude),
        fmt(shape.x + shape.width * 0.25),
        fmt(shape.y + amplitude * 2.0),
        fmt(shape.x + shape.width * 0.5),
        fmt(shape.y + amplitude),
        fmt(shape.x + shape.width * 0.75),
        fmt(shape.y - amplitude),
        fmt(shape.x + shape.width * 0.75),
        fmt(shape.y + amplitude * 2.0),
        fmt(shape.x + shape.width),
        fmt(shape.y + amplitude),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height - amplitude),
        fmt(shape.x + shape.width * 0.75),
        fmt(shape.y + shape.height + amplitude),
        fmt(shape.x + shape.width * 0.75),
        fmt(shape.y + shape.height - amplitude * 2.0),
        fmt(shape.x + shape.width * 0.5),
        fmt(shape.y + shape.height - amplitude),
        fmt(shape.x + shape.width * 0.25),
        fmt(shape.y + shape.height + amplitude),
        fmt(shape.x + shape.width * 0.25),
        fmt(shape.y + shape.height - amplitude * 2.0),
        fmt(shape.x),
        fmt(shape.y + shape.height - amplitude)
    )
}

fn action_button_forward_path(shape: &Shape) -> String {
    let radius = shape.width.min(shape.height) * 0.14;
    format!(
        "M {} {} H {} Q {} {} {} {} V {} Q {} {} {} {} H {} Q {} {} {} {} V {} Q {} {} {} {} Z M {} {} L {} {} L {} {} Z",
        fmt(shape.x + radius),
        fmt(shape.y),
        fmt(shape.x + shape.width - radius),
        fmt(shape.x + shape.width),
        fmt(shape.y),
        fmt(shape.x + shape.width),
        fmt(shape.y + radius),
        fmt(shape.y + shape.height - radius),
        fmt(shape.x + shape.width),
        fmt(shape.y + shape.height),
        fmt(shape.x + shape.width - radius),
        fmt(shape.y + shape.height),
        fmt(shape.x + radius),
        fmt(shape.x),
        fmt(shape.y + shape.height),
        fmt(shape.x),
        fmt(shape.y + shape.height - radius),
        fmt(shape.y + radius),
        fmt(shape.x),
        fmt(shape.y),
        fmt(shape.x + radius),
        fmt(shape.y),
        fmt(shape.x + shape.width * 0.32),
        fmt(shape.y + shape.height * 0.22),
        fmt(shape.x + shape.width * 0.72),
        fmt(shape.y + shape.height / 2.0),
        fmt(shape.x + shape.width * 0.32),
        fmt(shape.y + shape.height * 0.78)
    )
}

fn wedge_round_rect_callout_path(shape: &Shape) -> String {
    let tip_x = shape.x
        + shape.width / 2.0
        + shape.width
            * shape
                .preset_adjustments
                .get("adj1")
                .copied()
                .unwrap_or(-20_833.0)
            / 100_000.0;
    let tip_y = shape.y
        + shape.height / 2.0
        + shape.height
            * shape
                .preset_adjustments
                .get("adj2")
                .copied()
                .unwrap_or(62_500.0)
            / 100_000.0;
    let radius = (shape.width.min(shape.height)
        * shape
            .preset_adjustments
            .get("adj3")
            .copied()
            .unwrap_or(16_667.0)
        / 100_000.0)
        .clamp(0.0, shape.width.min(shape.height) / 2.0);
    let dx = (tip_x - (shape.x + shape.width / 2.0)) / shape.width.max(1e-12);
    let dy = (tip_y - (shape.y + shape.height / 2.0)) / shape.height.max(1e-12);
    let right = shape.x + shape.width;
    let bottom = shape.y + shape.height;
    if dx.abs() > dy.abs() && dx < 0.0 {
        let center = tip_y.clamp(shape.y + radius, bottom - radius);
        let half = (shape.height * 0.1).min((center - shape.y).min(bottom - center));
        format!(
            "M {} {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} L {} {} L {} {} Z",
            fmt(shape.x),
            fmt(shape.y + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x + radius),
            fmt(shape.y),
            fmt(right - radius),
            fmt(radius),
            fmt(radius),
            fmt(right),
            fmt(shape.y + radius),
            fmt(bottom - radius),
            fmt(radius),
            fmt(radius),
            fmt(right - radius),
            fmt(bottom),
            fmt(shape.x + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x),
            fmt(bottom - radius),
            fmt(center + half),
            fmt(tip_x),
            fmt(tip_y),
            fmt(shape.x),
            fmt(center - half)
        )
    } else if dx.abs() > dy.abs() {
        let center = tip_y.clamp(shape.y + radius, bottom - radius);
        let half = (shape.height * 0.1).min((center - shape.y).min(bottom - center));
        format!(
            "M {} {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} L {} {} L {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} Z",
            fmt(shape.x),
            fmt(shape.y + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x + radius),
            fmt(shape.y),
            fmt(right - radius),
            fmt(radius),
            fmt(radius),
            fmt(right),
            fmt(shape.y + radius),
            fmt(center - half),
            fmt(tip_x),
            fmt(tip_y),
            fmt(right),
            fmt(center + half),
            fmt(bottom - radius),
            fmt(radius),
            fmt(radius),
            fmt(right - radius),
            fmt(bottom),
            fmt(shape.x + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x),
            fmt(bottom - radius)
        )
    } else if dy < 0.0 {
        let center = tip_x.clamp(shape.x + radius, right - radius);
        let half = (shape.width * 0.1).min((center - shape.x).min(right - center));
        format!(
            "M {} {} A {} {} 0 0 1 {} {} H {} L {} {} L {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} Z",
            fmt(shape.x),
            fmt(shape.y + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x + radius),
            fmt(shape.y),
            fmt(center - half),
            fmt(tip_x),
            fmt(tip_y),
            fmt(center + half),
            fmt(shape.y),
            fmt(right - radius),
            fmt(radius),
            fmt(radius),
            fmt(right),
            fmt(shape.y + radius),
            fmt(bottom - radius),
            fmt(radius),
            fmt(radius),
            fmt(right - radius),
            fmt(bottom),
            fmt(shape.x + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x),
            fmt(bottom - radius)
        )
    } else {
        let center = tip_x.clamp(shape.x + radius, right - radius);
        let half = (shape.width * 0.1).min((center - shape.x).min(right - center));
        format!(
            "M {} {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} L {} {} L {} {} H {} A {} {} 0 0 1 {} {} Z",
            fmt(shape.x),
            fmt(shape.y + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x + radius),
            fmt(shape.y),
            fmt(right - radius),
            fmt(radius),
            fmt(radius),
            fmt(right),
            fmt(shape.y + radius),
            fmt(bottom - radius),
            fmt(radius),
            fmt(radius),
            fmt(right - radius),
            fmt(bottom),
            fmt(center + half),
            fmt(tip_x),
            fmt(tip_y),
            fmt(center - half),
            fmt(bottom),
            fmt(shape.x + radius),
            fmt(radius),
            fmt(radius),
            fmt(shape.x),
            fmt(bottom - radius)
        )
    }
}

fn wedge_ellipse_callout_path(shape: &Shape) -> String {
    let dx = shape.width
        * shape
            .preset_adjustments
            .get("adj1")
            .copied()
            .unwrap_or(-20_833.0)
        / 100_000.0;
    let dy = shape.height
        * shape
            .preset_adjustments
            .get("adj2")
            .copied()
            .unwrap_or(62_500.0)
        / 100_000.0;
    let center_x = shape.x + shape.width / 2.0;
    let center_y = shape.y + shape.height / 2.0;
    let angle = (dy * shape.width).atan2(dx * shape.height);
    let half = 11.0_f64.to_radians();
    let radius_x = shape.width / 2.0;
    let radius_y = shape.height / 2.0;
    let start = angle + half;
    let end = angle - half;
    format!(
        "M {} {} L {} {} A {} {} 0 1 1 {} {} Z",
        fmt(center_x + dx),
        fmt(center_y + dy),
        fmt(center_x + radius_x * start.cos()),
        fmt(center_y + radius_y * start.sin()),
        fmt(radius_x),
        fmt(radius_y),
        fmt(center_x + radius_x * end.cos()),
        fmt(center_y + radius_y * end.sin())
    )
}

fn border_callout_path(shape: &Shape) -> String {
    let start_x = shape.x
        + shape.width * shape.preset_adjustments.get("adj1").copied().unwrap_or(0.0) / 100_000.0;
    let start_y = shape.y
        + shape.height * shape.preset_adjustments.get("adj2").copied().unwrap_or(0.0) / 100_000.0;
    let end_x = shape.x
        + shape.width
            * shape
                .preset_adjustments
                .get("adj3")
                .copied()
                .unwrap_or(112_500.0)
            / 100_000.0;
    let end_y = shape.y
        + shape.height
            * shape
                .preset_adjustments
                .get("adj4")
                .copied()
                .unwrap_or(-38_333.0)
            / 100_000.0;
    format!(
        "{} M {} {} L {} {}",
        rectangle_path(shape.x, shape.y, shape.width, shape.height),
        fmt(start_x),
        fmt(start_y),
        fmt(end_x),
        fmt(end_y)
    )
}

fn wedge_rect_callout_path(shape: &Shape) -> String {
    let width = shape.width;
    let height = shape.height;
    let adjustment_x = shape
        .preset_adjustments
        .get("adj1")
        .copied()
        .unwrap_or(-20_833.0);
    let adjustment_y = shape
        .preset_adjustments
        .get("adj2")
        .copied()
        .unwrap_or(62_500.0);
    let dx_position = width * adjustment_x / 100_000.0;
    let dy_position = height * adjustment_y / 100_000.0;
    let x_position = width / 2.0 + dx_position;
    let y_position = height / 2.0 + dy_position;
    let diagonal_x = dx_position * height / width.max(1e-12);
    let distance_difference = dy_position.abs() - diagonal_x.abs();
    let x_group_1 = if dx_position > 0.0 { 7.0 } else { 2.0 };
    let x_group_2 = if dx_position > 0.0 { 10.0 } else { 5.0 };
    let x1 = width * x_group_1 / 12.0;
    let x2 = width * x_group_2 / 12.0;
    let y_group_1 = if dy_position > 0.0 { 7.0 } else { 2.0 };
    let y_group_2 = if dy_position > 0.0 { 10.0 } else { 5.0 };
    let y1 = height * y_group_1 / 12.0;
    let y2 = height * y_group_2 / 12.0;
    let left_tip_x = if dx_position > 0.0 { 0.0 } else { x_position };
    let left_x = if distance_difference > 0.0 {
        0.0
    } else {
        left_tip_x
    };
    let top_tip_x = if dy_position > 0.0 { x1 } else { x_position };
    let top_x = if distance_difference > 0.0 {
        top_tip_x
    } else {
        x1
    };
    let right_tip_x = if dx_position > 0.0 { x_position } else { width };
    let right_x = if distance_difference > 0.0 {
        width
    } else {
        right_tip_x
    };
    let bottom_tip_x = if dy_position > 0.0 { x_position } else { x1 };
    let bottom_x = if distance_difference > 0.0 {
        bottom_tip_x
    } else {
        x1
    };
    let left_tip_y = if dx_position > 0.0 { y1 } else { y_position };
    let left_y = if distance_difference > 0.0 {
        y1
    } else {
        left_tip_y
    };
    let top_tip_y = if dy_position > 0.0 { 0.0 } else { y_position };
    let top_y = if distance_difference > 0.0 {
        top_tip_y
    } else {
        0.0
    };
    let right_tip_y = if dx_position > 0.0 { y_position } else { y1 };
    let right_y = if distance_difference > 0.0 {
        y1
    } else {
        right_tip_y
    };
    let bottom_tip_y = if dy_position > 0.0 {
        y_position
    } else {
        height
    };
    let bottom_y = if distance_difference > 0.0 {
        bottom_tip_y
    } else {
        height
    };
    let point = |x: f64, y: f64| (shape.x + x, shape.y + y);
    polygon_path(&[
        point(0.0, 0.0),
        point(x1, 0.0),
        point(top_x, top_y),
        point(x2, 0.0),
        point(width, 0.0),
        point(width, y1),
        point(right_x, right_y),
        point(width, y2),
        point(width, height),
        point(x2, height),
        point(bottom_x, bottom_y),
        point(x1, height),
        point(0.0, height),
        point(0.0, y2),
        point(left_x, left_y),
        point(0.0, y1),
    ])
}

pub(super) fn rectangle_path(x: f64, y: f64, width: f64, height: f64) -> String {
    format!(
        "M {} {} H {} V {} H {} Z",
        fmt(x),
        fmt(y),
        fmt(x + width),
        fmt(y + height),
        fmt(x)
    )
}

fn selective_round_rect_path(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    rounded: [bool; 4],
) -> String {
    let radius = width.min(height) * 0.1;
    let [top_left, top_right, bottom_right, bottom_left] = rounded;
    format!(
        "M {} {} H {} {} V {} {} H {} {} V {} {} Z",
        fmt(if top_left { x + radius } else { x }),
        fmt(y),
        fmt(if top_right {
            x + width - radius
        } else {
            x + width
        }),
        if top_right {
            format!(
                "A {} {} 0 0 1 {} {}",
                fmt(radius),
                fmt(radius),
                fmt(x + width),
                fmt(y + radius)
            )
        } else {
            String::new()
        },
        fmt(if bottom_right {
            y + height - radius
        } else {
            y + height
        }),
        if bottom_right {
            format!(
                "A {} {} 0 0 1 {} {}",
                fmt(radius),
                fmt(radius),
                fmt(x + width - radius),
                fmt(y + height)
            )
        } else {
            String::new()
        },
        fmt(if bottom_left { x + radius } else { x }),
        if bottom_left {
            format!(
                "A {} {} 0 0 1 {} {}",
                fmt(radius),
                fmt(radius),
                fmt(x),
                fmt(y + height - radius)
            )
        } else {
            String::new()
        },
        fmt(if top_left { y + radius } else { y }),
        if top_left {
            format!(
                "A {} {} 0 0 1 {} {}",
                fmt(radius),
                fmt(radius),
                fmt(x + radius),
                fmt(y)
            )
        } else {
            String::new()
        },
    )
}

fn polygon_path(points: &[(f64, f64)]) -> String {
    let Some((first, rest)) = points.split_first() else {
        return String::new();
    };
    let mut path = format!("M {} {}", fmt(first.0), fmt(first.1));
    for point in rest {
        path.push_str(&format!(" L {} {}", fmt(point.0), fmt(point.1)));
    }
    path.push_str(" Z");
    path
}

fn regular_polygon_path(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    sides: usize,
    angle_degrees: f64,
) -> String {
    let center_x = x + width / 2.0;
    let center_y = y + height / 2.0;
    let points = (0..sides)
        .map(|index| {
            let angle = (angle_degrees + index as f64 * 360.0 / sides as f64) * PI / 180.0;
            (
                center_x + angle.cos() * width / 2.0,
                center_y + angle.sin() * height / 2.0,
            )
        })
        .collect::<Vec<_>>();
    polygon_path(&points)
}

fn arrow_path(x: f64, y: f64, width: f64, height: f64, quarter_turns: usize) -> String {
    let points = [
        (0.0, 0.25),
        (0.62, 0.25),
        (0.62, 0.0),
        (1.0, 0.5),
        (0.62, 1.0),
        (0.62, 0.75),
        (0.0, 0.75),
    ]
    .map(|(mut px, mut py)| {
        for _ in 0..quarter_turns {
            (px, py) = (1.0 - py, px);
        }
        (x + px * width, y + py * height)
    });
    polygon_path(&points)
}

fn plus_path(x: f64, y: f64, width: f64, height: f64) -> String {
    polygon_path(&[
        (x + width * 0.35, y),
        (x + width * 0.65, y),
        (x + width * 0.65, y + height * 0.35),
        (x + width, y + height * 0.35),
        (x + width, y + height * 0.65),
        (x + width * 0.65, y + height * 0.65),
        (x + width * 0.65, y + height),
        (x + width * 0.35, y + height),
        (x + width * 0.35, y + height * 0.65),
        (x, y + height * 0.65),
        (x, y + height * 0.35),
        (x + width * 0.35, y + height * 0.35),
    ])
}

fn star_path(x: f64, y: f64, width: f64, height: f64, points: usize) -> String {
    let center_x = x + width / 2.0;
    let center_y = y + height / 2.0;
    let vertices = (0..points * 2)
        .map(|index| {
            let radius = if index % 2 == 0 { 1.0 } else { 0.4 };
            let angle = (-90.0 + index as f64 * 180.0 / points as f64) * PI / 180.0;
            (
                center_x + angle.cos() * width / 2.0 * radius,
                center_y + angle.sin() * height / 2.0 * radius,
            )
        })
        .collect::<Vec<_>>();
    polygon_path(&vertices)
}
