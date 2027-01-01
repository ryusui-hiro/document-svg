//! The OBJECTS section: what the file says of its entities beside the
//! entities themselves. Picture files, clipped block references, the order
//! entities are drawn in, and the settings of frames.

use std::collections::{BTreeMap, HashMap};

use super::entities::{first, flag, points, text_of};
use super::reader::DxfPair;
use super::types::{BlockClip, DxfDocument, Entity, PictureFile};

/// Handles are hexadecimal numbers.
pub(super) fn handle_number(handle: &str) -> Option<u64> {
    u64::from_str_radix(handle.trim(), 16).ok()
}

/// Which entity each record of a space or block became: the handle of the
/// record and the index of its first entity.
#[derive(Default)]
pub(super) struct Records(Vec<(u64, usize)>);

impl Records {
    pub(super) fn push(&mut self, record: &[DxfPair], index: usize) {
        let handle = record
            .iter()
            .find(|pair| pair.code == 5)
            .and_then(|pair| handle_number(&pair.value));
        self.0.push((handle.unwrap_or(0), index));
    }

    /// Puts the entities in the order they are drawn in. An entity without
    /// a key of its own is drawn as its handle counts.
    fn sort(&self, entities: &mut Vec<Entity>, keys: &HashMap<u64, u64>) {
        if self.0.iter().any(|(handle, _)| *handle == 0) {
            return;
        }
        let ends = self
            .0
            .iter()
            .skip(1)
            .map(|(_, start)| *start)
            .chain([entities.len()]);
        let mut runs: Vec<(u64, Vec<Entity>)> = Vec::with_capacity(self.0.len());
        let mut rest = std::mem::take(entities).into_iter();
        for ((handle, start), end) in self.0.iter().zip(ends) {
            let key = keys.get(handle).unwrap_or(handle);
            runs.push((
                *key,
                rest.by_ref().take(end.saturating_sub(*start)).collect(),
            ));
        }
        runs.sort_by_key(|(key, _)| *key);
        entities.extend(runs.into_iter().flat_map(|(_, run)| run));
        entities.extend(rest);
    }
}

/// The order of the entities of one block.
struct DrawOrder {
    block: String,
    keys: HashMap<u64, u64>,
}

#[derive(Default)]
pub(super) struct Objects {
    /// The entries, by handle, of the dictionaries that lead to a clip.
    dictionaries: BTreeMap<String, String>,
    filters: HashMap<String, BlockClip>,
    orders: Vec<DrawOrder>,
}

impl Objects {
    pub(super) fn wants(kind: &str) -> bool {
        matches!(
            kind,
            "IMAGEDEF"
                | "DICTIONARY"
                | "SPATIAL_FILTER"
                | "SORTENTSTABLE"
                | "RASTERVARIABLES"
                | "WIPEOUTVARIABLES"
        )
    }

    pub(super) fn read(&mut self, kind: &str, record: &[DxfPair], document: &mut DxfDocument) {
        let handle = text_of(record, 5).unwrap_or_default().trim().to_owned();
        match kind {
            "IMAGEDEF" => {
                let path = text_of(record, 1).unwrap_or_default().trim().to_owned();
                document
                    .pictures
                    .insert(handle, PictureFile { path, href: None });
            }
            "DICTIONARY" => {
                let entry = record
                    .iter()
                    .position(|pair| {
                        pair.code == 3 && matches!(pair.value.trim(), "ACAD_FILTER" | "SPATIAL")
                    })
                    .and_then(|at| record.get(at + 1));
                if let Some(entry) = entry {
                    self.dictionaries
                        .insert(handle, entry.value.trim().to_owned());
                }
            }
            "SPATIAL_FILTER" => {
                if let Some(clip) = read_clip(record) {
                    self.filters.insert(handle, clip);
                }
            }
            "SORTENTSTABLE" => self.read_order(record),
            "RASTERVARIABLES" => document.image_frames = flag(record, 70) == 1,
            "WIPEOUTVARIABLES" => document.wipeout_frames = flag(record, 70) == 1,
            _ => {}
        }
    }

    fn read_order(&mut self, record: &[DxfPair]) {
        let own = record
            .iter()
            .position(|pair| pair.code == 100)
            .map_or(record, |at| &record[at..]);
        let Some(block) = text_of(own, 330) else {
            return;
        };
        let mut keys = HashMap::new();
        let mut entity = None;
        for pair in own {
            match pair.code {
                331 => entity = handle_number(&pair.value),
                5 => {
                    if let Some((entity, key)) = entity.take().zip(handle_number(&pair.value)) {
                        keys.insert(entity, key);
                    }
                }
                _ => {}
            }
        }
        if !keys.is_empty() {
            self.orders.push(DrawOrder {
                block: block.trim().to_owned(),
                keys,
            });
        }
    }

    /// Joins up what refers to each other.
    pub(super) fn finish(
        self,
        document: &mut DxfDocument,
        paper: &mut Vec<Entity>,
        block_handles: &HashMap<String, String>,
        records: &HashMap<String, Records>,
    ) {
        for (handle, entry) in &self.dictionaries {
            let clip = self
                .dictionaries
                .get(entry)
                .and_then(|filter| self.filters.get(filter));
            if let Some(clip) = clip {
                document.block_clips.insert(handle.clone(), clip.clone());
            }
        }
        for order in &self.orders {
            let Some(name) = block_handles.get(&order.block) else {
                continue;
            };
            let Some(records) = records.get(&name.to_ascii_uppercase()) else {
                continue;
            };
            let entities = if name.eq_ignore_ascii_case(MODEL_SPACE) {
                &mut document.entities
            } else if name.eq_ignore_ascii_case(PAPER_SPACE) {
                &mut *paper
            } else if let Some(block) = document.blocks.get_mut(name) {
                &mut block.entities
            } else {
                continue;
            };
            records.sort(entities, &order.keys);
        }
    }
}

pub(super) const MODEL_SPACE: &str = "*MODEL_SPACE";
/// The sheet that was open when the file was saved.
pub(super) const PAPER_SPACE: &str = "*PAPER_SPACE";

/// The outline of a clipped block reference, in the units of the block.
fn read_clip(record: &[DxfPair]) -> Option<BlockClip> {
    if flag(record, 71) == 0 {
        // Switched off.
        return None;
    }
    let own = record
        .iter()
        .position(|pair| pair.code == 100 && pair.value.trim() == "AcDbSpatialFilter")
        .map_or(record, |at| &record[at..]);
    let mut corners = points(own, 10);
    if let [a, b] = corners[..] {
        corners = vec![a, (b.0, a.1), b, (a.0, b.1)];
    }
    if corners.len() < 3 {
        return None;
    }
    let is_mirrored = first(own, 230).is_some_and(|z| z < 0.0);
    let mut numbers = own
        .iter()
        .filter(|pair| pair.code == 40)
        .map(|pair| pair.value.trim().parse::<f64>().unwrap_or(0.0));
    if flag(own, 72) == 1 {
        // The distance of the front clipping plane.
        numbers.next();
    }
    let rows: Vec<f64> = numbers.take(12).collect();
    let [a, b, _, x, c, d, _, y, ..] = rows[..] else {
        return None;
    };
    let outline = corners
        .into_iter()
        .map(|(px, py)| {
            let px = if is_mirrored { -px } else { px };
            (a * px + b * py + x, c * px + d * py + y)
        })
        .collect();
    Some(BlockClip { outline })
}
