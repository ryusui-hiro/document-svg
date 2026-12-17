//! Units and references: length and angle units, the resolver that follows
//! Part 21 references to numbers, points and placements, and the index of
//! layers and styles built once per exchange.

use std::collections::{HashMap, HashSet};

use crate::cad::sxf::geometry as g;
use crate::cad::sxf::part21::{Exchange, Instance, Param};
use crate::cad::sxf::strings;
use crate::ir::Matrix;

use super::{Found, Issue, MAX_REFERENCE_DEPTH, REPRESENTATIONS, STYLED_ITEMS, dimensions};

pub(super) struct Units {
    pub(super) length_mm: f64,
    pub(super) length_name: String,
    pub(super) angle_rad: Option<f64>,
}

pub(super) struct Layer {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) visible: bool,
}

/// File-wide lookups built once.
pub(super) struct Index {
    pub(super) sizes: HashMap<u64, u64>,
    pub(super) layer_of: HashMap<u64, usize>,
    pub(super) layers: Vec<Layer>,
    pub(super) invisible: HashSet<u64>,
    pub(super) usage: HashMap<u64, (Option<String>, Option<u64>)>,
    pub(super) styled: Vec<u64>,
    pub(super) ownership: dimensions::Ownership,
    pub(super) sxf_dimension_factors: bool,
}

pub(super) fn name_in(instance: &Instance, names: &[&'static str]) -> Option<&'static str> {
    names.iter().find(|name| instance.has(name)).copied()
}

pub(super) fn string_param(param: Option<&Param>) -> String {
    param
        .and_then(Param::string)
        .map(|bytes| strings::decode(bytes).text)
        .unwrap_or_default()
}

pub(super) fn ref_list(param: Option<&Param>) -> Vec<u64> {
    param
        .and_then(Param::list)
        .map(|items| items.iter().filter_map(Param::reference).collect())
        .unwrap_or_default()
}

pub(super) fn number_text(value: f64) -> String {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let rounded = if rounded == 0.0 { 0.0 } else { rounded };
    let mut text = format!("{rounded:.4}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

pub(super) fn round(value: f64, places: i32) -> f64 {
    let factor = 10f64.powi(places);
    let rounded = (value * factor).round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn si_prefix(param: Option<&Param>) -> Option<f64> {
    let Some(param) = param else {
        return Some(1.0);
    };
    if matches!(param, Param::Unset) {
        return Some(1.0);
    }
    Some(match param.enumeration()? {
        "EXA" => 1e18,
        "PETA" => 1e15,
        "TERA" => 1e12,
        "GIGA" => 1e9,
        "MEGA" => 1e6,
        "KILO" => 1e3,
        "HECTO" => 1e2,
        "DECA" => 1e1,
        "DECI" => 1e-1,
        "CENTI" => 1e-2,
        "MILLI" => 1e-3,
        "MICRO" => 1e-6,
        "NANO" => 1e-9,
        "PICO" => 1e-12,
        "FEMTO" => 1e-15,
        "ATTO" => 1e-18,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum UnitKind {
    Length,
    Angle,
    Other,
}

pub(super) struct Resolver<'a> {
    pub(super) ex: &'a Exchange,
}

impl<'a> Resolver<'a> {
    pub(super) fn get(&self, id: u64) -> Found<&'a Instance> {
        self.ex
            .instances
            .get(&id)
            .ok_or_else(|| Issue::Unresolved(format!("#{id} is referenced but not defined")))
    }

    /// `(entity, name, items, context)` of a representation.
    pub(super) fn representation(&self, instance: &'a Instance) -> Option<(String, &'a [Param])> {
        if let Some(record) = instance.simple() {
            return (REPRESENTATIONS.contains(&record.name.as_str()) && record.params.len() >= 3)
                .then(|| (record.name.clone(), record.params.as_slice()));
        }
        let record = instance.record("REPRESENTATION")?;
        let entity = REPRESENTATIONS
            .iter()
            .find(|name| instance.has(name))
            .copied()
            .unwrap_or("REPRESENTATION");
        (record.params.len() >= 3).then(|| (entity.to_string(), record.params.as_slice()))
    }

    pub(super) fn unit(&self, id: u64, depth: usize) -> Found<(UnitKind, f64, String)> {
        if depth > MAX_REFERENCE_DEPTH {
            return Err(Issue::Limit(format!(
                "unit conversions nested deeper than {MAX_REFERENCE_DEPTH}"
            )));
        }
        let instance = self.get(id)?;
        let mut kind = if instance.has("LENGTH_UNIT") {
            UnitKind::Length
        } else if instance.has("PLANE_ANGLE_UNIT") {
            UnitKind::Angle
        } else {
            UnitKind::Other
        };
        if let Some(si) = instance.record("SI_UNIT") {
            // Complex: SI_UNIT(prefix, name); simple: SI_UNIT(dimensions, prefix, name).
            let offset = usize::from(!instance.complex);
            let prefix = si_prefix(si.params.get(offset))
                .ok_or_else(|| Issue::Unsupported(format!("SI prefix in #{id}")))?;
            let name = si
                .params
                .get(offset + 1)
                .and_then(Param::enumeration)
                .unwrap_or("");
            let prefix_name = si
                .params
                .get(offset)
                .and_then(Param::enumeration)
                .map(|p| p.to_ascii_lowercase())
                .unwrap_or_default();
            return match name {
                "METRE" => {
                    kind = UnitKind::Length;
                    Ok((kind, prefix * 1000.0, format!("{prefix_name}metre")))
                }
                "RADIAN" => Ok((UnitKind::Angle, prefix, format!("{prefix_name}radian"))),
                _ => Ok((kind, prefix, name.to_ascii_lowercase())),
            };
        }
        if let Some(conversion) = instance.record("CONVERSION_BASED_UNIT") {
            let offset = usize::from(!instance.complex);
            let name = string_param(conversion.params.get(offset));
            let measure = conversion
                .params
                .get(offset + 1)
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("conversion factor of #{id}")))?;
            let (value, unit) = self.measure(measure)?;
            let (unit_kind, factor, _) = self.unit(unit, depth + 1)?;
            let kind = if kind == UnitKind::Other {
                unit_kind
            } else {
                kind
            };
            return Ok((kind, value * factor, name));
        }
        Err(Issue::Unsupported(format!(
            "unit #{id} {}",
            instance.type_name()
        )))
    }

    /// `(value, unit)` of a measure with unit, simple or complex.
    pub(super) fn measure(&self, id: u64) -> Found<(f64, u64)> {
        let instance = self.get(id)?;
        let params = if let Some(record) = instance.record("MEASURE_WITH_UNIT") {
            &record.params
        } else if let Some(record) = instance
            .simple()
            .filter(|r| r.name.ends_with("MEASURE_WITH_UNIT"))
        {
            &record.params
        } else {
            return Err(Issue::Unsupported(format!(
                "measure #{id} {}",
                instance.type_name()
            )));
        };
        let value = params
            .first()
            .and_then(Param::number)
            .ok_or_else(|| Issue::Unresolved(format!("value of measure #{id}")))?;
        let unit = params
            .get(1)
            .and_then(Param::reference)
            .ok_or_else(|| Issue::Unresolved(format!("unit of measure #{id}")))?;
        Ok((value, unit))
    }

    pub(super) fn context_units(&self, id: u64) -> Found<Units> {
        let instance = self.get(id)?;
        if let Some(geometric) = instance.record("GEOMETRIC_REPRESENTATION_CONTEXT") {
            let offset = if instance.complex { 0 } else { 2 };
            if let Some(dimension) = geometric.params.get(offset).and_then(Param::number)
                && dimension != 2.0
            {
                return Err(Issue::Unsupported(format!(
                    "{dimension}-dimensional representation context #{id}"
                )));
            }
        }
        let units = if let Some(record) = instance.record("GLOBAL_UNIT_ASSIGNED_CONTEXT") {
            let offset = if instance.complex { 0 } else { 2 };
            ref_list(record.params.get(offset))
        } else {
            Vec::new()
        };
        let mut length = None;
        let mut angle = None;
        for unit in units {
            match self.unit(unit, 0) {
                Ok((UnitKind::Length, factor, name)) => {
                    if length.is_some() {
                        return Err(Issue::Unresolved(format!(
                            "context #{id} assigns multiple length units"
                        )));
                    }
                    length = Some((factor, name));
                }
                Ok((UnitKind::Angle, factor, _)) => angle = Some(factor),
                Ok(_) => {}
                Err(issue) => return Err(issue),
            }
        }
        let (length_mm, length_name) = length
            .ok_or_else(|| Issue::Unresolved(format!("context #{id} assigns no length unit")))?;
        if !(length_mm.is_finite() && length_mm > 0.0) {
            return Err(Issue::Unresolved(format!(
                "context #{id} has a length unit of {length_mm} mm"
            )));
        }
        Ok(Units {
            length_mm,
            length_name,
            angle_rad: angle.filter(|value: &f64| value.is_finite() && *value > 0.0),
        })
    }

    pub(super) fn point(&self, id: u64) -> Found<(f64, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "CARTESIAN_POINT")
            .ok_or_else(|| Issue::Unsupported(format!("point {}", instance.type_name())))?;
        let coordinates = record
            .params
            .get(1)
            .and_then(Param::list)
            .ok_or_else(|| Issue::Unresolved(format!("coordinates of #{id}")))?;
        let values: Vec<f64> = coordinates.iter().filter_map(Param::number).collect();
        match values.as_slice() {
            [x, y] => Ok((*x, *y)),
            [x, y, z] if *z == 0.0 => Ok((*x, *y)),
            [_, _, _] => Err(Issue::Unsupported("3D CARTESIAN_POINT".into())),
            _ => Err(Issue::Unresolved(format!("coordinates of #{id}"))),
        }
    }

    pub(super) fn direction(&self, id: u64) -> Found<(f64, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "DIRECTION")
            .ok_or_else(|| Issue::Unsupported(format!("direction {}", instance.type_name())))?;
        let ratios: Vec<f64> = record
            .params
            .get(1)
            .and_then(Param::list)
            .map(|items| items.iter().filter_map(Param::number).collect())
            .unwrap_or_default();
        let vector = match ratios.as_slice() {
            [x, y] => (*x, *y),
            [x, y, z] if *z == 0.0 => (*x, *y),
            [_, _, _] => return Err(Issue::Unsupported("3D DIRECTION".into())),
            _ => return Err(Issue::Unresolved(format!("ratios of #{id}"))),
        };
        g::normalize(vector).ok_or_else(|| Issue::Unresolved(format!("zero DIRECTION #{id}")))
    }

    /// An `AXIS2_PLACEMENT_2D` as the map from its local frame to the parent.
    pub(super) fn placement(&self, id: u64) -> Found<Matrix> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|record| record.name == "AXIS2_PLACEMENT_2D")
            .ok_or_else(|| Issue::Unsupported(instance.type_name()))?;
        let (x, y) = self.point(
            record
                .params
                .get(1)
                .and_then(Param::reference)
                .ok_or_else(|| Issue::Unresolved(format!("location of #{id}")))?,
        )?;
        let (dx, dy) = match record.params.get(2) {
            Some(Param::Ref(direction)) => self.direction(*direction)?,
            Some(Param::Unset) | None => (1.0, 0.0),
            _ => {
                return Err(Issue::Unresolved(format!(
                    "direction of AXIS2_PLACEMENT_2D #{id}"
                )));
            }
        };
        Ok([dx, dy, -dy, dx, x, y])
    }

    /// A placement or a `CARTESIAN_TRANSFORMATION_OPERATOR_2D`, with the
    /// operator's own scale.
    pub(super) fn transformation(&self, id: u64) -> Found<(Matrix, f64)> {
        let instance = self.get(id)?;
        if instance.has("AXIS2_PLACEMENT_2D") {
            return Ok((self.placement(id)?, 1.0));
        }
        if instance.has("CARTESIAN_TRANSFORMATION_OPERATOR_2D_NON_UNIFORM")
            || instance.has("CARTESIAN_TRANSFORMATION_OPERATOR_3D")
        {
            return Err(Issue::Unsupported(instance.type_name()));
        }
        let params: &[Param] =
            if let Some(record) = instance.record("CARTESIAN_TRANSFORMATION_OPERATOR") {
                &record.params
            } else if let Some(record) = instance
                .simple()
                .filter(|record| record.name == "CARTESIAN_TRANSFORMATION_OPERATOR_2D")
            {
                // name(s) and description come first; the last four are
                // axis1, axis2, local_origin and scale.
                record
                    .params
                    .get(record.params.len().saturating_sub(4)..)
                    .unwrap_or(&[])
            } else {
                return Err(Issue::Unsupported(instance.type_name()));
            };
        if params.len() != 4 {
            return Err(Issue::Unresolved(format!("attributes of #{id}")));
        }
        let axis1 = match params[0].reference() {
            Some(direction) => self.direction(direction)?,
            None => (1.0, 0.0),
        };
        let mut axis2 = (-axis1.1, axis1.0);
        if let Some(direction) = params[1].reference() {
            let given = self.direction(direction)?;
            if given.0 * axis2.0 + given.1 * axis2.1 < 0.0 {
                axis2 = (-axis2.0, -axis2.1);
            }
        }
        let origin = self.point(
            params[2]
                .reference()
                .ok_or_else(|| Issue::Unresolved(format!("local origin of #{id}")))?,
        )?;
        let scale = match &params[3] {
            Param::Unset => 1.0,
            other => other
                .number()
                .ok_or_else(|| Issue::Unresolved(format!("scale of #{id}")))?,
        };
        if !(scale.is_finite() && scale > 0.0) {
            return Err(Issue::Unresolved(format!("scale {scale} of #{id}")));
        }
        Ok((
            [
                scale * axis1.0,
                scale * axis1.1,
                scale * axis2.0,
                scale * axis2.1,
                origin.0,
                origin.1,
            ],
            scale,
        ))
    }

    /// A subfigure's target is not a generic transformation operator.
    /// SYMBOL_TARGET requires two positive ratios (ISO 10303-46). Only the
    /// uniform case preserves circles; reflections may come from a parent.
    pub(super) fn symbol_target(&self, id: u64) -> Found<(Matrix, f64)> {
        let instance = self.get(id)?;
        let record = instance
            .simple()
            .filter(|r| r.name == "SYMBOL_TARGET")
            .ok_or_else(|| {
                Issue::Unsupported(format!("subfigure target {}", instance.type_name()))
            })?;
        let [_, Param::Ref(axis), x, y] = record.params.as_slice() else {
            return Err(Issue::Unresolved(format!(
                "attributes of SYMBOL_TARGET #{id}"
            )));
        };
        let (Some(x), Some(y)) = (x.number(), y.number()) else {
            return Err(Issue::Unresolved(format!("scale of SYMBOL_TARGET #{id}")));
        };
        if !x.is_finite() || x <= 0.0 || x != y {
            return Err(Issue::Unsupported(
                "non-positive or non-uniform SYMBOL_TARGET".into(),
            ));
        }
        Ok((g::compose(self.placement(*axis)?, g::scale(x)), x))
    }

    pub(super) fn colour(&self, param: Option<&Param>, notes: &mut Vec<String>) -> String {
        let Some(id) = param.and_then(Param::reference) else {
            return "#000000".into();
        };
        let Ok(instance) = self.get(id) else {
            push_unique(notes, format!("colour #{id} is not defined; drawn black"));
            return "#000000".into();
        };
        if let Some(record) = instance.simple() {
            match record.name.as_str() {
                "COLOUR_RGB" => {
                    let channel = |index: usize| {
                        record
                            .params
                            .get(index)
                            .and_then(Param::number)
                            .map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
                    };
                    if let (Some(r), Some(g), Some(b)) = (channel(1), channel(2), channel(3)) {
                        return format!("#{r:02X}{g:02X}{b:02X}");
                    }
                }
                "DRAUGHTING_PRE_DEFINED_COLOUR" | "PRE_DEFINED_COLOUR" => {
                    let name = string_param(record.params.first()).to_ascii_lowercase();
                    let hex = match name.as_str() {
                        "black" => Some("#000000"),
                        "red" => Some("#FF0000"),
                        "green" => Some("#00FF00"),
                        "blue" => Some("#0000FF"),
                        "yellow" => Some("#FFFF00"),
                        "magenta" => Some("#FF00FF"),
                        "cyan" => Some("#00FFFF"),
                        "white" => {
                            push_unique(
                                notes,
                                "pre-defined colour 'white' is drawn black on the white sheet"
                                    .into(),
                            );
                            Some("#000000")
                        }
                        _ => None,
                    };
                    if let Some(hex) = hex {
                        return hex.into();
                    }
                    push_unique(
                        notes,
                        format!("pre-defined colour {name:?} is not known; drawn black"),
                    );
                    return "#000000".into();
                }
                _ => {}
            }
        }
        push_unique(
            notes,
            format!("colour {} is not read; drawn black", instance.type_name()),
        );
        "#000000".into()
    }
}

/// Dash pattern in paper millimetres for an SXF pre-defined line type name
/// that AP202 does not name itself: long dash 6, dash 3, dot 0.5, gap 1.
pub(super) fn sxf_line_type(name: &str) -> Option<Vec<f64>> {
    const LONG: [f64; 2] = [6.0, 1.0];
    const DASH: [f64; 2] = [3.0, 1.0];
    const DOT: [f64; 2] = [0.5, 1.0];
    let parts: &[[f64; 2]] = match name {
        "dashed spaced" => &[[3.0, 3.0]],
        "long dashed dotted" => &[LONG, DOT],
        "long dashed double-dotted" => &[LONG, DOT, DOT],
        "long dashed triplicate-dotted" => &[LONG, DOT, DOT, DOT],
        "dashed dotted" => &[DASH, DOT],
        "double-dashed dotted" => &[DASH, DASH, DOT],
        "dashed double-dotted" => &[DASH, DOT, DOT],
        "double-dashed double-dotted" => &[DASH, DASH, DOT, DOT],
        "dashed triplicate-dotted" => &[DASH, DOT, DOT, DOT],
        "double-dashed triplicate-dotted" => &[DASH, DASH, DOT, DOT, DOT],
        _ => return None,
    };
    Some(parts.iter().flatten().copied().collect())
}

pub(super) fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

pub(super) fn build_index(ex: &Exchange, notes: &mut Vec<String>) -> Index {
    let mut index = Index {
        sizes: HashMap::new(),
        layer_of: HashMap::new(),
        layers: Vec::new(),
        invisible: HashSet::new(),
        usage: HashMap::new(),
        styled: Vec::new(),
        ownership: dimensions::ownership(ex),
        sxf_dimension_factors: dimensions::sxf_dimension_factors(ex),
    };
    let mut invisible_lists = Vec::new();
    for &id in &ex.order {
        let instance = &ex.instances[&id];
        if instance.has("STYLED_ITEM")
            || instance
                .simple()
                .is_some_and(|record| STYLED_ITEMS.contains(&record.name.as_str()))
        {
            index.styled.push(id);
        }
        let Some(record) = instance.simple() else {
            continue;
        };
        match record.name.as_str() {
            "PRESENTATION_SIZE" => {
                if let (Some(unit), Some(size)) = (
                    record.params.first().and_then(Param::reference),
                    record.params.get(1).and_then(Param::reference),
                ) {
                    index.sizes.insert(unit, size);
                }
            }
            "PRESENTATION_LAYER_ASSIGNMENT" => {
                let decoded = record
                    .params
                    .first()
                    .and_then(Param::string)
                    .map(strings::decode)
                    .unwrap_or_default();
                for warning in decoded.warnings {
                    push_unique(notes, format!("layer #{id}: {warning}"));
                }
                let layer = index.layers.len();
                index.layers.push(Layer {
                    id,
                    name: decoded.text,
                    visible: true,
                });
                for item in ref_list(record.params.get(2)) {
                    index.layer_of.entry(item).or_insert(layer);
                }
            }
            "INVISIBILITY" => invisible_lists.push(ref_list(record.params.first())),
            "DRAWING_SHEET_REVISION_USAGE" => {
                if let Some(area) = record.params.first().and_then(Param::reference) {
                    let number = record
                        .params
                        .get(2)
                        .and_then(Param::string)
                        .map(|bytes| strings::decode(bytes).text);
                    let revision = record.params.get(1).and_then(Param::reference);
                    index.usage.insert(area, (number, revision));
                }
            }
            "CONTEXT_DEPENDENT_INVISIBILITY" => push_unique(
                notes,
                format!("CONTEXT_DEPENDENT_INVISIBILITY #{id} is not applied; its items are drawn"),
            ),
            _ => {}
        }
    }
    for list in invisible_lists {
        for item in list {
            if let Some(layer) = index.layers.iter_mut().find(|layer| layer.id == item) {
                layer.visible = false;
            } else {
                index.invisible.insert(item);
            }
        }
    }
    index
}
