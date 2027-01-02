//! Outlines of DrawingML shapes: custom geometry (`<a:custGeom>`) and the
//! preset shapes (`<a:prstGeom>`), as SVG path data.

use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;

use super::presets::defined_preset_path;
use super::{CustomGeometryCommand, EMU_PER_POINT, Shape, fmt};

pub(super) fn custom_geometry_path(shape: &Shape) -> Option<String> {
    let mut output = String::new();
    for geometry in &shape.custom_paths {
        if geometry.commands.is_empty() {
            continue;
        }
        // A path without a size of its own, as SmartArt writes its connecting
        // lines, is drawn in the shape's own units.
        let extent = |size: f64, shape_size: f64| {
            if size > 0.0 {
                size.max(1.0)
            } else {
                (shape_size * EMU_PER_POINT).max(1.0)
            }
        };
        let coordinate_width = extent(geometry.width, shape.width);
        let coordinate_height = extent(geometry.height, shape.height);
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
                    .abs();
                    visiting.clear();
                    let height_radius = custom_geometry_value(
                        height_radius,
                        coordinate_width,
                        coordinate_height,
                        &shape.custom_guides,
                        &mut visiting,
                        0,
                    )?
                    .abs();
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
                    let start = ellipse_parameter(start_degrees, width_radius, height_radius);
                    let end = ellipse_parameter(
                        start_degrees + sweep_degrees,
                        width_radius,
                        height_radius,
                    );
                    let width_radius = width_radius / coordinate_width * shape.width;
                    let height_radius = height_radius / coordinate_height * shape.height;
                    let center = (
                        current_point.0 - width_radius * start.cos(),
                        current_point.1 - height_radius * start.sin(),
                    );
                    let sweep_flag = usize::from(sweep_degrees >= 0.0);
                    if sweep_degrees.abs() >= 359.999 {
                        let middle = f64::midpoint(start, end);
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
                    let endpoint = (
                        center.0 + width_radius * end.cos(),
                        center.1 + height_radius * end.sin(),
                    );
                    output.push_str(&format!(
                        " A {} {} 0 {} {} {} {}",
                        fmt(width_radius),
                        fmt(height_radius),
                        usize::from((end - start).abs() > PI && sweep_degrees.abs() < 359.999),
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

/// The angle that puts `(width * cos, height * sin)` in the direction
/// `degrees` from the middle of an ellipse. DrawingML gives the direction;
/// the two are the same on a circle.
fn ellipse_parameter(degrees: f64, width_radius: f64, height_radius: f64) -> f64 {
    let direction = degrees.to_radians();
    let parameter =
        (width_radius * direction.sin()).atan2(height_radius * direction.cos()) - direction;
    direction + (parameter + PI).rem_euclid(2.0 * PI) - PI
}

pub(super) fn custom_geometry_value(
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
    // A guide of the file may have the name of one that every shape has.
    let own = guides.contains_key(token) && !visiting.contains(token);
    if builtin.is_some() && !own {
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
    let value =
        evaluate_custom_geometry_formula(formula, width, height, guides, visiting, depth + 1);
    visiting.remove(token);
    value
}

/// What one formula comes to, where the guides it uses are known.
pub(super) fn guide_value(
    formula: &str,
    width: f64,
    height: f64,
    guides: &HashMap<String, String>,
) -> Option<f64> {
    evaluate_custom_geometry_formula(formula, width, height, guides, &mut HashSet::new(), 1)
}

fn evaluate_custom_geometry_formula(
    formula: &str,
    width: f64,
    height: f64,
    guides: &HashMap<String, String>,
    visiting: &mut HashSet<String>,
    depth: usize,
) -> Option<f64> {
    let parts = formula.split_whitespace().collect::<Vec<_>>();
    let value = |index: usize, visiting: &mut HashSet<String>| {
        custom_geometry_value(parts.get(index)?, width, height, guides, visiting, depth)
    };
    match *parts.first()? {
        "val" => value(1, visiting),
        "*/" => {
            let divisor = value(3, visiting)?;
            let product = value(1, visiting)? * value(2, visiting)?;
            Some(if divisor == 0.0 {
                0.0
            } else {
                product / divisor
            })
        }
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
            let value = value(2, visiting)?;
            Some(if value < minimum {
                minimum
            } else if value > maximum {
                maximum
            } else {
                value
            })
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
    // The simplest are written with the fewest commands.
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
            let adjust = shape.preset_adjustments.get("adj").copied();
            let radius =
                width.min(height) * adjust.unwrap_or(16_667.0).clamp(0.0, 50_000.0) / 100_000.0;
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
        "line" | "straightConnector1" => format!(
            "M {} {} L {} {}",
            fmt(x),
            fmt(y),
            fmt(x + width),
            fmt(y + height)
        ),
        _ => {
            return defined_preset_path(shape).map_or_else(
                || (rectangle_path(x, y, width, height), false),
                |path| (path, true),
            );
        }
    };
    (result, true)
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
