//! The picture an embedded OLE object (an Excel sheet, a Word document, an
//! equation) shows when it is not being edited.
//!
//! Visio keeps such an object as a Compound File Binary part. Its picture is
//! stored beside the object's own data: in the presentation streams
//! `\x02OlePres000`, `\x02OlePres001`, … (MS-OLEDS 2.3.4,
//! OLEPresentationStream) as a Windows metafile, an enhanced metafile or a
//! device-independent bitmap, or in Excel's `\x03EPRINT` stream as an
//! enhanced metafile. Nothing else of the object is read, and it is never
//! run.

use std::io::{Cursor, Read};

use cfb::CompoundFile;

/// The first bytes of every Compound File Binary file.
pub(super) const SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Streams of one object that are looked at, and entries walked to find them.
const MAX_ENTRIES: usize = 4_096;
const MAX_PRESENTATIONS: usize = 16;

/// Clipboard formats of a presentation stream.
const CF_METAFILEPICT: u32 = 3;
const CF_DIB: u32 = 8;
const CF_ENHMETAFILE: u32 = 14;

/// A preview picture: metafile bytes for the metafile converter, or a
/// bitmap file.
#[derive(Debug, PartialEq)]
pub(super) enum Preview {
    Metafile(Vec<u8>),
    Bitmap(Vec<u8>),
}

/// The preview picture of the OLE object in `bytes`, or why there is none.
pub(super) fn preview(bytes: &[u8]) -> Result<Preview, String> {
    let mut compound = CompoundFile::open(Cursor::new(bytes))
        .map_err(|_| "an embedded object whose compound file cannot be read".to_owned())?;
    let mut names: Vec<String> = compound
        .walk()
        .take(MAX_ENTRIES)
        .filter(|entry| entry.is_stream())
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .filter(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            name.starts_with("\u{2}OlePres") || name == "\u{3}EPRINT"
        })
        .collect();
    // Top-level streams first, then the presentation streams in order.
    names.sort_by_key(|path| (path.matches('/').count(), path.clone()));
    for path in names.into_iter().take(MAX_PRESENTATIONS) {
        let mut data = Vec::new();
        let Ok(mut stream) = compound.open_stream(&path) else {
            continue;
        };
        if stream.read_to_end(&mut data).is_err() {
            continue;
        }
        let found = if path.ends_with("\u{3}EPRINT") {
            is_emf(&data).then_some(Preview::Metafile(data))
        } else {
            presentation(&data)
        };
        if let Some(found) = found {
            return Ok(found);
        }
    }
    Err("an embedded object without a preview picture that can be drawn".into())
}

/// The picture of one OLEPresentationStream: its clipboard format, a target
/// device that is skipped, seven fields that are not needed and the data.
fn presentation(data: &[u8]) -> Option<Preview> {
    let word = |at: usize| {
        data.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let format = match word(0)? {
        0xFFFF_FFFF | 0xFFFF_FFFE => word(4)?,
        // No format, or one registered by name: not a picture.
        _ => return None,
    };
    let device = word(8)? as usize;
    if device < 4 {
        return None;
    }
    let header = 8usize.checked_add(device)?.checked_add(7 * 4)?;
    let size = word(header - 4)? as usize;
    let body = data.get(header..)?;
    let body = &body[..size.min(body.len())];
    match format {
        CF_DIB => dib_to_bmp(body).map(Preview::Bitmap),
        CF_METAFILEPICT | CF_ENHMETAFILE => metafile_in(body).map(Preview::Metafile),
        _ => None,
    }
}

/// The metafile in a presentation's data: at its start, or after the few
/// bytes of a metafile picture header some writers put first.
fn metafile_in(body: &[u8]) -> Option<Vec<u8>> {
    (0..=body.len().min(64))
        .map(|skip| &body[skip..])
        .find(|rest| is_emf(rest) || is_wmf(rest))
        .map(<[u8]>::to_vec)
}

fn is_emf(bytes: &[u8]) -> bool {
    bytes.len() >= 88 && bytes[0..4] == [1, 0, 0, 0] && &bytes[40..44] == b" EMF"
}

fn is_wmf(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A])
        || (bytes.len() >= 18
            && matches!(bytes[0..2], [1, 0] | [2, 0])
            && bytes[2..4] == [9, 0]
            && matches!(bytes[4..6], [0, 3] | [0, 1]))
}

/// A bitmap file around a device-independent bitmap: the 14-byte file
/// header, whose pixel offset follows the info header, its color masks and
/// its palette.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| {
        dib.get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let header = word(0)? as usize;
    if !matches!(header, 12 | 40 | 52 | 56 | 108 | 124) || dib.len() < header {
        return None;
    }
    let (bit_count, compression, colors_used) = if header == 12 {
        (u16::from_le_bytes([dib[10], dib[11]]) as u32, 0, 0)
    } else {
        (
            u16::from_le_bytes([dib[14], dib[15]]) as u32,
            word(16)?,
            word(32)?,
        )
    };
    let entry = if header == 12 { 3 } else { 4 };
    let palette = if colors_used > 0 {
        colors_used.min(256) as usize
    } else if bit_count <= 8 {
        1 << bit_count
    } else {
        0
    } * entry;
    let masks = if header == 40 && matches!(compression, 3 | 6) {
        if compression == 6 { 16 } else { 12 }
    } else {
        0
    };
    let offset = 14 + header + masks + palette;
    let total = 14 + dib.len();
    if offset > total || total > u32::MAX as usize {
        return None;
    }
    let mut file = Vec::with_capacity(total);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&(total as u32).to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&(offset as u32).to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use cfb::CompoundFile;

    use super::{Preview, SIGNATURE, preview};

    fn compound(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut file = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        for (name, data) in streams {
            file.create_stream(name).unwrap().write_all(data).unwrap();
        }
        file.flush().unwrap();
        file.into_inner().into_inner()
    }

    /// An OLEPresentationStream of `format` around `data`, with an empty
    /// target device.
    fn presentation(format: u32, data: &[u8]) -> Vec<u8> {
        let mut stream = Vec::new();
        for word in [0xFFFF_FFFF, format, 4, 1, 0xFFFF_FFFF, 2, 0, 100, 50] {
            stream.extend_from_slice(&u32::to_le_bytes(word));
        }
        stream.extend_from_slice(&(data.len() as u32).to_le_bytes());
        stream.extend_from_slice(data);
        stream
    }

    #[test]
    fn previews_come_from_presentation_streams() {
        // A 1 x 1 24-bit bitmap.
        let mut dib = Vec::new();
        for word in [40u32, 1, 1] {
            dib.extend_from_slice(&word.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        dib.extend_from_slice(&[0, 0, 255, 0]);
        let file = compound(&[
            ("\u{1}Ole", vec![1, 0, 0, 2]),
            ("\u{2}OlePres000", presentation(8, &dib)),
        ]);
        assert!(file.starts_with(&SIGNATURE));
        let Preview::Bitmap(bitmap) = preview(&file).unwrap() else {
            panic!("expected a bitmap");
        };
        assert!(bitmap.starts_with(b"BM"));
        assert_eq!(u32::from_le_bytes(bitmap[10..14].try_into().unwrap()), 54);
        assert_eq!(bitmap.len(), 14 + dib.len());

        // A metafile picture, behind the few header bytes some writers add.
        let wmf = [
            1u8, 0, 9, 0, 0, 3, 12, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0,
        ];
        let mut data = vec![8, 0, 100, 0, 50, 0, 0, 0];
        data.extend_from_slice(&wmf);
        let file = compound(&[("\u{2}OlePres000", presentation(3, &data))]);
        assert_eq!(preview(&file).unwrap(), Preview::Metafile(wmf.to_vec()));

        // An object with nothing to show is reported.
        let file = compound(&[("\u{1}Ole", vec![1, 0, 0, 2]), ("Workbook", vec![0; 64])]);
        assert!(preview(&file).unwrap_err().contains("without a preview"));
        assert!(preview(b"not a compound file").is_err());
    }
}
