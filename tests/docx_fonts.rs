//! Fonts that a Word document holds itself: text is measured with them, and
//! drawn with them for those who ask.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const KEY: &str = "{00112233-4455-6677-8899-AABBCCDDEEFF}";

/// A font whose letters from a to z are squares, one and a half times as wide
/// as the text is high, with lines no higher than that.
fn font() -> Vec<u8> {
    fn words(values: &[i32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| (*value as u16).to_be_bytes())
            .collect()
    }
    fn longs(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    }
    let mut head = longs(&[0x0001_0000, 0, 0, 0x5f0f_3cf5]);
    head.extend(words(&[
        0, 1_000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1_000, 1_000, 0, 8, 2, 0, 0,
    ]));
    let hhea = words(&[
        1, 0, 800, -200, 0, 1_500, 0, 0, 1_000, 1, 0, 0, 0, 0, 0, 0, 0, 3,
    ]);
    let mut maxp = words(&[1, 0, 3, 4, 1]);
    maxp.resize(32, 0);
    let hmtx = words(&[600, 0, 1_500, 0, 1_000, 0]);
    // A square from the foot of the text to its top.
    let mut glyph = words(&[1, 0, 0, 1_000, 1_000, 3, 0]);
    glyph.extend([1, 1, 1, 1]);
    glyph.extend(words(&[0, 1_000, 0, -1_000, 0, 0, 1_000, 0]));
    let length = glyph.len() as i32;
    let loca = words(&[0, 0, length / 2, length / 2]);
    let groups = ('a'..='z').map(|letter| (u32::from(letter), 1));
    let groups = std::iter::once((32, 2)).chain(groups).collect::<Vec<_>>();
    let count = groups.len() as u32;
    let mut cmap = words(&[0, 1, 3, 10]);
    cmap.extend(longs(&[12]));
    cmap.extend(words(&[12, 0]));
    cmap.extend(longs(&[16 + 12 * count, 0, count]));
    for (letter, glyph) in groups {
        cmap.extend(longs(&[letter, letter, glyph]));
    }
    let tables = [
        (b"cmap", cmap),
        (b"glyf", glyph),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
    ];
    let mut data = longs(&[0x0001_0000]);
    data.extend(words(&[tables.len() as i32, 64, 2, 48]));
    let mut body = Vec::new();
    for (tag, mut table) in tables {
        let length = table.len() as u32;
        table.resize(table.len().next_multiple_of(4), 0);
        data.extend(tag);
        data.extend(longs(&[0, (12 + 16 * 7 + body.len()) as u32, length]));
        body.extend(table);
    }
    data.extend(body);
    data
}

/// A page with room for 300 points of text, set in `name` at 10 points.
fn page(name: &str, text: &str, file: &[u8], outline: bool) -> String {
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let words = text
        .split('|')
        .map(|run| {
            let (font, run) = run.split_once(':').unwrap_or((name, run));
            format!(
                r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:sz w:val="20"/></w:rPr><w:t xml:space="preserve">{run}</w:t></w:r>"#
            )
        })
        .collect::<String>();
    let document = format!(
        r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>{words}</w:p><w:sectPr><w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr></w:body></w:document>"#
    );
    let table = format!(
        r#"<w:fonts xmlns:w="w" xmlns:r="r"><w:font w:name="{name}"><w:altName w:val="Arial"/><w:embedRegular r:id="rId1" w:fontKey="{KEY}"/></w:font></w:fonts>"#
    );
    let relationships = |kind: &str, target: &str| {
        format!(
            r#"<Relationships><Relationship Id="rId1" Type="{office}/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    // The key is laid over the first 32 bytes, its last byte first.
    let mut locked = file.to_vec();
    for (index, byte) in locked.iter_mut().take(32).enumerate() {
        *byte ^= 0xff - 0x11 * (index % 16) as u8;
    }
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("document.docx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    let to_table = relationships("fontTable", "fontTable.xml");
    let to_font = relationships("font", "fonts/font1.odttf");
    for (name, content) in [
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", to_table.as_bytes()),
        ("word/fontTable.xml", table.as_bytes()),
        ("word/_rels/fontTable.xml.rels", to_font.as_bytes()),
        ("word/fonts/font1.odttf", &locked),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let options = ConvertOptions {
        outline_embedded_pdf_text: outline,
        ..ConvertOptions::default()
    };
    convert_path(&input, &output, &options).unwrap();
    fs::read_to_string(output.join("page-0001.svg")).unwrap()
}

/// The height of each line.
fn lines(svg: &str) -> Vec<f64> {
    svg.split("<text ")
        .skip(1)
        .map(|text| {
            let (_, y) = text.split_once(" y=\"").unwrap();
            y.split('"').next().unwrap().parse().unwrap()
        })
        .collect()
}

const WORDS: &str = "aaaaaaaaa bbbbbbbbb ccccccccc ddddddddd";

#[test]
fn lines_break_and_stand_as_the_font_in_the_document_says() {
    let svg = page("Squares", WORDS, &font(), false);
    // Two words of 135 points and a space fit in a line of 300.
    let found = lines(&svg);
    assert_eq!(found.len(), 2, "{svg}");
    assert!((found[1] - found[0] - 10.0).abs() < 0.01, "{found:?}");
    assert!((found[0] - 58.0).abs() < 0.2, "{found:?}");
    // Another font is made as wide.
    assert!(svg.contains("textLength=\"280\""), "{svg}");
}

#[test]
fn a_font_that_computers_have_is_not_read_from_the_document() {
    let svg = page("Arial", WORDS, &font(), false);
    assert_eq!(lines(&svg).len(), 1, "{svg}");
}

#[test]
fn a_font_that_cannot_be_read_is_as_good_as_none() {
    for file in [&b""[..], b"not a font", &font()[..90]] {
        let svg = page("Squares", WORDS, file, false);
        // Its other name is that of a known font.
        assert_eq!(lines(&svg).len(), 1, "{svg}");
    }
}

#[test]
fn letters_are_drawn_with_the_font_of_the_document_on_request() {
    let svg = page("Squares", "ab|Arial: and |ba", &font(), true);
    let outlines = svg.matches("data-content-kind=\"text-outline\"").count();
    assert_eq!(outlines, 2, "{svg}");
    // The square of each letter, 10 points high.
    assert!(svg.contains("M50 59.38L60 59.38L60 49.38"), "{svg}");
    assert!(svg.contains(" and "), "{svg}");
    assert!(svg.contains("embedded font Squares was outlined"), "{svg}");
    // Not where nobody asked.
    let svg = page("Squares", "ab", &font(), false);
    assert!(!svg.contains("text-outline"), "{svg}");
}

#[test]
fn a_letter_that_the_font_lacks_leaves_its_run_as_text() {
    let svg = page("Squares", "aXb", &font(), true);
    assert!(!svg.contains("text-outline"), "{svg}");
    assert!(svg.contains("aXb"), "{svg}");
}
