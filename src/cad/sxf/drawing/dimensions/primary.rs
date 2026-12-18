//! SXF 3.1 STEP/AP202 subset §§3-2-23, 25, 26. A primary relationship
//! points FROM the graphical dimension TO its structured value (wr1–4).
//! Never use identical text or a common occurrence as evidence by itself.

use super::super::{IDENTITY, STYLED_ITEMS, Units};
use super::{
    CALLOUTS, Exchange, HashMap, Instance, Member, Param, Walk, annotated_curve, styled_parts,
};

/// The graphical dimensions AP202 lets a `dimension_callout_relationship`
/// relate to a structured value, limited to the five SXF dimension
/// features (linear, arc length, angle, radius, diameter). Ordinate and
/// leader-directed dimensions are not SXF features and stay unpaired.
const PAIRED_DIMENSIONS: &[&str] = &[
    "LINEAR_DIMENSION",
    "ANGULAR_DIMENSION",
    "RADIUS_DIMENSION",
    "DIAMETER_DIMENSION",
    "CURVE_DIMENSION",
];
/// Radius and diameter dimensions have a dimension line and arrows only.
const WITHOUT_PROJECTIONS: &[&str] = &["RADIUS_DIMENSION", "DIAMETER_DIMENSION"];

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Pair {
    pub relationship: u64,
    pub dimension: u64,
    pub structured: u64,
}

/// Both endpoints must be unique, including against duplicate, secondary,
/// reversed and malformed links. None means linked, but not safely pairable.
pub(super) fn index(ex: &Exchange) -> HashMap<u64, Option<Pair>> {
    let mut links = HashMap::new();
    for &relationship in &ex.order {
        let instance = &ex.instances[&relationship];
        let Some(record) = instance.record("DIMENSION_CALLOUT_RELATIONSHIP") else {
            continue;
        };
        let pair = match record.params.as_slice() {
            [
                Param::Str(name),
                Param::Str(_),
                Param::Ref(a),
                Param::Ref(b),
            ] if !instance.complex && name == b"primary" && a != b => Some(Pair {
                relationship,
                dimension: *a,
                structured: *b,
            }),
            _ => None,
        };
        for id in record.params.iter().filter_map(Param::reference) {
            links
                .entry(id)
                .and_modify(|link| *link = None)
                .or_insert(pair);
        }
    }
    links
}

/// Require one external-mapping callout record and no competing subtype.
fn contents<'a>(item: &'a Instance, expected: &[&str]) -> Option<&'a [Param]> {
    let kinds = item
        .records
        .iter()
        .map(|record| record.name.as_str())
        .filter(|name| CALLOUTS.contains(name) || *name == "LEADER_DIRECTED_DIMENSION");
    if !item.complex
        || kinds.clone().count() != expected.len()
        || !expected
            .iter()
            .all(|name| kinds.clone().any(|kind| kind == *name))
    {
        return None;
    }
    let [Param::List(contents)] = item.record("DRAUGHTING_CALLOUT")?.params.as_slice() else {
        return None;
    };
    Some(contents)
}

impl Walk<'_> {
    /// Do not promote a pair if it would leave a free label with no
    /// dimension line. Reuse the read-only trim resolver, including units
    /// for arcs. Two-point polylines are the existing simple fallback.
    fn placed_curve(&self, id: u64, units: &Units) -> Option<()> {
        let curve = self.r.get(id).ok()?.simple()?;
        match curve.name.as_str() {
            "TRIMMED_CURVE" => {
                self.trimmed(
                    id,
                    &curve.params,
                    IDENTITY,
                    units,
                    &mut String::new(),
                    &mut 0,
                )
                .ok()?;
            }
            "POLYLINE" => {
                let [Param::Ref(a), Param::Ref(b)] = curve.params.get(1)?.list()? else {
                    return None;
                };
                self.r.point(*a).ok()?;
                self.r.point(*b).ok()?;
            }
            _ => return None,
        }
        Some(())
    }

    /// Restrict the exception to one dimension value, one dimension curve
    /// and the projection lines and terminators belonging to that curve.
    fn primary_members(&self, pair: Pair, units: &Units, layer: Option<usize>) -> Option<()> {
        let structured = self.r.get(pair.structured).ok()?;
        let [Param::Ref(value)] = contents(
            structured,
            &["DRAUGHTING_CALLOUT", "STRUCTURED_DIMENSION_CALLOUT"],
        )?
        else {
            return None;
        };
        let actual = self.r.get(pair.dimension).ok()?;
        let kind = super::name_in(actual, PAIRED_DIMENSIONS)?;
        let members = contents(
            actual,
            &[
                "DRAUGHTING_CALLOUT",
                "DIMENSION_CURVE_DIRECTED_CALLOUT",
                kind,
            ],
        )?;
        if !(2..=6).contains(&members.len()) {
            return None;
        }
        let ownership = &self.index.ownership;
        let mut text = false;
        let mut curve = None;
        let mut projections = 0;
        let mut targets = Vec::new();
        for (i, member) in members.iter().enumerate() {
            let id = member.reference()?;
            let item = self.r.get(id).ok()?;
            let (_, Some(source)) = styled_parts(item)? else {
                return None;
            };
            let geometry = self.r.get(source).ok()?;
            let ids = [id, source];
            let owners = if id == *value { 2 } else { 1 };
            if members[..i].contains(member)
                || ownership.owners.get(&id) != Some(&owners)
                || ids.iter().any(|id| ownership.listed.contains(id))
                || self.hidden_by(&ids, self.layer_for(&ids, layer))
            {
                return None;
            }
            match self.classify(id) {
                Member::Text(_, literal) if id == *value => {
                    // A valid relationship alone cannot place a free-floating
                    // label. Require an actual literal and resolvable frame.
                    let offset = usize::from(!geometry.complex);
                    let record = geometry
                        .record("TEXT_LITERAL")
                        .or_else(|| geometry.record("TEXT_LITERAL_WITH_EXTENT"))?;
                    if record.params.get(offset)?.string()?.is_empty() {
                        return None;
                    }
                    self.r
                        .placement(record.params.get(offset + 1)?.reference()?)
                        .ok()?;
                    let name = if item.complex {
                        item.record("REPRESENTATION_ITEM")?
                    } else {
                        item.simple()?
                    };
                    if name.params.first()?.string()? != b"dimension value"
                        || ownership.users.get(&literal) != Some(&1)
                    {
                        return None;
                    }
                    text = true;
                }
                Member::Curve(_, "DIMENSION_CURVE") if curve.is_none() => {
                    self.placed_curve(source, units)?;
                    curve = Some(id);
                }
                Member::Curve(_, "PROJECTION_CURVE") if !WITHOUT_PROJECTIONS.contains(&kind) => {
                    self.placed_curve(source, units)?;
                    projections += 1
                }
                Member::Terminator(_) if item.has("DIMENSION_CURVE_TERMINATOR") => {
                    targets.push(annotated_curve(item)?)
                }
                _ => return None,
            }
        }
        let curve = curve?;
        (text && projections <= 2 && targets.len() <= 2 && targets.iter().all(|id| *id == curve))
            .then_some(())
    }

    /// Local to this walk, including a reused definition. Count wrappers as
    /// placements of their child, not as extra transform levels. Never pair
    /// across views, duplicate listings or different effective layers.
    pub(super) fn primary_pairs(
        &self,
        items: &[u64],
        units: &Units,
        inherited: Option<usize>,
    ) -> HashMap<u64, Pair> {
        let links = &self.index.ownership.links;
        let mut pairs = HashMap::new();
        if links.is_empty() {
            return pairs;
        }
        let mut placements = HashMap::new();
        for &outer in items {
            let Ok(item) = self.r.get(outer) else {
                continue;
            };
            let id = if links.contains_key(&outer) {
                outer
            } else if (item.has("STYLED_ITEM")
                || item
                    .simple()
                    .is_some_and(|r| STYLED_ITEMS.contains(&r.name.as_str())))
                && let Some((_, Some(child))) = styled_parts(item)
                && links.contains_key(&child)
            {
                child
            } else {
                continue;
            };
            let layer = self.layer_for(&[outer, id], inherited);
            let visible = (outer == id || item.simple().is_some_and(|r| r.name == "STYLED_ITEM"))
                && !self.stack.contains(&outer)
                && !self.hidden_by(&[outer, id], layer)
                && self.layer_for(&[id], layer) == layer;
            placements
                .entry(id)
                .and_modify(|p| *p = None)
                .or_insert(visible.then_some(layer));
        }
        for (&id, &placement) in &placements {
            let Some(&Some(pair)) = links.get(&id) else {
                continue;
            };
            if id == pair.dimension
                && let Some(layer) = placement
                && placements.get(&pair.structured) == Some(&placement)
                && links.get(&pair.structured) == Some(&Some(pair))
                && self.primary_members(pair, units, layer).is_some()
            {
                pairs.insert(id, pair);
                pairs.insert(pair.structured, pair);
            }
        }
        pairs
    }
}
