//! PDF rendering fidelity regressions found by comparing docsvg with a
//! reference renderer on generated PDFs. Every PDF here is written by the
//! test itself.

use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

/// A minimal PDF writer: objects are numbered from 1 in the order added.
struct PdfBuilder {
    objects: Vec<Vec<u8>>,
}

impl PdfBuilder {
    fn new() -> Self {
        Self {
            objects: Vec::new(),
        }
    }

    fn add(&mut self, body: impl AsRef<[u8]>) -> usize {
        self.objects.push(body.as_ref().to_vec());
        self.objects.len()
    }

    fn stream(&mut self, dictionary: &str, data: &[u8]) -> usize {
        let mut body = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.add(body)
    }

    /// One page of `width` x `height` drawing `content` with `resources`;
    /// `page_extra` is appended to the page dictionary and `catalog_extra`
    /// to the catalog.
    fn finish_page(
        mut self,
        content: &str,
        resources: &str,
        page_extra: &str,
        catalog_extra: &str,
    ) -> Vec<u8> {
        let content = self.stream("", content.as_bytes());
        let pages = self.objects.len() + 2;
        let page = self.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 200] /Resources << {resources} >> /Contents {content} 0 R {page_extra} >>"
        ));
        self.add(format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"));
        let root = self.add(format!(
            "<< /Type /Catalog /Pages {pages} 0 R {catalog_extra} >>"
        ));
        let mut output = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (index, body) in self.objects.iter().enumerate() {
            offsets.push(output.len());
            output.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            output.extend_from_slice(body);
            output.extend_from_slice(b"\nendobj\n");
        }
        let xref = output.len();
        output.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
        );
        for offset in offsets {
            output.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        output.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
        output
    }
}

struct Converted {
    svg: String,
    warnings: Vec<String>,
}

fn convert(pdf: &[u8]) -> Converted {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("input.pdf");
    let output = temporary.path().join("out");
    fs::write(&input, pdf).unwrap();
    let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    Converted {
        svg: fs::read_to_string(output.join("page-0001.svg")).unwrap(),
        warnings: report.warnings,
    }
}

fn annotation_page(annotations: &[&str], catalog_extra: &str) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let ids = annotations
        .iter()
        .map(|annotation| pdf.add(format!("<< /Type /Annot {annotation} /F 4 >>")))
        .collect::<Vec<_>>();
    let annots = ids
        .iter()
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    pdf.finish_page("", "", &format!("/Annots [{annots}]"), catalog_extra)
}

/// Markup annotations written without an `/AP` stream (common from
/// libraries that leave appearance generation to the viewer) used to
/// disappear. They are now drawn from their own dictionary, as viewers do.
#[test]
fn draws_markup_annotations_that_have_no_appearance_stream() {
    let converted = convert(&annotation_page(
        &[
            "/Subtype /Square /Rect [10 10 60 60] /C [1 0 0] /IC [1 1 0] /BS << /W 4 >>",
            "/Subtype /Circle /Rect [70 10 120 60] /C [0 0 1]",
            "/Subtype /Line /Rect [130 10 190 60] /L [135 15 185 55] /C [0 0.5 0] /LE [/None /ClosedArrow]",
            "/Subtype /Ink /Rect [10 70 60 120] /InkList [[15 75 35 115 55 75]] /C [0.5 0 0.5] /BS << /W 3 >>",
            "/Subtype /Polygon /Rect [70 70 120 120] /Vertices [75 75 115 75 95 115] /C [0 0 0] /IC [0 1 1]",
            "/Subtype /Highlight /Rect [10 130 100 150] /QuadPoints [10 150 100 150 10 130 100 130] /C [1 1 0]",
            "/Subtype /StrikeOut /Rect [110 130 190 150] /QuadPoints [110 150 190 150 110 130 190 130] /C [1 0 0]",
            "/Subtype /Text /Rect [10 170 30 190] /C [1 0.8 0]",
        ],
        "",
    ));
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let svg = &converted.svg;
    // Square: yellow interior, red border inset by half its width.
    assert!(svg.contains("fill=\"#ffff00\""), "{svg}");
    assert!(svg.contains("stroke=\"#ff0000\""), "{svg}");
    // Circle, Line, Ink and Polygon strokes.
    for color in ["#0000ff", "#008000", "#800080", "#00ffff"] {
        assert!(svg.contains(color), "{color} missing: {svg}");
    }
    // Highlight multiplies onto the page.
    assert!(svg.contains("mix-blend-mode:multiply"), "{svg}");
    // Sticky note icon in its colour.
    assert!(svg.contains("#ffcc00"), "{svg}");
}

/// Annotation types with no appearance stream that are not synthesized are
/// named in a page warning instead of vanishing silently.
#[test]
fn warns_about_annotations_it_cannot_draw_without_an_appearance() {
    let converted = convert(&annotation_page(
        &["/Subtype /Stamp /Rect [10 10 100 60] /Name /Draft"],
        "",
    ));
    assert!(
        converted.warnings.iter().any(|warning| warning
            .contains("PDF Stamp annotation has no appearance stream and was not drawn")),
        "{:?}",
        converted.warnings
    );
}

/// An annotation whose `/OC` group is hidden by default is not drawn.
#[test]
fn hides_annotations_in_a_hidden_optional_content_group() {
    let mut pdf = PdfBuilder::new();
    let group = pdf.add("<< /Type /OCG /Name (Hidden) >>");
    let appearance = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50]",
        b"1 0 0 rg 0 0 50 50 re f",
    );
    let shown = pdf.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [10 10 60 60] /F 4 /AP << /N {appearance} 0 R >> >>"
    ));
    let hidden = pdf.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [100 100 150 150] /F 4 /OC {group} 0 R /AP << /N {appearance} 0 R >> >>"
    ));
    let bytes = pdf.finish_page(
        "",
        "",
        &format!("/Annots [{shown} 0 R {hidden} 0 R]"),
        &format!("/OCProperties << /OCGs [{group} 0 R] /D << /OFF [{group} 0 R] >> >>"),
    );
    let converted = convert(&bytes);
    assert_eq!(
        converted.svg.matches("fill=\"#ff0000\"").count(),
        1,
        "{}",
        converted.svg
    );
}

/// A 16 x 8 JBIG2 page whose left half is black: one page-information
/// segment and one immediate generic region coded with MMR (T.6).
fn jbig2_left_half_black() -> Vec<u8> {
    fn segment(number: u32, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut bytes = number.to_be_bytes().to_vec();
        bytes.extend_from_slice(&[kind, 0, 1]);
        bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
        bytes.extend_from_slice(data);
        bytes
    }
    let mut page = Vec::new();
    for value in [16u32, 8, 0, 0] {
        page.extend_from_slice(&value.to_be_bytes());
    }
    page.extend_from_slice(&[0, 0, 0]);
    let mut region = Vec::new();
    for value in [16u32, 8, 0, 0] {
        region.extend_from_slice(&value.to_be_bytes());
    }
    region.push(0);
    region.push(1); // MMR
    region.extend_from_slice(&[0x33, 0x17, 0xff, 0xf0, 0x01, 0x00, 0x10]);
    let mut bytes = segment(0, 48, &page);
    bytes.extend(segment(1, 38, &region));
    bytes
}

/// JBIG2 is how most scanners compress bilevel pages; such images used to
/// be skipped with a warning and the page came out blank.
#[test]
fn decodes_jbig2_images() {
    let jbig2 = jbig2_left_half_black();
    let mut pdf = PdfBuilder::new();
    let image = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
        &jbig2,
    );
    let bytes = pdf.finish_page(
        "q 160 0 0 80 20 60 cm /Scan Do Q",
        &format!("/XObject << /Scan {image} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let encoded = converted
        .svg
        .split("data:image/png;base64,")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the JBIG2 image is embedded as PNG");
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_luma8();
    assert_eq!(image.dimensions(), (16, 8));
    assert_eq!(image.get_pixel(2, 4).0[0], 0, "left half is black");
    assert_eq!(image.get_pixel(13, 4).0[0], 255, "right half is white");
}

/// A JBIG2 image mask paints the fill colour where the decoded bit is
/// black, like any other stencil mask.
#[test]
fn paints_jbig2_image_masks_in_the_fill_colour() {
    let jbig2 = jbig2_left_half_black();
    let mut pdf = PdfBuilder::new();
    let image = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 8 /ImageMask true /Filter /JBIG2Decode",
        &jbig2,
    );
    let bytes = pdf.finish_page(
        "q 0 0 1 rg 160 0 0 80 20 60 cm /Mask Do Q",
        &format!("/XObject << /Mask {image} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let encoded = converted
        .svg
        .split("data:image/png;base64,")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the mask is embedded as PNG");
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(2, 4).0, [0, 0, 255, 255]);
    assert_eq!(image.get_pixel(13, 4).0[3], 0);
}

/// A JBIG2 stream that does not parse is still a warning, not an error.
#[test]
fn skips_an_undecodable_jbig2_image_with_a_warning() {
    let mut pdf = PdfBuilder::new();
    let image = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
        &[0u8; 32],
    );
    let bytes = pdf.finish_page(
        "0 0 1 rg 0 0 10 10 re f q 16 0 0 16 0 0 cm /Scan Do Q",
        &format!("/XObject << /Scan {image} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(
        converted
            .warnings
            .iter()
            .any(|warning| warning.contains("JBIG2 image Scan could not be decoded")),
        "{:?}",
        converted.warnings
    );
}
