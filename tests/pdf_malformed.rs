//! Malformed and hostile PDFs: each must come out as a page with a warning
//! or as a clean error, never as a panic, a hang or unbounded memory use.
//! Every PDF here is written by the test itself.

use std::fs;
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use tempfile::TempDir;

#[allow(dead_code)]
mod common;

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

/// One 200 x 200 page whose content stream is object 4, written exactly as
/// `content_object` (dictionary, `stream`, data and whatever follows).
fn page_with_content_object(content_object: &[u8]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec();
    pdf.add(content_object);
    pdf.serialize(0)
}

/// A content stream whose /Length is too short, too long, zero or a
/// reference to a missing object, or that has no `endstream`, used to come
/// out as a blank page with no warning: the parser either dropped the
/// object or read it as a bare dictionary. Viewers read such streams up to
/// `endstream`, and so does docsvg now.
#[test]
fn reads_content_streams_whose_length_is_wrong() {
    let data = "1 0 0 rg 10 10 50 50 re f 0 0 1 rg 100 100 50 50 re f";
    for (label, object) in [
        (
            "short",
            format!("<< /Length 10 >>\nstream\n{data}\nendstream"),
        ),
        (
            "long",
            format!("<< /Length 5000 >>\nstream\n{data}\nendstream"),
        ),
        (
            "zero",
            format!("<< /Length 0 >>\nstream\n{data}\nendstream"),
        ),
        (
            "missing reference",
            format!("<< /Length 99 0 R >>\nstream\n{data}\nendstream"),
        ),
        (
            "missing endstream",
            format!("<< /Length {} >>\nstream\n{data}", data.len()),
        ),
        (
            "crlf and wrong length",
            format!("<< /Length 3 >>\r\nstream\r\n{data}\r\nendstream"),
        ),
    ] {
        let converted = convert(&page_with_content_object(object.as_bytes()));
        assert!(
            converted.svg.contains("#FF0000"),
            "{label}: {}",
            converted.svg
        );
        assert!(
            converted.svg.contains("#0000FF"),
            "{label}: {}",
            converted.svg
        );
        assert!(
            converted.warned("whose /Length does not match its data"),
            "{label}: {:?}",
            converted.warnings
        );
        assert!(
            !converted.warned("not yet implemented"),
            "{label}: the repaired stream read past its end: {:?}",
            converted.warnings
        );
    }
}

/// A file cut off inside its last stream keeps what precedes the cut, and
/// the scan for the stream's end stops at the cross-reference section the
/// recovery appends rather than reading it as content.
#[test]
fn draws_what_survives_of_a_stream_cut_off_by_truncation() {
    let mut bytes = page_with_content_object(
        b"<< /Length 200 >>\nstream\n1 0 0 rg 10 10 50 50 re f 0 0 1 rg 100 100 50 50 re f\nendstream",
    );
    let cut = bytes
        .windows(b"100 100".len())
        .position(|window| window == b"100 100")
        .unwrap();
    bytes.truncate(cut);
    let converted = convert(&bytes);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(
        !converted.warned("not yet implemented"),
        "{:?}",
        converted.warnings
    );
}

/// Thousands of streams with a wrong /Length and no `endstream` must not
/// make the repair scan the file once per stream.
#[test]
fn repairs_many_unterminated_streams_in_bounded_time() {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".to_vec();
    pdf.stream("", RED_SQUARE);
    for _ in 0..3000 {
        pdf.add(format!("<< /Length 1 >>\nstream\n{}", "q Q ".repeat(50)));
    }
    let started = std::time::Instant::now();
    let converted = convert(&pdf.serialize(0));
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    // Debug builds take about a second; the quadratic scan took minutes.
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
}

/// /O, /U and /ID of a revision 4, 128-bit standard security handler with
/// an empty user password and /P -3904, computed once outside the test
/// (Algorithms 2, 3 and 5 of ISO 32000-1 7.6.3).
const IDENTITY_OWNER: &str = "36451bd39d753b7c1d10922c28e6665aa4f3353fb0348b536893e3b1db5c579b";
const IDENTITY_USER: &str = "d5944b2a841110424f0db965ad81320e00000000000000000000000000000000";
const IDENTITY_FILE_ID: &str = "440487e18bb879d68775cdd5608ee543";

/// A page with a FreeText note, encrypted with `filters` naming the crypt
/// filters. Nothing in the file is actually encrypted, because the filters
/// used for streams and strings are Identity.
fn identity_encrypted_page(filters: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [5 0 R] >>"
            .to_vec();
    pdf.stream("", RED_SQUARE);
    pdf.add("<< /Type /Annot /Subtype /FreeText /Rect [10 120 190 160] /DA (0 0 0 rg /Helv 12 Tf) /Contents (Plain note) >>");
    let encrypt = pdf.add(format!(
        "<< /Filter /Standard /V 4 /R 4 /Length 128 /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> {filters} /O <{IDENTITY_OWNER}> /U <{IDENTITY_USER}> /P -3904 >>"
    ));
    let bytes = pdf.serialize(0);
    let trailer = format!(
        "/Root 1 0 R /Encrypt {encrypt} 0 R /ID [<{IDENTITY_FILE_ID}> <{IDENTITY_FILE_ID}>] >>"
    );
    String::from_utf8(bytes)
        .unwrap()
        .replace("/Root 1 0 R >>", &trailer)
        .into_bytes()
}

/// Acrobat's "encrypt only attachments" names the Identity crypt filter for
/// streams and strings, which means they are stored in the clear. lopdf
/// does not find `Identity` in /CF and falls back to RC4, so the page drew
/// nothing and the note came out as noise. A version 4 handler that omits
/// /StmF and /StrF means the same.
#[test]
fn reads_streams_and_strings_left_unencrypted_by_identity_crypt_filters() {
    for (label, filters) in [
        ("both Identity", "/StmF /Identity /StrF /Identity"),
        (
            "attachments only",
            "/StmF /Identity /StrF /Identity /EFF /StdCF",
        ),
        ("omitted", ""),
    ] {
        let converted = convert(&identity_encrypted_page(filters));
        assert!(
            converted.svg.contains("#FF0000"),
            "{label}: {}",
            converted.svg
        );
        assert!(
            converted.svg.contains("Plain note"),
            "{label}: {}",
            converted.svg
        );
    }
}

/// The same Identity encryption with the catalog, page tree and page kept
/// in an object stream. lopdf scrambled the object stream, failed to
/// unpack it and emptied it, so the file had no pages; it is read again
/// from the file and unpacked.
#[test]
fn unpacks_object_streams_left_unencrypted_by_identity_crypt_filters() {
    let mut index = String::new();
    let mut objects = String::new();
    for (number, object) in [
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
        ),
    ] {
        index.push_str(&format!("{number} {} ", objects.len()));
        objects.push_str(object);
        objects.push(' ');
    }
    let packed = deflate(format!("{index}{objects}").as_bytes());

    let mut file = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |file: &mut Vec<u8>, number: usize, body: &[u8]| {
        offsets.push(file.len());
        file.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        file.extend_from_slice(body);
        file.extend_from_slice(b"\nendobj\n");
    };
    object(&mut file, 4, &stream_body("", RED_SQUARE));
    object(
        &mut file,
        5,
        format!(
            "<< /Filter /Standard /V 4 /R 4 /Length 128 /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> /StmF /Identity /StrF /Identity /O <{IDENTITY_OWNER}> /U <{IDENTITY_USER}> /P -3904 >>"
        )
        .as_bytes(),
    );
    object(
        &mut file,
        6,
        &stream_body(
            &format!(
                "/Type /ObjStm /N 3 /First {} /Filter /FlateDecode",
                index.len()
            ),
            &packed,
        ),
    );
    let xref = file.len();
    // Type 2 rows place objects 1-3 in object stream 6; type 1 rows give
    // the offsets of objects 4-7.
    let mut rows = vec![[0u8, 0, 0, 0, 0, 0xff, 0xff]];
    for index in 0..3u8 {
        rows.push([2, 0, 0, 0, 6, 0, index]);
    }
    for offset in offsets.iter().copied().chain([xref]) {
        let offset = u32::try_from(offset).unwrap().to_be_bytes();
        rows.push([1, offset[0], offset[1], offset[2], offset[3], 0, 0]);
    }
    let rows = rows.concat();
    file.extend_from_slice(b"7 0 obj\n");
    file.extend_from_slice(&stream_body(
        &format!(
            "/Type /XRef /Size 8 /W [1 4 2] /Root 1 0 R /Encrypt 5 0 R /ID [<{IDENTITY_FILE_ID}> <{IDENTITY_FILE_ID}>]"
        ),
        &rows,
    ));
    file.extend_from_slice(format!("\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());

    let converted = convert(&file);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

/// A stream of an encrypted file may choose its own crypt filter with a
/// leading `/Crypt` in /Filter; `Identity` (also what an absent /Name
/// means) leaves it in the clear. With /DecodeParms as an array, as a
/// /Filter array takes, lopdf decrypted the stream with the document's
/// AES filter anyway, and no stream naming `/Crypt` could be decoded, so
/// the whole document failed to convert.
#[test]
fn reads_streams_that_choose_the_identity_crypt_filter() {
    let mut pdf = Pdf::new();
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /XObject << /Fm 5 0 R >> >> >>".to_vec();
    pdf.stream(
        "/Filter [/Crypt] /DecodeParms [<< /Type /CryptFilterDecodeParms >>]",
        b"1 0 0 rg 10 10 50 50 re f /Fm Do",
    );
    pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /Identity >> null]",
        &deflate(b"0 0 1 rg 100 100 50 50 re f"),
    );
    let encrypt = pdf.add(format!(
        "<< /Filter /Standard /V 4 /R 4 /Length 128 /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> /StmF /StdCF /StrF /StdCF /O <{IDENTITY_OWNER}> /U <{IDENTITY_USER}> /P -3904 >>"
    ));
    let bytes = pdf.serialize(0);
    let trailer = bytes
        .windows(14)
        .rposition(|window| window == b"/Root 1 0 R >>")
        .unwrap();
    let mut patched = bytes[..trailer].to_vec();
    patched.extend_from_slice(
        format!(
            "/Root 1 0 R /Encrypt {encrypt} 0 R /ID [<{IDENTITY_FILE_ID}> <{IDENTITY_FILE_ID}>] >>"
        )
        .as_bytes(),
    );
    patched.extend_from_slice(&bytes[trailer + 14..]);
    let converted = convert(&patched);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#0000FF"), "{}", converted.svg);
}

/// `/Crypt` means nothing in a file that is not encrypted, and used to
/// fail the document all the same.
#[test]
fn ignores_a_crypt_filter_in_a_file_that_is_not_encrypted() {
    let mut pdf = Pdf::new();
    let form = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Filter [/Crypt /FlateDecode]",
        &deflate(b"0 0 1 rg 100 100 50 50 re f"),
    );
    let converted = convert(&pdf.page(
        b"1 0 0 rg 10 10 50 50 re f /Fm Do",
        &format!("/XObject << /Fm {form} 0 R >>"),
        "",
    ));
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#0000FF"), "{}", converted.svg);
}

/// A form, annotation appearance or soft-mask group whose data cannot be
/// decoded is left out with a warning; it used to fail the whole document.
#[test]
fn skips_streams_it_cannot_decode_with_a_warning() {
    let mut pdf = Pdf::new();
    let form = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Filter /NoSuchDecode",
        b"0 0 1 rg 100 100 50 50 re f",
    );
    let appearance = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 20 20] /Filter /NoSuchDecode",
        b"0 1 0 rg 0 0 20 20 re f",
    );
    let annotation = pdf.add(format!(
        "<< /Type /Annot /Subtype /Square /Rect [150 150 170 170] /F 4 /AP << /N {appearance} 0 R >> >>"
    ));
    let group = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency >> /Filter /NoSuchDecode",
        b"1 g 0 0 200 200 re f",
    );
    let converted = convert(&pdf.page(
        b"/Fm Do q /M gs 0 1 1 rg 10 150 30 30 re f Q 1 0 0 rg 10 10 50 50 re f",
        &format!(
            "/XObject << /Fm {form} 0 R >> /ExtGState << /M << /SMask << /S /Luminosity /G {group} 0 R >> >> >>"
        ),
        &format!("/Annots [{annotation} 0 R]"),
    ));
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
    assert!(converted.svg.contains("#00FFFF"), "{}", converted.svg);
    for kind in [
        "Form XObject Fm",
        "annotation appearance",
        "soft mask group",
    ] {
        assert!(
            converted
                .warnings
                .iter()
                .any(|warning| warning.contains(kind) && warning.contains("could not be decoded")),
            "{kind}: {:?}",
            converted.warnings
        );
    }
}

/// PDF viewers draw a page whose /UserUnit is zero, negative or not a
/// number at the default unit; it used to fail the document.
#[test]
fn draws_a_page_whose_user_unit_is_unusable_at_the_default_unit() {
    for unit in ["0", "-2", "/Big"] {
        let converted = convert(&Pdf::new().page(RED_SQUARE, "", &format!("/UserUnit {unit}")));
        assert!(
            converted.svg.contains("width=\"200pt\""),
            "{unit}: {}",
            converted.svg
        );
        assert!(
            converted.svg.contains("#FF0000"),
            "{unit}: {}",
            converted.svg
        );
        assert!(
            converted
                .warnings
                .iter()
                .any(|warning| warning.contains("drawn at UserUnit 1")),
            "{unit}: {:?}",
            converted.warnings
        );
    }
}

/// When the cross-reference table has to be rebuilt, the catalog was found
/// only by its `/Type /Catalog`; one without it failed the document. The
/// trailer's /Root still names it, as PDF viewers use.
#[test]
fn finds_a_catalog_without_its_type_through_the_trailer() {
    let mut pdf = Pdf::new();
    let mut bytes = pdf_without_catalog_type(&mut pdf);
    // Point startxref past the end, so the table has to be rebuilt.
    let at = bytes
        .windows(9)
        .rposition(|window| window == b"startxref")
        .unwrap();
    bytes.truncate(at);
    bytes.extend_from_slice(b"startxref\n999999\n%%EOF\n");
    let converted = convert(&bytes);
    assert!(converted.svg.contains("#FF0000"), "{}", converted.svg);
}

fn pdf_without_catalog_type(pdf: &mut Pdf) -> Vec<u8> {
    let content = pdf.stream("", RED_SQUARE);
    pdf.objects[0] = b"<< /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] =
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents {content} 0 R >>")
            .into_bytes();
    pdf.serialize(0)
}

/// Entries of a page box may be indirect references to numbers, which
/// PDF viewers follow. The box came out short and the page fell back to a
/// default size.
#[test]
fn reads_page_boxes_whose_entries_are_references() {
    let mut pdf = Pdf::new();
    let content = pdf.stream("", RED_SQUARE);
    let width = pdf.add("300");
    let height = pdf.add("250");
    pdf.objects[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
    pdf.objects[1] = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec();
    pdf.objects[2] = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 0 R {height} 0 R] /Contents {content} 0 R >>"
    )
    .into_bytes();
    let converted = convert(&pdf.serialize(0));
    assert!(
        converted.svg.contains("width=\"300pt\" height=\"250pt\""),
        "{}",
        converted.svg
    );
}

/// `d`, an absolute `M`/`L`/`Z` path spelled as `common::absolute` spells
/// it, with `matrix` applied to its points: what the writer writes for a
/// path whose own transform only mirrors and moves.
fn transformed(path: &str, [a, b, c, d, e, f]: [f64; 6]) -> String {
    let tokens = path.split_whitespace().collect::<Vec<_>>();
    let mut out = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        match tokens[index] {
            "Z" => {
                out.push("Z".to_owned());
                index += 1;
            }
            command @ ("M" | "L") => {
                let x: f64 = tokens[index + 1].parse().unwrap();
                let y: f64 = tokens[index + 2].parse().unwrap();
                out.push(format!(
                    "{command} {} {}",
                    a * x + c * y + e,
                    b * x + d * y + f
                ));
                index += 3;
            }
            other => panic!("{other} in {path}"),
        }
    }
    out.join(" ")
}

/// An operator given more operands than it takes uses the last ones, and
/// one given too few, or one of the wrong type, is skipped, as poppler and
/// pdf.js read content. docsvg read the first operands and filled missing
/// ones with defaults, so `1 0 0 1 rg` painted red where viewers paint
/// blue, and `1 0 rg` painted red where they keep the colour before it.
#[test]
fn reads_operators_with_the_wrong_number_of_operands_as_viewers_do() {
    let converted = convert(&Pdf::new().page(
        b"1 0 0 1 rg 9 1 0 0 1 20 30 cm 0 0 10 10 re f \
          0 1 0 rg 1 0 rg 1 (x) 0 rg 20 20 re 40 0 10 10 re f",
        "",
        "",
    ));
    let svg = &converted.svg;
    let fills = svg
        .split("<path ")
        .skip(1)
        .map(|element| {
            let attribute = |name: &str| {
                element
                    .split(&format!(" {name}=\""))
                    .nth(1)
                    .and_then(|rest| rest.split('"').next())
                    .unwrap_or_default()
                    .to_owned()
            };
            let d = common::absolute(&format!(" d=\"{}\"", attribute("d")));
            let d = d[" d=\"".len()..d.len() - 1].to_owned();
            (d, attribute("fill"), attribute("transform"))
        })
        .collect::<Vec<_>>();
    // Both paths are drawn through matrix(1 0 0 -1 20 170), the page flip
    // after `cm`, which the writer applies to their points instead of
    // writing it as a transform.
    let matrix = [1.0, 0.0, 0.0, -1.0, 20.0, 170.0];
    assert_eq!(
        fills,
        [
            (
                transformed("M 0 0 L 10 0 L 10 10 L 0 10 Z", matrix),
                "#0000FF".to_owned(),
                String::new()
            ),
            (
                transformed("M 40 0 L 50 0 L 50 10 L 40 10 Z", matrix),
                "#00FF00".to_owned(),
                String::new()
            ),
        ],
        "{svg}"
    );
    for warning in [
        "PDF operator cm has extra operands; the last 6 were used",
        "PDF operator rg has too few operands and was ignored",
        "PDF operator rg has an operand of the wrong type and was ignored",
        "PDF operator re has too few operands and was ignored",
    ] {
        assert!(
            converted.warnings.iter().any(|seen| seen == warning),
            "{warning}: {:?}",
            converted.warnings
        );
    }
}

/// Each entry of a filter array is a reference to the same large stream,
/// which used to be copied for each.
#[test]
fn does_not_copy_an_object_for_each_filter_that_names_it() {
    let mut pdf = Pdf::new();
    let large = pdf.stream("", &vec![b' '; 2_000_000]);
    let entries = format!("{large} 0 R ").repeat(5_000);
    pdf.stream(
        &format!("/Filter [{entries}] /DecodeParms [{entries}]"),
        b"",
    );
    let converted = convert(&pdf.page(RED_SQUARE, "", ""));
    assert!(converted.svg.contains("#FF0000"));
}

/// The search for the catalog used to look at every object, and at the whole
/// object, for each time the name appears.
#[test]
fn finds_the_catalog_among_many_names_of_one() {
    let mut pdf = Pdf::new();
    for _ in 0..20_000 {
        pdf.add("null");
    }
    let mut bytes = pdf.page(RED_SQUARE, "", "");
    let at = bytes
        .windows(9)
        .rposition(|window| window == b"startxref")
        .unwrap();
    bytes.truncate(at);
    bytes.extend_from_slice(&b"/Catalog ".repeat(400_000));
    bytes.extend_from_slice(b"\nstartxref\n999999999\n%%EOF\n");
    let began = std::time::Instant::now();
    let converted = convert(&bytes);
    assert!(converted.svg.contains("#FF0000"));
    assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());
}

#[test]
fn hex_content_over_the_stream_limit_is_not_read() {
    let mut pdf = Pdf::new();
    let content = "20".repeat(1_500_000);
    let content = pdf.stream("/Filter /ASCIIHexDecode", content.as_bytes());
    let page = String::from_utf8(pdf.page(b"", "", "")).unwrap();
    let own = page
        .split("/Contents ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    // The same length, so the offsets stay.
    let page = page.replace(
        &format!("/Contents {own} 0 R"),
        &format!("/Contents {content} 0 R"),
    );
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("input.pdf");
    fs::write(&input, page).unwrap();
    let options = ConvertOptions {
        max_zip_entry_bytes: 1024 * 1024,
        ..ConvertOptions::default()
    };
    let error = convert_path(&input, temporary.path().join("out"), &options).unwrap_err();
    assert!(error.to_string().contains("exceeds"), "{error}");
}

/// A line of no width is as thin in a pattern cell or a Type3 glyph as on
/// the page.
#[test]
fn hairlines_keep_their_width_in_scaled_content() {
    let mut pdf = Pdf::new();
    let pattern = pdf.stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >> /Matrix [50 0 0 50 0 0]",
        b"0 w 0 0 m 1 1 l S",
    );
    let glyph = pdf.stream("", b"1000 0 d0 0 w 0 0 m 500 500 l S");
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {glyph} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >>"
    ));
    let converted = convert(&pdf.page(
        b"/Pattern cs /P scn 0 0 100 100 re f BT /T3 20 Tf 120 120 Td (a) Tj ET",
        &format!("/Pattern << /P {pattern} 0 R >> /Font << /T3 {font} 0 R >>"),
        "",
    ));
    let widths = converted
        .svg
        .split("stroke-width=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    // 0.25 points on the page, over 50 and over 20 / 1000.
    for expected in [0.005, 12.5] {
        assert!(
            widths
                .iter()
                .any(|width| (width - expected).abs() < expected * 0.01),
            "{expected}: {widths:?}"
        );
    }
}
