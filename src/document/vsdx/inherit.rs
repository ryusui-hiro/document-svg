//! Inheritance between Visio shapes: masters that page shapes instance, the
//! line, fill and text styles they name, and how a shape's own cells and
//! geometry rows override what it inherits, within a bounded budget.

use std::collections::{BTreeSet, HashMap};

use super::geometry::GeometrySection;
use super::{GRADIENT_PREFIX, MasterLibrary, VisioShape};

/// Lists the master IDs that shapes refer to, nested shapes included.
pub(super) fn referenced_masters(shapes: &[VisioShape], found: &mut BTreeSet<String>) {
    for shape in shapes {
        if let Some(master) = &shape.master {
            found.insert(master.clone());
        }
        referenced_masters(&shape.children, found);
    }
}

fn find_shape<'a>(shapes: &'a [VisioShape], id: &str) -> Option<&'a VisioShape> {
    shapes.iter().find_map(|shape| {
        if shape.id == id {
            Some(shape)
        } else {
            find_shape(&shape.children, id)
        }
    })
}

/// Applies a shape's master: cells, geometry rows and text the instance does
/// not set itself come from the master shape. Returns `true` as the second
/// value when the shape names a master the file does not provide.
/// Largest number of cells, geometry rows and shapes one page may copy from
/// its masters. A small master placed a hundred thousand times stays well
/// inside it; a huge master placed as often does not.
pub(super) const MAX_VSDX_INHERITED_ITEMS: usize = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Resolution {
    /// The shape has no master, or its master was applied.
    Applied,
    /// The shape names a master or master shape the file does not include.
    Missing,
    /// Applying the master would pass the page's inheritance budget.
    OverBudget,
}

pub(super) fn shape_weight(shape: &VisioShape) -> usize {
    1 + shape.cells.len()
        + shape.character_cells.len()
        + shape.text.len() / 64
        + shape.text_marks.len()
        + shape
            .geometry
            .iter()
            .map(|section| 1 + section.cells.len() + section.rows.len())
            .sum::<usize>()
        + shape.children.iter().map(shape_weight).sum::<usize>()
}

fn take_budget(budget: &mut usize, weight: usize) -> bool {
    match budget.checked_sub(weight) {
        Some(rest) => {
            *budget = rest;
            true
        }
        None => false,
    }
}

pub(super) fn resolve_master(
    mut shape: VisioShape,
    library: &MasterLibrary,
    inherited: Option<&str>,
    budget: &mut usize,
) -> (VisioShape, Resolution) {
    let Some(master_id) = shape
        .master
        .clone()
        .or_else(|| inherited.map(str::to_owned))
    else {
        return (shape, Resolution::Applied);
    };
    let Some(master_shapes) = library.masters.get(&master_id) else {
        let refers = shape.master.is_some() || shape.master_shape.is_some();
        let resolution = if refers {
            Resolution::Missing
        } else {
            Resolution::Applied
        };
        return (shape, resolution);
    };
    let base = match shape.master_shape.as_deref() {
        Some(id) => find_shape(master_shapes, id),
        None if shape.master.is_some() => match master_shapes.as_slice() {
            [single] => Some(single),
            many => {
                // A master made of several shapes is placed as a group.
                if shape.children.is_empty() {
                    if !take_budget(budget, many.iter().map(shape_weight).sum()) {
                        return (shape, Resolution::OverBudget);
                    }
                    shape.children = many.to_vec();
                }
                return (shape, Resolution::Applied);
            }
        },
        None => return (shape, Resolution::Applied),
    };
    match base {
        Some(base) if take_budget(budget, shape_weight(base)) => {
            (inherit(shape, base), Resolution::Applied)
        }
        Some(_) => (shape, Resolution::OverBudget),
        None => (shape, Resolution::Missing),
    }
}

const LINE_STYLE_CELLS: &[&str] = &[
    "LineWeight",
    "LineColor",
    "LinePattern",
    "LineCap",
    "Rounding",
    "BeginArrow",
    "EndArrow",
    "BeginArrowSize",
    "EndArrowSize",
];
const FILL_STYLE_CELLS: &[&str] = &[
    "FillForegnd",
    "FillForegndTrans",
    "FillBkgnd",
    "FillBkgndTrans",
    "FillPattern",
    "FillGradientEnabled",
    "FillGradientDir",
    "FillGradientAngle",
    "RotateGradientWithShape",
    "ShdwForegnd",
    "ShdwForegndTrans",
    "ShdwBkgnd",
    "ShdwPattern",
    "ShapeShdwType",
    "ShapeShdwOffsetX",
    "ShapeShdwOffsetY",
    "ShapeShdwBlur",
    "GlowColor",
    "GlowColorTrans",
    "GlowSize",
];
const TEXT_STYLE_CELLS: &[&str] = &[
    "LeftMargin",
    "RightMargin",
    "TopMargin",
    "BottomMargin",
    "VerticalAlign",
    "TextDirection",
    "HorzAlign",
    "IndFirst",
    "IndLeft",
    "IndRight",
    "SpLine",
    "SpBefore",
    "SpAfter",
    "Bullet",
    "BulletStr",
    "TextBkgnd",
    "TextBkgndTrans",
];
const MAX_STYLE_DEPTH: usize = 32;

/// Fills the line, fill and text cells a shape and its master leave unset
/// from the shape's style sheets, following each style's own base style.
pub(super) fn apply_styles(shape: &mut VisioShape, styles: &HashMap<String, VisioShape>) {
    if styles.is_empty() {
        return;
    }
    let chain = |start: &Option<String>, next: fn(&VisioShape) -> &Option<String>| {
        let mut found = Vec::new();
        let mut current = start.clone();
        while let Some(id) = current {
            if found.len() >= MAX_STYLE_DEPTH {
                break;
            }
            let Some(style) = styles.get(&id) else {
                break;
            };
            if found.iter().any(|seen: &&VisioShape| seen.id == style.id) {
                break;
            }
            found.push(style);
            current = next(style).clone();
        }
        found
    };
    for style in chain(&shape.line_style, |style| &style.line_style) {
        copy_cells(&mut shape.cells, &style.cells, LINE_STYLE_CELLS);
    }
    for style in chain(&shape.fill_style, |style| &style.fill_style) {
        copy_cells(&mut shape.cells, &style.cells, FILL_STYLE_CELLS);
        for (name, value) in &style.cells {
            if name.starts_with(GRADIENT_PREFIX) {
                shape
                    .cells
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    for style in chain(&shape.text_style, |style| &style.text_style) {
        copy_cells(&mut shape.cells, &style.cells, TEXT_STYLE_CELLS);
        for (name, value) in &style.character_cells {
            shape
                .character_cells
                .entry(name.clone())
                .or_insert_with(|| value.clone());
        }
    }
}

fn copy_cells(cells: &mut HashMap<String, String>, from: &HashMap<String, String>, names: &[&str]) {
    for name in names {
        if let Some(value) = from.get(*name) {
            cells
                .entry((*name).to_owned())
                .or_insert_with(|| value.clone());
        }
    }
}

fn inherit(mut shape: VisioShape, base: &VisioShape) -> VisioShape {
    for (name, value) in &base.cells {
        shape
            .cells
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    for (name, value) in &base.character_cells {
        shape
            .character_cells
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    shape.geometry = merge_geometry(&base.geometry, std::mem::take(&mut shape.geometry));
    if !shape.has_text {
        shape.text = base.text.clone();
        shape.text_marks.clone_from(&base.text_marks);
        shape.has_text = base.has_text;
    }
    if shape.children.is_empty() {
        shape.children = base.children.clone();
    }
    if shape.foreign.is_none() {
        shape.foreign.clone_from(&base.foreign);
    }
    if shape.name.is_empty() {
        shape.name = base.name.clone();
    }
    if shape.shape_type.is_empty() {
        shape.shape_type = base.shape_type.clone();
    }
    for (own, inherited) in [
        (&mut shape.line_style, &base.line_style),
        (&mut shape.fill_style, &base.fill_style),
        (&mut shape.text_style, &base.text_style),
    ] {
        if own.is_none() {
            own.clone_from(inherited);
        }
    }
    shape
}

/// Overlays an instance's Geometry sections on its master's, section by
/// section and row by row (matched by IX), honouring deleted rows and sections.
pub(super) fn merge_geometry(
    base: &[GeometrySection],
    own: Vec<GeometrySection>,
) -> Vec<GeometrySection> {
    let mut merged = base.to_vec();
    for section in own {
        let position = section.ix.as_ref().and_then(|ix| {
            merged
                .iter()
                .position(|candidate| candidate.ix.as_ref() == Some(ix))
        });
        let Some(position) = position else {
            merged.push(section);
            continue;
        };
        let target = &mut merged[position];
        if section.deleted {
            target.deleted = true;
            continue;
        }
        target.cells.extend(section.cells);
        for row in section.rows {
            let row_position = row.ix.as_ref().and_then(|ix| {
                target
                    .rows
                    .iter()
                    .position(|candidate| candidate.ix.as_ref() == Some(ix))
            });
            match row_position {
                Some(index) => {
                    let existing = &mut target.rows[index];
                    if row.deleted {
                        existing.deleted = true;
                        continue;
                    }
                    if !row.kind.is_empty() {
                        existing.kind = row.kind;
                    }
                    for name in row.values.keys() {
                        existing.formulas.remove(name);
                    }
                    existing.values.extend(row.values);
                    existing.formulas.extend(row.formulas);
                }
                None => target.rows.push(row),
            }
        }
        let indices = target
            .rows
            .iter()
            .map(|row| row.ix.as_deref().and_then(|ix| ix.parse::<u32>().ok()))
            .collect::<Option<Vec<_>>>();
        if let Some(indices) = indices {
            let mut ordered = indices
                .into_iter()
                .zip(target.rows.drain(..))
                .collect::<Vec<_>>();
            ordered.sort_by_key(|(index, _)| *index);
            target.rows = ordered.into_iter().map(|(_, row)| row).collect();
        }
    }
    merged
}
