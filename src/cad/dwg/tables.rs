//! The fixed parts of an AC1009 DWG: its version header, where the entity
//! and block sections lie, the sentinels that bound them, and the LAYER,
//! LTYPE and BLOCK tables.

use super::{MAX_LAYERS, bit};

pub(super) const ENTITIES_SENTINEL_BEGIN: [u8; 16] = [
    0xC4, 0x6E, 0x68, 0x54, 0xF8, 0x6E, 0x33, 0x30, 0x63, 0x3E, 0xC1, 0x85, 0x2A, 0xDC, 0x94, 0x01,
];
pub(super) const ENTITIES_SENTINEL_END: [u8; 16] = [
    0x3B, 0x91, 0x97, 0xAB, 0x07, 0x91, 0xCC, 0xCF, 0x9C, 0xC1, 0x3E, 0x7A, 0xD5, 0x23, 0x6B, 0xFE,
];
pub(super) const LAYER_SENTINEL_BEGIN: [u8; 16] = [
    0x0E, 0xC4, 0x64, 0x6F, 0xBB, 0x1D, 0xD3, 0x8B, 0x00, 0x49, 0xC2, 0xEF, 0x18, 0xEA, 0x6F, 0xFB,
];
pub(super) const LAYER_SENTINEL_END: [u8; 16] = [
    0xF1, 0x3B, 0x9B, 0x90, 0x44, 0xE2, 0x2C, 0x74, 0xFF, 0xB6, 0x3D, 0x10, 0xE7, 0x15, 0x90, 0x04,
];
pub(super) const BLOCK_ENTITIES_SENTINEL_BEGIN: [u8; 16] = [
    0x72, 0x2B, 0x7D, 0xEC, 0x3E, 0x8C, 0x88, 0x6C, 0x7A, 0x72, 0x0A, 0xFD, 0xC8, 0x6C, 0x84, 0x26,
];
pub(super) const BLOCK_ENTITIES_SENTINEL_END: [u8; 16] = [
    0x8D, 0xD4, 0x82, 0x13, 0xC1, 0x73, 0x77, 0x93, 0x85, 0x8D, 0xF5, 0x02, 0x37, 0x93, 0x7B, 0xD9,
];
pub(super) const BLOCK_TABLE_SENTINEL_BEGIN: [u8; 16] = [
    0xDB, 0xEF, 0xB3, 0xF0, 0xC7, 0x3E, 0x6D, 0xA6, 0xC9, 0xB6, 0x24, 0x5C, 0x4C, 0x6F, 0x32, 0xCB,
];
pub(super) const BLOCK_TABLE_SENTINEL_END: [u8; 16] = [
    0x24, 0x10, 0x4C, 0x0F, 0x38, 0xC1, 0x92, 0x59, 0x36, 0x49, 0xDB, 0xA3, 0xB3, 0x90, 0xCD, 0x34,
];

const LTYPE_TABLE_SENTINEL_BEGIN: [u8; 16] = [
    0xAC, 0x90, 0x1A, 0xCA, 0x1C, 0xBD, 0x95, 0x15, 0x16, 0x16, 0x4C, 0x14, 0xCE, 0x18, 0x88, 0xAF,
];
const LTYPE_TABLE_SENTINEL_END: [u8; 16] = [
    0x53, 0x6F, 0xE5, 0x35, 0xE3, 0x42, 0x6A, 0xEA, 0xE9, 0xE9, 0xB3, 0xEB, 0x31, 0xE7, 0x77, 0x50,
];

/// Minimum plausible AC1009 layer record: 1-byte flags, 32-byte name,
/// `used`/`color`/`linetype_index` (2 bytes each), 2-byte CRC.
pub(super) const LAYER_RECORD_MIN_BYTES: usize = 41;
/// AC1009 LTYPE table record: 1-byte flags, 32-byte name, `used` (2),
/// 48-byte description, 1-byte alignment, 1-byte dash count, 8-byte pattern
/// length, twelve 8-byte dash lengths, 2-byte CRC.
const LTYPE_RECORD_MIN_BYTES: usize = 191;
const LTYPE_MAX_DASHES: usize = 12;
/// Minimum plausible AC1009 BLOCK table record: 1-byte flags, 32-byte name,
/// `used` (2), `begin_address_in_block_table_raw` (4), `block_entity` (2),
/// 1-byte flags2, 1-byte `u1`, 2-byte CRC.
pub(super) const BLOCK_RECORD_MIN_BYTES: usize = 45;
pub(super) struct DwgHeader {
    entities_start: i32,
    entities_end: i32,
    block_entities_start: i32,
    block_entities_size: u32,
    table_block_item_size: u16,
    table_block_items: u16,
    table_block_begin: u32,
    table_layer_item_size: u16,
    table_layer_items: u16,
    table_layer_begin: u32,
    table_ltype_item_size: u16,
    table_ltype_items: u16,
    table_ltype_begin: u32,
}

pub(super) fn read_header(bytes: &[u8]) -> Option<DwgHeader> {
    if bytes.len() < 94 || !bytes[..6].eq(b"AC1009") {
        return None;
    }
    let s4 = |off: usize| -> Option<i32> {
        Some(i32::from_le_bytes(bytes[off..off + 4].try_into().ok()?))
    };
    let u4 = |off: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?))
    };
    let entities_start = s4(20)?;
    let entities_end = s4(24)?;
    let block_entities_start = s4(28)?;
    // The top byte of this raw field is a separate (unused here) counter;
    // only the low 24 bits are the actual byte size.
    let block_entities_size = u4(32)? & 0x00ff_ffff;
    let table_block_item_size = u16::from_le_bytes(bytes[44..46].try_into().ok()?);
    let table_block_items = u16::from_le_bytes(bytes[46..48].try_into().ok()?);
    let table_block_begin = u32::from_le_bytes(bytes[50..54].try_into().ok()?);
    let table_layer_item_size = u16::from_le_bytes(bytes[54..56].try_into().ok()?);
    let table_layer_items = u16::from_le_bytes(bytes[56..58].try_into().ok()?);
    let table_layer_begin = u32::from_le_bytes(bytes[60..64].try_into().ok()?);
    // The header's table directory continues with STYLE (0x44) and then
    // LTYPE (0x50); only LTYPE is needed here.
    let table_ltype_item_size = u16::from_le_bytes(bytes[80..82].try_into().ok()?);
    let table_ltype_items = u16::from_le_bytes(bytes[82..84].try_into().ok()?);
    let table_ltype_begin = u32::from_le_bytes(bytes[86..90].try_into().ok()?);
    Some(DwgHeader {
        entities_start,
        entities_end,
        block_entities_start,
        block_entities_size,
        table_block_item_size,
        table_block_items,
        table_block_begin,
        table_layer_item_size,
        table_layer_items,
        table_layer_begin,
        table_ltype_item_size,
        table_ltype_items,
        table_ltype_begin,
    })
}

/// Returns the bounded, sentinel-validated `real_entities` byte range.
pub(super) fn entities_section<'a>(bytes: &'a [u8], header: &DwgHeader) -> Option<&'a [u8]> {
    if header.entities_start < 16 || header.entities_end < header.entities_start {
        return None;
    }
    let start = header.entities_start as usize;
    let end = header.entities_end as usize;
    if start < 16 || end > bytes.len() || end.checked_add(16)? > bytes.len() {
        return None;
    }
    if bytes.get(start - 16..start)? != ENTITIES_SENTINEL_BEGIN {
        return None;
    }
    if bytes.get(end..end + 16)? != ENTITIES_SENTINEL_END {
        return None;
    }
    bytes.get(start..end)
}

/// Returns the bounded, sentinel-validated block-definition `real_entities`
/// byte range (`entities_block` in the format), or `None` when the size is
/// zero, the layout is out of bounds, or a sentinel doesn't match — in which
/// case block definitions are simply unavailable and INSERT references stay
/// unexpanded, rather than failing the whole conversion.
pub(super) fn block_entities_section<'a>(bytes: &'a [u8], header: &DwgHeader) -> Option<&'a [u8]> {
    if header.block_entities_start < 16 || header.block_entities_size == 0 {
        return None;
    }
    let start = header.block_entities_start as usize;
    let len = header.block_entities_size as usize;
    if bytes.get(start - 16..start)? != BLOCK_ENTITIES_SENTINEL_BEGIN {
        return None;
    }
    let end = start.checked_add(len)?;
    if end.checked_add(16)? > bytes.len() {
        return None;
    }
    if bytes.get(end..end + 16)? != BLOCK_ENTITIES_SENTINEL_END {
        return None;
    }
    bytes.get(start..end)
}

pub(super) struct DwgLayerRow {
    pub(super) name: String,
    pub(super) color_aci: i16,
    pub(super) is_off: bool,
    pub(super) is_frozen: bool,
    /// 0-based index into the LTYPE table (`LAYER/6`).
    pub(super) linetype_index: i16,
}

pub(super) enum LayerTableError {
    NotFound,
    Limit(String),
}

pub(super) fn read_layer_table(
    bytes: &[u8],
    header: &DwgHeader,
) -> std::result::Result<Vec<DwgLayerRow>, LayerTableError> {
    let items = header.table_layer_items as usize;
    let item_size = header.table_layer_item_size as usize;
    let begin = header.table_layer_begin as usize;
    if items == 0 {
        return Ok(Vec::new());
    }
    if items > MAX_LAYERS {
        return Err(LayerTableError::Limit(format!(
            "DWG layer table exceeds maximum supported entries ({MAX_LAYERS})"
        )));
    }
    if item_size < LAYER_RECORD_MIN_BYTES || begin < 16 {
        return Err(LayerTableError::NotFound);
    }
    let sentinel_begin_pos = begin - 16;
    if bytes.get(sentinel_begin_pos..begin) != Some(&LAYER_SENTINEL_BEGIN[..]) {
        return Err(LayerTableError::NotFound);
    }
    let Some(content_len) = items.checked_mul(item_size) else {
        return Err(LayerTableError::NotFound);
    };
    let Some(end) = begin.checked_add(content_len) else {
        return Err(LayerTableError::NotFound);
    };
    if bytes.get(end..end + 16) != Some(&LAYER_SENTINEL_END[..]) {
        return Err(LayerTableError::NotFound);
    }

    let mut out = Vec::with_capacity(items);
    for i in 0..items {
        let rec_start = begin + i * item_size;
        let rec = &bytes[rec_start..rec_start + item_size];
        let flag_byte = rec[0];
        let name = decode_dwg_text(&rec[1..33]);
        let color = i16::from_le_bytes([rec[35], rec[36]]);
        let linetype_index = i16::from_le_bytes([rec[37], rec[38]]);
        out.push(DwgLayerRow {
            name: if name.is_empty() {
                format!("LAYER_{i}")
            } else {
                name
            },
            color_aci: color,
            is_off: color < 0,
            is_frozen: bit(flag_byte, 8),
            linetype_index,
        });
    }
    Ok(out)
}

pub(super) struct DwgLinetypeRow {
    pub(super) name: String,
    pub(super) description: String,
    /// Dash pattern in DXF `LTYPE/49` convention: positive = dash length,
    /// negative = gap length, zero = dot.
    pub(super) pattern: Vec<f64>,
}

pub(super) enum LinetypeTableError {
    NotFound,
    Limit(String),
}

/// Reads the LTYPE table's fixed-width records (name plus up to twelve
/// dash/gap lengths) so entity and layer `linetype_index` fields can be
/// resolved to a name and its dash pattern. Errors the same way
/// [`read_layer_table`] does: `NotFound` means "not available" (every
/// line then draws continuous), not "corrupt file".
pub(super) fn read_linetype_table(
    bytes: &[u8],
    header: &DwgHeader,
) -> std::result::Result<Vec<DwgLinetypeRow>, LinetypeTableError> {
    let items = header.table_ltype_items as usize;
    let item_size = header.table_ltype_item_size as usize;
    let begin = header.table_ltype_begin as usize;
    if items == 0 {
        return Ok(Vec::new());
    }
    if items > MAX_LAYERS {
        return Err(LinetypeTableError::Limit(format!(
            "DWG linetype table exceeds maximum supported entries ({MAX_LAYERS})"
        )));
    }
    if item_size < LTYPE_RECORD_MIN_BYTES || begin < 16 {
        return Err(LinetypeTableError::NotFound);
    }
    if bytes.get(begin - 16..begin) != Some(&LTYPE_TABLE_SENTINEL_BEGIN[..]) {
        return Err(LinetypeTableError::NotFound);
    }
    let Some(content_len) = items.checked_mul(item_size) else {
        return Err(LinetypeTableError::NotFound);
    };
    let Some(end) = begin.checked_add(content_len) else {
        return Err(LinetypeTableError::NotFound);
    };
    if bytes.get(end..end + 16) != Some(&LTYPE_TABLE_SENTINEL_END[..]) {
        return Err(LinetypeTableError::NotFound);
    }

    let mut out = Vec::with_capacity(items);
    for i in 0..items {
        let rec_start = begin + i * item_size;
        let rec = &bytes[rec_start..rec_start + item_size];
        let name = decode_dwg_text(&rec[1..33]);
        let description = decode_dwg_text(&rec[35..83]);
        let num_dashes = (rec[84] as usize).min(LTYPE_MAX_DASHES);
        let mut pattern = Vec::with_capacity(num_dashes);
        for d in 0..num_dashes {
            let off = 93 + d * 8;
            let value = f64::from_le_bytes(rec[off..off + 8].try_into().unwrap_or([0; 8]));
            if value.is_finite() {
                pattern.push(value);
            }
        }
        out.push(DwgLinetypeRow {
            name: if name.is_empty() {
                format!("LTYPE_{i}")
            } else {
                name
            },
            description,
            pattern,
        });
    }
    Ok(out)
}

pub(super) enum BlockTableError {
    NotFound,
    Limit(String),
}

/// Reads the BLOCK table's fixed-width, 32-byte-name records into a
/// `block_index -> name` lookup (0-based, table order), used to resolve
/// `INSERT`'s numeric `block_index` field to the name that keys
/// [`DxfDocument::blocks`]. Errors the same way [`read_layer_table`] does:
/// `NotFound` means "not available", not "corrupt file".
pub(super) fn read_block_table(
    bytes: &[u8],
    header: &DwgHeader,
) -> std::result::Result<Vec<String>, BlockTableError> {
    let items = header.table_block_items as usize;
    let item_size = header.table_block_item_size as usize;
    let begin = header.table_block_begin as usize;
    if items == 0 {
        return Ok(Vec::new());
    }
    if items > MAX_LAYERS {
        return Err(BlockTableError::Limit(format!(
            "DWG block table exceeds maximum supported entries ({MAX_LAYERS})"
        )));
    }
    if item_size < BLOCK_RECORD_MIN_BYTES || begin < 16 {
        return Err(BlockTableError::NotFound);
    }
    let sentinel_begin_pos = begin - 16;
    if bytes.get(sentinel_begin_pos..begin) != Some(&BLOCK_TABLE_SENTINEL_BEGIN[..]) {
        return Err(BlockTableError::NotFound);
    }
    let Some(content_len) = items.checked_mul(item_size) else {
        return Err(BlockTableError::NotFound);
    };
    let Some(end) = begin.checked_add(content_len) else {
        return Err(BlockTableError::NotFound);
    };
    if bytes.get(end..end + 16) != Some(&BLOCK_TABLE_SENTINEL_END[..]) {
        return Err(BlockTableError::NotFound);
    }

    let mut out = Vec::with_capacity(items);
    for i in 0..items {
        let rec_start = begin + i * item_size;
        let rec = &bytes[rec_start..rec_start + item_size];
        let name = decode_dwg_text(&rec[1..33]);
        out.push(if name.is_empty() {
            format!("BLOCK_{i}")
        } else {
            name
        });
    }
    Ok(out)
}

/// Decodes a DWG name/text byte field: trims at the first NUL, then decodes
/// as UTF-8 or falls back to Windows-1252 for legacy non-ASCII drawings.
pub(super) fn decode_dwg_text(raw: &[u8]) -> String {
    let trimmed = match raw.iter().position(|&b| b == 0) {
        Some(i) => &raw[..i],
        None => raw,
    };
    match std::str::from_utf8(trimmed) {
        Ok(s) => s.trim().to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::WINDOWS_1252.decode(trimmed);
            text.trim().to_string()
        }
    }
}
