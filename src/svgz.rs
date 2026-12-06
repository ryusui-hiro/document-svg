//! Gzip-compressed SVG (`.svgz`).
//!
//! An SVGZ file is an SVG file run through gzip and nothing else, so the two
//! convert into each other without loss. Path-heavy pages such as traced
//! raster images shrink to about a third.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;

use crate::error::{Error, Result};

/// Whether `bytes` start like a gzip stream rather than like SVG text.
pub fn is_compressed(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// A writer that gzips what it is given into `output`. Call `finish` on it.
///
/// The header carries no file name and no timestamp, so the same SVG always
/// compresses to the same bytes.
pub(crate) fn encoder<W: Write>(output: W) -> GzEncoder<W> {
    GzEncoder::new(output, Compression::best())
}

/// Compress SVG text to SVGZ.
pub fn compress(svg: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = encoder(Vec::with_capacity(svg.len() / 3 + 64));
    encoder.write_all(svg)?;
    Ok(encoder.finish()?)
}

/// Expand SVGZ to the SVG text it was made from.
///
/// Fails rather than returning a partial document when the expanded text
/// would be longer than `max_bytes`: a small gzip file can expand to an
/// arbitrarily large one.
pub fn decompress(svgz: &[u8], max_bytes: u64) -> Result<Vec<u8>> {
    let mut decoder = MultiGzDecoder::new(svgz);
    let mut svg = Vec::new();
    Read::take(&mut decoder, max_bytes.saturating_add(1))
        .read_to_end(&mut svg)
        .map_err(|error| Error::InvalidInput(format!("SVGZ input is not valid gzip: {error}")))?;
    if svg.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "decompressed SVGZ input exceeds maximum bytes ({max_bytes})"
        )));
    }
    Ok(svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><path d="m0 0h4v4z"/></svg>"#;

    #[test]
    fn compressing_then_expanding_returns_the_same_bytes() {
        let packed = compress(SVG).unwrap();
        assert!(is_compressed(&packed));
        assert!(!is_compressed(SVG));
        assert_eq!(decompress(&packed, 1024).unwrap(), SVG);
    }

    #[test]
    fn the_same_svg_always_compresses_to_the_same_bytes() {
        assert_eq!(compress(SVG).unwrap(), compress(SVG).unwrap());
    }

    #[test]
    fn expansion_stops_at_the_limit() {
        let packed = compress(&vec![b' '; 4096]).unwrap();
        assert!(packed.len() < 200);
        assert!(matches!(
            decompress(&packed, 1000),
            Err(Error::LimitExceeded(_))
        ));
    }

    #[test]
    fn text_that_is_not_gzip_is_rejected() {
        assert!(matches!(decompress(SVG, 1024), Err(Error::InvalidInput(_))));
    }
}
