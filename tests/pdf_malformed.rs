//! Malformed and hostile PDFs: each must come out as a page with a warning
//! or as a clean error, never as a panic, a hang or unbounded memory use.
//! Every PDF here is written by the test itself.

use std::fs;
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use tempfile::TempDir;

/// Objects numbered from 1 in the order added. Object 1 is reserved for the
/// catalog, 2 for the page tree and 3 for the single page.
struct Pdf {
    objects: Vec<Vec<u8>>,
}

impl Pdf {
    fn new() -> Self {
        Self {
            objects: vec![Vec::new(); 3],
        }
    }

    fn add(&mut self, body: impl AsRef<[u8]>) -> usize {
        self.objects.push(body.as_ref().to_vec());
        self.objects.len()
    }

    fn stream(&mut self, dictionary: &str, data: &[u8]) -> usize {
        self.add(stream_body(dictionary, data))
    }

    /// One 200 x 200 page drawing `content` with `resources`; `page_extra`
    /// is appended to the page dictionary.
    fn page(mut self, content: &[u8], resources: &str, page_extra: &str) -> Vec<u8> {
        let content = self.stream("", content);
        self.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
        self.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
        self.objects[2] = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << {resources} >> /Contents {content} 0 R {page_extra} >>"
        )
        .into_bytes();
        self.serialize(0)
    }

    /// The file, with every cross-reference offset moved by `shift` bytes.
    fn serialize(&self, shift: i64) -> Vec<u8> {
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
            let offset = offset as i64 + shift;
            output.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        output.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                self.objects.len() + 1
            )
            .as_bytes(),
        );
        output
    }
}

fn stream_body(dictionary: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

struct Converted {
    svg: String,
    warnings: Vec<String>,
}

impl Converted {
    fn warned(&self, fragment: &str) -> bool {
        self.warnings
            .iter()
            .any(|warning| warning.contains(fragment))
    }
}

fn convert_with(pdf: &[u8], options: &ConvertOptions) -> Converted {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("input.pdf");
    let output = temporary.path().join("out");
    fs::write(&input, pdf).unwrap();
    let report = convert_path(&input, &output, options).unwrap();
    Converted {
        svg: fs::read_to_string(output.join("page-0001.svg")).unwrap(),
        warnings: report.warnings,
    }
}

fn convert(pdf: &[u8]) -> Converted {
    convert_with(pdf, &ConvertOptions::default())
}

const RED_SQUARE: &[u8] = b"1 0 0 rg 10 10 50 50 re f";
const HELVETICA: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// A soft mask whose group sets the same soft mask again used to recurse
/// until the process overflowed its stack and aborted.
#[test]
fn draws_a_soft_mask_that_uses_itself_instead_of_overflowing_the_stack() {
    let mut pdf = Pdf::new();
    // Object 4 is the ExtGState, object 5 the mask group that applies it.
    pdf.add("<< /SMask << /S /Luminosity /G 5 0 R >> >>");
    pdf.stream(
        "/Type /XObject /Subtype /Form /Group << /S /Transparency >> /BBox [0 0 200 200] /Resources << /ExtGState << /GS0 4 0 R >> >>",
        b"/GS0 gs 1 g 0 0 200 200 re f",
    );
    let converted = convert(&pdf.page(
        b"/GS0 gs 1 0 0 rg 10 10 50 50 re f",
        "/ExtGState << /GS0 4 0 R >>",
        "",
    ));
    assert!(
        converted.warned("soft mask is drawn from inside its own mask group"),
        "{:?}",
        converted.warnings
    );
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

/// A Type3 glyph that shows a glyph of its own font restarted the nesting
/// count in a fresh interpreter each time, and overflowed the stack.
#[test]
fn draws_a_type3_glyph_that_shows_itself_instead_of_overflowing_the_stack() {
    let mut pdf = Pdf::new();
    let glyph = pdf.stream("", b"1000 0 d0 BT /T3 1 Tf (a) Tj ET 0 0 500 500 re f");
    let font = glyph + 1;
    pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << /Font << /T3 {font} 0 R >> >> >>"
    ));
    let converted = convert(&pdf.page(
        b"BT /T3 20 Tf 50 50 Td (a) Tj ET",
        &format!("/Font << /T3 {font} 0 R >>"),
        "",
    ));
    assert!(
        converted.warned("nested more than 32 levels deep"),
        "{:?}",
        converted.warnings
    );
    // The nested-glyph warning is reported once, not once per level.
    assert!(
        !converted
            .warnings
            .iter()
            .any(|warning| warning.contains("Type3 glyph: Type3 glyph:")),
        "{:?}",
        converted.warnings
    );
}

/// Thirty levels of forms that each draw the next one four times, ending in
/// a form that draws nothing, never filled the page's node budget and ran
/// for 4^29 form invocations.
#[test]
fn stops_a_form_xobject_fan_out_that_draws_nothing() {
    let mut pdf = Pdf::new();
    let first = pdf.objects.len() + 1;
    for level in 0..30 {
        let id = first + level;
        if level == 29 {
            pdf.stream("/Type /XObject /Subtype /Form /BBox [0 0 200 200]", b"");
        } else {
            pdf.stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /XObject << /X {} 0 R >> >>",
                    id + 1
                ),
                b"/X Do /X Do /X Do /X Do",
            );
        }
    }
    let converted = convert(&pdf.page(b"/X0 Do", &format!("/XObject << /X0 {first} 0 R >>"), ""));
    assert!(
        converted.warned("content operations"),
        "{:?}",
        converted.warnings
    );
}

/// A simple font's encoding used to be looked up without the stream limit
/// once the bounded ToUnicode read had failed, so a ToUnicode bomb inflated
/// without bound (1.8 GB and growing after a minute in the hostile-PDF run;
/// 274 MB now). The memory itself cannot be measured from here; this checks
/// that a map over the limit still leaves the text readable.
#[test]
fn keeps_text_when_the_to_unicode_map_exceeds_the_stream_limit() {
    let mut cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <005A> endbfchar endcmap end end\n".to_vec();
    cmap.resize(cmap.len() + 2 * 1024 * 1024, b' ');
    let mut pdf = Pdf::new();
    let to_unicode = pdf.stream("/Filter /FlateDecode", &deflate(&cmap));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FirstChar 32 /LastChar 126 /Widths [{}] /ToUnicode {to_unicode} 0 R >>",
        "500 ".repeat(95)
    ));
    let bytes = pdf.page(
        b"BT /F1 24 Tf 40 100 Td (AAA) Tj ET",
        &format!("/Font << /F1 {font} 0 R >>"),
        "",
    );
    let options = ConvertOptions {
        max_zip_entry_bytes: 1024 * 1024,
        ..ConvertOptions::default()
    };
    let converted = convert_with(&bytes, &options);
    assert!(converted.svg.contains("AAA"), "{}", converted.svg);
}

/// More than 256 nested `q` operators failed the whole document. The
/// deeper ones are now ignored, and their `Q` operators with them.
#[test]
fn ignores_graphics_states_nested_past_the_limit() {
    let mut content = b"q ".repeat(300);
    content.extend_from_slice(RED_SQUARE);
    content.extend_from_slice(&b" Q".repeat(300));
    content.extend_from_slice(b" 0 0 1 rg 100 100 50 50 re f");
    let converted = convert(&Pdf::new().page(&content, "", ""));
    assert!(
        converted.warned("nested more than 256 deep"),
        "{:?}",
        converted.warnings
    );
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#0000FF"), "{}", converted.svg);
    assert!(
        !converted.warned("not balanced"),
        "{:?}",
        converted.warnings
    );
}

/// A form that draws itself failed the whole document; the page is now
/// drawn and only the repeated drawing is skipped.
#[test]
fn skips_a_form_xobject_that_draws_itself() {
    let mut pdf = Pdf::new();
    let form = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Resources << /XObject << /X0 4 0 R >> >>",
        b"0 0 1 rg 100 100 50 50 re f /X0 Do",
    );
    assert_eq!(form, 4);
    let mut content = RED_SQUARE.to_vec();
    content.extend_from_slice(b" /X0 Do");
    let converted = convert(&pdf.page(&content, "/XObject << /X0 4 0 R >>", ""));
    assert!(converted.warned("draws itself"), "{:?}", converted.warnings);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#0000FF"), "{}", converted.svg);
}

/// Content streams are now parsed a megabyte at a time. Strings, arrays,
/// dictionaries and comments that straddle a boundary must stay whole.
#[test]
fn reads_large_content_streams_in_pieces_without_splitting_operators() {
    let mut content = Vec::new();
    while content.len() < (1 << 20) - 40 {
        content.extend_from_slice(b"q Q\n");
    }
    content.extend_from_slice(
        b"/Span << /ActualText (x] y) >> BDC BT /F1 12 Tf 10 150 Td [(a]b) -20 (c\\)d%e) 30 <4748> (f re f) ] TJ ET EMC % comment ] >> (\n",
    );
    content.extend_from_slice(b"BT /F1 12 Tf 10 120 Td (");
    content.extend_from_slice(&b"long string ".repeat(100_000));
    content.extend_from_slice(b") Tj ET\n");
    content.extend_from_slice(RED_SQUARE);
    let converted = convert(&Pdf::new().page(&content, HELVETICA, ""));
    assert!(
        !converted.warned("could not be read"),
        "{:?}",
        converted.warnings
    );
    for text in ["a]b", "c)d%e", "GH", "f re f"] {
        assert!(converted.svg.contains(text), "{text} missing");
    }
    assert!(converted.svg.contains("#FF0000"));
}

/// An inline image that never ends failed the whole document; what came
/// before it is now drawn.
#[test]
fn draws_what_precedes_an_inline_image_without_ei() {
    let mut content = RED_SQUARE.to_vec();
    content.extend_from_slice(b" BI /W 4 /H 4 /CS /G /BPC 8 ID ");
    content.extend_from_slice(&[0x80; 12]);
    let converted = convert(&Pdf::new().page(&content, "", ""));
    assert!(
        converted.warned("no EI delimiter"),
        "{:?}",
        converted.warnings
    );
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

/// lopdf refuses arrays nested 200,000 deep, which used to fail the whole
/// document; the page now comes out with a warning.
#[test]
fn warns_about_content_nested_too_deeply_to_parse() {
    let mut content = b"[".repeat(200_000);
    content.extend_from_slice(&b"]".repeat(200_000));
    content.extend_from_slice(b" TJ");
    let converted = convert(&Pdf::new().page(&content, "", ""));
    assert!(
        converted.warned("could not be read"),
        "{:?}",
        converted.warnings
    );
}

/// A single string of millions of characters became a page file of
/// hundreds of megabytes. Text past the page's budget is now left out.
#[test]
fn caps_the_text_shown_on_one_page() {
    let mut content = b"BT /F1 1 Tf 0 0 Td (".to_vec();
    content.extend_from_slice(&b"A".repeat(2_100_000));
    content.extend_from_slice(b") Tj ET ");
    content.extend_from_slice(RED_SQUARE);
    let converted = convert(&Pdf::new().page(&content, HELVETICA, ""));
    assert!(
        converted.warned("bytes of text"),
        "{:?}",
        converted.warnings
    );
    assert!(converted.svg.len() < 200 * 1024 * 1024);
    assert!(converted.svg.contains("#FF0000"));
}

/// A cross-reference table that parses but points at the wrong bytes loaded
/// with no pages, and the file was rejected. It is now rebuilt.
#[test]
fn rebuilds_a_cross_reference_table_whose_offsets_are_wrong() {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec();
    pdf.stream("", RED_SQUARE);
    let converted = convert(&pdf.serialize(7));
    assert!(
        converted.warned("points at objects that are not there"),
        "{:?}",
        converted.warnings
    );
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

/// A page whose /Parent is itself made lopdf's font lookup report a
/// reference cycle, which failed the whole document.
#[test]
fn draws_a_page_whose_parent_chain_is_a_cycle() {
    let mut pdf = Pdf::new();
    pdf.stream(
        "",
        b"BT /F1 24 Tf 20 100 Td (Cycle) Tj ET 1 0 0 rg 10 10 50 50 re f",
    );
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] =
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << {HELVETICA} >> >>")
            .into_bytes();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec();
    let converted = convert(&pdf.serialize(0));
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

/// An incremental update whose /Prev points back at itself, so the
/// original revision's objects are never reached, used to leave no pages.
/// The rebuilt table keeps the latest definition of each object.
#[test]
fn recovers_an_incremental_update_whose_prev_points_at_itself() {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec();
    pdf.stream("", b"0 0 1 rg 10 10 50 50 re f");
    let mut bytes = pdf.serialize(0);
    let update = bytes.len();
    bytes.extend_from_slice(b"4 0 obj\n");
    bytes.extend_from_slice(&stream_body("", RED_SQUARE));
    bytes.extend_from_slice(b"\nendobj\n");
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!(
            "xref\n4 1\n{update:010} 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R /Prev {xref} >>\nstartxref\n{xref}\n%%EOF\n"
        )
        .as_bytes(),
    );
    let converted = convert(&bytes);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(!converted.svg.contains("#0000FF"), "{}", converted.svg);
}
