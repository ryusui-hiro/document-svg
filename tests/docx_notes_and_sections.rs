//! Notes in columns, vertical text and the pages of sections in Word
//! documents. The places these tests expect follow from rules checked against
//! PDFs that Word exported.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Arial at 10 points, in lines of 12 points.
const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="ＭＳ 明朝" w:hAnsi="Arial"/><w:sz w:val="20"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:line="240" w:lineRule="exact"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>"#;

/// A page of 400 by 300 points with margins of 50 points.
const PAGE: &str = r#"<w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/>"#;

fn pages(body: &str, notes: &str, settings: &str) -> Vec<String> {
    let document = format!(r#"<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>"#);
    let notes = format!(r#"<w:footnotes xmlns:w="w">{notes}</w:footnotes>"#);
    let mode = r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>"#;
    let mode = if settings.contains("compatibilityMode") {
        ""
    } else {
        mode
    };
    let settings = format!(r#"<w:settings xmlns:w="w">{settings}{mode}</w:settings>"#);
    let relationships = ["styles", "footnotes", "settings"]
        .map(|part| {
            format!(r#"<Relationship Id="{part}" Type="{OFFICE}/{part}" Target="{part}.xml"/>"#)
        })
        .concat();
    let relationships = format!("<Relationships>{relationships}</Relationships>");
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("document.docx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in [
        ("word/document.xml", document.as_str()),
        ("word/_rels/document.xml.rels", &relationships),
        ("word/styles.xml", STYLES),
        ("word/footnotes.xml", &notes),
        ("word/settings.xml", &settings),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let result = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    (1..=result.pages.len())
        .map(|page| fs::read_to_string(output.join(format!("page-{page:04}.svg"))).unwrap())
        .collect()
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn lines(name: &str, count: usize) -> String {
    (0..count)
        .map(|line| paragraph(&format!("{name} {line}")))
        .collect()
}

fn note(id: usize, name: &str, count: usize) -> String {
    format!(
        r#"<w:footnote w:id="{id}">{}</w:footnote>"#,
        lines(name, count)
    )
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let (_, rest) = element.split_once(&format!(" {name}=\""))?;
    Some(rest.split('"').next()?.to_owned())
}

/// Where the text stands on the page, and whether it is turned.
fn place(svg: &str, text: &str) -> (f64, f64, bool) {
    let at = svg
        .find(&format!(">{text}</tspan>"))
        .unwrap_or_else(|| panic!("no {text}: {svg}"));
    let element = &svg[svg[..at].rfind("<text ").unwrap()..at];
    let number = |name| attribute(element, name).map_or(0.0, |value| value.parse::<f64>().unwrap());
    let (x, y) = (number("x"), number("y"));
    let Some(transform) = attribute(element, "transform") else {
        return (x, y, false);
    };
    let (kind, rest) = transform.split_once('(').unwrap();
    let values = rest
        .trim_end_matches(')')
        .split([' ', ','])
        .map(|value| value.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    match kind {
        "translate" => (x + values[0], y + values[1], false),
        _ => (
            values[0] * x + values[2] * y + values[4],
            values[1] * x + values[3] * y + values[5],
            values[1] != 0.0,
        ),
    }
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 0.1
}

/// The height of the rule over the notes.
fn rule(svg: &str) -> f64 {
    let (_, rest) = svg.split_once("docx-note-separator-").unwrap();
    let path = attribute(rest, "d").unwrap();
    let (_, rest) = path.split_once(' ').unwrap();
    rest.split(['h', 'H', ' ']).next().unwrap().parse().unwrap()
}

fn refers(text: &str, id: usize) -> String {
    format!(
        r#"<w:p><w:r><w:t>{text}</w:t></w:r><w:r><w:footnoteReference w:id="{id}"/></w:r></w:p>"#
    )
}

fn section(properties: &str) -> String {
    format!("<w:sectPr>{PAGE}{properties}</w:sectPr>")
}

const COLUMNS: &str = r#"<w:cols w:num="2" w:space="400"/>"#;

#[test]
fn notes_stand_in_as_many_columns_as_the_text() {
    let body = refers("refers", 1) + &lines("text", 4) + &section(COLUMNS);
    let svg = &pages(&body, &note(1, "note", 4), "")[0];
    // Two lines in each of two columns 140 points wide with 20 between them.
    assert!(close(place(svg, "note 1").1, place(svg, "note 3").1));
    assert!(close(
        place(svg, "note 3").0 - place(svg, "note 1").0,
        160.0
    ));
    // The last line stands at the foot of the page.
    assert!(
        close(place(svg, "note 3").1, 250.0 - 12.0 + 9.6),
        "{:?}",
        place(svg, "note 3")
    );
}

#[test]
fn notes_have_the_number_of_columns_that_the_section_names() {
    let columns = format!(r#"{COLUMNS}<w15:footnoteColumns w:val="1"/>"#);
    let body = refers("refers", 1) + &section(&columns);
    let svg = &pages(&body, &note(1, "note", 4), "")[0];
    assert!(close(place(svg, "note 3").0, place(svg, "note 0").0));
}

#[test]
fn a_note_that_a_later_column_refers_to_stands_below_all_of_them() {
    // Sixteen lines go into a column. The note and its rule take three.
    let body = lines("first", 20) + &refers("refers", 1) + &section(COLUMNS);
    let svg = &pages(&body, &note(1, "note", 4), "")[0];
    let top = rule(svg);
    for line in 0..20 {
        let (_, y, _) = place(svg, &format!("first {line}"));
        assert!(y < top, "line {line} at {y} below {top}");
    }
    assert!(place(svg, "first 13").0 > place(svg, "first 12").0 || place(svg, "first 13").1 < top);
}

#[test]
fn the_rule_over_notes_stands_above_the_baseline_of_its_line() {
    let separator = r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="200"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>"#;
    let notes = separator.to_owned() + &note(1, "note", 1);
    let body = refers("refers", 1) + &section("");
    let listed = r#"<w:footnotePr><w:footnote w:id="-1"/></w:footnotePr>"#;
    let svg = &pages(&body, &notes, listed)[0];
    // 10 points after a line of 12, whose baseline is at 9.6.
    let gap = place(svg, "note 0").1 - rule(svg);
    assert!(close(gap, 10.0 + 12.0 + 2.28), "{gap}");
    // A line of Word's own, without the spacing of the file.
    let svg = &pages(&body, &notes, "")[0];
    let gap = place(svg, "note 0").1 - rule(svg);
    assert!(close(gap, 9.6 + 2.28 + 2.1), "{gap}");
}

const VERTICAL: &str = r#"<w:textDirection w:val="tbRl"/>"#;

#[test]
fn characters_stand_on_the_middle_of_their_line_in_vertical_text() {
    let body = paragraph("Latin") + &paragraph("縦") + &section(VERTICAL);
    let svg = &pages(&body, "", "")[0];
    // The middle is 9.6 from the right edge of the line. The middle of Arial
    // is 0.363 of the size above its baseline.
    let (x, y, turned) = place(svg, "Latin");
    assert!(
        turned && close(x, 350.0 - 9.6 - 3.63) && close(y, 50.0),
        "{x} {y}"
    );
    let (x, _, turned) = place(svg, "縦");
    assert!(!turned && (x - (350.0 - 12.0 - 9.6)).abs() < 0.3, "{x}");
}

fn table(rows: usize, width: usize) -> String {
    let rows = (0..rows)
        .map(|row| {
            format!(
                r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#,
                paragraph(&format!("row {row}"))
            )
        })
        .collect::<String>();
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders><w:right w:val="single" w:sz="4"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid>{rows}</w:tbl>"#
    )
}

#[test]
fn a_table_stays_upright_in_vertical_text_which_goes_on_below_it() {
    let body = paragraph("before") + &table(3, 2000) + &paragraph("after") + &section(VERTICAL);
    let svg = &pages(&body, "", "")[0];
    // Its right edge is at the left edge of the line before it.
    let (x, y, turned) = place(svg, "row 0");
    assert!(!turned && x > 238.0 && x < 245.0, "{x}");
    assert!(close(y, 50.0 + 9.6), "{y}");
    assert!(close(place(svg, "row 2").1, y + 24.0));
    // Both lines stand below it, one after the other.
    let (before, after) = (place(svg, "before"), place(svg, "after"));
    assert!(
        before.2 && before.1 >= 86.0 && before.1 < 88.0,
        "{before:?}"
    );
    assert!(close(after.1, before.1) && close(after.0, before.0 - 12.0));
}

#[test]
fn a_table_that_does_not_fit_in_vertical_text_goes_to_the_next_page() {
    let body = lines("line", 10) + &table(2, 5000) + &paragraph("after") + &section(VERTICAL);
    let all = pages(&body, "", "");
    assert_eq!(all.len(), 2);
    assert!(!all[0].contains(">row 0<") && all[1].contains(">row 0<"));
    // One that is taller than the page goes on on the next.
    let all = pages(&(table(20, 2000) + &section(VERTICAL)), "", "");
    assert_eq!(all.len(), 2);
    assert!(all[0].contains(">row 15<") && !all[0].contains(">row 19<"));
    assert!(close(place(&all[1], "row 19").0, place(&all[0], "row 0").0));
}

#[test]
fn a_section_starts_with_an_odd_number_on_an_odd_page() {
    let numbered = |kind: &str, start: &str| {
        format!(
            r#"<w:p><w:pPr>{}</w:pPr><w:r><w:t>page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p>"#,
            section(&format!(r#"<w:type w:val="{kind}"/>{start}"#))
        )
    };
    let body = numbered("nextPage", "")
        + &numbered("oddPage", r#"<w:pgNumType w:start="2"/>"#)
        + &numbered("evenPage", r#"<w:pgNumType w:start="1"/>"#)
        + &paragraph("end")
        + &section("");
    let text = |svg: &String| svg.contains(">3</tspan>") || svg.contains(">page 3</tspan>");
    let single = pages(&body, "", "");
    assert_eq!(single.len(), 4);
    assert!(text(&single[1]), "{}", single[1]);
    // With headers of their own for even pages, the back of the first sheet
    // stays empty.
    let facing = pages(&body, "", "<w:evenAndOddHeaders/>");
    assert_eq!(facing.len(), 5);
    assert!(text(&facing[2]), "{}", facing[2]);
}

#[test]
fn a_page_break_below_a_full_page_leaves_an_empty_one() {
    let page_break = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    // Sixteen lines of 12 points leave 8 points, and 50 of 4 none.
    let body = lines("line", 16) + page_break + &paragraph("end") + &section("");
    assert_eq!(pages(&body, "", "").len(), 2);
    let small = lines("line", 50).replace(
        "<w:p>",
        r#"<w:p><w:pPr><w:spacing w:line="80" w:lineRule="exact"/></w:pPr>"#,
    );
    let body = small.clone() + page_break + &paragraph("end") + &section("");
    assert_eq!(pages(&body, "", "").len(), 3);
    // Not where text follows in the same paragraph.
    let body =
        small + r#"<w:p><w:r><w:br w:type="page"/><w:t>end</w:t></w:r></w:p>"# + &section("");
    assert_eq!(pages(&body, "", "").len(), 2);
}

#[test]
fn footnotes_are_counted_anew_on_each_page_or_in_each_section() {
    let notes = (1..=4)
        .map(|id| note(id, &format!("note{id}"), 1))
        .collect::<String>();
    let page_break = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let page = r#"<w:footnotePr><w:numFmt w:val="upperLetter"/><w:numRestart w:val="eachPage"/></w:footnotePr>"#;
    let body = refers("a", 1)
        + &refers("b", 2)
        + page_break
        + &refers("c", 3)
        + &refers("d", 4)
        + &section(page);
    let all = pages(&body, &notes, "");
    assert_eq!(all.len(), 2);
    for svg in &all {
        assert!(svg.contains(">A</tspan>") && svg.contains(">B</tspan>"));
        assert!(!svg.contains(">C</tspan>"), "{svg}");
    }
    // In each section, from the number that it names.
    let each =
        r#"<w:footnotePr><w:numStart w:val="5"/><w:numRestart w:val="eachSect"/></w:footnotePr>"#;
    let ends = format!("<w:p><w:pPr>{}</w:pPr></w:p>", section(each));
    let body = refers("a", 1) + &refers("b", 2) + &ends + &refers("c", 3) + &section(each);
    let all = pages(&body, &notes, "");
    assert!(all[0].contains(">6</tspan>") && !all[0].contains(">7</tspan>"));
    assert!(all[1].contains(">5</tspan>"), "{}", all[1]);
}

#[test]
fn an_indent_of_22_inches_stands_for_one_in_characters() {
    let body = format!(
        r#"<w:p><w:pPr><w:ind w:left="31680" w:hangingChars="400" w:firstLine="31680"/></w:pPr><w:r><w:t>first</w:t><w:br/><w:t>second</w:t></w:r></w:p>{}"#,
        section("")
    );
    let svg = &pages(&body, "", "")[0];
    assert!(close(place(svg, "first").0, 50.0));
    let (x, ..) = place(svg, "second");
    assert!((x - 90.0).abs() < 10.0, "{x}");
}

/// A shape of 100 by 50 points at `left` points from the margin, with text
/// beside it.
fn shape(left: u32) -> String {
    let left = left * 12700;
    format!(
        r#"<w:r><w:drawing><wp:anchor xmlns:wp="wp" xmlns:a="a" xmlns:wps="wps" distT="0" distB="0" distL="0" distR="0" relativeHeight="1" behindDoc="0"><wp:positionH relativeFrom="margin"><wp:posOffset>{left}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1270000" cy="635000"/><wp:wrapSquare wrapText="bothSides"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="rect"/></wps:spPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
    )
}

#[test]
fn a_break_goes_past_the_objects_on_the_side_that_it_names() {
    let after = |left: u32, side: &str| {
        let shape = shape(left);
        let body = format!(
            r#"<w:p>{shape}<w:r><w:t>before</w:t><w:br w:clear="{side}"/><w:t>after</w:t></w:r></w:p>{}"#,
            section("")
        );
        let svg = &pages(&body, "", "")[0];
        let (before, after) = (place(svg, "before"), place(svg, "after"));
        (after.0, after.1 - before.1)
    };
    let same = |(x, y): (f64, f64), (at, down): (f64, f64)| {
        assert!(close(x, at) && close(y, down), "{x} {y}");
    };
    // The object stands on the left.
    same(after(0, "left"), (50.0, 50.0));
    same(after(0, "all"), (50.0, 50.0));
    same(after(0, "right"), (150.0, 12.0));
    // On the right.
    same(after(200, "right"), (50.0, 50.0));
    same(after(200, "left"), (50.0, 12.0));
    // In between: nothing on the left of the line ends there.
    same(after(100, "left"), (250.0, 0.0));
}

#[test]
fn borders_of_no_line_keep_their_space_free() {
    let bordered = |line: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:pBdr><w:top w:val="{line}" w:sz="0" w:space="8"/><w:bottom w:val="{line}" w:sz="0" w:space="6"/></w:pBdr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let heights = |line: &str| {
        let body = paragraph("top")
            + &bordered(line, "one")
            + &bordered(line, "two")
            + &paragraph("end")
            + &section("");
        let svg = &pages(&body, "", "")[0];
        ["top", "one", "two", "end"].map(|text| place(svg, text).1 - 59.6)
    };
    for (line, expected) in [
        ("none", [0.0, 20.0, 32.0, 50.0]),
        ("nil", [0.0, 12.0, 24.0, 36.0]),
    ] {
        let heights = heights(line);
        assert!(
            heights.iter().zip(expected).all(|(a, b)| close(*a, b)),
            "{line}: {heights:?}"
        );
    }
}

#[test]
fn up_to_word_2010_a_full_stop_may_hang_out_of_any_line() {
    let lines = |settings: &str| {
        // 30 characters fill a line.
        let body = paragraph(&("あ".repeat(30) + "。次")) + &section("");
        let svg = pages(&body, "", settings).remove(0);
        svg.contains(&format!("{}。</tspan>", "あ".repeat(30)))
    };
    let old = r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="14"/></w:compat>"#;
    assert!(!lines(""));
    assert!(lines(old));
    let close = r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#;
    assert!(!lines(&(close.to_owned() + old)));
}

#[test]
fn a_note_ends_before_the_next_section_starts() {
    let ends = format!(
        r#"<w:p><w:pPr>{}</w:pPr><w:r><w:t>last</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#,
        section("")
    );
    let body = lines("line", 8) + &ends + &paragraph("next") + &section("");
    let all = pages(&body, &note(1, "note", 12), "");
    assert_eq!(all.len(), 3);
    assert!(all[0].contains(">last</tspan>") && all[0].contains(">note 0</tspan>"));
    assert!(all[1].contains(">note 11</tspan>") && !all[1].contains(">next</tspan>"));
    assert!(all[2].contains(">next</tspan>"));
}

#[test]
fn the_notice_of_a_note_that_goes_on_stands_below_its_first_part() {
    let notice = r#"<w:footnote w:type="continuationNotice" w:id="0"><w:p><w:r><w:t>goes on</w:t></w:r></w:p></w:footnote>"#;
    let notes = notice.to_owned() + &note(1, "note", 20);
    let body = refers("refers", 1) + &section("");
    let first = |settings: &str| {
        let all = pages(&body, &notes, settings);
        assert!(!all[1].contains(">goes on</tspan>"));
        let lines = all[0].matches(">note ").count();
        let at = all[0]
            .contains(">goes on</tspan>")
            .then(|| place(&all[0], "goes on").1);
        (lines, at, all[0].clone())
    };
    let (lines, at, _) = first("");
    assert_eq!(at, None);
    let listed = r#"<w:footnotePr><w:footnote w:id="0"/></w:footnotePr>"#;
    let (fewer, at, svg) = first(listed);
    assert_eq!(fewer + 1, lines);
    let last = place(&svg, &format!("note {}", fewer - 1)).1;
    assert!(close(at.unwrap() - last, 12.0));
}
