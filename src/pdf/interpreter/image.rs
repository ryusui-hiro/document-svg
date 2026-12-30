//! Images drawn by `Do` and by inline images (`BI`, `ID`, `EI`): decoding
//! the samples of each filter and colour space, JPX images with their
//! soft masks, image masks and soft masks, and the image node itself.

use base64::Engine;
use lopdf::{Object, Stream};

use crate::error::{Error, Result};
use crate::ir::{Node, SourceMeta, compose};
use crate::jpeg2000::jpx_media_type;
use crate::pdf::codec::{
    ccitt_spec_from_stream, color_key_alpha, decode_jbig2_image, decode_pdf_jpeg_content,
    decode_soft_mask_content, image_codec_content, image_rendering_hint,
};
use crate::pdf::color::{
    components_to_rgb, expand_single_ink_tints, pdf_color_component_count, rgb_to_bytes,
};
use crate::pdf::image::{
    MAX_PDF_IMAGE_PADDING_BYTES, cmyk_samples_to_rgb, decode_predicted_content,
    decode_stencil_image, image_sample_bytes, normalize_image_samples, resample_image_with_alpha,
    unblend_jpx_matte_samples, unpremultiply_matte,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::pdf::jpx::decode_jpx;
use crate::pdf::{Interpreter, JpxSampleLayout, MAX_PDF_JPX_PNG_BYTES, numbers, object_bytes};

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
        let filters = stream.filters().unwrap_or_default();
        let has_jpx = filters.iter().any(|filter| *filter == b"JPXDecode");
        if width > u32::MAX as usize
            || height > u32::MAX as usize
            // A JPEG 2000 image can be read at a smaller size.
            || (expanded_bytes > self.content_limit && !has_jpx)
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
        let interpolate = stream
            .dict
            .get(b"Interpolate")
            .and_then(Object::as_bool)
            .unwrap_or(false);
        let has_dct = filters.iter().any(|filter| *filter == b"DCTDecode");
        let jpeg_color_space = stream
            .dict
            .get(b"ColorSpace")
            .ok()
            .map(|object| self.resolve_color_space_object(object));
        let jpeg_passthrough = has_dct
            && stream.dict.get(b"SMask").is_err()
            && stream.dict.get(b"Decode").is_err()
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
        let (mime, bytes) = if jpeg_passthrough {
            (
                "image/jpeg",
                image_codec_content(stream, self.content_limit)?,
            )
        } else if has_jpx {
            let jpx_bytes = image_codec_content(stream, self.content_limit)?;
            if let Some(png_bytes) =
                self.decode_jpx_pdf_image(stream, name, &jpx_bytes, jpeg_color_space.as_ref())?
            {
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
                decode_predicted_content(self.document, stream, self.content_limit)?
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
            let (color_type, output_pixels, width, height) = if image_mask {
                let Some(decoded) = decode_stencil_image(
                    stream,
                    &pixels,
                    width,
                    height,
                    bits as usize,
                    &self.state.fill,
                ) else {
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
        self.page.nodes.push(Node::Image {
            id: format!("pdf-image-{}-{}", self.page.number, self.node_counter),
            href: format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            transform: placement,
            opacity: 1.0,
            clip_id: self.state.clip_id.clone(),
            meta: SourceMeta {
                kind: "image".into(),
                source_id: format!(
                    "page:{}:xobject:{}",
                    self.page.number,
                    String::from_utf8_lossy(name)
                ),
                blend_mode: self.state.blend_mode.clone(),
                mask_id: self.state.mask_id.clone().unwrap_or_default(),
                alpha_is_shape: self.state.alpha_is_shape,
                image_rendering: image_rendering_hint(interpolate, width, height, placement),
                ..SourceMeta::default()
            },
        });
        Ok(())
    }

    /// A JPEG 2000 image as PNG, with its masks applied. `None` is one that
    /// cannot be shown, for which the caller keeps the file's own data.
    #[cfg(target_arch = "wasm32")]
    fn decode_jpx_pdf_image(
        &mut self,
        _stream: &Stream,
        _name: &[u8],
        _encoded: &[u8],
        _color_space: Option<&Object>,
    ) -> Result<Option<Vec<u8>>> {
        // The OpenJPEG Rust port links its internal C allocator functions
        // through the `env` import module and is not browser-WASM safe.
        // Keep the validated codestream as a warned SVG image fallback.
        Ok(None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn decode_jpx_pdf_image(
        &mut self,
        stream: &Stream,
        name: &[u8],
        encoded: &[u8],
        color_space: Option<&Object>,
    ) -> Result<Option<Vec<u8>>> {
        // A palette of the page goes before one in the file.
        let indexed = matches!(
            color_space,
            Some(Object::Array(values))
                if values.first().and_then(|value| value.as_name().ok()) == Some(b"Indexed")
        );
        let Some(mut image) = decode_jpx(encoded, self.content_limit, indexed)? else {
            return Ok(None);
        };
        let (width, height) = (image.width, image.height);
        let limit = self.content_limit.min(MAX_PDF_JPX_PNG_BYTES);
        if stream
            .dict
            .get(b"ImageMask")
            .and_then(Object::as_bool)
            .unwrap_or(false)
        {
            if width.saturating_mul(height).saturating_mul(4) > limit {
                return Err(jpx_too_large(limit));
            }
            let samples = image.packed(&[0]);
            return decode_stencil_image(
                stream,
                &samples,
                width,
                height,
                image.bits,
                &self.state.fill,
            )
            .map(|pixels| encode_jpx_png(png::ColorType::Rgba, &pixels, (width, height), limit))
            .transpose();
        }

        // A mask of its own goes before the one in the image, which is only
        // read where the dictionary says so.
        let smask_in_data = if stream.dict.get(b"SMask").is_ok() {
            0
        } else {
            stream
                .dict
                .get(b"SMaskInData")
                .and_then(Object::as_i64)
                .unwrap_or(0)
        };
        let mut has_opacity = matches!(smask_in_data, 1 | 2);
        let expected = color_space
            .map(|space| pdf_color_component_count(self.document, Some(space)))
            .filter(|count| *count > 0);
        if has_opacity && image.alpha.is_none() {
            // It is the component after the colours.
            let count = image.components.len();
            image.alpha = match expected {
                Some(colors) if count > colors => Some(colors),
                None if matches!(count, 2 | 4) && !image.cmyk => Some(count - 1),
                _ => {
                    has_opacity = false;
                    self.page.warn(format!(
                        "PDF JPX image {} has no opacity component where its dictionary asks for one; it is drawn opaque",
                        String::from_utf8_lossy(name)
                    ));
                    None
                }
            };
        }
        let colors = image.colors();
        // The colour space of the image is that of the dictionary, or else
        // that of the file.
        let own = |count: usize| {
            Some(match count {
                1 | 2 => (1, Object::Name(b"DeviceGray".to_vec())),
                3 => (3, Object::Name(b"DeviceRGB".to_vec())),
                4 => (4, Object::Name(b"DeviceCMYK".to_vec())),
                _ => return None,
            })
        };
        let (color_count, space) = match (expected, color_space) {
            (Some(count), Some(space)) if count <= colors.len() => (count, space.clone()),
            (Some(count), Some(_)) => {
                self.page.warn(format!(
                    "PDF JPX image {} has {} colour component(s) where its colour space has {count}; it is drawn in the colours of the file",
                    String::from_utf8_lossy(name),
                    colors.len()
                ));
                match own(colors.len()) {
                    Some(own) => own,
                    None => return Ok(None),
                }
            }
            _ => match own(colors.len()) {
                Some(own) => own,
                None => return Ok(None),
            },
        };
        let mut packed = image.packed(&colors[..color_count]);
        if smask_in_data == 2 && has_opacity {
            // Colours that are blended with a matte are in the space of its
            // values, and can be parted from it in the simple ones.
            let simple = match &space {
                Object::Name(value) => value != b"DeviceCMYK",
                Object::Array(values) => matches!(
                    values.first().and_then(|value| value.as_name().ok()),
                    Some(b"CalGray" | b"CalRGB" | b"ICCBased")
                ),
                _ => false,
            };
            let matte = stream
                .dict
                .get(b"Matte")
                .ok()
                .and_then(|object| self.document.dereference(object).ok())
                .and_then(|(_, object)| object.as_array().ok())
                .filter(|values| values.len() == color_count)
                .map(|values| numbers(values, color_count))
                .filter(|matte| {
                    matte.len() == color_count
                        && matte.iter().all(|value| (0.0..=1.0).contains(value))
                });
            if let (Some(matte), Some(alpha), true) = (matte, image.alpha, simple) {
                unblend_jpx_matte_samples(
                    &mut packed,
                    JpxSampleLayout {
                        row_bytes: (width * color_count * image.bits).div_ceil(8),
                        width,
                        height,
                        components: color_count,
                        bits: image.bits,
                    },
                    &image.components[alpha],
                    image.largest(),
                    &matte,
                )?;
            } else {
                self.page.warn(format!(
                    "PDF JPX image {} is blended with a matte that its dictionary does not name in a usable way; its translucent parts keep the matte's colour",
                    String::from_utf8_lossy(name)
                ));
            }
        }
        // The precision is the file's, and a Decode array does not count
        // (ISO 32000-1, 7.4.9).
        let mut described = Stream::new(stream.dict.clone(), Vec::new());
        described.dict.remove(b"Decode");
        described.dict.set("ColorSpace", space.clone());
        described.dict.set("BitsPerComponent", image.bits as i64);
        let samples = normalize_image_samples(
            &described,
            &packed,
            width,
            height,
            image.bits,
            color_count,
            Some(&space),
        )
        .ok_or_else(|| Error::InvalidInput("PDF JPX samples cannot be normalized".into()))?;
        let (mut color_type, mut output, final_width, final_height) =
            self.decode_image_samples(&described, samples, width, height, name)?;
        let color_bytes = match color_type {
            png::ColorType::Grayscale => 1,
            png::ColorType::Rgb => 3,
            _ => 0,
        };
        if let Some(alpha) = image.alpha.filter(|_| has_opacity)
            && color_bytes > 0
        {
            if (width * height).saturating_mul(color_bytes + 1) > limit {
                return Err(jpx_too_large(limit));
            }
            output = output
                .chunks_exact(color_bytes)
                .zip(image.bytes(alpha))
                .flat_map(|(pixel, alpha)| pixel.iter().copied().chain([alpha]))
                .collect();
            color_type = if color_bytes == 1 {
                png::ColorType::GrayscaleAlpha
            } else {
                png::ColorType::Rgba
            };
        }
        encode_jpx_png(color_type, &output, (final_width, final_height), limit).map(Some)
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
                    matches!(
                        *filter,
                        b"DCTDecode" | b"CCITTFaxDecode" | b"JBIG2Decode" | b"JPXDecode"
                    )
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
                Err(error) => {
                    self.page.warn(format!(
                        "PDF image {} mask could not be decoded ({error}); the image was drawn unmasked",
                        String::from_utf8_lossy(name)
                    ));
                    return Ok((color_type, output, final_width, final_height));
                }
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

#[cfg(not(target_arch = "wasm32"))]
fn jpx_too_large(limit: usize) -> Error {
    Error::LimitExceeded(format!("PDF JPX normalized image exceeds {limit} bytes"))
}

#[cfg(not(target_arch = "wasm32"))]
fn encode_jpx_png(
    color_type: png::ColorType,
    pixels: &[u8],
    (width, height): (usize, usize),
    limit: usize,
) -> Result<Vec<u8>> {
    if pixels.len() > limit {
        return Err(jpx_too_large(limit));
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| Error::InvalidInput(format!("cannot encode PDF JPX PNG: {error}")))?;
        writer.write_image_data(pixels).map_err(|error| {
            Error::InvalidInput(format!("cannot encode PDF JPX PNG samples: {error}"))
        })?;
    }
    if png.len() > limit {
        return Err(jpx_too_large(limit));
    }
    Ok(png)
}
