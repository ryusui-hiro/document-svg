//! Total-page fields must describe the pages the same pagination produces.
use document_svg::{
    ByteConvertLimits, ConvertOptions, Error, SvgPage, convert_bytes, convert_path,
};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const STYLE: &str = r#"<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="exact"/><w:widowControl w:val="0"/><w:keepNext w:val="0"/><w:keepLines w:val="0"/></w:pPr>"#;
fn run(text: &str) -> String {
    format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="20"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
    )
}
fn field(code: &str) -> String {
    format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> {code} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
        run("77")
    )
}
fn paragraph(text: &str, break_before: bool) -> String {
    let properties = if break_before {
        STYLE.replace("</w:pPr>", "<w:pageBreakBefore/></w:pPr>")
    } else {
        STYLE.into()
    };
    format!("<w:p>{properties}{text}</w:p>")
}
fn docx(body: &str, width: usize, height: usize) -> Vec<u8> {
    let xml = format!(
        r#"<w:document xmlns:w="{NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="{}" w:h="{}"/><w:pgMar w:top="400" w:right="400" w:bottom="400" w:left="400" w:header="160" w:footer="160"/></w:sectPr></w:body></w:document>"#,
        width * 20,
        height * 20
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="20"/></w:rPr></w:rPrDefault><w:pPrDefault>{STYLE}</w:pPrDefault></w:docDefaults></w:styles>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        ("word/document.xml", xml.as_str()),
        ("word/styles.xml", styles.as_str()),
        ("word/_rels/document.xml.rels", rels),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn full(bytes: &[u8]) -> Vec<SvgPage> {
    let mut pages = Vec::new();
    let report = convert_bytes(
        "totals.docx",
        bytes,
        &ConvertOptions::default(),
        ByteConvertLimits::default(),
        |page| {
            pages.push(page);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(report.page_count, pages.len());
    pages
}
fn threshold_doc(last_run: &str, width: usize) -> Vec<u8> {
    threshold_doc_after(last_run, width, 9)
}
fn threshold_doc_after(last_run: &str, width: usize, preceding: usize) -> Vec<u8> {
    let mut body = String::new();
    for page in 1..=preceding {
        body.push_str(&paragraph(&run(&format!("PAGE-{page:02}")), page > 1));
    }
    for line in 1..=11 {
        body.push_str(&paragraph(&run(&format!("FILL-{line:02}")), line == 1));
    }
    body.push_str(&paragraph(
        &format!("{}{last_run}", run(&format!("{} ", "A".repeat(29)))),
        false,
    ));
    docx(&body, width, 184)
}
#[test]
fn a_wider_total_field_can_add_a_page_and_the_displayed_total_must_follow() {
    let one = full(&threshold_doc(&run("1"), 242));
    let ten = full(&threshold_doc(&run("10"), 242));
    let eleven = full(&threshold_doc(&run("11"), 242));
    assert_eq!((one.len(), ten.len(), eleven.len()), (10, 11, 11));
    for code in ["NUMPAGES", "SECTIONPAGES"] {
        let bytes = threshold_doc(&field(code), 242);
        let pages = full(&bytes);
        assert_eq!(pages.len(), 11, "{code}");
        assert_eq!(
            pages[10]
                .text_spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<Vec<_>>(),
            ["11"],
            "{code}"
        );
        let narrow = full(&threshold_doc(&field(code), 238));
        assert_eq!(narrow.len(), 11, "{code}");
        let wide = full(&threshold_doc(&field(code), 250));
        assert_eq!(wide.len(), 10, "{code}");
        assert!(
            wide[9]
                .text_spans
                .iter()
                .any(|span| span.text.ends_with("10")),
            "{code}"
        );
    }
}

#[test]
fn counting_failure_does_not_emit_a_page_with_a_default_total_and_cli_remains_atomic() {
    let mut body = String::new();
    for page in 1..=125 {
        body.push_str(&paragraph(
            &format!("{}{}", run("Navigation total: "), field("NUMPAGES")),
            page > 1,
        ));
    }
    let bytes = docx(&body, 242, 184);
    let options = ConvertOptions {
        max_pages: 120,
        ..ConvertOptions::default()
    };
    let mut callbacks = 0;
    let error = convert_bytes(
        "totals.docx",
        &bytes,
        &options,
        ByteConvertLimits::default(),
        |_| {
            callbacks += 1;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
    assert_eq!(callbacks, 0);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("totals.docx");
    std::fs::write(&source, &bytes).unwrap();
    let output = dir.path().join("out");
    assert!(convert_path(&source, &output, &options).is_err());
    assert!(!output.exists());

    // The initial one-digit guess fits in ten pages, but the first verified
    // count widens the field and requires an eleventh. Do not emit guesses.
    let options = ConvertOptions {
        max_pages: 10,
        ..ConvertOptions::default()
    };
    let mut callbacks = 0;
    let error = convert_bytes(
        "totals.docx",
        &threshold_doc(&field("NUMPAGES"), 242),
        &options,
        ByteConvertLimits::default(),
        |_| {
            callbacks += 1;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
    assert_eq!(callbacks, 0);
}

#[test]
fn ordinary_and_formatted_page_fields_keep_streaming_without_a_total_preflight() {
    for code in ["PAGE", r"PAGE \* roman"] {
        let mut body = String::new();
        for page in 1..=3 {
            body.push_str(&paragraph(&field(code), page > 1));
        }
        let options = ConvertOptions {
            max_pages: 2,
            ..ConvertOptions::default()
        };
        let mut callbacks = 0;
        let error = convert_bytes(
            "page.docx",
            &docx(&body, 242, 184),
            &options,
            ByteConvertLimits::default(),
            |_| {
                callbacks += 1;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)));
        assert_eq!(callbacks, 2, "{code} must not use a total-page preflight");
    }
}

#[test]
fn roman_total_that_oscillates_fails_before_any_unverified_page_is_emitted() {
    // The wider roman ix needs another line, while x fits. Both hypothetical
    // counts change the layout to the other count.
    let i = full(&threshold_doc_after(&run("i"), 242, 8));
    let ix = full(&threshold_doc_after(&run("ix"), 242, 8));
    let x = full(&threshold_doc_after(&run("x"), 242, 8));
    assert_eq!((i.len(), ix.len(), x.len()), (9, 10, 9));
    let bytes = threshold_doc_after(&field(r"NUMPAGES \* roman"), 242, 8);
    let mut callbacks = 0;
    let error = convert_bytes(
        "unstable.docx",
        &bytes,
        &ConvertOptions::default(),
        ByteConvertLimits::default(),
        |_| {
            callbacks += 1;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::InvalidInput(_)));
    assert!(error.to_string().contains("did not converge"));
    assert_eq!(callbacks, 0);
}
