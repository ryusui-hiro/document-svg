//! Office reader fidelity: one tiny synthetic package per behaviour.
//!
//! Each case was a gap found while building the realistic samples in
//! `scripts/make_samples.py`; the sample generator used to work around it.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

#[allow(dead_code)]
mod common;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn make_zip(path: &Path, entries: &[(&str, &str)]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Converts the package and returns its first page.
fn first_page(name: &str, entries: &[(&str, &str)]) -> String {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join(name);
    make_zip(&input, entries);
    let output = temporary.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    fs::read_to_string(output.join("page-0001.svg")).unwrap()
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let needle = format!(" {name}=\"");
    let start = element.find(&needle)? + needle.len();
    let end = element[start..].find('"')? + start;
    Some(element[start..end].to_owned())
}

/// A `<text>` element: its attributes, the joined text of its tspans and
/// the first tspan's fill.
#[derive(Debug)]
struct Text {
    x: f64,
    y: f64,
    anchor: String,
    content: String,
    fill: String,
}

fn texts(svg: &str) -> Vec<Text> {
    let mut found = Vec::new();
    let mut rest = svg;
    while let Some(start) = rest.find("<text ") {
        let element = &rest[start..];
        let end = element.find("</text>").unwrap();
        let element = &element[..end];
        let head = &element[..element.find('>').unwrap()];
        let mut content = String::new();
        let mut fill = String::new();
        let mut spans = element;
        while let Some(span) = spans.find("<tspan") {
            let tag_end = span + spans[span..].find('>').unwrap();
            if fill.is_empty() {
                fill = attribute(&spans[span..tag_end], "fill").unwrap_or_default();
            }
            let close = tag_end + spans[tag_end..].find("</tspan>").unwrap();
            content.push_str(&spans[tag_end + 1..close]);
            spans = &spans[close..];
        }
        found.push(Text {
            // The writer leaves out a coordinate of 0, the SVG default.
            x: attribute(head, "x").map_or(0.0, |x| x.parse().unwrap()),
            y: attribute(head, "y").map_or(0.0, |y| y.parse().unwrap()),
            anchor: attribute(head, "text-anchor").unwrap_or_default(),
            content,
            fill,
        });
        rest = &rest[start + end..];
    }
    found
}

fn text<'a>(texts: &'a [Text], content: &str) -> &'a Text {
    texts
        .iter()
        .find(|text| text.content == content)
        .unwrap_or_else(|| panic!("no text {content:?} in {texts:#?}"))
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 0.05
}

// ---------------------------------------------------------------- PPTX

fn pptx(paragraphs: &str) -> String {
    let slide = format!(
        r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="Box"/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="2540000"/></a:xfrm><a:prstGeom prst="rect"/></p:spPr><p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>{paragraphs}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
    );
    first_page(
        "deck.pptx",
        &[
            (
                "ppt/presentation.xml",
                r#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="2540000" cy="2540000"/></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
            ),
            ("ppt/slides/slide1.xml", &slide),
        ],
    )
}

fn pptx_run(text: &str, color: &str) -> String {
    format!(
        r#"<a:r><a:rPr sz="1200"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:rPr><a:t>{text}</a:t></a:r>"#
    )
}

#[test]
fn pptx_applies_space_before_after_and_line_spacing() {
    let svg = pptx(&format!(
        "<a:p>{}</a:p>\
         <a:p><a:pPr><a:spcBef><a:spcPts val=\"1800\"/></a:spcBef><a:spcAft><a:spcPts val=\"600\"/></a:spcAft></a:pPr>{}</a:p>\
         <a:p><a:pPr><a:lnSpc><a:spcPct val=\"150000\"/></a:lnSpc></a:pPr>{}</a:p>",
        pptx_run("One", "000000"),
        pptx_run("Two", "000000"),
        pptx_run("Three", "000000"),
    ));
    let texts = texts(&svg);
    let (one, two, three) = (
        text(&texts, "One").y,
        text(&texts, "Two").y,
        text(&texts, "Three").y,
    );
    // 12 pt text on PowerPoint's single line of 1.2 x the size (14.4 pt):
    // 18 pt before "Two", then 6 pt after it and a 150 % line (21.6 pt).
    assert!(close(two - one, 18.0 + 14.4), "{one} {two}");
    // The wider line has its baseline three quarters down, the single one
    // where Arial has it.
    let single = 14.4 * 1854.0 / 2288.0;
    assert!(
        close(three - two, 14.4 - single + 6.0 + 21.6 * 0.75),
        "{two} {three}"
    );
}

#[test]
fn pptx_spacing_before_the_first_paragraph_does_not_move_it() {
    let plain = pptx(&format!("<a:p>{}</a:p>", pptx_run("Top", "000000")));
    let spaced = pptx(&format!(
        "<a:p><a:pPr><a:spcBef><a:spcPts val=\"2400\"/></a:spcBef></a:pPr>{}</a:p>",
        pptx_run("Top", "000000")
    ));
    assert!(close(
        text(&texts(&plain), "Top").y,
        text(&texts(&spaced), "Top").y
    ));
}

#[test]
fn pptx_complex_script_font_does_not_replace_the_latin_font() {
    // PowerPoint writes `<a:cs>` after `<a:latin>`, and its templates set it
    // to the theme reference `+mn-cs`.
    let svg = pptx(
        r#"<a:p><a:r><a:rPr sz="1200"><a:latin typeface="Georgia"/><a:cs typeface="+mn-cs"/></a:rPr><a:t>Theme</a:t></a:r><a:r><a:rPr sz="1200"><a:latin typeface="Georgia"/><a:cs typeface="Arial"/></a:rPr><a:t> named</a:t></a:r></a:p>"#,
    );
    assert!(
        svg.contains(r#"font-family="Georgia, Gelasio, serif""#),
        "{svg}"
    );
    assert!(!svg.contains("+mn-cs"), "{svg}");
    assert!(!svg.contains(r#"font-family="Arial"#), "{svg}");
}

#[test]
fn pptx_bullet_takes_bu_clr_and_otherwise_its_text_colour() {
    let svg = pptx(&format!(
        "<a:p><a:pPr marL=\"228600\" indent=\"-228600\"><a:buClr><a:srgbClr val=\"13807A\"/></a:buClr><a:buChar char=\"&#8226;\"/></a:pPr>{}</a:p>\
         <a:p><a:pPr marL=\"228600\" indent=\"-228600\"><a:buChar char=\"-\"/></a:pPr>{}</a:p>",
        pptx_run("Teal bullet", "1F2933"),
        pptx_run("Plain bullet", "C00000"),
    ));
    let texts = texts(&svg);
    assert_eq!(text(&texts, "•").fill, "#13807A");
    // The text itself keeps its own colour.
    assert_eq!(text(&texts, "Teal bullet").fill, "#1F2933");
    assert_eq!(text(&texts, "-").fill, "#C00000");
}

/// The `transform` of the `<text>` element whose text is `content`.
fn text_transform(svg: &str, content: &str) -> String {
    let end = svg
        .find(&format!(">{content}</tspan>"))
        .unwrap_or_else(|| panic!("no text {content:?}"));
    let start = svg[..end].rfind("<text ").unwrap();
    attribute(&svg[start..end], "transform").unwrap_or_default()
}

/// `<a:bodyPr vert>` used to be ignored, so vertical text was set across the
/// tall box a few characters to a line.
#[test]
fn pptx_sets_vertical_text_down_the_box() {
    let shape = |id: u32, vertical: &str, text: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="V{id}"/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="0"/><a:ext cx="500000" cy="2540000"/></a:xfrm><a:prstGeom prst="rect"/></p:spPr><p:txBody><a:bodyPr vert="{vertical}"/><a:p><a:r><a:rPr sz="1200"/><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#,
            x = (id - 2) * 600_000
        )
    };
    let slide = format!(
        r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>{}{}{}</p:spTree></p:cSld></p:sld>"#,
        shape(2, "vert", "Turned line"),
        shape(3, "vert270", "Upward line"),
        shape(4, "eaVert", "縦書きAB"),
    );
    let svg = first_page(
        "vertical.pptx",
        &[
            (
                "ppt/presentation.xml",
                r#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="2540000" cy="2540000"/></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>"#,
            ),
            ("ppt/slides/slide1.xml", &slide),
        ],
    );
    // One line each, turned a quarter clockwise or anticlockwise.
    assert!(text_transform(&svg, "Turned line").starts_with("matrix(0 1 -1 0 "));
    assert!(text_transform(&svg, "Upward line").starts_with("matrix(0 -1 1 0 "));
    // eaVert stands each Japanese character upright and turns the Latin ones.
    for character in ["縦", "書", "き"] {
        assert!(
            text_transform(&svg, character).starts_with("translate("),
            "{character}"
        );
    }
    assert!(text_transform(&svg, "AB").starts_with("matrix(0 1 -1 0 "));
    // The characters run down the box, one under the other.
    let words = texts(&svg);
    let (first, second) = (text(&words, "縦"), text(&words, "書"));
    assert!(second.x > first.x, "{first:?} {second:?}");
}

// ---------------------------------------------------------------- XLSX

fn xlsx(styles: &str, sheet: &str) -> String {
    first_page(
        "book.xlsx",
        &[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="Sheet" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", sheet),
        ],
    )
}

const PLAIN_STYLES: &str = r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="1"><xf/></cellXfs></styleSheet>"#;

/// The left and right edges of a cell's text clip.
fn clip_span(svg: &str, id: &str) -> (f64, f64) {
    let start = svg.find(&format!("id=\"{id}\"")).unwrap();
    let element = &svg[start..start + svg[start..].find("/>").unwrap()];
    let d = attribute(&common::absolute(&format!(" {element}")), "d").unwrap();
    let numbers = d
        .split_whitespace()
        .filter_map(|token| token.parse::<f64>().ok())
        .collect::<Vec<_>>();
    // "M x y L right y L right bottom L x bottom Z"
    (numbers[0], numbers[2])
}

#[test]
fn xlsx_text_runs_into_empty_neighbours_but_stops_at_a_value() {
    let svg = xlsx(
        r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFF2F5F8"/></patternFill></fill></fills><borders count="1"><border/></borders><cellXfs count="2"><xf/><xf fillId="2" applyFill="1"/></cellXfs></styleSheet>"#,
        r#"<worksheet><cols><col min="1" max="4" width="8" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" t="inlineStr"><is><t>A long label that overflows</t></is></c><c r="B1" s="1"/></row>
        <row r="2"><c r="A2" t="inlineStr"><is><t>A long label that stops</t></is></c><c r="B2" t="inlineStr"><is><t>B</t></is></c></row>
        <row r="3"><c r="A3"><v>123456789012345</v></c><c r="D3"><v>1</v></c></row>
        </sheetData></worksheet>"#,
    );
    let (left, right) = clip_span(&svg, "cell-clip-1-1");
    let (stopped_left, stopped_right) = clip_span(&svg, "cell-clip-2-1");
    assert!(close(left, stopped_left));
    assert!(
        right > stopped_right + 40.0,
        "overflow clip ends at {right}, blocked clip at {stopped_right}"
    );
    // An empty but filled neighbour still takes the overflow, and the text
    // is drawn after that neighbour's fill so the fill cannot cover it.
    assert!(svg.find("cell-text-1-1").unwrap() > svg.find("cell-fill-1-2").unwrap());
    // Numbers never overflow.
    let (_, number_right) = clip_span(&svg, "cell-clip-3-1");
    assert!(close(number_right, stopped_right));
}

#[test]
fn xlsx_text_overflow_stops_at_merged_ranges_even_when_they_overlap() {
    let svg = xlsx(
        PLAIN_STYLES,
        r#"<worksheet><cols><col min="1" max="6" width="8" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" t="inlineStr"><is><t>A long label beside an empty merge</t></is></c></row>
        <row r="2"><c r="A2" t="inlineStr"><is><t>A long label beside overlapping merges</t></is></c></row>
        <row r="3"><c r="A3" t="inlineStr"><is><t>A long label beside a value</t></is></c><c r="C3" t="inlineStr"><is><t>C</t></is></c></row>
        <row r="4"><c r="A4" t="inlineStr"><is><t>A long label beside a value</t></is></c><c r="B4" t="inlineStr"><is><t>B</t></is></c></row>
        </sheetData><mergeCells count="3"><mergeCell ref="C1:D1"/><mergeCell ref="B2:D2"/><mergeCell ref="C2:E2"/></mergeCells></worksheet>"#,
    );
    let (_, beside_merge) = clip_span(&svg, "cell-clip-1-1");
    let (_, beside_value_c) = clip_span(&svg, "cell-clip-3-1");
    assert!(
        close(beside_merge, beside_value_c),
        "{beside_merge} {beside_value_c}"
    );
    let (_, beside_overlap) = clip_span(&svg, "cell-clip-2-1");
    let (_, beside_value_b) = clip_span(&svg, "cell-clip-4-1");
    assert!(
        close(beside_overlap, beside_value_b),
        "{beside_overlap} {beside_value_b}"
    );
}

#[test]
fn xlsx_right_aligned_text_overflows_to_the_left() {
    let svg = xlsx(
        r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="2"><xf/><xf applyAlignment="1"><alignment horizontal="right"/></xf></cellXfs></styleSheet>"#,
        r#"<worksheet><cols><col min="1" max="3" width="8" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" s="1"/><c r="C1" s="1" t="inlineStr"><is><t>Right aligned overflow</t></is></c></row>
        </sheetData></worksheet>"#,
    );
    let texts = texts(&svg);
    let label = text(&texts, "Right aligned overflow");
    assert_eq!(label.anchor, "end");
    let (left, right) = clip_span(&svg, "cell-clip-1-3");
    assert!(left < right - 100.0, "{left} {right}");
}

#[test]
fn xlsx_hides_gridlines_when_the_sheet_view_turns_them_off() {
    let sheet = |view: &str| {
        format!(
            r#"<worksheet>{view}<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c><c r="B1"><v>1</v></c></row></sheetData></worksheet>"#
        )
    };
    let shown = xlsx(PLAIN_STYLES, &sheet(""));
    let hidden = xlsx(
        PLAIN_STYLES,
        &sheet(r#"<sheetViews><sheetView workbookViewId="0" showGridLines="0"/></sheetViews>"#),
    );
    assert!(shown.contains("data-content-kind=\"grid\""));
    assert!(!hidden.contains("data-content-kind=\"grid\""), "{hidden}");
}

#[test]
fn xlsx_indents_text_by_three_spaces_a_level() {
    let svg = xlsx(
        r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="4"><xf/><xf applyAlignment="1"><alignment indent="2"/></xf><xf applyAlignment="1"><alignment horizontal="right" indent="1"/></xf><xf applyAlignment="1"><alignment horizontal="right"/></xf></cellXfs></styleSheet>"#,
        r#"<worksheet><cols><col min="1" max="1" width="30" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" t="inlineStr"><is><t>Flush</t></is></c></row>
        <row r="2"><c r="A2" s="1" t="inlineStr"><is><t>Indented</t></is></c></row>
        <row r="3"><c r="A3" t="inlineStr" s="2"><is><t>Right</t></is></c></row>
        <row r="4"><c r="A4" t="inlineStr" s="3"><is><t>Flush right</t></is></c></row>
        </sheetData></worksheet>"#,
    );
    let texts = texts(&svg);
    // One level is three spaces of the 10 pt normal font, 0.28 em each.
    let level = 3.0 * 10.0 * 0.28;
    let flush = text(&texts, "Flush").x;
    assert!(close(text(&texts, "Indented").x - flush, 2.0 * level));
    let right = text(&texts, "Right");
    assert_eq!(right.anchor, "end");
    assert!(close(text(&texts, "Flush right").x - right.x, level));
}

#[test]
fn xlsx_negative_currency_uses_its_own_section() {
    let svg = xlsx(
        r##"<styleSheet><numFmts count="3"><numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0;(&quot;$&quot;#,##0)"/><numFmt numFmtId="165" formatCode="&quot;$&quot;#,##0.00"/><numFmt numFmtId="166" formatCode="#,##0.0,&quot;k&quot;;[Red]-#,##0.0,&quot;k&quot;;&quot;–&quot;"/></numFmts><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="4"><xf/><xf numFmtId="164" applyNumberFormat="1"/><xf numFmtId="165" applyNumberFormat="1"/><xf numFmtId="166" applyNumberFormat="1"/></cellXfs></styleSheet>"##,
        r#"<worksheet><cols><col min="1" max="6" width="14" customWidth="1"/></cols><sheetData><row r="1">
        <c r="A1" s="1"><v>-1200</v></c><c r="B1" s="1"><v>1200</v></c><c r="C1" s="2"><v>-1200.5</v></c>
        <c r="D1" s="3"><v>-25300</v></c><c r="E1" s="3"><v>0</v></c><c r="F1" s="0"><v>-7</v></c>
        </row></sheetData></worksheet>"#,
    );
    let texts = texts(&svg);
    for expected in ["($1,200)", "$1,200", "-$1,200.50", "-25.3k", "–", "-7"] {
        text(&texts, expected);
    }
    assert!(!svg.contains("$-"), "{svg}");
}

/// The `text-decoration` of the `<tspan>` that holds `content`.
fn decoration(svg: &str, content: &str) -> Option<String> {
    let end = svg.find(&format!(">{content}</tspan>"))?;
    let start = svg[..end].rfind("<tspan")?;
    attribute(&svg[start..=end], "text-decoration")
}

#[test]
fn underline_and_strikethrough_reach_the_svg_from_word_powerpoint_and_excel() {
    let word = docx(
        r#"<w:p><w:r><w:t xml:space="preserve">plain </w:t></w:r><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>under</w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>struck</w:t></w:r><w:r><w:rPr><w:u w:val="double"/><w:dstrike/></w:rPr><w:t>both</w:t></w:r><w:r><w:rPr><w:u w:val="none"/></w:rPr><w:t>none</w:t></w:r></w:p>"#,
        &[],
    );
    assert_eq!(decoration(&word, "plain "), None);
    assert_eq!(decoration(&word, "under").as_deref(), Some("underline"));
    assert_eq!(decoration(&word, "struck").as_deref(), Some("line-through"));
    assert_eq!(decoration(&word, "both").as_deref(), Some("line-through"));
    // A double underline is drawn as two lines.
    assert!(word.contains(r#"data-content-kind="text-line""#), "{word}");
    assert_eq!(decoration(&word, "none"), None);

    let slide = pptx(
        r#"<a:p><a:r><a:rPr sz="1200" u="sng"/><a:t>link</a:t></a:r><a:r><a:rPr sz="1200" strike="sngStrike"/><a:t>old</a:t></a:r><a:r><a:rPr sz="1200" u="none" strike="noStrike"/><a:t>kept</a:t></a:r></a:p>"#,
    );
    assert_eq!(decoration(&slide, "link").as_deref(), Some("underline"));
    assert_eq!(decoration(&slide, "old").as_deref(), Some("line-through"));
    assert_eq!(decoration(&slide, "kept"), None);

    let sheet = xlsx(
        r#"<styleSheet><fonts count="3"><font><sz val="10"/></font><font><sz val="10"/><u/></font><font><sz val="10"/><strike/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="3"><xf/><xf fontId="1"/><xf fontId="2"/></cellXfs></styleSheet>"#,
        r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr" s="1"><is><t>Linked</t></is></c><c r="B1" t="inlineStr" s="2"><is><t>Cancelled</t></is></c><c r="C1" t="inlineStr"><is><r><t xml:space="preserve">rich </t></r><r><rPr><u val="double"/></rPr><t>part</t></r></is></c></row></sheetData></worksheet>"#,
    );
    assert_eq!(decoration(&sheet, "Linked").as_deref(), Some("underline"));
    assert_eq!(
        decoration(&sheet, "Cancelled").as_deref(),
        Some("line-through")
    );
    assert_eq!(decoration(&sheet, "part").as_deref(), Some("underline"));
    assert_eq!(decoration(&sheet, "rich "), None);
}

// ---------------------------------------------------------------- DOCX

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const SECTION: &str = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>"#;

fn docx(body: &str, extra: &[(&str, &str)]) -> String {
    let document = format!("<w:document {W}><w:body>{body}{SECTION}</w:body></w:document>");
    let mut entries = vec![("word/document.xml", document.as_str())];
    entries.extend_from_slice(extra);
    first_page("doc.docx", &entries)
}

fn cell(content: &str, properties: &str) -> String {
    format!(
        r#"<w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/>{properties}</w:tcPr>{content}</w:tc>"#
    )
}

fn table(properties: &str, rows: &[String]) -> String {
    format!(
        r#"<w:tbl><w:tblPr><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>{properties}</w:tblPr><w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>{}</w:tbl>"#,
        rows.iter()
            .map(|row| format!("<w:tr>{row}</w:tr>"))
            .collect::<String>()
    )
}

/// `(d, stroke, stroke-width)` of every table border path.
fn borders(svg: &str) -> Vec<(String, String, String)> {
    svg.split("<path ")
        .skip(1)
        .map(|element| &element[..element.find("/>").unwrap()])
        .filter(|element| element.contains("data-content-kind=\"table-border\""))
        .map(|element| {
            let element = format!(" {element}");
            (
                attribute(&common::absolute(&element), "d").unwrap(),
                attribute(&element, "stroke").unwrap(),
                // A width of 1, the SVG default, is not written.
                attribute(&element, "stroke-width").unwrap_or_else(|| "1".into()),
            )
        })
        .collect()
}

#[test]
fn docx_table_draws_its_own_borders_and_cell_overrides() {
    let side = r#"w:val="single" w:sz="8" w:color="9DB4CC""#;
    let svg = docx(
        &table(
            &format!(
                "<w:tblBorders><w:top {side}/><w:left w:val=\"nil\"/><w:bottom {side}/><w:right w:val=\"nil\"/><w:insideH {side}/><w:insideV w:val=\"nil\"/></w:tblBorders>"
            ),
            &[cell("<w:p><w:r><w:t>a</w:t></w:r></w:p>", "")
                + &cell(
                    "<w:p><w:r><w:t>b</w:t></w:r></w:p>",
                    r#"<w:tcBorders><w:bottom w:val="single" w:sz="24" w:color="C00000"/></w:tcBorders>"#,
                )],
        ),
        &[],
    );
    let borders = borders(&svg);
    // Two cells, each with a top and a bottom edge; no verticals at all.
    assert_eq!(borders.len(), 4, "{borders:#?}");
    // Every border is horizontal: "M x1 y L x2 y".
    assert!(borders.iter().all(|(d, _, _)| {
        let numbers = d
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect::<Vec<_>>();
        numbers.len() == 4 && numbers[1] == numbers[3] && numbers[0] != numbers[2]
    }));
    assert_eq!(
        borders
            .iter()
            .filter(|(_, stroke, width)| stroke == "#9DB4CC" && width == "1")
            .count(),
        3
    );
    assert!(
        borders
            .iter()
            .any(|(_, stroke, width)| stroke == "#C00000" && width == "3")
    );
    assert!(!svg.contains("#808080"), "the old grey grid is gone");
}

#[test]
fn docx_table_without_borders_or_style_draws_none() {
    let svg = docx(
        &table("", &[cell("<w:p><w:r><w:t>a</w:t></w:r></w:p>", "")]),
        &[],
    );
    assert!(borders(&svg).is_empty());
}

#[test]
fn docx_table_takes_borders_from_its_table_style() {
    let styles = format!(
        r#"<w:styles {W}><w:style w:type="table" w:styleId="Grid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:color="auto"/><w:left w:val="single" w:sz="4" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:color="auto"/><w:right w:val="single" w:sz="4" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#
    );
    let svg = docx(
        &table(
            r#"<w:tblStyle w:val="Grid"/>"#,
            &[cell("<w:p><w:r><w:t>a</w:t></w:r></w:p>", "")],
        ),
        &[("word/styles.xml", &styles)],
    );
    let borders = borders(&svg);
    assert_eq!(borders.len(), 4);
    assert!(
        borders
            .iter()
            .all(|(_, stroke, width)| stroke == "#000000" && width == "0.5")
    );
}

#[test]
fn docx_table_rows_take_their_height_merges_and_vertical_alignment() {
    let line = r#"w:val="single" w:sz="8""#;
    let grid = |content: &str, properties: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/>{properties}</w:tcPr><w:p>{content}</w:p></w:tc>"#
        )
    };
    let run = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblBorders><w:top {line}/><w:left {line}/><w:bottom {line}/><w:right {line}/><w:insideH {line}/><w:insideV {line}/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="1134"/></w:trPr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr><w:trPr><w:trHeight w:val="300" w:hRule="exact"/></w:trPr>{}{}</w:tr></w:tbl>"#,
        grid(
            &run("Merged"),
            r#"<w:vMerge w:val="restart"/><w:vAlign w:val="center"/>"#
        ),
        grid(&run("Bottom"), r#"<w:vAlign w:val="bottom"/>"#),
        grid("", "<w:vMerge/>"),
        grid(&run("Second"), ""),
        grid(&run("a"), ""),
        grid(&run("b"), ""),
    );
    let svg = docx(&body, &[]);
    let texts = texts(&svg);
    // `w:trHeight` 1134 twips makes the first row 56.7 pt tall, from 72 pt.
    let second = text(&texts, "Second");
    assert!(second.y > 72.0 + 56.7, "{}", second.y);
    let bottom = text(&texts, "Bottom");
    // The space after a paragraph of today's blank document, 8 pt, stands below it.
    assert!(bottom.y > 72.0 + 56.7 - 12.0 - 8.0, "{}", bottom.y);
    // The merged cell's text sits in the middle of both rows, below the
    // middle of the first.
    let merged = text(&texts, "Merged");
    assert!(
        merged.y > 72.0 + 56.7 / 2.0 + 6.0 && merged.y < second.y,
        "{}",
        merged.y
    );
    // No line crosses the merged cell between the table's top and the
    // bottom of the second row.
    let crossing: Vec<_> = borders(&svg)
        .into_iter()
        .filter(|(d, _, _)| {
            let Some(rest) = d.strip_prefix("M72 ") else {
                return false;
            };
            let y: f64 = rest
                .split(|character: char| !(character.is_ascii_digit() || character == '.'))
                .next()
                .unwrap()
                .parse()
                .unwrap();
            d.contains('H') && y > 73.0 && y < second.y
        })
        .collect();
    assert!(crossing.is_empty(), "{crossing:#?}");
    // The exact 300-twip row is 15 pt tall.
    let last_row = svg
        .split("<path ")
        .find(|element| {
            element.contains("data-source-id=\"R3C1\"") && element.contains("table-cell")
        })
        .unwrap();
    assert!(last_row.contains("v15H"), "{last_row}");
    assert!(text(&texts, "a").y > second.y);
}

#[test]
fn docx_aligns_table_cell_paragraphs_with_jc() {
    let svg = docx(
        &table(
            "",
            &[cell(
                r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>$18,500</w:t></w:r></w:p>"#,
                "",
            ) + &cell(
                r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Qty</w:t></w:r></w:p>"#,
                "",
            )],
        ),
        &[],
    );
    let texts = texts(&svg);
    let amount = text(&texts, "$18,500");
    assert_eq!(amount.anchor, "end");
    // Two columns of 144 pt with cell margins of 0.075 in (5.4 pt). The table names no indent, so that it starts
    // at the margin.
    let left = 72.0;
    assert!(close(amount.x, left + 144.0 - 5.4), "{}", amount.x);
    let quantity = text(&texts, "Qty");
    assert_eq!(quantity.anchor, "middle");
    assert!(close(quantity.x, left + 144.0 + 72.0), "{}", quantity.x);
}

#[test]
fn docx_sets_right_to_left_paragraphs_from_the_right() {
    let svg = docx(
        r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>مرحبا (Hello).</w:t></w:r></w:p>
        <w:p><w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr><w:r><w:t>שלום</w:t></w:r></w:p>
        <w:p><w:r><w:t>Left to right</w:t></w:r></w:p>"#,
        &[],
    );
    let texts = texts(&svg);
    // `w:jc` counts from the start of the text, which in a right-to-left
    // paragraph is the right margin: 72 pt + 468 pt of text width.
    let arabic = text(&texts, "\u{202b}مرحبا (Hello).\u{202c}");
    assert_eq!(arabic.anchor, "end");
    assert!(close(arabic.x, 540.0), "{}", arabic.x);
    let hebrew = text(&texts, "\u{202b}שלום\u{202c}");
    assert_eq!(hebrew.anchor, "");
    assert!(close(hebrew.x, 72.0), "{}", hebrew.x);
    let latin = text(&texts, "Left to right");
    assert_eq!(latin.anchor, "");
    assert!(close(latin.x, 72.0), "{}", latin.x);
}

#[test]
fn docx_moves_text_after_a_tab_to_its_tab_stop() {
    let svg = docx(
        r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="2880"/><w:tab w:val="right" w:leader="dot" w:pos="9360"/></w:tabs></w:pPr><w:r><w:t>Item</w:t></w:r><w:r><w:tab/><w:t>Basis</w:t></w:r><w:r><w:tab/><w:t>$6,000</w:t></w:r></w:p>
        <w:p><w:r><w:t>A</w:t></w:r><w:r><w:tab/><w:t>Default</w:t></w:r></w:p>"#,
        &[(
            "word/settings.xml",
            &format!(r#"<w:settings {W}><w:defaultTabStop w:val="1440"/></w:settings>"#),
        )],
    );
    let texts = texts(&svg);
    assert!(!svg.contains('\t'), "no literal tab characters");
    assert!(close(text(&texts, "Basis").x, 72.0 + 144.0));
    // A right stop puts the text's end at the stop.
    let amount = text(&texts, "$6,000");
    assert_eq!(amount.anchor, "end");
    assert!(close(amount.x, 72.0 + 468.0), "{}", amount.x);
    assert!(svg.contains("data-content-kind=\"tab-leader\""));
    // settings.xml sets the default stops one inch apart.
    assert!(close(text(&texts, "Default").x, 72.0 + 72.0));
}

#[test]
fn docx_list_text_starts_at_the_hanging_indent() {
    let numbering = format!(
        r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let svg = docx(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Connect the warehouse management system and the carrier feeds to a governed data pipeline that the planners can trust every day</w:t></w:r></w:p>"#,
        &[("word/numbering.xml", &numbering)],
    );
    let texts = texts(&svg);
    assert!(close(text(&texts, "•").x, 72.0 + 18.0));
    let first = texts
        .iter()
        .find(|text| text.content.starts_with("Connect"))
        .unwrap();
    let second = texts
        .iter()
        .find(|text| text.y > first.y + 1.0)
        .expect("the item wraps");
    // The first line's text and its continuation line share one column.
    assert!(close(first.x, 72.0 + 36.0), "{}", first.x);
    assert!(close(second.x, first.x), "{} {}", second.x, first.x);
}

/// Normal and one heading, as Japanese public documents have them: the
/// heading's number, indent, shading and rule all come from its style.
fn report_parts() -> [(&'static str, String); 2] {
    [
        (
            "word/styles.xml",
            format!(
                r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="21"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/><w:pPr><w:ind w:firstLine="240"/></w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/><w:basedOn w:val="a"/><w:pPr><w:keepNext/><w:numPr><w:numId w:val="1"/></w:numPr><w:pBdr><w:bottom w:val="single" w:sz="8" w:space="1" w:color="0070C0"/></w:pBdr><w:shd w:val="clear" w:color="auto" w:fill="B7DDE8"/><w:ind w:left="425" w:hanging="425"/></w:pPr></w:style></w:styles>"#
            ),
        ),
        (
            "word/numbering.xml",
            format!(
                r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:pStyle w:val="1"/><w:lvlText w:val="%1"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimalEnclosedCircle"/><w:lvlText w:val="%1"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="4"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num></w:numbering>"#
            ),
        ),
    ]
}

fn report(body: &str) -> String {
    let parts = report_parts();
    docx(
        body,
        &[(parts[0].0, &parts[0].1), (parts[1].0, &parts[1].1)],
    )
}

#[test]
fn docx_heading_takes_its_number_shading_and_rule_from_its_style() {
    let svg = report(
        r#"<w:p><w:pPr><w:pStyle w:val="1"/></w:pPr><w:r><w:t>概要</w:t></w:r></w:p><w:p><w:r><w:t>本文</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="1"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>付録</w:t></w:r></w:p>"#,
    );
    let texts = texts(&svg);
    let number = text(&texts, "1");
    let heading = text(&texts, "概要");
    assert!(close(number.x, 72.0), "{}", number.x);
    assert!(close(heading.x, 72.0 + 21.25), "{}", heading.x);
    assert!(close(number.y, heading.y));
    // `numId` 0 takes the style's number off.
    assert_eq!(texts.len(), 4, "{texts:#?}");
    // The band runs from margin to margin, before the text it is behind.
    let band = svg.find("#B7DDE8").expect("the heading is shaded");
    assert!(band < svg.find("概要").unwrap());
    assert!(svg.contains("#0070C0"), "the rule under the heading");
    // Normal's size and first-line indent reach a paragraph naming no style.
    let body = text(&texts, "本文");
    assert!(close(body.x, 72.0 + 12.0), "{}", body.x);
}

#[test]
fn docx_list_numbers_follow_their_format_and_their_list() {
    let item = |number: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="{number}"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let svg = report(
        &[
            item(
                "2",
                "本書は、見積情報のデータモデルを策定することを目的としており、見積書そのものの様式を標準化するものではありません。",
            ),
            item("3", "続き"),
            item("4", "新しい項目"),
        ]
        .concat(),
    );
    let texts = texts(&svg);
    // Two `w:num` of one list go on counting; one with its own start does not.
    let numbers = texts
        .iter()
        .filter(|text| matches!(text.content.as_str(), "①" | "②" | "③"))
        .collect::<Vec<_>>();
    assert_eq!(
        numbers
            .iter()
            .map(|text| text.content.as_str())
            .collect::<Vec<_>>(),
        ["①", "②", "①"]
    );
    // The long item starts on its number's line, at the list's indent rather
    // than Normal's, and goes on under itself.
    let first = texts
        .iter()
        .find(|text| text.content.starts_with("本書は"))
        .unwrap();
    assert!(close(numbers[0].x, 72.0 + 18.0), "{}", numbers[0].x);
    assert!(close(first.y, numbers[0].y));
    assert!(close(first.x, 72.0 + 36.0), "{}", first.x);
    let second = texts.iter().find(|text| text.y > first.y + 1.0).unwrap();
    assert!(close(second.x, first.x), "{} {}", second.x, first.x);
}

#[test]
fn docx_japanese_lines_keep_punctuation_off_their_start() {
    // 39 characters of 12 points fill the 468 points between the margins.
    let svg = docx(
        r#"<w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九。次の行「引用」</w:t></w:r></w:p><w:p><w:pPr><w:ind w:firstLineChars="200"/></w:pPr><w:r><w:rPr><w:sz w:val="24"/></w:rPr><w:t>一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七（八九十</w:t></w:r></w:p>"#,
        &[],
    );
    let lines = texts(&svg);
    assert!(lines[0].content.ends_with("九。"), "{lines:#?}");
    assert!(lines[1].content.starts_with("次"));
    // The first line is two characters shorter, and an opening bracket goes
    // to the next line with what it opens.
    assert!(lines[2].content.ends_with('七'), "{lines:#?}");
    assert!(lines[2].x > lines[3].x);
    assert!(lines[3].content.starts_with('（'));
}

#[test]
fn docx_blank_lines_take_room_and_lines_stand_on_the_page_grid() {
    let body = r#"<w:p><w:r><w:t>一</w:t></w:r></w:p><w:p/><w:p><w:pPr><w:rPr><w:sz w:val="24"/></w:rPr></w:pPr></w:p><w:p><w:r><w:t>二</w:t></w:r></w:p><w:p><w:pPr><w:snapToGrid w:val="0"/></w:pPr><w:r><w:t>三</w:t></w:r></w:p><w:p><w:r><w:t>四</w:t></w:r></w:p>"#;
    let grid = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:docGrid w:type="lines" w:linePitch="360"/></w:sectPr>"#;
    let parts = report_parts();
    let document = format!("<w:document {W}><w:body>{body}{grid}</w:body></w:document>");
    let svg = first_page(
        "grid.docx",
        &[
            ("word/document.xml", document.as_str()),
            (parts[0].0, &parts[0].1),
        ],
    );
    let texts = texts(&svg);
    let y = |content: &str| text(&texts, content).y;
    // Three lines of an 18 point grid, two of them blank.
    assert!(close(y("二") - y("一"), 54.0), "{}", y("二") - y("一"));
    // A paragraph off the grid is as tall as its text, 1.22 times 12 points;
    // on the grid the text stands in the middle of its line.
    let step = y("四") - y("三");
    assert!(close(step, 14.64 + (18.0 - 14.64) / 2.0), "{step}");
}

#[test]
fn docx_heading_moves_to_the_page_of_its_text() {
    let line = r#"<w:p><w:pPr><w:spacing w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:t>行</w:t></w:r></w:p>"#;
    // 32 lines of 20 points leave 8 of the page's 648 for the heading.
    let svg = report(&format!(
        r#"{}<w:p><w:pPr><w:pStyle w:val="1"/></w:pPr><w:r><w:t>見出し</w:t></w:r></w:p><w:p><w:r><w:t>本文</w:t></w:r></w:p>"#,
        line.repeat(31)
    ));
    // The heading alone would still fit.
    assert_eq!(texts(&svg).len(), 31);
    assert!(!svg.contains("見出し"));
}

#[test]
fn docx_names_the_shapes_it_leaves_out() {
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("shape.docx");
    let document = format!(
        r#"<w:document {W} xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body><w:p><w:r><w:drawing><wp:anchor><wp:extent cx="127000" cy="1270000"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:prstGeom prst="noSuchShape"><a:avLst/></a:prstGeom><a:ln><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r></w:p>{SECTION}</w:body></w:document>"#
    );
    make_zip(&input, &[("word/document.xml", &document)]);
    let output = temporary.path().join("out");
    let report = convert_path(&input, output, &ConvertOptions::default()).unwrap();
    let warnings = report.warnings.join("; ");
    assert!(warnings.contains("noSuchShape"), "{warnings}");
}

#[test]
fn docx_draws_a_chart_from_its_cached_values() {
    let chart = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>Alpha</c:v></c:pt><c:pt idx="1"><c:v>Beta</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>3</c:v></c:pt><c:pt idx="1"><c:v>5</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#;
    let svg = docx(
        r#"<w:p><w:r><w:t>Before</w:t></w:r></w:p><w:p><w:r><w:drawing><wp:inline xmlns:wp="wp"><wp:extent cx="3657600" cy="2286000"/><wp:docPr id="1" name="Chart 1"/><a:graphic xmlns:a="a"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="c" xmlns:r="r" r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:p><w:r><w:t>After</w:t></w:r></w:p>"#,
        &[
            (
                "word/_rels/document.xml.rels",
                r#"<Relationships><Relationship Id="rIdChart" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="charts/chart1.xml"/></Relationships>"#,
            ),
            ("word/charts/chart1.xml", chart),
        ],
    );
    assert!(svg.contains("docx-chart-"), "{svg}");
    let texts = texts(&svg);
    let before = text(&texts, "Before").y;
    let alpha = text(&texts, "Alpha").y;
    let after = text(&texts, "After").y;
    // The chart takes its 288 x 180 pt extent in the flow, between the two
    // paragraphs.
    assert!(before < alpha && alpha < after, "{before} {alpha} {after}");
    assert!(after - before > 180.0, "{before} {after}");
    assert!(texts.iter().any(|text| text.content == "Beta"));
}

#[test]
fn docx_page_field_takes_its_result_run_formatting() {
    let footer = format!(
        r#"<w:ftr {W}><w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:b/><w:color w:val="13807A"/><w:sz w:val="16"/></w:rPr><w:t>9</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:rPr><w:color w:val="C00000"/></w:rPr><w:t>9</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
    );
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("footer.docx");
    let document = format!(
        r#"<w:document {W}><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:footerReference w:type="default" r:id="rId1"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    make_zip(
        &input,
        &[
            ("word/document.xml", &document),
            (
                "word/_rels/document.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/></Relationships>"#,
            ),
            ("word/footer1.xml", &footer),
        ],
    );
    let output = temporary.path().join("out");
    convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    let number = svg
        .split("<tspan")
        .find(|span| span.contains(">1</tspan>") && span.contains("#13807A"))
        .unwrap_or_else(|| panic!("no teal page number in {svg}"));
    assert!(number.contains("font-size=\"8\""), "{number}");
    assert!(number.contains("font-weight=\"700\""), "{number}");
    assert!(
        svg.split("<tspan")
            .any(|span| span.contains(">1</tspan>") && span.contains("#C00000")),
        "the simple field keeps its result run colour"
    );
    assert!(!svg.contains(">9<"), "the cached result is replaced");
}

/// Word's default bullet is `U+F0B7` in Symbol and PowerPoint templates often
/// use Wingdings `§` or `Ø`. They used to come out as an empty box or as the
/// letter itself.
#[test]
fn symbol_and_wingdings_bullets_show_the_character_they_draw() {
    let numbering = format!(
        r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/><w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol" w:hint="default"/></w:rPr></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="Ø"/><w:rPr><w:rFonts w:ascii="Wingdings" w:hAnsi="Wingdings"/></w:rPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let svg = docx(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Symbol item</w:t></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Arrow item</w:t></w:r></w:p><w:p><w:r><w:sym w:font="Wingdings" w:char="F0FC"/><w:t xml:space="preserve"> Done</w:t></w:r></w:p>"#,
        &[("word/numbering.xml", &numbering)],
    );
    let words = texts(&svg);
    text(&words, "•");
    text(&words, "➢");
    text(&words, "✓ Done");
    assert!(!svg.contains('\u{F0B7}'));

    let svg = pptx(&format!(
        "<a:p><a:pPr marL=\"228600\" indent=\"-228600\"><a:buFont typeface=\"Wingdings\"/><a:buChar char=\"§\"/></a:pPr>{}</a:p>\
         <a:p><a:pPr marL=\"228600\" indent=\"-228600\"><a:buFont typeface=\"Wingdings\" pitchFamily=\"2\" charset=\"2\"/><a:buChar char=\"&#xF06C;\"/></a:pPr>{}</a:p>\
         <a:p><a:pPr marL=\"228600\" indent=\"-228600\"><a:buFont typeface=\"Arial\"/><a:buChar char=\"§\"/></a:pPr>{}</a:p>",
        pptx_run("Square", "000000"),
        pptx_run("Dot", "000000"),
        pptx_run("Section", "000000"),
    ));
    let words = texts(&svg);
    text(&words, "▪");
    text(&words, "●");
    // In an ordinary font `§` is a section sign.
    text(&words, "§");
}

/// A deck with one slide on one layout, master and theme. The theme's dark
/// text colour is `tx1`; the master maps the first accent to the second.
fn themed_deck(master: &str, layout: &str, slide: &str) -> Vec<(&'static str, String)> {
    let relationship = |kind: &str, target: &str| {
        format!(
            r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    vec![
        ("ppt/presentation.xml", r#"<p:presentation xmlns:p="p" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#.into()),
        ("ppt/_rels/presentation.xml.rels", relationship("slide", "slides/slide1.xml")),
        ("ppt/slides/slide1.xml", format!(r#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="r"><p:cSld><p:spTree>{slide}</p:spTree></p:cSld></p:sld>"#)),
        ("ppt/slides/_rels/slide1.xml.rels", relationship("slideLayout", "../slideLayouts/slideLayout1.xml")),
        ("ppt/slideLayouts/slideLayout1.xml", format!(r#"<p:sldLayout xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>{layout}</p:spTree></p:cSld></p:sldLayout>"#)),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", relationship("slideMaster", "../slideMasters/slideMaster1.xml")),
        ("ppt/slideMasters/slideMaster1.xml", format!(r#"<p:sldMaster xmlns:p="p" xmlns:a="a">{master}<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent2" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/></p:sldMaster>"#)),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", relationship("theme", "../theme/theme1.xml")),
        ("ppt/theme/theme1.xml", r#"<a:theme xmlns:a="a"><a:themeElements><a:clrScheme name="t"><a:dk1><a:srgbClr val="101010"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="222222"/></a:dk2><a:lt2><a:srgbClr val="F2EEE6"/></a:lt2><a:accent1><a:srgbClr val="AA0000"/></a:accent1><a:accent2><a:srgbClr val="0000AA"/></a:accent2><a:accent3><a:srgbClr val="00AA00"/></a:accent3></a:clrScheme><a:fontScheme name="t"><a:majorFont><a:latin typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Arial"/></a:minorFont></a:fontScheme><a:fmtScheme name="t"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="25400"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="38100"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst/><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#.into()),
    ]
}

fn themed_page(master: &str, layout: &str, slide: &str) -> String {
    let deck = themed_deck(master, layout, slide);
    let entries = deck
        .iter()
        .map(|(name, content)| (*name, content.as_str()))
        .collect::<Vec<_>>();
    first_page("deck.pptx", &entries)
}

fn shape(name: &str, preset: &str, size: (i64, i64), properties: &str, rest: &str) -> String {
    let (cx, cy) = size;
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="7" name="{name}"/></p:nvSpPr><p:spPr><a:xfrm><a:off x="1270000" y="1270000"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="{preset}"/>{properties}</p:spPr>{rest}</p:sp>"#
    )
}

/// The first element drawn for the shape of that name.
fn drawn<'a>(svg: &'a str, name: &str) -> &'a str {
    let at = svg
        .find(&format!("data-source-id=\"{name}\""))
        .unwrap_or_else(|| panic!("no {name} in {svg}"));
    let from = svg[..at].rfind('<').unwrap();
    let to = at + svg[at..].find('>').unwrap();
    &svg[from..=to]
}

const STYLE: &str = r#"<p:style><a:lnRef idx="2"><a:schemeClr val="accent3"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style>"#;

#[test]
fn pptx_shape_style_gives_fill_line_and_text_colour_through_the_colour_map() {
    let text = r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>Styled</a:t></a:r></a:p></p:txBody>"#;
    let svg = themed_page(
        "",
        "",
        &shape(
            "Box",
            "rect",
            (2540000, 1270000),
            "",
            &format!("{STYLE}{text}"),
        ),
    );
    let element = drawn(&svg, "Box");
    assert_eq!(attribute(element, "fill").as_deref(), Some("#0000AA"));
    assert_eq!(attribute(element, "stroke").as_deref(), Some("#00AA00"));
    assert_eq!(attribute(element, "stroke-width").as_deref(), Some("2"));
    assert_eq!(self::text(&texts(&svg), "Styled").fill, "#FFFFFF");

    // The shape's own properties win over its style.
    let svg = themed_page(
        "",
        "",
        &shape(
            "Box",
            "rect",
            (2540000, 1270000),
            r#"<a:noFill/><a:ln><a:noFill/></a:ln>"#,
            &format!("{STYLE}{text}"),
        ),
    );
    assert!(!svg.contains("#0000AA"), "{svg}");
}

/// A box of the layout follows the master's box of its type whatever its
/// number is, and the slide follows the layout's box of its number.
#[test]
fn pptx_placeholders_of_a_layout_follow_the_type_of_the_master() {
    let holder = |id: u32, kind: &str, frame: &str, list_style: &str, text: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="h{id}"/><p:nvPr><p:ph {kind}/></p:nvPr></p:nvSpPr><p:spPr>{frame}</p:spPr><p:txBody><a:bodyPr/><a:lstStyle>{list_style}</a:lstStyle><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    };
    let frame = |x: i64| {
        format!(
            r#"<a:xfrm><a:off x="{x}" y="1270000"/><a:ext cx="3810000" cy="1270000"/></a:xfrm>"#
        )
    };
    let size = |size: u32, more: &str| {
        format!(r#"<a:lvl1pPr><a:defRPr sz="{size}00"{more}/></a:lvl1pPr>"#)
    };
    let master = format!(
        "<p:cSld><p:spTree>{}{}</p:spTree></p:cSld>",
        holder(2, r#"type="body" idx="1""#, &frame(0), &size(30, ""), "m"),
        holder(3, r#"type="dt" idx="13""#, &frame(0), &size(7, ""), "d"),
    );
    let layout = format!(
        "{}{}",
        holder(
            4,
            r#"type="body" idx="13""#,
            &frame(2_540_000),
            &size(30, r#" cap="all""#),
            "l"
        ),
        holder(5, r#"type="body" idx="14""#, &frame(5_080_000), "", "l"),
    );
    let svg = themed_page(
        &master,
        &layout,
        &format!(
            "{}{}",
            holder(6, r#"idx="13""#, "", "", "first"),
            holder(7, r#"idx="14""#, "", "", "second"),
        ),
    );
    let text = |text: &str| {
        let at = svg
            .find(&format!(">{text}</tspan>"))
            .unwrap_or_else(|| panic!("no {text} in {svg}"));
        svg[svg[..at].rfind("<text ").unwrap()..at].to_owned()
    };
    // Capitals and the place come from the layout's own box 13.
    assert!(text("FIRST").contains(r#"x="207.2""#), "{svg}");
    let rise = 100.0 + 3.6 + 36.0 * 1854.0 / 2288.0;
    let y = |text: String| {
        let rest = text.split(" y=\"").nth(1).unwrap().to_owned();
        rest.split('"').next().unwrap().parse::<f64>().unwrap()
    };
    assert!((y(text("FIRST")) - rise).abs() < 0.01, "{svg}");
    // Box 14 has the size of the master's body, not that of its date.
    assert!((y(text("second")) - rise).abs() < 0.01, "{svg}");
}

/// A slide that maps the colours anew has the text of the new ones.
#[test]
fn pptx_slide_can_map_the_colours_of_its_theme_anew() {
    let page = |mapping: &str| {
        let mut deck = themed_deck(
            "",
            "",
            &shape(
                "s",
                "rect",
                (2_540_000, 1_270_000),
                "",
                r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>t</a:t></a:r></a:p></p:txBody>"#,
            ),
        );
        let slide = &mut deck[2].1;
        *slide = slide.replace("</p:sld>", &format!("{mapping}</p:sld>"));
        let entries = deck
            .iter()
            .map(|(name, content)| (*name, content.as_str()))
            .collect::<Vec<_>>();
        first_page("deck.pptx", &entries)
    };
    let own = page("<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>");
    assert!(own.contains(r##"fill="#101010""##), "{own}");
    let dark = page(
        r#"<p:clrMapOvr><a:overrideClrMapping bg1="dk1" tx1="lt1" bg2="dk2" tx2="lt2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/></p:clrMapOvr>"#,
    );
    assert!(
        dark.to_uppercase().contains(r##"FILL="#FFFFFF""##),
        "{dark}"
    );
}

#[test]
fn pptx_background_reference_takes_its_colour_from_the_theme() {
    let svg = themed_page(
        r#"<p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg2"/></p:bgRef></p:bg><p:spTree/></p:cSld>"#,
        "",
        "",
    );
    assert!(svg.contains("#F2EEE6"), "{svg}");
}

#[test]
fn pptx_text_outline_does_not_become_the_outline_of_the_shape() {
    let svg = themed_page(
        "",
        "",
        &shape(
            "Box",
            "rect",
            (2540000, 1270000),
            r#"<a:ln w="12700"><a:solidFill><a:srgbClr val="123456"/></a:solidFill></a:ln>"#,
            r#"<p:txBody><a:bodyPr/><a:p><a:r><a:rPr><a:ln><a:noFill/></a:ln></a:rPr><a:t>Text</a:t></a:r></a:p></p:txBody>"#,
        ),
    );
    assert_eq!(
        attribute(drawn(&svg, "Box"), "stroke").as_deref(),
        Some("#123456")
    );
}

#[test]
fn pptx_shape_with_no_height_keeps_its_text() {
    let svg = themed_page(
        "",
        "",
        &shape(
            "Heading",
            "rect",
            (2540000, 0),
            r#"<a:ln w="12700"><a:solidFill><a:srgbClr val="123456"/></a:solidFill></a:ln>"#,
            r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>On the line</a:t></a:r></a:p></p:txBody>"#,
        ),
    );
    assert!(svg.contains("On the line"), "{svg}");
    assert!(svg.contains("#123456"), "{svg}");
}

#[test]
fn pptx_autofit_shrinks_text_and_line_breaks_survive_run_properties() {
    let svg = themed_page(
        "",
        "",
        &shape(
            "Box",
            "rect",
            (2540000, 1270000),
            "",
            r#"<p:txBody><a:bodyPr><a:normAutofit fontScale="50000" lnSpcReduction="20000"/></a:bodyPr><a:p><a:r><a:rPr sz="2000"/><a:t>First</a:t></a:r><a:br><a:rPr sz="2000"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:rPr></a:br><a:r><a:rPr sz="2000"/><a:t>Second</a:t></a:r></a:p></p:txBody>"#,
        ),
    );
    let texts = texts(&svg);
    let (first, second) = (text(&texts, "First"), text(&texts, "Second"));
    assert!(second.y > first.y, "the break is lost: {svg}");
    assert!(svg.contains("font-size=\"10\""), "{svg}");
}

#[test]
fn pptx_table_is_drawn_behind_a_shape_that_follows_it() {
    let table = r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="3" name="Table"/></p:nvGraphicFramePr><p:xfrm><a:off x="1270000" y="1270000"/><a:ext cx="2540000" cy="370840"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="2540000"/></a:tblGrid><a:tr h="370840"><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>Cell</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#;
    let box_of = |name: &str| {
        shape(
            name,
            "rect",
            (1270000, 370840),
            r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#,
            "",
        )
    };
    let svg = themed_page(
        "",
        "",
        &format!("{}{table}{}", box_of("Behind"), box_of("In front")),
    );
    let at = |needle: &str| svg.find(needle).unwrap_or_else(|| panic!("no {needle}"));
    assert!(at("\"Behind\"") < at(">Cell<"));
    assert!(at(">Cell<") < at("\"In front\""));
}

#[test]
fn pptx_flipped_shape_is_mirrored_and_its_text_is_not() {
    let svg = themed_page(
        "",
        "",
        &shape(
            "Arrow",
            "rightArrow",
            (2540000, 1270000),
            r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#,
            r#"<p:txBody><a:bodyPr/><a:p><a:r><a:t>Back</a:t></a:r></a:p></p:txBody>"#,
        )
        .replace("<a:xfrm>", r#"<a:xfrm flipH="1">"#),
    );
    // The arrow starts at its right end and points left; the text stays.
    let path = attribute(drawn(&svg, "Arrow"), "d").unwrap();
    assert!(path.starts_with("M300 125H150"), "{path}");
    let texts = texts(&svg);
    assert!(text(&texts, "Back").x < 200.0, "{svg}");
    assert!(!svg.contains("matrix(-1"), "{svg}");
}

#[test]
fn pptx_japanese_text_does_not_start_a_line_with_closing_punctuation() {
    // Seven characters of 18 points fit in the box's 130 points.
    let lines = |content: &str| {
        let svg = themed_page(
            "",
            "",
            &shape(
                "Box",
                "rect",
                (1651000, 1270000),
                "",
                &format!(
                    r#"<p:txBody><a:bodyPr lIns="0" rIns="0"/><a:p><a:r><a:rPr sz="1800"/><a:t>{content}</a:t></a:r></a:p></p:txBody>"#
                ),
            ),
        );
        texts(&svg)
            .into_iter()
            .map(|text| text.content)
            .collect::<Vec<_>>()
    };
    // 。 hangs past the end of the line.
    assert_eq!(lines("一二三四五六七。八九"), ["一二三四五六七。", "八九"]);
    // ） takes the character before it along.
    assert_eq!(lines("（一二三四五六）八"), ["（一二三四五", "六）八"]);
    // A Latin word is not broken in the middle.
    assert_eq!(lines("一二三四五六GIFの話"), ["一二三四五六", "GIFの話"]);
}

#[test]
fn xlsx_centers_across_styled_blanks_but_stops_before_values_formulas_and_merges() {
    let svg = xlsx(
        r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="2"><xf/><xf applyAlignment="1"><alignment horizontal="centerContinuous"/></xf></cellXfs></styleSheet>"#,
        r#"<worksheet><cols><col min="1" max="5" width="10" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" s="1" t="inlineStr"><is><t>Heading</t></is></c><c r="B1" s="1"/><c r="C1" s="1"/><c r="D1" s="1"><v>2</v></c></row>
        <row r="2"><c r="A2" s="1" t="inlineStr"><is><t>Second</t></is></c><c r="B2" s="1"/><c r="C2" s="1"><f>1+1</f></c></row>
        <row r="3"><c r="A3" s="1" t="inlineStr"><is><t>Third</t></is></c><c r="B3" s="1"/><c r="C3" s="1"/></row>
        <row r="4"><c r="A4"><v>1</v></c></row>
        </sheetData><mergeCells count="1"><mergeCell ref="C3:D3"/></mergeCells></worksheet>"#,
    );
    let labels = texts(&svg);
    let (left, right) = clip_span(&svg, "cell-clip-4-1");
    for (row, heading, columns) in [(1, "Heading", 3.), (2, "Second", 2.), (3, "Third", 2.)] {
        let label = text(&labels, heading);
        let width = (right - left) * columns;
        assert_eq!(label.anchor, "middle");
        assert!(close(label.x, left + width / 2.0), "{} {}", label.x, width);
        let (_, clip_right) = clip_span(&svg, &format!("cell-clip-{row}-1"));
        assert!(close(clip_right, left + width));
    }
}

#[test]
fn xlsx_a_number_centred_across_columns_has_the_room_of_all_of_them() {
    let svg = xlsx(
        r#"<styleSheet><fonts count="1"><font><sz val="10"/></font></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="2"><xf/><xf applyAlignment="1"><alignment horizontal="centerContinuous"/></xf></cellXfs></styleSheet>"#,
        r#"<worksheet><cols><col min="1" max="3" width="5" customWidth="1"/></cols><sheetData>
        <row r="1"><c r="A1" s="1"><v>123456789</v></c><c r="B1" s="1"/><c r="C1" s="1"/></row>
        </sheetData></worksheet>"#,
    );
    assert_eq!(text(&texts(&svg), "123456789").anchor, "middle");
}
