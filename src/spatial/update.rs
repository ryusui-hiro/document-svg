//! A proposal to bring a map up to what a robot met: accepted deviations
//! become temporary keepout zones or changes to the drawing, the map is
//! built again beside the old one, and every cell that changed is listed
//! with the deviation it comes from.
//!
//! Decisions, in one place:
//!
//! - **A person decides.** Only annotations accepted or corrected in review
//!   are used, with the area as it is on the drawing after that review.
//! - **Temporary things are not drawn.** They become keepout zones of the
//!   specification with an end; permanent ones change the drawing.
//! - **Nothing else changes.** The drawing's bytes outside an edit stay as
//!   they are, every other region has to come out the same, and a changed
//!   cell no deviation explains refuses the proposal.
//! - **Nothing is sent to a robot.** The old map is not touched; the new
//!   files are a proposal in a folder of their own.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::plan::Plan;
use super::raster::{self, Grid, Shape};
use super::{
    Manifest, MapSpec, Occupancy, Outside, RegionClass, Rule, Spec, Status, TemporaryKeepout,
    build, load_manifest, nav2, region_shapes, round_point, sha256, transform_points,
};
use crate::error::{Error, Result};
use crate::fabrication::SourceFormat;
use crate::sdk::annotation::{Annotation, AnnotationSet, EvidenceRef, ReviewStatus};
use crate::sdk::geometry::{apply, invert};
use crate::sdk::selector::{Frame, Selector};
use crate::sdk::{DocumentManifest, Rect};

/// The schema name of an [`Update`].
pub const UPDATE_SCHEMA: &str = "document-svg/spatial-update";
/// The proposal's files, in its folder.
pub const UPDATE_FILE: &str = "update.json";
pub const UPDATED_SPEC: &str = "spec.json";
pub const UPDATED_MAP: &str = "map";
/// How exactly an added area has to come back from the drawing, in metres.
const PLACED_WITHIN: f64 = 1e-3;

/// How the world differs from the drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviationKind {
    /// Something stands where the drawing has free floor.
    Obstacle,
    /// An opening of the drawing is closed.
    ClosedDoor,
    /// An obstacle of the drawing is gone.
    Missing,
}

/// How long a deviation lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Persistence {
    Temporary,
    Permanent,
    Unclear,
}

/// What an annotation has to say under `deviation` in its value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deviation {
    pub kind: DeviationKind,
    pub persistence: Persistence,
    /// The drawing's region that is closed or gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
}

/// What a person adds to the accepted annotations.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateOptions {
    /// When the temporary keepouts end (RFC 3339, with an offset).
    pub expires: Option<String>,
    /// By annotation id, in place of what the annotation says.
    pub persistence: BTreeMap<String, Persistence>,
}

/// What one accepted deviation does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// A keepout zone with an end, in the specification.
    TemporaryKeepout,
    /// A new obstacle on the drawing.
    AddElement,
    /// An element taken off the drawing.
    RemoveElement,
}

/// Cells that went from one state to another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellChange {
    /// `map` or `keepout_mask`.
    pub layer: String,
    pub from: String,
    pub to: String,
    pub cells: usize,
    /// `[row, first column, last column]`, rows from the top of the new
    /// map's image.
    pub runs: Vec<[usize; 3]>,
}

/// One accepted deviation in the proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub annotation: String,
    pub kind: DeviationKind,
    pub persistence: Persistence,
    pub action: Action,
    /// The zone or element added, or the element taken off.
    pub element: String,
    /// In metres in the map frame.
    pub polygon: Vec<[f64; 2]>,
    /// False when the drawing has to be changed by hand first: the new map
    /// does not have it.
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<String>,
    pub comment: Option<String>,
    /// The recording, the frame and the laser scan it rests on.
    pub evidence: Vec<EvidenceRef>,
    /// What the annotation recorded with its place.
    pub place: Value,
    pub changed: Vec<CellChange>,
}

/// An annotation that is not in the proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotUsed {
    pub annotation: String,
    /// `not-decided`, `rejected`, `not-a-deviation`, `other-map`, `no-area`,
    /// `no-region`, `undecided-persistence`, `nothing-to-change` or
    /// `already-there`.
    pub reason: String,
    pub message: String,
}

impl NotUsed {
    /// Whether a person accepted it, so that something is still to do.
    #[must_use]
    pub fn accepted(&self) -> bool {
        !matches!(
            self.reason.as_str(),
            "not-decided" | "rejected" | "not-a-deviation" | "nothing-to-change"
        )
    }
}

/// The map a proposal starts from or leads to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MapRevision {
    pub drawing_sha256: String,
    pub spec_sha256: String,
    pub geometry_revision: String,
}

impl MapRevision {
    fn of(manifest: &Manifest) -> Self {
        Self {
            drawing_sha256: manifest.revision.source_sha256.clone(),
            spec_sha256: manifest.revision.spec_sha256.clone(),
            geometry_revision: manifest.revision.geometry_revision.clone(),
        }
    }
}

/// `update.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub schema: String,
    pub schema_version: String,
    /// `proposed`, or `nothing-to-apply`: then no map was built.
    pub status: String,
    pub base: MapRevision,
    pub proposed: Option<MapRevision>,
    /// The proposed drawing, when it differs.
    pub drawing: Option<String>,
    pub changes: Vec<Change>,
    pub not_used: Vec<NotUsed>,
    /// Cells of either file that differ from the old map.
    pub changed_cells: usize,
    /// Regions of the old map that are the same in the new one.
    pub unchanged_regions: usize,
    pub notes: Vec<String>,
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::InvalidInput(why.into()))
}

/// The accepted area of an annotation, in page points.
fn page_area(annotation: &Annotation) -> Option<Vec<[f64; 2]>> {
    let corners = |r: &Rect| {
        vec![
            [r.x, r.y],
            [r.x + r.width, r.y],
            [r.x + r.width, r.y + r.height],
            [r.x, r.y + r.height],
        ]
    };
    let ring = annotation
        .target
        .selectors
        .iter()
        .find_map(|selector| match selector {
            Selector::Polygon(polygon) if polygon.frame == Frame::page() => {
                Some(polygon.points.clone())
            }
            Selector::Quad(quad) if quad.frame == Frame::page() => Some(quad.points.to_vec()),
            Selector::Rect(rect) if rect.frame == Frame::page() => Some(corners(&Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })),
            _ => None,
        })?;
    (ring.len() >= 3
        && ring.iter().flatten().all(|v| v.is_finite())
        && raster::signed_area(&ring).abs() > 1e-9)
        .then_some(ring)
}

/// Where the elements of an SVG are in its text.
struct Svg<'a> {
    text: &'a str,
    /// Tag, id and bytes of each element with an id.
    elements: Vec<(String, String, std::ops::Range<usize>)>,
    ids: BTreeSet<String>,
    /// Where the root's end tag starts, and the prefix of its name.
    end: usize,
    prefix: String,
}

impl<'a> Svg<'a> {
    fn read(text: &'a str) -> Option<Self> {
        use quick_xml::events::{BytesStart, Event};
        let id_of = |tag: &BytesStart| -> Option<String> {
            let attribute = tag.try_get_attribute("id").ok()??;
            String::from_utf8(attribute.value.into_owned()).ok()
        };
        let mut reader = quick_xml::Reader::from_str(text);
        let mut open: Vec<(String, Option<String>, usize)> = Vec::new();
        let mut elements = Vec::new();
        let mut ids = BTreeSet::new();
        let mut root = None;
        loop {
            let start = usize::try_from(reader.buffer_position()).ok()?;
            match reader.read_event().ok()? {
                Event::Start(tag) => {
                    let name = String::from_utf8(tag.name().as_ref().to_vec()).ok()?;
                    open.push((name, id_of(&tag), start));
                }
                Event::Empty(tag) => {
                    let name = String::from_utf8(tag.name().as_ref().to_vec()).ok()?;
                    let end = usize::try_from(reader.buffer_position()).ok()?;
                    if let Some(id) = id_of(&tag) {
                        ids.insert(id.clone());
                        elements.push((name, id, start..end));
                    }
                }
                Event::End(_) => {
                    let (name, id, first) = open.pop()?;
                    let end = usize::try_from(reader.buffer_position()).ok()?;
                    if let Some(id) = id {
                        ids.insert(id.clone());
                        elements.push((name.clone(), id, first..end));
                    }
                    if open.is_empty() {
                        let prefix = name.split_once(':').map_or("", |(prefix, _)| prefix);
                        root = Some((start, prefix.to_owned()));
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        let (end, prefix) = root?;
        Some(Self {
            text,
            elements,
            ids,
            end,
            prefix,
        })
    }

    /// The bytes of the one shape with this id, when taking it out leaves
    /// nothing that refers to it.
    fn shape(&self, id: &str) -> std::result::Result<std::ops::Range<usize>, String> {
        let mut found = self.elements.iter().filter(|(_, other, _)| other == id);
        let Some((name, _, range)) = found.next() else {
            return Err("the drawing has no element with this id".into());
        };
        if found.next().is_some() {
            return Err("two elements of the drawing have this id".into());
        }
        let name = name.rsplit(':').next().unwrap_or(name);
        if !matches!(
            name,
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
        ) {
            return Err(format!("it is a <{name}>, not a single shape"));
        }
        if self.text.match_indices(&format!("#{id}")).any(|(at, hit)| {
            !self.text[at + hit.len()..]
                .starts_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        }) {
            return Err("other parts of the drawing refer to it".into());
        }
        Ok(range.clone())
    }

    /// An id the drawing and `taken` do not have.
    fn fresh_id(&self, id: &str, taken: &mut BTreeSet<String>) -> String {
        let clean: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let base = format!("as-built-{clean}");
        let mut name = base.clone();
        let mut n = 2;
        while self.ids.contains(&name) || !taken.insert(name.clone()) {
            name = format!("{base}-{n}");
            n += 1;
        }
        name
    }
}

/// Edits of the drawing's text, gathered and made at once.
#[derive(Default)]
struct Edits {
    removed: Vec<std::ops::Range<usize>>,
    added: String,
}

impl Edits {
    fn make(&mut self, svg: &Svg) -> String {
        self.removed.sort_by_key(|range| range.start);
        let mut out = String::with_capacity(svg.text.len() + self.added.len());
        let mut at = 0;
        for range in &self.removed {
            // Inside one already taken out.
            if range.start < at {
                continue;
            }
            out.push_str(&svg.text[at..range.start]);
            at = range.end;
        }
        out.push_str(&svg.text[at..svg.end]);
        out.push_str(&self.added);
        out.push_str(&svg.text[svg.end..]);
        out
    }
}

/// A specification as a person would write it: fields that are not set are
/// left out, as the schema wants, not `null`.
fn spec_file(spec: &Spec) -> Result<Vec<u8>> {
    fn unset(value: &mut Value) {
        if let Some(fields) = value.as_object_mut() {
            fields.retain(|_, field| !field.is_null());
        }
    }
    let mut value = serde_json::to_value(spec)?;
    unset(&mut value);
    for part in ["calibration", "robot"] {
        if let Some(part) = value.get_mut(part) {
            unset(part);
        }
    }
    super::pretty(&value)
}

/// What a region is, but for its place in the document.
fn identity(manifest: &Manifest, except: &BTreeSet<&str>) -> Vec<String> {
    let mut all: Vec<String> = manifest
        .regions
        .iter()
        .filter(|region| !except.contains(region.id.as_str()))
        .map(|region| {
            let source = &region.source;
            format!(
                "{:?}",
                (
                    region.class,
                    &source.element_id,
                    &source.groups,
                    &source.layer,
                    region.thickness_m,
                    &region.contours,
                )
            )
        })
        .collect();
    all.sort();
    all
}

/// A map's two files as states, with where its cells lie.
struct Cells {
    map: nav2::MapYaml,
    image: nav2::Image,
    mask: Option<(nav2::MapYaml, nav2::Image)>,
}

impl Cells {
    fn open(path: &Path) -> Result<(Self, Manifest)> {
        let manifest = load_manifest(path)?;
        let dir = super::manifest_path(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let yaml = nav2::read_yaml(&std::fs::read_to_string(dir.join(super::MAP_YAML))?)
            .map_err(Error::InvalidInput)?;
        let image =
            nav2::read_pgm(&std::fs::read(dir.join(&yaml.image))?).map_err(Error::InvalidInput)?;
        let mask = Plan::mask(path, &manifest)?;
        Ok((
            Self {
                map: yaml,
                image,
                mask,
            },
            manifest,
        ))
    }

    fn state(&self, point: [f64; 2], outside: Outside) -> Occupancy {
        self.map
            .occupancy_at(&self.image, point)
            .unwrap_or(match outside {
                Outside::Unknown => Occupancy::Unknown,
                Outside::Free => Occupancy::Free,
            })
    }

    fn kept_out(&self, point: [f64; 2]) -> bool {
        self.mask
            .as_ref()
            .and_then(|(yaml, image)| yaml.occupancy_at(image, point))
            == Some(Occupancy::Occupied)
    }
}

/// Adds a cell, given in reading order, to the runs.
fn extend(runs: &mut Vec<[usize; 3]>, row: usize, column: usize) {
    match runs.last_mut() {
        Some([r, _, last]) if *r == row && *last + 1 == column => *last = column,
        _ => runs.push([row, column, column]),
    }
}

/// Gives every changed cell to the changes whose area is on it, and says
/// how many cells changed.
fn compare(
    old: &Cells,
    new: &Cells,
    map: &MapSpec,
    shapes: &[Vec<Shape>],
    changes: &mut [Change],
) -> Result<usize> {
    let grid = Grid {
        origin: [new.map.origin[0], new.map.origin[1]],
        resolution: new.map.resolution,
        width: new.image.width,
        height: new.image.height,
    };
    let mut total = 0;
    for row in 0..grid.height {
        let j = grid.height - 1 - row;
        for i in 0..grid.width {
            let centre = grid.centre(i, j);
            let states = (
                old.state(centre, map.outside),
                new.state(centre, map.outside),
            );
            let masks = (old.kept_out(centre), new.kept_out(centre));
            let name = |kept_out| if kept_out { "keepout" } else { "open" };
            let differing = [
                (states.0 != states.1).then(|| ("map", states.0.name(), states.1.name())),
                (masks.0 != masks.1).then(|| ("keepout_mask", name(masks.0), name(masks.1))),
            ];
            for (layer, from, to) in differing.into_iter().flatten() {
                total += 1;
                let mut explained = false;
                for (change, shapes) in changes.iter_mut().zip(shapes) {
                    let concerns = change.applied
                        && (change.action == Action::TemporaryKeepout) == (layer != "map")
                        && shapes
                            .iter()
                            .any(|shape| raster::touches_cell(&grid, shape, i, j));
                    if !concerns {
                        continue;
                    }
                    explained = true;
                    let position = change
                        .changed
                        .iter()
                        .position(|c| c.layer == layer && c.from == from && c.to == to);
                    let position = position.unwrap_or_else(|| {
                        change.changed.push(CellChange {
                            layer: layer.into(),
                            from: from.into(),
                            to: to.into(),
                            cells: 0,
                            runs: Vec::new(),
                        });
                        change.changed.len() - 1
                    });
                    let cells = &mut change.changed[position];
                    cells.cells += 1;
                    extend(&mut cells.runs, row, i);
                }
                if !explained {
                    return invalid(format!(
                        "the cell at column {i}, row {row} changed from {from} to {to} and no accepted deviation explains it; nothing is proposed"
                    ));
                }
            }
        }
    }
    Ok(total)
}

/// Proposes a new map in the folder `output` from the deviations people
/// accepted in `notes`, the annotations of [`crate::robotlog::deviations`].
///
/// `map` is the folder of the present map, `drawing` and `spec` the files it
/// was built from and `document` that drawing's description.
///
/// # Errors
///
/// When the files are not the ones the map was built from, a temporary
/// keepout has no end, `output` is not empty, or the new map would change
/// more than the accepted deviations.
pub fn propose(
    map: &Path,
    drawing: &Path,
    spec: &Spec,
    document: &DocumentManifest,
    notes: &AnnotationSet,
    options: &UpdateOptions,
    output: &Path,
) -> Result<Update> {
    if output.try_exists()? && std::fs::read_dir(output)?.next().transpose()?.is_some() {
        return invalid(format!("{} is not empty", output.display()));
    }
    let result = write_proposal(map, drawing, spec, document, notes, options, output);
    if result.is_err() {
        // Half a proposal could be taken for one. The folder was empty.
        for file in [UPDATE_FILE, UPDATED_SPEC, &revised_name(drawing)] {
            let _ = std::fs::remove_file(output.join(file));
        }
        let _ = std::fs::remove_dir_all(output.join(UPDATED_MAP));
    }
    result
}

fn revised_name(drawing: &Path) -> String {
    let stem = drawing.file_stem().unwrap_or_default().to_string_lossy();
    format!("{stem}.revised.svg")
}

fn write_proposal(
    map: &Path,
    drawing: &Path,
    spec: &Spec,
    document: &DocumentManifest,
    notes: &AnnotationSet,
    options: &UpdateOptions,
    output: &Path,
) -> Result<Update> {
    let base = Plan::open(map)?.manifest;
    let bytes = std::fs::read(drawing)?;
    let drawing_sha256 = sha256(&bytes);
    if base.source.sha256 != drawing_sha256 || document.source_sha256 != drawing_sha256 {
        return invalid("the drawing is not the one the map was built from");
    }
    let spec_sha256 = sha256(&serde_json::to_vec(spec).unwrap_or_default());
    if base.revision.spec_sha256 != spec_sha256 {
        return invalid("the specification is not the one the map was built with");
    }
    if notes.source_sha256.as_ref() != Some(&drawing_sha256) {
        return invalid("the annotations are not on the drawing the map was built from");
    }
    if let Some(expires) = &options.expires
        && chrono::DateTime::parse_from_rfc3339(expires).is_err()
    {
        return invalid(format!(
            "{expires:?} is not a time with an offset such as 2026-12-24T18:00:00+09:00"
        ));
    }
    for id in options.persistence.keys() {
        if notes.get(id).is_none() {
            return invalid(format!("no annotation has the id {id:?}"));
        }
    }
    let (Some(matrix), Some((page_id, from_page))) = (
        base.frame.drawing_to_map,
        document.pages.first().and_then(|page| {
            let inverse = invert(page.source_space.as_ref()?.to_page)?;
            Some((page.page_id.as_str(), inverse))
        }),
    ) else {
        return invalid("the drawing's own coordinates are not known on its page");
    };

    let text = (base.source.format == SourceFormat::Svg)
        .then(|| std::str::from_utf8(&bytes).ok())
        .flatten();
    let svg = text.and_then(Svg::read);
    let mut edits = Edits::default();
    let mut proposed = spec.clone();
    let mut changes: Vec<Change> = Vec::new();
    let mut shapes: Vec<Vec<Shape>> = Vec::new();
    let mut not_used = Vec::new();
    let mut taken = BTreeSet::new();
    for annotation in &notes.annotations {
        let mut leave = |reason: &str, message: &str| {
            not_used.push(NotUsed {
                annotation: annotation.id.clone(),
                reason: reason.into(),
                message: message.into(),
            });
        };
        match annotation.review.status {
            ReviewStatus::Accepted | ReviewStatus::Corrected => {}
            ReviewStatus::Rejected => {
                leave("rejected", "a person rejected it");
                continue;
            }
            _ => {
                leave("not-decided", "nobody has accepted it");
                continue;
            }
        }
        let value = annotation.body.value.clone().unwrap_or_default();
        let Ok(deviation) = serde_json::from_value::<Deviation>(value["deviation"].clone()) else {
            leave("not-a-deviation", "it does not say how the world differs");
            continue;
        };
        if value["geometry_revision"] != base.revision.geometry_revision.as_str() {
            leave("other-map", "it was placed on another revision of the map");
            continue;
        }
        let persistence = options
            .persistence
            .get(&annotation.id)
            .copied()
            .unwrap_or(deviation.persistence);
        if persistence == Persistence::Unclear {
            leave(
                "undecided-persistence",
                "say whether it is temporary or permanent",
            );
            continue;
        }
        let region = deviation
            .region
            .as_ref()
            .and_then(|id| base.regions.iter().find(|region| region.id == *id));
        let wanted = match deviation.kind {
            DeviationKind::Obstacle => None,
            DeviationKind::ClosedDoor => Some(RegionClass::Opening),
            DeviationKind::Missing => Some(RegionClass::Obstacle),
        };
        if wanted.is_some() && region.map(|region| region.class) != wanted {
            leave("no-region", "it names no such element of the map");
            continue;
        }
        if deviation.kind == DeviationKind::Missing && persistence == Persistence::Temporary {
            leave(
                "nothing-to-change",
                "what is only away for a time stays on the map",
            );
            continue;
        }
        // The element's own area for what is taken off, else the area on the
        // drawing as the person left it.
        let removed = (persistence == Persistence::Permanent)
            .then_some(region)
            .flatten();
        let (polygon, area) = if let Some(region) = removed {
            let ring = region
                .contours
                .iter()
                .max_by_key(|contour| contour.points.len())
                .map(|contour| transform_points(matrix, &contour.points))
                .unwrap_or_default();
            (ring, region_shapes(region, matrix))
        } else {
            let on_page = (annotation.target.page_id == page_id)
                .then(|| page_area(annotation))
                .flatten();
            let Some(ring) = on_page else {
                leave("no-area", "it does not mark an area of the drawing");
                continue;
            };
            let ring: Vec<[f64; 2]> = ring
                .into_iter()
                .map(|p| round_point(apply(matrix, apply(from_page, p))))
                .collect();
            let shape = Shape::new(vec![ring.clone()]);
            (ring, vec![shape])
        };
        let mut by_hand = None;
        let (action, element) = match (persistence, removed) {
            (Persistence::Temporary, _) => {
                let mut known = |id: &String| {
                    base.regions.iter().any(|region| region.id == *id) || !taken.insert(id.clone())
                };
                if known(&annotation.id) {
                    leave("already-there", "the map has a zone or element with its id");
                    continue;
                }
                let Some(expires) = &options.expires else {
                    return invalid(format!(
                        "{} is temporary: say when its keepout ends",
                        annotation.id
                    ));
                };
                proposed.temporary_keepouts.push(TemporaryKeepout {
                    id: annotation.id.clone(),
                    polygon: polygon.clone(),
                    expires: expires.clone(),
                    reason: annotation.body.comment.clone(),
                });
                (Action::TemporaryKeepout, annotation.id.clone())
            }
            (_, Some(region)) => {
                if !taken.insert(region.id.clone()) {
                    leave("already-there", "another deviation takes this element off");
                    continue;
                }
                let id = region.source.element_id.as_deref();
                match (&svg, id) {
                    (Some(svg), Some(id)) => match svg.shape(id) {
                        Ok(range) => {
                            edits.removed.push(range);
                            for rule in &mut proposed.rules {
                                rule.ids.retain(|other| other != id);
                            }
                        }
                        Err(why) => by_hand = Some(why),
                    },
                    (None, _) => {
                        by_hand = Some("only a UTF-8 SVG is changed by docsvg".into());
                    }
                    (_, None) => by_hand = Some("the element has no id".into()),
                }
                (Action::RemoveElement, region.id.clone())
            }
            _ => {
                let id = match &svg {
                    Some(svg) => {
                        let id = svg.fresh_id(&annotation.id, &mut taken);
                        let tag = if svg.prefix.is_empty() {
                            "polygon".to_owned()
                        } else {
                            format!("{}:polygon", svg.prefix)
                        };
                        let Some(inverse) = base.frame.map_to_drawing else {
                            return invalid("the map has no way back to the drawing");
                        };
                        let points: Vec<String> = polygon
                            .iter()
                            .map(|p| {
                                let [x, y] = round_point(apply(inverse, *p));
                                format!("{x},{y}")
                            })
                            .collect();
                        edits.added.push_str(&format!(
                            "<{tag} id=\"{id}\" points=\"{}\" fill=\"#555\"/>\n",
                            points.join(" ")
                        ));
                        proposed.rules.insert(
                            0,
                            Rule {
                                class: RegionClass::Obstacle,
                                ids: vec![id.clone()],
                                id_prefixes: Vec::new(),
                                groups: Vec::new(),
                                layers: Vec::new(),
                                thickness_m: None,
                                yaw_deg: None,
                                properties: BTreeMap::new(),
                            },
                        );
                        id
                    }
                    None => {
                        by_hand = Some("only a UTF-8 SVG is changed by docsvg".into());
                        annotation.id.clone()
                    }
                };
                (Action::AddElement, id)
            }
        };
        shapes.push(area);
        changes.push(Change {
            annotation: annotation.id.clone(),
            kind: deviation.kind,
            persistence,
            action,
            element,
            polygon: polygon.into_iter().map(round_point).collect(),
            applied: by_hand.is_none(),
            by_hand,
            comment: annotation.body.comment.clone(),
            evidence: annotation.origin.evidence.clone(),
            place: value,
            changed: Vec::new(),
        });
    }
    // A rule that lost its last element would only warn that it matches none.
    proposed.rules.retain(Rule::has_selector);

    std::fs::create_dir_all(output)?;
    let mut update = Update {
        schema: UPDATE_SCHEMA.into(),
        schema_version: super::SCHEMA_VERSION.into(),
        status: "nothing-to-apply".into(),
        base: MapRevision::of(&base),
        proposed: None,
        drawing: None,
        changes,
        not_used,
        changed_cells: 0,
        unchanged_regions: base.regions.len(),
        notes: vec![
            "a proposal: the present map is as it was, and nothing was sent to a robot".into(),
        ],
    };
    if update.changes.iter().any(|change| change.applied) {
        let edited = !(edits.removed.is_empty() && edits.added.is_empty());
        let mut source = drawing.to_path_buf();
        if let (true, Some(svg)) = (edited, &svg) {
            let text = edits.make(svg);
            let name = revised_name(drawing);
            source = output.join(&name);
            std::fs::write(&source, &text)?;
            if let Some(calibration) = &mut proposed.calibration {
                // Every coordinate the calibration rests on is where it was.
                if calibration.source_sha256.is_some() {
                    calibration.source_sha256 = Some(sha256(text.as_bytes()));
                }
            }
            update.drawing = Some(name);
        }
        std::fs::write(output.join(UPDATED_SPEC), spec_file(&proposed)?)?;
        let folder = output.join(UPDATED_MAP);
        let built = build(&source, &proposed, &folder)?;
        if built.status != Status::Ok {
            return invalid(format!(
                "the new map was not built: {}",
                built.reasons.join("; ")
            ));
        }
        let gone: BTreeSet<&str> = update
            .changes
            .iter()
            .filter(|c| c.applied && c.action == Action::RemoveElement)
            .map(|c| c.element.as_str())
            .collect();
        let new: BTreeSet<&str> = update
            .changes
            .iter()
            .filter(|c| c.applied && c.action != Action::RemoveElement)
            .map(|c| c.element.as_str())
            .collect();
        let same = identity(&base, &gone);
        if same != identity(&built, &new) || base.unassigned.len() != built.unassigned.len() {
            return invalid(
                "other regions of the map would change with the accepted deviations; nothing is proposed",
            );
        }
        // What was added has to be on the new map as it was accepted: a
        // drawing's style sheet could hide it, or its root could move it.
        for change in &update.changes {
            if !change.applied || change.action == Action::RemoveElement {
                continue;
            }
            let there = built.regions.iter().any(|region| {
                let ring = built.frame.drawing_to_map.and_then(|matrix| {
                    let contour = region.contours.first()?;
                    Some(transform_points(matrix, &contour.points))
                });
                region.id == change.element
                    && ring.is_some_and(|ring| {
                        change.polygon.iter().all(|p| {
                            ring.iter()
                                .any(|q| (p[0] - q[0]).hypot(p[1] - q[1]) <= PLACED_WITHIN)
                        })
                    })
            });
            if !there {
                return invalid(format!(
                    "{} is not where it was accepted on the new map; nothing is proposed",
                    change.element
                ));
            }
        }
        update.unchanged_regions = same.len();
        let (old_cells, _) = Cells::open(map)?;
        let (new_cells, _) = Cells::open(&folder)?;
        update.changed_cells = compare(
            &old_cells,
            &new_cells,
            &spec.map,
            &shapes,
            &mut update.changes,
        )?;
        update.proposed = Some(MapRevision::of(&built));
        update.status = "proposed".into();
        if update
            .changes
            .iter()
            .any(|change| change.applied && change.changed.is_empty())
        {
            update.notes.push(
                "a deviation without changed cells was already covered by what the map marks there"
                    .into(),
            );
        }
        if !proposed.temporary_keepouts.is_empty() {
            update.notes.push(
                "a keepout does not end by itself: Nav2 knows no expiry. Build again with docsvg spatial map --as-of when it has passed".into(),
            );
        }
    }
    std::fs::write(output.join(UPDATE_FILE), super::pretty(&update)?)?;
    Ok(update)
}
