//! Dimension and leader callouts whose text has one logical owner.
//!
//! #388 records which callouts refer to which text occurrence without
//! drawing anything. This pass draws a callout only when that record is
//! unambiguous: every text belongs to this callout alone (or to it and
//! its explicitly paired structured dimension value in this placement),
//! its literal is used by no other text occurrence, and the occurrence is
//! not also placed directly on a sheet or view. Its dimension, leader and
//! projection curves are then drawn with their own styles, pre-defined
//! terminators as fixed-proportion symbols (approximate), and the text as
//! written. Anything else stays unsupported and is counted as before.
//!
//! The displayed string is never rewritten. What is read out of it (value,
//! unit, tolerances) is reported beside it, and for a dimension inside a
//! view or subfigure the value is compared with the length of the drawn
//! dimension line; a difference is a warning, not a correction.

mod primary;

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::super::geometry::{self as g};
use super::callouts::text_item;
use super::{
    CALLOUTS, Exchange, Found, IDENTITY, Instance, Issue, MM_TO_PT, Matrix, Node, Paint, Param,
    REPRESENTATIONS, SourceMeta, Stroke, Units, Walk, name_in, push_unique, ref_list, round,
    string_param,
};

/// Callout reports kept per sheet.
const MAX_REPORTED_CALLOUTS: usize = 1_000;
/// Dimension check warnings kept per sheet.
pub(super) const MAX_CALLOUT_WARNINGS: usize = 50;

const DIMENSIONS: &[&str] = &[
    "ANGULAR_DIMENSION",
    "CURVE_DIMENSION",
    "DIAMETER_DIMENSION",
    "LINEAR_DIMENSION",
    "ORDINATE_DIMENSION",
    "RADIUS_DIMENSION",
    "DIMENSION_CURVE_DIRECTED_CALLOUT",
    "STRUCTURED_DIMENSION_CALLOUT",
];
/// Callouts whose meaning is a frame or a datum symbol, not text and lines.
const NOT_DRAWN_CALLOUTS: &[&str] = &[
    "DATUM_FEATURE_CALLOUT",
    "DATUM_TARGET_CALLOUT",
    "GEOMETRICAL_TOLERANCE_CALLOUT",
];
const CALLOUT_CURVES: &[&str] = &[
    "DIMENSION_CURVE",
    "LEADER_CURVE",
    "PROJECTION_CURVE",
    "ANNOTATION_CURVE_OCCURRENCE",
];
const TERMINATORS: &[&str] = &[
    "DIMENSION_CURVE_TERMINATOR",
    "LEADER_TERMINATOR",
    "TERMINATOR_SYMBOL",
];

/// File-wide facts that decide whether a callout text has one owner.
#[derive(Default)]
pub(super) struct Ownership {
    links: HashMap<u64, Option<primary::Pair>>,
    /// Text occurrence → callouts that list it.
    owners: HashMap<u64, usize>,
    /// Text literal or composite text → text occurrences that use it.
    users: HashMap<u64, usize>,
    /// Items listed directly by any representation (drawn there already).
    listed: HashSet<u64>,
}

pub(super) fn ownership(ex: &Exchange) -> Ownership {
    let mut result = Ownership {
        links: primary::index(ex),
        ..Ownership::default()
    };
    for id in &ex.order {
        let instance = &ex.instances[id];
        if let Some(record) = instance.record("DRAUGHTING_CALLOUT") {
            let mut members: Vec<u64> = ref_list(record.params.get(usize::from(!instance.complex)));
            members.sort_unstable();
            members.dedup();
            for member in members {
                *result.owners.entry(member).or_insert(0) += 1;
            }
        }
        if let Some(text) = text_item(instance) {
            *result.users.entry(text).or_insert(0) += 1;
        }
        let representation = if instance.complex {
            instance.record("REPRESENTATION")
        } else {
            instance
                .simple()
                .filter(|record| REPRESENTATIONS.contains(&record.name.as_str()))
        };
        if let Some(record) = representation {
            result.listed.extend(ref_list(record.params.get(1)));
        }
    }
    result
}

/// What a callout's displayed text says, read without changing it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct DisplayedValue {
    /// Symbols before the number as written (`R`, `φ`, `2-φ`, `C`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) prefix: String,
    pub(super) number: f64,
    pub(super) decimals: usize,
    /// Only a unit written in the text; none is assumed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) upper_tolerance: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) lower_tolerance: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(super) suffix: String,
}

const UNITS: &[&str] = &["mm", "cm", "km", "m", "°", "度", "rad", "%"];

fn normalise(c: char) -> char {
    match c {
        '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
        '．' => '.',
        '，' => ',',
        '＋' => '+',
        '－' | '−' | '‐' => '-',
        _ => c,
    }
}

/// A number at the start of `chars`: digits, optional groups of three after
/// commas and a decimal part. Returns the value, decimals and length.
fn number(chars: &[char]) -> Option<(f64, usize, usize)> {
    let mut end = 0;
    let mut text = String::new();
    while end < chars.len() && chars[end].is_ascii_digit() {
        text.push(chars[end]);
        end += 1;
    }
    if text.is_empty() {
        return None;
    }
    // Thousands groups only after a first group of one to three digits,
    // and only whole groups of three.
    if text.len() <= 3 {
        while chars.get(end) == Some(&',')
            && chars
                .get(end + 1..end + 4)
                .is_some_and(|group| group.iter().all(char::is_ascii_digit))
            && !chars.get(end + 4).is_some_and(char::is_ascii_digit)
        {
            text.extend(&chars[end + 1..end + 4]);
            end += 4;
        }
    }
    let mut decimals = 0;
    if chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(char::is_ascii_digit) {
        text.push('.');
        end += 1;
        while end < chars.len() && chars[end].is_ascii_digit() {
            text.push(chars[end]);
            end += 1;
            decimals += 1;
        }
    }
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| (v, decimals, end))
}

fn skip_spaces(chars: &[char], mut at: usize) -> usize {
    while chars.get(at).is_some_and(|c| c.is_whitespace()) {
        at += 1;
    }
    at
}

/// A signed tolerance at `at`: `+0.2`, `-0.1`, or a bare `0`.
fn signed(chars: &[char], at: usize) -> Option<(f64, usize)> {
    let sign = match chars.get(at) {
        Some('+') => 1.0,
        Some('-') => -1.0,
        _ => return None,
    };
    let (value, _, length) = number(&chars[at + 1..])?;
    Some((sign * value, at + 1 + length))
}

/// Reads a displayed dimension text. `None` when it has no number.
pub(super) fn displayed_value(parts: &[String]) -> Option<DisplayedValue> {
    let joined = parts.join(" ");
    let chars: Vec<char> = joined.trim().chars().map(normalise).collect();
    let start = chars.iter().position(char::is_ascii_digit)?;
    let mut prefix: String = chars[..start].iter().collect();
    let mut at = start;
    // A count such as `2-φ22` or `4-M16` belongs to the prefix.
    if let Some((_, 0, length)) = number(&chars[at..])
        && chars.get(at + length) == Some(&'-')
        && chars
            .get(at + length + 1)
            .is_some_and(|c| !c.is_ascii_digit() && !c.is_whitespace())
    {
        prefix.extend(&chars[at..at + length + 1]);
        at += length + 1;
        let next = chars[at..].iter().position(char::is_ascii_digit)?;
        prefix.extend(&chars[at..at + next]);
        at += next;
    }
    let (value, decimals, length) = number(&chars[at..])?;
    at += length;
    let mut unit = None;
    let rest: String = chars[at..].iter().collect();
    for candidate in UNITS {
        if let Some(after) = rest.strip_prefix(candidate)
            && !after.chars().next().is_some_and(|c| c.is_alphabetic())
        {
            unit = Some((*candidate).to_string());
            at += candidate.chars().count();
            break;
        }
    }
    let mut upper = None;
    let mut lower = None;
    at = skip_spaces(&chars, at);
    if chars.get(at) == Some(&'±')
        && let Some((tolerance, _, length)) = number(&chars[at + 1..])
    {
        upper = Some(tolerance);
        lower = Some(-tolerance);
        at += 1 + length;
    } else if let Some((first, next)) = signed(&chars, at) {
        at = next;
        let after = skip_spaces(&chars, at);
        let after = if chars.get(after) == Some(&'/') {
            skip_spaces(&chars, after + 1)
        } else {
            after
        };
        let second = signed(&chars, after).or_else(|| {
            // `+0.2 0`: a zero lower deviation written without a sign.
            (chars.get(after) == Some(&'0')
                && !chars
                    .get(after + 1)
                    .is_some_and(|c| c.is_ascii_digit() || *c == '.'))
            .then_some((0.0, after + 1))
        });
        let first_is_plus = joined_sign(&chars, at, first);
        match second {
            Some((other, next)) => {
                at = next;
                if first_is_plus {
                    upper = Some(first);
                    lower = Some(other);
                } else {
                    upper = Some(other);
                    lower = Some(first);
                }
            }
            None if first_is_plus => upper = Some(first),
            None => lower = Some(first),
        }
    }
    let suffix: String = chars[at.min(chars.len())..].iter().collect();
    Some(DisplayedValue {
        prefix: prefix.trim().to_string(),
        number: value,
        decimals,
        unit,
        upper_tolerance: upper,
        lower_tolerance: lower,
        suffix: suffix.trim().to_string(),
    })
}

/// `Some(true)` filled with the curve colour, `Some(false)` blanked (white),
/// `None` outline only.
fn fill_kind(shape: &str) -> Option<bool> {
    if shape.starts_with("filled") {
        Some(true)
    } else if shape.starts_with("blanked") {
        Some(false)
    } else {
        None
    }
}

/// Whether the signed number ending before `end` was written with `+`.
fn joined_sign(chars: &[char], end: usize, value: f64) -> bool {
    if value > 0.0 {
        return true;
    }
    if value < 0.0 {
        return false;
    }
    // +0 or -0: look back for the sign.
    chars[..end].iter().rev().find(|c| **c == '+' || **c == '-') == Some(&'+')
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct DimensionLine {
    /// Distance between the first and last point of the dimension curve,
    /// in millimetres of the representation that holds the callout.
    pub(super) length_mm: f64,
    pub(super) space: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct TerminatorCounts {
    pub(super) drawn_approximate: usize,
    pub(super) not_drawn: usize,
}

#[derive(Clone, Debug, Serialize)]
struct PrimarySource {
    relationship: String,
    structured_callout: String,
}

pub(super) struct Placement {
    pairs: HashMap<u64, primary::Pair>,
    drawn_members: HashSet<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct CalloutReport {
    /// A single graphical report; the raw reference list retains both ids.
    #[serde(skip_serializing_if = "Option::is_none")]
    primary: Option<PrimarySource>,
    pub(super) id: String,
    pub(super) entity: &'static str,
    pub(super) kind: &'static str,
    /// Outer to inner mapped items or subfigure occurrences; empty on paper.
    pub(super) placement: Vec<String>,
    pub(super) drawn: bool,
    /// Why nothing of it was drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// The text drawn, part by part, exactly as in the SVG.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) texts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) value: Option<DisplayedValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) dimension_line: Option<DimensionLine>,
    /// `agrees`, `differs`, or `not compared: <why>`; dimensions only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) check: Option<String>,
    pub(super) curves: usize,
    pub(super) terminators: TerminatorCounts,
    /// Members that are not drawn, by entity.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) not_drawn: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct Callouts {
    pub(super) items: Vec<CalloutReport>,
    pub(super) truncated: bool,
}

impl Callouts {
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty() && !self.truncated
    }
}

/// `(styles, item)` of a styled member, simple or complex.
fn styled_parts(instance: &Instance) -> Option<(Option<&Param>, Option<u64>)> {
    if instance.complex {
        let record = instance.record("STYLED_ITEM")?;
        Some((
            record.params.first(),
            record.params.get(1).and_then(Param::reference),
        ))
    } else {
        let record = instance.simple()?;
        Some((
            record.params.get(1),
            record.params.get(2).and_then(Param::reference),
        ))
    }
}

/// SXF Ver.3.1 AP202 subset §3-1-2. ASSOCIATIVE_DRAUGHTING alone also
/// covers non-SXF drawings. Require a single unambiguous level-2 header
/// and an explicit exchange version, not a converter name or API version.
pub(super) fn sxf_dimension_factors(ex: &Exchange) -> bool {
    let [description, file, schema] = ex.header.as_slice() else {
        return false;
    };
    let single = |p: &[Param], expected: &[u8]| matches!(p.first().and_then(Param::list), Some([Param::Str(name)]) if name == expected);
    if description.name != "FILE_DESCRIPTION"
        || !single(&description.params, b"SCADEC level2 AP202_mode")
        || schema.name != "FILE_SCHEMA"
        || !single(&schema.params, b"ASSOCIATIVE_DRAUGHTING")
        || file.name != "FILE_NAME"
    {
        return false;
    }
    let [_, _, _, _, Param::Str(preprocessor), _, _] = file.params.as_slice() else {
        return false;
    };
    let Some((producer, version)) = std::str::from_utf8(preprocessor)
        .ok()
        .and_then(|s| s.split_once("$$"))
    else {
        return false;
    };
    !producer.trim().is_empty() && matches!(version, "3.0" | "3.1")
}

/// The five SXF dimension features whose arrows carry a placement factor.
const SXF_FACTOR_DIMENSIONS: &[&str] = &[
    "LINEAR_DIMENSION",
    "CURVE_DIMENSION",
    "ANGULAR_DIMENSION",
    "RADIUS_DIMENSION",
    "DIAMETER_DIMENSION",
];

/// AP202 subset §2-1-23, ARROW_BODY. Radius dimensions have one
/// unnamed end; linear and angular dimensions name each end explicitly.
/// A diameter or arc length dimension is accepted only with the same
/// SXF end names on the matching ends; nothing is inferred without them.
fn sxf_dimension_end(instance: &Instance, entity: &str) -> bool {
    let Some(end) = instance.record("DIMENSION_CURVE_TERMINATOR") else {
        return false;
    };
    let name = if instance.complex {
        instance
            .record("REPRESENTATION_ITEM")
            .and_then(|r| r.params.first())
    } else {
        end.params.first()
    }
    .and_then(Param::string);
    let role = end.params.last().and_then(Param::enumeration);
    if entity == "RADIUS_DIMENSION" {
        return matches!((role, name), (Some("ORIGIN"), Some(b" ")));
    }
    SXF_FACTOR_DIMENSIONS.contains(&entity)
        && matches!(
            (role, name),
            (Some("ORIGIN"), Some(b"$$SXF_arw_1")) | (Some("TARGET"), Some(b"$$SXF_arw_2"))
        )
}

/// The annotated curve of a terminator.
fn annotated_curve(instance: &Instance) -> Option<u64> {
    if instance.complex {
        instance
            .record("TERMINATOR_SYMBOL")?
            .params
            .first()?
            .reference()
    } else {
        instance.simple()?.params.get(3)?.reference()
    }
}

enum Member {
    Text(u64, u64),
    Curve(u64, &'static str),
    Terminator(u64),
    Other(String),
}

impl Walk<'_> {
    pub(super) fn dimension_placement(
        &self,
        items: &[u64],
        units: &Units,
        inherited: Option<usize>,
    ) -> Placement {
        Placement {
            pairs: self.primary_pairs(items, units, inherited),
            drawn_members: HashSet::new(),
        }
    }

    fn classify(&self, member: u64) -> Member {
        let Ok(instance) = self.r.get(member) else {
            return Member::Other(format!("#{member} (not defined)"));
        };
        if let Some(literal) = text_item(instance) {
            if self.r.ex.instances.get(&literal).is_some_and(|text| {
                text.has("TEXT_LITERAL")
                    || text.simple().is_some_and(|r| {
                        super::TEXT_LITERALS.contains(&r.name.as_str())
                            || super::COMPOSITE_TEXTS.contains(&r.name.as_str())
                    })
            }) {
                return Member::Text(member, literal);
            }
            return Member::Other(instance.type_name());
        }
        if name_in(instance, TERMINATORS).is_some() {
            return Member::Terminator(member);
        }
        if let Some(name) = name_in(instance, CALLOUT_CURVES) {
            return Member::Curve(member, name);
        }
        Member::Other(instance.type_name())
    }

    fn report_callout(&mut self, report: CalloutReport) {
        if self.callouts.items.len() < MAX_REPORTED_CALLOUTS {
            self.callouts.items.push(report);
        } else {
            self.callouts.truncated = true;
        }
    }

    /// Draws a callout when its text has one owner; otherwise reports why
    /// not and returns it as unsupported, as before.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn callout(
        &mut self,
        id: u64,
        instance: &Instance,
        name: &'static str,
        to_mm: Matrix,
        units: &Units,
        bucket: usize,
        inherited: Option<usize>,
        depth: usize,
        drawing: &mut Placement,
    ) -> Found<()> {
        // callout_links records both references in source order. Only the
        // graphical half emits a report and draws the common value.
        let pair = drawing.pairs.get(&id);
        if pair.is_some_and(|pair| id == pair.structured) {
            return Ok(());
        }
        let drawn_members = &mut drawing.drawn_members;
        let entity = CALLOUTS
            .iter()
            .rev()
            .copied()
            .find(|candidate| instance.has(candidate))
            .unwrap_or("DRAUGHTING_CALLOUT");
        let kind = if DIMENSIONS.contains(&entity) {
            "dimension"
        } else if entity == "LEADER_DIRECTED_CALLOUT" {
            "leader"
        } else {
            "annotation"
        };
        let placement: Vec<String> = self.stack[1..self.stack.len().saturating_sub(1)]
            .iter()
            .map(|n| format!("#{n}"))
            .collect();
        let members = instance
            .record("DRAUGHTING_CALLOUT")
            .map(|record| ref_list(record.params.get(usize::from(!instance.complex))))
            .unwrap_or_default();
        let classified: Vec<Member> = members.iter().map(|m| self.classify(*m)).collect();
        let texts: Vec<(u64, u64)> = classified
            .iter()
            .filter_map(|m| match m {
                Member::Text(occurrence, literal) => Some((*occurrence, *literal)),
                _ => None,
            })
            .collect();
        let ownership = &self.index.ownership;
        let reason = if pair.is_none() && ownership.links.contains_key(&id) {
            Some("no unambiguous primary dimension and structured value in this placement".into())
        } else if NOT_DRAWN_CALLOUTS.contains(&entity) {
            Some(format!("{entity} frames and datum symbols are not drawn"))
        } else if texts.is_empty() {
            Some("no text occurrence among its contents".to_string())
        } else {
            texts.iter().find_map(|(occurrence, literal)| {
                let owners = ownership.owners.get(occurrence).copied().unwrap_or(0);
                let users = ownership.users.get(literal).copied().unwrap_or(0);
                if owners > 1 && pair.is_none() {
                    Some(format!(
                        "text occurrence #{occurrence} belongs to {owners} callouts"
                    ))
                } else if users > 1 {
                    Some(format!(
                        "text #{literal} is shown by {users} text occurrences"
                    ))
                } else if ownership.listed.contains(occurrence) {
                    Some(format!(
                        "text occurrence #{occurrence} is also placed directly on a sheet or view"
                    ))
                } else {
                    None
                }
            })
        };
        if let Some(reason) = reason {
            self.report_callout(CalloutReport {
                primary: None,
                id: format!("#{id}"),
                entity,
                kind,
                placement,
                drawn: false,
                reason: Some(reason),
                texts: Vec::new(),
                value: None,
                dimension_line: None,
                check: None,
                curves: 0,
                terminators: TerminatorCounts::default(),
                not_drawn: Vec::new(),
            });
            return Err(Issue::Unsupported(name.into()));
        }
        let layer = self.layer_for(&[id], inherited);
        if self.hidden_by(&[id], layer) {
            self.hidden += 1;
            return Ok(());
        }
        let mut report = CalloutReport {
            primary: pair.map(|pair| PrimarySource {
                relationship: format!("#{}", pair.relationship),
                structured_callout: format!("#{}", pair.structured),
            }),
            id: format!("#{id}"),
            entity,
            kind,
            placement,
            drawn: true,
            reason: None,
            texts: Vec::new(),
            value: None,
            dimension_line: None,
            check: None,
            curves: 0,
            terminators: TerminatorCounts::default(),
            not_drawn: Vec::new(),
        };
        // Require one typed line in unscaled mm paper space. General
        // view scales remain separate; symbol_mm ignores subfigure scale.
        let sxf_curve = if self.index.sxf_dimension_factors
            && self.sheet_unit_mm == 1.0
            && self.symbol_mm == 1.0
            && SXF_FACTOR_DIMENSIONS.contains(&entity)
            && !instance.has("LEADER_DIRECTED_CALLOUT")
        {
            let mut curves = classified.iter().filter_map(|m| match m {
                Member::Curve(id, "DIMENSION_CURVE") => Some(*id),
                _ => None,
            });
            curves
                .next()
                .filter(|_| curves.next().is_none())
                .map(|curve| (curve, entity))
        } else {
            None
        };
        let mut dimension_curve = None;
        let mut typed_dimension_curve = false;
        let mut terminators = Vec::new();
        // Reached styled occurrences are not orphans (the page still
        // reports any unsupported member or symbol separately).
        self.visited.extend(members);
        for member in classified {
            match member {
                Member::Text(occurrence, _) => {
                    let Some((styles, Some(item))) =
                        self.r.get(occurrence).ok().and_then(styled_parts)
                    else {
                        self.issue(Issue::Unresolved(format!(
                            "item of callout text #{occurrence}"
                        )));
                        continue;
                    };
                    let member_layer = self.layer_for(&[occurrence, item], layer);
                    if self.hidden_by(&[occurrence, item], member_layer) {
                        self.hidden += 1;
                        continue;
                    }
                    let style_ids = self.style_ids(styles);
                    self.role = Some(match kind {
                        "dimension" => "sxf:dimension-text",
                        "leader" => "sxf:leader-text",
                        _ => "sxf:callout-text",
                    });
                    self.callout_owner = Some(id);
                    self.captured = Some(Vec::new());
                    let result = self.geometry(
                        item,
                        &style_ids,
                        to_mm,
                        units,
                        bucket,
                        member_layer,
                        depth,
                        occurrence,
                    );
                    self.role = None;
                    self.callout_owner = None;
                    report
                        .texts
                        .extend(self.captured.take().unwrap_or_default());
                    if let Err(issue) = result {
                        self.issue(issue);
                    }
                }
                Member::Curve(occurrence, curve_entity) => {
                    let Some((styles, Some(item))) =
                        self.r.get(occurrence).ok().and_then(styled_parts)
                    else {
                        self.issue(Issue::Unresolved(format!(
                            "item of callout curve #{occurrence}"
                        )));
                        continue;
                    };
                    // The dimension line: the DIMENSION_CURVE, else the first
                    // curve of a dimension.
                    if curve_entity == "DIMENSION_CURVE" && !typed_dimension_curve {
                        dimension_curve = Some(item);
                        typed_dimension_curve = true;
                    } else if dimension_curve.is_none() && kind == "dimension" {
                        dimension_curve = Some(item);
                    }
                    // Already drawn as an item of the representation, or by
                    // another callout in this placement.
                    if self.index.ownership.listed.contains(&occurrence)
                        || !drawn_members.insert(occurrence)
                    {
                        continue;
                    }
                    let member_layer = self.layer_for(&[occurrence, item], layer);
                    if self.hidden_by(&[occurrence, item], member_layer) {
                        self.hidden += 1;
                        continue;
                    }
                    let style_ids = self.style_ids(styles);
                    self.role = Some(match curve_entity {
                        "DIMENSION_CURVE" => "sxf:dimension-curve",
                        "LEADER_CURVE" => "sxf:leader-curve",
                        "PROJECTION_CURVE" => "sxf:projection-curve",
                        _ => "sxf:callout-curve",
                    });
                    let result = self.geometry(
                        item,
                        &style_ids,
                        to_mm,
                        units,
                        bucket,
                        member_layer,
                        depth,
                        occurrence,
                    );
                    self.role = None;
                    match result {
                        Ok(()) => report.curves += 1,
                        Err(issue) => self.issue(issue),
                    }
                }
                Member::Terminator(occurrence) => terminators.push(occurrence),
                Member::Other(entity) => {
                    report.not_drawn.push(entity.clone());
                    self.issue(Issue::Unsupported(entity));
                }
            }
        }
        for occurrence in terminators {
            if !drawn_members.insert(occurrence) {
                continue;
            }
            match self.terminator(occurrence, to_mm, bucket, layer, sxf_curve) {
                Ok(true) => report.terminators.drawn_approximate += 1,
                Ok(false) => {}
                Err(issue) => {
                    report.terminators.not_drawn += 1;
                    self.issue(issue);
                }
            }
        }
        if pair.is_some() && matches!(entity, "ANGULAR_DIMENSION" | "RADIUS_DIMENSION") {
            // A displayed angle may be sexagesimal and a radius line need
            // not run from the centre. Keep the label, not a guessed value.
            report.check = Some(format!(
                "not compared: {entity} does not measure the line span"
            ));
        } else if kind == "dimension" {
            report.value = displayed_value(&report.texts);
            report.dimension_line = dimension_curve.and_then(|curve| {
                self.polyline_span(curve).map(|length| DimensionLine {
                    length_mm: round(length * units.length_mm, 6),
                    space: if self.representations.len() > 1 {
                        format!(
                            "{} (the view or subfigure that holds the callout)",
                            self.representations
                                .last()
                                .map(|r| format!("#{r}"))
                                .unwrap_or_default()
                        )
                    } else {
                        "sheet paper".into()
                    },
                })
            });
            report.check = Some(self.check(&report, entity));
        }
        self.report_callout(report);
        Ok(())
    }

    /// The straight distance between the ends of a `POLYLINE`.
    fn polyline_span(&self, curve: u64) -> Option<f64> {
        let record = self.r.ex.instances.get(&curve)?.simple()?;
        if record.name != "POLYLINE" {
            return None;
        }
        let points = ref_list(record.params.get(1));
        let first = self.r.point(*points.first()?).ok()?;
        let last = self.r.point(*points.last()?).ok()?;
        (points.len() >= 2).then(|| (last.0 - first.0).hypot(last.1 - first.1))
    }

    fn check(&mut self, report: &CalloutReport, entity: &str) -> String {
        let Some(value) = &report.value else {
            return "not compared: the text has no number".into();
        };
        if matches!(
            entity,
            "ANGULAR_DIMENSION" | "RADIUS_DIMENSION" | "ORDINATE_DIMENSION" | "CURVE_DIMENSION"
        ) {
            return format!("not compared: {entity} is not a straight length");
        }
        let factor = match value.unit.as_deref() {
            None | Some("mm") => 1.0,
            Some("cm") => 10.0,
            Some("m") => 1000.0,
            Some("km") => 1_000_000.0,
            Some(other) => return format!("not compared: unit {other} is not a length"),
        };
        let Some(line) = &report.dimension_line else {
            return "not compared: no dimension curve drawn as a POLYLINE".into();
        };
        if self.representations.len() <= 1 {
            return "not compared: on sheet paper, where the drawing scale of the dimensioned object is not known".into();
        }
        let displayed = value.number * factor;
        let tolerance = 0.5 * 10f64.powi(-(value.decimals as i32)) * factor + 1e-9 * displayed;
        if (line.length_mm - displayed).abs() <= tolerance {
            "agrees".into()
        } else {
            let message = format!(
                "dimension {} {:?} reads {} mm but its dimension line is {} mm long; the text is drawn as written",
                report.id,
                report.texts.join(" "),
                round(displayed, 6),
                line.length_mm
            );
            if self.callout_warnings.len() < MAX_CALLOUT_WARNINGS {
                push_unique(&mut self.callout_warnings, message);
            }
            "differs".into()
        }
    }

    /// Draws a pre-defined terminator symbol at its target. `Ok(false)` when
    /// it is hidden.
    fn terminator(
        &mut self,
        occurrence: u64,
        to_mm: Matrix,
        bucket: usize,
        inherited: Option<usize>,
        sxf_curve: Option<(u64, &'static str)>,
    ) -> Found<bool> {
        let instance = self.r.get(occurrence)?;
        let (styles, item) =
            styled_parts(instance).ok_or_else(|| Issue::Unsupported(instance.type_name()))?;
        let item =
            item.ok_or_else(|| Issue::Unresolved(format!("item of terminator #{occurrence}")))?;
        let layer = self.layer_for(&[occurrence, item], inherited);
        if self.hidden_by(&[occurrence, item], layer) {
            self.hidden += 1;
            return Ok(false);
        }
        let symbol = self.r.get(item)?;
        let record = symbol
            .simple()
            .filter(|r| r.name == "DEFINED_SYMBOL")
            .ok_or_else(|| Issue::Unsupported(format!("terminator {}", symbol.type_name())))?;
        let definition = record
            .params
            .get(1)
            .and_then(Param::reference)
            .and_then(|id| self.r.ex.instances.get(&id))
            .and_then(Instance::simple)
            .filter(|r| r.name.contains("PRE_DEFINED") && r.name.contains("SYMBOL"))
            .ok_or_else(|| Issue::Unsupported("terminator symbol (not pre-defined)".into()))?;
        let shape = string_param(definition.params.first()).to_ascii_lowercase();
        let target = record
            .params
            .get(2)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("target of DEFINED_SYMBOL #{item}")))?;
        let (frame, size) = self.r.symbol_target(target)?;
        let placed = g::compose(to_mm, frame);
        let tip = g::apply(placed, (0.0, 0.0));
        // The size is a paper size: subfigure scales do not apply (SXF
        // Ver.3.1 AP202 subset 3-2-23(B)), only the tip and direction
        // follow the placement.
        // SXF AP202 subset §2-1-23: the target scales are ratios.
        // Feature specification pp.44–45: code 9 = 7.5 × 2.5 mm,
        // code 7 = diameter 2.5 mm. No inference from numeric size.
        let standard = sxf_curve.is_some_and(|(curve, entity)| {
            annotated_curve(instance) == Some(curve) && sxf_dimension_end(instance, entity)
        }) && size < 1e15
            && !instance.has("LEADER_TERMINATOR")
            && self.index.ownership.owners.get(&occurrence) == Some(&1)
            && definition.name == "PRE_DEFINED_TERMINATOR_SYMBOL"
            && matches!(shape.as_str(), "open arrow" | "filled dot");
        let length = if standard {
            size * 7.5
        } else {
            size * self.symbol_mm
        };
        let dot_radius_mm = if standard { size * 1.25 } else { length / 4.0 };
        // Outward along the annotated curve's nearest end, else the
        // target's x axis.
        let direction = annotated_curve(instance)
            .and_then(|curve| self.curve_end_direction(curve, to_mm, tip))
            .or_else(|| g::normalize(g::apply_vector(placed, (1.0, 0.0))))
            .ok_or_else(|| Issue::Unresolved(format!("direction of terminator #{occurrence}")))?;
        // A mirrored placement turns the symbol's other axis over.
        let normal = if g::determinant(placed) < 0.0 {
            (direction.1, -direction.0)
        } else {
            (-direction.1, direction.0)
        };
        let at = |along: f64, across: f64| {
            g::apply(
                self.to_page,
                (
                    tip.0 + direction.0 * along + normal.0 * across,
                    tip.1 + direction.1 * along + normal.1 * across,
                ),
            )
        };
        let point =
            |p: (f64, f64)| format!("{} {}", super::number_text(p.0), super::number_text(p.1));
        let half = length / 6.0;
        let (path, filled) = match shape.as_str() {
            "filled arrow" | "blanked arrow" | "unfilled arrow" | "open arrow" => {
                let closed = shape != "open arrow";
                let mut path = format!(
                    "M{}L{}L{}",
                    point(at(-length, half)),
                    point(at(0.0, 0.0)),
                    point(at(-length, -half))
                );
                if closed {
                    path.push('Z');
                }
                (path, fill_kind(&shape))
            }
            "filled dot" | "unfilled dot" | "blanked dot" => {
                let r = dot_radius_mm * MM_TO_PT;
                let centre = at(0.0, 0.0);
                let rt = super::number_text(r);
                let path = format!(
                    "M{}A{rt} {rt} 0 1 0 {}A{rt} {rt} 0 1 0 {}Z",
                    point((centre.0 + r, centre.1)),
                    point((centre.0 - r, centre.1)),
                    point((centre.0 + r, centre.1))
                );
                (path, fill_kind(&shape))
            }
            "slash" => {
                let path = format!(
                    "M{}L{}",
                    point(at(-length / 2.0, -length / 2.0)),
                    point(at(length / 2.0, length / 2.0))
                );
                (path, None)
            }
            other => {
                return Err(Issue::Unsupported(format!("terminator symbol {other:?}")));
            }
        };
        self.take_budget(4)?;
        let style = self.curve_style(&self.style_ids(styles));
        push_unique(
            &mut self.notes,
            if standard {
                "SXF dimension terminator symbols: target factors applied to open arrows (7.5 by 2.5 mm) or filled dots (diameter 2.5 mm); approximate, not the producer's glyphs"
            } else {
                "pre-defined terminator symbols (arrows, dots, slashes) are drawn at fixed proportions (arrow 1:3, dot diameter half the size) from the symbol target's size, a paper size that subfigure scales do not change, not the producer's glyphs"
            }.into(),
        );
        self.drawn.terminators += 1;
        let fill = match filled {
            Some(true) => Paint::solid(style.colour.clone()),
            Some(false) => Paint::solid("#FFFFFF".to_string()),
            None => Paint::None,
        };
        let node = Node::Path {
            id: self.node_id(),
            d: path,
            fill_rule: String::new(),
            fill,
            stroke: Stroke {
                paint: Paint::solid(style.colour),
                width: style.width_mm * MM_TO_PT,
                ..Stroke::default()
            },
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                source_id: format!("#{occurrence}"),
                semantic_role: "sxf:terminator".into(),
                ..SourceMeta::default()
            },
        };
        self.push(bucket, layer, node);
        Ok(true)
    }

    /// Unit vector pointing out of a polyline at the end nearest `tip`,
    /// in paper millimetres.
    fn curve_end_direction(
        &self,
        curve: u64,
        to_mm: Matrix,
        tip: (f64, f64),
    ) -> Option<(f64, f64)> {
        let (_, item) = styled_parts(self.r.ex.instances.get(&curve)?)?;
        let record = self.r.ex.instances.get(&item?)?.simple()?;
        if record.name != "POLYLINE" {
            return None;
        }
        let points: Vec<(f64, f64)> = ref_list(record.params.get(1))
            .iter()
            .map(|p| self.r.point(*p).ok().map(|p| g::apply(to_mm, p)))
            .collect::<Option<_>>()?;
        if points.len() < 2 {
            return None;
        }
        let distance = |p: (f64, f64)| (p.0 - tip.0).hypot(p.1 - tip.1);
        let (end, inner) = if distance(points[0]) <= distance(points[points.len() - 1]) {
            (points[0], points[1])
        } else {
            (points[points.len() - 1], points[points.len() - 2])
        };
        g::normalize((end.0 - inner.0, end.1 - inner.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(parts: &[&str]) -> Option<DisplayedValue> {
        displayed_value(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn displayed_values_keep_prefix_unit_and_tolerances_apart() {
        let v = read(&["1,250"]).unwrap();
        assert_eq!((v.number, v.decimals, v.unit.as_deref()), (1250.0, 0, None));
        let v = read(&["φ300"]).unwrap();
        assert_eq!((v.prefix.as_str(), v.number), ("φ", 300.0));
        let v = read(&["2-φ22"]).unwrap();
        assert_eq!((v.prefix.as_str(), v.number), ("2-φ", 22.0));
        let v = read(&["R25.5"]).unwrap();
        assert_eq!((v.prefix.as_str(), v.number, v.decimals), ("R", 25.5, 1));
        let v = read(&["25±0.1"]).unwrap();
        assert_eq!(
            (v.upper_tolerance, v.lower_tolerance),
            (Some(0.1), Some(-0.1))
        );
        let v = read(&["25", "+0.2", "-0.1"]).unwrap();
        assert_eq!(
            (v.upper_tolerance, v.lower_tolerance),
            (Some(0.2), Some(-0.1))
        );
        let v = read(&["25 -0.1/+0.2"]).unwrap();
        assert_eq!(
            (v.upper_tolerance, v.lower_tolerance),
            (Some(0.2), Some(-0.1))
        );
        let v = read(&["40 +0.3 0"]).unwrap();
        assert_eq!(
            (v.upper_tolerance, v.lower_tolerance),
            (Some(0.3), Some(0.0))
        );
        let v = read(&["１２．５ｍ"]).unwrap();
        assert_eq!((v.number, v.decimals), (12.5, 1));
        let v = read(&["12.5m"]).unwrap();
        assert_eq!(v.unit.as_deref(), Some("m"));
        let v = read(&["45°"]).unwrap();
        assert_eq!(v.unit.as_deref(), Some("°"));
        let v = read(&["1250 (参考)"]).unwrap();
        assert_eq!(v.suffix, "(参考)");
        let v = read(&["12,34"]).unwrap();
        assert_eq!((v.number, v.suffix.as_str()), (12.0, ",34"));
        assert!(read(&["ひび割れ"]).is_none());
    }
}
