//! The preset shapes of DrawingML, as ECMA-376 defines them: guides computed
//! from the size of the shape and its adjust handles, paths through them, and
//! the rectangle that holds the text. They are drawn by the same code as a
//! custom geometry. `preset_shapes.txt` says how they are written down.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use super::geometry::{custom_geometry_path, custom_geometry_value, guide_value};
use super::{CustomGeometryCommand, CustomGeometryPath, EMU_PER_POINT, Shape};

struct Preset {
    /// Left, top, right and bottom of the text, `""` for the whole shape.
    rectangle: &'static str,
    guides: &'static str,
    paths: Vec<&'static str>,
}

fn presets() -> &'static HashMap<&'static str, Preset> {
    static PRESETS: OnceLock<HashMap<&str, Preset>> = OnceLock::new();
    PRESETS.get_or_init(|| {
        include_str!("preset_shapes.txt")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut parts = line.split('|');
                let name = parts.next()?;
                Some((
                    name,
                    Preset {
                        rectangle: parts.next()?,
                        guides: parts.next()?,
                        paths: parts.collect(),
                    },
                ))
            })
            .collect()
    })
}

/// How much lighter or darker than the fill a path is that says so.
pub(super) fn preset_shade(fill: &str) -> f64 {
    match fill {
        "darken" => -0.4,
        "darkenLess" => -0.2,
        "lightenLess" => 0.2,
        "lighten" => 0.4,
        _ => 0.0,
    }
}

/// What the guides come to for the size of `shape`, with the adjustments it
/// makes itself. Each guide may use those before it.
fn resolved_guides(guides: &str, shape: &Shape) -> HashMap<String, String> {
    let (width, height) = (shape.width * EMU_PER_POINT, shape.height * EMU_PER_POINT);
    let adjustment = |name: &str| {
        // A shape with one handle may name it `adj` or `adj1`.
        let other = match name {
            "adj" => "adj1",
            "adj1" => "adj",
            name => name,
        };
        [name, other]
            .into_iter()
            .filter(|name| name.starts_with("adj"))
            .find_map(|name| shape.preset_adjustments.get(name))
    };
    let mut values = HashMap::new();
    for (name, formula) in guides.split(';').filter_map(|guide| guide.split_once('=')) {
        let value = adjustment(name)
            .copied()
            .or_else(|| guide_value(formula, width, height, &values));
        if let Some(value) = value.filter(|value| value.is_finite()) {
            values.insert(name.to_owned(), format!("val {value}"));
        }
    }
    values
}

/// `shape` with the paths and the guides of its preset in place of them.
fn as_custom_geometry(shape: &Shape) -> Option<Shape> {
    let preset = presets().get(shape.preset.as_str())?;
    Some(Shape {
        x: shape.x,
        y: shape.y,
        width: shape.width,
        height: shape.height,
        custom_geometry: true,
        custom_guides: resolved_guides(preset.guides, shape),
        custom_paths: preset.paths.iter().map(|path| parse_path(path)).collect(),
        ..Shape::default()
    })
}

/// The outline of `shape` when its preset is one that the standard defines.
pub(super) fn defined_preset_path(shape: &Shape) -> Option<String> {
    custom_geometry_path(&as_custom_geometry(shape)?)
}

/// Where `shape` holds its text, in points from its upper left corner:
/// left, top, right and bottom. `None` for the whole of the shape.
pub(super) fn text_rectangle(shape: &Shape) -> Option<(f64, f64, f64, f64)> {
    if shape.custom_geometry || shape.width <= 0.0 || shape.height <= 0.0 {
        return None;
    }
    let preset = presets().get(shape.preset.as_str())?;
    if preset.rectangle.is_empty() {
        return None;
    }
    let guides = resolved_guides(preset.guides, shape);
    let (width, height) = (shape.width * EMU_PER_POINT, shape.height * EMU_PER_POINT);
    let mut values = preset.rectangle.split(' ').map(|side| {
        custom_geometry_value(side, width, height, &guides, &mut HashSet::new(), 0)
            .filter(|value| value.is_finite())
            .map(|value| value / EMU_PER_POINT)
    });
    let mut side = || values.next().flatten();
    let (left, top, right, bottom) = (side()?, side()?, side()?, side()?);
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

/// A shape whose paths are not all filled and outlined alike.
#[derive(Default)]
pub(super) struct ShapeLayers {
    /// What is filled, and what is outlined, where that is not the whole.
    pub(super) filled: Option<String>,
    pub(super) outline: Option<String>,
    /// What is lighter or darker than the fill, and how much.
    pub(super) shades: Vec<(String, f64)>,
}

pub(super) fn shape_layers(shape: &Shape) -> ShapeLayers {
    if shape.custom_geometry {
        let paths = &shape.custom_paths;
        if paths
            .iter()
            .all(|path| !path.unfilled && !path.unstroked && path.shade == 0.0)
        {
            return ShapeLayers::default();
        }
        let outline = |paths: Vec<CustomGeometryPath>| {
            custom_geometry_path(&Shape {
                custom_paths: paths,
                custom_guides: shape.custom_guides.clone(),
                x: shape.x,
                y: shape.y,
                width: shape.width,
                height: shape.height,
                ..Shape::default()
            })
            .unwrap_or_default()
        };
        let those = |keep: &dyn Fn(&CustomGeometryPath) -> bool| {
            outline(paths.iter().filter(|path| keep(path)).cloned().collect())
        };
        return ShapeLayers {
            filled: Some(those(&|path| !path.unfilled)),
            outline: Some(those(&|path| !path.unstroked)),
            shades: paths
                .iter()
                .filter(|path| path.shade != 0.0)
                .map(|path| (outline(vec![path.clone()]), path.shade))
                .collect(),
        };
    }
    if is_one_path(&shape.preset) {
        return ShapeLayers::default();
    }
    as_custom_geometry(shape).map_or_else(ShapeLayers::default, |shape| shape_layers(&shape))
}

/// Whether the preset is drawn by one path that is filled and outlined.
fn is_one_path(preset: &str) -> bool {
    presets().get(preset).is_none_or(|preset| {
        preset.paths.len() == 1
            && !["nofill", "noline", "lighten", "darken"]
                .iter()
                .any(|word| preset.paths[0].contains(word))
    })
}

fn parse_path(source: &str) -> CustomGeometryPath {
    let mut path = CustomGeometryPath {
        unfilled: false,
        unstroked: false,
        shade: 0.0,
        width: 0.0,
        height: 0.0,
        commands: Vec::new(),
    };
    let mut tokens = source.split_whitespace().map(str::to_owned);
    let mut next = || tokens.next();
    while let Some(token) = next() {
        let mut point = || Some((next()?, next()?));
        let command = match token.as_str() {
            "M" => point().map(|to| CustomGeometryCommand::Move(vec![to])),
            "L" => point().map(|to| CustomGeometryCommand::Line(vec![to])),
            "C" => (|| {
                Some(CustomGeometryCommand::Cubic(vec![
                    point()?,
                    point()?,
                    point()?,
                ]))
            })(),
            "Q" => (|| Some(CustomGeometryCommand::Quadratic(vec![point()?, point()?])))(),
            "A" => (|| {
                let (width_radius, height_radius) = point()?;
                let (start_angle, sweep_angle) = point()?;
                Some(CustomGeometryCommand::Arc {
                    width_radius,
                    height_radius,
                    start_angle,
                    sweep_angle,
                })
            })(),
            "Z" => Some(CustomGeometryCommand::Close),
            "nofill" => {
                path.unfilled = true;
                None
            }
            "noline" => {
                path.unstroked = true;
                None
            }
            "lighten" | "lightenLess" | "darken" | "darkenLess" => {
                path.shade = preset_shade(&token);
                None
            }
            size => {
                let mut sides = size.trim_start_matches('@').split(',');
                let mut side = || sides.next().and_then(|side| side.parse().ok());
                path.width = side().unwrap_or(0.0);
                path.height = side().unwrap_or(0.0);
                None
            }
        };
        path.commands.extend(command);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(preset: &str, width: f64, height: f64, adjustments: &[(&str, f64)]) -> String {
        defined_preset_path(&Shape {
            preset: preset.into(),
            width,
            height,
            preset_adjustments: adjustments
                .iter()
                .map(|(name, value)| ((*name).to_owned(), *value))
                .collect(),
            ..Shape::default()
        })
        .unwrap_or_else(|| panic!("{preset} has no outline"))
    }

    #[test]
    fn every_preset_resolves_all_of_its_guides() {
        assert_eq!(presets().len(), 187);
        for name in presets().keys() {
            for (width, height) in [(120.0, 60.0), (40.0, 90.0)] {
                let path = outline(name, width, height, &[]);
                assert!(path.starts_with('M'), "{name}: {path}");
                assert!(!path.contains("NaN") && !path.contains("inf"), "{path}");
            }
        }
    }

    #[test]
    fn the_point_of_a_process_arrow_depends_on_its_height() {
        // Half the shorter side by default, whatever the width.
        assert_eq!(
            outline("homePlate", 200.0, 40.0, &[]),
            "M 0 0 L 180 0 L 200 20 L 180 40 L 0 40 Z"
        );
        assert_eq!(
            outline("chevron", 200.0, 40.0, &[("adj", 25_000.0)]),
            "M 0 0 L 190 0 L 200 20 L 190 40 L 0 40 L 10 20 Z"
        );
        assert_eq!(
            outline("rightArrow", 100.0, 40.0, &[("adj1", 100_000.0)]),
            "M 0 0 L 80 0 L 80 0 L 100 20 L 80 40 L 80 40 L 0 40 Z"
        );
    }

    #[test]
    fn a_flowchart_document_has_a_wavy_foot() {
        let path = outline("flowChartDocument", 216.0, 216.0, &[]);
        assert_eq!(
            path,
            "M 0 0 L 216 0 L 216 173.22 C 108 173.22 108 239.22 0 201.72 Z"
        );
    }

    fn rectangle(preset: &str, width: f64, height: f64) -> [f64; 4] {
        let (left, top, right, bottom) = text_rectangle(&Shape {
            preset: preset.into(),
            width,
            height,
            ..Shape::default()
        })
        .unwrap_or_else(|| panic!("{preset} has no text rectangle"));
        [left, top, right, bottom].map(|value| (value * 100.0).round() / 100.0)
    }

    #[test]
    fn text_keeps_out_of_corners_and_tips() {
        assert_eq!(
            rectangle("roundRect", 200.0, 100.0),
            [4.88, 4.88, 195.12, 95.12]
        );
        assert_eq!(
            rectangle("ellipse", 100.0, 40.0),
            [14.64, 5.86, 85.36, 34.14]
        );
        assert_eq!(rectangle("homePlate", 200.0, 40.0), [0.0, 0.0, 190.0, 40.0]);
        assert_eq!(
            rectangle("rightArrow", 100.0, 40.0),
            [0.0, 10.0, 90.0, 30.0]
        );
        assert_eq!(rectangle("can", 100.0, 100.0), [0.0, 25.0, 100.0, 87.5]);
    }
}
