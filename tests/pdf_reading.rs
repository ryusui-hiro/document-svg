//! PDF constructs found in the wild that used to be lost or drawn wrong:
//! what a page looks like is read from its rendered pixels. Every PDF here
//! is written by the test itself.

use std::fs;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;

#[allow(dead_code)]
#[path = "../src/pdf/font_test_data.rs"]
mod font_test_data;

/// A minimal PDF writer: objects are numbered from 1 in the order added.
#[derive(Default)]
struct Pdf {
    objects: Vec<Vec<u8>>,
}

impl Pdf {
    fn add(&mut self, body: impl AsRef<[u8]>) -> usize {
        self.objects.push(body.as_ref().to_vec());
        self.objects.len()
    }

    fn stream(&mut self, dictionary: &str, data: impl AsRef<[u8]>) -> usize {
        let data = data.as_ref();
        let mut body = format!("<< {dictionary} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        self.add(body)
    }

    /// A page of 200 by 200 points.
    fn page(self, resources: &str, content: impl AsRef<[u8]>, extra: &str) -> Vec<u8> {
        self.page_of(resources, content, extra, "")
    }

    fn page_of(
        mut self,
        resources: &str,
        content: impl AsRef<[u8]>,
        extra: &str,
        catalog: &str,
    ) -> Vec<u8> {
        let content = self.stream("", content);
        let pages = self.objects.len() + 2;
        let page = self.add(format!(
            "<< /Type /Page /Parent {pages} 0 R /MediaBox [0 0 200 200] /Resources << {resources} >> /Contents {content} 0 R {extra} >>"
        ));
        self.add(format!("<< /Type /Pages /Kids [{page} 0 R] /Count 1 >>"));
        let root = self.add(format!("<< /Type /Catalog /Pages {pages} 0 R {catalog} >>"));
        let mut output = b"%PDF-1.7\n".to_vec();
        let mut table = String::new();
        for (index, body) in self.objects.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", output.len()));
            output.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            output.extend_from_slice(body);
            output.extend_from_slice(b"\nendobj\n");
        }
        let start = output.len();
        let size = self.objects.len() + 1;
        output.extend_from_slice(
            format!(
                "xref\n0 {size}\n0000000000 65535 f \n{table}trailer\n<< /Size {size} /Root {root} 0 R >>\nstartxref\n{start}\n%%EOF\n"
            )
            .as_bytes(),
        );
        output
    }
}

struct Page {
    svg: String,
    warnings: Vec<String>,
    pixels: resvg::tiny_skia::Pixmap,
}

impl Page {
    /// The colour at a point given in PDF coordinates, over white paper.
    fn at(&self, x: f64, y: f64) -> [u8; 3] {
        let pixel = self
            .pixels
            .pixel(x as u32, (200.0 - y) as u32)
            .expect("a point on the page");
        [pixel.red(), pixel.green(), pixel.blue()]
    }
}

fn try_convert(pdf: &[u8], password: Option<&str>) -> Result<Page, String> {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("input.pdf");
    let output = temporary.path().join("out");
    fs::write(&input, pdf).unwrap();
    let options = ConvertOptions {
        password: password.map(str::to_owned),
        ..ConvertOptions::default()
    };
    let report = convert_path(&input, &output, &options).map_err(|error| error.to_string())?;
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixels = resvg::tiny_skia::Pixmap::new(200, 200).unwrap();
    pixels.fill(resvg::tiny_skia::Color::WHITE);
    let size = tree.size();
    let scale =
        resvg::tiny_skia::Transform::from_scale(200.0 / size.width(), 200.0 / size.height());
    resvg::render(&tree, scale, &mut pixels.as_mut());
    Ok(Page {
        svg,
        warnings: report.pages[0].warnings.clone(),
        pixels,
    })
}

fn convert(pdf: &[u8]) -> Page {
    try_convert(pdf, None).unwrap()
}

const WHITE: [u8; 3] = [255; 3];
const BLACK: [u8; 3] = [0; 3];
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];

fn near(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= 6)
}

#[test]
fn a_form_draws_inside_its_box_and_keeps_an_unfinished_clip_to_itself() {
    let mut pdf = Pdf::default();
    let form = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 50]",
        "1 0 0 rg 0 0 100 100 re f 0 0 1 1 re W",
    );
    let page = convert(&pdf.page(
        &format!("/XObject << /F {form} 0 R >>"),
        "q /F Do Q 0 0 1 rg 120 120 50 50 re f",
        "",
    ));
    assert_eq!(page.at(25.0, 25.0), RED);
    assert_eq!(page.at(75.0, 75.0), WHITE);
    assert_eq!(page.at(140.0, 140.0), BLUE);
}

#[test]
fn an_appearance_draws_inside_its_box() {
    let mut pdf = Pdf::default();
    let appearance = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 20]",
        "0 1 0 rg 0 0 40 20 re f 0 g 60 0 40 20 re f",
    );
    let page = convert(&pdf.page(
        "",
        "",
        &format!(
            "/Annots [<< /Subtype /Widget /FT /Tx /Rect [20 20 60 40] /AP << /N {appearance} 0 R >> >>]"
        ),
    ));
    assert_eq!(page.at(40.0, 30.0), GREEN);
    assert_eq!(page.at(100.0, 30.0), WHITE);
}

#[test]
fn choice_fields_without_an_appearance_show_their_box_options_and_selection() {
    let options = "/Opt [[(1) (Apple)] [(2) (Pear)] [(1) (Plum)]]";
    let look = "/MK << /BG [0 1 0] /BC [1 0 0] >> /DA (/Helv 10 Tf 0 g) /Subtype /Widget /FT /Ch";
    let page = convert(&Pdf::default().page(
        "",
        "",
        &format!(
            "/Annots [<< {look} {options} /Rect [20 100 120 160] /V (1) /I [2] >> << {look} {options} /Ff 131072 /Rect [20 20 120 40] /V (1) /I [2] >>]"
        ),
    ));
    for option in ["Apple", "Pear"] {
        assert_eq!(page.svg.matches(option).count(), 1, "{option}");
    }
    // Two options share the value; the index says which one it is.
    assert_eq!(page.svg.matches("Plum").count(), 2);
    assert_eq!(page.svg.matches("pdf-widget-selection").count(), 1);
    // The box, its border, and the third line marked.
    assert_eq!(page.at(110.0, 110.0), GREEN);
    assert!(
        near(page.at(20.0, 130.0), RED),
        "{:?}",
        page.at(20.0, 130.0)
    );
    assert!(near(page.at(110.0, 129.0), [0xB3, 0xD1, 0xEA]));
}

#[test]
fn a_comb_field_gives_each_character_its_own_cell() {
    let page = convert(&Pdf::default().page(
        "",
        "",
        "/Annots [<< /Subtype /Widget /FT /Tx /Ff 16777216 /MaxLen 4 /V (WXYZ) /DA (/Helv 10 Tf 0 g) /Rect [20 20 100 40] >>]",
    ));
    for letter in ["W", "X", "Y", "Z"] {
        assert!(page.svg.contains(&format!(">{letter}<")), "{}", page.svg);
    }
    assert!(!page.svg.contains("WXYZ"));
}

#[test]
fn a_transfer_function_changes_the_colours_painted_under_it() {
    let invert = "<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let image = "/Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let mut pdf = Pdf::default();
    let image = pdf.stream(image, [0u8]);
    let page = convert(&pdf.page(
        &format!(
            "/ExtGState << /I << /TR {invert} >> /D << /TR2 /Default >> >> /XObject << /M {image} 0 R >>"
        ),
        "0 1 1 rg /I gs 0 0 50 50 re f q 50 0 0 50 100 0 cm /M Do Q /D gs 0 100 50 50 re f",
        "",
    ));
    assert_eq!(page.at(25.0, 25.0), RED);
    assert_eq!(page.at(125.0, 25.0), WHITE);
    assert_eq!(page.at(25.0, 125.0), [0, 255, 255]);
    assert!(
        !page
            .warnings
            .iter()
            .any(|warning| warning.contains("ransfer")),
        "{:?}",
        page.warnings
    );
}

#[test]
fn a_stencil_is_painted_with_the_pattern_that_fills() {
    let mut pdf = Pdf::default();
    // The left half of the stencil is painted.
    let stencil = pdf.stream(
        "/Subtype /Image /ImageMask true /Width 2 /Height 1 /BitsPerComponent 1",
        [0b0100_0000u8],
    );
    let page = convert(&pdf.page(
        &format!(
            "/XObject << /M {stencil} 0 R >> /Pattern << /P << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 0 100] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>"
        ),
        "/Pattern cs /P scn q 100 0 0 100 0 0 cm /M Do Q",
        "",
    ));
    let (low, high) = (page.at(25.0, 4.0), page.at(25.0, 96.0));
    assert!(low[0] > 220 && low[2] < 40, "{low:?}");
    assert!(high[2] > 220 && high[0] < 40, "{high:?}");
    assert_eq!(page.at(75.0, 50.0), WHITE);
}

#[test]
fn a_gradient_stays_where_the_page_puts_it_whatever_the_matrix() {
    let gradient = "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    let page = convert(&Pdf::default().page(
        &format!("/Pattern << /P {gradient} >>"),
        "/Pattern cs /P scn 0.5 0 0 0.5 0 0 cm 0 0 400 400 re f",
        "",
    ));
    for (x, blue) in [(2.0, 0u8), (100.0, 128), (198.0, 255)] {
        let colour = page.at(x, 100.0);
        assert!(colour[2].abs_diff(blue) < 12, "{x}: {colour:?}");
    }
}

#[test]
fn a_fine_function_shading_becomes_a_picture() {
    let mut pdf = Pdf::default();
    let function = pdf.stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
        "{ 0 }",
    );
    let page = convert(&pdf.page(
        &format!(
            "/Shading << /S << /ShadingType 1 /ColorSpace /DeviceRGB /Matrix [200 0 0 200 0 0] /Function {function} 0 R >> >>"
        ),
        "/S sh",
        "",
    ));
    // x and y are red and green.
    let right = page.at(190.0, 10.0);
    let top = page.at(10.0, 190.0);
    assert!(right[0] > 230 && right[1] < 25, "{right:?}");
    assert!(top[1] > 230 && top[0] < 25, "{top:?}");
    assert!(page.svg.contains("<image"), "drawn as one picture");
    assert!(page.svg.matches("<path").count() < 100);
}

#[test]
fn the_constant_alpha_and_the_mask_of_an_image_apply_to_it() {
    let mut pdf = Pdf::default();
    let common = "/Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let plain = pdf.stream(common, [0u8]);
    let clear = pdf.stream(common, [0u8]);
    let masked = pdf.stream(&format!("{common} /SMask {clear} 0 R"), [0u8]);
    let page = convert(&pdf.page(
        &format!("/ExtGState << /H << /ca 0.5 >> >> /XObject << /A {plain} 0 R /B {masked} 0 R >>"),
        "q 50 0 0 50 100 0 cm /B Do Q /H gs 50 0 0 50 0 0 cm /A Do",
        "",
    ));
    assert!(
        near(page.at(25.0, 25.0), [128; 3]),
        "{:?}",
        page.at(25.0, 25.0)
    );
    assert_eq!(page.at(125.0, 25.0), WHITE);
}

#[test]
fn numbers_kept_in_their_own_objects_are_read() {
    let mut pdf = Pdf::default();
    let white = pdf.add("[0.9505 1 1.089]");
    let gamma = pdf.add("[1 1 1]");
    let box_ = pdf.add("[0 0 50 50]");
    let form = pdf.stream(
        &format!("/Subtype /Form /BBox {box_} 0 R"),
        "/C cs 1 1 1 sc 0 0 50 50 re f 0 0 0 sc 50 0 100 100 re f 10 10 10 10 re f",
    );
    let page = convert(&pdf.page(
        &format!(
            "/ColorSpace << /C [/CalRGB << /WhitePoint {white} 0 R /Gamma {gamma} 0 R /Matrix [0.4124 0.2126 0.0193 0.3576 0.7152 0.1192 0.1805 0.0722 0.9505] >>] >> /XObject << /F {form} 0 R >>"
        ),
        "/F Do",
        "",
    ));
    assert!(near(page.at(35.0, 35.0), WHITE));
    assert!(near(page.at(15.0, 15.0), BLACK));
    assert!(near(page.at(75.0, 25.0), WHITE), "outside the box");
}

#[test]
fn slips_in_page_content_cost_only_themselves() {
    let page = convert(&Pdf::default().page(
        "",
        // A lone minus is zero, an operator runs into the next number, a
        // string is never closed at the very end.
        "1 0 0 rg - 0 50 50 re f0 1 0 rg 100 0 50 50 re f\n0 0 1 rg 0 100 50 50 re f (never closed",
        "",
    ));
    assert_eq!(page.at(25.0, 25.0), RED);
    assert_eq!(page.at(125.0, 25.0), GREEN);
    assert_eq!(page.at(25.0, 125.0), BLUE);
}

#[test]
fn a_file_without_a_usable_table_of_objects_is_rebuilt() {
    let whole = Pdf::default().page("", "1 0 0 rg 0 0 50 50 re f", "");
    let table = whole
        .windows(5)
        .position(|window| window == b"xref\n")
        .unwrap();
    let mut wrong = b"junk before the header\n".to_vec();
    wrong.extend_from_slice(&whole);
    for damaged in [&whole[..table], &wrong[..]] {
        assert_eq!(convert(damaged).at(25.0, 25.0), RED);
    }
}

#[test]
fn a_password_opens_a_file_that_needs_one() {
    use lopdf::{Document, EncryptionState, EncryptionVersion, Permissions};

    let plain = Pdf::default().page("", "1 0 0 rg 0 0 50 50 re f", "");
    let mut document = Document::load_mem(&plain).unwrap();
    let id = lopdf::Object::string_literal("0123456789abcdef");
    document.trailer.set("ID", vec![id.clone(), id]);
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &document,
        owner_password: "owner",
        user_password: "open sesame",
        key_length: 128,
        permissions: Permissions::all(),
    })
    .unwrap();
    document.encrypt(&state).unwrap();
    let mut locked = Vec::new();
    document.save_to(&mut locked).unwrap();

    let refused = |password| try_convert(&locked, password).err().unwrap();
    assert!(refused(None).contains("needs a password"));
    assert!(refused(Some("guess")).contains("does not open"));
    for password in ["open sesame", "owner"] {
        let page = try_convert(&locked, Some(password)).unwrap();
        assert_eq!(page.at(25.0, 25.0), RED, "{password}");
    }
}

/// A page that shows `text` with a font of one 500-unit square, `A`.
fn square_page(font_extra: &str, text: &str) -> Page {
    let mut pdf = Pdf::default();
    let program = font_test_data::font(None, false, false);
    let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontBBox [0 0 600 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 {file} 0 R >>"
    ));
    let font = pdf.add(format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Box /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R {font_extra} >>"
    ));
    convert(&pdf.page(
        &format!("/Font << /F1 {font} 0 R >>"),
        format!("BT /F1 40 Tf 10 100 Td {text} ET"),
        "",
    ))
}

#[test]
fn widths_the_pdf_leaves_out_come_from_the_font() {
    let given = square_page("/FirstChar 65 /LastChar 65 /Widths [600]", "(AAA) Tj");
    let left_out = square_page("", "(AAA) Tj");
    assert_eq!(given.pixels.data(), left_out.pixels.data());
}

#[test]
fn an_extended_graphics_state_can_set_the_font() {
    let set = Pdf::default().page(
        "/ExtGState << /G << /Font [<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> 24] >> >>",
        "/G gs BT 10 100 Td (Set by gs) Tj ET",
        "",
    );
    let page = convert(&set);
    assert!(page.svg.contains("Set by gs"), "{}", page.svg);
    assert!(page.svg.contains("font-size=\"24"), "{}", page.svg);
}

#[test]
fn a_font_outside_the_file_shows_the_characters_of_its_encoding() {
    let mut pdf = Pdf::default();
    // A map that claims every code is an X.
    let unicode = pdf.stream(
        "",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <41> <43> [<0058> <0058> <0058>] endbfrange",
    );
    let page = convert(&pdf.page(
        &format!(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode {unicode} 0 R >> >>"
        ),
        "BT /F1 24 Tf 10 100 Td (ABC) Tj ET",
        "",
    ));
    assert!(page.svg.contains("ABC"), "{}", page.svg);
}

#[test]
fn a_layer_for_print_only_is_not_shown() {
    let mut pdf = Pdf::default();
    let print = pdf.add("<< /Type /OCG /Name (Print) /Usage << /View << /ViewState /OFF >> >> >>");
    let screen =
        pdf.add("<< /Type /OCG /Name (Screen) /Usage << /Print << /PrintState /OFF >> >> >>");
    let page = convert(&pdf.page_of(
        &format!("/Properties << /P {print} 0 R /S {screen} 0 R >>"),
        "/OC /P BDC 0 0 50 50 re f EMC /OC /S BDC 100 0 50 50 re f EMC",
        "",
        &format!("/OCProperties << /OCGs [{print} 0 R {screen} 0 R] /D << >> >>"),
    ));
    assert_eq!(page.at(25.0, 25.0), WHITE);
    assert_eq!(page.at(125.0, 25.0), BLACK);
}

/// What a subset says of its own weight counts only where the PDF does not
/// say otherwise.
#[test]
fn a_font_is_bold_by_its_program_unless_the_pdf_gives_thin_stems() {
    let mut program = font_test_data::font(None, false, false);
    let tables = usize::from(u16::from_be_bytes([program[4], program[5]]));
    let head = (0..tables)
        .map(|index| 12 + index * 16)
        .find(|entry| &program[*entry..*entry + 4] == b"head")
        .unwrap();
    let head = u32::from_be_bytes(program[head + 8..head + 12].try_into().unwrap()) as usize;
    program[head + 45] |= 1;
    for (stem, bold) in [(140, true), (48, false)] {
        let mut pdf = Pdf::default();
        let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
        let descriptor = pdf.add(format!(
            "<< /Type /FontDescriptor /FontName /Arial /Flags 32 /StemV {stem} /FontFile2 {file} 0 R >>"
        ));
        let page = convert(&pdf.page(
            &format!("/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >> >>"),
            "BT /F1 40 Tf 10 100 Td (AAA) Tj ET",
            "",
        ));
        assert_eq!(
            page.svg.contains("font-weight=\"700\""),
            bold,
            "{}",
            page.svg
        );
    }
}

#[test]
fn a_page_box_without_an_area_is_letter_paper() {
    let mut whole = String::from_utf8(Pdf::default().page("", "0 0 50 50 re f", "")).unwrap();
    whole = whole.replace("[0 0 200 200]", "[0 0 000 000]");
    let page = convert(whole.as_bytes());
    assert!(page.svg.contains("viewBox=\"0 0 612 792\""), "{}", page.svg);
}

/// A glyph whose data counts no contours ended the program with a panic
/// inside the font rasteriser.
#[test]
fn a_glyph_without_contours_draws_nothing() {
    let mut program = font_test_data::font(None, false, false);
    let entry = |tag: &[u8]| {
        let tables = usize::from(u16::from_be_bytes([program[4], program[5]]));
        let at = (0..tables)
            .map(|index| 12 + index * 16)
            .find(|at| &program[*at..*at + 4] == tag)
            .unwrap();
        u32::from_be_bytes(program[at + 8..at + 12].try_into().unwrap()) as usize
    };
    let (glyf, loca, head) = (entry(b"glyf"), entry(b"loca"), entry(b"head"));
    let long = program[head + 51] == 1;
    let start = |glyph: usize| {
        if long {
            let at = loca + glyph * 4;
            u32::from_be_bytes(program[at..at + 4].try_into().unwrap()) as usize
        } else {
            let at = loca + glyph * 2;
            usize::from(u16::from_be_bytes([program[at], program[at + 1]])) * 2
        }
    };
    let square = (0..8)
        .find(|glyph| start(glyph + 1) > start(*glyph))
        .map(start)
        .unwrap();
    program[glyf + square..glyf + square + 2].copy_from_slice(&[0, 0]);
    let mut pdf = Pdf::default();
    let file = pdf.stream(&format!("/Length1 {}", program.len()), &program);
    let descriptor = pdf.add(format!(
        "<< /Type /FontDescriptor /FontName /Box /Flags 32 /FontFile2 {file} 0 R >>"
    ));
    let page = convert(&pdf.page(
        &format!("/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /Box /Encoding /WinAnsiEncoding /FontDescriptor {descriptor} 0 R >> >>"),
        "BT /F1 40 Tf 10 100 Td (AAA) Tj ET 0 0 50 50 re f",
        "",
    ));
    assert_eq!(page.at(25.0, 25.0), BLACK);
}
