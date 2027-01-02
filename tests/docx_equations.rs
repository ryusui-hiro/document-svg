//! Equations of Word documents, set the way Word sets them. The sizes and
//! positions these tests expect follow from rules checked against PDFs that
//! Word exported.

use std::fs::{self, File};
use std::io::Write;

use document_svg::{ConvertOptions, convert_path};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="Arial" w:hAnsi="Arial"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults></w:styles>"#;

/// The first page of a document and its warnings. The page is 400 by 300
/// points with margins of 50 points, and its text has 12 points.
fn convert(body: &str, settings: &str) -> (String, Vec<String>) {
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:m="m"><w:body>{body}<w:sectPr><w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000" w:header="200" w:footer="200"/></w:sectPr></w:body></w:document>"#
    );
    let relationships = format!(
        r#"<Relationships><Relationship Id="rId1" Type="{office}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{office}/settings" Target="settings.xml"/></Relationships>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="w" xmlns:m="m">{settings}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    let temporary = TempDir::new().unwrap();
    let input = temporary.path().join("document.docx");
    let mut zip = ZipWriter::new(File::create(&input).unwrap());
    for (name, content) in [
        ("word/document.xml", document.as_str()),
        ("word/_rels/document.xml.rels", &relationships),
        ("word/styles.xml", STYLES),
        ("word/settings.xml", &settings),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let output = temporary.path().join("out");
    let result = convert_path(&input, &output, &ConvertOptions::default()).unwrap();
    let svg = fs::read_to_string(output.join("page-0001.svg")).unwrap();
    (svg, result.warnings)
}

fn page(body: &str) -> String {
    let (svg, warnings) = convert(body, "");
    assert!(warnings.is_empty(), "{warnings:?}");
    svg
}

/// An equation in the text.
fn inline(content: &str) -> String {
    page(&format!("<w:p><m:oMath>{content}</m:oMath></w:p>"))
}

/// An equation with lines of its own.
fn display(content: &str) -> String {
    page(&format!(
        "<w:p><m:oMathPara><m:oMath>{content}</m:oMath></m:oMathPara></w:p>"
    ))
}

fn run(text: &str) -> String {
    format!(r#"<m:r><m:t xml:space="preserve">{text}</m:t></m:r>"#)
}

fn fraction(above: &str, below: &str) -> String {
    format!("<m:f><m:num>{above}</m:num><m:den>{below}</m:den></m:f>")
}

fn sum(limits: &str) -> String {
    format!(
        r#"<m:nary><m:naryPr><m:chr m:val="∑"/>{limits}</m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>"#,
        run("k"),
        run("n"),
        run("a")
    )
}

fn attribute(element: &str, name: &str) -> Option<String> {
    let (_, rest) = element.split_once(&format!(" {name}=\""))?;
    Some(rest.split('"').next()?.to_owned())
}

#[derive(Clone, Copy, Debug)]
struct Letter {
    character: char,
    x: f64,
    y: f64,
    size: f64,
}

/// The letters of a page, each with its place on the baseline.
fn letters(svg: &str) -> Vec<Letter> {
    let root = svg
        .split_once("<svg ")
        .unwrap()
        .1
        .split('>')
        .next()
        .unwrap();
    let page_size = attribute(root, "font-size").unwrap_or("16".into());
    let mut all = Vec::new();
    for element in svg.split("<text ").skip(1) {
        let element = element.split("</text>").next().unwrap();
        let (head, runs) = element.split_once('>').unwrap();
        let y = attribute(&format!(" {head}"), "y").unwrap();
        for piece in runs.split("<tspan").skip(1) {
            let (head, text) = piece.split_once('>').unwrap();
            let text = text.split("</tspan>").next().unwrap();
            let places = attribute(head, "x").unwrap_or_default();
            let size = attribute(head, "font-size").unwrap_or(page_size.clone());
            for (character, x) in text.chars().zip(places.split(' ')) {
                all.push(Letter {
                    character,
                    x: x.parse().unwrap_or(0.0),
                    y: y.parse().unwrap(),
                    size: size.parse().unwrap(),
                });
            }
        }
    }
    all
}

fn letter(svg: &str, character: char) -> Letter {
    *letters(svg)
        .iter()
        .find(|letter| letter.character == character)
        .unwrap_or_else(|| panic!("no {character}: {svg}"))
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 0.1
}

#[test]
fn a_fraction_has_its_parts_over_each_other_and_a_line_between() {
    let parts = run("x") + &fraction(&run("a"), &run("b"));
    for (svg, size, up, down) in [
        // In the text the parts are as small as scripts.
        (inline(&parts), 8.5, 0.584, 0.5),
        (display(&parts), 12.0, 0.76, 0.67),
    ] {
        let [x, a, b] = ['x', 'a', 'b'].map(|character| letter(&svg, character));
        assert!(close(x.y - a.y, up * 12.0), "{x:?} {a:?}");
        assert!(close(b.y - x.y, down * 12.0), "{x:?} {b:?}");
        assert!(a.size == size && b.size == size, "{a:?} {b:?}");
        assert!(a.x > x.x + 6.0 && (a.x - b.x).abs() < 0.3, "{a:?} {b:?}");
        assert_eq!(svg.matches("<path ").count(), 1, "{svg}");
        assert!(svg.contains("a/b"), "{svg}");
    }
}

#[test]
fn an_equation_of_its_own_is_centred_and_follows_its_alignment() {
    let middle = letter(&display(&run("x")), 'x').x;
    assert!((195.0..200.0).contains(&middle), "{middle}");
    let left = page(&format!(
        r#"<w:p><m:oMathPara><m:oMathParaPr><m:jc m:val="left"/></m:oMathParaPr><m:oMath>{}</m:oMath></m:oMathPara></w:p>"#,
        run("x")
    ));
    assert!(close(letter(&left, 'x').x, 50.0), "{left}");
}

#[test]
fn scripts_are_smaller_and_stand_up_and_down() {
    let script =
        |name: &str, parts: &str| format!("<m:{name}><m:e>{}</m:e>{parts}</m:{name}>", run("x"));
    let sub = format!("<m:sub>{}</m:sub>", run("i"));
    let sup = format!("<m:sup>{}</m:sup>", run("2"));
    let lower = inline(&script("sSub", &sub));
    let upper = inline(&script("sSup", &sup));
    let both = inline(&script("sSubSup", &(sub + &sup)));
    for svg in [&lower, &both] {
        let down = letter(svg, 'i').y - letter(svg, 'x').y;
        assert!(down >= 0.2 * 12.0, "{svg}");
        assert_eq!(letter(svg, 'i').size, 8.5);
    }
    let up = letter(&upper, 'x').y - letter(&upper, '2').y;
    assert!(close(up, 0.367 * 12.0), "{up}");
    // Under a line it is raised less.
    let root = inline(&format!(
        r#"<m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:deg/><m:e>{}</m:e></m:rad>"#,
        script("sSup", &sup)
    ));
    let up = letter(&root, 'x').y - letter(&root, '2').y;
    assert!(close(up, 0.29 * 12.0), "{up}");
    // With a subscript under it the superscript starts at the same place.
    let pair = [letter(&both, 'i').x, letter(&both, '2').x];
    assert!((pair[0] - pair[1]).abs() < 1.0, "{pair:?}");
    // A script of a script is smaller again.
    let twice = inline(&format!(
        "<m:sSup><m:e>{}</m:e><m:sup><m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup></m:sup></m:sSup>",
        run("e"),
        run("x"),
        run("2")
    ));
    let sizes = ['e', 'x', '2'].map(|character| letter(&twice, character).size);
    assert_eq!(sizes, [12.0, 8.5, 7.0]);
}

#[test]
fn a_sum_has_its_limits_beside_it_in_the_text_and_over_it_alone() {
    let stacked = display(&sum(""));
    let beside = inline(&sum(""));
    let place = |svg: &str| ['k', 'n', 'a'].map(|character| letter(svg, character));
    let [k, n, a] = place(&stacked);
    assert!(n.y < a.y - 15.0 && k.y > a.y + 12.0, "{n:?} {a:?} {k:?}");
    let [k, n, a] = place(&beside);
    assert!(n.y > a.y - 8.0 && k.y < a.y + 5.0, "{n:?} {a:?} {k:?}");
    // The equation and the settings can say where the limits stand.
    let [k, _, a] = place(&display(&sum(r#"<m:limLoc m:val="subSup"/>"#)));
    assert!(k.y < a.y + 12.0, "{a:?} {k:?}");
    let body = format!(
        "<w:p><m:oMathPara><m:oMath>{}</m:oMath></m:oMathPara></w:p>",
        sum("")
    );
    let settings = r#"<m:mathPr><m:naryLim m:val="subSup"/></m:mathPr>"#;
    let [k, _, a] = place(&convert(&body, settings).0);
    assert!(k.y < a.y + 12.0, "{a:?} {k:?}");
}

#[test]
fn operators_and_relations_stand_apart_by_their_kind() {
    let svg = inline(&run("a+b=c"));
    let places = letters(&svg);
    let text = places.iter().map(|letter| letter.character);
    assert_eq!(text.collect::<String>(), "a+b=c");
    let step = |of: usize| places[of + 1].x - places[of].x;
    let plain = letters(&inline(&run("ab")));
    let width = plain[1].x - plain[0].x;
    assert!(
        close(step(0) - width, 12.0 * 4.0 / 18.0 + 0.36),
        "{places:?}"
    );
    // So does a minus behind a space that follows another sign.
    let minus = letters(&inline(&run("a= -b")));
    let end = minus.len() - 1;
    let after = minus[end].x - minus[end - 1].x;
    assert!(after < step(1), "{minus:?}");
    // A sign at the start belongs to what follows it.
    let minus = letters(&inline(&run("-b")));
    assert_eq!(minus[0].character, '\u{2212}');
    assert!(minus[1].x - minus[0].x < step(1), "{minus:?}");
}

#[test]
fn brackets_and_roots_grow_with_what_they_hold() {
    let bracket = |content: &str| inline(&format!("<m:d><m:e>{content}</m:e></m:d>"));
    let small = bracket(&run("x"));
    assert!(letters(&small).iter().any(|letter| letter.character == '('));
    let tall = bracket(&fraction(&run("a"), &run("b")));
    // The brackets are still letters, drawn higher.
    assert_eq!(
        tall.matches(r#"transform="matrix(1 0 0 1."#).count(),
        2,
        "{tall}"
    );
    assert!(tall.contains(">(<") && tall.contains(">)<"), "{tall}");
    let root = |content: &str| {
        inline(&format!(
            r#"<m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:deg/><m:e>{content}</m:e></m:rad>"#
        ))
    };
    for svg in [root(&run("x")), root(&fraction(&run("a"), &run("b")))] {
        assert!(svg.contains('√') && svg.contains("<path "), "{svg}");
    }
    let cube = inline(&format!(
        "<m:rad><m:deg>{}</m:deg><m:e>{}</m:e></m:rad>",
        run("3"),
        run("x")
    ));
    let (degree, base) = (letter(&cube, '3'), letter(&cube, 'x'));
    assert!(
        degree.x < base.x && degree.y < base.y && degree.size == 7.0,
        "{cube}"
    );
}

#[test]
fn what_stands_between_items_grows_only_where_it_is_a_line() {
    let grown = |sign: &str| {
        let item = fraction(&run("a"), &run("b"));
        let svg = inline(&format!(
            r#"<m:d><m:dPr><m:sepChr m:val="{sign}"/></m:dPr><m:e>{item}</m:e><m:e>{item}</m:e></m:d>"#
        ));
        svg.matches(r#"transform="matrix(1 0 0 1."#).count() - 2
    };
    assert_eq!(grown("|"), 1);
    assert_eq!(grown(";"), 0);
}

#[test]
fn a_label_over_or_under_an_arrow_on_the_line_is_small() {
    let arrow = |position: &str, line: &str| {
        let svg = inline(&format!(
            r#"{}<m:groupChr><m:groupChrPr><m:chr m:val="→"/><m:pos m:val="{position}"/><m:vertJc m:val="{line}"/></m:groupChrPr><m:e>{}</m:e></m:groupChr>"#,
            run("a"),
            run("y")
        ));
        // Between them stands the room around a relation.
        let gap = letter(&svg, 'y').x - letter(&svg, 'a').x;
        assert!(gap > 7.5, "{gap}");
        let (beside, label) = (letter(&svg, 'a'), letter(&svg, 'y'));
        (label.y - beside.y, label.size / beside.size)
    };
    // The text on the line, and the arrow over or under it.
    assert_eq!(arrow("top", "bot"), (0.0, 1.0));
    assert_eq!(arrow("bot", "top"), (0.0, 1.0));
    // The arrow on the line.
    let (down, size) = arrow("top", "top");
    assert!(down > 3.0 && size < 0.8, "{down} {size}");
    let (up, size) = arrow("bot", "bot");
    assert!(up < -5.0 && size < 0.8, "{up} {size}");
}

#[test]
fn a_matrix_has_rows_and_columns() {
    let row = |left: &str, right: &str| {
        format!(
            "<m:mr><m:e>{}</m:e><m:e>{}</m:e></m:mr>",
            run(left),
            run(right)
        )
    };
    let svg = display(&format!("<m:m>{}{}</m:m>", row("a", "b"), row("c", "d")));
    let [a, b, c, d] = ['a', 'b', 'c', 'd'].map(|character| letter(&svg, character));
    assert!(a.y == b.y && c.y == d.y && c.y - a.y > 12.0, "{svg}");
    assert!((a.x - c.x).abs() < 1.0 && b.x - a.x > 12.0, "{svg}");
}

#[test]
fn equations_in_rows_line_up_at_their_marks() {
    let row = |text: &str| format!("<m:e>{}</m:e>", run(text));
    let svg = display(&format!(
        "<m:eqArr>{}{}</m:eqArr>",
        row("a&amp;=b"),
        row("c+c&amp;=d")
    ));
    let equals = letters(&svg)
        .into_iter()
        .filter(|letter| letter.character == '=')
        .map(|letter| letter.x)
        .collect::<Vec<_>>();
    assert!(close(equals[0], equals[1]), "{svg}");
    assert!(!svg.contains("&amp;"), "{svg}");
}

#[test]
fn equations_in_rows_stand_closer_where_nothing_hangs_down() {
    let step = |upper: &str| {
        let row = |text: &str| format!("<m:e>{}</m:e>", run(text));
        let svg = display(&format!("<m:eqArr>{}{}</m:eqArr>", row(upper), row("c=1")));
        letter(&svg, 'c').y - letter(&svg, '=').y
    };
    assert!(close(step("x=3"), 1.18 * 12.0), "{}", step("x=3"));
    assert!(step("y=3") > 1.2 * 12.0, "{}", step("y=3"));
}

#[test]
fn functions_and_plain_text_are_upright() {
    let svg = inline(&format!(
        r#"<m:func><m:fName><m:r><m:rPr><m:sty m:val="p"/></m:rPr><m:t>sin</m:t></m:r></m:fName><m:e>{}</m:e></m:func>"#,
        run("x")
    ));
    let italic = |text: char| {
        let before = &svg[..svg.find(&format!(">{text}")).unwrap()];
        before[before.rfind("<tspan").unwrap()..].contains("italic")
    };
    assert!(!italic('s') && italic('x'), "{svg}");
}

#[test]
fn empty_parts_show_a_box_and_end_nothing() {
    let svg = inline(&(fraction("", &run("b")) + &run("c")));
    let (b, c) = (letter(&svg, 'b'), letter(&svg, 'c'));
    assert!(c.x > b.x, "{svg}");
}

#[test]
fn a_tall_equation_makes_its_line_taller() {
    let after = |equation: &str| {
        let svg = page(&format!(
            "<w:p><m:oMath>{equation}</m:oMath></w:p><w:p><m:oMath>{}</m:oMath></w:p>",
            run("z")
        ));
        letter(&svg, 'z').y
    };
    let nested = fraction(&fraction(&run("a"), &run("b")), &run("c"));
    assert!(after(&nested) > after(&run("a")) + 5.0);
}

#[test]
fn a_long_equation_in_the_text_goes_on_in_the_next_line_after_a_sign() {
    let terms = (0..30).map(|_| "a+").collect::<String>() + "z";
    let places = letters(&inline(&run(&terms)));
    let turn = places.windows(2).position(|pair| pair[1].y > pair[0].y);
    let turn = turn.expect("two lines");
    assert_eq!(places[turn].character, '+');
    assert!(close(places[turn + 1].x, 50.0), "{places:?}");
    assert!(places.iter().all(|letter| letter.x < 350.0), "{places:?}");
}

#[test]
fn the_space_after_an_equation_stays_in_pictures_too() {
    let svg = page(&format!(
        r#"<w:p><m:oMath>{}</m:oMath><w:r><w:t xml:space="preserve"> after</w:t></w:r></w:p>"#,
        run("x")
    ));
    let element = &svg[svg[..svg.find(" after<").unwrap()].rfind("<text ").unwrap()..];
    let head = element.split('>').next().unwrap();
    assert!(head.contains(r#"xml:space="preserve""#), "{svg}");
}

#[test]
fn an_equation_too_deep_to_draw_is_named_in_a_warning() {
    let deep = (0..40).fold(run("x"), |inner, _| {
        format!("<m:d><m:e>{inner}</m:e></m:d>")
    });
    let (_, warnings) = convert(&format!("<w:p><m:oMath>{deep}</m:oMath></w:p>"), "");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("equation nests too deep")),
        "{warnings:?}"
    );
}

#[test]
fn brackets_do_not_grow_for_what_hangs_down_a_little() {
    let stretch = |below: &str| {
        let svg = inline(&format!(
            "<m:d><m:e><m:f><m:num>{}</m:num><m:den>{}</m:den></m:f></m:e></m:d>",
            run("x"),
            run(below)
        ));
        let (_, rest) = svg.split_once("matrix(1 0 0 ").expect("a tall bracket");
        rest.split(' ').next().unwrap().parse::<f64>().unwrap()
    };
    assert!(stretch("a") > 1.0);
    assert!(close(stretch("a"), stretch("y")), "{}", stretch("y"));
}
