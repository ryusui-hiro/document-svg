//! SFC features onto the AP202 entities the P21 reader draws.
//!
//! SFC and P21 are two physical files for the same SXF features. Rather than
//! a second renderer, each feature becomes the AP202 instances that carry it
//! in P21 (a sheet, its paper box and units, styled curves and texts, layer
//! assignments, subfigure definitions and placements), and the result goes
//! through [`super::super::drawing::draw`] like a P21 file. The occurrence
//! of a drawn feature, a layer and a subfigure definition keep the SFC
//! feature id, so `data-source-id` and the report point back into the SFC
//! file; helper instances are numbered above every feature id.
//!
//! Table references follow the SXF numbering as this module understands it
//! (not checked against the specification text): colours 1–16 are the
//! pre-defined colours (the declared `pre_defined_colour_feature`s in order
//! when there are any, else the fixed SXF order) and 17 on the
//! `user_defined_colour_feature`s; line types 1–16 likewise with
//! `pre_defined_font_feature` and 17 on `user_defined_font_feature`; line
//! widths 1–9 are the fixed SXF widths and 10 on `width_feature`; layers and
//! text fonts count their declarations from 1.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use super::super::part21::{Exchange, Instance, Param, Record};
use super::read::{Arg, Feature};

/// SXF pre-defined colours in code order, with the RGB this reader draws.
/// The first eight are AP202 pre-defined colour names.
const PRE_DEFINED_COLOURS: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("red", [255, 0, 0]),
    ("green", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("magenta", [255, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("white", [255, 255, 255]),
    ("deeppink", [192, 0, 128]),
    ("brown", [192, 128, 64]),
    ("orange", [255, 128, 0]),
    ("lightgreen", [128, 192, 128]),
    ("lightblue", [0, 128, 255]),
    ("lavender", [128, 64, 255]),
    ("lightgray", [192, 192, 192]),
    ("darkgray", [128, 128, 128]),
];
/// SXF pre-defined line types in code order.
const PRE_DEFINED_FONTS: &[&str] = &[
    "continuous",
    "dashed",
    "dashed spaced",
    "long dashed dotted",
    "long dashed double-dotted",
    "long dashed triplicate-dotted",
    "dotted",
    "chain",
    "chain double dash",
    "dashed dotted",
    "double-dashed dotted",
    "dashed double-dotted",
    "double-dashed double-dotted",
    "dashed triplicate-dotted",
    "double-dashed triplicate-dotted",
];
/// SXF pre-defined line widths in millimetres, codes 1–9.
const PRE_DEFINED_WIDTHS: &[f64] = &[0.13, 0.18, 0.25, 0.35, 0.5, 0.7, 1.0, 1.4, 2.0];
/// Sheet sizes by `drawing_sheet_feature` type, landscape, in millimetres.
const SHEET_SIZES: &[(u32, &str, f64, f64)] = &[
    (0, "A0", 1189.0, 841.0),
    (1, "A1", 841.0, 594.0),
    (2, "A2", 594.0, 420.0),
    (3, "A3", 420.0, 297.0),
    (4, "A4", 297.0, 210.0),
];
/// Graphic features this reader does not draw. They are placed on the sheet
/// as entities of their own name, so the drawing reader counts them as
/// unsupported and marks the sheet partial.
const NOT_DRAWN: &[&str] = &[
    "point_marker_feature",
    "ellipse_arc_feature",
    "spline_feature",
    "clothoid_feature",
    "composite_curve_org_feature",
    "linear_dim_feature",
    "curve_dim_feature",
    "angular_dim_feature",
    "radius_dim_feature",
    "diameter_dim_feature",
    "label_feature",
    "balloon_feature",
    "externally_defined_hatch_feature",
    "fill_area_style_colour_feature",
    "fill_area_style_hatching_feature",
    "fill_area_style_tiles_feature",
    "externally_defined_symbol_feature",
    "image_feature",
];

/// What the SFC layer adds to a sheet report (`source_report.sfc`).
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SfcReport {
    pub(crate) kind: &'static str,
    /// The SXF version the header states.
    pub(crate) version: String,
    pub(crate) features: usize,
    /// Features read, by name.
    pub(crate) by_feature: BTreeMap<String, usize>,
    /// Graphic features that are not drawn, by name.
    pub(crate) not_drawn: BTreeMap<String, usize>,
    /// Non-graphic features (attributes) that are not read, by name.
    pub(crate) not_read: BTreeMap<String, usize>,
    /// Features that could not be resolved; each makes the sheet partial.
    pub(crate) problems: Vec<String>,
    pub(crate) problem_count: usize,
    /// Approximations that leave nothing out.
    pub(crate) notes: Vec<String>,
}

pub(crate) struct Built {
    pub(crate) exchange: Exchange,
    pub(crate) report: SfcReport,
}

const MAX_REPORTED_PROBLEMS: usize = 50;
/// Polyline points made into instances (the P21 drawing point bound).
const MAX_POINTS: usize = 2_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Sheet,
    Subfigure(usize),
}

struct Subfigure {
    id: u64,
    name: String,
    flag: Option<u32>,
    items: Vec<u64>,
}

struct Builder<'a> {
    ex: Exchange,
    next: u64,
    report: SfcReport,
    features: &'a [Feature],
    layers: Vec<(u64, Vec<u8>, bool, Vec<u64>)>,
    pre_colours: Vec<String>,
    user_colours: Vec<[f64; 3]>,
    pre_fonts: Vec<String>,
    user_fonts: Vec<(Vec<u8>, Vec<f64>)>,
    user_widths: Vec<f64>,
    text_fonts: Vec<(Vec<u8>, Option<u64>)>,
    colour_ids: HashMap<usize, u64>,
    font_ids: HashMap<usize, u64>,
    curve_styles: HashMap<(u64, u64, u64), u64>,
    text_styles: HashMap<(u64, [u64; 3]), u64>,
    context: u64,
    null_style: u64,
    sheet_items: Vec<u64>,
    subfigures: Vec<Subfigure>,
    by_name: HashMap<String, usize>,
    spacing: usize,
    width: usize,
    points: usize,
}

fn text(arg: Option<&Arg>) -> String {
    arg.and_then(Arg::bytes)
        .map(|bytes| decode(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into()))
        .unwrap_or_default()
}

/// SFC strings are Shift_JIS. Bytes that are valid UTF-8 (ASCII included)
/// are read as UTF-8 first: Japanese Shift_JIS text is almost never valid
/// UTF-8, while UTF-8 Japanese often decodes as (wrong) Shift_JIS.
pub(crate) fn decode(bytes: &[u8]) -> Option<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|text| text.into_owned())
}

/// Unicode text as a Part 21 string: printable ASCII as is, `\` doubled,
/// everything else in `\X2\…\X0\` (UTF-16, surrogate pairs for the rest).
fn part21_string(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut wide = String::new();
    let flush = |wide: &mut String, out: &mut Vec<u8>| {
        if !wide.is_empty() {
            out.extend_from_slice(b"\\X2\\");
            for unit in wide.encode_utf16() {
                out.extend_from_slice(format!("{unit:04X}").as_bytes());
            }
            out.extend_from_slice(b"\\X0\\");
            wide.clear();
        }
    };
    for c in text.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut wide, &mut out);
            if c == '\\' {
                out.extend_from_slice(b"\\\\");
            } else {
                out.push(c as u8);
            }
        } else {
            wide.push(c);
        }
    }
    flush(&mut wide, &mut out);
    out
}

fn str_param(text: &str) -> Param {
    Param::Str(part21_string(text))
}

fn real(value: f64) -> Param {
    Param::Real(value)
}

fn refs(ids: &[u64]) -> Param {
    Param::List(ids.iter().map(|id| Param::Ref(*id)).collect())
}

fn simple(name: &str, params: Vec<Param>) -> Instance {
    Instance {
        records: vec![Record {
            name: name.into(),
            params,
        }],
        complex: false,
    }
}

fn complex(records: Vec<(&str, Vec<Param>)>) -> Instance {
    Instance {
        records: records
            .into_iter()
            .map(|(name, params)| Record {
                name: name.into(),
                params,
            })
            .collect(),
        complex: true,
    }
}

impl Builder<'_> {
    fn add(&mut self, id: Option<u64>, instance: Instance) -> u64 {
        let id = id.unwrap_or_else(|| {
            self.next += 1;
            self.next
        });
        self.ex.instances.insert(id, instance);
        self.ex.order.push(id);
        id
    }

    fn problem(&mut self, message: String) {
        self.report.problem_count += 1;
        if self.report.problems.len() < MAX_REPORTED_PROBLEMS {
            self.report.problems.push(message);
        }
    }

    fn note(&mut self, message: String) {
        if !self.report.notes.contains(&message) {
            self.report.notes.push(message);
        }
    }

    fn point(&mut self, x: f64, y: f64) -> u64 {
        self.add(
            None,
            simple(
                "CARTESIAN_POINT",
                vec![str_param(""), Param::List(vec![real(x), real(y)])],
            ),
        )
    }

    /// An `AXIS2_PLACEMENT_2D` at `(x, y)` turned `degrees` counter-clockwise.
    fn placement(&mut self, x: f64, y: f64, degrees: f64) -> u64 {
        let location = self.point(x, y);
        let direction = if degrees == 0.0 {
            Param::Unset
        } else {
            let radians = degrees.to_radians();
            let id = self.add(
                None,
                simple(
                    "DIRECTION",
                    vec![
                        str_param(""),
                        Param::List(vec![real(radians.cos()), real(radians.sin())]),
                    ],
                ),
            );
            Param::Ref(id)
        };
        self.add(
            None,
            simple(
                "AXIS2_PLACEMENT_2D",
                vec![str_param(""), Param::Ref(location), direction],
            ),
        )
    }

    /// A table number: a whole number from 1, or a reported problem.
    fn code(
        &mut self,
        feature: &Feature,
        what: &str,
        index: usize,
        fallback: &str,
    ) -> Option<usize> {
        match feature.args.get(index).and_then(Arg::number) {
            Some(code) if code.fract() == 0.0 && (1.0..=1e6).contains(&code) => Some(code as usize),
            _ => {
                self.problem(format!(
                    "{} #{}: argument {} is not a {what} number; {fallback}",
                    feature.name,
                    feature.id,
                    index + 1
                ));
                None
            }
        }
    }

    fn colour(&mut self, feature: &Feature, index: usize) -> Option<u64> {
        let code = self.code(feature, "colour", index, "drawn black")?;
        if let Some(id) = self.colour_ids.get(&code) {
            return Some(*id);
        }
        let instance = if code <= 16 {
            let name = if self.pre_colours.is_empty() {
                PRE_DEFINED_COLOURS
                    .get(code - 1)
                    .map(|(name, _)| name.to_string())
            } else {
                self.pre_colours.get(code - 1).cloned()
            };
            let Some(name) = name else {
                self.problem(format!(
                    "{} #{}: colour {code} is not declared; drawn black",
                    feature.name, feature.id
                ));
                return None;
            };
            match PRE_DEFINED_COLOURS
                .iter()
                .position(|(known, _)| *known == name)
            {
                Some(index) if index < 8 => {
                    simple("DRAUGHTING_PRE_DEFINED_COLOUR", vec![str_param(&name)])
                }
                Some(index) => {
                    let [r, g, b] = PRE_DEFINED_COLOURS[index].1;
                    simple(
                        "COLOUR_RGB",
                        vec![
                            str_param(&name),
                            real(f64::from(r) / 255.0),
                            real(f64::from(g) / 255.0),
                            real(f64::from(b) / 255.0),
                        ],
                    )
                }
                None => {
                    self.problem(format!(
                        "{} #{}: pre-defined colour {name:?} is not an SXF colour; drawn black",
                        feature.name, feature.id
                    ));
                    return None;
                }
            }
        } else if let Some([r, g, b]) = self.user_colours.get(code - 17).copied() {
            simple(
                "COLOUR_RGB",
                vec![
                    str_param(""),
                    real(r / 255.0),
                    real(g / 255.0),
                    real(b / 255.0),
                ],
            )
        } else {
            self.problem(format!(
                "{} #{}: colour {code} is not declared; drawn black",
                feature.name, feature.id
            ));
            return None;
        };
        let id = self.add(None, instance);
        self.colour_ids.insert(code, id);
        Some(id)
    }

    fn curve_font(&mut self, feature: &Feature) -> Option<u64> {
        let code = self.code(feature, "line type", 2, "drawn continuous")?;
        if let Some(id) = self.font_ids.get(&code) {
            return Some(*id);
        }
        let instance = if code <= 16 {
            let name = if self.pre_fonts.is_empty() {
                PRE_DEFINED_FONTS.get(code - 1).map(|name| name.to_string())
            } else {
                self.pre_fonts.get(code - 1).cloned()
            };
            let Some(name) = name else {
                self.problem(format!(
                    "{} #{}: line type {code} is not declared; drawn continuous",
                    feature.name, feature.id
                ));
                return None;
            };
            simple("DRAUGHTING_PRE_DEFINED_CURVE_FONT", vec![str_param(&name)])
        } else if let Some((name, pitches)) = self.user_fonts.get(code - 17).cloned() {
            let mut patterns = Vec::new();
            for pair in pitches.chunks(2) {
                let visible = pair[0];
                let invisible = pair.get(1).copied().unwrap_or(0.0);
                patterns.push(self.add(
                    None,
                    simple(
                        "CURVE_STYLE_FONT_PATTERN",
                        vec![real(visible), real(invisible)],
                    ),
                ));
            }
            let name = decode(&name).unwrap_or_default();
            simple("CURVE_STYLE_FONT", vec![str_param(&name), refs(&patterns)])
        } else {
            self.problem(format!(
                "{} #{}: line type {code} is not declared; drawn continuous",
                feature.name, feature.id
            ));
            return None;
        };
        let id = self.add(None, instance);
        self.font_ids.insert(code, id);
        Some(id)
    }

    fn width(&mut self, feature: &Feature, code: Option<f64>) -> f64 {
        let width = code
            .filter(|c| c.fract() == 0.0 && *c >= 1.0)
            .and_then(|code| {
                let code = code as usize;
                if code <= 9 {
                    PRE_DEFINED_WIDTHS.get(code - 1).copied()
                } else {
                    self.user_widths.get(code - 10).copied()
                }
            });
        width.unwrap_or_else(|| {
            self.problem(format!(
                "{} #{}: line width {} is not declared; drawn 0.25 mm",
                feature.name,
                feature.id,
                code.map(|c| c.to_string())
                    .unwrap_or_else(|| "(none)".into())
            ));
            0.25
        })
    }

    /// The style assignment for a curve feature's colour, type and width.
    fn curve_style(&mut self, feature: &Feature) -> u64 {
        let colour = self.colour(feature, 1);
        let font = self.curve_font(feature);
        let width = self.width(feature, feature.args.get(3).and_then(Arg::number));
        let key = (colour.unwrap_or(0), font.unwrap_or(0), width.to_bits());
        if let Some(id) = self.curve_styles.get(&key) {
            return *id;
        }
        let style = self.add(
            None,
            simple(
                "CURVE_STYLE",
                vec![
                    str_param(""),
                    font.map_or(Param::Unset, Param::Ref),
                    Param::Typed("POSITIVE_LENGTH_MEASURE".into(), Box::new(real(width))),
                    colour.map_or(Param::Unset, Param::Ref),
                ],
            ),
        );
        let assignment = self.add(
            None,
            simple("PRESENTATION_STYLE_ASSIGNMENT", vec![refs(&[style])]),
        );
        self.curve_styles.insert(key, assignment);
        assignment
    }

    /// The layer a feature's first argument names, by declaration order.
    fn layer(&mut self, feature: &Feature) -> Option<usize> {
        let code = self.code(feature, "layer", 0, "drawn without a layer")?;
        if code <= self.layers.len() {
            Some(code - 1)
        } else {
            self.problem(format!(
                "{} #{}: layer {code} is not declared; drawn without a layer",
                feature.name, feature.id
            ));
            None
        }
    }

    fn place(&mut self, container: Container, layer: Option<usize>, id: u64) {
        match container {
            Container::Sheet => self.sheet_items.push(id),
            Container::Subfigure(index) => self.subfigures[index].items.push(id),
        }
        if let Some(layer) = layer {
            self.layers[layer].3.push(id);
        }
    }

    fn numbers(&mut self, feature: &Feature, from: usize, count: usize) -> Option<Vec<f64>> {
        let values: Option<Vec<f64>> = (from..from + count)
            .map(|index| feature.args.get(index).and_then(Arg::number))
            .collect();
        if values.is_none() {
            self.problem(format!(
                "{} #{}: expected {count} numbers from argument {}; not drawn",
                feature.name,
                feature.id,
                from + 1
            ));
        }
        values
    }

    fn curve_occurrence(&mut self, feature: &Feature, container: Container, curve: u64) {
        let layer = self.layer(feature);
        let style = self.curve_style(feature);
        let id = self.add(
            Some(feature.id),
            simple(
                "ANNOTATION_CURVE_OCCURRENCE",
                vec![str_param(""), refs(&[style]), Param::Ref(curve)],
            ),
        );
        self.place(container, layer, id);
    }

    fn element(&mut self, feature: &Feature, container: Container) {
        match feature.name.as_str() {
            "line_feature" => {
                let Some(v) = self.numbers(feature, 4, 4) else {
                    return;
                };
                let a = self.point(v[0], v[1]);
                let b = self.point(v[2], v[3]);
                let curve = self.add(None, simple("POLYLINE", vec![str_param(""), refs(&[a, b])]));
                self.curve_occurrence(feature, container, curve);
            }
            "polyline_feature" => {
                let count = feature.args.get(4).and_then(Arg::number);
                let xs = feature.args.get(5).and_then(Arg::numbers);
                let ys = feature.args.get(6).and_then(Arg::numbers);
                let (Some(count), Some(xs), Some(ys)) = (count, xs, ys) else {
                    self.problem(format!(
                        "{} #{}: expected a point count and x and y lists; not drawn",
                        feature.name, feature.id
                    ));
                    return;
                };
                if count.fract() != 0.0
                    || count < 2.0
                    || xs.len() != count as usize
                    || ys.len() != count as usize
                {
                    self.problem(format!(
                        "{} #{}: {count} points stated, {} x and {} y given; not drawn",
                        feature.name,
                        feature.id,
                        xs.len(),
                        ys.len()
                    ));
                    return;
                }
                self.points += xs.len();
                if self.points > MAX_POINTS {
                    self.problem(format!(
                        "{} #{}: more than {MAX_POINTS} polyline points in the file; not drawn",
                        feature.name, feature.id
                    ));
                    return;
                }
                let points: Vec<u64> = xs
                    .iter()
                    .zip(&ys)
                    .map(|(x, y)| self.point(*x, *y))
                    .collect();
                let curve = self.add(None, simple("POLYLINE", vec![str_param(""), refs(&points)]));
                self.curve_occurrence(feature, container, curve);
            }
            "circle_feature" => {
                let Some(v) = self.numbers(feature, 4, 3) else {
                    return;
                };
                let centre = self.placement(v[0], v[1], 0.0);
                let curve = self.add(
                    None,
                    simple(
                        "CIRCLE",
                        vec![str_param(""), Param::Ref(centre), real(v[2])],
                    ),
                );
                self.curve_occurrence(feature, container, curve);
            }
            "arc_feature" => {
                let Some(v) = self.numbers(feature, 4, 6) else {
                    return;
                };
                let sense = match v[3] {
                    0.0 => "T",
                    1.0 => "F",
                    other => {
                        self.problem(format!(
                            "{} #{}: direction {other} is neither 0 nor 1; not drawn",
                            feature.name, feature.id
                        ));
                        return;
                    }
                };
                let centre = self.placement(v[0], v[1], 0.0);
                let circle = self.add(
                    None,
                    simple(
                        "CIRCLE",
                        vec![str_param(""), Param::Ref(centre), real(v[2])],
                    ),
                );
                let trim = |value: f64| {
                    Param::List(vec![Param::Typed(
                        "PARAMETER_VALUE".into(),
                        Box::new(real(value)),
                    )])
                };
                let curve = self.add(
                    None,
                    simple(
                        "TRIMMED_CURVE",
                        vec![
                            str_param(""),
                            Param::Ref(circle),
                            trim(v[4]),
                            trim(v[5]),
                            Param::Enum(sense.into()),
                            Param::Enum("PARAMETER".into()),
                        ],
                    ),
                );
                self.curve_occurrence(feature, container, curve);
            }
            "ellipse_feature" => {
                let Some(v) = self.numbers(feature, 4, 5) else {
                    return;
                };
                let centre = self.placement(v[0], v[1], v[4]);
                let curve = self.add(
                    None,
                    simple(
                        "ELLIPSE",
                        vec![str_param(""), Param::Ref(centre), real(v[2]), real(v[3])],
                    ),
                );
                self.curve_occurrence(feature, container, curve);
            }
            "text_string_feature" => self.text(feature, container),
            "sfig_locate_feature" => self.locate(feature, container),
            other => {
                // Not drawn: an entity of the feature's own name, which the
                // drawing reader reports by name.
                if !NOT_DRAWN.contains(&other) {
                    self.problem(format!(
                        "{other} #{}: not a feature this reader knows; not drawn",
                        feature.id
                    ));
                }
                *self.report.not_drawn.entry(other.into()).or_insert(0) += 1;
                let id = self.add(
                    Some(feature.id),
                    simple(&other.to_ascii_uppercase(), Vec::new()),
                );
                self.place(container, None, id);
            }
        }
    }

    fn text(&mut self, feature: &Feature, container: Container) {
        // (layer, colour, font, string, x, y, height, width, spacing, angle,
        // slant, base point, direction)
        let Some(v) = self.numbers(feature, 4, 9) else {
            return;
        };
        let [x, y, height, width, spacing, angle, slant, base, direction] =
            [v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8]];
        // These are integer codes, not coordinates. A cast would accept 1.9 as 1.
        let alignment = match base {
            1.0 => "bottom left",
            2.0 => "bottom centre",
            3.0 => "bottom right",
            4.0 => "centre left",
            5.0 => "centre centre",
            6.0 => "centre right",
            7.0 => "top left",
            8.0 => "top centre",
            9.0 => "top right",
            _ => {
                self.problem(format!(
                    "{} #{}: base point {base} is not 1 to 9; not drawn",
                    feature.name, feature.id
                ));
                return;
            }
        };
        let path = match direction {
            1.0 => "RIGHT",
            2.0 => "DOWN",
            _ => {
                self.problem(format!(
                    "{} #{}: direction {direction} is neither 1 (horizontal) nor 2 (vertical); not drawn",
                    feature.name, feature.id
                ));
                return;
            }
        };
        if !(height.is_finite() && height > 0.0) {
            self.problem(format!(
                "{} #{}: height {height} is not positive; not drawn",
                feature.name, feature.id
            ));
            return;
        }
        if spacing != 0.0 {
            self.spacing += 1;
        }
        if width != height && width != 0.0 {
            self.width += 1;
        }
        let layer = self.layer(feature);
        let colour = self.colour(feature, 1);
        let font = match self.code(feature, "text font", 2, "drawn with a substitute font") {
            Some(code) => {
                let index = code - 1;
                match self.text_fonts.get(index).cloned() {
                    Some((_, Some(id))) => Some(id),
                    Some((name, None)) => {
                        let name = decode(&name).unwrap_or_default();
                        let id = self.add(
                            None,
                            simple("DRAUGHTING_PRE_DEFINED_TEXT_FONT", vec![str_param(&name)]),
                        );
                        self.text_fonts[index].1 = Some(id);
                        Some(id)
                    }
                    None => {
                        self.problem(format!(
                            "{} #{}: text font {code} is not declared; drawn with a substitute font",
                            feature.name, feature.id
                        ));
                        None
                    }
                }
            }
            None => None,
        };
        let key = (
            colour.unwrap_or(0),
            [height.to_bits(), width.to_bits(), slant.to_bits()],
        );
        let style = match self.text_styles.get(&key) {
            Some(id) => *id,
            None => {
                let appearance = self.add(
                    None,
                    simple(
                        "TEXT_STYLE_FOR_DEFINED_FONT",
                        vec![colour.map_or(Param::Unset, Param::Ref)],
                    ),
                );
                let mut characteristics = vec![
                    Param::Typed("BOX_HEIGHT".into(), Box::new(real(height))),
                    Param::Typed("BOX_WIDTH".into(), Box::new(real(width))),
                ];
                if slant != 0.0 {
                    characteristics.push(Param::Typed(
                        "BOX_SLANT_ANGLE".into(),
                        Box::new(real(slant)),
                    ));
                }
                let style = self.add(
                    None,
                    simple(
                        "TEXT_STYLE_WITH_BOX_CHARACTERISTICS",
                        vec![
                            str_param(""),
                            Param::Ref(appearance),
                            Param::List(characteristics),
                        ],
                    ),
                );
                let assignment = self.add(
                    None,
                    simple("PRESENTATION_STYLE_ASSIGNMENT", vec![refs(&[style])]),
                );
                self.text_styles.insert(key, assignment);
                assignment
            }
        };
        let content = text(feature.args.get(3));
        let placement = self.placement(x, y, angle);
        let literal = self.add(
            None,
            simple(
                "TEXT_LITERAL",
                vec![
                    str_param(""),
                    str_param(&content),
                    Param::Ref(placement),
                    str_param(alignment),
                    Param::Enum(path.into()),
                    font.map_or(Param::Unset, Param::Ref),
                ],
            ),
        );
        let id = self.add(
            Some(feature.id),
            simple(
                "ANNOTATION_TEXT_OCCURRENCE",
                vec![str_param(""), refs(&[style]), Param::Ref(literal)],
            ),
        );
        self.place(container, layer, id);
    }

    /// `sfig_locate_feature(layer, name, x, y, angle, x ratio, y ratio)`.
    fn locate(&mut self, feature: &Feature, container: Container) {
        let name = text(feature.args.get(1));
        let Some(&index) = self.by_name.get(&name) else {
            self.problem(format!(
                "{} #{}: subfigure {name:?} is not defined by an sfig_org_feature; not drawn",
                feature.name, feature.id
            ));
            return;
        };
        if self.subfigures[index].flag == Some(2) {
            self.problem(format!(
                "{} #{}: subfigure {name:?} (sfig_org_feature #{}) is in survey coordinates (type 2), which this reader does not place; not drawn",
                feature.name, feature.id, self.subfigures[index].id
            ));
            return;
        }
        let Some(v) = self.numbers(feature, 2, 5) else {
            return;
        };
        let layer = self.layer(feature);
        let placement = self.placement(v[0], v[1], v[2]);
        let target = self.add(
            None,
            simple(
                "SYMBOL_TARGET",
                vec![str_param(""), Param::Ref(placement), real(v[3]), real(v[4])],
            ),
        );
        // The map is made once per subfigure, after every feature is read.
        let map = self.subfigure_map(index);
        let symbol = self.add(
            None,
            complex(vec![
                ("ANNOTATION_SYMBOL", Vec::new()),
                ("GEOMETRIC_REPRESENTATION_ITEM", Vec::new()),
                ("MAPPED_ITEM", vec![Param::Ref(map), Param::Ref(target)]),
                ("REPRESENTATION_ITEM", vec![str_param(&name)]),
            ]),
        );
        let id = self.add(
            Some(feature.id),
            simple(
                "ANNOTATION_SUBFIGURE_OCCURRENCE",
                vec![str_param(""), refs(&[self.null_style]), Param::Ref(symbol)],
            ),
        );
        self.place(container, layer, id);
    }

    /// The id the `SYMBOL_REPRESENTATION_MAP` of subfigure `index` gets:
    /// fixed by its definition's feature id so that every placement shares
    /// it.
    fn subfigure_map(&self, index: usize) -> u64 {
        self.map_base() + 2 * index as u64 + 1
    }

    fn map_base(&self) -> u64 {
        // Helpers live above every feature id; maps and their origins take
        // the first 2 per subfigure.
        self.features.iter().map(|f| f.id).max().unwrap_or(0)
    }
}

/// Builds the exchange for `features`. `Err` is a reason nothing can be
/// drawn: no sheet, an unknown sheet size or two sheets.
pub(crate) fn build(
    header: Vec<Record>,
    features: &[Feature],
    version: String,
) -> std::result::Result<Built, String> {
    let max_id = features.iter().map(|f| f.id).max().unwrap_or(0);
    let mut by_feature = BTreeMap::new();
    let mut undecodable = Vec::new();
    for feature in features {
        *by_feature.entry(feature.name.clone()).or_insert(0) += 1;
        if feature
            .args
            .iter()
            .filter_map(Arg::bytes)
            .any(|bytes| decode(bytes).is_none())
        {
            undecodable.push(feature.id);
        }
    }
    let mut builder = Builder {
        ex: Exchange {
            header,
            ..Exchange::default()
        },
        next: 0,
        report: SfcReport {
            kind: "sfc",
            version,
            features: features.len(),
            by_feature,
            not_drawn: BTreeMap::new(),
            not_read: BTreeMap::new(),
            problems: Vec::new(),
            problem_count: 0,
            notes: Vec::new(),
        },
        features,
        layers: Vec::new(),
        pre_colours: Vec::new(),
        user_colours: Vec::new(),
        pre_fonts: Vec::new(),
        user_fonts: Vec::new(),
        user_widths: Vec::new(),
        text_fonts: Vec::new(),
        colour_ids: HashMap::new(),
        font_ids: HashMap::new(),
        curve_styles: HashMap::new(),
        text_styles: HashMap::new(),
        context: 0,
        null_style: 0,
        sheet_items: Vec::new(),
        subfigures: Vec::new(),
        by_name: HashMap::new(),
        spacing: 0,
        width: 0,
        points: 0,
    };

    for id in undecodable {
        builder.problem(format!(
            "feature #{id}: a string is neither Shift_JIS nor UTF-8; undecodable bytes are shown as U+FFFD"
        ));
    }

    // Tables, the sheet and subfigure definitions first: features refer to
    // them by number or name wherever they are declared.
    let mut sheet: Option<&Feature> = None;
    for feature in features {
        let args = &feature.args;
        match feature.name.as_str() {
            "layer_feature" => {
                let name = args
                    .first()
                    .and_then(Arg::bytes)
                    .unwrap_or_default()
                    .to_vec();
                let visible = args.get(1).and_then(Arg::number) != Some(0.0);
                builder.layers.push((feature.id, name, visible, Vec::new()));
            }
            "pre_defined_colour_feature" => {
                builder
                    .pre_colours
                    .push(text(args.first()).to_ascii_lowercase());
            }
            "user_defined_colour_feature" => {
                let channels: Option<Vec<f64>> =
                    (0..3).map(|i| args.get(i).and_then(Arg::number)).collect();
                match channels {
                    Some(c) if c.iter().all(|v| (0.0..=255.0).contains(v)) => {
                        builder.user_colours.push([c[0], c[1], c[2]]);
                    }
                    _ => {
                        builder.problem(format!(
                            "user_defined_colour_feature #{}: expected three values from 0 to 255; its colour is drawn black",
                            feature.id
                        ));
                        builder.user_colours.push([0.0, 0.0, 0.0]);
                    }
                }
            }
            "pre_defined_font_feature" => {
                builder
                    .pre_fonts
                    .push(text(args.first()).to_ascii_lowercase());
            }
            "user_defined_font_feature" => {
                let name = args
                    .first()
                    .and_then(Arg::bytes)
                    .unwrap_or_default()
                    .to_vec();
                let pitches = args.get(2).and_then(Arg::numbers).unwrap_or_default();
                if pitches.is_empty() || pitches.iter().any(|v| *v < 0.0) {
                    builder.problem(format!(
                        "user_defined_font_feature #{}: no readable pitch list; drawn continuous",
                        feature.id
                    ));
                }
                builder.user_fonts.push((name, pitches));
            }
            "width_feature" => {
                let width = args.first().and_then(Arg::number).filter(|w| *w > 0.0);
                if width.is_none() {
                    builder.problem(format!(
                        "width_feature #{}: no positive width; drawn 0.25 mm",
                        feature.id
                    ));
                }
                builder.user_widths.push(width.unwrap_or(0.25));
            }
            "text_font_feature" => {
                let name = args
                    .first()
                    .and_then(Arg::bytes)
                    .unwrap_or_default()
                    .to_vec();
                builder.text_fonts.push((name, None));
            }
            "drawing_sheet_feature" => {
                if let Some(first) = sheet {
                    return Err(format!(
                        "more than one drawing_sheet_feature (#{} and #{})",
                        first.id, feature.id
                    ));
                }
                sheet = Some(feature);
            }
            "sfig_org_feature" => {
                let name = text(args.first());
                let flag = args
                    .get(1)
                    .and_then(Arg::number)
                    .filter(|f| f.fract() == 0.0 && *f >= 0.0)
                    .map(|f| f as u32);
                if builder.by_name.contains_key(&name) {
                    builder.problem(format!(
                        "sfig_org_feature #{}: subfigure {name:?} is defined twice; the later definition is used",
                        feature.id
                    ));
                }
                builder
                    .by_name
                    .insert(name.clone(), builder.subfigures.len());
                builder.subfigures.push(Subfigure {
                    id: feature.id,
                    name,
                    flag,
                    items: Vec::new(),
                });
            }
            _ => {}
        }
    }
    let Some(sheet) = sheet else {
        return Err("no drawing_sheet_feature".into());
    };
    let (width, height) = sheet_size(sheet)?;

    // Units: millimetres and degrees, for the sheet and every subfigure.
    builder.next = max_id + 2 * builder.subfigures.len() as u64;
    let mm = builder.add(
        None,
        complex(vec![
            ("LENGTH_UNIT", Vec::new()),
            ("NAMED_UNIT", vec![Param::Derived]),
            (
                "SI_UNIT",
                vec![Param::Enum("MILLI".into()), Param::Enum("METRE".into())],
            ),
        ]),
    );
    let radian = builder.add(
        None,
        complex(vec![
            ("NAMED_UNIT", vec![Param::Derived]),
            ("PLANE_ANGLE_UNIT", Vec::new()),
            ("SI_UNIT", vec![Param::Unset, Param::Enum("RADIAN".into())]),
        ]),
    );
    let factor = builder.add(
        None,
        simple(
            "PLANE_ANGLE_MEASURE_WITH_UNIT",
            vec![
                Param::Typed(
                    "PLANE_ANGLE_MEASURE".into(),
                    Box::new(real(std::f64::consts::PI / 180.0)),
                ),
                Param::Ref(radian),
            ],
        ),
    );
    let degree = builder.add(
        None,
        complex(vec![
            (
                "CONVERSION_BASED_UNIT",
                vec![str_param("DEGREE"), Param::Ref(factor)],
            ),
            ("NAMED_UNIT", vec![Param::Derived]),
            ("PLANE_ANGLE_UNIT", Vec::new()),
        ]),
    );
    builder.context = builder.add(
        None,
        complex(vec![
            ("GEOMETRIC_REPRESENTATION_CONTEXT", vec![Param::Int(2)]),
            ("GLOBAL_UNIT_ASSIGNED_CONTEXT", vec![refs(&[mm, degree])]),
            (
                "REPRESENTATION_CONTEXT",
                vec![str_param("sfc"), str_param("paper")],
            ),
        ]),
    );
    builder.null_style = builder.add(
        None,
        simple(
            "PRESENTATION_STYLE_ASSIGNMENT",
            vec![Param::List(vec![Param::Enum("NULL".into())])],
        ),
    );

    // SFC appendix §§1-3-1..6: a group ends at its definition, not
    // where the preceding group was defined. Keep the old prefix layout
    // only for legacy files with entirely plain-quoted strings (pair.sfc).
    let postfix = features
        .iter()
        .any(|f| f.args.iter().any(|a| matches!(a, Arg::Text(_))));
    let mut definition = 0;
    for group in features.split_inclusive(|f| {
        postfix
            && matches!(
                f.name.as_str(),
                "sfig_org_feature" | "drawing_sheet_feature" | "composite_curve_org_feature"
            )
    }) {
        let mut owner = if postfix {
            match group.last().map(|f| f.name.as_str()) {
                Some("sfig_org_feature") => Some(Container::Subfigure(definition)),
                Some("drawing_sheet_feature") => Some(Container::Sheet),
                // A composite boundary belongs to a hatch, not to the sheet.
                _ => None,
            }
        } else {
            Some(Container::Sheet)
        };
        for feature in group {
            match feature.name.as_str() {
                "layer_feature"
                | "pre_defined_colour_feature"
                | "user_defined_colour_feature"
                | "pre_defined_font_feature"
                | "user_defined_font_feature"
                | "width_feature"
                | "text_font_feature" => {}
                "drawing_sheet_feature" => owner = Some(Container::Sheet),
                "sfig_org_feature" => {
                    owner = Some(Container::Subfigure(definition));
                    if !matches!(builder.subfigures[definition].flag, Some(1..=4)) {
                        let name = text(feature.args.first());
                        builder.problem(format!(
                            "sfig_org_feature #{}: subfigure {name:?} has a type other than 1 to 4",
                            feature.id
                        ));
                    }
                    definition += 1;
                }
                name if name.ends_with("attribute_feature") => {
                    *builder.report.not_read.entry(name.into()).or_insert(0) += 1;
                }
                _ => {
                    if let Some(owner) = owner {
                        builder.element(feature, owner);
                    } else {
                        *builder
                            .report
                            .not_drawn
                            .entry(feature.name.clone())
                            .or_insert(0) += 1;
                        builder.problem(format!(
                            "{} #{}: inside an unsupported composite boundary or outside a drawing block; not drawn",
                            feature.name, feature.id
                        ));
                    }
                }
            }
        }
    }

    // Subfigure definitions and their maps, at the ids `locate` used.
    let base = builder.map_base();
    for index in 0..builder.subfigures.len() {
        let origin_id = base + 2 * index as u64 + 2;
        let location = builder.point(0.0, 0.0);
        builder.add(
            Some(origin_id),
            simple(
                "AXIS2_PLACEMENT_2D",
                vec![str_param(""), Param::Ref(location), Param::Unset],
            ),
        );
        let subfigure = &builder.subfigures[index];
        let mut items = vec![origin_id];
        items.extend(&subfigure.items);
        let (id, name) = (subfigure.id, subfigure.name.clone());
        let context = builder.context;
        builder.add(
            Some(id),
            simple(
                "DRAUGHTING_SUBFIGURE_REPRESENTATION",
                vec![str_param(&name), refs(&items), Param::Ref(context)],
            ),
        );
        builder.add(
            Some(base + 2 * index as u64 + 1),
            simple(
                "SYMBOL_REPRESENTATION_MAP",
                vec![Param::Ref(origin_id), Param::Ref(id)],
            ),
        );
    }

    // Layers in declaration order, then the sheet.
    let layers = std::mem::take(&mut builder.layers);
    for (id, name, visible, items) in layers {
        let name = decode(&name).unwrap_or_default();
        builder.add(
            Some(id),
            simple(
                "PRESENTATION_LAYER_ASSIGNMENT",
                vec![str_param(&name), str_param(""), refs(&items)],
            ),
        );
        if !visible {
            builder.add(None, simple("INVISIBILITY", vec![refs(&[id])]));
        }
    }
    let box_origin = builder.placement(0.0, 0.0, 0.0);
    let paper = builder.add(
        None,
        simple(
            "PLANAR_BOX",
            vec![
                str_param(""),
                real(width),
                real(height),
                Param::Ref(box_origin),
            ],
        ),
    );
    let items = std::mem::take(&mut builder.sheet_items);
    let context = builder.context;
    let sheet_name = text(sheet.args.first());
    builder.add(
        Some(sheet.id),
        simple(
            "DRAWING_SHEET_REVISION",
            vec![
                str_param(&sheet_name),
                refs(&items),
                Param::Ref(context),
                str_param(""),
            ],
        ),
    );
    builder.add(
        None,
        simple(
            "PRESENTATION_SIZE",
            vec![Param::Ref(sheet.id), Param::Ref(paper)],
        ),
    );
    if builder.spacing > 0 {
        let count = builder.spacing;
        builder.note(format!(
            "character spacing is not applied ({count} text_string_feature(s))"
        ));
    }
    if builder.width > 0 {
        let count = builder.width;
        builder.note(format!(
            "character width is not applied; characters keep the font's proportions ({count} text_string_feature(s))"
        ));
    }
    Ok(Built {
        exchange: builder.ex,
        report: builder.report,
    })
}

/// Width and height in millimetres of a `drawing_sheet_feature(name, type,
/// orientation, x, y)`: types 0–4 are A0–A4 (orientation 0 portrait, 1
/// landscape) and 9 a free size of `x` by `y`.
fn sheet_size(sheet: &Feature) -> std::result::Result<(f64, f64), String> {
    let kind = sheet.args.get(1).and_then(Arg::number);
    let orientation = sheet.args.get(2).and_then(Arg::number);
    match kind {
        Some(9.0) => {
            let x = sheet.args.get(3).and_then(Arg::number);
            let y = sheet.args.get(4).and_then(Arg::number);
            match (x, y) {
                (Some(x), Some(y)) if x > 0.0 && y > 0.0 && x.max(y) <= 100_000.0 => Ok((x, y)),
                _ => Err(format!(
                    "drawing_sheet_feature #{}: a free size (type 9) needs a positive width and height",
                    sheet.id
                )),
            }
        }
        Some(kind) => {
            let Some(&(_, _, long, short)) = SHEET_SIZES
                .iter()
                .find(|(code, ..)| f64::from(*code) == kind)
            else {
                return Err(format!(
                    "drawing_sheet_feature #{}: sheet type {kind} is not A0 to A4 (0 to 4) or free (9)",
                    sheet.id
                ));
            };
            match orientation {
                Some(1.0) => Ok((long, short)),
                Some(0.0) => Ok((short, long)),
                _ => Err(format!(
                    "drawing_sheet_feature #{}: orientation must be 0 (portrait) or 1 (landscape)",
                    sheet.id
                )),
            }
        }
        None => Err(format!(
            "drawing_sheet_feature #{}: no sheet type",
            sheet.id
        )),
    }
}
