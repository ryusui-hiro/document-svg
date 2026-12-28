//! Images drawn by `Do` and by inline images (`BI`, `ID`, `EI`): decoding
//! the samples of each filter and colour space, JPX images with their
//! soft masks, image masks and soft masks, and the image node itself.

use base64::Engine;
#[cfg(not(target_arch = "wasm32"))]
use jpeg2k::{ColorSpace as Jpeg2000ColorSpace, Image as Jpeg2000Image};
use lopdf::{Object, Stream};

use crate::error::{Error, Result};
use crate::ir::{Node, Paint, SourceMeta, compose};
use crate::jpeg2000::{jpx_media_type, parse_jpx_header};
use crate::pdf::codec::{
    ccitt_spec_from_stream, color_key_alpha, decode_jbig2_image, decode_pdf_jpeg_content,
    decode_soft_mask_content, image_codec_content, image_rendering_hint,
};
use crate::pdf::color::{
    components_to_rgb, expand_single_ink_tints, pdf_color_component_count, rgb_to_bytes,
};
use crate::pdf::content::decoded_content;
use crate::pdf::image::{
    MAX_PDF_IMAGE_PADDING_BYTES, cmyk_samples_to_rgb, decode_stencil_image, image_sample_bytes,
    normalize_image_samples, resample_image_with_alpha, unblend_jpx_matte_samples,
    unpremultiply_matte,
};
use crate::pdf::{
    Interpreter, JpxSampleLayout, MAX_PDF_JPX_DECODED_SAMPLE_BYTES, MAX_PDF_JPX_PIXELS,
    MAX_PDF_JPX_PNG_BYTES, numbers, object_bytes, rectangle_path,
};

/// Whether a JPEG holds red, green and blue as they are instead of brightness
/// and colour difference: its components are then named `R`, `G` and `B`, and
/// no Adobe or JFIF marker says otherwise. Not every renderer knows this.
fn jpeg_is_stored_as_rgb(data: &[u8]) -> bool {
    let mut position = 2;
    while let Some([0xFF, marker, high, low, rest @ ..]) = data.get(position..) {
        match marker {
            0xE0 | 0xEE => return false,
            0xC0..=0xC2 => {
                return matches!(rest, [_, _, _, _, _, 3, b'R', _, _, b'G', _, _, b'B', ..]);
            }
            0xDA | 0xD9 => return false,
            _ => position += 2 + usize::from(u16::from_be_bytes([*high, *low])),
        }
    }
    false
}

/// Gray pixels, with alpha or without, as coloured ones.
fn gray_to_rgb(color_type: png::ColorType, pixels: &[u8]) -> Option<(png::ColorType, Vec<u8>)> {
    match color_type {
        png::ColorType::Grayscale => Some((
            png::ColorType::Rgb,
            pixels.iter().flat_map(|gray| [*gray; 3]).collect(),
        )),
        png::ColorType::GrayscaleAlpha => Some((
            png::ColorType::Rgba,
            pixels
                .chunks_exact(2)
                .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
                .collect(),
        )),
        _ => None,
    }
}

impl Interpreter<'_, '_> {
    /// Draw one image XObject or inline image.
    ///
    /// A single unusable image must not abort a document that is otherwise
    /// renderable, so decoding problems are recorded as page warnings and the
    /// image is skipped. See [`Self::draw_image_inner`] for the decode itself.
    pub(in crate::pdf) fn draw_image(&mut self, stream: &Stream, name: &[u8]) -> Result<()> {
        if self.marked_content_hidden {
            return Ok(());
        }
        match self.draw_image_inner(stream, name) {
            Ok(()) => Ok(()),
            // Every failure below is local to this image's bytes: the stream is
            // already in memory, so nothing here indicates a corrupt document
            // or an exhausted process. Propagating would discard every other
            // page, which is worse than a page that is missing one image.
            Err(error @ (Error::LimitExceeded(_) | Error::InvalidInput(_) | Error::Pdf(_))) => {
                self.page.warn(format!(
                    "PDF image {} was skipped: {error}",
                    String::from_utf8_lossy(name)
                ));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn draw_image_inner(&mut self, stream: &Stream, name: &[u8]) -> Result<()> {
        let width = stream
            .dict
            .get(b"Width")
            .and_then(Object::as_i64)
            .unwrap_or(1)
            .max(1) as usize;
        let height = stream
            .dict
            .get(b"Height")
            .and_then(Object::as_i64)
            .unwrap_or(1)
            .max(1) as usize;
        let pixel_count = width.checked_mul(height).ok_or_else(|| {
            Error::LimitExceeded(format!(
                "PDF image {} dimensions overflow",
                String::from_utf8_lossy(name)
            ))
        })?;
        // Budget the samples this image actually expands to rather than
        // assuming RGBA. A 600 DPI bilevel scan is one byte per pixel once
        // unpacked, so charging it four would reject ordinary scanned pages.
        let bytes_per_pixel = self.image_expansion_bytes_per_pixel(stream);
        let expanded_bytes = pixel_count.checked_mul(bytes_per_pixel).ok_or_else(|| {
            Error::LimitExceeded(format!(
                "PDF image {} dimensions overflow",
                String::from_utf8_lossy(name)
            ))
        })?;
        if width > u32::MAX as usize
            || height > u32::MAX as usize
            || expanded_bytes > self.content_limit
        {
            return Err(Error::LimitExceeded(format!(
                "PDF image {} expands to {}x{} pixels at {} byte(s) per pixel; limit is {} bytes",
                String::from_utf8_lossy(name),
                width,
                height,
                bytes_per_pixel,
                self.content_limit
            )));
        }
        let filters = stream.filters().unwrap_or_default();
        let interpolate = stream
            .dict
            .get(b"Interpolate")
            .and_then(Object::as_bool)
            .unwrap_or(false);
        let has_dct = filters.iter().any(|filter| *filter == b"DCTDecode");
        let has_jpx = filters.iter().any(|filter| *filter == b"JPXDecode");
        let jpeg_color_space = stream
            .dict
            .get(b"ColorSpace")
            .ok()
            .map(|object| self.resolve_color_space_object(object));
        let jpeg_passthrough = has_dct
            && stream.dict.get(b"SMask").is_err()
            && stream.dict.get(b"Decode").is_err()
            && self.state.transfer.is_none()
            && !jpeg_is_stored_as_rgb(&image_codec_content(stream, self.content_limit)?)
            && jpeg_color_space.as_ref().is_none_or(|color_space| {
                matches!(
                    color_space,
                    Object::Name(value)
                        if value == b"DeviceGray"
                            || value == b"G"
                            || value == b"DeviceRGB"
                            || value == b"RGB"
                )
            });
        let is_mask = stream
            .dict
            .get(b"ImageMask")
            .and_then(Object::as_bool)
            .unwrap_or(false);
        let mut painted_through = false;
        let (mime, bytes) = if jpeg_passthrough {
            (
                "image/jpeg",
                image_codec_content(stream, self.content_limit)?,
            )
        } else if has_jpx {
            let jpx_bytes = image_codec_content(stream, self.content_limit)?;
            if let Some(png_bytes) = self.decode_jpx_pdf_image(
                stream,
                name,
                width,
                height,
                &jpx_bytes,
                jpeg_color_space.as_ref(),
            )? {
                ("image/png", png_bytes)
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                self.page.warn(format!(
                    "PDF JPX image {} has color, mask, or alpha features that could not be safely normalized; its original JPX data was embedded, so PDF-level masks may not be preserved and a JPX-capable viewer may be required",
                    String::from_utf8_lossy(name)
                ));
                #[cfg(target_arch = "wasm32")]
                self.page.warn(format!(
                    "PDF JPX image {} could not be decoded in the browser build; its original JPEG 2000 data was embedded, so image display and PDF-level masks may not be preserved",
                    String::from_utf8_lossy(name)
                ));
                (jpx_media_type(&jpx_bytes), jpx_bytes)
            }
        } else {
            let ccitt = filters.iter().any(|filter| *filter == b"CCITTFaxDecode");
            let jbig2 = filters.iter().any(|filter| *filter == b"JBIG2Decode");
            let pixels = if jbig2 {
                // JBIG2 is how most scanners compress bilevel pages. A stream
                // that does not decode is one skipped image, not a failed
                // document.
                let Some(pixels) =
                    decode_jbig2_image(self.document, stream, width, height, self.content_limit)
                else {
                    self.page.warn(format!(
                        "PDF JBIG2 image {} could not be decoded and was skipped",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok(());
                };
                pixels
            } else if has_dct {
                decode_pdf_jpeg_content(stream, width, height, self.content_limit)?
            } else if ccitt {
                ccitt_spec_from_stream(stream, width, height)
                    .decode_ccitt(&image_codec_content(stream, self.content_limit)?)
                    .ok_or_else(|| {
                        Error::InvalidInput(format!(
                            "PDF CCITT image {} could not be decoded",
                            String::from_utf8_lossy(name)
                        ))
                    })?
            } else {
                decoded_content(stream, self.content_limit)?
            };
            let bits = if ccitt || jbig2 || has_dct {
                8
            } else {
                stream
                    .dict
                    .get(b"BitsPerComponent")
                    .and_then(Object::as_i64)
                    .unwrap_or_else(|_| {
                        if stream
                            .dict
                            .get(b"ImageMask")
                            .and_then(Object::as_bool)
                            .unwrap_or(false)
                        {
                            1
                        } else {
                            8
                        }
                    })
            };
            if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
                self.page.warn(format!(
                    "PDF image {} uses {bits}-bit samples and was skipped",
                    String::from_utf8_lossy(name)
                ));
                return Ok(());
            }
            let image_mask = stream
                .dict
                .get(b"ImageMask")
                .and_then(Object::as_bool)
                .unwrap_or(false);
            let (mut color_type, mut output_pixels, width, height) = if image_mask {
                // A solid colour goes into the picture itself. A pattern or
                // gradient is painted through it, which is then white.
                let fill = self.shown_fill();
                let solid = matches!(fill, Paint::Solid { .. } | Paint::None);
                painted_through = !solid;
                let paint = if solid { fill } else { Paint::solid("#FFFFFF") };
                let Some(decoded) =
                    decode_stencil_image(stream, &pixels, width, height, bits as usize, &paint)
                else {
                    self.page.warn(format!(
                        "PDF stencil image {} has invalid packed samples and was skipped",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok(());
                };
                (png::ColorType::Rgba, decoded, width, height)
            } else {
                let color_space = stream
                    .dict
                    .get(b"ColorSpace")
                    .ok()
                    .map(|object| self.resolve_color_space_object(object));
                let components = pdf_color_component_count(self.document, color_space.as_ref());
                if image_sample_bytes(width, height, bits as usize, components).is_some_and(
                    |needed| {
                        pixels.len() < needed
                            && needed - pixels.len() <= MAX_PDF_IMAGE_PADDING_BYTES
                    },
                ) {
                    self.page.warn(format!(
                        "PDF image {} has less data than its size needs; the missing samples were padded as poppler pads them",
                        String::from_utf8_lossy(name)
                    ));
                }
                let Some(pixels) = normalize_image_samples(
                    stream,
                    &pixels,
                    width,
                    height,
                    bits as usize,
                    components,
                    color_space.as_ref(),
                ) else {
                    self.page.warn(format!(
                        "PDF image {} has invalid packed samples and was skipped",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok(());
                };
                self.decode_image_samples(stream, pixels, width, height, name)?
            };
            if let Some(transfer) = &self.state.transfer
                && !image_mask
            {
                if !transfer.keeps_gray()
                    && let Some((colored, pixels)) = gray_to_rgb(color_type, &output_pixels)
                {
                    (color_type, output_pixels) = (colored, pixels);
                }
                transfer.apply(&mut output_pixels, color_type.samples());
            }
            if has_dct
                && width <= u16::MAX as usize
                && height <= u16::MAX as usize
                && matches!(color_type, png::ColorType::Grayscale | png::ColorType::Rgb)
            {
                let mut encoded = Vec::new();
                let jpeg_color_type = if color_type == png::ColorType::Grayscale {
                    jpeg_encoder::ColorType::Luma
                } else {
                    jpeg_encoder::ColorType::Rgb
                };
                jpeg_encoder::Encoder::new(&mut encoded, 92)
                    .encode(&output_pixels, width as u16, height as u16, jpeg_color_type)
                    .map_err(|error| {
                        Error::InvalidInput(format!("cannot encode normalized PDF JPEG: {error}"))
                    })?;
                ("image/jpeg", encoded)
            } else {
                let mut encoded = Vec::new();
                {
                    let mut encoder = png::Encoder::new(&mut encoded, width as u32, height as u32);
                    encoder.set_color(color_type);
                    encoder.set_depth(png::BitDepth::Eight);
                    let mut writer = encoder.write_header().map_err(|error| {
                        Error::InvalidInput(format!("cannot encode PDF image as PNG: {error}"))
                    })?;
                    writer.write_image_data(&output_pixels).map_err(|error| {
                        Error::InvalidInput(format!("cannot encode PDF image data: {error}"))
                    })?;
                }
                ("image/png", encoded)
            }
        };
        self.node_counter += 1;
        let image_flip = [1.0, 0.0, 0.0, -1.0, 0.0, 1.0];
        let placement = compose(self.page_matrix, compose(self.state.ctm, image_flip));
        let id = format!("pdf-image-{}-{}", self.page.number, self.node_counter);
        let href = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        // The soft mask of an image takes the place of the current one
        // (ISO 32000-1 8.9.5.1, Table 89).
        let has_soft_mask = !is_mask && stream.dict.get(b"SMask").is_ok();
        let mask_id = if has_soft_mask {
            None
        } else {
            self.state.mask_id.clone()
        };
        let meta = SourceMeta {
            kind: "image".into(),
            source_id: format!(
                "page:{}:xobject:{}",
                self.page.number,
                String::from_utf8_lossy(name)
            ),
            blend_mode: self.state.blend_mode.clone(),
            mask_id: mask_id.unwrap_or_default(),
            alpha_is_shape: self.state.alpha_is_shape,
            image_rendering: image_rendering_hint(interpolate, width, height, placement),
            ..SourceMeta::default()
        };
        let picture = Node::Image {
            id: id.clone(),
            href,
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            transform: placement,
            // The colour of a mask carries the opacity already.
            opacity: if is_mask { 1.0 } else { self.state.fill_alpha },
            clip_id: if painted_through {
                None
            } else {
                self.state.clip_id.clone()
            },
            meta: if painted_through {
                SourceMeta {
                    image_rendering: meta.image_rendering.clone(),
                    ..SourceMeta::default()
                }
            } else {
                meta.clone()
            },
        };
        if painted_through {
            self.paint_through_stencil(id, picture, meta);
        } else {
            self.page.nodes.push(picture);
        }
        Ok(())
    }

    /// Paints the current pattern or gradient where a stencil is open. The
    /// stencil is a white picture that becomes an SVG mask.
    fn paint_through_stencil(&mut self, id: String, stencil: Node, meta: SourceMeta) {
        self.mask_counter += 1;
        let stencil_id = format!("pdf-stencil-{}-{}", self.page.number, self.mask_counter);
        self.page.masks.push(crate::ir::MaskDefinition {
            id: stencil_id.clone(),
            mask_type: "luminance".into(),
            nodes: vec![stencil],
            transfer_values: Vec::new(),
        });
        let pattern_clip = self.selected_pattern_clip(true, false);
        let clip_id = self.install_pattern_bbox_clip(pattern_clip);
        let area = Node::Path {
            id: format!("{id}-paint"),
            d: rectangle_path(0.0, 0.0, 1.0, 1.0),
            fill_rule: "nonzero".into(),
            fill: self.shown_fill(),
            stroke: crate::ir::Stroke::default(),
            transform: compose(self.page_matrix, self.state.ctm),
            clip_id,
            meta: SourceMeta {
                mask_id: stencil_id,
                ..SourceMeta::default()
            },
        };
        // The current soft mask, if any, goes around the stencil.
        self.page.nodes.push(Node::Group {
            id,
            nodes: vec![area],
            transform: crate::ir::IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta,
        });
    }

    fn decode_jpx_pdf_image(
        &mut self,
        stream: &Stream,
        name: &[u8],
        width: usize,
        height: usize,
        encoded: &[u8],
        color_space: Option<&Object>,
    ) -> Result<Option<Vec<u8>>> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (stream, name, width, height, encoded, color_space);
            // The OpenJPEG Rust port links its internal C allocator functions
            // through the `env` import module and is not browser-WASM safe.
            // Keep the validated codestream as a warned SVG image fallback.
            Ok(None)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let smask_in_data = stream
                .dict
                .get(b"SMaskInData")
                .and_then(Object::as_i64)
                .unwrap_or(0);
            let has_external_soft_mask = stream.dict.get(b"SMask").is_ok();
            if stream
            .dict
            .get(b"ImageMask")
            .and_then(Object::as_bool)
            .unwrap_or(false)
            || stream.dict.get(b"Mask").is_ok()
            // Mode 2 stores colors preblended against a matte. It is decoded
            // only for directly-supported gray/RGB color spaces with a valid
            // Matte array below; all other combinations remain on the warned
            // JPEG 2000 fallback path.
            || !(0..=2).contains(&smask_in_data)
            // PDF 32000 requires an external SMask to be absent whenever
            // SMaskInData is nonzero. Separate soft masks are composited below
            // only when they are simple, bounded DeviceGray image streams.
            || (has_external_soft_mask
                && (smask_in_data != 0
                    || self
                        .jpx_external_soft_mask_dimensions(stream, width, height)
                        .is_none()))
            {
                return Ok(None);
            }
            if encoded.len() > self.content_limit {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX image stream exceeds {} bytes",
                    self.content_limit
                )));
            }
            let header = parse_jpx_header(encoded)?;
            let declared_width = u32::try_from(width)
                .map_err(|_| Error::LimitExceeded("PDF JPX width exceeds 32-bit range".into()))?;
            let declared_height = u32::try_from(height)
                .map_err(|_| Error::LimitExceeded("PDF JPX height exceeds 32-bit range".into()))?;
            if header.width != declared_width || header.height != declared_height {
                return Err(Error::InvalidInput(format!(
                    "PDF JPX image is {}x{}; image dictionary declares {}x{}",
                    header.width, header.height, width, height
                )));
            }
            let pixel_count = width
                .checked_mul(height)
                .ok_or_else(|| Error::LimitExceeded("PDF JPX pixel count overflowed".into()))?;
            if pixel_count > MAX_PDF_JPX_PIXELS {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX image contains {pixel_count} pixels; maximum is {MAX_PDF_JPX_PIXELS}"
                )));
            }
            let component_count = header.components.len();
            let expected_components = match color_space {
                Some(Object::Name(value)) if value == b"DeviceGray" || value == b"G" => Some(1),
                Some(Object::Name(value)) if value == b"DeviceRGB" || value == b"RGB" => Some(3),
                Some(Object::Array(values)) => {
                    match values.first().and_then(|value| value.as_name().ok()) {
                        Some(b"CalGray") => Some(1),
                        Some(b"CalRGB") => Some(3),
                        _ => return Ok(None),
                    }
                }
                None => None,
                _ => return Ok(None),
            };
            if !matches!(component_count, 1..=4) {
                return Ok(None);
            }
            if let Some(expected_components) = expected_components
                && (if smask_in_data != 0 {
                    component_count != expected_components + 1
                } else {
                    component_count != expected_components
                        && component_count != expected_components + 1
                })
            {
                return Err(Error::InvalidInput(format!(
                    "PDF JPX has {component_count} components, inconsistent with its color space and embedded mask"
                )));
            }
            let bits = header.components[0].precision;
            if !matches!(bits, 1..=16)
                || header.components.iter().any(|component| {
                    component.precision != bits
                        || component.signed
                        || component.width != declared_width
                        || component.height != declared_height
                })
            {
                return Ok(None);
            }
            let decoded_sample_bytes = pixel_count
                .checked_mul(component_count)
                .and_then(|value| value.checked_mul(std::mem::size_of::<i32>()))
                .ok_or_else(|| {
                    Error::LimitExceeded("PDF JPX decoded sample size overflowed".into())
                })?;
            if decoded_sample_bytes > self.content_limit.min(MAX_PDF_JPX_DECODED_SAMPLE_BYTES) {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX image needs {decoded_sample_bytes} decoded sample bytes; limit is {}",
                    self.content_limit.min(MAX_PDF_JPX_DECODED_SAMPLE_BYTES)
                )));
            }

            let image = match Jpeg2000Image::from_bytes(encoded) {
                Ok(image) => image,
                Err(_) => return Ok(None),
            };
            if image.width() as usize != width
                || image.height() as usize != height
                || image.components().len() != component_count
            {
                return Err(Error::InvalidInput(
                    "PDF JPX decoder dimensions/components do not match the validated header"
                        .into(),
                ));
            }
            let alpha_components = image
                .components()
                .iter()
                .enumerate()
                .filter_map(|(index, component)| component.is_alpha().then_some(index))
                .collect::<Vec<_>>();
            let alpha_component = match (smask_in_data, alpha_components.as_slice()) {
                (1 | 2, [index]) => Some(*index),
                (1 | 2, []) => match expected_components {
                    Some(color_components) if component_count == color_components + 1 => {
                        Some(component_count - 1)
                    }
                    None if matches!(component_count, 2 | 4) => Some(component_count - 1),
                    _ => return Ok(None),
                },
                (1 | 2, _) => return Ok(None),
                // A JPX alpha channel is ignored by default. This is also how a
                // PDF explicitly sets /SMaskInData to 0.
                (0, []) => match expected_components {
                    Some(color_components) if component_count == color_components + 1 => {
                        Some(component_count - 1)
                    }
                    _ => None,
                },
                (0, [index]) => Some(*index),
                _ => return Ok(None),
            };
            let color_component_indices = (0..component_count)
                .filter(|index| Some(*index) != alpha_component)
                .collect::<Vec<_>>();
            let color_component_count = color_component_indices.len();
            if !matches!(color_component_count, 1 | 3)
                || expected_components.is_some_and(|expected| expected != color_component_count)
            {
                return Ok(None);
            }
            let colorspace_supported = matches!(
                (color_component_count, image.color_space()),
                (
                    1,
                    Jpeg2000ColorSpace::Gray
                        | Jpeg2000ColorSpace::Unknown
                        | Jpeg2000ColorSpace::Unspecified,
                ) | (
                    3,
                    Jpeg2000ColorSpace::SRGB
                        | Jpeg2000ColorSpace::Unknown
                        | Jpeg2000ColorSpace::Unspecified,
                )
            );
            if !colorspace_supported
                || image
                    .components()
                    .iter()
                    .enumerate()
                    .any(|(index, component)| {
                        (component.is_alpha() && Some(index) != alpha_component)
                            || component.is_signed()
                            || component.precision() != u32::from(bits)
                            || component.width() as usize != width
                            || component.height() as usize != height
                    })
            {
                return Ok(None);
            }

            let matte_components = if smask_in_data == 2 {
                let matte_color_space_supported = match color_space {
                    Some(Object::Name(value))
                        if (value == b"DeviceGray" || value == b"G")
                            && color_component_count == 1 =>
                    {
                        true
                    }
                    Some(Object::Name(value))
                        if (value == b"DeviceRGB" || value == b"RGB")
                            && color_component_count == 3 =>
                    {
                        true
                    }
                    Some(Object::Array(values)) => {
                        match values.first().and_then(|value| value.as_name().ok()) {
                            Some(b"CalGray") => color_component_count == 1,
                            Some(b"CalRGB") => color_component_count == 3,
                            _ => false,
                        }
                    }
                    None => matches!(
                        (color_component_count, image.color_space()),
                        (1, Jpeg2000ColorSpace::Gray) | (3, Jpeg2000ColorSpace::SRGB)
                    ),
                    _ => false,
                };
                if !matte_color_space_supported {
                    return Ok(None);
                }
                let Some((_, matte_object)) = stream
                    .dict
                    .get(b"Matte")
                    .ok()
                    .and_then(|object| self.document.dereference(object).ok())
                else {
                    return Ok(None);
                };
                let Ok(matte_values) = matte_object.as_array() else {
                    return Ok(None);
                };
                if matte_values.len() != color_component_count {
                    return Ok(None);
                }
                let matte = numbers(matte_values, color_component_count);
                if matte.len() != color_component_count
                    || matte
                        .iter()
                        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
                {
                    return Ok(None);
                }
                Some(matte)
            } else {
                None
            };

            let bits = usize::from(bits);
            let row_bits = width
                .checked_mul(color_component_count)
                .and_then(|value| value.checked_mul(bits))
                .ok_or_else(|| Error::LimitExceeded("PDF JPX row size overflowed".into()))?;
            let row_bytes = row_bits.div_ceil(8);
            let packed_bytes = row_bytes.checked_mul(height).ok_or_else(|| {
                Error::LimitExceeded("PDF JPX sample buffer size overflowed".into())
            })?;
            if packed_bytes > self.content_limit.min(MAX_PDF_JPX_DECODED_SAMPLE_BYTES) {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX packed samples need {packed_bytes} bytes; limit is {}",
                    self.content_limit.min(MAX_PDF_JPX_DECODED_SAMPLE_BYTES)
                )));
            }
            let mut packed = vec![0u8; packed_bytes];
            let maximum_sample = (1u32 << bits) - 1;
            let component_samples = image
                .components()
                .iter()
                .map(|component| component.data())
                .collect::<Vec<_>>();
            let color_samples = color_component_indices
                .iter()
                .map(|index| component_samples[*index])
                .collect::<Vec<_>>();
            if bits == 8 {
                for row in 0..height {
                    for column in 0..width {
                        let pixel = row * width + column;
                        for (component_index, samples) in color_samples.iter().enumerate() {
                            let sample = samples[pixel];
                            if !(0..=maximum_sample as i32).contains(&sample) {
                                return Err(Error::InvalidInput(
                                    "PDF JPX sample is outside its declared precision".into(),
                                ));
                            }
                            packed[row * row_bytes
                                + column * color_component_count
                                + component_index] = sample as u8;
                        }
                    }
                }
            } else if bits == 16 {
                for row in 0..height {
                    for column in 0..width {
                        let pixel = row * width + column;
                        for (component_index, samples) in color_samples.iter().enumerate() {
                            let sample = samples[pixel];
                            if !(0..=maximum_sample as i32).contains(&sample) {
                                return Err(Error::InvalidInput(
                                    "PDF JPX sample is outside its declared precision".into(),
                                ));
                            }
                            let offset = row * row_bytes
                                + (column * color_component_count + component_index) * 2;
                            packed[offset..offset + 2]
                                .copy_from_slice(&(sample as u16).to_be_bytes());
                        }
                    }
                }
            } else {
                for row in 0..height {
                    let row_bit_start = row * row_bytes * 8;
                    for column in 0..width {
                        let pixel = row * width + column;
                        for (component_index, samples) in color_samples.iter().enumerate() {
                            let sample = samples[pixel];
                            if !(0..=maximum_sample as i32).contains(&sample) {
                                return Err(Error::InvalidInput(
                                    "PDF JPX sample is outside its declared precision".into(),
                                ));
                            }
                            let start = row_bit_start
                                + (column * color_component_count + component_index) * bits;
                            for bit in 0..bits {
                                if (sample as u32 >> (bits - bit - 1)) & 1 != 0 {
                                    let target = start + bit;
                                    packed[target / 8] |= 1 << (7 - target % 8);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(matte) = matte_components {
                let alpha_component = alpha_component.ok_or_else(|| {
                    Error::InvalidInput(
                        "PDF JPX SMaskInData=2 image has no opacity component".into(),
                    )
                })?;
                unblend_jpx_matte_samples(
                    &mut packed,
                    JpxSampleLayout {
                        row_bytes,
                        width,
                        height,
                        components: color_component_count,
                        bits,
                    },
                    component_samples[alpha_component],
                    maximum_sample,
                    &matte,
                )?;
            }
            let mut stream_without_decode = stream.clone();
            stream_without_decode.dict.remove(b"Decode");
            let samples = normalize_image_samples(
                &stream_without_decode,
                &packed,
                width,
                height,
                bits,
                color_component_count,
                color_space,
            )
            .ok_or_else(|| Error::InvalidInput("PDF JPX samples cannot be normalized".into()))?;
            let (mut color_type, mut output, final_width, final_height) =
                self.decode_image_samples(&stream_without_decode, samples, width, height, name)?;
            if final_width != width || final_height != height {
                return Err(Error::InvalidInput(
                    "PDF JPX image dimensions changed during sample normalization".into(),
                ));
            }
            if matches!(smask_in_data, 1 | 2) {
                let color_bytes_per_pixel = match color_type {
                    png::ColorType::Grayscale => 1usize,
                    png::ColorType::Rgb => 3usize,
                    _ => return Ok(None),
                };
                let expected_color_bytes = pixel_count
                    .checked_mul(color_bytes_per_pixel)
                    .ok_or_else(|| Error::LimitExceeded("PDF JPX output size overflowed".into()))?;
                if output.len() != expected_color_bytes {
                    return Ok(None);
                }
                let output_bytes_per_pixel = color_bytes_per_pixel + 1;
                let output_bytes = pixel_count
                    .checked_mul(output_bytes_per_pixel)
                    .ok_or_else(|| Error::LimitExceeded("PDF JPX RGBA size overflowed".into()))?;
                if output_bytes > self.content_limit.min(MAX_PDF_JPX_PNG_BYTES) {
                    return Err(Error::LimitExceeded(format!(
                        "PDF JPX image with alpha needs {output_bytes} normalized bytes; limit is {}",
                        self.content_limit.min(MAX_PDF_JPX_PNG_BYTES)
                    )));
                }
                let alpha_samples = component_samples[alpha_component.unwrap()];
                output.resize(output_bytes, 0);
                for pixel in (0..pixel_count).rev() {
                    let source_start = pixel * color_bytes_per_pixel;
                    let target_start = pixel * output_bytes_per_pixel;
                    let alpha = alpha_samples[pixel];
                    if !(0..=maximum_sample as i32).contains(&alpha) {
                        return Err(Error::InvalidInput(
                            "PDF JPX alpha sample is outside its declared precision".into(),
                        ));
                    }
                    output.copy_within(
                        source_start..source_start + color_bytes_per_pixel,
                        target_start,
                    );
                    output[target_start + color_bytes_per_pixel] =
                        ((alpha as u32 * 255 + maximum_sample / 2) / maximum_sample) as u8;
                }
                color_type = if color_type == png::ColorType::Grayscale {
                    png::ColorType::GrayscaleAlpha
                } else {
                    png::ColorType::Rgba
                };
            }
            if output.len() > self.content_limit.min(MAX_PDF_JPX_PNG_BYTES) {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX normalized image exceeds {} bytes",
                    self.content_limit.min(MAX_PDF_JPX_PNG_BYTES)
                )));
            }
            if !matches!(
                color_type,
                png::ColorType::Grayscale
                    | png::ColorType::Rgb
                    | png::ColorType::GrayscaleAlpha
                    | png::ColorType::Rgba
            ) {
                return Ok(None);
            }
            let mut png = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
                encoder.set_color(color_type);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header().map_err(|error| {
                    Error::InvalidInput(format!("cannot encode PDF JPX PNG: {error}"))
                })?;
                writer.write_image_data(&output).map_err(|error| {
                    Error::InvalidInput(format!("cannot encode PDF JPX PNG samples: {error}"))
                })?;
            }
            if png.len() > self.content_limit.min(MAX_PDF_JPX_PNG_BYTES) {
                return Err(Error::LimitExceeded(format!(
                    "PDF JPX PNG exceeds {} bytes",
                    self.content_limit.min(MAX_PDF_JPX_PNG_BYTES)
                )));
            }
            Ok(Some(png))
        }
    }

    fn jpx_external_soft_mask_dimensions(
        &self,
        stream: &Stream,
        image_width: usize,
        image_height: usize,
    ) -> Option<(usize, usize)> {
        let mask_reference = stream.dict.get(b"SMask").ok()?;
        let (_, mask_object) = self.document.dereference(mask_reference).ok()?;
        let mask = mask_object.as_stream().ok()?;
        if mask.dict.get(b"Matte").is_ok()
            || mask.dict.get(b"Mask").is_ok()
            || mask.dict.get(b"SMask").is_ok()
            || mask
                .dict
                .get(b"ImageMask")
                .and_then(Object::as_bool)
                .unwrap_or(false)
        {
            return None;
        }
        let color_space = mask
            .dict
            .get(b"ColorSpace")
            .ok()
            .map(|object| self.resolve_color_space_object(object));
        if !matches!(
            color_space.as_ref(),
            Some(Object::Name(value)) if value == b"DeviceGray" || value == b"G"
        ) {
            return None;
        }
        let mask_bits = mask
            .dict
            .get(b"BitsPerComponent")
            .and_then(Object::as_i64)
            .ok()?;
        if !matches!(mask_bits, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let mask_width =
            usize::try_from(mask.dict.get(b"Width").and_then(Object::as_i64).ok()?).ok()?;
        let mask_height =
            usize::try_from(mask.dict.get(b"Height").and_then(Object::as_i64).ok()?).ok()?;
        if mask_width == 0 || mask_height == 0 {
            return None;
        }
        let mask_pixels = mask_width.checked_mul(mask_height)?;
        let target_width = image_width.max(mask_width);
        let target_height = image_height.max(mask_height);
        let target_pixels = target_width.checked_mul(target_height)?;
        let target_rgba_bytes = target_pixels.checked_mul(4)?;
        if mask_pixels > MAX_PDF_JPX_PIXELS
            || target_pixels > MAX_PDF_JPX_PIXELS
            || target_rgba_bytes > self.content_limit.min(MAX_PDF_JPX_PNG_BYTES)
        {
            return None;
        }
        if mask
            .filters()
            .unwrap_or_default()
            .iter()
            .any(|filter| matches!(*filter, b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode"))
        {
            return None;
        }
        Some((mask_width, mask_height))
    }

    /// Bytes of decoded sample data one pixel of `stream` can occupy.
    ///
    /// This mirrors what [`Self::draw_image_inner`] actually allocates: the
    /// normalized input samples (one byte per colour component) and the encoder
    /// input (grayscale or RGB, plus one alpha byte when a soft mask applies).
    /// Stencil masks are painted straight to RGBA.
    fn image_expansion_bytes_per_pixel(&mut self, stream: &Stream) -> usize {
        if stream
            .dict
            .get(b"ImageMask")
            .and_then(Object::as_bool)
            .unwrap_or(false)
        {
            return 4;
        }
        let color_space = stream
            .dict
            .get(b"ColorSpace")
            .ok()
            .map(|object| self.resolve_color_space_object(object));
        let input_components = pdf_color_component_count(self.document, color_space.as_ref());
        // Indexed, Separation and DeviceN all widen to RGB on output even
        // though they carry fewer input components; only the gray spaces stay
        // at one byte.
        let output_components: usize = match color_space.as_ref() {
            Some(Object::Name(value)) if value == b"DeviceGray" || value == b"G" => 1,
            Some(Object::Array(array))
                if array.first().and_then(|value| value.as_name().ok()) == Some(b"CalGray") =>
            {
                1
            }
            _ => 3,
        };
        let alpha = usize::from(
            stream.dict.get(b"SMask").is_ok()
                || stream
                    .dict
                    .get(b"SMaskInData")
                    .and_then(Object::as_i64)
                    .unwrap_or(0)
                    != 0,
        );
        input_components
            .max(output_components.saturating_add(alpha))
            .max(1)
    }

    fn decode_image_samples(
        &mut self,
        stream: &Stream,
        pixels: Vec<u8>,
        width: usize,
        height: usize,
        name: &[u8],
    ) -> Result<(png::ColorType, Vec<u8>, usize, usize)> {
        let pixel_count = width.saturating_mul(height);
        let color_space = stream
            .dict
            .get(b"ColorSpace")
            .ok()
            .map(|object| self.resolve_color_space_object(object));
        let color_key = if stream.dict.get(b"SMask").is_ok() {
            None
        } else {
            color_key_alpha(
                self.document,
                stream,
                &pixels,
                pixel_count,
                color_space.as_ref(),
            )
        };
        let (mut color_type, mut output) = match color_space.as_ref() {
            Some(Object::Name(value)) if value == b"DeviceGray" || value == b"G" => {
                (png::ColorType::Grayscale, pixels)
            }
            Some(Object::Name(value)) if value == b"DeviceCMYK" => {
                (png::ColorType::Rgb, cmyk_samples_to_rgb(&pixels))
            }
            Some(Object::Array(array))
                if matches!(
                    array.first().and_then(|value| value.as_name().ok()),
                    Some(b"Separation" | b"DeviceN")
                ) && pdf_color_component_count(self.document, color_space.as_ref()) == 1
                    && pixels.len() == pixel_count =>
            {
                let rgb = expand_single_ink_tints(&pixels, |sample| {
                    let tint = f64::from(sample) / 255.0;
                    components_to_rgb(self.document, color_space.as_ref(), &[tint], 0)
                        .map(rgb_to_bytes)
                });
                (png::ColorType::Rgb, rgb)
            }
            Some(Object::Array(array))
                if array.first().and_then(|value| value.as_name().ok()) == Some(b"Indexed") =>
            {
                let base = array.get(1);
                let palette = array
                    .get(3)
                    .and_then(|value| {
                        self.document
                            .dereference(value)
                            .ok()
                            .map(|(_, value)| value)
                    })
                    .and_then(object_bytes)
                    .unwrap_or_default();
                // The base color space is not necessarily RGB/Gray/CMYK --
                // Lab is common too, and any of Separation, DeviceN,
                // CalGray, CalRGB or ICCBased are legal as well -- so each
                // palette entry is resolved through the same conversion
                // used for painted colors, rather than assumed to already
                // be sRGB bytes.
                let components = pdf_color_component_count(self.document, base);
                if palette.is_empty() || components == 0 {
                    self.page.warn(format!(
                        "PDF indexed image {} has no usable palette",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok((png::ColorType::Grayscale, pixels, width, height));
                }
                let base_array = base
                    .and_then(|value| self.document.dereference(value).ok())
                    .and_then(|(_, value)| value.as_array().ok());
                let is_lab = base_array
                    .and_then(|array| array.first().and_then(|value| value.as_name().ok()))
                    == Some(b"Lab");
                // A palette byte's own 0..255 range maps directly onto
                // [0, 1] for every base color space this converter
                // supports except Lab, whose components each have their
                // own much wider native range instead.
                let lab_range = is_lab
                    .then(|| {
                        base_array
                            .and_then(|array| array.get(1))
                            .and_then(|value| self.document.dereference(value).ok())
                            .and_then(|(_, value)| value.as_dict().ok())
                            .and_then(|dictionary| {
                                dictionary.get(b"Range").and_then(Object::as_array).ok()
                            })
                            .map(|values| numbers(values, 4))
                            .filter(|values| values.len() == 4)
                    })
                    .flatten()
                    .unwrap_or_else(|| vec![-100.0, 100.0, -100.0, 100.0]);
                let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
                for index in pixels {
                    let offset = usize::from(index).saturating_mul(components);
                    let converted = palette
                        .get(offset..offset.saturating_add(components))
                        .map(|sample| {
                            sample
                                .iter()
                                .enumerate()
                                .map(|(component, value)| {
                                    let normalized = f64::from(*value) / 255.0;
                                    if !is_lab {
                                        return normalized;
                                    }
                                    let (minimum, maximum) = match component {
                                        0 => (0.0, 100.0),
                                        1 => (lab_range[0], lab_range[1]),
                                        _ => (lab_range[2], lab_range[3]),
                                    };
                                    minimum + normalized * (maximum - minimum)
                                })
                                .collect::<Vec<_>>()
                        })
                        .and_then(|sample| components_to_rgb(self.document, base, &sample, 0));
                    rgb.extend_from_slice(&converted.map(rgb_to_bytes).unwrap_or([0, 0, 0]));
                }
                (png::ColorType::Rgb, rgb)
            }
            Some(Object::Array(array))
                if array.first().and_then(|value| value.as_name().ok()) == Some(b"ICCBased") =>
            {
                let components = array
                    .get(1)
                    .and_then(|value| {
                        self.document
                            .dereference(value)
                            .ok()
                            .map(|(_, value)| value)
                    })
                    .and_then(|value| value.as_stream().ok())
                    .and_then(|profile| profile.dict.get(b"N").and_then(Object::as_i64).ok())
                    .unwrap_or(3);
                match components {
                    1 => (png::ColorType::Grayscale, pixels),
                    4 => (png::ColorType::Rgb, cmyk_samples_to_rgb(&pixels)),
                    _ => (png::ColorType::Rgb, pixels),
                }
            }
            Some(Object::Array(array))
                if matches!(
                    array.first().and_then(|value| value.as_name().ok()),
                    Some(b"Separation" | b"DeviceN" | b"Lab" | b"CalGray" | b"CalRGB")
                ) =>
            {
                let components = pdf_color_component_count(self.document, color_space.as_ref());
                if components == 0 || pixels.len() != pixel_count.saturating_mul(components) {
                    self.page.warn(format!(
                        "PDF image {} has incompatible color-space samples",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok((png::ColorType::Rgb, pixels, width, height));
                }
                let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));
                let is_lab = array.first().and_then(|value| value.as_name().ok()) == Some(b"Lab");
                let explicit_decode = stream
                    .dict
                    .get(b"Decode")
                    .and_then(Object::as_array)
                    .ok()
                    .map(|values| numbers(values, usize::MAX));
                let lab_range = array
                    .get(1)
                    .and_then(|value| {
                        self.document
                            .dereference(value)
                            .ok()
                            .map(|(_, value)| value)
                    })
                    .and_then(|value| value.as_dict().ok())
                    .and_then(|dictionary| dictionary.get(b"Range").and_then(Object::as_array).ok())
                    .map(|values| numbers(values, 4))
                    .filter(|values| values.len() == 4)
                    .unwrap_or_else(|| vec![-100.0, 100.0, -100.0, 100.0]);
                for sample in pixels.chunks_exact(components) {
                    let values = sample
                        .iter()
                        .enumerate()
                        .map(|(component, value)| {
                            let normalized = f64::from(*value) / 255.0;
                            if !is_lab {
                                return normalized;
                            }
                            let (minimum, maximum) = explicit_decode
                                .as_ref()
                                .and_then(|decode| {
                                    Some((
                                        *decode.get(component * 2)?,
                                        *decode.get(component * 2 + 1)?,
                                    ))
                                })
                                .unwrap_or_else(|| match component {
                                    0 => (0.0, 100.0),
                                    1 => (lab_range[0], lab_range[1]),
                                    _ => (lab_range[2], lab_range[3]),
                                });
                            minimum + normalized * (maximum - minimum)
                        })
                        .collect::<Vec<_>>();
                    let converted =
                        components_to_rgb(self.document, color_space.as_ref(), &values, 0);
                    rgb.extend(converted.map(rgb_to_bytes).unwrap_or([0, 0, 0]));
                }
                (png::ColorType::Rgb, rgb)
            }
            Some(Object::Name(value)) if value == b"DeviceRGB" || value == b"RGB" => {
                (png::ColorType::Rgb, pixels)
            }
            _ => {
                let components = pixels.len().checked_div(pixel_count.max(1)).unwrap_or(0);
                self.page.warn(format!(
                    "PDF image {} color space was inferred from {components} sample component(s)",
                    String::from_utf8_lossy(name)
                ));
                match components {
                    1 => (png::ColorType::Grayscale, pixels),
                    4 => (png::ColorType::Rgb, cmyk_samples_to_rgb(&pixels)),
                    _ => (png::ColorType::Rgb, pixels),
                }
            }
        };
        let components = match color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::Rgb => 3,
            _ => 0,
        };
        let expected = pixel_count.saturating_mul(components);
        if output.len() != expected {
            return Err(Error::InvalidInput(format!(
                "PDF image {} decoded to {} bytes; expected {expected}",
                String::from_utf8_lossy(name),
                output.len()
            )));
        }
        let mut final_width = width;
        let mut final_height = height;
        // An explicit /Mask stream is a stencil mask (ISO 32000-1 8.9.6.3):
        // after its Decode array, 1 masks the image out and 0 lets it show.
        // It is resampled onto the image the same way a soft mask is. A
        // /SMask, when present, overrides /Mask.
        let has_soft_mask = stream.dict.get(b"SMask").is_ok();
        let explicit_mask = || {
            stream.dict.get(b"Mask").ok().filter(|object| {
                self.document
                    .dereference(object)
                    .ok()
                    .and_then(|(_, object)| object.as_stream().ok())
                    .is_some_and(|mask| {
                        mask.dict
                            .get(b"ImageMask")
                            .and_then(Object::as_bool)
                            .unwrap_or(false)
                    })
            })
        };
        let mask_reference = if has_soft_mask {
            stream.dict.get(b"SMask").ok().map(|object| (object, false))
        } else {
            explicit_mask().map(|object| (object, true))
        };
        if let Some((mask_object, stencil)) = mask_reference
            && let Ok((_, mask_object)) = self.document.dereference(mask_object)
            && let Ok(mask) = mask_object.as_stream()
        {
            let mask_width = mask
                .dict
                .get(b"Width")
                .and_then(Object::as_i64)
                .unwrap_or(width as i64)
                .max(1) as usize;
            let mask_height = mask
                .dict
                .get(b"Height")
                .and_then(Object::as_i64)
                .unwrap_or(height as i64)
                .max(1) as usize;
            // The image codecs give a byte for each sample.
            let mask_codec = mask.filters().is_ok_and(|filters| {
                filters.iter().any(|filter| {
                    matches!(*filter, b"DCTDecode" | b"CCITTFaxDecode" | b"JBIG2Decode")
                })
            });
            let mask_bits = if mask_codec {
                8
            } else if stencil {
                1
            } else {
                mask.dict
                    .get(b"BitsPerComponent")
                    .and_then(Object::as_i64)
                    .unwrap_or(8)
            };
            let alpha = match decode_soft_mask_content(
                self.document,
                mask,
                mask_width,
                mask_height,
                self.content_limit,
            ) {
                Ok(alpha) => alpha,
                Err(error) if stencil => {
                    self.page.warn(format!(
                        "PDF image {} mask could not be decoded ({error}); the image was drawn unmasked",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok((color_type, output, final_width, final_height));
                }
                Err(error) => return Err(error),
            };
            let alpha = if matches!(mask_bits, 1 | 2 | 4 | 8 | 16) {
                normalize_image_samples(
                    mask,
                    &alpha,
                    mask_width,
                    mask_height,
                    mask_bits as usize,
                    1,
                    Some(&Object::Name(b"DeviceGray".to_vec())),
                )
                .unwrap_or(alpha)
            } else {
                alpha
            };
            let alpha = if stencil {
                alpha.into_iter().map(|value| 255 - value).collect()
            } else {
                alpha
            };
            if alpha.len() == mask_width.saturating_mul(mask_height) {
                // A soft mask's own pixel dimensions need not match the base
                // image's -- each is independently mapped onto the same unit
                // image square, so a real renderer resamples both to
                // whatever resolution it actually draws at. Combining them
                // into one raster here means picking a common resolution
                // up front instead; the larger of the two keeps whichever
                // side carries the real detail, which in practice is often
                // the mask -- e.g. a uniform highlight colour as a tiny
                // solid-colour base image, with the highlighted region's
                // actual shape carried entirely by a full-resolution mask.
                let target_width = width.max(mask_width);
                let target_height = height.max(mask_height);
                let target_pixels = target_width.checked_mul(target_height);
                let output_bytes = target_pixels
                    .and_then(|pixels| pixels.checked_mul(components.saturating_add(1)));
                if output_bytes.is_none_or(|bytes| bytes > self.content_limit) {
                    self.page.warn(format!(
                        "PDF image {} soft mask output exceeds the {} byte image limit; the base image is shown without its soft mask",
                        String::from_utf8_lossy(name),
                        self.content_limit
                    ));
                    return Ok((color_type, output, final_width, final_height));
                }
                output = resample_image_with_alpha(
                    &output,
                    (width, height),
                    components,
                    &alpha,
                    (mask_width, mask_height),
                    (target_width, target_height),
                );
                if !stencil
                    && let Ok(matte) = mask.dict.get(b"Matte").and_then(Object::as_array)
                    && let matte = numbers(matte, 4)
                    && matte.len() == components
                {
                    unpremultiply_matte(&mut output, components, &matte);
                }
                color_type = if components == 1 {
                    png::ColorType::GrayscaleAlpha
                } else {
                    png::ColorType::Rgba
                };
                final_width = target_width;
                final_height = target_height;
            } else {
                self.page.warn(format!(
                    "PDF image {} soft mask decoded to the wrong number of samples",
                    String::from_utf8_lossy(name)
                ));
            }
        } else if let Some(alpha) = color_key
            && let Some(channels) = match color_type {
                png::ColorType::Grayscale => Some(1),
                png::ColorType::Rgb => Some(3),
                _ => None,
            }
            && output.len() == alpha.len().saturating_mul(channels)
        {
            output = output
                .chunks_exact(channels)
                .zip(alpha)
                .flat_map(|(pixel, alpha)| pixel.iter().copied().chain(std::iter::once(alpha)))
                .collect();
            color_type = if channels == 1 {
                png::ColorType::GrayscaleAlpha
            } else {
                png::ColorType::Rgba
            };
        }
        Ok((color_type, output, final_width, final_height))
    }
}
