//! Scenes from a drawing: one layout each, with its conditions.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Change, DrawingInfo, PLAN_SCHEMA, Plan, Region, SCENES_SCHEMA, SCHEMA_VERSION, Scene, SceneSet,
    SceneSpec, check_schema, invalid, plain,
};
use crate::condition::{ConditionOptions, MAX_REGIONS, Source, encode_png, export};
use crate::digest::sha256_hex;
use crate::motion::{TagAction, rewrite_tags};
use crate::{Error, Result};

/// At most this many scenes of one plan.
const MAX_SCENES: usize = 1000;
/// How far the probe that finds an element's coordinate system moves it.
const PROBE: f64 = 100.0;

/// A scene and its files by name.
#[derive(Clone, Debug)]
pub struct MadeScene {
    pub scene: Scene,
    pub files: BTreeMap<String, Vec<u8>>,
}

type Boxes = BTreeMap<String, [f64; 4]>;

/// The boxes of elements in the drawing's user units.
fn boxes<'a>(svg: &str, ids: impl Iterator<Item = &'a str>) -> Result<Boxes> {
    let page = Source::open(svg.as_bytes())?.page_rect;
    let tree = resvg::usvg::Tree::from_str(svg, &crate::reverse::system_render_options())
        .map_err(|problem| invalid(problem.to_string()))?;
    let (sx, sy) = (
        page.width / f64::from(tree.size().width()),
        page.height / f64::from(tree.size().height()),
    );
    Ok(ids
        .filter_map(|id| {
            let area = tree.node_by_id(id)?.abs_bounding_box();
            Some((
                id.to_owned(),
                [
                    f64::from(area.x()) * sx + page.x,
                    f64::from(area.y()) * sy + page.y,
                    f64::from(area.width()) * sx,
                    f64::from(area.height()) * sy,
                ],
            ))
        })
        .collect())
}

fn centre(svg: &str, id: &str) -> Result<[f64; 2]> {
    boxes(svg, std::iter::once(id))?
        .get(id)
        .map(|[x, y, w, h]| [x + w / 2.0, y + h / 2.0])
        .ok_or_else(|| invalid(format!("the drawing draws nothing with the id {id:?}")))
}

/// `svg` with a translation in front of the element's own transform.
fn translated(svg: &str, id: &str, by: [f64; 2]) -> Result<String> {
    rewrite_tags(
        svg,
        |tag| {
            if tag.id != Some(id) {
                return TagAction::default();
            }
            let mut attributes = tag.attributes.to_vec();
            let shift = format!("translate({} {})", by[0], by[1]);
            match attributes.iter_mut().find(|(name, _)| name == "transform") {
                Some((_, value)) => *value = format!("{shift} {value}"),
                None => attributes.push(("transform".into(), shift)),
            }
            TagAction {
                attributes: Some(attributes),
                ..Default::default()
            }
        },
        |_| None,
    )
    .map_err(invalid)
}

/// Moves an element by `by` on the page, whatever groups it is in: two probes
/// tell how its own coordinates lie on the page.
fn moved(svg: &str, id: &str, by: [f64; 2]) -> Result<String> {
    let from = centre(svg, id)?;
    let probe = |at: [f64; 2]| -> Result<[f64; 2]> {
        let to = centre(&translated(svg, id, at)?, id)?;
        Ok([(to[0] - from[0]) / PROBE, (to[1] - from[1]) / PROBE])
    };
    let (x, y) = (probe([PROBE, 0.0])?, probe([0.0, PROBE])?);
    let cannot = || {
        invalid(format!(
            "{id:?} cannot be moved: its place is not set by a transform attribute"
        ))
    };
    let inverse =
        crate::condition::invert([x[0], x[1], y[0], y[1], 0.0, 0.0]).ok_or_else(cannot)?;
    let own = [
        inverse[0] * by[0] + inverse[2] * by[1],
        inverse[1] * by[0] + inverse[3] * by[1],
    ];
    let result = translated(svg, id, own)?;
    let to = centre(&result, id)?;
    let off = (to[0] - from[0] - by[0]).hypot(to[1] - from[1] - by[1]);
    if off > 0.01 + 1e-3 * by[0].hypot(by[1]) {
        return Err(cannot());
    }
    Ok(result)
}

fn removed(svg: &str, id: &str) -> Result<String> {
    rewrite_tags(
        svg,
        |tag| TagAction {
            drop: tag.id == Some(id),
            ..Default::default()
        },
        |_| None,
    )
    .map_err(invalid)
}

fn added(svg: &str, id: &str, rect: [f64; 4], fill: &str) -> Result<String> {
    let [x, y, w, h] = rect;
    if !(rect.iter().all(|v| v.is_finite()) && w > 0.0 && h > 0.0) {
        return Err(invalid(format!("the rectangle of {id:?} has no area")));
    }
    if !(1..=64).contains(&fill.len())
        || !fill.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '#' | '(' | ')' | ',' | '%' | ' ' | '.')
        })
    {
        return Err(invalid(format!("the fill of {id:?} is not a color")));
    }
    let end = svg
        .rfind("</")
        .ok_or_else(|| invalid("the drawing is empty"))?;
    Ok(format!(
        "{}<rect id=\"{id}\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"{fill}\"/>{}",
        &svg[..end],
        &svg[end..]
    ))
}

/// The scenes of `plan`: the drawing as it is, the varied ones, the written
/// ones.
fn listed(plan: &Plan) -> Vec<SceneSpec> {
    let mut all = vec![SceneSpec {
        id: "base".into(),
        changes: Vec::new(),
    }];
    let swap = &plan.vary.swap;
    for (index, a) in swap.iter().enumerate() {
        for b in &swap[index + 1..] {
            all.push(SceneSpec {
                id: format!("swap-{a}-{b}"),
                changes: vec![Change::Swap {
                    a: a.clone(),
                    b: b.clone(),
                }],
            });
        }
    }
    all.extend(plan.vary.remove.iter().map(|id| SceneSpec {
        id: format!("remove-{id}"),
        changes: vec![Change::Remove { id: id.clone() }],
    }));
    all.extend(plan.scenes.iter().cloned());
    all
}

fn check_plan(plan: &Plan) -> Result<()> {
    check_schema((&plan.schema, &plan.schema_version), PLAN_SCHEMA)?;
    let mut ids = BTreeSet::new();
    for region in &plan.regions {
        if !plain(&region.id) || !ids.insert(region.id.as_str()) {
            return Err(invalid(format!(
                "region id {:?} has to be 1 to 64 letters, digits, '-', '_' or '.', and to be used once",
                region.id
            )));
        }
        if region.name.trim().is_empty() {
            return Err(invalid(format!("region {:?} has no name", region.id)));
        }
    }
    if ids.is_empty() {
        return Err(invalid("the plan names no regions"));
    }
    for id in plan.vary.swap.iter().chain(&plan.vary.remove) {
        if !ids.contains(id.as_str()) {
            return Err(invalid(format!("{id:?} is varied and is no region")));
        }
    }
    Ok(())
}

/// Makes every scene of `plan` from `drawing`, one at a time, and gives it to
/// `sink`. The same plan and drawing give the same files.
///
/// # Errors
///
/// When the plan does not fit the drawing, or a region of a scene cannot be
/// seen in it.
pub fn scenes(
    plan: &Plan,
    plan_sha256: &str,
    drawing: &str,
    mut sink: impl FnMut(MadeScene) -> Result<()>,
) -> Result<SceneSet> {
    check_plan(plan)?;
    let list = listed(plan);
    if list.len() > MAX_SCENES {
        return Err(Error::LimitExceeded(format!(
            "{} scenes; at most {MAX_SCENES} are made of one plan",
            list.len()
        )));
    }
    let at_rest = boxes(drawing, plan.regions.iter().map(|r| r.id.as_str()))?;
    let mut names = BTreeSet::new();
    let mut made = Vec::new();
    for spec in &list {
        let scene_of = |problem: Error| match problem {
            Error::InvalidInput(why) => invalid(format!("scene {:?}: {why}", spec.id)),
            other => other,
        };
        let short = spec.id.len() <= 160
            && spec
                .id
                .split('-')
                .all(|part| plain(part) || part.is_empty());
        if !short
            || !spec.id.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !names.insert(spec.id.to_ascii_lowercase())
        {
            return Err(invalid(format!(
                "scene id {:?} has to be letters, digits, '-', '_' or '.', and to be used once",
                spec.id
            )));
        }
        let one = make(plan, drawing, &at_rest, spec).map_err(scene_of)?;
        made.push(one.scene.clone());
        sink(one)?;
    }
    Ok(SceneSet {
        schema: SCENES_SCHEMA.into(),
        schema_version: SCHEMA_VERSION.into(),
        plan_sha256: plan_sha256.into(),
        drawing: DrawingInfo {
            path: plan.drawing.path.clone(),
            revision: plan.drawing.revision.clone(),
            sha256: sha256_hex(drawing.as_bytes()),
        },
        scenes: made,
        notes: vec![
            "The scenes change the drawing, not the world: whether a layout can happen, or is safe, is not checked.".into(),
        ],
    })
}

fn make(plan: &Plan, drawing: &str, at_rest: &Boxes, spec: &SceneSpec) -> Result<MadeScene> {
    let mut svg = drawing.to_owned();
    // Region ids with their names, in the order of their values.
    let mut things: Vec<(String, String)> = plan
        .regions
        .iter()
        .map(|region| (region.id.clone(), region.name.clone()))
        .collect();
    let mut gone = BTreeSet::new();
    for change in &spec.changes {
        svg = match change {
            Change::Move { id, by } => {
                if !by.iter().all(|v| v.is_finite()) {
                    return Err(invalid(format!("{id:?} is moved by no number")));
                }
                moved(&svg, id, *by)?
            }
            Change::Swap { a, b } => {
                let (from, to) = (centre(&svg, a)?, centre(&svg, b)?);
                let by = [to[0] - from[0], to[1] - from[1]];
                let both = moved(&moved(&svg, a, by)?, b, [-by[0], -by[1]])?;
                // Of two inside each other, one takes the other along.
                let at = centre(&both, a)?;
                if (at[0] - to[0]).hypot(at[1] - to[1]) > 0.01 + 2e-3 * by[0].hypot(by[1]) {
                    return Err(invalid(format!("{a:?} and {b:?} do not move apart")));
                }
                both
            }
            Change::Remove { id } => {
                centre(&svg, id)?;
                gone.insert(id.clone());
                removed(&svg, id)?
            }
            Change::Add {
                id,
                name,
                rect,
                fill,
            } => {
                if !plain(id) || name.trim().is_empty() {
                    return Err(invalid(format!(
                        "what is added needs a plain id and a name, not {id:?}"
                    )));
                }
                if boxes(&svg, std::iter::once(id.as_str()))?.contains_key(id)
                    || things.iter().any(|(other, _)| other == id)
                {
                    return Err(invalid(format!("the drawing already has {id:?}")));
                }
                things.push((id.clone(), name.clone()));
                added(&svg, id, *rect, fill.as_deref().unwrap_or("#888888"))?
            }
        };
    }
    if things.len() > MAX_REGIONS {
        return Err(Error::LimitExceeded(format!(
            "{} regions; a mask holds at most {MAX_REGIONS}",
            things.len()
        )));
    }
    let mut set = export(
        svg.as_bytes(),
        &ConditionOptions {
            select: things
                .iter()
                .map(|(id, _)| id.clone())
                .filter(|id| !gone.contains(id))
                .collect(),
            protect: plan
                .protect
                .iter()
                .filter(|id| !gone.contains(*id))
                .cloned()
                .collect(),
            width: plan.width,
            height: plan.height,
            ..Default::default()
        },
        Some("layout.svg"),
    )?;
    // A value stands for the same thing in every scene.
    let mut values = [0u8; 256];
    for region in &mut set.manifest.regions {
        let position = things
            .iter()
            .position(|(id, _)| Some(id) == region.id.as_ref())
            .ok_or_else(|| invalid("a region has no name"))?;
        values[usize::from(region.value)] = (position + 1) as u8;
        region.value = (position + 1) as u8;
    }
    for pixel in set.id_mask.iter_mut() {
        *pixel = values[usize::from(*pixel)];
    }
    let to_pixel = set.manifest.page_to_pixel;
    let regions = things
        .iter()
        .enumerate()
        .map(|(index, (id, name))| {
            let drawn = set.manifest.regions.iter().find(|r| r.id.as_ref() == Some(id));
            let bbox = match drawn {
                Some(region) if region.visible_pixels == 0 => None,
                Some(region) => region.bbox_pixels,
                None => at_rest.get(id).and_then(|[x, y, w, h]| {
                    let [left, top, right, bottom] = crate::condition::pixel_span(
                        [*x, *y, *w, *h],
                        to_pixel,
                        plan.width,
                        plan.height,
                    );
                    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
                }),
            };
            Ok(Region {
                region_id: id.clone(),
                name: name.clone(),
                value: (index + 1) as u8,
                present: drawn.is_some(),
                bbox_pixels: bbox.ok_or_else(|| {
                    invalid(format!(
                        "{id:?} cannot be seen: it draws nothing, is outside the picture or is covered by another region"
                    ))
                })?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut manifest = serde_json::to_vec_pretty(&set.manifest)?;
    manifest.push(b'\n');
    let conditions = &set.manifest.conditions;
    let mut files = BTreeMap::from([
        ("layout.svg".to_owned(), svg.into_bytes()),
        (conditions.outline.file.clone(), encode_png(&set.outline)?),
        (conditions.mask.file.clone(), encode_png(&set.mask)?),
        (conditions.id_mask.file.clone(), encode_png(&set.id_mask)?),
        (crate::condition::MANIFEST_FILE.to_owned(), manifest),
    ]);
    if let (Some(info), Some(foreground)) = (&set.manifest.foreground, &set.foreground) {
        files.insert(info.file.clone(), encode_png(foreground)?);
    }
    Ok(MadeScene {
        scene: Scene {
            id: spec.id.clone(),
            changes: spec.changes.clone(),
            regions,
            files: files
                .iter()
                .map(|(name, bytes)| (name.clone(), sha256_hex(bytes)))
                .collect(),
        },
        files,
    })
}
