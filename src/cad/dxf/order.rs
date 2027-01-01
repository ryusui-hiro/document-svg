//! The order in which items are drawn.
//!
//! AutoCAD draws entity by entity. Here what lies on one layer stands in
//! one group, which keeps the layers of the drawing apart. Where a filled
//! area or a picture hides something of another layer, that order shows, and
//! a layer gets a second group to keep it.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::collect::Item;
use super::geometry::BBox;

/// Areas smaller than this in both directions, in points, hide nothing that
/// matters: arrowheads and dots.
const SMALLEST_AREA: f64 = 8.0;
/// How many pairs of an area and an item are compared.
const MAX_COMPARISONS: usize = 100_000_000;
/// Groups of all layers together.
const MAX_GROUPS: usize = 2_000;

/// The items of one group, by index, in the order they are drawn in.
pub(super) struct LayerGroup {
    pub layer: Rc<str>,
    pub items: Vec<usize>,
}

fn overlap(a: &BBox, b: &BBox) -> bool {
    a.min_x < b.max_x && b.min_x < a.max_x && a.min_y < b.max_y && b.min_y < a.max_y
}

/// `scale` is the length of a drawing unit in points.
pub(super) fn groups(items: &[Item], scale: f64) -> Vec<LayerGroup> {
    let boxes: Vec<BBox> = items.iter().map(Item::bounds).collect();
    let hides = |index: usize| {
        let size = &boxes[index];
        items[index].is_area() && size.width().max(size.height()) * scale >= SMALLEST_AREA
    };
    let areas: Vec<usize> = (0..items.len()).filter(|index| hides(*index)).collect();
    if areas.len().saturating_mul(items.len()) > MAX_COMPARISONS {
        return whole_layers(items);
    }
    let mut groups: Vec<LayerGroup> = Vec::new();
    let mut of_layer: HashMap<Rc<str>, Vec<usize>> = HashMap::new();
    let mut group_of = vec![0_usize; items.len()];
    let mut areas_before = 0;
    for (index, item) in items.iter().enumerate() {
        let is_area = areas.get(areas_before) == Some(&index);
        // The earliest group this item may stand in: not below one that
        // holds something it covers or is covered by.
        let mut earliest = 0;
        let mut compare = |other: usize| {
            if group_of[other] >= earliest
                && items[other].color != item.color
                && overlap(&boxes[other], &boxes[index])
            {
                earliest = group_of[other];
            }
        };
        if is_area {
            (0..index).for_each(&mut compare);
            areas_before += 1;
        } else {
            areas[..areas_before].iter().copied().for_each(&mut compare);
        }
        let own = of_layer.entry(item.layer.clone()).or_default();
        let place = own.partition_point(|group| *group < earliest);
        let group = match own.get(place) {
            Some(group) => *group,
            None if groups.len() >= MAX_GROUPS => return whole_layers(items),
            None => {
                groups.push(LayerGroup {
                    layer: item.layer.clone(),
                    items: Vec::new(),
                });
                own.push(groups.len() - 1);
                groups.len() - 1
            }
        };
        groups[group].items.push(index);
        group_of[index] = group;
    }
    groups
}

/// One group for each layer. A layer takes the place of its middle entity,
/// or of its middle filled area, since what an area covers shows most.
fn whole_layers(items: &[Item]) -> Vec<LayerGroup> {
    let mut layers: BTreeMap<Rc<str>, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        let (all, areas) = layers.entry(item.layer.clone()).or_default();
        all.push(index);
        if item.is_area() {
            areas.push(index);
        }
    }
    let mut groups: Vec<(usize, LayerGroup)> = layers
        .into_iter()
        .map(|(layer, (items, areas))| {
            let places = if areas.is_empty() { &items } else { &areas };
            (places[places.len() / 2], LayerGroup { layer, items })
        })
        .collect();
    groups.sort_by_key(|(place, _)| *place);
    groups.into_iter().map(|(_, group)| group).collect()
}
