//! A planner's path brought back onto the drawing.
//!
//! A path is drawn only when it says it succeeded, has at least two poses,
//! is in the map's frame and names the calibration revision (and, if it
//! gives one, the geometry revision) the map was built with, and when the
//! map files and the drawing are the ones the manifest recorded. A failed
//! plan is reported as a failure, never as an empty path. Where the path
//! crosses occupied, unknown or keepout cells of the written map is
//! reported; it is still drawn, because it is the planner's answer.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::nav2::{self, Occupancy};
use super::{Check, Manifest, RegionClass, Status, load_manifest, manifest_path, round, sha256};
use crate::error::{Error, Result};
use crate::fabrication::SourceFormat;
use crate::sdk::geometry::apply;
use crate::xml_escape::quoted as escape;

/// What happened to a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayStatus {
    /// Drawn onto the drawing.
    Drawn,
    /// The planner reports failure: nothing is drawn as a path.
    PlanningFailed,
    /// Not drawn: another frame or revision, a changed map or drawing, no
    /// outcome, or too few poses.
    Refused,
}

/// Cells of the written map under the path, each counted once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathCells {
    pub free: usize,
    pub occupied: usize,
    pub unknown: usize,
    pub keepout: usize,
    /// Path samples outside the map.
    pub outside: usize,
}

/// The result of [`overlay`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayReport {
    pub status: OverlayStatus,
    pub checks: Vec<Check>,
    /// The SVG written, if any.
    pub output: Option<String>,
    pub frame_id: Option<String>,
    pub calibration_revision: Option<String>,
    pub planner_status: Option<String>,
    pub planner: Option<String>,
    pub poses: usize,
    pub length_m: Option<f64>,
    pub cells: Option<PathCells>,
}

struct PathDocument {
    frame_id: Option<String>,
    calibration_revision: Option<String>,
    geometry_revision: Option<String>,
    status: Option<String>,
    reason: Option<String>,
    planner: Option<String>,
    poses: Vec<[f64; 2]>,
}

fn read_path(value: &Value) -> std::result::Result<PathDocument, String> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    if let Some(schema) = value["schema"].as_str()
        && schema != super::PATH_SCHEMA
    {
        return Err(format!(
            "schema is {schema:?}, not {:?}",
            super::PATH_SCHEMA
        ));
    }
    let mut poses = Vec::new();
    for (index, item) in value["poses"].as_array().into_iter().flatten().enumerate() {
        let position = if let Some([x, y, ..]) = item.as_array().map(Vec::as_slice) {
            (x.as_f64(), y.as_f64())
        } else if item.get("pose").is_some() {
            let p = &item["pose"]["position"];
            (p["x"].as_f64(), p["y"].as_f64())
        } else {
            (item["x"].as_f64(), item["y"].as_f64())
        };
        match position {
            (Some(x), Some(y)) if x.is_finite() && y.is_finite() => poses.push([x, y]),
            _ => return Err(format!("poses[{index}] has no x and y")),
        }
    }
    Ok(PathDocument {
        frame_id: text(&value["frame_id"]).or_else(|| text(&value["header"]["frame_id"])),
        calibration_revision: text(&value["calibration_revision"]),
        geometry_revision: text(&value["geometry_revision"]),
        status: text(&value["status"]),
        reason: text(&value["reason"]),
        planner: text(&value["planner"]),
        poses,
    })
}

fn colour(class: RegionClass) -> (&'static str, &'static str) {
    // (fill, stroke)
    match class {
        RegionClass::Free => ("#eef6ee", "#9ab89a"),
        RegionClass::Unknown => ("#d0d0d0", "#909090"),
        RegionClass::Wall => ("#3a3a3a", "#3a3a3a"),
        RegionClass::Opening => ("#ffffff", "#5c9e5c"),
        RegionClass::Obstacle => ("#6b6b6b", "#4a4a4a"),
        RegionClass::Keepout => ("#f2b8b5", "#c62828"),
        RegionClass::WorkCell => ("none", "#1565c0"),
        RegionClass::Dock | RegionClass::Waypoint => ("#ffb300", "#8d6e00"),
    }
}

/// Six decimals, written the way every SVG writer here does (`crate::svg::number`).
fn num(v: f64) -> String {
    crate::svg::number(v, 6)
}

/// The regions as a picture in drawing units.
fn regions_svg(manifest: &Manifest, unit: f64) -> String {
    let mut out = String::new();
    let order = [
        RegionClass::Free,
        RegionClass::Unknown,
        RegionClass::Keepout,
        RegionClass::Wall,
        RegionClass::Obstacle,
        RegionClass::Opening,
        RegionClass::WorkCell,
        RegionClass::Dock,
        RegionClass::Waypoint,
    ];
    for class in order {
        for region in manifest.regions.iter().filter(|r| r.class == class) {
            let (fill, stroke) = colour(class);
            let _ = write!(
                out,
                "<g id=\"{}\" data-class=\"{}\"><title>{} ({})</title>",
                escape(&format!("region-{}", region.id)),
                class.name(),
                escape(&region.id),
                class.name()
            );
            if let Some(thickness) = region.thickness_m {
                for contour in &region.contours {
                    let points: Vec<String> = contour
                        .points
                        .iter()
                        .map(|p| format!("{},{}", num(p[0]), num(p[1])))
                        .collect();
                    let _ = write!(
                        out,
                        "<{} points=\"{}\" fill=\"none\" stroke=\"{stroke}\" stroke-width=\"{}\" stroke-linecap=\"square\"/>",
                        if contour.closed {
                            "polygon"
                        } else {
                            "polyline"
                        },
                        points.join(" "),
                        num(thickness / unit)
                    );
                }
            } else if class.is_pose() {
                for contour in &region.contours {
                    let points: Vec<String> = contour
                        .points
                        .iter()
                        .map(|p| format!("{},{}", num(p[0]), num(p[1])))
                        .collect();
                    let _ = write!(
                        out,
                        "<{} points=\"{}\" fill=\"{}\" stroke=\"{stroke}\" stroke-width=\"{}\"/>",
                        if contour.closed {
                            "polygon"
                        } else {
                            "polyline"
                        },
                        points.join(" "),
                        if contour.closed { fill } else { "none" },
                        num(0.03 / unit)
                    );
                }
            } else {
                let mut d = String::new();
                for contour in region.contours.iter().filter(|c| c.closed) {
                    for (k, p) in contour.points.iter().enumerate() {
                        let _ = write!(
                            d,
                            "{}{} {} ",
                            if k == 0 { "M" } else { "L" },
                            num(p[0]),
                            num(p[1])
                        );
                    }
                    d.push_str("Z ");
                }
                let _ = write!(
                    out,
                    "<path d=\"{}\" fill=\"{fill}\" fill-rule=\"evenodd\" stroke=\"{stroke}\" stroke-width=\"{}\"/>",
                    d.trim_end(),
                    num(0.02 / unit)
                );
            }
            out.push_str("</g>");
        }
    }
    out
}

/// Draw `path` (a planner's result as JSON) onto the drawing of the build
/// in `dir`, writing an SVG to `output`. With `drawing`, an SVG that must
/// be the very file the map was built from, the path is added to it;
/// otherwise the regions are drawn from the manifest. The report says why
/// nothing was drawn, if nothing was.
pub fn overlay(
    dir: &Path,
    path: &Value,
    drawing: Option<&Path>,
    output: &Path,
) -> Result<OverlayReport> {
    let manifest = load_manifest(dir)?;
    let folder = manifest_path(dir)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut checks = Vec::new();
    let mut report = OverlayReport {
        status: OverlayStatus::Refused,
        checks: Vec::new(),
        output: None,
        frame_id: None,
        calibration_revision: None,
        planner_status: None,
        planner: None,
        poses: 0,
        length_m: None,
        cells: None,
    };
    let document = match read_path(path) {
        Ok(document) => document,
        Err(problem) => {
            report.checks.push(Check::error("path-invalid", problem));
            return Ok(report);
        }
    };
    report.frame_id = document.frame_id.clone();
    report.calibration_revision = document.calibration_revision.clone();
    report.planner_status = document.status.clone();
    report.planner = document.planner.clone();
    report.poses = document.poses.len();

    if manifest.status != Status::Ok {
        checks.push(Check::error(
            "map-refused",
            format!(
                "the map was not built successfully ({}): there is nothing to draw against",
                manifest.reasons.join("; ")
            ),
        ));
    }
    match &document.frame_id {
        Some(frame) if *frame == manifest.frame.frame_id => {}
        Some(frame) => checks.push(Check::error(
            "frame-mismatch",
            format!(
                "the path is in frame {frame:?} and the map in {:?}: transform it into the map frame first",
                manifest.frame.frame_id
            ),
        )),
        None => checks.push(Check::error(
            "frame-mismatch",
            "the path does not say its frame (frame_id or header.frame_id)",
        )),
    }
    let current = manifest.revision.calibration_revision.as_deref();
    match document.calibration_revision.as_deref() {
        None => checks.push(Check::error(
            "revision-missing",
            "the path does not name the calibration revision it was planned on, so it cannot be shown as a result for this drawing",
        )),
        Some(revision) if Some(revision) != current => checks.push(Check::error(
            "revision-mismatch",
            format!(
                "the path was planned on calibration {revision:?}, but this map uses {:?}: it is stale and is not drawn as a current result",
                current.unwrap_or("(none)")
            ),
        )),
        Some(_) => {}
    }
    if let Some(geometry) = &document.geometry_revision
        && *geometry != manifest.revision.geometry_revision
    {
        checks.push(Check::error(
            "revision-mismatch",
            "the path was planned on other geometry (geometry_revision differs): the drawing or its rules changed since",
        ));
    }
    for file in &manifest.files {
        let now = std::fs::read(folder.join(&file.path)).map(|b| sha256(&b));
        if now.as_deref().ok() != Some(file.sha256.as_str()) {
            checks.push(Check::error(
                "map-changed",
                format!(
                    "{} is not the file the manifest recorded: build the map again",
                    file.path
                ),
            ));
        }
    }
    let original = match drawing {
        Some(drawing) => {
            let bytes = std::fs::read(drawing)?;
            if sha256(&bytes) != manifest.source.sha256 {
                checks.push(Check::error(
                    "drawing-changed",
                    format!(
                        "{} is not the drawing the map was built from (SHA-256 differs)",
                        drawing.display()
                    ),
                ));
                None
            } else if manifest.source.format == SourceFormat::Svg {
                Some(String::from_utf8_lossy(&bytes).into_owned())
            } else {
                checks.push(Check::info(
                    "drawn-from-regions",
                    "the drawing is a DXF: the path is drawn over the regions from the manifest",
                ));
                None
            }
        }
        None => None,
    };
    match document.status.as_deref() {
        None => checks.push(Check::error(
            "status-missing",
            "the path does not say whether planning succeeded (status): a path without an outcome is not drawn as a result",
        )),
        Some("succeeded") => {
            if document.poses.len() < 2 {
                checks.push(Check::error(
                    "empty-path",
                    format!(
                        "planning reports success with {} pose(s): an empty path is not a route",
                        document.poses.len()
                    ),
                ));
            }
        }
        Some(other) => {
            checks.push(Check::error(
                "planning-failed",
                format!(
                    "the planner reports {other:?}{}: no path is drawn",
                    document
                        .reason
                        .as_ref()
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default()
                ),
            ));
            report.checks = checks;
            report.status = OverlayStatus::PlanningFailed;
            return Ok(report);
        }
    }
    if checks.iter().any(Check::is_error) {
        report.checks = checks;
        return Ok(report);
    }
    let (Some(to_drawing), Some(raster)) = (manifest.frame.map_to_drawing, &manifest.raster) else {
        return Err(Error::InvalidInput("the manifest has no transform".into()));
    };

    // Which cells the path passes through, read from the written files.
    let yaml = nav2::read_yaml(&std::fs::read_to_string(folder.join(super::MAP_YAML))?)
        .map_err(Error::InvalidInput)?;
    let image =
        nav2::read_pgm(&std::fs::read(folder.join(&yaml.image))?).map_err(Error::InvalidInput)?;
    let mask = match manifest.nav2.as_ref().and_then(|n| n.keepout.as_ref()) {
        Some(keepout) => {
            let y = nav2::read_yaml(&std::fs::read_to_string(folder.join(&keepout.mask_yaml))?)
                .map_err(Error::InvalidInput)?;
            let i = nav2::read_pgm(&std::fs::read(folder.join(&y.image))?)
                .map_err(Error::InvalidInput)?;
            Some((y, i))
        }
        None => None,
    };
    let step = raster.resolution / 4.0;
    let mut seen = BTreeSet::new();
    let mut cells = PathCells::default();
    let mut length = 0.0;
    for pair in document.poses.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let segment = (b[0] - a[0]).hypot(b[1] - a[1]);
        length += segment;
        let samples = ((segment / step).ceil() as usize).clamp(1, 1_000_000);
        for k in 0..=samples {
            let t = k as f64 / samples as f64;
            let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
            match yaml.pixel_of(&image, p) {
                None => cells.outside += 1,
                Some(cell) => {
                    if !seen.insert(cell) {
                        continue;
                    }
                    match yaml.occupancy_at(&image, p) {
                        Some(Occupancy::Free) => cells.free += 1,
                        Some(Occupancy::Occupied) => cells.occupied += 1,
                        _ => cells.unknown += 1,
                    }
                    if let Some((my, mi)) = &mask
                        && my.occupancy_at(mi, p) == Some(Occupancy::Occupied)
                    {
                        cells.keepout += 1;
                    }
                }
            }
        }
    }
    for (count, code, what) in [
        (cells.occupied, "path-crosses-occupied", "occupied"),
        (cells.unknown, "path-crosses-unknown", "unknown"),
        (cells.keepout, "path-crosses-keepout", "keepout"),
    ] {
        if count > 0 {
            checks.push(Check::warning(
                code,
                format!("the path passes through {count} {what} cell(s) of the written map"),
            ));
        }
    }
    if cells.outside > 0 {
        checks.push(Check::warning(
            "path-leaves-map",
            "part of the path is outside the map",
        ));
    }

    let unit = manifest.calibration.scale_m_per_unit.unwrap_or(1.0);
    let points: Vec<String> = document
        .poses
        .iter()
        .map(|p| {
            let d = apply(to_drawing, *p);
            format!("{},{}", num(d[0]), num(d[1]))
        })
        .collect();
    let start = apply(to_drawing, document.poses[0]);
    let goal = apply(to_drawing, document.poses[document.poses.len() - 1]);
    let mut group = String::new();
    let _ = write!(
        group,
        "<g id=\"docsvg-spatial-path\" data-frame-id=\"{}\" data-calibration-revision=\"{}\" data-geometry-revision=\"{}\" data-status=\"succeeded\"><title>{}</title><polyline points=\"{}\" fill=\"none\" stroke=\"#d81b60\" stroke-width=\"{}\" stroke-linejoin=\"round\" stroke-linecap=\"round\"/><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#2e7d32\"/><circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#d81b60\"/></g>",
        escape(&manifest.frame.frame_id),
        escape(current.unwrap_or("")),
        escape(&manifest.revision.geometry_revision),
        escape(&format!(
            "path from {}, {:.3} m",
            document.planner.as_deref().unwrap_or("a planner"),
            length
        )),
        points.join(" "),
        num(0.05 / unit),
        num(start[0]),
        num(start[1]),
        num(0.08 / unit),
        num(goal[0]),
        num(goal[1]),
        num(0.08 / unit),
    );
    let svg = match original {
        Some(text) => {
            let Some(at) = text.rfind("</svg>") else {
                return Err(Error::InvalidInput(
                    "the drawing has no closing </svg>".into(),
                ));
            };
            format!("{}{group}\n{}", &text[..at], &text[at..])
        }
        None => {
            let [x0, y0, x1, y1] = manifest.source.bounds.unwrap_or([0.0, 0.0, 1.0, 1.0]);
            let margin = 0.02 * (x1 - x0).max(y1 - y0);
            let (vx, vy, vw, vh) = (
                x0 - margin,
                y0 - margin,
                x1 - x0 + 2.0 * margin,
                y1 - y0 + 2.0 * margin,
            );
            let content = format!("{}{group}", regions_svg(&manifest, unit));
            let body = if manifest.source.format == SourceFormat::Svg {
                content
            } else {
                // DXF y points up.
                format!(
                    "<g transform=\"matrix(1 0 0 -1 0 {})\">{content}</g>",
                    num(y0 + y1)
                )
            };
            let pixels = 1200.0 / vw.max(vh).max(f64::MIN_POSITIVE);
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">\n<title>{}</title>\n{body}\n</svg>\n",
                num((vw * pixels).round()),
                num((vh * pixels).round()),
                num(vx),
                num(vy),
                num(vw),
                num(vh),
                escape(&format!(
                    "{} with a path in frame {}",
                    manifest.source.path, manifest.frame.frame_id
                ))
            )
        }
    };
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, svg)?;
    report.status = OverlayStatus::Drawn;
    report.checks = checks;
    report.output = Some(output.display().to_string());
    report.length_m = Some(round(length));
    report.cells = Some(cells);
    Ok(report)
}

#[cfg(test)]
mod number_tests {
    use super::num;

    #[test]
    fn map_numbers_keep_six_decimals_and_stay_readable_svg() {
        assert_eq!(num(0.123_456_78), "0.123457");
        assert_eq!(num(0.000_03), "0.00003");
        assert_eq!(num(1.5), "1.5");
        assert_eq!(num(2400.0), "2400");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(-0.000_000_1), "0");
        // These were written as `NaN` and `inf`, which no SVG reader accepts.
        assert_eq!(num(f64::NAN), "0");
        assert_eq!(num(f64::INFINITY), "0");
        assert_eq!(num(f64::NEG_INFINITY), "0");
    }
}
