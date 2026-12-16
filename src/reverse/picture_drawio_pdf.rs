//! Picture-only draw.io and PDF output: each page as one picture, plus the
//! draw.io source an SVG export carries, restored when it is there.

use std::io::{Cursor, Write};

use base64::Engine;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Document, Object, Stream, dictionary};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::error::{Error, Result};
use crate::ooxml::{attribute, local_name};

use super::SvgPage;

/// draw.io lays out in CSS pixels; SVG pages arrive in points.
pub(super) const PIXELS_PER_POINT: f64 = 4.0 / 3.0;
/// Upper bound on one page's embedded diagram source.
const MAX_EMBEDDED_SOURCE_BYTES: usize = 32 * 1024 * 1024;

/// The `<diagram>` elements of the draw.io source an SVG carries.
///
/// draw.io puts a copy of the diagram in the root element's `content`
/// attribute when "Include a copy of my diagram" is on, which is what makes an
/// exported SVG openable as a diagram again. Returns an empty list for an SVG
/// that carries no source, which the caller turns into an embedded picture.
pub(super) fn embedded_diagrams(bytes: &[u8]) -> Result<Vec<String>> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let source = loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) | Event::Empty(start) => {
                if local_name(start.name().as_ref()) != b"svg" {
                    return Ok(Vec::new());
                }
                break attribute(&start, b"content");
            }
            Event::Eof => return Ok(Vec::new()),
            _ => {}
        }
    };
    let Some(source) = source.filter(|value| !value.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    if source.len() > MAX_EMBEDDED_SOURCE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "embedded diagram source is {} bytes; maximum is {MAX_EMBEDDED_SOURCE_BYTES} bytes",
            source.len()
        )));
    }
    // Releases before 2018 stored the copy as `encodeURIComponent` output
    // rather than as the diagram itself, and those exports are still in
    // circulation.
    let source = if source.trim_start().starts_with('<') {
        source
    } else {
        match crate::drawio::percent_decode(&source) {
            Ok(decoded) => decoded,
            // Other converters keep their own source in `content` too: this
            // one writes DOT or Mermaid text there. That is not a draw.io copy,
            // so the page is handled like any SVG without one.
            Err(_) => return Ok(Vec::new()),
        }
    };
    if !source.trim_start().starts_with('<') {
        return Ok(Vec::new());
    }
    split_embedded_diagrams(&source)
}

/// Take the `<diagram>` elements out of an embedded `mxfile` verbatim.
///
/// The source is data that arrived inside someone else's SVG, so it is parsed
/// before it is trusted: anything that is not a well-formed `mxfile` carrying
/// diagrams, or that declares a document type, is refused rather than copied
/// into the output.
fn split_embedded_diagrams(source: &str) -> Result<Vec<String>> {
    let bytes = source.as_bytes();
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut diagrams = Vec::new();
    let mut open = None::<usize>;
    let mut depth = 0usize;
    let mut saw_mxfile = false;
    loop {
        let position = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
        match reader.read_event_into(&mut buffer).map_err(|error| {
            Error::InvalidInput(format!("embedded diagram source is not valid XML: {error}"))
        })? {
            Event::DocType(_) | Event::PI(_) => {
                return Err(Error::InvalidInput(
                    "embedded diagram source may not declare a document type".into(),
                ));
            }
            Event::Start(start) => {
                let name = local_name(start.name().as_ref()).to_vec();
                if name == b"mxfile" {
                    saw_mxfile = true;
                } else if name == b"diagram" && open.is_none() {
                    open = Some(position);
                    depth = 0;
                } else if open.is_some() {
                    depth += 1;
                }
            }
            Event::End(end) => {
                if local_name(end.name().as_ref()) == b"diagram" && depth == 0 {
                    if let Some(start_offset) = open.take() {
                        let element = source
                            .get(
                                start_offset
                                    ..usize::try_from(reader.buffer_position())
                                        .unwrap_or(usize::MAX),
                            )
                            .unwrap_or_default();
                        diagrams.push(element.to_owned());
                    }
                } else if open.is_some() {
                    depth = depth.saturating_sub(1);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if !saw_mxfile || diagrams.is_empty() {
        return Err(Error::InvalidInput(
            "embedded diagram source is not an mxfile with diagrams".into(),
        ));
    }
    Ok(diagrams)
}

pub(super) fn write_drawio(pages: &[SvgPage]) -> String {
    let mut diagrams = String::new();
    let mut count = 0usize;
    for (index, page) in pages.iter().enumerate() {
        let number = index + 1;
        if page.diagrams.is_empty() {
            diagrams.push_str(&drawio_picture_diagram(page, number));
            count += 1;
        } else {
            for diagram in &page.diagrams {
                diagrams.push_str(diagram);
                count += 1;
            }
        }
    }
    format!(
        "<mxfile host=\"document-svg\" agent=\"document-svg {}\" type=\"device\" pages=\"{count}\">{diagrams}</mxfile>\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// One page held as a picture, for an SVG that arrived without its source.
///
/// draw.io stores a picture shape's data URI in the style, and reads the
/// `data:<mime>,<base64>` spelling it writes itself.
pub(super) fn drawio_picture_diagram(page: &SvgPage, number: usize) -> String {
    let width = (page.width_points * PIXELS_PER_POINT).round().max(1.0);
    let height = (page.height_points * PIXELS_PER_POINT).round().max(1.0);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&page.bytes);
    format!(
        "<diagram id=\"page-{number}\" name=\"Page {number}\">\
         <mxGraphModel dx=\"{width}\" dy=\"{height}\" grid=\"0\" gridSize=\"10\" guides=\"1\" \
         tooltips=\"1\" connect=\"1\" arrows=\"1\" fold=\"1\" page=\"1\" pageScale=\"1\" \
         pageWidth=\"{width}\" pageHeight=\"{height}\" math=\"0\" shadow=\"0\">\
         <root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\
         <mxCell id=\"page-{number}-image\" value=\"\" \
         style=\"shape=image;verticalLabelPosition=bottom;verticalAlign=top;imageAspect=0;aspect=fixed;image=data:image/svg+xml,{encoded}\" \
         vertex=\"1\" parent=\"1\">\
         <mxGeometry x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\" as=\"geometry\"/>\
         </mxCell></root></mxGraphModel></diagram>"
    )
}

pub(super) fn write_pdf(pages: &[SvgPage], writer: &mut std::fs::File) -> Result<()> {
    let mut document = Document::with_version("1.4");
    let pages_id = document.add_object(lopdf::Dictionary::new());
    let mut page_ids = Vec::with_capacity(pages.len());

    for page in pages {
        let width_pts = if page.width_points > 0.0 {
            page.width_points
        } else {
            612.0
        };
        let height_pts = if page.height_points > 0.0 {
            page.height_points
        } else {
            792.0
        };

        if page.fallback_png.is_empty() {
            return Err(Error::InvalidInput(
                "missing raster fallback for PDF page".into(),
            ));
        }

        let decoder = png::Decoder::new(Cursor::new(page.fallback_png.as_slice()));
        let mut reader = decoder.read_info().map_err(|e| {
            Error::InvalidInput(format!("failed to read fallback PNG info for PDF: {e}"))
        })?;
        let output_size = reader
            .output_buffer_size()
            .ok_or_else(|| Error::InvalidInput("PNG output buffer size overflow".into()))?;
        let mut img_buf = vec![0u8; output_size];
        let info = reader.next_frame(&mut img_buf).map_err(|e| {
            Error::InvalidInput(format!("failed to decode fallback PNG frame for PDF: {e}"))
        })?;
        let img_bytes = &img_buf[..info.buffer_size()];

        let mut rgb = Vec::with_capacity((info.width * info.height * 3) as usize);
        let mut alpha = Vec::with_capacity((info.width * info.height) as usize);
        let mut has_transparency = false;

        match info.color_type {
            png::ColorType::Rgba => {
                for chunk in img_bytes.chunks_exact(4) {
                    rgb.push(chunk[0]);
                    rgb.push(chunk[1]);
                    rgb.push(chunk[2]);
                    let a = chunk[3];
                    if a < 255 {
                        has_transparency = true;
                    }
                    alpha.push(a);
                }
            }
            png::ColorType::Rgb => {
                rgb.extend_from_slice(img_bytes);
            }
            png::ColorType::GrayscaleAlpha => {
                for chunk in img_bytes.chunks_exact(2) {
                    let g = chunk[0];
                    rgb.push(g);
                    rgb.push(g);
                    rgb.push(g);
                    let a = chunk[1];
                    if a < 255 {
                        has_transparency = true;
                    }
                    alpha.push(a);
                }
            }
            png::ColorType::Grayscale => {
                for &g in img_bytes {
                    rgb.push(g);
                    rgb.push(g);
                    rgb.push(g);
                }
            }
            _ => {
                rgb.extend_from_slice(img_bytes);
            }
        }

        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&rgb)?;
        let compressed_rgb = encoder.finish()?;

        let mut image_dict = lopdf::dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => info.width as i64,
            "Height" => info.height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
        };

        if has_transparency {
            let mut smask_encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            smask_encoder.write_all(&alpha)?;
            let compressed_alpha = smask_encoder.finish()?;

            let smask_dict = lopdf::dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => info.width as i64,
                "Height" => info.height as i64,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
                "Filter" => "FlateDecode",
            };
            let smask_stream = Stream::new(smask_dict, compressed_alpha);
            let smask_id = document.add_object(smask_stream);
            image_dict.set("SMask", Object::Reference(smask_id));
        }

        let image_stream = Stream::new(image_dict, compressed_rgb);
        let image_id = document.add_object(image_stream);

        let content_ops = format!(
            "q {:.2} 0 0 {:.2} 0 0 cm /Im1 Do Q\n",
            width_pts, height_pts
        );
        let content_stream = Stream::new(lopdf::Dictionary::new(), content_ops.into_bytes());
        let content_id = document.add_object(content_stream);

        let page_dict = lopdf::dictionary! {
            "Type" => "Page",
            "Parent" => Object::Reference(pages_id),
            "MediaBox" => vec![0.into(), 0.into(), width_pts.into(), height_pts.into()],
            "Contents" => Object::Reference(content_id),
            "Resources" => lopdf::dictionary! {
                "XObject" => lopdf::dictionary! {
                    "Im1" => Object::Reference(image_id),
                },
            },
        };
        let page_id = document.add_object(page_dict);
        page_ids.push(page_id);
    }

    let pages_dict = lopdf::dictionary! {
        "Type" => "Pages",
        "Kids" => page_ids.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        "Count" => pages.len() as i64,
    };
    document.set_object(pages_id, pages_dict);

    let catalog_dict = lopdf::dictionary! {
        "Type" => "Catalog",
        "Pages" => Object::Reference(pages_id),
    };
    let catalog_id = document.add_object(catalog_dict);
    document.trailer.set("Root", Object::Reference(catalog_id));

    document.save_to(writer)?;

    Ok(())
}
