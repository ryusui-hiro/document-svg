//! Streaming ASCII DXF reader with safety limits.

#![allow(clippy::collapsible_if, clippy::unnecessary_unwrap)]

use std::collections::HashMap;
use std::io::BufRead;

use encoding_rs::{Encoding, SHIFT_JIS};

use crate::cad::dxf::acis;
use crate::cad::dxf::entities::{Context, body_block, decode, shape_block};
use crate::cad::dxf::geometry::parse_cad_float;
use crate::cad::dxf::objects::{MODEL_SPACE, Objects, PAPER_SPACE, Records};
use crate::cad::dxf::plot_style::{PlotTable, full_color, numbered_color};
use crate::cad::dxf::proxy;
use crate::cad::dxf::types::{
    Block, DxfDocument, Entity, Layer, Layout, LineType, LineTypeSymbol, TextStyle,
};
use crate::error::{Error, Result};

const MAX_DXF_LINES: usize = 5_000_000;
const MAX_ENTITIES: usize = 500_000;
pub(crate) const MAX_VERTICES_PER_POLYLINE: usize = 100_000;
/// AutoCAD allows twelve; other programs write a few more.
const MAX_LINETYPE_ELEMENTS: usize = 100;

#[inline]
fn parse_f64(s: &str) -> f64 {
    parse_cad_float(s).unwrap_or(0.0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct DxfPair {
    pub code: i32,
    pub value: String,
}

/// The encoding `$DWGCODEPAGE` names. AutoCAD writes `ANSI_` and the number
/// of the Windows code page; other programs also write `DOS` pages.
fn declared_encoding(name: &str) -> Option<&'static Encoding> {
    let name = name.trim().to_ascii_uppercase();
    let number = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    Some(match number {
        "932" => SHIFT_JIS,
        "936" => encoding_rs::GBK,
        "949" | "1361" => encoding_rs::EUC_KR,
        "950" => encoding_rs::BIG5,
        "874" => encoding_rs::WINDOWS_874,
        "1250" => encoding_rs::WINDOWS_1250,
        "1251" => encoding_rs::WINDOWS_1251,
        "1253" => encoding_rs::WINDOWS_1253,
        "1254" => encoding_rs::WINDOWS_1254,
        "1255" => encoding_rs::WINDOWS_1255,
        "1256" => encoding_rs::WINDOWS_1256,
        "1257" => encoding_rs::WINDOWS_1257,
        "1258" => encoding_rs::WINDOWS_1258,
        _ => return None,
    })
}

/// Whether two bytes are used for a character in this encoding. Some of
/// these pairs are also valid UTF-8, so the declared page decides.
fn is_double_byte(encoding: &'static Encoding) -> bool {
    [
        SHIFT_JIS,
        encoding_rs::GBK,
        encoding_rs::EUC_KR,
        encoding_rs::BIG5,
    ]
    .contains(&encoding)
}

/// Whether a line that is not UTF-8, in a file that names no code page, is
/// Shift_JIS. Jw_cad and other Japanese programs write such files. Two
/// common Japanese characters in a row do not turn up in Western text.
fn looks_like_shift_jis(bytes: &[u8]) -> bool {
    let mut at = 0;
    let mut in_a_row = 0;
    let mut found = false;
    while at < bytes.len() {
        match bytes[at] {
            0x81..=0x9f | 0xe0..=0xea => {
                let Some(0x40..=0x7e | 0x80..=0xfc) = bytes.get(at + 1) else {
                    return false;
                };
                in_a_row = if bytes[at] <= 0x9f { in_a_row + 1 } else { 0 };
                found |= in_a_row >= 2;
                at += 2;
            }
            0x00..=0x7f | 0xa1..=0xdf => {
                in_a_row = 0;
                at += 1;
            }
            _ => return false,
        }
    }
    found && !SHIFT_JIS.decode_without_bom_handling(bytes).1
}

fn decode_bytes_to_string(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    // Fallback to Windows-1252 / ANSI_1252 commonly used in AutoCAD DXF
    bytes
        .iter()
        .map(|&b| match b {
            0x80 => '€',
            0x82 => '‚',
            0x83 => 'ƒ',
            0x84 => '„',
            0x85 => '…',
            0x86 => '†',
            0x87 => '‡',
            0x88 => 'ˆ',
            0x89 => '‰',
            0x8A => 'Š',
            0x8B => '‹',
            0x8C => 'Œ',
            0x8E => 'Ž',
            0x91 => '‘',
            0x92 => '’',
            0x93 => '“',
            0x94 => '”',
            0x95 => '•',
            0x96 => '–',
            0x97 => '—',
            0x98 => '˜',
            0x99 => '™',
            0x9A => 'š',
            0x9B => '›',
            0x9C => 'œ',
            0x9E => 'ž',
            0x9F => 'Ÿ',
            _ => b as char,
        })
        .collect()
}

pub struct DxfReader<R> {
    reader: R,
    line_number: usize,
    raw_buffer: Vec<u8>,
    /// The declared code page, if it is not the Western one.
    encoding: Option<&'static Encoding>,
    names_code_page: bool,
}

impl<R: BufRead> DxfReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            line_number: 0,
            raw_buffer: Vec::with_capacity(256),
            encoding: None,
            names_code_page: false,
        }
    }

    pub fn next_pair(&mut self) -> Result<Option<DxfPair>> {
        self.raw_buffer.clear();
        let bytes_read = self.reader.read_until(b'\n', &mut self.raw_buffer)?;
        if bytes_read == 0 {
            return Ok(None);
        }
        self.line_number += 1;
        if self.line_number > MAX_DXF_LINES {
            return Err(Error::LimitExceeded(format!(
                "DXF exceeds safety limit of {MAX_DXF_LINES} lines"
            )));
        }

        let code_line = decode_bytes_to_string(&self.raw_buffer);
        let code_str = code_line.trim();
        if code_str.is_empty() {
            return self.next_pair();
        }
        let code = code_str.parse::<i32>().map_err(|_| {
            Error::InvalidInput(format!(
                "DXF invalid group code '{code_str}' at line {}",
                self.line_number
            ))
        })?;

        self.raw_buffer.clear();
        let val_bytes = self.reader.read_until(b'\n', &mut self.raw_buffer)?;
        if val_bytes == 0 {
            return Ok(Some(DxfPair {
                code,
                value: String::new(),
            }));
        }
        self.line_number += 1;

        let val_line = self.decode_value();
        let ended = val_line.trim_end_matches(['\r', '\n']);
        // Leading spaces are padding, except in the strings of a text.
        let trimmed_val = if matches!(code, 1 | 3 | 304) {
            ended
        } else {
            ended.trim_start()
        }
        .to_string();

        Ok(Some(DxfPair {
            code,
            value: trimmed_val,
        }))
    }

    fn decode_value(&mut self) -> String {
        let bytes = &self.raw_buffer;
        if bytes.is_ascii() {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        if let Some(encoding) = self.encoding
            && (is_double_byte(encoding) || std::str::from_utf8(bytes).is_err())
        {
            return encoding.decode_without_bom_handling(bytes).0.into_owned();
        }
        if !self.names_code_page
            && std::str::from_utf8(bytes).is_err()
            && looks_like_shift_jis(bytes)
        {
            self.encoding = Some(SHIFT_JIS);
            return SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned();
        }
        decode_bytes_to_string(bytes)
    }
}

pub fn parse_dxf<R: BufRead>(reader: R) -> Result<DxfDocument> {
    parse_with_warnings(reader, &mut Vec::new())
}

pub(super) fn parse_with_warnings<R: BufRead>(
    reader: R,
    warnings: &mut Vec<String>,
) -> Result<DxfDocument> {
    let mut reader = DxfReader::new(reader);
    let mut doc = DxfDocument::default();
    let mut state = State::default();

    // Ensure default layer "0" exists
    doc.layers.insert("0".into(), Layer::default());

    let mut current_pair = reader.next_pair()?;

    while let Some(pair) = current_pair {
        if pair.code == 0 && pair.value.eq_ignore_ascii_case("SECTION") {
            current_pair = parse_section(&mut reader, &mut doc, &mut state)?;
        } else if pair.code == 0 && pair.value.eq_ignore_ascii_case("EOF") {
            break;
        } else {
            current_pair = reader.next_pair()?;
        }
    }

    finish_bodies(&mut doc, &mut state);
    finish_layouts(&mut doc, &mut state);
    doc.not_drawn = std::mem::take(&mut state.context.not_drawn);
    doc.shapes = std::mem::take(&mut state.context.shapes)
        .into_iter()
        .map(|(name, count)| (shape_block(&name), (name, count)))
        .collect();
    for warning in state.context.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    Ok(doc)
}

/// What is known while reading and joined up at the end.
#[derive(Default)]
struct State {
    context: Context,
    /// The entities of the sheet that was open when the file was saved.
    paper_entities: Vec<Entity>,
    layouts: Vec<LayoutRecord>,
    objects: Objects,
    /// The records of each space and block, by upper-case name.
    records: HashMap<String, Records>,
    /// `$DIMSCALE` times `$DIMASZ` and `$DIMTXT`, for styles not in the file.
    dimension_scale: f64,
    arrow_size: f64,
    text_size: f64,
}

/// The flag of a LAYOUT that is plotted with its plot style table.
const PLOT_WITH_STYLES: i64 = 32;

/// A LAYOUT object, before its block is looked up.
#[derive(Default)]
struct LayoutRecord {
    layout: Layout,
    block_handle: String,
    plotter: String,
    plot_style: String,
    uses_plot_style: bool,
    paper: (f64, f64),
}

/// Gives every sheet its entities: those of the open sheet stand among the
/// entities of the drawing, the others in blocks of their own.
fn finish_layouts(doc: &mut DxfDocument, state: &mut State) {
    let mut paper = std::mem::take(&mut state.paper_entities);
    std::mem::take(&mut state.objects).finish(
        doc,
        &mut paper,
        &state.context.block_handles,
        &state.records,
    );
    for record in std::mem::take(&mut state.layouts) {
        let mut layout = record.layout;
        let style = Some(record.plot_style)
            .filter(|name| record.uses_plot_style && !PlotTable::changes_nothing(name));
        if let Some(name) = &style {
            doc.plot_tables
                .entry(name.clone())
                .or_insert_with(|| PlotTable::standard(name));
        }
        if layout.name.eq_ignore_ascii_case("Model") {
            let long = record.paper.0.max(record.paper.1);
            let has_plotter =
                !record.plotter.is_empty() && !record.plotter.eq_ignore_ascii_case("none_device");
            doc.plot_style = style;
            doc.plot_paper = Some(long).filter(|long| has_plotter && *long > 0.0);
            continue;
        }
        layout.plot_style = style;
        let Some(block) = state.context.block_handles.get(&record.block_handle) else {
            continue;
        };
        layout.entities = if block.eq_ignore_ascii_case("*Paper_Space") {
            std::mem::take(&mut paper)
        } else {
            doc.find_block(block)
                .map(|block| block.entities.clone())
                .unwrap_or_default()
        };
        doc.layouts.push(layout);
    }
    // Before Release 13 a drawing has one sheet and no name for it.
    if !paper.is_empty() {
        doc.layouts.push(Layout {
            name: "Layout1".into(),
            entities: paper,
            ..Layout::default()
        });
    }
    doc.layouts.sort_by_key(|layout| layout.tab_order);
}

fn parse_section<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
) -> Result<Option<DxfPair>> {
    let section_name_pair = reader.next_pair()?;
    let section_name = match section_name_pair {
        Some(p) if p.code == 2 => p.value.to_ascii_uppercase(),
        other => return Ok(other),
    };

    let mut next_pair = reader.next_pair()?;

    match section_name.as_str() {
        "HEADER" => {
            next_pair = parse_header(reader, doc, state, next_pair)?;
        }
        "TABLES" => {
            next_pair = parse_tables(reader, doc, state, next_pair)?;
        }
        "BLOCKS" => {
            next_pair = parse_blocks(reader, doc, state, next_pair)?;
        }
        "ENTITIES" => {
            next_pair = parse_entities_section(reader, doc, state, next_pair)?;
        }
        "OBJECTS" => {
            next_pair = parse_objects(reader, doc, state, next_pair)?;
        }
        "ACDSDATA" => {
            next_pair = parse_body_data(reader, state, next_pair)?;
        }
        _ => {
            // Skip unknown section until ENDSEC or EOF
            while let Some(pair) = next_pair {
                if pair.code == 0 && pair.value.eq_ignore_ascii_case("ENDSEC") {
                    return reader.next_pair();
                }
                if pair.code == 0 && pair.value.eq_ignore_ascii_case("EOF") {
                    return Ok(Some(pair));
                }
                next_pair = reader.next_pair()?;
            }
        }
    }

    Ok(next_pair)
}

fn parse_header<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    let mut current_var = String::new();
    let mut x_val = 0.0;
    let mut acad_version = None;
    let mut code_page = None;
    (state.dimension_scale, state.arrow_size, state.text_size) = (1.0, 0.18, 0.18);

    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF"))
        {
            // R2007 (AC1021) and later write UTF-8 even when they carry
            // the older drawing's $DWGCODEPAGE value in the header.
            if acad_version.is_some_and(|version| version < 1021) {
                reader.encoding = code_page;
            }
            return reader.next_pair();
        }
        if pair.code == 9 {
            current_var = pair.value.to_ascii_uppercase();
        } else if current_var == "$ACADVER" && pair.code == 1 {
            acad_version = pair
                .value
                .trim_end()
                .strip_prefix("AC")
                .and_then(|version| version.parse::<u16>().ok());
        } else if current_var == "$DWGCODEPAGE" && pair.code == 3 {
            reader.names_code_page = true;
            code_page = declared_encoding(&pair.value);
            doc.code_page = code_page;
        } else if current_var == "$EXTMIN" {
            if pair.code == 10 {
                x_val = parse_f64(&pair.value);
            } else if pair.code == 20 {
                let y = parse_f64(&pair.value);
                doc.ext_min = Some((x_val, y));
            }
        } else if current_var == "$EXTMAX" {
            if pair.code == 10 {
                x_val = parse_f64(&pair.value);
            } else if pair.code == 20 {
                let y = parse_f64(&pair.value);
                doc.ext_max = Some((x_val, y));
            }
        } else if current_var == "$INSUNITS" && pair.code == 70 {
            doc.ins_units = pair.value.parse().unwrap_or(0);
        } else if let 40 | 70 = pair.code {
            let value = parse_f64(&pair.value);
            match current_var.as_str() {
                "$LTSCALE" if value > 0.0 => doc.linetype_scale = value,
                "$PSLTSCALE" => doc.paper_linetype_scaling = value != 0.0,
                "$PDMODE" => doc.point_mode = value as i32,
                "$PDSIZE" => doc.point_size = value,
                "$DIMSCALE" if value > 0.0 => state.dimension_scale = value,
                "$DIMASZ" => state.arrow_size = value,
                "$DIMTXT" => state.text_size = value,
                _ => {}
            }
        }
        current_pair = reader.next_pair()?;
    }
    Ok(None)
}

fn parse_tables<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF"))
        {
            return reader.next_pair();
        }
        if pair.code == 0 && pair.value.eq_ignore_ascii_case("TABLE") {
            let table_type_pair = reader.next_pair()?;
            let table_type = match table_type_pair {
                Some(p) if p.code == 2 => p.value.to_ascii_uppercase(),
                _ => String::new(),
            };
            current_pair = parse_table(reader, doc, state, &table_type)?;
        } else {
            current_pair = reader.next_pair()?;
        }
    }
    Ok(None)
}

fn parse_table<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    table_type: &str,
) -> Result<Option<DxfPair>> {
    let mut current_pair = reader.next_pair()?;
    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDTAB")
                || pair.value.eq_ignore_ascii_case("ENDSEC"))
        {
            return reader.next_pair();
        }
        if pair.code == 0 {
            if table_type == "LAYER" && pair.value.eq_ignore_ascii_case("LAYER") {
                current_pair = parse_layer_record(reader, doc, state)?;
                continue;
            } else if table_type == "LTYPE" && pair.value.eq_ignore_ascii_case("LTYPE") {
                current_pair = parse_ltype_record(reader, doc, state)?;
                continue;
            } else if matches!(table_type, "STYLE" | "DIMSTYLE" | "BLOCK_RECORD")
                && pair.value.eq_ignore_ascii_case(table_type)
            {
                let (record, next) = read_record(reader)?;
                match table_type {
                    "STYLE" => read_style(&record, doc),
                    "DIMSTYLE" => read_dimension_style(&record, state),
                    _ => read_block_record(&record, state),
                }
                current_pair = next;
                continue;
            }
        }
        current_pair = reader.next_pair()?;
    }
    Ok(None)
}

/// Collects the pairs of one record, and the pair that starts the next.
fn read_record<R: BufRead>(reader: &mut DxfReader<R>) -> Result<(Vec<DxfPair>, Option<DxfPair>)> {
    let mut record = Vec::new();
    while let Some(pair) = reader.next_pair()? {
        if pair.code == 0 {
            return Ok((record, Some(pair)));
        }
        record.push(pair);
    }
    Ok((record, None))
}

fn read_style(record: &[DxfPair], doc: &mut DxfDocument) {
    let mut style = TextStyle::default();
    for pair in record {
        match pair.code {
            2 => style.name.clone_from(&pair.value),
            3 => style.font = pair.value.trim().to_owned(),
            4 => style.big_font = pair.value.trim().to_owned(),
            5 => style.handle = pair.value.trim().to_owned(),
            41 => {
                style.width_factor = Some(parse_f64(&pair.value))
                    .filter(|width| *width > 0.0)
                    .unwrap_or(1.0);
            }
            1000 => style.family = pair.value.trim().to_owned(),
            1071 => {
                let flags: i64 = pair.value.trim().parse().unwrap_or(0);
                style.italic = flags & 0x0100_0000 != 0;
                style.bold = flags & 0x0200_0000 != 0;
            }
            _ => {}
        }
    }
    // A shape file has no name; line types refer to it by its handle.
    let key = if style.name.is_empty() {
        style.handle.clone()
    } else {
        style.name.to_ascii_uppercase()
    };
    doc.text_styles.insert(key, style);
}

fn read_dimension_style(record: &[DxfPair], state: &mut State) {
    let value = |code| {
        record
            .iter()
            .find(|pair| pair.code == code)
            .map(|pair| parse_f64(&pair.value))
    };
    let Some(name) = record.iter().find(|pair| pair.code == 2) else {
        return;
    };
    let name = name.value.trim().to_ascii_uppercase();
    let scale = value(40)
        .filter(|scale| *scale > 0.0)
        .unwrap_or(state.dimension_scale);
    let arrow = value(41).unwrap_or(state.arrow_size) * scale;
    let text = value(140).unwrap_or(state.text_size) * scale;
    state.context.arrow_sizes.insert(name.clone(), arrow);
    state.context.text_sizes.insert(name, text);
}

fn read_block_record(record: &[DxfPair], state: &mut State) {
    let value = |code| {
        record
            .iter()
            .find(|pair| pair.code == code)
            .map(|pair| pair.value.trim().to_owned())
    };
    if let (Some(handle), Some(name)) = (value(5), value(2)) {
        state.context.block_handles.insert(handle, name);
    }
}

fn parse_objects<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF"))
        {
            return reader.next_pair();
        }
        if pair.code == 0 && pair.value.eq_ignore_ascii_case("LAYOUT") {
            let (record, next) = read_record(reader)?;
            state.layouts.push(read_layout(&record));
            current_pair = next;
        } else if pair.code == 0 && Objects::wants(&pair.value) {
            let (record, next) = read_record(reader)?;
            state.objects.read(&pair.value, &record, doc);
            current_pair = next;
        } else {
            current_pair = reader.next_pair()?;
        }
    }
    Ok(None)
}

/// Reads the edges of bodies from the section that keeps their geometry
/// since the files of 2013.
fn parse_body_data<R: BufRead>(
    reader: &mut DxfReader<R>,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF"))
        {
            return reader.next_pair();
        }
        if pair.code == 0 && pair.value.eq_ignore_ascii_case("ACDSRECORD") {
            let (record, next) = read_record(reader)?;
            current_pair = next;
            let Some(handle) = record.iter().find(|pair| pair.code == 320) else {
                continue;
            };
            let handle = handle.value.trim().to_ascii_uppercase();
            let start = record.iter().position(|pair| pair.code == 310);
            if let (Some((_, edges)), Some(start)) = (state.context.bodies.get_mut(&handle), start)
                && edges.is_none()
            {
                *edges = proxy::chunks(&record[start..])
                    .and_then(|bytes| acis::edges(acis::Source::Binary(&bytes)));
            }
        } else {
            current_pair = reader.next_pair()?;
        }
    }
    Ok(None)
}

/// Gives the bodies that could be read the blocks their references name.
fn finish_bodies(doc: &mut DxfDocument, state: &mut State) {
    for (handle, (kind, edges)) in std::mem::take(&mut state.context.bodies) {
        let Some(entities) = edges else {
            state.context.skip(&kind);
            continue;
        };
        let name = body_block(&handle);
        doc.blocks.insert(
            name.clone(),
            Block {
                name,
                base_point: (0.0, 0.0),
                entities,
                external_path: None,
                is_overlay: false,
            },
        );
    }
}

fn read_layout(record: &[DxfPair]) -> LayoutRecord {
    let mut result = LayoutRecord::default();
    let mut limits = [0.0; 4];
    let mut in_layout = false;
    for pair in record {
        if pair.code == 100 {
            in_layout = pair.value.trim().eq_ignore_ascii_case("AcDbLayout");
            continue;
        }
        match (in_layout, pair.code) {
            (false, 2) => result.plotter = pair.value.trim().to_owned(),
            (false, 7) => result.plot_style = pair.value.trim().to_owned(),
            (false, 70) => {
                result.uses_plot_style =
                    pair.value.trim().parse::<i64>().unwrap_or(0) & PLOT_WITH_STYLES != 0;
            }
            (false, 44) => result.paper.0 = parse_f64(&pair.value),
            (false, 45) => result.paper.1 = parse_f64(&pair.value),
            (false, 72) => result.layout.inches = pair.value.trim() == "0",
            (true, 1) => result.layout.name = pair.value.trim().to_owned(),
            (true, 71) => result.layout.tab_order = pair.value.trim().parse().unwrap_or(0),
            (true, 10) => limits[0] = parse_f64(&pair.value),
            (true, 20) => limits[1] = parse_f64(&pair.value),
            (true, 11) => limits[2] = parse_f64(&pair.value),
            (true, 21) => limits[3] = parse_f64(&pair.value),
            // The block that holds the sheet's entities.
            (true, 330) => result.block_handle = pair.value.trim().to_owned(),
            _ => {}
        }
    }
    result.layout.limits = (limits[2] > limits[0] && limits[3] > limits[1]).then_some(limits);
    result
}

fn parse_layer_record<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
) -> Result<Option<DxfPair>> {
    let mut layer = Layer::default();
    let mut handle = String::new();
    let (record, next) = read_record(reader)?;
    for p in record {
        match p.code {
            2 => layer.name = p.value,
            5 => handle = p.value.trim().to_owned(),
            70 => {
                let flags: u16 = p.value.parse().unwrap_or(0);
                layer.is_frozen = (flags & 1) != 0;
            }
            62 => {
                let aci: i16 = p.value.parse().unwrap_or(7);
                if aci < 0 {
                    layer.is_off = true;
                }
                layer.color_hex = numbered_color(aci.abs());
            }
            420 => {
                let tc: u32 = p.value.parse().unwrap_or(0);
                layer.color_hex = full_color(tc);
            }
            6 => layer.linetype = p.value.trim().to_ascii_uppercase(),
            290 => layer.is_not_plotted = p.value.trim() == "0",
            370 => {
                let lw: i32 = p.value.parse().unwrap_or(-1);
                if lw >= 0 {
                    layer.line_weight = Some(lw as f64 / 100.0);
                }
            }
            _ => {}
        }
    }

    if !layer.name.is_empty() {
        if !handle.is_empty() {
            doc.layer_handles.insert(handle, layer.name.clone());
        }
        state.context.names.layers.push(layer.name.clone());
        doc.layers.insert(layer.name.clone(), layer);
    }
    Ok(next)
}

fn parse_ltype_record<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
) -> Result<Option<DxfPair>> {
    let mut ltype = LineType {
        name: String::new(),
        description: String::new(),
        pattern: Vec::new(),
        symbols: Vec::new(),
    };
    let (record, next) = read_record(reader)?;
    for p in record {
        if let 44 | 45 | 46 | 50 | 75 | 340 | 9 = p.code {
            // The details of the text or shape the last 74 announced.
            let Some(symbol) = ltype.symbols.last_mut() else {
                continue;
            };
            match p.code {
                44 => symbol.offset.0 = parse_f64(&p.value),
                45 => symbol.offset.1 = parse_f64(&p.value),
                46 => symbol.scale = parse_f64(&p.value),
                50 => symbol.rotation_deg = parse_f64(&p.value),
                75 => symbol.shape = p.value.trim().parse().unwrap_or(0),
                340 => symbol.style = p.value.trim().to_owned(),
                _ => symbol.text = symbol.text.as_ref().map(|_| p.value.clone()),
            }
            continue;
        }
        match p.code {
            2 => ltype.name = p.value,
            3 => ltype.description = p.value,
            49 => {
                if let Some(v) = parse_cad_float(&p.value)
                    && ltype.pattern.len() < MAX_LINETYPE_ELEMENTS
                {
                    ltype.pattern.push(v);
                }
            }
            74 => {
                let flags: i32 = p.value.trim().parse().unwrap_or(0);
                if flags & 6 != 0 && !ltype.pattern.is_empty() {
                    ltype.symbols.push(LineTypeSymbol {
                        element: ltype.pattern.len() - 1,
                        text: (flags & 2 != 0).then(String::new),
                        scale: 1.0,
                        absolute_rotation: flags & 1 != 0,
                        ..LineTypeSymbol::default()
                    });
                }
            }
            _ => {}
        }
    }

    if !ltype.name.is_empty() {
        let name = ltype.name.to_ascii_uppercase();
        if !matches!(name.as_str(), "BYLAYER" | "BYBLOCK") {
            state.context.names.linetypes.push(name.clone());
        }
        doc.linetypes.insert(name, ltype);
    }
    Ok(next)
}

fn parse_blocks<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    state.context.in_block = true;
    while let Some(pair) = current_pair {
        if pair.code == 0
            && (pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF"))
        {
            state.context.in_block = false;
            return reader.next_pair();
        }
        if pair.code == 0 && pair.value.eq_ignore_ascii_case("BLOCK") {
            current_pair = parse_single_block(reader, doc, state)?;
        } else {
            current_pair = reader.next_pair()?;
        }
    }
    Ok(None)
}

fn parse_single_block<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
) -> Result<Option<DxfPair>> {
    let mut block = Block {
        name: String::new(),
        base_point: (0.0, 0.0),
        entities: Vec::new(),
        external_path: None,
        is_overlay: false,
    };
    let mut path = String::new();
    let mut is_external = false;
    let mut records = Records::default();

    let (header, mut pair) = read_record(reader)?;
    for p in header {
        match p.code {
            2 => block.name = p.value,
            1 => path = p.value.trim().to_owned(),
            // External references, plain or overlaid.
            70 => {
                let flags = p.value.trim().parse::<i32>().unwrap_or(0);
                is_external = flags & 12 != 0;
                block.is_overlay = flags & 8 != 0;
            }
            10 => block.base_point.0 = parse_f64(&p.value),
            20 => block.base_point.1 = parse_f64(&p.value),
            _ => {}
        }
    }

    block.external_path = is_external.then_some(path);

    // Read block entities until ENDBLK
    while let Some(p) = pair {
        if p.value.eq_ignore_ascii_case("ENDBLK") {
            if !block.name.is_empty() {
                state
                    .records
                    .insert(block.name.to_ascii_uppercase(), records);
                doc.blocks.insert(block.name.clone(), block);
            }
            return Ok(read_record(reader)?.1);
        }
        let (kind, record, vertices, next) = read_entity(reader, &p.value)?;
        check_entity_count(&block.entities)?;
        if kind != "ATTRIB" {
            records.push(&record, block.entities.len());
        }
        decode(
            &kind,
            &record,
            &vertices,
            &mut state.context,
            &mut block.entities,
        );
        pair = next;
    }

    if !block.name.is_empty() {
        doc.blocks.insert(block.name.clone(), block);
    }
    Ok(None)
}

/// An entity's type, its pairs, the VERTEX records that belong to it, and
/// the pair that starts the next one.
type EntityRecord = (String, Vec<DxfPair>, Vec<Vec<DxfPair>>, Option<DxfPair>);

fn read_entity<R: BufRead>(reader: &mut DxfReader<R>, kind: &str) -> Result<EntityRecord> {
    let kind = kind.trim().to_ascii_uppercase();
    let (record, mut next) = read_record(reader)?;
    let mut vertices = Vec::new();
    if kind == "POLYLINE" {
        while next
            .as_ref()
            .is_some_and(|pair| pair.value.eq_ignore_ascii_case("VERTEX"))
        {
            let (vertex, after) = read_record(reader)?;
            if vertices.len() < MAX_VERTICES_PER_POLYLINE {
                vertices.push(vertex);
            }
            next = after;
        }
    }
    Ok((kind, record, vertices, next))
}

fn check_entity_count(entities: &[Entity]) -> Result<()> {
    if entities.len() >= MAX_ENTITIES {
        return Err(Error::LimitExceeded(format!(
            "DXF exceeds safety limit of {MAX_ENTITIES} entities"
        )));
    }
    Ok(())
}

fn parse_entities_section<R: BufRead>(
    reader: &mut DxfReader<R>,
    doc: &mut DxfDocument,
    state: &mut State,
    mut current_pair: Option<DxfPair>,
) -> Result<Option<DxfPair>> {
    let mut follows_paper = false;
    let (mut model, mut paper) = (Records::default(), Records::default());
    while let Some(pair) = current_pair {
        if pair.code != 0 {
            current_pair = reader.next_pair()?;
            continue;
        }
        if pair.value.eq_ignore_ascii_case("ENDSEC") || pair.value.eq_ignore_ascii_case("EOF") {
            state.records.insert(MODEL_SPACE.into(), model);
            state.records.insert(PAPER_SPACE.into(), paper);
            return reader.next_pair();
        }
        let (kind, record, vertices, next) = read_entity(reader, &pair.value)?;
        // An attribute belongs to the space of the reference it follows.
        let in_paper = record
            .iter()
            .find(|pair| pair.code == 67)
            .map_or(kind == "ATTRIB" && follows_paper, |pair| {
                pair.value.trim() == "1"
            });
        follows_paper = in_paper;
        let entities = if in_paper {
            &mut state.paper_entities
        } else {
            &mut doc.entities
        };
        check_entity_count(entities)?;
        if !matches!(kind.as_str(), "ATTRIB" | "SEQEND") {
            let records = if in_paper { &mut paper } else { &mut model };
            records.push(&record, entities.len());
        }
        decode(&kind, &record, &vertices, &mut state.context, entities);
        current_pair = next;
    }
    Ok(None)
}

/// Picks the point a `TEXT` entity is anchored at: the first alignment point
/// (`10`/`20`) for plain left/baseline text, otherwise the second one
/// (`11`/`21`). "Aligned" (`72 = 3`) and "Fit" (`72 = 5`) text spans
/// *between* the two points, so it is anchored at their midpoint (and drawn
/// centered there).
pub(crate) fn text_anchor_point(
    insert: (f64, f64),
    align_pt: Option<(f64, f64)>,
    h_align: u8,
    v_align: u8,
) -> (f64, f64) {
    match align_pt {
        Some(second) if matches!(h_align, 3 | 5) => {
            ((insert.0 + second.0) / 2.0, (insert.1 + second.1) / 2.0)
        }
        Some(second) if h_align > 0 || v_align > 0 => second,
        _ => insert,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_simple_dxf_entities() {
        let dxf_content = r#"  0
SECTION
  2
ENTITIES
  0
LINE
  8
Walls
 10
0.0
 20
10.0
 11
100.0
 21
50.0
  0
CIRCLE
  8
Columns
 10
200.0
 20
150.0
 40
25.0
  0
ENDSEC
  0
EOF
"#;
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        assert_eq!(doc.entities.len(), 2);
        match &doc.entities[0] {
            Entity::Line {
                start, end, layer, ..
            } => {
                assert_eq!(start, &(0.0, 10.0));
                assert_eq!(end, &(100.0, 50.0));
                assert_eq!(layer, "Walls");
            }
            _ => panic!("expected Line"),
        }
        match &doc.entities[1] {
            Entity::Circle {
                center,
                radius,
                layer,
                ..
            } => {
                assert_eq!(center, &(200.0, 150.0));
                assert_eq!(*radius, 25.0);
                assert_eq!(layer, "Columns");
            }
            _ => panic!("expected Circle"),
        }
    }

    #[test]
    fn parses_text_with_partial_alignment_point() {
        let dxf_content = r#"0
SECTION
2
ENTITIES
0
TEXT
1
NoAlign
72
1
73
1
10
10.0
20
20.0
11
99.0
0
ENDSEC
0
EOF
"#;
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        assert_eq!(doc.entities.len(), 1);
        match &doc.entities[0] {
            Entity::Text { insert, .. } => {
                assert_eq!(*insert, (99.0, 0.0));
            }
            _ => panic!("expected Text"),
        }
    }

    #[test]
    fn aligned_text_is_anchored_at_the_midpoint_of_its_two_points() {
        let dxf_content = "0\nSECTION\n2\nENTITIES\n0\nTEXT\n1\nSPAN\n72\n3\n10\n0.0\n20\n0.0\n11\n40.0\n21\n10.0\n0\nENDSEC\n0\nEOF\n";
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        match &doc.entities[0] {
            Entity::Text {
                insert, h_align, ..
            } => {
                assert_eq!(*insert, (20.0, 5.0));
                assert_eq!(*h_align, 3);
            }
            _ => panic!("expected Text"),
        }
    }

    #[test]
    fn classic_polyline_spline_fit_skips_frame_control_points() {
        let dxf_content = "0\nSECTION\n2\nENTITIES\n0\nPOLYLINE\n8\n0\n70\n4\n0\nVERTEX\n10\n0\n20\n50\n70\n16\n0\nVERTEX\n10\n1\n20\n1\n70\n8\n0\nVERTEX\n10\n2\n20\n2\n70\n8\n0\nSEQEND\n0\nENDSEC\n0\nEOF\n";
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        assert_eq!(doc.entities.len(), 1);
        match &doc.entities[0] {
            Entity::LwPolyline { vertices, .. } => {
                assert_eq!(vertices.len(), 2);
                assert_eq!((vertices[0].x, vertices[0].y), (1.0, 1.0));
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }
    }

    #[test]
    fn classic_polyline_polygon_mesh_expands_to_rows_and_columns() {
        let mut dxf =
            String::from("0\nSECTION\n2\nENTITIES\n0\nPOLYLINE\n8\n0\n70\n16\n71\n2\n72\n2\n");
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            dxf.push_str(&format!("0\nVERTEX\n10\n{x}\n20\n{y}\n70\n64\n"));
        }
        dxf.push_str("0\nSEQEND\n0\nENDSEC\n0\nEOF\n");
        let doc = parse_dxf(Cursor::new(dxf)).expect("parse DXF");
        assert_eq!(doc.entities.len(), 4);
        assert!(
            doc.entities
                .iter()
                .all(|e| matches!(e, Entity::LwPolyline { vertices, .. } if vertices.len() == 2))
        );
    }

    #[test]
    fn classic_polyline_polyface_mesh_expands_to_visible_edges() {
        let dxf_content = "0\nSECTION\n2\nENTITIES\n0\nPOLYLINE\n8\n0\n70\n64\n71\n3\n72\n1\n0\nVERTEX\n10\n0\n20\n0\n70\n192\n0\nVERTEX\n10\n10\n20\n0\n70\n192\n0\nVERTEX\n10\n0\n20\n10\n70\n192\n0\nVERTEX\n10\n0\n20\n0\n70\n128\n71\n1\n72\n2\n73\n-3\n0\nSEQEND\n0\nENDSEC\n0\nEOF\n";
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        let lines: Vec<((f64, f64), (f64, f64))> = doc
            .entities
            .iter()
            .filter_map(|e| match e {
                Entity::Line { start, end, .. } => Some((*start, *end)),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            vec![((0.0, 0.0), (10.0, 0.0)), ((10.0, 0.0), (0.0, 10.0))]
        );
    }

    #[test]
    fn parses_dxf_entities_with_omitted_leading_zeros() {
        let dxf_content = r#"0
SECTION
2
ENTITIES
0
LINE
8
0
10
.5
20
-.75
11
+.25
21
-1.5
0
CIRCLE
8
0
10
.125
20
.875
40
.5
0
ENDSEC
0
EOF
"#;
        let doc = parse_dxf(Cursor::new(dxf_content)).expect("parse DXF");
        assert_eq!(doc.entities.len(), 2);
        match &doc.entities[0] {
            Entity::Line { start, end, .. } => {
                assert_eq!(start, &(0.5, -0.75));
                assert_eq!(end, &(0.25, -1.5));
            }
            _ => panic!("expected Line"),
        }
        match &doc.entities[1] {
            Entity::Circle { center, radius, .. } => {
                assert_eq!(center, &(0.125, 0.875));
                assert_eq!(*radius, 0.5);
            }
            _ => panic!("expected Circle"),
        }
    }

    #[test]
    fn lwpolyline_reflects_after_all_vertices_including_closing_bulge() {
        for normal in [
            "230\n-1\n",
            "210\n1e-16\n230\n-1\n",
            "220\n1e-16\n230\n-1\n",
        ] {
            let src = format!(
                "0\nSECTION\n2\nENTITIES\n0\nLWPOLYLINE\n70\n1\n10\n1\n20\n4\n42\n1\n10\n5\n20\n4\n42\n-0.5\n{normal}0\nLINE\n10\n7\n20\n8\n11\n9\n21\n10\n0\nENDSEC\n0\nEOF\n"
            );
            let mut warnings = Vec::new();
            let doc = parse_with_warnings(Cursor::new(src), &mut warnings).unwrap();
            assert!(warnings.is_empty());
            assert_eq!(doc.entities.len(), 2);
            let Entity::LwPolyline {
                vertices: v,
                is_closed: true,
                ..
            } = &doc.entities[0]
            else {
                panic!()
            };
            assert_eq!(v.len(), 2);
            assert_eq!((v[0].x, v[0].y, v[0].bulge), (-1., 4., -1.));
            assert_eq!((v[1].x, v[1].y, v[1].bulge), (-5., 4., 0.5));
            assert!(matches!(
                doc.entities[1],
                Entity::Line {
                    start: (7., 8.),
                    ..
                }
            ));
        }
    }

    #[test]
    fn lwpolyline_warns_once_for_tilt_or_invalid_but_keeps_raw_coordinates() {
        let mut src = String::from("0\nSECTION\n2\nENTITIES\n");
        for normal in [
            "210\n0.866\n230\n-0.5\n",
            "230\n0\n",
            "230\nbad\n",
            "38\n1e16\n220\n1e-16\n230\n-1\n",
            "210\n1e-16\n230\n-1e-16\n",
        ] {
            src.push_str(&format!(
                "0\nLWPOLYLINE\n{normal}10\n1\n20\n4\n42\n1\n10\n5\n20\n4\n"
            ));
        }
        src.push_str("0\nENDSEC\n0\nEOF\n");
        let mut warnings = Vec::new();
        let doc = parse_with_warnings(Cursor::new(src), &mut warnings).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("LWPOLYLINE"));
        assert_eq!(doc.entities.len(), 5);
        for e in &doc.entities {
            let Entity::LwPolyline { vertices: v, .. } = e else {
                panic!()
            };
            assert_eq!((v[0].x, v[0].y, v[0].bulge), (1., 4., 1.));
        }
    }
}
