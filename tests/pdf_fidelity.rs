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
        self.serialize(root)
    }

    fn serialize(&self, root: usize) -> Vec<u8> {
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
    assert!(svg.contains("fill=\"#FFFF00\""), "{svg}");
    assert!(svg.contains("stroke=\"#FF0000\""), "{svg}");
    // Circle, Line, Ink and Polygon strokes.
    for color in ["#0000FF", "#008000", "#800080", "#00FFFF"] {
        assert!(svg.contains(color), "{color} missing: {svg}");
    }
    // Highlight multiplies onto the page.
    assert!(svg.contains("mix-blend-mode:multiply"), "{svg}");
    // Sticky note icon in its colour.
    assert!(svg.contains("#FFCC00"), "{svg}");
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
        converted.svg.matches("fill=\"#FF0000\"").count(),
        1,
        "{}",
        converted.svg
    );
}

/// A 16 x 8 JBIG2 page whose right half is black: one page-information
/// segment and one immediate generic region coded with MMR (T.6).
fn jbig2_right_half_black() -> Vec<u8> {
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
    let jbig2 = jbig2_right_half_black();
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
    assert_eq!(image.get_pixel(2, 4).0[0], 255, "left half is white");
    assert_eq!(image.get_pixel(13, 4).0[0], 0, "right half is black");
}

/// A JBIG2 image mask paints the fill colour where the decoded bit is
/// black, like any other stencil mask.
#[test]
fn paints_jbig2_image_masks_in_the_fill_colour() {
    let jbig2 = jbig2_right_half_black();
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
    assert_eq!(image.get_pixel(2, 4).0[3], 0);
    assert_eq!(image.get_pixel(13, 4).0, [0, 0, 255, 255]);
}

/// The embedded PNG of the first image in a page, decoded.
fn first_png(svg: &str) -> image::DynamicImage {
    use base64::Engine as _;
    let encoded = svg
        .split("data:image/png;base64,")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("an embedded PNG");
    let png = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    image::load_from_memory(&png).unwrap()
}

/// The `e f` translation of every `transform="matrix(...)"` attribute on
/// elements whose id starts with `prefix`, in document order.
fn translations(svg: &str, prefix: &str) -> Vec<(f64, f64)> {
    svg.split(&format!("id=\"{prefix}"))
        .skip(1)
        .filter_map(|element| {
            let matrix = element
                .split("transform=\"matrix(")
                .nth(1)?
                .split(')')
                .next()?;
            let values = matrix
                .split_whitespace()
                .filter_map(|value| value.parse::<f64>().ok())
                .collect::<Vec<_>>();
            (values.len() == 6).then(|| (values[4], values[5]))
        })
        .collect()
}

/// lopdf reads operators as letters only, so `d1` came out as the dash
/// operator plus a stray `1` that became the first operand of the next
/// operator: this glyph drew a zero-width rectangle at x = 1.
#[test]
fn parses_type3_glyph_metric_operators_d0_and_d1() {
    let mut pdf = PdfBuilder::new();
    let square = pdf.stream("", b"500 0 0 0 450 450 d1 0 0 450 450 re f");
    let colored = pdf.stream("", b"600 0 d0 1 0 0 rg 0 0 250 250 re f");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 600 500] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /sq {square} 0 R /col {colored} 0 R >> /Encoding << /Differences [65 /sq /col] >> /FirstChar 65 /LastChar 66 /Widths [500 600] /Resources << >> >>"
    ));
    let bytes = pdf.finish_page(
        "0 0 1 rg BT /T3 100 Tf 20 50 Td (AB) Tj ET",
        &format!("/Font << /T3 {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let svg = &converted.svg;
    assert!(
        svg.contains("d=\"M 0 0 L 450 0 L 450 450 L 0 450 Z\""),
        "{svg}"
    );
    assert!(
        svg.contains("d=\"M 0 0 L 250 0 L 250 250 L 0 250 Z\""),
        "{svg}"
    );
    assert!(svg.contains("fill=\"#FF0000\""), "{svg}");
    assert!(!svg.contains("#00FF00"), "{svg}");
}

/// Type3 /Widths are in glyph space. With a FontMatrix other than 0.001
/// they were still divided by 1000, so every glyph of a string landed on
/// the first one.
#[test]
fn advances_type3_glyphs_through_their_font_matrix() {
    let mut pdf = PdfBuilder::new();
    let bar = pdf.stream("", b"10 0 0 0 8 8 d1 0 0 8 4 re f");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a {bar} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [10] /Resources << >> >>"
    ));
    let bytes = pdf.finish_page(
        "BT /T3 20 Tf 10 50 Td (aaa) Tj ET",
        &format!("/Font << /T3 {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let glyphs = translations(&converted.svg, "pdf-path-");
    assert_eq!(glyphs.len(), 3, "{}", converted.svg);
    // A width of 10 glyph units is one text-space unit: 20 points apart.
    assert!(
        (glyphs[1].0 - glyphs[0].0 - 20.0).abs() < 1e-6,
        "{glyphs:?}"
    );
    assert!(
        (glyphs[2].0 - glyphs[1].0 - 20.0).abs() < 1e-6,
        "{glyphs:?}"
    );
}

/// An image mask needs no /BPC. Assuming 8 bits made the exact-length
/// check miss its EI, so the mask swallowed the next inline image; the
/// mask's /D [1 0] was dropped as well.
#[test]
fn decodes_inline_image_masks_without_bits_per_component() {
    let mut content = b"q 0 0 1 rg 80 0 0 80 10 10 cm BI /W 8 /H 2 /IM true /D [1 0] ID\n".to_vec();
    content.extend_from_slice(&[0xF0, 0x0F]);
    content.extend_from_slice(b"\nEI Q\nq 40 0 0 40 120 10 cm BI /W 2 /H 1 /CS /G /BPC 8 ID\n");
    content.extend_from_slice(&[0x00, 0xFF]);
    content.extend_from_slice(b"\nEI Q");
    let mut pdf = PdfBuilder::new();
    let content_id = pdf.stream("", &content);
    let pages = pdf.objects.len() + 2;
    let page = pdf.add(format!(
        "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 200] /Contents {content_id} 0 R >>"
    ));
    let bytes = finish_with_page(pdf, page);
    let converted = convert(&bytes);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    assert_eq!(
        converted.svg.matches("data:image/png;base64,").count(),
        2,
        "{}",
        converted.svg
    );
    let mask = first_png(&converted.svg).to_rgba8();
    // /D [1 0]: set bits paint the fill colour.
    assert_eq!(mask.get_pixel(0, 0).0, [0, 0, 255, 255]);
    assert_eq!(mask.get_pixel(7, 0).0[3], 0);
    assert_eq!(mask.get_pixel(0, 1).0[3], 0);
    assert_eq!(mask.get_pixel(7, 1).0, [0, 0, 255, 255]);
}

/// Writes the trailer objects for a page added by hand.
fn finish_with_page(mut pdf: PdfBuilder, page: usize) -> Vec<u8> {
    let pages = pdf.add(format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"));
    let root = pdf.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    pdf.serialize(root)
}

/// Inline images name their filters and colour spaces in short form and
/// may chain filters in an array; `/F [/AHx /Fl]` and an indexed colour
/// space array were both rejected before.
#[test]
fn decodes_inline_images_with_filter_arrays_and_indexed_colour() {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&[0b0100_0000]).unwrap();
    let flated = encoder.finish().unwrap();
    let hex = flated
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<String>();
    let content = format!(
        "q 80 0 0 80 10 10 cm BI /W 2 /H 1 /CS [/I /RGB 1 <FF00000000FF>] /BPC 1 /F [/AHx /Fl] ID\n{hex}>\nEI Q"
    );
    let bytes = PdfBuilder::new().finish_page(&content, "", "", "");
    let converted = convert(&bytes);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let image = first_png(&converted.svg).to_rgb8();
    assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0]);
    assert_eq!(image.get_pixel(1, 0).0, [0, 0, 255]);
}

/// A Type0 font with an `Identity-V` CMap writes top to bottom. It was
/// laid out left to right like horizontal text.
#[test]
fn lays_out_identity_v_text_top_to_bottom() {
    let mut pdf = PdfBuilder::new();
    let to_unicode = pdf.stream(
        "",
        b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 3 beginbfchar <0001> <65E5> <0002> <672C> <0003> <8A9E> endbfchar endcmap end end",
    );
    let descendant = pdf.add(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /VerticalTest /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 1000 /W2 [3 [-1200 500 900]] >>",
    );
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /VerticalTest /Encoding /Identity-V /DescendantFonts [{descendant} 0 R] /ToUnicode {to_unicode} 0 R >>"
    ));
    let bytes = pdf.finish_page(
        "BT /V 20 Tf 100 180 Td <000100020003> Tj [500 <0001>] TJ ET",
        &format!("/Font << /V {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let glyphs = translations(&converted.svg, "pdf-text-");
    assert_eq!(glyphs.len(), 4, "{}", converted.svg);
    // DW2 defaults to [880 -1000]: each glyph's horizontal origin sits
    // half its width left of and 880/1000 em below the pen, and the pen
    // moves one em down. SVG y grows downwards from the 200-point top.
    let expected = [
        (90.0, 200.0 - (180.0 - 17.6)),
        (90.0, 200.0 - (160.0 - 17.6)),
        // CID 3 has its own /W2 entry: vy 900, vx 500, w1 -1200.
        (90.0, 200.0 - (140.0 - 18.0)),
        // The pen moved 24 for CID 3, then 10 more for the TJ number.
        (90.0, 200.0 - (140.0 - 24.0 - 10.0 - 17.6)),
    ];
    for (glyph, expected) in glyphs.iter().zip(expected) {
        assert!(
            (glyph.0 - expected.0).abs() < 1e-6 && (glyph.1 - expected.1).abs() < 1e-6,
            "{glyphs:?}"
        );
    }
}

/// FreeText annotations without an appearance stream were drawn upside
/// down: the text node took the page's y flip and nothing flipped it back.
#[test]
fn draws_free_text_fallback_upright() {
    let converted = convert(&annotation_page(
        &[
            "/Subtype /FreeText /Rect [20 100 180 140] /Contents (Upright) /DA (0 0 1 rg /Helv 12 Tf)",
        ],
        "",
    ));
    let text = converted
        .svg
        .split("id=\"pdf-freetext-")
        .nth(1)
        .expect("a FreeText text node");
    assert!(text.contains("transform=\"matrix(1 0 0 1 "), "{text}");
}

/// Blend modes composite against a transparent page in PDF viewers. The
/// white page-background rectangle must not be their backdrop, or Screen
/// over an empty part of the page blends with white and vanishes.
#[test]
fn keeps_the_page_background_out_of_blend_modes() {
    let mut pdf = PdfBuilder::new();
    let screen = pdf.add("<< /BM /Screen >>");
    let bytes = pdf.finish_page(
        "q /S gs 1 0 0 rg 10 10 50 50 re f Q",
        &format!("/ExtGState << /S {screen} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(
        converted.svg.contains("isolation:isolate"),
        "{}",
        converted.svg
    );
    assert!(converted.svg.contains("mix-blend-mode:screen"));

    let plain = convert(&PdfBuilder::new().finish_page("1 0 0 rg 10 10 50 50 re f", "", "", ""));
    assert!(!plain.svg.contains("isolation:isolate"), "{}", plain.svg);
}

/// A Type 2 (exponential) function evaluates `C0 + x^N (C1 - C0)` on its
/// input as it is; the Domain only clips. With Domain [2 4] the result runs
/// past C1 and clips to it, so this shading is cyan throughout. docsvg used
/// to rescale the input to [0 1] first and drew a yellow-to-cyan ramp.
#[test]
fn evaluates_exponential_functions_on_the_input_itself() {
    let bytes = PdfBuilder::new().finish_page(
        "/S sh",
        "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Domain [2 4] /Function << /FunctionType 2 /Domain [2 4] /C0 [1 1 0] /C1 [0 1 1] /N 1 >> /Extend [true true] >> >>",
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(
        converted.svg.contains("stop-color=\"#00FFFF\""),
        "{}",
        converted.svg
    );
    assert!(!converted.svg.contains("#FFFF00"), "{}", converted.svg);
}

/// An axial shading whose two points coincide has no axis. SVG paints such
/// a gradient in its last colour; poppler and pdf.js paint the starting
/// colour when the shading is extended, and nothing when it is not.
#[test]
fn paints_a_zero_length_axial_shading_in_its_starting_colour() {
    let shading = |extend: &str| {
        format!(
            "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [100 100 100 100] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> {extend} >> >>"
        )
    };
    let extended =
        convert(&PdfBuilder::new().finish_page("/S sh", &shading("/Extend [true true]"), "", ""));
    assert!(
        extended.svg.contains("stop-color=\"#FF0000\""),
        "{}",
        extended.svg
    );
    assert!(!extended.svg.contains("#0000FF"), "{}", extended.svg);

    let plain = convert(&PdfBuilder::new().finish_page("/S sh", &shading(""), "", ""));
    assert!(!plain.svg.contains("<linearGradient"), "{}", plain.svg);
}

/// /BM may be an array of blend modes in order of preference; the first
/// one the renderer knows applies. Only the first entry used to be read,
/// so an unknown first entry fell back to Normal.
#[test]
fn uses_the_first_known_entry_of_a_blend_mode_array() {
    let mut pdf = PdfBuilder::new();
    let state = pdf.add("<< /BM [/FooBar /Multiply /Screen] >>");
    let bytes = pdf.finish_page(
        "q /G gs 1 0 0 rg 10 10 50 50 re f Q",
        &format!("/ExtGState << /G {state} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(
        converted.svg.contains("mix-blend-mode:multiply"),
        "{}",
        converted.svg
    );
}

/// A 2 x 2 RGB image: red, green on top; blue, white below.
const FOUR_PIXELS: &[u8] = b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\xff";

fn masked_image_page(mask: &str, extra: Option<(&str, &[u8])>) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let mask = match extra {
        Some((dictionary, data)) => format!("{} 0 R", pdf.stream(dictionary, data)),
        None => mask.to_owned(),
    };
    let image = pdf.stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask {mask}"
        ),
        FOUR_PIXELS,
    );
    pdf.finish_page(
        "q 100 0 0 100 50 50 cm /Im Do Q",
        &format!("/XObject << /Im {image} 0 R >>"),
        "",
        "",
    )
}

/// An explicit /Mask stream is a stencil mask: its 1 samples cut the image
/// away. It used to be ignored, so the whole image was drawn.
#[test]
fn cuts_images_with_an_explicit_stencil_mask() {
    let bytes = masked_image_page(
        "",
        Some((
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /BitsPerComponent 1",
            b"\x40\x80",
        )),
    );
    let image = first_png(&convert(&bytes).svg).to_rgba8();
    let alpha = |x, y| {
        image
            .get_pixel(x * image.width() / 2, y * image.height() / 2)
            .0[3]
    };
    assert_eq!(alpha(0, 0), 255);
    assert_eq!(alpha(1, 0), 0);
    assert_eq!(alpha(0, 1), 0);
    assert_eq!(alpha(1, 1), 255);
}

/// A /Mask array keys colours out: a pixel whose every component lies in
/// the given ranges is transparent. It used to be ignored.
#[test]
fn keys_out_image_colours_named_by_a_mask_array() {
    let bytes = masked_image_page("[250 255 0 5 0 5]", None);
    let image = first_png(&convert(&bytes).svg).to_rgba8();
    let pixel = |x, y| {
        image
            .get_pixel(x * image.width() / 2, y * image.height() / 2)
            .0
    };
    assert_eq!(pixel(0, 0)[3], 0, "red is keyed out");
    assert_eq!(pixel(1, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(0, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(1, 1), [255, 255, 255, 255]);
}

/// An optional content membership dictionary's /VE expression decides its
/// visibility ahead of /OCGs and /P. It used to be ignored, so content
/// whose expression is false was drawn.
#[test]
fn follows_visibility_expressions_of_optional_content() {
    let mut pdf = PdfBuilder::new();
    let off = pdf.add("<< /Type /OCG /Name (Off) >>");
    let on = pdf.add("<< /Type /OCG /Name (On) >>");
    let bytes = pdf.finish_page(
        "/OC /Both BDC 1 0 0 rg 10 10 50 50 re f EMC /OC /NotOff BDC 0 1 0 rg 100 10 50 50 re f EMC /OC /Nested BDC 0 0 1 rg 10 100 50 50 re f EMC",
        &format!(
            "/Properties << /Both << /Type /OCMD /VE [/And {off} 0 R {on} 0 R] >> /NotOff << /Type /OCMD /VE [/Not {off} 0 R] >> /Nested << /Type /OCMD /OCGs [{on} 0 R] /VE [/Or [/Not {on} 0 R] {off} 0 R] >> >>"
        ),
        "",
        &format!("/OCProperties << /OCGs [{off} 0 R {on} 0 R] /D << /OFF [{off} 0 R] >> >>"),
    );
    let converted = convert(&bytes);
    assert!(!converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#00FF00"), "{}", converted.svg);
    assert!(!converted.svg.contains("#0000FF"), "{}", converted.svg);
}

/// lopdf replaces a whole /Differences encoding with StandardEncoding when
/// one of its names is outside its tables, so every code in this string
/// used to decode to a replacement character. Names are read through the
/// Adobe Glyph List and its uniXXXX convention instead.
#[test]
fn decodes_differences_names_outside_lopdfs_tables() {
    let bytes = PdfBuilder::new().finish_page(
        "BT /F1 24 Tf 10 100 Td <0102030405> Tj ET",
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [1 /bullet /Euro /uni2192 /fi /H] >> >> >>",
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(converted.svg.contains("•€→ﬁH"), "{}", converted.svg);
}

/// A name-keyed CFF program (".notdef" and a 400-unit square), written
/// with fontTools' FontBuilder and T2CharStringPen.
const NAME_KEYED_SQUARE_CFF: &str = "01000401000101010a5371756172654346460001010112f81c02ef8bf888f88805ca0f8be212cd110002010107107371756172655371756172654346460000000187000201010410f8ec0ef8ecef16f888f824fc88070e";

/// A CIDFontType0 may embed a name-keyed CFF, which has no CID charset;
/// its CIDs are glyph indices. docsvg looked them up in the missing CID
/// charset and gave up on outlining the text.
#[test]
fn outlines_cid_text_drawn_with_a_name_keyed_cff() {
    let program = (0..NAME_KEYED_SQUARE_CFF.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&NAME_KEYED_SQUARE_CFF[index..index + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut pdf = PdfBuilder::new();
    let file = pdf.stream("/Subtype /CIDFontType0C", &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /SquareCFF /Flags 4 /FontBBox [0 0 600 600] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 600 /StemV 80 /FontFile3 {file} 0 R >>"
    ));
    let descendant = pdf.add(format!(
        "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /SquareCFF /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {descriptor} 0 R /DW 600 >>"
    ));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /SquareCFF /Encoding /Identity-H /DescendantFonts [{descendant} 0 R] >>"
    ));
    let bytes = pdf.finish_page(
        "BT /F1 50 Tf 20 80 Td <00010001> Tj ET",
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(
        !converted
            .warnings
            .iter()
            .any(|warning| warning.contains("fallback text")),
        "{:?}",
        converted.warnings
    );
}
