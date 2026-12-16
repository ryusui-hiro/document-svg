//! Helpers for images and links that HTML-like documents embed, shared by
//! the HTML, EPUB, ODF, RTF, FB2 and HWPX readers and by the e-mail readers.
//!
//! Nothing here parses e-mail, so the readers that only need an image's size
//! or a resolved link do not depend on the `mail` feature.

use std::io::Cursor;

use url::Url;

/// Largest embedded image whose header is read to find its size.
pub(crate) const MAX_CID_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_MIME_URI_BYTES: usize = 8 * 1024;

/// Width and height of a PNG or JPEG image, read from its header within
/// [`MAX_CID_IMAGE_BYTES`]; `None` for other types or unreadable data.
pub(crate) fn image_dimensions(bytes: &[u8], mime: &str) -> Option<(u32, u32)> {
    match mime {
        "image/png" => {
            let mut decoder = png::Decoder::new(Cursor::new(bytes));
            decoder.set_limits(png::Limits {
                bytes: MAX_CID_IMAGE_BYTES,
            });
            let reader = decoder.read_info().ok()?;
            Some((reader.info().width, reader.info().height))
        }
        "image/jpeg" => {
            let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
            decoder.set_max_decoding_buffer_size(MAX_CID_IMAGE_BYTES);
            decoder.read_info().ok()?;
            let info = decoder.info()?;
            Some((u32::from(info.width), u32::from(info.height)))
        }
        _ => None,
    }
}

/// `reference` resolved against `base`, when both and the result are short
/// enough to keep.
pub(crate) fn resolve_mime_uri(base: &str, reference: &str) -> Option<String> {
    let base = base.trim();
    let reference = reference.trim();
    if base.is_empty()
        || base.len() > MAX_MIME_URI_BYTES
        || reference.is_empty()
        || reference.len() > MAX_MIME_URI_BYTES
    {
        return None;
    }
    Url::parse(base)
        .ok()?
        .join(reference)
        .ok()
        .filter(|url| url.as_str().len() <= MAX_MIME_URI_BYTES)
        .map(|url| url.to_string())
}
