//! The files a drawing is kept together with: its pictures, the drawings it
//! refers to, and its plot styles.
//!
//! A drawing names them by the path they had on the computer it was made
//! on. They are looked for in the folder of the drawing and below, at the
//! path given or by their name alone, as AutoCAD does; nothing outside that
//! folder is ever opened.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;

use super::binary;
use super::curve::Subpath;
use super::plot_style::PlotTable;
use super::reader;
use super::shape_file::ShapeFile;
use super::sheet::standard_shape;
use super::text::file_stem;
use super::types::{BY_BLOCK, Block, DxfDocument, Entity, LINE_WEIGHT_BY_BLOCK, Layer, LwVertex};
use crate::local_resource::resolve_relative_file;

/// How deep drawings may refer to drawings.
const MAX_DEPTH: usize = 4;
/// Files opened for one drawing, and the bytes read from them.
const MAX_FILES: usize = 256;
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PICTURE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SHAPE_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PLOT_STYLE_BYTES: u64 = 1024 * 1024;
/// The entries looked through for a name in other letter case.
const MAX_FOLDER_ENTRIES: usize = 10_000;

/// The folder of the drawing, with what may still be read from it.
struct Folder<'a> {
    base: &'a Path,
    files: usize,
    bytes: u64,
}

impl Folder<'_> {
    fn find(&self, reference: &str) -> Option<PathBuf> {
        let reference = reference.trim().replace('\\', "/");
        let name = reference.rsplit('/').next()?;
        [reference.trim_start_matches("./"), name]
            .into_iter()
            .find_map(|path| self.find_exactly(path))
    }

    fn find_exactly(&self, path: &str) -> Option<PathBuf> {
        // Windows does not tell upper from lower case.
        let mut found = PathBuf::new();
        for part in path.split('/') {
            if matches!(part, "" | "." | "..") || part.contains(':') {
                return None;
            }
            let folder = self.base.join(&found);
            if folder.join(part).exists() {
                found.push(part);
                continue;
            }
            let entry = fs::read_dir(folder)
                .ok()?
                .take(MAX_FOLDER_ENTRIES)
                .flatten()
                .map(|entry| entry.file_name())
                .find(|name| {
                    name.to_str()
                        .is_some_and(|name| name.to_lowercase() == part.to_lowercase())
                })?;
            found.push(entry);
        }
        // Checks that no link leads out of the folder. It takes a web
        // address, where these characters mean something else.
        let address = found
            .to_str()?
            .replace('%', "%25")
            .replace('#', "%23")
            .replace('?', "%3f");
        resolve_relative_file(self.base, &address).filter(|path| path.is_file())
    }

    fn read(&mut self, path: &Path, limit: u64) -> Option<Vec<u8>> {
        let limit = limit.min(self.bytes);
        self.files = self.files.checked_sub(1)?;
        let file = File::open(path).ok()?;
        if file.metadata().ok()?.len() > limit {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes).ok()?;
        self.bytes -= bytes.len() as u64;
        Some(bytes)
    }
}

/// Reads what lies beside the drawing at `base`. `warnings` gets the
/// remarks on the drawings referred to.
pub(super) fn load(
    document: &mut DxfDocument,
    base: &Path,
    limit: u64,
    warnings: &mut Vec<String>,
) {
    let mut folder = Folder {
        base,
        files: MAX_FILES,
        bytes: MAX_TOTAL_BYTES,
    };
    for (name, table) in &mut document.plot_tables {
        if let Some(read) = folder
            .find(name)
            .and_then(|path| folder.read(&path, MAX_PLOT_STYLE_BYTES))
            .and_then(|bytes| PlotTable::read(&bytes))
        {
            *table = Some(read);
        }
    }
    load_drawings(
        document,
        &mut folder,
        limit,
        &mut HashSet::new(),
        MAX_DEPTH,
        warnings,
    );
    load_shape_files(document, &mut folder);
    // In a fixed order, so that the same ones are read each time.
    let mut keys: Vec<String> = document.pictures.keys().cloned().collect();
    keys.sort();
    let mut known: BTreeMap<PathBuf, Option<Arc<str>>> = BTreeMap::new();
    for key in keys {
        let Some(picture) = document.pictures.get_mut(&key) else {
            continue;
        };
        let Some(path) = folder.find(&picture.path) else {
            continue;
        };
        picture.href = known
            .entry(path.clone())
            .or_insert_with(|| {
                folder
                    .read(&path, MAX_PICTURE_BYTES)
                    .and_then(|bytes| data_uri(&bytes))
                    .map(Arc::from)
            })
            .clone();
    }
}

/// Reads the shape fonts of the text styles.
fn load_shape_files(document: &mut DxfDocument, folder: &mut Folder<'_>) {
    let mut stems: Vec<String> = document
        .text_styles
        .values()
        .filter(|style| style.family.is_empty())
        .flat_map(|style| [&style.font, &style.big_font])
        .filter(|file| {
            let file = file.to_ascii_lowercase();
            !file.trim().is_empty() && (file.ends_with(".shx") || !file.contains('.'))
        })
        .map(|file| file_stem(file))
        .collect();
    // What AutoCAD takes for a style that names no font.
    stems.push("txt".into());
    stems.sort();
    stems.dedup();
    for stem in stems {
        if let Some(file) = folder
            .find(&format!("{stem}.shx"))
            .and_then(|path| folder.read(&path, MAX_SHAPE_FILE_BYTES))
            .and_then(|bytes| ShapeFile::read(&bytes))
        {
            document.shape_files.insert(stem, Arc::new(file));
        }
    }
}

/// Fills the blocks that stand for shapes, from the files that were found
/// or with AutoCAD's own; counts those that stay unknown.
pub(super) fn fill_shapes(document: &mut DxfDocument) {
    let mut stems: Vec<&String> = document.shape_files.keys().collect();
    stems.sort();
    let mut blocks = Vec::new();
    let mut unknown = 0;
    for (block, (name, count)) in &document.shapes {
        let outline = stems
            .iter()
            .find_map(|stem| document.shape_files[*stem].symbol(name))
            .or_else(|| standard_shape(standard_number(name)?));
        let Some(outline) = outline else {
            unknown += count;
            continue;
        };
        let entities = outline.iter().map(shape_line).collect();
        blocks.push(Block {
            name: block.clone(),
            base_point: (0.0, 0.0),
            entities,
            external_path: None,
            is_overlay: false,
        });
    }
    for block in blocks {
        document.blocks.insert(block.name.clone(), block);
    }
    if unknown > 0 {
        *document.not_drawn.entry("SHAPE".into()).or_default() += unknown;
    }
}

/// The number of a shape of AutoCAD's `ltypeshp.shx`.
fn standard_number(name: &str) -> Option<i32> {
    Some(match name {
        "TRACK1" => 130,
        "ZIG" => 131,
        "BOX" => 132,
        "CIRC1" => 133,
        "BAT" => 134,
        _ => return None,
    })
}

fn shape_line(path: &Subpath) -> Entity {
    let mut points = path.flattened();
    if path.closed {
        points.extend(points.first().copied());
    }
    Entity::LwPolyline {
        vertices: points
            .into_iter()
            .map(|(x, y)| LwVertex { x, y, bulge: 0.0 })
            .collect(),
        is_closed: false,
        layer: "0".into(),
        color: Some(BY_BLOCK.into()),
        line_weight: Some(LINE_WEIGHT_BY_BLOCK),
        linetype: Some(BY_BLOCK.into()),
        linetype_scale: 1.0,
        widths: Vec::new(),
        continuous_linetype: false,
    }
}

/// A picture as viewers can show it.
fn data_uri(bytes: &[u8]) -> Option<String> {
    let encode = |kind: &str, bytes: &[u8]| {
        format!(
            "data:{kind};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    };
    if bytes.starts_with(b"BM") {
        let picture = image::load_from_memory_with_format(bytes, image::ImageFormat::Bmp).ok()?;
        let mut png = Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
        return Some(encode("image/png", png.get_ref()));
    }
    match crate::ooxml::sniff_image_mime(bytes)? {
        "image/tiff" => {
            let png = crate::document::tiff::first_image_png(bytes)?;
            Some(encode("image/png", &png))
        }
        kind @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp") => {
            Some(encode(kind, bytes))
        }
        _ => None,
    }
}

/// Fills the blocks that stand for other drawings.
fn load_drawings(
    document: &mut DxfDocument,
    folder: &mut Folder<'_>,
    limit: u64,
    open: &mut HashSet<PathBuf>,
    depth: usize,
    warnings: &mut Vec<String>,
) {
    let mut names: Vec<String> = document
        .blocks
        .values()
        .filter(|block| block.external_path.is_some() && block.entities.is_empty())
        // Those only laid over a drawing stay behind when it is referred to.
        .filter(|block| depth == MAX_DEPTH || !block.is_overlay)
        .map(|block| block.name.clone())
        .collect();
    names.sort();
    for name in names {
        let Some(reference) = document
            .blocks
            .get(&name)
            .and_then(|block| block.external_path.clone())
        else {
            continue;
        };
        // A drawing in AutoCAD's own format may lie there as DXF as well.
        let as_dxf = Path::new(&reference.replace('\\', "/"))
            .with_extension("dxf")
            .to_string_lossy()
            .into_owned();
        let Some(path) = folder
            .find(&reference)
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("dxf"))
            })
            .or_else(|| folder.find(&as_dxf))
        else {
            continue;
        };
        if depth == 0 || !open.insert(path.clone()) {
            continue;
        }
        if let Some(mut inner) = folder
            .read(&path, limit)
            .and_then(|bytes| parse(bytes, warnings))
        {
            load_drawings(&mut inner, folder, limit, open, depth - 1, warnings);
            merge(document, &name, inner);
        }
        open.remove(&path);
    }
}

fn parse(bytes: Vec<u8>, warnings: &mut Vec<String>) -> Option<DxfDocument> {
    let bytes = if bytes.starts_with(binary::BINARY_DXF_SENTINEL) {
        binary::decode(&bytes).ok()?
    } else {
        bytes
    };
    reader::parse_with_warnings(BufReader::new(Cursor::new(bytes)), warnings).ok()
}

/// Puts the model space of a drawing into the block that stands for it.
/// What it defines is known in the outer drawing by the name of the block,
/// a bar and its own name, as in AutoCAD.
fn merge(outer: &mut DxfDocument, name: &str, mut inner: DxfDocument) {
    let prefix = format!("{name}|");
    let own = |text: &str| format!("{prefix}{text}");
    for block in inner.blocks.values_mut() {
        for entity in &mut block.entities {
            rename(entity, &prefix);
        }
        block.name = own(&block.name);
    }
    for entity in &mut inner.entities {
        rename(entity, &prefix);
    }
    outer.blocks.extend(
        inner
            .blocks
            .into_values()
            .map(|block| (block.name.clone(), block)),
    );
    for layer in inner.layers.into_values() {
        let name = own(&layer.name);
        // The outer drawing may set the layer otherwise.
        if layer.name != "0" && outer.find_layer(&name).is_none() {
            let linetype = renamed_linetype(&layer.linetype, &prefix);
            outer.layers.insert(
                name.clone(),
                Layer {
                    name,
                    linetype,
                    ..layer
                },
            );
        }
    }
    for mut linetype in inner.linetypes.into_values() {
        linetype.name = renamed_linetype(&linetype.name, &prefix);
        for symbol in &mut linetype.symbols {
            symbol.style = own(&symbol.style);
        }
        outer
            .linetypes
            .entry(linetype.name.clone())
            .or_insert(linetype);
    }
    for (key, mut style) in inner.text_styles {
        style.handle = own(&style.handle);
        outer.text_styles.insert(own(&key).to_uppercase(), style);
    }
    for (key, picture) in inner.pictures {
        outer.pictures.insert(own(&key), picture);
    }
    for (key, clip) in inner.block_clips {
        outer.block_clips.insert(own(&key), clip);
    }
    for (block, shape) in inner.shapes {
        outer.shapes.insert(own(&block), shape);
    }
    for (kind, count) in inner.not_drawn {
        *outer.not_drawn.entry(kind).or_default() += count;
    }
    if let Some(block) = outer.blocks.get_mut(name) {
        block.entities = inner.entities;
        block.external_path = None;
    }
}

fn renamed_linetype(name: &str, prefix: &str) -> String {
    if name.is_empty()
        || ["CONTINUOUS", BY_BLOCK, "BYLAYER"]
            .iter()
            .any(|usual| name.eq_ignore_ascii_case(usual))
    {
        name.to_owned()
    } else {
        format!("{prefix}{name}").to_uppercase()
    }
}

/// Gives an entity the names its layer, line type and so on have in the
/// outer drawing.
fn rename(entity: &mut Entity, prefix: &str) {
    let put = |text: &mut String| *text = format!("{prefix}{text}");
    match entity {
        Entity::Insert {
            block_name,
            dictionary,
            ..
        } => {
            put(block_name);
            dictionary.iter_mut().for_each(put);
        }
        Entity::Dimension { block_name, .. } => block_name.iter_mut().for_each(put),
        Entity::Image { definition, .. } if !definition.is_empty() => put(definition),
        Entity::Text { format, .. } => {
            if format.style.is_empty() {
                format.style = "STANDARD".into();
            }
            put(&mut format.style);
        }
        Entity::MText { style, .. } => {
            if style.is_empty() {
                *style = "STANDARD".into();
            }
            put(style);
        }
        Entity::Annotation { parts, .. } => {
            for part in parts {
                rename(part, prefix);
            }
        }
        _ => {}
    }
    match entity {
        Entity::Line { linetype, .. }
        | Entity::Circle { linetype, .. }
        | Entity::Arc { linetype, .. }
        | Entity::Ellipse { linetype, .. }
        | Entity::LwPolyline { linetype, .. }
        | Entity::Spline { linetype, .. }
        | Entity::Insert { linetype, .. }
        | Entity::Leader { linetype, .. }
        | Entity::Ray { linetype, .. } => {
            if let Some(name) = linetype {
                *name = renamed_linetype(name, prefix);
            }
        }
        _ => {}
    }
    let layer = entity.layer_mut();
    if layer != "0" {
        put(layer);
    }
}
