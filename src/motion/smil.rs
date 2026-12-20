//! Motion written into the asset as SMIL animation.

use std::collections::BTreeMap;

use super::{
    Export, ExportReport, Key, Limits, Motion, MotionError, Origin, Property, checked, keys,
    push_note,
};

const LINEAR: [f64; 4] = [0.0, 0.0, 1.0, 1.0];

/// Decimals of the values this writer emits (offsets, angles, factors,
/// opacities, curve handles): the same six the layered and spatial SVG
/// writers use. A millionth of a unit or of a degree is far below what a
/// renderer can show.
const PRECISION: usize = 6;

/// A value as the shared SVG number (`crate::svg::number`): at most
/// [`PRECISION`] decimals, no trailing zeroes, and `0` for `-0`, NaN and
/// infinity, so nothing a reader would refuse reaches an attribute.
pub(crate) fn num(n: f64) -> String {
    crate::svg::number(n, PRECISION)
}

/// A time (`dur`, `keyTimes`) with every digit it has.
///
/// Times are not rounded like values: a frame asked for at a keyframe's own
/// instant divides by the duration and compares with the key time, and the
/// two agree only while both keep all their digits. Rounded to six decimals,
/// 0.3 s of 0.4 s (0.7499999999999999) would be written 0.75, and the frame
/// at 0.3 s would still show the value held before that key.
pub(crate) fn time(n: f64) -> String {
    if !n.is_finite() || n == 0.0 {
        return "0".into();
    }
    format!("{n}")
}

/// `values`, `keyTimes` and `keySplines` for `keys`, a hold written as the
/// value repeated up to the next key and a jump of no length there.
fn lists(keys: &[Key], value: impl Fn([f64; 2]) -> String) -> (String, String, String) {
    let mut values = Vec::new();
    let mut times = Vec::new();
    let mut splines = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        values.push(value(key.value));
        times.push(time(key.at));
        let Some(next) = keys.get(i + 1) else {
            break;
        };
        match key.curve {
            Some(curve) => splines.push(curve),
            None => {
                splines.push(LINEAR);
                values.push(value(key.value));
                times.push(time(next.at));
                splines.push(LINEAR);
            }
        }
    }
    let splines = splines
        .iter()
        .map(|c| c.iter().map(|n| num(*n)).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(";");
    (values.join(";"), times.join(";"), splines)
}

/// The origins of bindings given as `center`, measured on the asset as the
/// renderer draws it, in each element's content units.
pub(crate) fn centers(
    motion: &Motion,
    asset: &str,
    notes: &mut Vec<String>,
) -> BTreeMap<String, [f64; 2]> {
    let mut out = BTreeMap::new();
    let wanted: Vec<&String> = motion
        .bindings
        .iter()
        .filter(|(_, b)| matches!(b.origin, Origin::Keyword(_)))
        .map(|(id, _)| id)
        .collect();
    if wanted.is_empty() {
        return out;
    }
    let (still, _) = crate::layers::still_frame(asset);
    let tree = resvg::usvg::Tree::from_str(&still, &crate::reverse::system_render_options()).ok();
    for id in wanted {
        let measured = tree
            .as_ref()
            .and_then(|tree| tree.node_by_id(id))
            .map(|node| node.bounding_box())
            .filter(|r| r.width() > 0.0 || r.height() > 0.0);
        let point = match measured {
            Some(r) => [
                f64::from(r.x() + r.width() / 2.0),
                f64::from(r.y() + r.height() / 2.0),
            ],
            None => {
                push_note(
                    notes,
                    format!("#{id} draws nothing to measure a centre on; it turns about 0, 0"),
                );
                [0.0, 0.0]
            }
        };
        push_note(
            notes,
            format!(
                "the centre of #{id} was measured at {}, {}",
                num(round(point[0])),
                num(round(point[1]))
            ),
        );
        out.insert(id.clone(), point);
    }
    out
}

fn round(n: f64) -> f64 {
    (n * 1000.0).round() / 1000.0
}

/// The origin of binding `id`.
pub(crate) fn origin(motion: &Motion, centers: &BTreeMap<String, [f64; 2]>, id: &str) -> [f64; 2] {
    match motion.bindings.get(id).map(|b| b.origin) {
        Some(Origin::Point(p)) => p,
        Some(Origin::Keyword(_)) => centers.get(id).copied().unwrap_or([0.0, 0.0]),
        None => [0.0, 0.0],
    }
}

/// A copy of `asset` that plays state `state` (the initial one for `None`)
/// of `motion` as SMIL: each bound element gets `<animateTransform>`
/// elements added to its own transform (translate, then rotate and scale
/// about its origin) and an `<animate>` of its opacity. Scripts, event
/// handlers and the asset's own SMIL animation are left out. Browsers play
/// it; frames are drawn from it.
pub fn export_svg(
    motion: &Motion,
    asset: &str,
    state: Option<&str>,
    limits: &Limits,
) -> Result<Export, MotionError> {
    let validation = checked(motion, asset, limits)?;
    let (name, state) = motion.state(state)?;
    let mut report = ExportReport {
        format: "svg",
        state: name.to_string(),
        ..ExportReport::default()
    };
    for issue in &validation.issues {
        push_note(&mut report.notes, issue.message.clone());
    }
    let centers = centers(motion, asset, &mut report.notes);
    let timing = if state.looping {
        format!(
            r#"begin="0s" dur="{}s" repeatCount="indefinite""#,
            time(state.duration)
        )
    } else {
        format!(
            r#"begin="0s" dur="{}s" fill="freeze""#,
            time(state.duration)
        )
    };
    let mut inserted: BTreeMap<String, String> = BTreeMap::new();
    for id in motion.bindings.keys() {
        let track = |property: Property| {
            state
                .tracks
                .iter()
                .find(|t| &t.target == id && t.property == property)
        };
        let mut markup = String::new();
        let mut transform = |kind: &str, values: String, keyed: Option<(String, String)>| {
            let timed = match keyed {
                Some((times, splines)) => format!(
                    r#" calcMode="spline" values="{values}" keyTimes="{times}" keySplines="{splines}""#
                ),
                // One value held for the whole state.
                None => format!(r#" values="{values}""#),
            };
            markup.push_str(&format!(
                r#"<animateTransform attributeName="transform" type="{kind}" additive="sum"{timed} {timing}/>"#
            ));
        };
        let turns = track(Property::Rotate).is_some() || track(Property::Scale).is_some();
        let [ox, oy] = if turns {
            origin(motion, &centers, id)
        } else {
            [0.0, 0.0]
        };
        let pivot = ox != 0.0 || oy != 0.0;
        match track(Property::Translate) {
            Some(t) => {
                let (v, k, s) = lists(&keys(t, state.duration), |[x, y]| {
                    format!("{} {}", num(x + ox), num(y + oy))
                });
                transform("translate", v, Some((k, s)));
            }
            None if pivot => transform("translate", format!("{} {}", num(ox), num(oy)), None),
            None => {}
        }
        if let Some(t) = track(Property::Rotate) {
            let (v, k, s) = lists(&keys(t, state.duration), |[r, _]| num(r));
            transform("rotate", v, Some((k, s)));
        }
        if let Some(t) = track(Property::Scale) {
            let (v, k, s) = lists(&keys(t, state.duration), |[x, y]| {
                format!("{} {}", num(x), num(y))
            });
            transform("scale", v, Some((k, s)));
        }
        if turns && pivot {
            transform("translate", format!("{} {}", num(-ox), num(-oy)), None);
        }
        if let Some(t) = track(Property::Opacity) {
            let (v, k, s) = lists(&keys(t, state.duration), |[o, _]| num(o));
            markup.push_str(&format!(
                r#"<animate attributeName="opacity" calcMode="spline" values="{v}" keyTimes="{k}" keySplines="{s}" {timing}/>"#
            ));
        }
        if !markup.is_empty() {
            report.moved.push(id.clone());
            inserted.insert(id.clone(), markup);
        }
    }
    let comment = format!(
        "<!-- docsvg motion {}: state \"{}\" of {} ({} s{}). Plays as SMIL in a browser; still renderers show its first moment. -->",
        super::VERSION,
        name,
        motion
            .states
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        time(state.duration),
        if state.looping { ", looping" } else { "" }
    );
    inserted
        .entry(String::new())
        .and_modify(|m| *m = format!("{comment}{m}"))
        .or_insert(comment);
    let (svg, removed) = super::asset::sanitize(asset, &inserted)
        .map_err(|e| MotionError::Invalid(format!("the asset does not parse: {e}")))?;
    if svg.len() > limits.max_output_bytes {
        return Err(MotionError::Limit(format!(
            "the animated SVG is {} bytes; at most {}",
            svg.len(),
            limits.max_output_bytes
        )));
    }
    if removed.scripts + removed.handlers > 0 {
        push_note(
            &mut report.dropped,
            format!(
                "{} script(s) and {} event handler or javascript: link(s) of the asset were left out; they are never run",
                removed.scripts, removed.handlers
            ),
        );
    }
    if removed.animations > 0 {
        push_note(
            &mut report.dropped,
            format!(
                "{} SMIL animation element(s) of the asset were replaced by this motion",
                removed.animations
            ),
        );
    }
    if removed.audio > 0 {
        push_note(
            &mut report.dropped,
            format!("{} audio-code element(s) were left out", removed.audio),
        );
    }
    if motion.states.len() > 1 {
        push_note(
            &mut report.notes,
            format!(
                "only state {name:?} is in this file; export each state on its own and let the host switch files on its events"
            ),
        );
    }
    let mut scene_notes = crate::timeline::Scene::parse(&svg)
        .map(|scene| scene.notes().to_vec())
        .unwrap_or_default();
    report.notes.append(&mut scene_notes);
    Ok(Export { text: svg, report })
}
