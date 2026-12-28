//! PDF rendering fidelity regressions found by comparing docsvg with a
//! reference renderer on generated PDFs. Every PDF here is written by the
//! test itself.

use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

#[path = "../src/pdf/font_test_data.rs"]
mod font_test_data;

#[allow(dead_code)]
mod common;

/// `d`, an absolute path spelled as `common::absolute` spells it (`M`, `L`
/// and `C` only), mirrored top to bottom on a 200-point page: the PDF
/// coordinates a test states, in the SVG page coordinates the writer uses
/// when it applies a path's own `matrix(1 0 0 -1 0 200)` to its points.
fn flip_y(d: &str) -> String {
    let mut ordinate = false;
    d.split_whitespace()
        .map(|token| match token.parse::<f64>() {
            Ok(value) => {
                let value = if ordinate { 200.0 - value } else { value };
                ordinate = !ordinate;
                let rounded = (value * 1e5).round() / 1e5;
                format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
            }
            Err(_) => {
                assert!(matches!(token, "M" | "L" | "C" | "Z"), "{token} in {d}");
                ordinate = false;
                token.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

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

#[test]
fn catalog_attachments_get_one_document_warning_without_disclosing_file_data() {
    use document_svg::prompt::{PreparedPrompt, PromptOptions};

    fn sample(kind: &str) -> Vec<u8> {
        let mut pdf = PdfBuilder::new();
        // An unused stream alone, or words on the page, must not trigger a
        // warning. This deliberately invalid compression must not be decoded.
        let stream = pdf.stream(
            "/Type /EmbeddedFile /Filter /FlateDecode",
            b"private-payload-marker",
        );
        let ef = pdf.add(format!("<< /UF {stream} 0 R >>"));
        let spec = pdf.add(format!(
            "<< /Type /Filespec /F (private-name.txt) /EF {ef} 0 R /AFRelationship /Supplement >>"
        ));
        let associated = pdf.add(format!("[{spec} 0 R {spec} 0 R]"));
        let pairs = pdf.add(format!("[(private-key) {spec} 0 R]"));
        let leaf = pdf.add(format!("<< /Names {pairs} 0 R >>"));
        let tree = pdf.add(format!("<< /Kids [{leaf} 0 R {leaf} 0 R] >>"));
        let names = pdf.add(format!("<< /EmbeddedFiles {tree} 0 R >>"));
        let catalog = match kind {
            "associated" => format!("/AF {associated} 0 R"),
            "tree" => format!("/Names {names} 0 R"),
            "both" => format!("/AF {associated} 0 R /Names {names} 0 R"),
            "direct" => format!(
                "/Names << /EmbeddedFiles << /Names [(key) << /EF << /F {stream} 0 R >> >>] >> >>"
            ),
            "external" => "/AF [<< /Type /Filespec /F (external.txt) >>]".into(),
            "not-a-stream" => format!("/AF [<< /EF << /F {ef} 0 R >> >>]"),
            "cycle" => {
                let id = pdf.objects.len() + 1;
                pdf.add(format!("<< /Kids [{id} 0 R] >>"));
                format!("/Names << /EmbeddedFiles {id} 0 R >>")
            }
            "unrelated" => format!("/Names << /Dests {tree} 0 R >>"),
            "plain" => String::new(),
            _ => unreachable!(),
        };
        pdf.finish_page(
            "BT /F1 10 Tf 12 160 Td (/AF /EmbeddedFiles) Tj ET",
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
            "",
            &catalog,
        )
    }

    let control = convert(&sample("plain"));
    assert!(control.svg.contains("/AF /EmbeddedFiles"));
    assert!(control.warnings.is_empty());
    for kind in [
        "associated",
        "tree",
        "both",
        "direct",
        "external",
        "not-a-stream",
        "cycle",
        "unrelated",
    ] {
        let dir = TempDir::new().unwrap();
        let input = dir.path().join("source.pdf");
        let output = dir.path().join("out");
        fs::write(&input, sample(kind)).unwrap();
        let report = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
        let expected = usize::from(matches!(kind, "associated" | "tree" | "both" | "direct"));
        assert_eq!(report.warnings.len(), expected, "{kind}");
        assert!(report.warnings.iter().all(|s| s.contains("embedded file")));
        assert!(report.pages[0].warnings.is_empty());
        assert!(!serde_json::to_string(&report).unwrap().contains("private-"));
        assert_eq!(
            fs::read_to_string(output.join("page-0001.svg")).unwrap(),
            control.svg,
            "{kind}"
        );
        for path in [&input, &output] {
            let prompt =
                PreparedPrompt::load(path, &ConvertOptions::default(), &PromptOptions::default())
                    .unwrap()
                    .build()
                    .unwrap();
            assert_eq!(prompt.warnings, report.warnings, "{kind}");
            assert_eq!(prompt.pages[0].text[0].text, "/AF /EmbeddedFiles");
            assert!(!serde_json::to_string(&prompt).unwrap().contains("private-"));
        }
    }
}

/// XFA can coexist with real, usable static page content. Its absence or
/// presence cannot be inferred from the language of a viewer placeholder.
#[test]
fn reports_xfa_once_without_expanding_the_packets_or_changing_the_static_page() {
    use document_svg::prompt::{PreparedPrompt, PromptOptions};
    let make = |kind: &str| {
        let mut pdf = PdfBuilder::new();
        let packet = pdf.stream("/Filter /FlateDecode", b"not compressed: packet-marker");
        let array = pdf.add(format!("[(template) {packet} 0 R]"));
        let form = match kind {
            "stream" => format!("/AcroForm << /Fields [] /XFA {packet} 0 R >>"),
            "array" => {
                let id = pdf.add(format!("<< /Fields [] /XFA {array} 0 R >>"));
                format!("/AcroForm {id} 0 R")
            }
            "inline" => format!("/AcroForm << /Fields [] /XFA [(template) {packet} 0 R] >>"),
            "null" => "/AcroForm << /Fields [] /XFA null >>".to_owned(),
            "unrelated" => format!("/XFA {packet} 0 R"),
            _ => String::new(),
        };
        pdf.finish_page(
            "BT /F1 10 Tf 12 160 Td (Please wait...) Tj ET",
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
            "",
            &form,
        )
    };
    let control = convert(&make("plain"));
    assert!(control.svg.contains("Please wait..."));
    for kind in ["plain", "null", "unrelated", "stream", "array", "inline"] {
        let input = make(kind);
        let converted = convert(&input);
        let expected = usize::from(matches!(kind, "stream" | "array" | "inline"));
        assert_eq!(converted.svg, control.svg, "{kind}");
        let warnings = |list: &[String]| list.iter().filter(|s| s.contains("XFA")).count();
        assert_eq!(warnings(&converted.warnings), expected, "{kind}");
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("form.pdf");
        fs::write(&path, &input).unwrap();
        let prompt =
            PreparedPrompt::load(&path, &ConvertOptions::default(), &PromptOptions::default())
                .unwrap()
                .build()
                .unwrap();
        assert_eq!(warnings(&prompt.warnings), expected, "{kind}");
        assert_eq!(prompt.pages[0].text[0].text, "Please wait...");
        assert!(
            !serde_json::to_string(&prompt)
                .unwrap()
                .contains("packet-marker")
        );
    }
}

#[test]
fn an_ordinary_acroform_widget_does_not_signal_xfa() {
    let mut pdf = PdfBuilder::new();
    let widget = pdf
        .add("<< /Type /Annot /Subtype /Widget /FT /Tx /T (ordinary) /Rect [10 10 60 30] /F 4 >>");
    let result = convert(&pdf.finish_page(
        "",
        "",
        &format!("/Annots [{widget} 0 R]"),
        &format!("/AcroForm << /Fields [{widget} 0 R] >>"),
    ));
    assert!(!result.warnings.iter().any(|s| s.contains("XFA")));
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
/// elements whose id starts with `prefix`, in document order. The writer
/// spells `matrix(1 0 0 1 e f)` as `translate(e f)`.
fn translations(svg: &str, prefix: &str) -> Vec<(f64, f64)> {
    svg.split(&format!("id=\"{prefix}"))
        .skip(1)
        .filter_map(|element| {
            let element = element.split('>').next()?;
            if let Some(translate) = element.split("transform=\"translate(").nth(1) {
                let values = translate
                    .split(')')
                    .next()?
                    .split_whitespace()
                    .filter_map(|value| value.parse::<f64>().ok())
                    .collect::<Vec<_>>();
                return (values.len() == 2).then(|| (values[0], values[1]));
            }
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
    let absolute = common::absolute(svg);
    assert!(
        absolute.contains("d=\"M 0 0 L 450 0 L 450 450 L 0 450 Z\""),
        "{svg}"
    );
    assert!(
        absolute.contains("d=\"M 0 0 L 250 0 L 250 250 L 0 250 Z\""),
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

/// Older Japanese, Chinese and Korean PDFs name a predefined CMap over a
/// legacy encoding, such as Shift_JIS behind `90ms-RKSJ-H`, and leave the
/// font out with no ToUnicode map. Their strings were read as UTF-16 and
/// came out as unrelated characters.
#[test]
fn decodes_text_in_legacy_cjk_cmaps() {
    let mut pdf = PdfBuilder::new();
    let descriptor = pdf.add(
        "<< /Type /FontDescriptor /FontName /MS-Mincho /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 709 /StemV 80 >>",
    );
    let mut fonts = String::new();
    for (key, encoding, ordering) in [
        ("J", "90ms-RKSJ-H", "Japan1"),
        ("E", "EUC-H", "Japan1"),
        ("G", "GBK-EUC-H", "GB1"),
        ("K", "KSCms-UHC-H", "Korea1"),
    ] {
        let descendant = pdf.add(format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /MS-Mincho /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 2 >> /FontDescriptor {descriptor} 0 R /DW 1000 >>"
        ));
        let font = pdf.add(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /MS-Mincho /Encoding /{encoding} /DescendantFonts [{descendant} 0 R] >>"
        ));
        fonts.push_str(&format!("/{key} {font} 0 R "));
    }
    // 日本語ABC in Shift_JIS and in EUC-JP, 中文 in GBK, 한국 in UHC.
    let bytes = pdf.finish_page(
        "BT /J 24 Tf 20 160 Td <93FA967B8CEA414243> Tj ET \
         BT /E 24 Tf 20 120 Td <C6FCCBDCB8EC414243> Tj ET \
         BT /G 24 Tf 20 80 Td <D6D0CEC4> Tj ET \
         BT /K 24 Tf 20 40 Td <C7D1B1B9> Tj ET",
        &format!("/Font << {fonts}>>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let svg = &converted.svg;
    for text in ["日本語ABC", "中文", "한국"] {
        assert!(svg.contains(&format!(">{text}</tspan>")), "{text}: {svg}");
    }
    assert_eq!(svg.matches(">日本語ABC</tspan>").count(), 2, "{svg}");
    // Ideographs advance one em and the ASCII letters half an em.
    assert!(svg.contains(r#"x="0 24 48 72 84 96""#), "{svg}");
    assert!(
        !converted
            .warnings
            .iter()
            .any(|warning| warning.contains("ToUnicode") || warning.contains("non-Identity")),
        "{:?}",
        converted.warnings
    );
}

/// A CJK font that the PDF only names, with these extra entries.
fn named_cjk_font(
    pdf: &mut PdfBuilder,
    base_font: &str,
    encoding: &str,
    descendant_extra: &str,
    extra: &str,
) -> usize {
    let descriptor = pdf.add(
        "<< /Type /FontDescriptor /FontName /X /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 709 /StemV 80 >>",
    );
    let descendant = pdf.add(format!(
        "<< /Type /Font /Subtype /CIDFontType0 /BaseFont {base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> /FontDescriptor {descriptor} 0 R /DW 1000 {descendant_extra} >>"
    ));
    pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont {base_font} /Encoding /{encoding} /DescendantFonts [{descendant} 0 R] {extra} >>"
    ))
}

/// Printers' PDFs name Ryumin or GothicBBB, show CIDs through Identity-H and
/// leave both the font and a ToUnicode map out. The CIDs were read as
/// UTF-16: 官報 came out as unrelated Greek and Latin letters.
#[test]
fn reads_the_cids_of_a_japanese_font_that_is_only_named() {
    let mut pdf = PdfBuilder::new();
    let font = named_cjk_font(&mut pdf, "/Ryumin-Light-Identity-H", "Identity-H", "", "");
    // 日本語、葛 and the half-width A and ｱ.
    let bytes = pdf.finish_page(
        "BT /J 20 Tf 20 100 Td <0CD40E8A07A0027A05C901080157> Tj ET",
        &format!("/Font << /J {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let svg = &converted.svg;
    assert!(svg.contains(">日本語、葛Aｱ</tspan>"), "{svg}");
    // With a Japanese font of its kind where Ryumin is not installed.
    assert!(
        svg.contains("&apos;Ryumin Light&apos;, &apos;Hiragino Mincho ProN&apos;"),
        "{svg}"
    );
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
}

/// Vertical text in a named font: a browser has only the horizontal form of
/// `、`, `「` and `ー`, so they are moved and turned to where they belong.
#[test]
fn puts_vertical_punctuation_in_its_place() {
    let mut pdf = PdfBuilder::new();
    let font = named_cjk_font(&mut pdf, "/GothicBBB-Medium-V", "V", "", "");
    // 日、「 as row and cell bytes of the CMap V.
    let bytes = pdf.finish_page(
        "BT /J 20 Tf 100 180 Td <467C21222156> Tj ET",
        &format!("/Font << /J {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let svg = &converted.svg;
    let transform = |text: &str| {
        let end = svg
            .find(&format!(">{text}</tspan>"))
            .unwrap_or_else(|| panic!("{text}: {svg}"));
        let start = svg[..end].rfind("transform=\"").unwrap() + 11;
        svg[start..].split('"').next().unwrap().to_owned()
    };
    // Half an em to the left of the line and 0.88 em down from its top.
    assert_eq!(transform("日"), "translate(90 37.6)");
    // 0.6 em to the right and up, from one em further down.
    assert_eq!(transform("、"), "translate(102 45.6)");
    assert_eq!(transform("「"), "matrix(0 1 -1 0 92.4 60)");
}

/// Shift_JIS font names, and Latin letters as wide as the font's `/W` says.
#[test]
fn reads_shift_jis_font_names_and_proportional_widths() {
    let mut pdf = PdfBuilder::new();
    // ＭＳ 明朝
    let font = named_cjk_font(
        &mut pdf,
        "/#82l#82r#20#96#BE#92#A9",
        "UniJIS-UCS2-H",
        "/W [1 [300 300] 34 [700 600]]",
        "",
    );
    let bytes = pdf.finish_page(
        "BT /J 20 Tf 20 100 Td <0041004265E5> Tj ET",
        &format!("/Font << /J {font} 0 R >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    assert!(svg.contains("&apos;ＭＳ 明朝&apos;"), "{svg}");
    assert!(svg.contains(r#"x="0 14 26""#), "{svg}");
}

/// ToUnicode maps written on one line, with a hole, and with an entry that
/// says nothing: the last two are filled from the character collection.
#[test]
fn reads_to_unicode_maps_whatever_their_line_breaks() {
    let mut pdf = PdfBuilder::new();
    let map = pdf.stream(
        "",
        b"begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 3 beginbfchar <0001> <0041> <0002><00420043> <0CD4> <0000> endbfchar 2 beginbfrange <0010> <0011> <0061> <0020> <0021> [<0078> <0079>] endbfrange endcmap",
    );
    let font = named_cjk_font(
        &mut pdf,
        "/MS-Mincho",
        "Identity-H",
        "",
        &format!("/ToUnicode {map} 0 R"),
    );
    let bytes = pdf.finish_page(
        "BT /J 20 Tf 20 100 Td <00010002001000110020002104650CD4> Tj ET",
        &format!("/Font << /J {font} 0 R >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    assert!(svg.contains(">ABCabxy亜日</tspan>"), "{svg}");
}

/// An embedded TrueType font behind a predefined CMap: the CMap gives the
/// CID, and `/CIDToGIDMap` its glyph. docsvg looked the character up in the
/// program's cmap, which such a subset need not have.
#[test]
fn draws_embedded_fonts_behind_predefined_cmaps() {
    let mut pdf = PdfBuilder::new();
    let file = pdf.stream("", &font_test_data::font_without_cmap());
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+X /Flags 4 /FontBBox [0 0 600 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {file} 0 R >>"
    ));
    // CID 3284 is 日; its glyph is the box.
    let mut glyphs = vec![0u8; 2 * 3285];
    glyphs[2 * 3284 + 1] = 1;
    let glyphs = pdf.stream("", &glyphs);
    let descendant = pdf.add(format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+X /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >> /FontDescriptor {descriptor} 0 R /DW 1000 /CIDToGIDMap {glyphs} 0 R >>"
    ));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+X /Encoding /90ms-RKSJ-H /DescendantFonts [{descendant} 0 R] >>"
    ));
    let bytes = pdf.finish_page(
        "BT /J 20 Tf 20 100 Td <93FA> Tj ET",
        &format!("/Font << /J {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let outline = converted
        .svg
        .split("id=\"pdf-text-outline-")
        .nth(1)
        .unwrap_or_else(|| panic!("no outline: {}", converted.svg));
    assert!(outline.contains("aria-label=\"日\""), "{outline}");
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
    // `matrix(1 0 0 1 e f)`, which the writer spells `translate(e f)`.
    let tag = text.split('>').next().unwrap();
    assert!(tag.contains(" transform=\"translate("), "{text}");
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

/// The same input byte is repeated in opposite order, and a colour-key
/// mask still refers to the input tint, not its transformed RGB value.
#[test]
fn single_ink_images_keep_all_tints_and_their_colour_key() {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"{ 1 exch sub dup dup }").unwrap();
    let function = encoder.finish().unwrap();
    let samples: Vec<_> = (0..=255).chain((0..=255).rev()).collect();
    for space in ["DeviceN [/Ink]", "Separation /Spot"] {
        let mut pdf = PdfBuilder::new();
        let tint = pdf.stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Filter /FlateDecode",
            &function,
        );
        let image = pdf.stream(
            &format!("/Type /XObject /Subtype /Image /Width 256 /Height 2 /BitsPerComponent 8 /ColorSpace [/{space} /DeviceRGB {tint} 0 R] /Mask [10 10]"),
            &samples,
        );
        let converted = convert(&pdf.finish_page(
            "q 200 0 0 100 0 0 cm /Im Do Q",
            &format!("/XObject << /Im {image} 0 R >>"),
            "",
            "",
        ));
        assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
        let png = first_png(&converted.svg).to_rgba8();
        assert_eq!(png.dimensions(), (256, 2));
        for (pixel, &sample) in png.pixels().zip(&samples) {
            let gray = 255 - sample;
            let alpha = if sample == 10 { 0 } else { 255 };
            assert_eq!(pixel.0, [gray, gray, gray, alpha], "{space} {sample}");
        }
    }
}

#[test]
fn two_ink_devicen_does_not_reuse_the_first_channel_alone() {
    let mut pdf = PdfBuilder::new();
    let tint = pdf.stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ 0 }",
    );
    let image = pdf.stream(
        &format!("/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace [/DeviceN [/A /B] /DeviceRGB {tint} 0 R]"),
        &[42, 5, 42, 180],
    );
    let converted = convert(&pdf.finish_page(
        "q 200 0 0 100 0 0 cm /Im Do Q",
        &format!("/XObject << /Im {image} 0 R >>"),
        "",
        "",
    ));
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    assert_eq!(
        first_png(&converted.svg).to_rgb8().as_raw(),
        &[42, 5, 0, 42, 180, 0]
    );
}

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

/// Free-form mesh vertices: a flag byte, 16-bit x and y over [0, 200], then
/// one byte per value.
fn mesh_vertices(vertices: &[(u8, f64, f64, &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    for (flag, x, y, values) in vertices {
        data.push(*flag);
        data.extend_from_slice(&((x / 200.0 * 65535.0) as u16).to_be_bytes());
        data.extend_from_slice(&((y / 200.0 * 65535.0) as u16).to_be_bytes());
        data.extend_from_slice(values);
    }
    data
}

/// The `fill="#RRGGBB"` colours of every mesh triangle in `svg`.
fn mesh_fills(svg: &str) -> Vec<(u8, u8, u8)> {
    svg.split("<path ")
        .filter(|element| element.contains("data-content-kind=\"mesh-triangle\""))
        .filter_map(|element| {
            let hex = element.split("fill=\"#").nth(1)?.get(..6)?;
            let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
            Some((channel(0)?, channel(2)?, channel(4)?))
        })
        .collect()
}

/// A mesh shading with a /Function stores one parametric value per vertex
/// and the function turns it into a colour. The vertices used to be read
/// as three colour components each, which ran past the data and drew
/// nothing.
#[test]
fn colours_mesh_vertices_through_the_shading_function() {
    let mut pdf = PdfBuilder::new();
    let shading = pdf.stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 200 0 200 0 1] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>",
        &mesh_vertices(&[
            (0, 20.0, 20.0, &[0]),
            (0, 180.0, 20.0, &[0]),
            (0, 100.0, 180.0, &[255]),
        ]),
    );
    let converted =
        convert(&pdf.finish_page("/S sh", &format!("/Shading << /S {shading} 0 R >>"), "", ""));
    assert!(
        !converted
            .warnings
            .iter()
            .any(|warning| warning.contains("no triangles")),
        "{:?}",
        converted.warnings
    );
    let fills = mesh_fills(&converted.svg);
    assert!(!fills.is_empty(), "{}", converted.svg);
    assert!(fills.iter().all(|&(_, green, _)| green == 0), "{fills:?}");
    assert!(
        fills.iter().any(|&(red, _, blue)| red > 200 && blue < 50),
        "{fills:?}"
    );
    assert!(
        fills.iter().any(|&(red, _, blue)| blue > 200 && red < 50),
        "{fills:?}"
    );
}

/// `sh` clips a shading to its /BBox; the mesh used to spill past it.
#[test]
fn clips_a_mesh_shading_to_its_bbox() {
    let mut pdf = PdfBuilder::new();
    let shading = pdf.stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 200 0 200 0 1 0 1 0 1] /BBox [50 50 150 150] /Background [0 0 0]",
        &mesh_vertices(&[
            (0, 20.0, 20.0, &[255, 0, 0]),
            (0, 180.0, 20.0, &[0, 255, 0]),
            (0, 100.0, 180.0, &[0, 0, 255]),
        ]),
    );
    let converted =
        convert(&pdf.finish_page("/S sh", &format!("/Shading << /S {shading} 0 R >>"), "", ""));
    let clip_id = converted
        .svg
        .split("<clipPath id=\"")
        .skip(1)
        .find(|clip| {
            common::absolute(clip.split("</clipPath>").next().unwrap())
                .contains(" d=\"M 50 50 L 150 50 L 150 150 L 50 150 Z\"")
        })
        .and_then(|clip| clip.split('"').next())
        .expect("a clip for the shading's BBox");
    let triangles = mesh_fills(&converted.svg).len();
    assert!(triangles > 0, "{}", converted.svg);
    let clipped = converted
        .svg
        .split(&format!("<g clip-path=\"url(#{clip_id})\">"))
        .skip(1)
        .filter_map(|rest| rest.split("</g>").next())
        .map(|group| mesh_fills(group).len())
        .sum::<usize>();
    assert_eq!(clipped, triangles, "{}", converted.svg);
    // /Background is for painting the shading as a pattern, not for `sh`.
    assert!(
        !mesh_fills(&converted.svg).contains(&(0, 0, 0)),
        "{}",
        converted.svg
    );
}

/// The `x`, `y` and `patternTransform` translation of the first pattern.
/// The writer leaves out an `x` or `y` of 0, the SVG default, and spells
/// `matrix(1 0 0 1 e f)` as `translate(e f)`.
fn first_pattern_tile(svg: &str) -> (String, String, (f64, f64)) {
    let pattern = svg.split("<pattern ").nth(1).expect("a pattern");
    let pattern = pattern.split('>').next().unwrap();
    let attribute = |name: &str| {
        pattern
            .split(&format!(" {name}=\""))
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .map(str::to_owned)
    };
    let transform = attribute("patternTransform").unwrap();
    let values = transform
        .trim_start_matches("matrix(")
        .trim_start_matches("translate(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(|value| value.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    let translation = match *values.as_slice() {
        [_, _, _, _, e, f] => (e, f),
        [e, f] if transform.starts_with("translate(") => (e, f),
        _ => panic!("{transform}"),
    };
    (
        attribute("x").unwrap_or_else(|| "0".into()),
        attribute("y").unwrap_or_else(|| "0".into()),
        translation,
    )
}

/// SVG draws a pattern's content relative to its tile's x/y corner, as
/// browsers do, while librsvg draws it at its own coordinates. A tile
/// that starts away from the origin was shifted and cut off in browsers,
/// so every tile now starts at the origin and the corner moves into the
/// pattern transform, which both read the same way.
#[test]
fn starts_pattern_tiles_at_the_origin() {
    let mut pdf = PdfBuilder::new();
    let shading = pdf.stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 200 0 200 0 1 0 1 0 1]",
        &mesh_vertices(&[
            (0, 40.0, 60.0, &[255, 0, 0]),
            (0, 180.0, 60.0, &[0, 255, 0]),
            (0, 100.0, 180.0, &[0, 0, 255]),
        ]),
    );
    let mesh = convert(&pdf.finish_page(
        "/Pattern cs /P scn 0 0 200 200 re f",
        &format!("/Pattern << /P << /PatternType 2 /Shading {shading} 0 R >> >>"),
        "",
        "",
    ));
    let (x, y, (e, f)) = first_pattern_tile(&mesh.svg);
    assert_eq!((x.as_str(), y.as_str()), ("0", "0"), "{}", mesh.svg);
    assert!(
        (e - 40.0).abs() < 0.5 && (f - 60.0).abs() < 0.5,
        "{}",
        mesh.svg
    );

    let mut pdf = PdfBuilder::new();
    let tile = pdf.stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [30 50 70 90] /XStep 40 /YStep 40 /Resources << >>",
        b"1 0 0 rg 30 50 20 20 re f",
    );
    let tiling = convert(&pdf.finish_page(
        "/Pattern cs /T scn 0 0 200 200 re f",
        &format!("/Pattern << /T {tile} 0 R >>"),
        "",
        "",
    ));
    let (x, y, (e, f)) = first_pattern_tile(&tiling.svg);
    assert_eq!((x.as_str(), y.as_str()), ("0", "0"), "{}", tiling.svg);
    assert!(
        (e - 30.0).abs() < 0.5 && (f - 50.0).abs() < 0.5,
        "{}",
        tiling.svg
    );
}

/// The `width`, `height` and `viewBox` of a page.
fn page_size(svg: &str) -> (String, String) {
    let root = svg.split("<svg ").nth(1).unwrap();
    let attribute = |name: &str| {
        root.split(&format!(" {name}=\""))
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned()
    };
    (attribute("width"), attribute("height"))
}

/// Viewers show the CropBox clipped to the MediaBox, whichever way round
/// its corners are given. A reversed CropBox shifted the page content off
/// the page, and one larger than the MediaBox grew the page.
#[test]
fn shows_the_crop_box_within_the_media_box() {
    let page = |crop_box: &str| {
        convert(&PdfBuilder::new().finish_page(
            "1 0 0 rg 60 60 20 20 re f",
            "",
            &format!("/CropBox [{crop_box}]"),
            "",
        ))
        .svg
    };
    let reversed = page("150 160 50 40");
    assert_eq!(
        page_size(&reversed),
        ("100pt".into(), "120pt".into()),
        "{reversed}"
    );
    // The square at (60, 60)-(80, 80) lands 10 pt from the left edge and
    // 80 pt from the top of a page that starts at (50, 40).
    // The path's own transform, matrix(1 0 0 -1 -50 160), is written into
    // its points: (60, 60)-(80, 80) becomes (10, 100)-(30, 80).
    let square = reversed
        .split("<path ")
        .nth(1)
        .and_then(|rest| rest.split("/>").next())
        .unwrap_or_else(|| panic!("{reversed}"));
    assert!(!square.contains("transform="), "{reversed}");
    assert!(
        common::absolute(&format!(" {square}"))
            .contains(" d=\"M 10 100 L 30 100 L 30 80 L 10 80 Z\""),
        "{reversed}"
    );

    let larger = page("-50 -50 150 300");
    assert_eq!(
        page_size(&larger),
        ("150pt".into(), "200pt".into()),
        "{larger}"
    );

    let outside = page("300 300 400 400");
    assert_eq!(
        page_size(&outside),
        ("200pt".into(), "200pt".into()),
        "{outside}"
    );
}

/// The soft-mask group paired with the mask definition `mask_id`.
fn mask_definition<'a>(svg: &'a str, mask_id: &str) -> &'a str {
    svg.split(&format!("<mask id=\"{mask_id}\""))
        .nth(1)
        .and_then(|rest| rest.split("</mask>").next())
        .expect("the mask definition")
}

/// A luminosity soft mask takes its backdrop colour /BC wherever the group
/// paints nothing, outside the group's BBox too, and /TR applies to that
/// backdrop as well. The backdrop used to be cut to the BBox, and without
/// /BC a /TR saw transparency rather than the black default backdrop.
#[test]
fn paints_the_soft_mask_backdrop_across_the_whole_page() {
    let page = |soft_mask: &str| {
        let mut pdf = PdfBuilder::new();
        let group = pdf.stream(
            "/Type /XObject /Subtype /Form /BBox [50 50 150 150] /Group << /S /Transparency /CS /DeviceGray >>",
            b"0 g 60 60 20 20 re f",
        );
        convert(&pdf.finish_page(
            "/M gs 1 0 0 rg 0 0 200 200 re f",
            &format!(
                "/ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R {soft_mask} >> >> >>"
            ),
            "",
            "",
        ))
        .svg
    };
    let backdrop_colour = |svg: &str| {
        let mask = mask_definition(svg, "pdf-mask-1-1");
        let backdrop = mask
            .split("<path id=\"pdf-mask-1-1-backdrop\"")
            .nth(1)
            .expect("a backdrop")
            .split("/>")
            .next()
            .unwrap();
        assert!(
            common::absolute(backdrop).contains(" d=\"M 0 0 L 200 0 L 200 200 L 0 200 Z\""),
            "{mask}"
        );
        // The backdrop sits outside the BBox clip.
        let clip_at = mask.find("clip-path=").expect("a BBox clip");
        assert!(
            mask.find("pdf-mask-1-1-backdrop").unwrap() < clip_at,
            "{mask}"
        );
        backdrop
            .split("fill=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned()
    };
    assert_eq!(backdrop_colour(&page("/BC [1]")), "#FFFFFF");
    assert_eq!(
        backdrop_colour(&page(
            "/TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>"
        )),
        "#000000"
    );
    assert!(!page("").contains("pdf-mask-1-1-backdrop"));
}

/// A symbolic font with no /Encoding picks glyphs by the code itself, so
/// a code StandardEncoding leaves undefined still names a glyph: 0xF0 in
/// Wingdings is an arrow. It used to become a replacement character.
#[test]
fn passes_codes_of_unembedded_symbolic_fonts_through() {
    let mut pdf = PdfBuilder::new();
    let descriptor = pdf.add(
        "<< /Type /FontDescriptor /FontName /Wingdings-Regular /Flags 4 /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 >>",
    );
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings-Regular /FontDescriptor {descriptor} 0 R >>"
    ));
    let converted = convert(&pdf.finish_page(
        "BT /F1 24 Tf 20 100 Td <F041> Tj ET",
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
        "",
    ));
    assert!(
        converted.svg.contains("aria-label=\"\u{f0}A\""),
        "{}",
        converted.svg
    );
    assert!(
        !converted
            .warnings
            .iter()
            .any(|warning| warning.contains("replacement")),
        "{:?}",
        converted.warnings
    );
}

/// A page whose annotations draw their appearance streams: each entry is
/// the annotation dictionary without /AP, then the `/AP` value, in which
/// `{N}` and `{D}` stand for appearance streams that fill their BBox in
/// red and in blue.
fn appearance_page(annotations: &[(&str, &str)], page_extra: &str) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let red = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20]",
        b"1 0 0 rg 0 0 40 20 re f",
    );
    let blue = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20]",
        b"0 0 1 rg 0 0 40 20 re f",
    );
    let ids = annotations
        .iter()
        .map(|(annotation, appearance)| {
            let appearance = appearance
                .replace("{N}", &format!("{red} 0 R"))
                .replace("{D}", &format!("{blue} 0 R"));
            pdf.add(format!("<< /Type /Annot {annotation} /AP {appearance} >>"))
        })
        .collect::<Vec<_>>();
    let annots = ids
        .iter()
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    pdf.finish_page("", "", &format!("/Annots [{annots}] {page_extra}"), "")
}

/// Viewers draw an Invisible (1) annotation that has an appearance and
/// leave out Hidden (2) and NoView (32) ones. Invisible ones used to be
/// left out as well.
#[test]
fn follows_the_annotation_visibility_flags() {
    let shown = |flags: u32| {
        let converted = convert(&appearance_page(
            &[(
                &format!("/Subtype /Square /Rect [10 10 50 30] /F {flags}"),
                "<< /N {N} >>",
            )],
            "",
        ));
        converted.svg.contains("#FF0000")
    };
    assert!(shown(4));
    assert!(shown(1 | 4));
    assert!(!shown(2 | 4));
    assert!(!shown(32 | 4));
}

/// Without /AS, an appearance state dictionary is drawn in its Off state,
/// or in its only state; a state named by /AS must exist. docsvg used to
/// draw whichever state came first.
#[test]
fn draws_the_off_state_when_an_annotation_has_no_appearance_state() {
    let draws = |annotation: &str, appearance: &str| {
        let svg = convert(&appearance_page(&[(annotation, appearance)], "")).svg;
        (svg.contains("#FF0000"), svg.contains("#0000FF"))
    };
    let widget = "/Subtype /Widget /FT /Btn /Rect [10 10 50 30] /F 4";
    assert_eq!(
        draws(widget, "<< /N << /Yes {N} /Off {D} >> >>"),
        (false, true)
    );
    assert_eq!(draws(widget, "<< /N << /Yes {N} >> >>"), (true, false));
    assert_eq!(
        draws(
            &format!("{widget} /AS /Yes"),
            "<< /N << /Yes {N} /Off {D} >> >>"
        ),
        (true, false)
    );
    assert_eq!(
        draws(
            &format!("{widget} /AS /Missing"),
            "<< /N << /Yes {N} /Off {D} >> >>"
        ),
        (false, false)
    );
}

/// An appearance whose BBox has no area draws nothing, as in PDF viewers.
/// Its content used to be drawn.
#[test]
fn draws_nothing_for_an_appearance_with_an_empty_bbox() {
    let mut pdf = PdfBuilder::new();
    let flat = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 0]",
        b"1 0 0 rg 0 0 200 200 re f",
    );
    let annotation = pdf.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [10 10 50 30] /F 4 /AP << /N {flat} 0 R >> >>"
    ));
    let svg = convert(&pdf.finish_page("", "", &format!("/Annots [{annotation} 0 R]"), "")).svg;
    assert!(!svg.contains("#FF0000"), "{svg}");
}

/// The matrix that takes the red appearance's `0 0 40 20 re` to the page,
/// read from its path element: the path's `transform` (identity if none)
/// applied to its points. The writer applies a mirroring transform to the
/// points themselves, so the matrix is read off the rectangle's corners
/// (0, 0), (40, 0) and (0, 20) rather than from the attribute alone.
fn appearance_matrix(path: &str) -> Vec<f64> {
    let transform = path
        .split(" transform=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .map_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |transform| {
            let (name, values) = transform.trim_end_matches(')').split_once('(').unwrap();
            let values = values
                .split_whitespace()
                .map(|value| value.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            match (name, values.as_slice()) {
                ("matrix", &[a, b, c, d, e, f]) => [a, b, c, d, e, f],
                ("translate", &[e, f]) => [1.0, 0.0, 0.0, 1.0, e, f],
                _ => panic!("{path}"),
            }
        });
    let absolute = common::absolute(&format!(" {path}"));
    let d = absolute
        .split(" d=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap();
    // "M x0 y0 L x1 y1 L x2 y2 L x3 y3 Z"
    let numbers = d
        .split_whitespace()
        .filter_map(|token| token.parse::<f64>().ok())
        .collect::<Vec<_>>();
    assert_eq!(numbers.len(), 8, "{path}");
    let [a, b, c, d, e, f] = transform;
    let page = |x: f64, y: f64| (a * x + c * y + e, b * x + d * y + f);
    let origin = page(numbers[0], numbers[1]);
    let x_end = page(numbers[2], numbers[3]);
    let y_end = page(numbers[6], numbers[7]);
    // The far corner (40, 20) closes the parallelogram, so the corners are
    // in `re` order.
    let far = page(numbers[4], numbers[5]);
    assert!(
        (far.0 - (x_end.0 + y_end.0 - origin.0)).abs() < 1e-6
            && (far.1 - (x_end.1 + y_end.1 - origin.1)).abs() < 1e-6,
        "{path}"
    );
    vec![
        (x_end.0 - origin.0) / 40.0,
        (x_end.1 - origin.1) / 40.0,
        (y_end.0 - origin.0) / 20.0,
        (y_end.1 - origin.1) / 20.0,
        origin.0,
        origin.1,
    ]
}

/// A NoRotate (16) annotation stays upright on a rotated page, turned
/// about the upper-left corner of its rectangle, as viewers show it. It
/// used to rotate with the page.
#[test]
fn keeps_no_rotate_annotations_upright_on_rotated_pages() {
    let path_matrix = |flags: u32| {
        let svg = convert(&appearance_page(
            &[(
                &format!("/Subtype /Square /Rect [10 10 50 30] /F {flags}"),
                "<< /N {N} >>",
            )],
            "/Rotate 90",
        ))
        .svg;
        let path = svg
            .split("<path")
            .find(|element| element.contains("#FF0000"))
            .unwrap_or_else(|| panic!("{svg}"))
            .split("/>")
            .next()
            .unwrap()
            .to_owned();
        appearance_matrix(&path)
    };
    // The page is turned a quarter turn: the rotating annotation's matrix
    // has no x-scale, the upright one has no shear.
    let rotated = path_matrix(4);
    assert!(rotated[0].abs() < 1e-6, "{rotated:?}");
    let upright = path_matrix(4 | 16);
    assert!(
        upright[1].abs() < 1e-6 && upright[2].abs() < 1e-6,
        "{upright:?}"
    );
    // Upright: x to the right, PDF y up (SVG y down).
    assert!(upright[0] > 0.0 && upright[3] < 0.0, "{upright:?}");
    // The appearance's upper-left corner (0, 20) lands where the page
    // rotation puts the rectangle's upper-left corner (10, 30): x = 30,
    // y = 10 on the rotated 200 x 200 page.
    let corner = (
        upright[2] * 20.0 + upright[4],
        upright[3] * 20.0 + upright[5],
    );
    assert!((corner.0 - 30.0).abs() < 1e-6, "{upright:?}");
    assert!((corner.1 - 10.0).abs() < 1e-6, "{upright:?}");
}

/// Type3 glyphs whose codes lie outside FirstChar..LastChar advance by
/// zero, and /Widths entries past LastChar are ignored. They used to
/// advance by 500 units and by the stray entries.
#[test]
fn ignores_type3_widths_outside_first_and_last_char() {
    let mut pdf = PdfBuilder::new();
    let bar = pdf.stream("", b"10 0 0 0 8 8 d1 0 0 8 4 re f");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a {bar} 0 R >> /Encoding << /Differences [97 /a /a /a] >> /FirstChar 97 /LastChar 98 /Widths [10 5 40] >>"
    ));
    let bytes = pdf.finish_page(
        "BT /T3 20 Tf 10 50 Td (abca) Tj ET",
        &format!("/Font << /T3 {font} 0 R >>"),
        "",
        "",
    );
    let converted = convert(&bytes);
    let glyphs = translations(&converted.svg, "pdf-path-");
    assert_eq!(glyphs.len(), 4, "{}", converted.svg);
    let advances = glyphs
        .windows(2)
        .map(|pair| pair[1].0 - pair[0].0)
        .collect::<Vec<_>>();
    // a = 10 units (20 pt), b = 5 units (10 pt), c is past LastChar: 0.
    for (advance, expected) in advances.iter().zip([20.0, 10.0, 0.0]) {
        assert!((advance - expected).abs() < 1e-6, "{advances:?}");
    }
}

/// Opening `<g>` elements that enclose each line of `svg` containing
/// `needle`, outermost first.
fn enclosing_groups(svg: &str, needle: &str) -> Vec<Vec<String>> {
    let mut open = Vec::new();
    let mut found = Vec::new();
    for line in svg.lines().map(str::trim) {
        if line.contains(needle) {
            found.push(open.clone());
        }
        if line.starts_with("</g>") {
            open.pop();
        } else if line.starts_with("<g") && !line.ends_with("/>") {
            open.push(line.to_owned());
        }
    }
    found
}

/// A blend mode applies to what is beneath: a clipped group blends only
/// with its own empty backdrop in browsers. A Form XObject (clipped to its
/// BBox) drawn under /BM Multiply used to come out as Normal.
#[test]
fn blends_clipped_content_with_what_is_beneath() {
    let mut pdf = PdfBuilder::new();
    let form = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency /I true >>",
        b"1 1 0 rg 50 50 100 100 re f",
    );
    let bytes = pdf.finish_page(
        "0 0 1 rg 0 0 200 200 re f /M gs /Fm Do 0 W n /M gs 1 0 0 rg 0 0 100 100 re f",
        &format!("/XObject << /Fm {form} 0 R >> /ExtGState << /M << /BM /Multiply >> >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    let blended = enclosing_groups(&svg, "mix-blend-mode:multiply");
    assert_eq!(blended.len(), 2, "{svg}");
    for groups in blended {
        assert!(
            groups.iter().all(|group| !group.contains("clip-path")),
            "{groups:?}\n{svg}"
        );
    }
}

/// Shape annotations without /C have a black border in PDF viewers; an
/// empty /C means no border. docsvg drew no border without /C.
#[test]
fn draws_shape_annotations_without_a_colour_in_black() {
    let svg = |colour: &str| {
        convert(&annotation_page(
            &[&format!(
                "/Subtype /Circle /Rect [20 20 180 180] /BS << /W 4 >> {colour}"
            )],
            "",
        ))
        .svg
    };
    assert!(svg("").contains("stroke=\"#000000\""), "{}", svg(""));
    assert!(
        !svg("/C []").contains("stroke=\"#000000\""),
        "{}",
        svg("/C []")
    );
}

/// With /CA below 1, a filled and bordered square is one shape in PDF
/// viewers: the interior is filled inside the border, so the border does
/// not darken where it would overlap it.
#[test]
fn fills_translucent_shape_annotations_inside_their_border() {
    let svg = convert(&annotation_page(
        &["/Subtype /Square /Rect [10 10 110 110] /C [0 0 0] /IC [0 1 0] /CA 0.5 /BS << /W 10 >>"],
        "",
    ))
    .svg;
    // The border runs from 15 to 105; the interior starts at its inner edge.
    // The paths carry the page's y flip, matrix(1 0 0 -1 0 200), which
    // the writer applies to their points: the PDF coordinates below are
    // mirrored by `flip_y`, and no transform is left on the page.
    assert!(!svg.contains("transform="), "{svg}");
    assert!(
        common::absolute(&svg).contains(&format!(
            "d=\"{}\"",
            flip_y("M 20 20 L 100 20 L 100 100 L 20 100 Z")
        )),
        "{svg}"
    );
}

/// A line annotation's /LL moves the line sideways, with leader lines from
/// its end points that /LLE carries past it. Both were ignored.
#[test]
fn draws_leader_lines_of_line_annotations() {
    let svg = convert(&annotation_page(
        &["/Subtype /Line /Rect [10 10 190 190] /L [20 50 180 50] /LL 30 /LLE 5 /C [0 0 1] /BS << /W 2 >>"],
        "",
    ))
    .svg;
    // The paths carry the page's y flip, matrix(1 0 0 -1 0 200), which
    // the writer applies to their points: the PDF coordinates below are
    // mirrored by `flip_y`, and no transform is left on the page.
    assert!(!svg.contains("transform="), "{svg}");
    let absolute = common::absolute(&svg);
    assert!(absolute.contains(&flip_y("M 20 80 L 180 80")), "{svg}");
    assert!(absolute.contains(&flip_y("M 20 50 L 20 85")), "{svg}");
    assert!(absolute.contains(&flip_y("M 180 50 L 180 85")), "{svg}");
}

/// A Type3 glyph described with d1 is a shape in the colour of the text:
/// its own colour operators are ignored. They used to recolour it.
#[test]
fn ignores_colour_operators_in_uncoloured_type3_glyphs() {
    let mut pdf = PdfBuilder::new();
    let glyph = pdf.stream("", b"1000 0 0 0 800 800 d1 1 0 0 rg 0 0 800 800 re f");
    let coloured = pdf.stream("", b"1000 0 d0 0 1 0 rg 0 0 800 800 re f");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R /b {coloured} 0 R >> /Encoding << /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [1000 1000] >>"
    ));
    let bytes = pdf.finish_page(
        "0 0 1 rg BT /T3 40 Tf 20 80 Td (ab) Tj ET",
        &format!("/Font << /T3 {font} 0 R >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    assert!(svg.contains("#0000FF"), "{svg}");
    assert!(!svg.contains("#FF0000"), "{svg}");
    // d0 glyphs keep their own colour.
    assert!(svg.contains("#00FF00"), "{svg}");
}

/// The same name-keyed square CFF in an OpenType wrapper (fontTools).
const NAME_KEYED_SQUARE_OTF: &str = "4f54544f0009008000030010434646207823bb9400000214000000574f532f3240f6419c0000010000000060636d6170000c0046000001c80000002c68656164616e42700000009c0000003668686561057a01f6000000d400000024686d747802bc00000000026c000000066d61787000025000000000f8000000066e616d658f2a8cec0000016000000066706f737400030000000001f400000020000100000001000082e7a3305f0f3cf5000303e8000000000000000000000000000000000064000001f40190000000030002000000000000000100000320ff38000002580064006401f40001000000000000000000000000000000010000500000020000000302580190000500040000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000003f3f3f3f000000000000000000000000000000000000000000000000000000000000002000000000000400360001000000000001000900000001000000000002000700090003000104090001001200100003000104090002000e00225371756172654f5446526567756c6172005300710075006100720065004f005400460052006500670075006c00610072000000000002000000030000001400030001000000140004001800000002000200000000ffff0000ffff00010000000300000000000000000000000000000000000000000000000000000000000001000401000101010a5371756172654f54460001010112f81c02ef8bf888f82405ca0f8be212cd110002010107107371756172655371756172654f54460000000187000201010410f8ec0ef8ecef16f824f824fc24070e000258000000640000";

fn hex_program(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

/// A page showing `text` in a CIDFontType0 with `program` embedded as
/// `/FontFile3 /Subtype file_subtype` and `encoding` as its /Encoding: a
/// name, or the program of an embedded CMap stream.
fn cid_cff_page(program: &[u8], file_subtype: &str, encoding: &str, text: &str) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let file = pdf.stream(&format!("/Subtype /{file_subtype}"), program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /SquareCFF /Flags 4 /FontBBox [0 0 600 600] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 600 /StemV 80 /FontFile3 {file} 0 R >>"
    ));
    let descendant = pdf.add(format!(
        "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /SquareCFF /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {descriptor} 0 R /DW 600 >>"
    ));
    let encoding = if !encoding.contains("begincmap") {
        encoding.to_owned()
    } else {
        let cmap = pdf.stream(
            "/Type /CMap /CMapName /Test /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>",
            encoding.as_bytes(),
        );
        format!("{cmap} 0 R")
    };
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /SquareCFF /Encoding {encoding} /DescendantFonts [{descendant} 0 R] >>"
    ));
    pdf.finish_page(
        &format!("BT /F1 50 Tf 20 80 Td {text} Tj ET"),
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
        "",
    )
}

/// Glyph squares in the outlined text of `svg`: closed subpaths of the
/// text outline, whose square spans 0.4 em.
fn outlined_squares(svg: &str) -> usize {
    svg.split("id=\"pdf-text-outline-")
        .skip(1)
        .filter_map(|element| element.split("d=\"").nth(1)?.split('"').next())
        .map(|d| d.matches('Z').count())
        .sum()
}

/// A name-keyed CFF in an OpenType wrapper reads CIDs as glyph indices,
/// like a bare one. Its empty CID map made every glyph .notdef.
#[test]
fn outlines_cid_text_drawn_with_a_name_keyed_opentype_cff() {
    let svg = convert(&cid_cff_page(
        &hex_program(NAME_KEYED_SQUARE_OTF),
        "OpenType",
        "/Identity-H",
        "<00010001>",
    ))
    .svg;
    assert_eq!(outlined_squares(&svg), 2, "{svg}");
}

/// An embedded CMap splits text into codes of the lengths its codespaces
/// give and maps them to CIDs; one-byte <41> and two-byte <8141> both name
/// the square here. Every two bytes used to be read as a CID.
#[test]
fn reads_text_through_an_embedded_cmap_with_mixed_code_lengths() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange\n\
        1 begincidchar <41> 1 endcidchar\n\
        1 begincidrange <8141> <8142> 1 endcidrange\n\
        endcmap CMapName currentdict /CMap defineresource pop end end";
    let svg = convert(&cid_cff_page(
        &hex_program(NAME_KEYED_SQUARE_OTF),
        "OpenType",
        cmap,
        "<41814141>",
    ))
    .svg;
    assert_eq!(outlined_squares(&svg), 3, "{svg}");
}

/// A luminosity soft mask weighs its colours 0.30, 0.59 and 0.11, as PDF
/// viewers do; an SVG luminance mask weighs them 0.2125, 0.7154 and
/// 0.0721. Red in the mask group used to let through 21% instead of 30%.
#[test]
fn weighs_luminosity_mask_colours_as_pdf_does() {
    let mut pdf = PdfBuilder::new();
    let group = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency /CS /DeviceRGB >>",
        b"1 0 0 rg 0 0 100 200 re f 0 1 0 rg 100 0 100 200 re f",
    );
    let bytes = pdf.finish_page(
        "/M gs 0 0 1 rg 0 0 200 200 re f",
        &format!("/ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R >> >> >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    let mask = svg
        .split("<mask")
        .nth(1)
        .and_then(|rest| rest.split("</mask>").next())
        .unwrap_or_else(|| panic!("{svg}"));
    // 0.30 * 255 = 77 (#4D) and 0.59 * 255 = 150 (#96).
    assert!(mask.contains("fill=\"#4D4D4D\""), "{mask}");
    assert!(mask.contains("fill=\"#969696\""), "{mask}");
    assert!(!mask.contains("#FF0000"), "{mask}");
}

/// A page showing `content` with `/F1`, a TrueType font embedded from
/// the shared test font: `A` is a 500-unit-wide box. `resources` adds
/// further objects and returns more resource entries.
fn embedded_truetype_page(
    content: &str,
    resources: impl FnOnce(&mut PdfBuilder) -> String,
) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let resources = resources(&mut pdf);
    let program = font_test_data::font(None, false, false);
    let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontBBox [0 0 600 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {file} 0 R >>"
    ));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Box /FirstChar 65 /LastChar 65 /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >>"
    ));
    pdf.finish_page(
        content,
        &format!("/Font << /F1 {font} 0 R >> {resources}"),
        "",
        "",
    )
}

#[test]
fn a_failed_quote_reports_index_limits_without_guessing_text_from_outlines() {
    use document_svg::sdk::{self, grounding};
    use serde_json::json;

    let mut pdf = PdfBuilder::new();
    let program = font_test_data::font(None, false, false);
    let file = pdf.stream("", &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /Box /FontFile2 {file} 0 R >>"
    ));
    let image = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[0],
    );
    let resources = format!(
        " /Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /Box /FirstChar 65 /LastChar 65 /Widths [500] /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >> /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /XObject << /Im {image} 0 R >> "
    );
    let outlined = "BT /F1 20 Tf 10 150 Td (A) Tj ET";
    let ordinary = "BT /F2 10 Tf 10 100 Td (12 mm) Tj ET";
    let mixed = format!("{outlined} {ordinary}");
    let contents = [
        outlined,
        "",
        "q 30 0 0 30 20 50 cm /Im Do Q",
        ordinary,
        &mixed,
        "10 10 40 40 re f",
    ];
    let pages = pdf.objects.len() + 1;
    pdf.add("");
    let mut kids = String::new();
    for content in contents {
        let stream = pdf.stream("", content.as_bytes());
        let id = pdf.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 200] /Resources << {resources} >> /Contents {stream} 0 R >>"
        ));
        kids.push_str(&format!("{id} 0 R "));
    }
    pdf.objects[pages - 1] = format!(
        "<< /Type /Pages /Count {} /Kids [{kids}] >>",
        contents.len()
    )
    .into_bytes();
    let root = pdf.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    let doc = sdk::index_bytes(
        "source.pdf",
        &pdf.serialize(root),
        &ConvertOptions::default(),
        Default::default(),
    )
    .unwrap();
    let indexes = doc.indexes();
    assert_eq!(indexes[0].text, "");
    assert_eq!(indexes[0].elements[0].alt_text.as_deref(), Some("A"));
    assert!(indexes[1].elements.is_empty());
    assert_eq!(
        indexes[2].elements[0].node_type,
        sdk::manifest::NodeType::Image
    );
    assert_eq!(indexes[4].text, "12 mm");
    let mut claims: Vec<_> = (1..=6)
        .map(|page| {
            json!({
                "id":format!("q{page}"), "kind":"quoted", "text":"A",
                "citations":[{"page":page, "quote":{"exact":"A"}}]
            })
        })
        .collect();
    claims.extend([
        json!({"id":"elsewhere", "kind":"quoted", "text":"12 mm",
               "citations":[{"page":1,"quote":{"exact":"12 mm"}}]}),
        json!({"id":"numeric", "kind":"quoted", "text":"12 mm",
               "citations":[{"page":4,"quote":{"exact":"12 mm"}}], "values":[{"value":12,"unit":"mm"}]}),
        json!({"id":"path", "kind":"quoted", "text":"outline",
               "citations":[{"page":1,"elementIds":[indexes[0].elements[0].element_id]}]}),
    ]);
    let report = grounding::verify_value(
        &json!({"schemaVersion":"1.0","document":{"documentId":doc.manifest.document_id},"claims":claims}),
        &doc.manifest,
        &indexes,
    );
    for (i, claim) in report.claims.iter().take(6).enumerate() {
        assert_eq!(claim.status, grounding::ClaimStatus::QuoteNotFound);
        let message = claim.dropped[0].message.as_deref().unwrap();
        assert!(message.contains("indexed text"));
        assert_eq!(message.contains("PDF text outlines"), i == 0, "{message}");
    }
    let wrong = &report.claim("elsewhere").unwrap().dropped[0];
    assert_eq!(wrong.status, grounding::CitationStatus::WrongPage);
    assert!(
        wrong
            .message
            .as_deref()
            .unwrap()
            .contains("PDF text outlines")
    );
    assert_eq!(wrong.found_on.len(), 2);
    assert_eq!(
        report.claim("numeric").unwrap().status,
        grounding::ClaimStatus::Supported
    );
    assert_eq!(
        report.claim("path").unwrap().status,
        grounding::ClaimStatus::Supported
    );
}

fn outline_transforms(svg: &str) -> Vec<String> {
    svg.split("<path id=\"pdf-text-outline-")
        .skip(1)
        .map(|element| {
            element
                .split(" transform=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// A negative `Tf` size scales text space by a negative factor, which
/// turns the glyphs half a turn and runs the advance backwards, as in
/// poppler. The size was made positive, so the text came out upright.
#[test]
fn turns_text_with_a_negative_font_size_half_a_turn() {
    let svg = convert(&embedded_truetype_page(
        "BT /F1 -40 Tf 100 150 Td (A) Tj /F1 40 Tf (A) Tj ET",
        |_| String::new(),
    ))
    .svg;
    assert_eq!(
        outline_transforms(&svg),
        ["matrix(-40 0 0 40 100 50)", "matrix(40 0 0 -40 80 50)"],
        "{svg}"
    );
}

/// A pattern is defined in the space of the CTM, but an outlined glyph
/// is drawn in glyph space, so the pattern has to be rebased onto it.
/// Without that the tiles grew with the font size and a 20-point checker
/// pattern under 40-point text filled every glyph with one colour.
#[test]
fn tiles_pattern_fills_of_outlined_text_in_page_space() {
    let svg = convert(&embedded_truetype_page(
        "/Pattern cs /P scn BT /F1 40 Tf 20 100 Td (A) Tj ET",
        |pdf| {
            let tile = pdf.stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>",
                b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f",
            );
            format!("/Pattern << /P {tile} 0 R >>")
        },
    ))
    .svg;
    let outline = svg
        .split("<path id=\"pdf-text-outline-")
        .nth(1)
        .expect("an outline");
    let scale = pattern_fill_scale(&svg, outline);
    assert!((scale - 1.0 / 40.0).abs() < 1e-6, "{svg}");
}

/// The horizontal scale of the pattern that the first `fill="url(#…)"`
/// in `element` refers to.
fn pattern_fill_scale(svg: &str, element: &str) -> f64 {
    let pattern_id = element
        .split("fill=\"url(#")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .expect("a pattern fill");
    let pattern = svg
        .split(&format!("<pattern id=\"{pattern_id}\""))
        .nth(1)
        .expect("the pattern definition");
    pattern
        .split(" patternTransform=\"matrix(")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse::<f64>().ok())
        .expect("a pattern transform")
}

/// The same holds for a Type3 glyph that takes the text's colour: the
/// glyph is drawn in glyph space (here 0.04 of a point per unit), so the
/// tiles grew 25-fold until the pattern was rebased onto it.
#[test]
fn tiles_pattern_fills_of_type3_text_in_page_space() {
    let mut pdf = PdfBuilder::new();
    let glyph = pdf.stream("", b"1000 0 0 0 800 800 d1 0 0 800 800 re f");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >>"
    ));
    let tile = pdf.stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>",
        b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f",
    );
    let svg = convert(&pdf.finish_page(
        "/Pattern cs /P scn BT /T3 40 Tf 20 80 Td (a) Tj ET",
        &format!("/Font << /T3 {font} 0 R >> /Pattern << /P {tile} 0 R >>"),
        "",
        "",
    ))
    .svg;
    let glyph = svg
        .split("<path ")
        .find(|element| element.contains("fill=\"url(#"))
        .expect("a glyph with a pattern fill");
    let scale = pattern_fill_scale(&svg, glyph);
    assert!((scale - 25.0).abs() < 1e-4, "{svg}");
}

/// Text drawn with a font that is not embedded is an SVG text element
/// placed by the text matrix, so a pattern fill is rebased onto it too.
/// Its tiles were shifted by the text position, which swapped the two
/// colours of a checker pattern under text at an odd multiple of half a
/// tile.
#[test]
fn tiles_pattern_fills_of_unembedded_text_in_page_space() {
    let mut pdf = PdfBuilder::new();
    let tile = pdf.stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>",
        b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f",
    );
    let svg = convert(&pdf.finish_page(
        "/Pattern cs /P scn BT /F1 40 Tf 30 100 Td (Tile) Tj ET",
        &format!(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /Pattern << /P {tile} 0 R >>"
        ),
        "",
        "",
    ))
    .svg;
    let text = svg.split("<text ").nth(1).expect("a text element");
    let pattern_id = text
        .split("fill=\"url(#")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .expect("a pattern fill");
    let pattern = svg
        .split(&format!("<pattern id=\"{pattern_id}\""))
        .nth(1)
        .expect("the pattern definition");
    assert!(
        pattern.contains(" patternTransform=\"matrix(1 0 0 -1 -30 100)\""),
        "{svg}"
    );
}

/// An Indexed image's samples are palette indices: without `/Decode`,
/// the default range is [0 2^bpc-1], the sample itself. docsvg used
/// [0 hival], so an 8-bit index into a four-colour palette was scaled by
/// 3/255 and every pixel drew palette entry 0. Two-bit images, where the
/// two ranges coincide, were right by accident. A colour-key `/Mask` on
/// such an image compares indices, so it keyed out the wrong pixels too.
#[test]
fn reads_eight_bit_indexed_samples_as_palette_indices() {
    let pixels = |mask: &str| {
        let mut pdf = PdfBuilder::new();
        let image = pdf.stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /BitsPerComponent 8 {mask}"
            ),
            b"\x00\x01\x02\x03",
        );
        let svg = convert(&pdf.finish_page(
            "q 100 0 0 100 50 50 cm /Im Do Q",
            &format!("/XObject << /Im {image} 0 R >>"),
            "",
            "",
        ))
        .svg;
        first_png(&svg)
            .to_rgba8()
            .pixels()
            .map(|pixel| pixel.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        pixels(""),
        [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255]
        ]
    );
    let keyed = pixels("/Mask [1 2]");
    assert_eq!(
        keyed.iter().map(|pixel| pixel[3]).collect::<Vec<_>>(),
        [255, 0, 0, 255]
    );
    assert_eq!((keyed[0], keyed[3]), ([255, 0, 0, 255], [255, 255, 0, 255]));
}

/// A soft mask with `/Matte` means the image's colours were stored
/// premultiplied towards the matte colour, and a viewer divides that back
/// out. docsvg used the stored colours, so a half-transparent pure red
/// came out as half-transparent dark red.
#[test]
fn divides_the_matte_out_of_preblended_soft_masked_images() {
    let mut pdf = PdfBuilder::new();
    let mask = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0 0 0]",
        b"\x80\x00",
    );
    let image = pdf.stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask {mask} 0 R"
        ),
        b"\x80\x00\x00\x00\x00\x80",
    );
    let svg = convert(&pdf.finish_page(
        "q 100 0 0 100 50 50 cm /Im Do Q",
        &format!("/XObject << /Im {image} 0 R >>"),
        "",
        "",
    ))
    .svg;
    let pixels = first_png(&svg)
        .to_rgba8()
        .pixels()
        .map(|pixel| pixel.0)
        .collect::<Vec<_>>();
    assert_eq!(pixels[0], [255, 0, 0, 128], "{svg}");
    // A fully transparent pixel keeps what was stored.
    assert_eq!(pixels[1][3], 0, "{svg}");
}

/// Line endings are laid out as poppler lays them out: six times the
/// border width (at most half the segment), arrows spreading 30° to each
/// side of their point, and circles and squares ending at the end point
/// on the inside of the line, which is cut back under them. docsvg drew
/// them at three times the width, centred on the end point, and PolyLine
/// annotations got no endings at all.
#[test]
fn draws_line_endings_as_poppler_sizes_and_places_them() {
    let converted = convert(&annotation_page(
        &[
            "/Subtype /Line /Rect [10 80 190 120] /L [20 100 180 100] /LE [/ClosedArrow /Circle] /IC [0 1 0] /C [1 0 0] /BS << /W 4 >>",
            "/Subtype /PolyLine /Rect [10 10 190 70] /Vertices [20 20 100 60 180 20] /LE [/OpenArrow /Square] /C [0 0 1] /BS << /W 2 >>",
        ],
        "",
    ));
    let svg = &converted.svg;
    // The paths carry the page's y flip, matrix(1 0 0 -1 0 200), which
    // the writer applies to their points: the PDF coordinates below are
    // mirrored by `flip_y`, and no transform is left on the page.
    assert!(!svg.contains("transform="), "{svg}");
    let absolute = common::absolute(svg);
    for expected in [
        // The line, cut back by the 24-point arrow and circle.
        format!("d=\"{}\"", flip_y("M 44 100 L 156 100")),
        // The arrow: 24 long, 24 tan 30° to each side.
        format!("d=\"{}", flip_y("M 44 86.14359 L 20 100 L 44 113.85641")),
        // The circle: 24 across, from 156 to the end point at 180.
        format!(
            "d=\"{}",
            flip_y("M 180 100 C 180 106.62742 174.62743 112 168 112")
        ),
        // The PolyLine, cut back by its 12-point square but not by the
        // open arrow, and the arrow's point at the first vertex.
        format!("d=\"{}\"", flip_y("M 20 20 L 100 60 L 169.26688 25.36656")),
        format!("{}\"", flip_y("L 20 20 L 27.63474 31.56334")),
        format!(
            "d=\"{}",
            flip_y("M 182.68327 25.36656 L 171.95016 30.73313 L 166.58359 20 L 177.31673 14.63344")
        ),
    ] {
        assert!(absolute.contains(&expected), "{expected}: {svg}");
    }
}

/// A FreeText annotation without an appearance stream has a border in the
/// colour of its `/DA` text, one point wide unless `/BS` or `/Border` says
/// otherwise, and `/C` fills the box, as in poppler. docsvg drew the text
/// alone.
#[test]
fn draws_the_box_of_free_text_annotations_without_an_appearance() {
    let converted = convert(&annotation_page(
        &[
            "/Subtype /FreeText /Rect [20 140 180 190] /Contents (Box) /DA (1 0 0 rg /Helv 12 Tf) /C [1 1 0]",
            "/Subtype /FreeText /Rect [20 20 180 70] /Contents (No border) /DA (0 0 1 rg /Helv 12 Tf) /BS << /W 0 >>",
        ],
        "",
    ));
    let svg = &converted.svg;
    let boxes = svg
        .split("<path ")
        .skip(1)
        .filter(|element| element.contains("data-content-kind"))
        .collect::<Vec<_>>();
    assert_eq!(boxes.len(), 1, "{svg}");
    let border = boxes[0].split("/>").next().unwrap();
    // The paths carry the page's y flip, matrix(1 0 0 -1 0 200), which
    // the writer applies to their points: the PDF coordinates below are
    // mirrored by `flip_y`, and no transform is left on the page.
    assert!(!border.contains("transform="), "{svg}");
    assert!(
        common::absolute(&format!(" {border}")).contains(&format!(
            "d=\"{}",
            flip_y("M 20.5 140.5 L 179.5 140.5 L 179.5 189.5 L 20.5 189.5")
        )),
        "{svg}"
    );
    assert!(boxes[0].contains("fill=\"#FFFF00\""), "{svg}");
    assert!(boxes[0].contains("stroke=\"#FF0000\""), "{svg}");
    // A width of 1 is the SVG default and is not written; the path sits
    // on the root, which sets no stroke width.
    assert!(!svg.contains("stroke-width"), "{svg}");
}

/// poppler draws the zigzag of a Squiggly annotation without an appearance
/// from a sixth of the line height down to the bottom edge of the quad, two
/// units per step. docsvg drew it 2.5 units tall, one unit above the edge.
#[test]
fn draws_squiggly_underlines_as_tall_as_poppler_draws_them() {
    let svg = convert(&annotation_page(
        &["/Subtype /Squiggly /Rect [50 180 350 220] /QuadPoints [50 220 350 220 50 180 350 180] /C [1 0 0]"],
        "",
    ))
    .svg;
    let path = svg
        .split("<path ")
        .skip(1)
        .find(|element| element.contains("stroke=\"#FF0000\""))
        .unwrap_or_else(|| panic!("{svg}"));
    let path = path.split("/>").next().unwrap();
    // Spelled out absolute; the zigzag's x positions and height do not
    // depend on the page's y flip, which the writer applies to the points.
    let absolute = common::absolute(&format!(" {path}"));
    let d = absolute
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let numbers = d
        .split(|c: char| c == ' ' || c.is_ascii_alphabetic())
        .filter_map(|token| token.parse::<f64>().ok())
        .collect::<Vec<_>>();
    let (xs, ys): (Vec<f64>, Vec<f64>) = numbers.chunks(2).map(|pair| (pair[0], pair[1])).unzip();
    assert_eq!(xs.len(), 151, "{d}");
    assert!(
        (xs[0] - 50.0).abs() < 1e-6 && (xs[1] - 52.0).abs() < 1e-6,
        "{d}"
    );
    assert!((xs[150] - 350.0).abs() < 1e-6, "{d}");
    let (low, high) = ys.iter().fold((f64::MAX, f64::MIN), |(low, high), &y| {
        (low.min(y), high.max(y))
    });
    assert!((high - low - 40.0 / 6.0).abs() < 1e-3, "{d}");
    // A width of 1 is the SVG default and is not written; the path sits
    // on the root, which sets no stroke width.
    assert!(!svg.contains("stroke-width"), "{svg}");
}

/// A subpath that never leaves its point is stroked only with round caps
/// (ISO 32000-1, 8.5.3.2); with square caps PDF draws nothing, as poppler
/// does, where SVG draws a square. docsvg passed such subpaths through.
#[test]
fn strokes_no_square_caps_on_subpaths_that_never_move() {
    let svg = convert(&PdfBuilder::new().finish_page(
        "20 w 2 J 10 10 m 10 10 l S 30 30 m 30 30 l 60 30 m 90 30 l S \
         1 J 150 150 m 150 150 l S",
        "",
        "",
        "",
    ))
    .svg;
    let paths = svg
        .split("<path ")
        .skip(1)
        .filter_map(|element| {
            let element = element.split("/>").next()?;
            assert!(!element.contains("transform="), "{svg}");
            common::absolute(&format!(" {element}"))
                .split(" d=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    // The paths carry the page's y flip, matrix(1 0 0 -1 0 200), which
    // the writer applies to their points: the PDF coordinates below are
    // mirrored by `flip_y`, and no transform is left on the page.
    assert_eq!(
        paths,
        [flip_y("M 60 30 L 90 30"), flip_y("M 150 150 L 150 150")],
        "{svg}"
    );
}

/// An embedded TrueType CID font shown through Identity-H with no
/// ToUnicode: its codes are glyph indices, not UTF-16. Its family is a
/// browser font, so the codes used to be written out as text in it, and
/// glyphs 1 and 3 came out as control characters instead of "AB".
#[test]
fn draws_an_identity_cid_font_without_to_unicode_from_its_own_glyphs() {
    let mut pdf = PdfBuilder::new();
    let program = font_test_data::font(None, false, false);
    let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+Helvetica /Flags 32 /FontBBox [0 0 600 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {file} 0 R >>"
    ));
    let descendant = pdf.add(format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+Helvetica /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 500 /FontDescriptor {descriptor} 0 R >>"
    ));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+Helvetica /Encoding /Identity-H /DescendantFonts [{descendant} 0 R] >>"
    ));
    let svg = convert(&pdf.finish_page(
        "BT /F1 40 Tf 20 100 Td <00010003> Tj ET",
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
        "",
    ))
    .svg;
    assert!(svg.contains("id=\"pdf-text-outline-"), "{svg}");
    assert!(svg.contains("aria-label=\"AB\""), "{svg}");
    assert!(!svg.contains("&#x1;") && !svg.contains('\u{1}'), "{svg}");
}

/// Some generators write /BaseFont as a string rather than a name and
/// leave /Encoding out (pdf.js issue 1350). The font then had no family
/// but the stand-in Arial stack, so its embedded program was passed over
/// for a system font and every code decoded as a replacement character
/// through an empty ToUnicode CMap: the page drew as rows of diamonds.
#[test]
fn draws_an_embedded_font_whose_base_font_is_not_a_name() {
    let mut pdf = PdfBuilder::new();
    let program = font_test_data::font(None, false, false);
    let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName (Box) /Flags 4 /FontBBox [0 0 600 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {file} 0 R >>"
    ));
    let to_unicode = pdf.stream(
        "",
        b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
          1 begincodespacerange <00> <FF> endcodespacerange\n\
          0 beginbfchar\nendbfchar\nendcmap CMapName currentdict /CMap defineresource pop end end",
    );
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont (Box) /FirstChar 65 /LastChar 65 /Widths [500] /ToUnicode {to_unicode} 0 R /FontDescriptor {descriptor} 0 R >>"
    ));
    let bytes = pdf.finish_page(
        "BT /F1 40 Tf 20 100 Td (A) Tj ET",
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
        "",
    );
    let svg = convert(&bytes).svg;
    assert_eq!(outline_transforms(&svg).len(), 1, "{svg}");
    assert!(!svg.contains('\u{fffd}'), "{svg}");
}

/// A two-page, 200 x 140 document whose first page carries one Link
/// annotation, `/Subtype /Link /Rect [30 60 130 88] /Border [0 0 0]` plus
/// `link_extra`, that jumps to the second page. `{appearance}` and
/// `{page2}` in `link_extra` name the blue 100 x 28 appearance form and the
/// second page.
fn link_document(link_extra: &str) -> Vec<u8> {
    let mut pdf = PdfBuilder::new();
    let appearance = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 28]",
        b"0 0.3 0.8 rg 0 0 100 28 re f",
    );
    // Objects that follow: the annotation, both pages' contents and
    // dictionaries, the page tree and the catalog.
    let annotation = appearance + 1;
    let first_content = annotation + 1;
    let first_page = first_content + 1;
    let second_content = first_page + 1;
    let second_page = second_content + 1;
    let pages = second_page + 1;
    let link_extra = link_extra
        .replace("{appearance}", &appearance.to_string())
        .replace("{page2}", &second_page.to_string());
    assert_eq!(
        pdf.add(format!(
            "<< /Type /Annot /Subtype /Link /Rect [30 60 130 88] /Border [0 0 0] {link_extra} >>"
        )),
        annotation
    );
    assert_eq!(pdf.stream("", b""), first_content);
    assert_eq!(
        pdf.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 140] /Resources << >> /Contents {first_content} 0 R /Annots [{annotation} 0 R] >>"
        )),
        first_page
    );
    assert_eq!(pdf.stream("", b""), second_content);
    assert_eq!(
        pdf.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 140] /Resources << >> /Contents {second_content} 0 R >>"
        )),
        second_page
    );
    pdf.add(format!(
        "<< /Type /Pages /Kids [{first_page} 0 R {second_page} 0 R] /Count 2 >>"
    ));
    let root = pdf.add(format!("<< /Type /Catalog /Pages {pages} 0 R >>"));
    pdf.serialize(root)
}

/// The fill colour `0 0.3 0.8 rg` of the link appearance.
const LINK_BLUE: &str = "fill=\"#004DCC\"";

/// The SVG elements of `svg` that carry `marker`, each from its `<` to its
/// closing `>`.
fn elements_with<'a>(svg: &'a str, marker: &str) -> Vec<&'a str> {
    svg.match_indices(marker)
        .map(|(at, _)| {
            let start = svg[..at].rfind('<').unwrap();
            let end = at + svg[at..].find('>').unwrap() + 1;
            &svg[start..end]
        })
        .collect()
}

/// A Link annotation that carries an explicit normal appearance (here a
/// badge pointing to the next page) used to be skipped outright, so the
/// badge vanished. Its `/AP /N` is now drawn at its `/Rect` like any other
/// annotation's (ISO 32000-1 12.5.5); the link itself is not followed.
#[test]
fn draws_a_link_annotations_explicit_normal_appearance() {
    let converted = convert(&link_document(
        "/Dest [{page2} 0 R /Fit] /F 4 /AP << /N {appearance} 0 R >>",
    ));
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let svg = &converted.svg;
    let badges = elements_with(svg, LINK_BLUE);
    assert_eq!(badges.len(), 1, "{svg}");
    // The 100 x 28 form box lands on the 100 x 28 /Rect at (30, 60): in
    // SVG page coordinates on the 140-point page, x 30..130 and y 52..80.
    let badge = common::absolute(badges[0]);
    assert!(
        badge.contains(" d=\"M 30 80 L 130 80 L 130 52 L 30 52 Z\""),
        "{badge}"
    );
    assert!(!badge.contains("transform="), "{badge}");
}

/// A Link with no appearance stream still draws nothing unless it states
/// both a border width and a colour.
#[test]
fn keeps_a_link_without_an_appearance_undrawn() {
    let plain = convert(&link_document("/Dest [{page2} 0 R /Fit] /F 4"));
    assert!(plain.warnings.is_empty(), "{:?}", plain.warnings);
    assert!(!plain.svg.contains("<path id=\"pdf-"), "{}", plain.svg);
    assert!(!plain.svg.contains(LINK_BLUE), "{}", plain.svg);
}

/// The Hidden flag (bit 2 of /F) keeps a Link's appearance off the page.
#[test]
fn hides_a_hidden_link_appearance() {
    let converted = convert(&link_document(
        "/Dest [{page2} 0 R /Fit] /F 6 /AP << /N {appearance} 0 R >>",
    ));
    assert!(!converted.svg.contains(LINK_BLUE), "{}", converted.svg);
    assert!(
        !converted.svg.contains("<path id=\"pdf-"),
        "{}",
        converted.svg
    );
}

/// A Link in a hidden optional content group stays hidden, appearance or
/// not.
#[test]
fn hides_a_link_appearance_in_a_hidden_optional_content_group() {
    let mut pdf = PdfBuilder::new();
    let group = pdf.add("<< /Type /OCG /Name (Hidden) >>");
    let appearance = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 28]",
        b"0 0.3 0.8 rg 0 0 100 28 re f",
    );
    let link = pdf.add(format!(
        "<< /Type /Annot /Subtype /Link /Rect [30 60 130 88] /F 4 /OC {group} 0 R /AP << /N {appearance} 0 R >> >>"
    ));
    let bytes = pdf.finish_page(
        "",
        "",
        &format!("/Annots [{link} 0 R]"),
        &format!("/OCProperties << /OCGs [{group} 0 R] /D << /OFF [{group} 0 R] >> >>"),
    );
    let svg = convert(&bytes).svg;
    assert!(!svg.contains(LINK_BLUE), "{svg}");
}

/// Drawing a Link's appearance carries over none of the link itself: no
/// anchor, no target and no action reach the SVG.
#[test]
fn draws_a_link_appearance_without_its_target_or_action() {
    for link in [
        "/Dest [{page2} 0 R /Fit] /F 4 /AP << /N {appearance} 0 R >>",
        "/A << /S /URI /URI (https://example.com/next) >> /F 4 /AP << /N {appearance} 0 R >>",
        "/A << /S /JavaScript /JS (app.alert\\(1\\)) >> /F 4 /AP << /N {appearance} 0 R >>",
        "/A << /S /GoTo /D [{page2} 0 R /Fit] >> /F 4 /AP << /N {appearance} 0 R >>",
    ] {
        let svg = convert(&link_document(link)).svg;
        assert_eq!(svg.matches(LINK_BLUE).count(), 1, "{link}: {svg}");
        for absent in [
            "<a",
            "href",
            "example.com",
            "URI",
            "alert",
            "GoTo",
            "Dest",
            "onclick",
            "<script",
        ] {
            assert!(!svg.contains(absent), "{absent} in {link}: {svg}");
        }
    }
}

/// One page of Helvetica text, and the document as text extraction sees it.
fn actual_text_page(content: &str) -> (Vec<u8>, Converted, Vec<String>) {
    let mut pdf = PdfBuilder::new();
    let property = pdf.add("<< /ActualText <FEFF2212> >>");
    let bytes = pdf.finish_page(
        content,
        &format!(
            "/Properties << /P {property} 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
        ),
        "",
        "",
    );
    let converted = convert(&bytes);
    let lines = document_svg::prompt::text_lines(&converted.svg, 1)
        .unwrap()
        .into_iter()
        .map(|line| line.text)
        .collect();
    (bytes, converted, lines)
}

fn actual_text_warnings(converted: &Converted) -> usize {
    converted
        .warnings
        .iter()
        .filter(|warning| warning.contains("ActualText"))
        .count()
}

/// The replacement belongs to the whole sequence: it is extracted once,
/// where the sequence starts, and what follows joins on without a gap.
#[test]
fn actual_text_replaces_the_extracted_text_of_its_sequence() {
    for (content, expected) in [
        (
            "/Span << /ActualText <FEFF2212> >> BDC (-) Tj EMC (5) Tj",
            "\u{2212}5",
        ),
        ("/Span /P BDC (-) Tj EMC (5) Tj", "\u{2212}5"),
        // UTF-8 and PDFDocEncoding strings.
        (
            "/Span << /ActualText <EFBBBFE28892> >> BDC (-) Tj EMC (5) Tj",
            "\u{2212}5",
        ),
        ("/Span << /ActualText (fi) >> BDC (x) Tj EMC (t) Tj", "fit"),
        // Several strings, one replacement, and text after them.
        (
            "/Span << /ActualText (office) >> BDC (o) Tj (f) Tj (f) Tj (i) Tj (c) Tj (e) Tj EMC (s) Tj",
            "offices",
        ),
        (
            "/Span << /ActualText (in) >> BDC [(o) -20 (u) -20 (t)] TJ EMC ( box) Tj",
            "in box",
        ),
        // The outer replacement stands for the inner one.
        (
            "/Span << /ActualText (one) >> BDC (1) Tj /Span << /ActualText (two) >> BDC (2) Tj EMC EMC",
            "one",
        ),
        // An empty replacement takes the text away.
        ("(ab) Tj /Span << /ActualText () >> BDC (-) Tj EMC", "ab"),
        // Not replacements.
        ("/Span << /Alt (description) >> BDC (-) Tj EMC", "-"),
        ("/Span BMC (-) Tj EMC", "-"),
    ] {
        let (_, converted, lines) =
            actual_text_page(&format!("BT /F1 12 Tf 10 150 Td {content} ET"));
        assert_eq!(lines, [expected], "{content}: {}", converted.svg);
        assert_eq!(
            actual_text_warnings(&converted),
            0,
            "{:?}",
            converted.warnings
        );
    }
}

#[test]
fn actual_text_does_not_change_the_drawing() {
    // The SVG without the attributes that carry the text to extract.
    let drawing = |begin: &str| {
        let content = format!("BT /F1 12 Tf 10 150 Td {begin} (ab) Tj (cd) Tj EMC ET");
        let mut svg = actual_text_page(&content).1.svg;
        for name in [" data-actual-text=\"", " aria-label=\"", " aria-hidden=\""] {
            while let Some(start) = svg.find(name) {
                let value = start + name.len();
                let end = value + svg[value..].find('"').unwrap() + 1;
                svg.replace_range(start..end, "");
            }
        }
        svg.lines()
            .filter(|line| !line.contains("<metadata"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let control = drawing("/Span BMC");
    assert!(control.contains("ab</tspan>"), "{control}");
    assert_eq!(drawing("/Span << /ActualText (other) >> BDC"), control);
}

/// `convert_bytes` reports the replacement over the width of all it covers.
#[test]
fn text_spans_use_actual_text() {
    let spans = |begin: &str| {
        let (bytes, _, _) = actual_text_page(&format!(
            "BT /F1 12 Tf 10 150 Td {begin} (ab) Tj (cd) Tj EMC (ef) Tj ET"
        ));
        let mut spans = Vec::new();
        document_svg::convert_bytes(
            "input.pdf",
            &bytes,
            &ConvertOptions::default(),
            document_svg::ByteConvertLimits::default(),
            |page| {
                spans.extend(page.text_spans);
                Ok(())
            },
        )
        .unwrap();
        spans
    };
    let drawn = spans("/Span BMC");
    let replaced = spans("/Span << /ActualText (word) >> BDC");
    let texts = |spans: &[document_svg::TextSpan]| {
        spans
            .iter()
            .map(|span| span.text.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(texts(&drawn), ["ab", "cd", "ef"]);
    assert_eq!(texts(&replaced), ["word", "ef"]);
    let width = drawn[0].width + drawn[1].width;
    assert!((replaced[0].width - width).abs() < 0.01, "{replaced:?}");
}

/// What cannot be applied is still reported.
#[test]
fn actual_text_that_cannot_be_applied_is_reported() {
    for (content, expected) in [
        // Not closed: where its text ends is not known.
        (
            "BT /F1 12 Tf 10 150 Td /Span << /ActualText (x) >> BDC (ab) Tj ET",
            vec!["ab"],
        ),
        // Stands for a drawing.
        (
            "/Span << /ActualText (x) >> BDC 0 0 9 9 re f EMC BT /F1 12 Tf 10 150 Td (ab) Tj ET",
            vec!["ab"],
        ),
        (
            "BT /F1 12 Tf 10 150 Td /Span << /ActualText 5 >> BDC (ab) Tj EMC ET",
            vec!["ab"],
        ),
    ] {
        let (_, converted, lines) = actual_text_page(content);
        assert_eq!(lines, expected, "{content}");
        assert_eq!(
            actual_text_warnings(&converted),
            1,
            "{:?}",
            converted.warnings
        );
    }
}

/// A long string named by many sequences is bounded per page.
#[test]
fn repeated_actual_text_is_bounded() {
    let mut pdf = PdfBuilder::new();
    let property = pdf.add(format!("<< /ActualText ({}) >>", "a".repeat(500_000)));
    let bytes = pdf.finish_page(
        &format!(
            "BT /F1 12 Tf 10 150 Td {} ET",
            "/Span /P BDC (-) Tj EMC ".repeat(1_000)
        ),
        &format!(
            "/Properties << /P {property} 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
        ),
        "",
        "",
    );
    let converted = convert(&bytes);
    assert!(converted.svg.len() < 6_000_000, "{}", converted.svg.len());
    assert_eq!(
        actual_text_warnings(&converted),
        1,
        "{:?}",
        converted.warnings
    );
}

#[test]
fn actual_text_skips_hidden_layers() {
    use document_svg::prompt::{PreparedPrompt, PromptOptions};
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("example.pdf");
    for hidden in [true, false] {
        let mut pdf = PdfBuilder::new();
        let layer = pdf.add("<< /Type /OCG /Name (Layer) >>");
        let state = if hidden { "OFF" } else { "ON" };
        let bytes = pdf.finish_page(
            "/OC /Layer BDC /Span << /ActualText (replacement) >> BDC BT /F1 10 Tf 20 20 Td (printed) Tj ET EMC EMC",
            &format!("/Properties << /Layer {layer} 0 R >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"),
            "",
            &format!("/OCProperties << /OCGs [{layer} 0 R] /D << /{state} [{layer} 0 R] >> >>"),
        );
        fs::write(&path, bytes).unwrap();
        let prompt =
            PreparedPrompt::load(&path, &ConvertOptions::default(), &PromptOptions::default())
                .unwrap()
                .build()
                .unwrap();
        assert!(
            !prompt.warnings.iter().any(|w| w.contains("ActualText")),
            "{:?}",
            prompt.warnings
        );
        assert_eq!(prompt.pages[0].text.is_empty(), hidden);
        if !hidden {
            assert_eq!(prompt.pages[0].text[0].text, "replacement");
        }
    }
}

#[test]
fn bare_japan1_cff_labels_use_cids_not_gids_or_utf16() {
    // Synthetic triangular GID 1, in a CID-keyed CFF with ROS Adobe-Japan1-6.
    // Unlike a font name, the PDF collection AND CFF collection must agree.
    fn sample(orientation: &str, cid: u16, ordering: &str, extra: &str) -> Converted {
        let [hi, lo] = cid.to_be_bytes();
        let program = [
            1, 0, 4, 4, 0, 1, 1, 1, 5, b'T', b'e', b's', b't', 0, 1, 1, 1, 26, 248, 27, 248, 28,
            145, 12, 30, // ROS 391 392 6
            28, 0, 80, 15, 28, 0, 62, 17, 28, 0, 83, 12, 36, 28, 0, 88, 12, 37, 0, 2, 1, 1, 6, 12,
            b'A', b'd', b'o', b'b', b'e', b'J', b'a', b'p', b'a', b'n', b'1', 0,
            0, // Global Subrs
            0, 2, 1, 1, 2, 13, 14, 139, 139, 21, 239, 139, 89, 239, 89, 39, 5, 14, 0, hi,
            lo, // charset
            0, 1, 1, 1, 1, 0, 0, 0, // FDArray, FDSelect
        ];
        let mut pdf = PdfBuilder::new();
        let file = pdf.stream("/Subtype /CIDFontType0C", &program);
        let descriptor = pdf.add(format!(
            "<< /Type /FontDescriptor /FontName /Test /FontFile3 {file} 0 R >>"
        ));
        let descendant=pdf.add(format!("<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Test /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 6 >> /FontDescriptor {descriptor} 0 R >>"));
        let to_unicode = match extra {
            "none" => String::new(),
            "invalid" => "/ToUnicode /Unknown".into(),
            _ => {
                let stream = pdf.stream("", extra.as_bytes());
                format!("/ToUnicode {stream} 0 R")
            }
        };
        let font=pdf.add(format!("<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-{orientation} /DescendantFonts [{descendant} 0 R] {to_unicode} >>"));
        convert(&pdf.finish_page(
            &format!("BT /F1 20 Tf 50 100 Td <{cid:04X}> Tj ET"),
            &format!("/Font << /F1 {font} 0 R >>"),
            "",
            "",
        ))
    }
    for direction in ["H", "V"] {
        let result = sample(direction, 1193, "Japan1", "none");
        assert!(result.svg.contains("aria-label=\"医\""), "{}", result.svg);
        assert!(result.svg.contains("without variation selectors"));
        let explicit = sample(
            direction,
            1193,
            "Japan1",
            "1 beginbfchar\n<04A9> <E88A>\nendbfchar",
        );
        assert!(
            explicit.svg.contains("aria-label=\"\u{e88a}\""),
            "{}",
            explicit.svg
        );
        let drawing = |svg: &str| {
            svg.lines()
                .filter(|s| s.contains("pdf-text-outline"))
                .map(|line| line.split("aria-label=").next().unwrap())
                .collect::<String>()
        };
        assert!(!drawing(&result.svg).is_empty());
        assert_eq!(drawing(&result.svg), drawing(&explicit.svg));
        for (collection, map) in [
            ("Npb1", "none"),
            ("Identity", "none"),
            ("Japan1", "invalid"),
            ("Japan1", ""),
        ] {
            let control = sample(direction, 1193, collection, map);
            assert!(!control.svg.contains("aria-label=\"医\""));
            assert!(!control.svg.contains("without variation selectors"));
        }
    }
    for (cid, expected) in [
        (780, '０'),
        (842, 'ぁ'),
        (926, 'ア'),
        (3981, '療'),
        (4090, '弌'),
        // The vertical form of a character reads as the character; a rare
        // variant that no encoding names has no text.
        (7887, '、'),
        (8720, '\u{fffd}'),
    ] {
        let result = sample("V", cid, "Japan1", "none");
        assert!(
            result.svg.contains(&format!("aria-label=\"{expected}\"")),
            "{}",
            result.svg
        );
    }
}

#[test]
fn sizes_fractional_crop_extents_in_points_before_rotation() {
    let size = |crop: &str, unit: &str, rotation: i32| {
        let page = convert(&PdfBuilder::new().finish_page(
            "2 3 1 1 re f",
            "",
            &format!("/CropBox [{crop}] /UserUnit {unit} /Rotate {rotation}"),
            "",
        ));
        page_size(&page.svg)
    };
    // A half-unit-wide crop is 12 points across, not a full 24-point unit.
    for rotation in [0, 90, 180, 270] {
        let (w, h) = if rotation == 90 || rotation == 270 {
            ("48pt", "12pt")
        } else {
            ("12pt", "48pt")
        };
        assert_eq!(size("2 3 2.5 5", "24", rotation), (w.into(), h.into()));
        assert_eq!(size("2 3 4 3.5", "24", rotation), (h.into(), w.into()));
    }
    // Preserve the ordinary minimum and the fallback for an empty crop.
    assert_eq!(size("2 3 2.5 5", "1", 0), ("1pt".into(), "2pt".into()));
    assert_eq!(size("2 3 2 5", "24", 0), ("4800pt".into(), "4800pt".into()));
}

/// `0 w` is the thinnest line a device can draw (PDF32000 8.4.3.2). SVG draws
/// nothing for a width of 0, which lost the rules of tables and charts.
#[test]
fn draws_lines_of_width_zero_as_hairlines() {
    for (scale, content) in [
        (1.0, "0 w 20 20 m 180 20 l S"),
        (10.0, "10 0 0 10 0 0 cm 0 w 2 2 m 18 2 l S"),
    ] {
        let svg = convert(&PdfBuilder::new().finish_page(content, "", "", "")).svg;
        let path = svg.split("id=\"pdf-path-").nth(1).unwrap();
        let width = path
            .split("stroke-width=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        assert!((width * scale - 0.25).abs() < 1e-6, "{width} at {scale}");
    }
}

/// A form has a stack of saved states of its own. One that ends with a `q`
/// open left it for the page's next `Q`, so the rest of the page was drawn
/// where and how the form had last drawn, or not at all.
#[test]
fn a_form_leaves_the_saved_states_of_the_page_alone() {
    let draw = |form: &str| {
        let mut pdf = PdfBuilder::new();
        let form = pdf.stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 200]",
            form.as_bytes(),
        );
        let font = pdf.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
        let svg = convert(&pdf.finish_page(
            "0 0 1 rg /F1 20 Tf q 1 0 0 1 50 60 cm q /Fm1 Do Q 0 0 20 10 re f Q BT 10 10 Td (after) Tj ET",
            &format!("/XObject << /Fm1 {form} 0 R >> /Font << /F1 {font} 0 R /F2 {font} 0 R >>"),
            "",
            "",
        ))
        .svg;
        let rectangle = svg
            .split("id=\"pdf-path-")
            .last()
            .unwrap()
            .split("/>")
            .next()
            .unwrap()
            .to_owned();
        let text = svg.split("id=\"pdf-text-").last().unwrap().to_owned();
        (rectangle, text)
    };
    // The numbers in the ids count what the form drew.
    let shape = |(rectangle, text): (String, String)| {
        let rest = |value: String| value.split_once('"').unwrap().1.to_owned();
        (rest(rectangle), rest(text))
    };
    let tidy = shape(draw("1 0 0 rg 0 0 5 5 re f"));
    assert!(tidy.0.contains("fill=\"#0000FF\""), "{}", tidy.0);
    assert!(tidy.1.contains("font-size=\"20\""), "{}", tidy.1);
    for form in [
        // Two states left open, one of them clipped to nothing.
        "q 1 0 0 rg 3 0 0 3 0 0 cm q 0 0 1 1 re W n 0 0 5 5 re f",
        // More `Q` than `q`.
        "1 0 0 rg 0 0 5 5 re f Q Q Q",
        // A font of its own.
        "/F2 7 Tf 1 0 0 rg 0 0 5 5 re f",
    ] {
        assert_eq!(shape(draw(form)), tidy, "{form}");
    }
}

/// An embedded font without a /ToUnicode map, whose encoding names its glyphs
/// as nothing standard does, says nothing about its characters. Its glyphs were
/// drawn as `�`; they are drawn as the outlines in the file now, and a code
/// the font has no glyph for shows nothing, as in PDF viewers.
#[test]
fn draws_embedded_glyphs_whose_characters_are_unknown() {
    let page = |text: &str| {
        let mut pdf = PdfBuilder::new();
        let file = pdf.stream("/Subtype /Type1C", &hex_program(NAME_KEYED_SQUARE_CFF));
        let descriptor = pdf.add(format!(
            "<< /Type /FontDescriptor /FontName /ABCDEF+Square /Flags 4 /FontBBox [0 0 600 600] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 600 /StemV 80 /FontFile3 {file} 0 R >>"
        ));
        let font = pdf.add(format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Square /FirstChar 1 /LastChar 2 /Widths [600 300] /Encoding << /Type /Encoding /Differences [1 /square /g02] >> /FontDescriptor {descriptor} 0 R >>"
        ));
        convert(&pdf.finish_page(
            &format!("BT /F1 50 Tf 20 80 Td {text} Tj ET"),
            &format!("/Font << /F1 {font} 0 R >>"),
            "",
            "",
        ))
    };
    let shown = page("<010201>");
    assert_eq!(outlined_squares(&shown.svg), 2, "{}", shown.svg);
    assert!(!shown.svg.contains(">\u{fffd}"), "{}", shown.svg);
    assert!(
        shown
            .warnings
            .iter()
            .any(|warning| warning.contains("required replacement glyphs")),
        "{:?}",
        shown.warnings
    );
    // Only codes without a glyph: nothing is drawn, not boxes.
    let blank = page("<0202>");
    assert!(!blank.svg.contains(">\u{fffd}"), "{}", blank.svg);
}

/// The weight and slant of a font that is not embedded are in its name:
/// `Arial-BoldMT` was cleaned to `Arial` first and drawn regular.
#[test]
fn reads_weight_and_slant_from_the_font_name() {
    for (name, bold, italic) in [
        ("Arial-BoldMT", true, false),
        ("Arial,Bold", true, false),
        ("TimesNewRomanPS-BoldItalicMT", true, true),
        ("CourierNewPS-ItalicMT", false, true),
        ("ArialMT", false, false),
    ] {
        let mut pdf = PdfBuilder::new();
        let font = pdf.add(format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{name} /Encoding /WinAnsiEncoding >>"
        ));
        let svg = convert(&pdf.finish_page(
            "BT /F1 20 Tf 20 80 Td (Total) Tj ET",
            &format!("/Font << /F1 {font} 0 R >>"),
            "",
            "",
        ))
        .svg;
        assert_eq!(svg.contains("font-weight=\"700\""), bold, "{name}: {svg}");
        assert_eq!(
            svg.contains("font-style=\"italic\""),
            italic,
            "{name}: {svg}"
        );
    }
}

#[test]
fn printing_inks_look_as_they_do_on_paper() {
    // Cyan, magenta, yellow, all three, then black ink alone.
    let content = "1 0 0 0 k 0 0 20 20 re f 0 1 0 0 k 20 0 20 20 re f \
                   0 0 1 0 k 40 0 20 20 re f 1 0 1 0 k 60 0 20 20 re f \
                   0 0 0 1 k 80 0 20 20 re f 0 0 0 0.4 k 100 0 20 20 re f \
                   0 0 0 0 k 120 0 20 20 re f";
    let converted = convert(&PdfBuilder::new().finish_page(content, "", "", ""));
    for color in [
        "#00ADEF", "#EC008C", "#FFF200", "#00A650", "#000000", "#999999", "#FFFFFF",
    ] {
        assert!(
            converted.svg.contains(&format!("fill=\"{color}\"")),
            "{color}: {}",
            converted.svg
        );
    }
}

#[test]
fn a_shading_with_a_long_program_is_sampled_in_one_reading() {
    // Every sample ran the whole program from its compressed bytes. This one
    // took over a minute; its colour is the plain ramp under the padding.
    let program = format!("{{ {} pop 0 0 }}", "1 add 1 sub ".repeat(2000));
    let mut pdf = PdfBuilder::new();
    let function = pdf.stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let shading = pdf.add(format!(
        "<< /ShadingType 1 /ColorSpace /DeviceRGB /Matrix [200 0 0 200 0 0] /Function {function} 0 R >>"
    ));
    let converted =
        convert(&pdf.finish_page("/S sh", &format!("/Shading << /S {shading} 0 R >>"), "", ""));
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    assert!(converted.svg.contains("<path"), "{}", converted.svg);
}

#[test]
fn a_mesh_of_many_triangles_is_drawn_whole() {
    // A strip of 3,500 free-standing triangles; only 3,000 used to come out.
    let mut data = Vec::new();
    for index in 0..3_500_u16 {
        for (x, y) in [(0, 0), (10, 0), (0, 200)] {
            data.push(0);
            data.extend_from_slice(&(index * 10 + x).to_be_bytes());
            data.extend_from_slice(&u16::to_be_bytes(y));
            data.push((index / 14) as u8);
        }
    }
    let mut pdf = PdfBuilder::new();
    let shading = pdf.stream(
        "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 65535 0 65535 0 1]",
        &data,
    );
    let converted =
        convert(&pdf.finish_page("/S sh", &format!("/Shading << /S {shading} 0 R >>"), "", ""));
    assert_eq!(converted.svg.matches("id=\"pdf-mesh-").count(), 3_500);
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
}

#[test]
fn cuts_pictures_with_a_fax_compressed_mask() {
    // Group 4 rows of 16 columns: "V0" codes repeat the white row before, so
    // four of them are four white rows, and a white sample is masked out.
    for (decode, opaque) in [("", false), ("/Decode [1 0]", true)] {
        let mut pdf = PdfBuilder::new();
        let mask = pdf.stream(
            &format!(
                "/Type /XObject /Subtype /Image /ImageMask true /Width 16 /Height 4 \
                 /BitsPerComponent 1 {decode} /Filter /CCITTFaxDecode \
                 /DecodeParms << /K -1 /Columns 16 /Rows 4 /EndOfBlock false >>"
            ),
            &[0b1111_0000],
        );
        let image = pdf.stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceRGB /Mask {mask} 0 R"
            ),
            &[255, 0, 0],
        );
        let converted = convert(&pdf.finish_page(
            "q 100 0 0 50 0 0 cm /I Do Q",
            &format!("/XObject << /I {image} 0 R >>"),
            "",
            "",
        ));
        assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
        let picture = first_png(&converted.svg).to_rgba8();
        assert_eq!(picture.dimensions(), (16, 4));
        let alpha = if opaque { 255 } else { 0 };
        assert!(picture.pixels().all(|pixel| pixel.0[3] == alpha));
    }
}

#[test]
fn undoes_tiff_differences_and_follows_references_to_filters() {
    use std::io::Write;
    // Two rows of three samples, each less the one before it.
    let picture = |bits: usize, colors: usize, width: usize, rows: &[u8], space: &str| {
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        packed.write_all(rows).unwrap();
        let mut pdf = PdfBuilder::new();
        let filter = pdf.add("[/FlateDecode]");
        let parameters = pdf.add(format!(
            "<< /Predictor 2 /Colors {colors} /BitsPerComponent {bits} /Columns {width} >>"
        ));
        let image = pdf.stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height 2 /BitsPerComponent {bits} \
                 /ColorSpace /{space} /Filter {filter} 0 R /DecodeParms [{parameters} 0 R]"
            ),
            &packed.finish().unwrap(),
        );
        let converted = convert(&pdf.finish_page(
            "q 100 0 0 50 0 0 cm /I Do Q",
            &format!("/XObject << /I {image} 0 R >>"),
            "",
            "",
        ));
        assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
        first_png(&converted.svg).to_rgb8()
    };
    let gray = picture(8, 1, 3, &[10, 20, 30, 200, 100, 0], "DeviceGray");
    let row = |image: &image::RgbImage, y| (0..3).map(|x| image.get_pixel(x, y).0[0]).collect();
    let rows: [Vec<u8>; 2] = [row(&gray, 0), row(&gray, 1)];
    assert_eq!(rows, [vec![10, 30, 60], vec![200, 44, 44]]);
    let color = picture(
        8,
        3,
        2,
        &[1, 2, 3, 10, 20, 30, 0, 0, 0, 255, 0, 1],
        "DeviceRGB",
    );
    assert_eq!(color.get_pixel(1, 0).0, [11, 22, 33]);
    assert_eq!(color.get_pixel(1, 1).0, [255, 0, 1]);
    // Four bits a sample: 5, 5 + 5, 10 + 10 - 16; then 15, 15, 15.
    let small = picture(4, 1, 3, &[0x55, 0xA0, 0xF0, 0x00], "DeviceGray");
    let rows: [Vec<u8>; 2] = [row(&small, 0), row(&small, 1)];
    assert_eq!(rows, [vec![85, 170, 68], vec![255, 255, 255]]);
}

#[test]
fn reads_hexadecimal_pictures() {
    let mut pdf = PdfBuilder::new();
    let image = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
         /ColorSpace /DeviceRGB /Filter [/ASCIIHexDecode]",
        b"ff0000 00ff\r\n00>",
    );
    let converted = convert(&pdf.finish_page(
        "q 100 0 0 50 0 0 cm /I Do Q",
        &format!("/XObject << /I {image} 0 R >>"),
        "",
        "",
    ));
    assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    let picture = first_png(&converted.svg).to_rgb8();
    assert_eq!(picture.get_pixel(0, 0).0, [255, 0, 0]);
    assert_eq!(picture.get_pixel(1, 0).0, [0, 255, 0]);
}

#[test]
fn a_page_that_the_object_table_misplaces_is_not_lost() {
    // Two pages; the table gives the first one the offset of nothing. An
    // earlier catalog that names no pages is still in the file.
    let mut pdf = PdfBuilder::new();
    let first = pdf.add("<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>");
    let second = pdf.add("<< /Type /Page /Parent 3 0 R /MediaBox [0 0 200 200] >>");
    pdf.add(format!(
        "<< /Type /Pages /Kids [{first} 0 R {second} 0 R] /Count 2 >>"
    ));
    pdf.add("<< /Type /Catalog /Pages 3 0 R >>");
    let mut bytes = b"%PDF-1.7\n4 0 obj\n<< /Type /Catalog >>\nendobj\n".to_vec();
    let mut table = String::from("xref\n0 5\n0000000000 65535 f \n");
    for (index, object) in pdf.objects.iter().enumerate() {
        let offset = if index == 0 { 3 } else { bytes.len() };
        table.push_str(&format!("{offset:010} 00000 n \n"));
        bytes.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        bytes.extend_from_slice(object);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let start = bytes.len();
    bytes.extend_from_slice(table.as_bytes());
    bytes.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 4 0 R >>\nstartxref\n{start}\n%%EOF\n").as_bytes(),
    );

    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("input.pdf");
    fs::write(&input, bytes).unwrap();
    let report = convert_path(
        &input,
        temporary.path().join("out"),
        &ConvertOptions::default(),
    )
    .unwrap();
    assert_eq!(report.page_count, 2);
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("rebuilt")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn gradients_keep_their_hard_edges() {
    // Red up to 0.4 of the way, blue from there on.
    let mut pdf = PdfBuilder::new();
    let red = pdf.add("<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >>");
    let blue = pdf.add("<< /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0 1] /N 1 >>");
    let stripes = pdf.add(format!(
        "<< /FunctionType 3 /Domain [0 1] /Functions [{red} 0 R {blue} 0 R] /Bounds [0.4] /Encode [0 1 0 1] >>"
    ));
    let converted = convert(&pdf.finish_page(
        "/S sh",
        &format!(
            "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Function {stripes} 0 R >> >>"
        ),
        "",
        "",
    ));
    let offsets = |color: &str| {
        converted
            .svg
            .split("<stop ")
            .filter(|stop| stop.contains(color))
            .filter_map(|stop| stop.split('"').nth(1)?.parse::<f64>().ok())
            .collect::<Vec<_>>()
    };
    let last_red = offsets("#FF0000").into_iter().fold(0.0, f64::max);
    let first_blue = offsets("#0000FF").into_iter().fold(1.0, f64::min);
    assert!((last_red - 0.4).abs() < 1e-3, "{last_red}");
    assert!((first_blue - 0.4).abs() < 1e-3, "{first_blue}");
}

#[test]
fn a_wave_is_not_taken_for_a_plain_colour() {
    let mut pdf = PdfBuilder::new();
    let wave = pdf.stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
        b"{ 720 mul sin exch 720 mul sin mul 0.5 mul 0.5 add }",
    );
    let converted = convert(&pdf.finish_page(
        "200 0 0 200 0 0 cm /S sh",
        &format!(
            "/Shading << /S << /ShadingType 1 /ColorSpace /DeviceGray /Function {wave} 0 R >> >>"
        ),
        "",
        "",
    ));
    // The wave needs more cells than are drawn as shapes: it is a picture.
    let picture = first_png(&converted.svg).to_luma8();
    let (dark, light) = picture
        .pixels()
        .fold((u8::MAX, u8::MIN), |(low, high), pixel| {
            (low.min(pixel.0[0]), high.max(pixel.0[0]))
        });
    assert!(dark < 20 && light > 235, "{dark}..{light}");
}
