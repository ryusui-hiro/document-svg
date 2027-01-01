//! Repairs to embedded TrueType programs before they are read.
//!
//! Subsetters write glyph tables that the font rasterisers of PDF viewers
//! put up with and a strict reader does not: `loca` entries that go back to
//! an earlier place in `glyf`, so that a glyph would end before it starts,
//! and an `indexToLocFormat` that says neither short nor long. The glyphs
//! themselves are sound, so the two tables are written again around them.

use std::borrow::Cow;

use skrifa::GlyphId;
use skrifa::raw::tables::glyf::{Glyf, Glyph};
use skrifa::raw::tables::loca::Loca;
use skrifa::raw::{FontRef, TableProvider};

struct Table {
    tag: [u8; 4],
    start: usize,
    end: usize,
}

/// `data` with a glyph index that a strict reader accepts, or as it is.
pub(super) fn repaired(data: &[u8]) -> Cow<'_, [u8]> {
    rewritten(data).map_or(Cow::Borrowed(data), Cow::Owned)
}

fn rewritten(data: &[u8]) -> Option<Vec<u8>> {
    if !matches!(data.get(..4)?, [0, 1, 0, 0] | b"true") {
        return None;
    }
    let tables = tables(data)?;
    let table = |tag: &[u8; 4]| {
        tables
            .iter()
            .find(|table| table.tag == *tag)
            .map(|table| &data[table.start..table.end])
    };
    let (head, loca, glyf) = (table(b"head")?, table(b"loca")?, table(b"glyf")?);
    let glyphs = usize::from(u16_at(table(b"maxp")?, 4)?);
    const FORMAT: usize = 50;
    let stored_format = u16_at(head, FORMAT)?;
    // The length of `loca` says which format it has when `head` does not.
    let long = match stored_format {
        0 => false,
        1 => true,
        _ => loca.len() >= (glyphs + 1) * 4,
    };
    let offsets = if long {
        loca.chunks_exact(4)
            .map(|entry| u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]) as usize)
            .collect::<Vec<_>>()
    } else {
        loca.chunks_exact(2)
            .map(|entry| usize::from(u16::from_be_bytes([entry[0], entry[1]])) * 2)
            .collect::<Vec<_>>()
    };
    let offsets = &offsets[..offsets.len().min(glyphs + 1)];
    let ordered = offsets.windows(2).all(|pair| pair[0] <= pair[1]);
    if ordered && stored_format <= 1 && offsets.len() == glyphs + 1 {
        return None;
    }
    let mut places = offsets.to_vec();
    places.push(glyf.len());
    places.sort_unstable();
    let mut new_loca = Vec::with_capacity((glyphs + 1) * 4);
    let mut new_glyf = Vec::with_capacity(glyf.len());
    for glyph in 0..glyphs {
        new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
        let Some(&start) = offsets.get(glyph).filter(|start| **start < glyf.len()) else {
            continue;
        };
        let end = match offsets.get(glyph + 1) {
            Some(&next) if next >= start => next,
            // A glyph cannot reach past where any other one starts.
            _ => places[places.partition_point(|place| *place <= start)..]
                .first()
                .copied()
                .unwrap_or(glyf.len()),
        };
        new_glyf.extend_from_slice(&glyf[start..end.min(glyf.len())]);
        // Entries may name a place more than once; a subset's glyphs together
        // are never larger than a few copies of the table they came from.
        if new_glyf.len() > glyf.len().saturating_mul(4).max(1 << 20) {
            return None;
        }
        while !new_glyf.len().is_multiple_of(4) {
            new_glyf.push(0);
        }
    }
    new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
    let mut new_head = head.to_vec();
    new_head[FORMAT..FORMAT + 2].copy_from_slice(&1u16.to_be_bytes());

    let mut output = data[..12].to_vec();
    output[4..6].copy_from_slice(&u16::try_from(tables.len()).ok()?.to_be_bytes());
    let mut body = Vec::with_capacity(data.len() + new_glyf.len());
    let body_start = 12 + tables.len() * 16;
    for table in &tables {
        let content = match &table.tag {
            b"head" => new_head.as_slice(),
            b"loca" => &new_loca,
            b"glyf" => &new_glyf,
            _ => &data[table.start..table.end],
        };
        output.extend_from_slice(&table.tag);
        output.extend_from_slice(&[0; 4]);
        output.extend_from_slice(&u32::try_from(body_start + body.len()).ok()?.to_be_bytes());
        output.extend_from_slice(&u32::try_from(content.len()).ok()?.to_be_bytes());
        body.extend_from_slice(content);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    output.extend_from_slice(&body);
    Some(output)
}

/// The table directory, without entries that lie outside the file.
fn tables(data: &[u8]) -> Option<Vec<Table>> {
    let count = usize::from(u16_at(data, 4)?);
    Some(
        data.get(12..)?
            .chunks_exact(16)
            .take(count)
            .filter_map(|entry| {
                let start = u32_at(entry, 8)? as usize;
                let length = u32_at(entry, 12)? as usize;
                (start < data.len()).then(|| Table {
                    tag: [entry[0], entry[1], entry[2], entry[3]],
                    start,
                    end: start.saturating_add(length).min(data.len()),
                })
            })
            .collect(),
    )
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Whether a glyph has no outline at all: data that counts no contours, by
/// itself or in a part it is put together from. The rasteriser looks for
/// a first point without asking.
pub(super) fn has_empty_outline(face: &FontRef, glyph: GlyphId) -> bool {
    fn empty(loca: &Loca, glyf: &Glyf, glyph: GlyphId, depth: usize) -> bool {
        const DEEPEST: usize = 8;
        match loca.get_glyf(glyph, glyf) {
            Ok(Some(Glyph::Simple(outline))) => outline.number_of_contours() == 0,
            Ok(Some(Glyph::Composite(whole))) if depth < DEEPEST => whole
                .components()
                .any(|part| empty(loca, glyf, part.glyph.into(), depth + 1)),
            _ => false,
        }
    }
    match (face.loca(None), face.glyf()) {
        (Ok(loca), Ok(glyf)) => empty(&loca, &glyf, glyph, 0),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font of three four-byte "glyphs" with this `loca` (short offsets).
    fn font(format: u16, loca: &[u16]) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[50..52].copy_from_slice(&format.to_be_bytes());
        let loca = loca
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect::<Vec<_>>();
        let tables: [(&[u8; 4], Vec<u8>); 4] = [
            (b"glyf", b"AAAABBBBCCCC".to_vec()),
            (b"head", head),
            (b"loca", loca),
            (b"maxp", vec![0, 1, 0, 0, 0, 3]),
        ];
        let mut output = vec![0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0];
        let mut at = 12 + 16 * tables.len();
        for (tag, content) in &tables {
            output.extend_from_slice(*tag);
            output.extend_from_slice(&[0; 4]);
            output.extend_from_slice(&(at as u32).to_be_bytes());
            output.extend_from_slice(&(content.len() as u32).to_be_bytes());
            at += content.len();
        }
        for (_, content) in tables {
            output.extend_from_slice(&content);
        }
        output
    }

    fn glyphs(font: &[u8]) -> Vec<Vec<u8>> {
        let tables = tables(font).unwrap();
        let find = |tag: &[u8; 4]| {
            let table = tables.iter().find(|table| table.tag == *tag).unwrap();
            &font[table.start..table.end]
        };
        let offsets = find(b"loca")
            .chunks_exact(4)
            .map(|entry| u32_at(entry, 0).unwrap() as usize)
            .collect::<Vec<_>>();
        offsets
            .windows(2)
            .map(|pair| find(b"glyf")[pair[0]..pair[1]].to_vec())
            .collect()
    }

    #[test]
    fn leaves_a_sound_font_alone() {
        assert!(matches!(
            repaired(&font(0, &[0, 2, 4, 6])),
            Cow::Borrowed(_)
        ));
        assert!(matches!(repaired(b"OTTO not TrueType"), Cow::Borrowed(_)));
        assert!(matches!(repaired(&[0, 1, 0, 0]), Cow::Borrowed(_)));
    }

    #[test]
    fn reorders_glyphs_whose_index_goes_backwards() {
        let damaged = font(0, &[4, 0, 2, 6]);
        let repaired = repaired(&damaged);
        assert_eq!(
            glyphs(&repaired),
            [b"CCCC".to_vec(), b"AAAA".to_vec(), b"BBBBCCCC".to_vec()]
        );
    }

    #[test]
    fn reads_the_index_format_from_the_length_when_head_is_wrong() {
        let damaged = font(256, &[0, 2, 4, 6]);
        let repaired = repaired(&damaged);
        assert_eq!(
            glyphs(&repaired),
            [b"AAAA".to_vec(), b"BBBB".to_vec(), b"CCCC".to_vec()]
        );
    }
}
