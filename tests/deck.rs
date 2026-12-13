//! Approval decks: a fake model's visual specs checked, sent back, fixed
//! and finished as one PPTX whose numbers all come from the data.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use document_svg::deck::{
    Deck, DeckOptions, PageKind, RecordedAnswers, SCHEMA, check_page, compose_deck_files,
    extract_style, read_deck_files, starter,
};
use document_svg::templates::{DataSet, read_json_value};
use document_svg::visual_spec::OutputFormat;
use serde_json::{Value, json};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/deck")
}

fn deck_path() -> PathBuf {
    fixtures().join("press-line-renewal.deck.json")
}

fn data_path() -> PathBuf {
    fixtures().join("press-line-renewal.data.json")
}

fn answers() -> RecordedAnswers {
    RecordedAnswers::from_json(
        &std::fs::read_to_string(fixtures().join("press-line-renewal.answers.json")).unwrap(),
    )
    .unwrap()
}

fn answer(page: &str, attempt: usize) -> Value {
    answers().pages[page][attempt].clone()
}

fn deck_and_data() -> (Deck, DataSet) {
    read_deck_files(&deck_path(), &data_path()).unwrap()
}

fn slide_texts(pptx: &Path) -> Vec<Vec<String>> {
    let file = std::fs::File::open(pptx).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut slides = Vec::new();
    for number in 1.. {
        let Ok(mut slide) = archive.by_name(&format!("ppt/slides/slide{number}.xml")) else {
            break;
        };
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut slide, &mut xml).unwrap();
        let mut texts = Vec::new();
        let mut rest = xml.as_str();
        while let Some(start) = rest.find("<a:t>") {
            let end = rest[start..].find("</a:t>").unwrap() + start;
            texts.push(
                rest[start + 5..end]
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            );
            rest = &rest[end..];
        }
        slides.push(texts);
    }
    slides
}

/// The fixture's values written the way the deck's fields say, worked out
/// here from the data rather than taken from docsvg.
fn expected_values() -> BTreeMap<String, String> {
    let deck: Value = serde_json::from_str(&std::fs::read_to_string(deck_path()).unwrap()).unwrap();
    let data: Value = serde_json::from_str(&std::fs::read_to_string(data_path()).unwrap()).unwrap();
    let grouped = |digits: String| {
        let mut out = String::new();
        for (index, character) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(3) {
                out.push(',');
            }
            out.push(character);
        }
        out
    };
    let mut values = BTreeMap::new();
    for (name, field) in deck["fields"].as_object().unwrap() {
        let value = &data[name];
        let text = match field["type"].as_str().unwrap_or("text") {
            "money" => format!("¥{}", grouped(value.as_u64().unwrap().to_string())),
            "number" => {
                let number = match field["decimals"].as_u64() {
                    Some(decimals) => format!("{:.*}", decimals as usize, value.as_f64().unwrap()),
                    None => grouped(value.as_u64().unwrap().to_string()),
                };
                format!("{number}{}", field["suffix"].as_str().unwrap_or(""))
            }
            "date" => {
                assert_eq!(value, "2027-03-15");
                "March 15, 2027".to_owned()
            }
            _ => value.as_str().unwrap().to_owned(),
        };
        values.insert(name.clone(), text);
    }
    values
}

/// Runs of digits with the separators between them.
fn digit_runs(text: &str) -> Vec<String> {
    let characters: Vec<char> = text.chars().collect();
    let mut runs = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        if !characters[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let mut end = index + 1;
        while end < characters.len()
            && (characters[end].is_ascii_digit()
                || (matches!(characters[end], ',' | '.')
                    && characters.get(end + 1).is_some_and(char::is_ascii_digit)))
        {
            end += 1;
        }
        runs.push(characters[index..end].iter().collect());
        index = end;
    }
    runs
}

#[test]
fn a_fake_model_makes_a_five_page_pptx_whose_numbers_all_come_from_the_data() {
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("out");
    let mut provider = answers();
    let report = compose_deck_files(
        &deck_path(),
        &data_path(),
        &mut provider,
        &output,
        &DeckOptions::default(),
    )
    .unwrap();
    assert!(report.complete, "{report:#?}");
    assert_eq!(report.pages.len(), 5);
    let attempts: Vec<usize> = report
        .pages
        .iter()
        .map(|page| page.attempts.len())
        .collect();
    assert_eq!(attempts, [1, 2, 2, 1, 1]);

    // The bad first attempts were sent back by the checks, with what to do.
    let options = &report.pages[1].attempts[0];
    assert!(!options.accepted);
    assert_eq!(options.findings[0].code, "overlap");
    assert!(options.findings[0].message.contains("option-a"));
    assert_eq!(options.drawing.unwrap().width, 960);
    let cost = &report.pages[2].attempts[0];
    assert_eq!(cost.findings[0].code, "literal-number");
    assert!(
        cost.findings[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("{{b_initial}} (¥64,000,000)")
    );

    // The provider got the findings, the drawing and the page's facts.
    assert_eq!(provider.requests.len(), 7);
    let second = provider
        .requests
        .iter()
        .find(|request| {
            request.context.as_ref().unwrap()["page"]["id"] == "options" && request.attempt == 2
        })
        .unwrap();
    assert_eq!(second.diagnostics[0].code, "overlap");
    let png = second
        .rendered_png
        .as_deref()
        .expect("the drawing is sent back");
    assert!(png.starts_with(b"\x89PNG"));
    assert!(
        second
            .previous_output
            .as_deref()
            .unwrap()
            .contains("\"x\": 300")
    );
    let context = second.context.as_ref().unwrap();
    assert_eq!(context["page"]["kind"], "proposal");
    assert_eq!(context["canvas"]["width"], 960.0);
    assert!(
        context["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["binding"] == "{{b_initial}}" && field["text"] == "¥64,000,000")
    );
    assert_eq!(context["starter"]["version"], "1.0");

    // Files: five pages, one deck PPTX and PDF.
    for page in &report.pages {
        for path in page.files.values() {
            assert!(output.join(path).is_file(), "{path}");
        }
    }
    let pptx = output.join("deck.pptx");
    let slides = slide_texts(&pptx);
    assert_eq!(slides.len(), 5);
    let pdf = report
        .outputs
        .iter()
        .find(|written| written.format == OutputFormat::Pdf)
        .unwrap();
    assert_eq!(pdf.pages, 5);
    assert!(output.join("deck.pdf").is_file());

    // Every number in the PPTX is one of the data's, written as the deck's
    // fields say, and every amount is shown.
    let values = expected_values();
    let mut allowed: BTreeSet<String> = values.values().flat_map(|text| digit_runs(text)).collect();
    allowed.extend((1..=5).map(|number| number.to_string()));
    let all_text = slides
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    for run in digit_runs(&all_text) {
        assert!(allowed.contains(&run), "{run:?} is not from the data");
    }
    for (name, text) in &values {
        if name.contains("initial") || name.contains("total") || name.contains("running") {
            assert!(
                all_text.contains(text.as_str()),
                "{name} = {text} is not shown"
            );
        }
    }
    assert!(all_text.contains("¥64,000,000") && all_text.contains("March 15, 2027"));
    assert!(slides[2].iter().any(|text| text == "¥86,500,000"));
    // The report says where each value came from.
    let cost_values = &report.pages[2].values;
    let b_initial = cost_values
        .iter()
        .find(|value| value.field == "b_initial")
        .unwrap();
    assert_eq!(b_initial.text, "¥64,000,000");
    assert_eq!(b_initial.source, "data");
    assert_eq!(b_initial.elements, ["cell-2-2"]);
    assert!(
        cost_values
            .iter()
            .any(|value| value.field == "page" && value.source == "built-in")
    );
    // The model's spec keeps its bindings; the drawn spec has the values.
    let model = std::fs::read_to_string(output.join("pages/03-cost.model.json")).unwrap();
    assert!(model.contains("{{b_initial}}") && !model.contains("64,000,000"));
    let drawn = std::fs::read_to_string(output.join("pages/03-cost.spec.json")).unwrap();
    assert!(drawn.contains("¥64,000,000") && !drawn.contains("{{"));
}

#[test]
fn the_report_separates_editable_parts_from_pictures_and_states_the_limits() {
    let folder = tempfile::tempdir().unwrap();
    let editable = compose_deck_files(
        &deck_path(),
        &data_path(),
        &mut answers(),
        &folder.path().join("editable"),
        &DeckOptions::default(),
    )
    .unwrap();
    let parts = editable.editable.unwrap();
    assert!(parts.text_boxes > 0 && parts.shapes > 0, "{parts:?}");
    assert_eq!(parts.connectors, 1);
    let pictures = editable.pictures.unwrap();
    assert_eq!(pictures.slides, 0);
    assert!(
        editable
            .known_limits
            .iter()
            .any(|limit| limit.contains("not glued"))
    );
    assert!(
        editable
            .known_limits
            .iter()
            .any(|limit| limit.contains("96 dpi"))
    );
    let json: Value = serde_json::from_str(
        &std::fs::read_to_string(folder.path().join("editable/deck.report.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(json["format"], "document-svg/deck-report");
    assert!(json["editable"]["text_boxes"].as_u64().unwrap() > 0);
    assert!(json["pictures"]["slides_with_pictures"].is_array());

    let flat = compose_deck_files(
        &deck_path(),
        &data_path(),
        &mut answers(),
        &folder.path().join("flat"),
        &DeckOptions {
            editable: false,
            pdf: false,
            ..DeckOptions::default()
        },
    )
    .unwrap();
    assert!(flat.editable.is_none());
    let pictures = flat.pictures.unwrap();
    assert_eq!(pictures.slides, 5);
    assert_eq!(pictures.slides_with_pictures, [1, 2, 3, 4, 5]);
    assert!(flat.known_limits[0].contains("every slide is one picture"));
    assert_eq!(flat.outputs.len(), 1);
}

#[test]
fn the_same_deck_data_and_answers_give_the_same_files() {
    let folder = tempfile::tempdir().unwrap();
    let (a, b) = (folder.path().join("a"), folder.path().join("b"));
    for output in [&a, &b] {
        compose_deck_files(
            &deck_path(),
            &data_path(),
            &mut answers(),
            output,
            &DeckOptions::default(),
        )
        .unwrap();
    }
    let mut names = Vec::new();
    for entry in walk(&a) {
        let relative = entry.strip_prefix(&a).unwrap().to_path_buf();
        assert_eq!(
            std::fs::read(&entry).unwrap(),
            std::fs::read(b.join(&relative)).unwrap(),
            "{} differs between two runs",
            relative.display()
        );
        names.push(relative);
    }
    assert_eq!(names.len(), walk(&b).len());
    assert!(names.iter().any(|name| name.ends_with("deck.pptx")));
    assert!(names.iter().any(|name| name.ends_with("deck.report.json")));
}

fn walk(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn check(page: &str, spec: &Value) -> document_svg::deck::PageCheck {
    let (deck, data) = deck_and_data();
    check_page(&deck, &fixtures(), &data, page, &spec.to_string(), 1).unwrap()
}

fn codes(checked: &document_svg::deck::PageCheck) -> Vec<&'static str> {
    checked
        .findings
        .iter()
        .map(|finding| finding.code)
        .collect()
}

fn element_mut<'a>(spec: &'a mut Value, id: &str) -> &'a mut Value {
    spec["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|element| element["id"] == id)
        .unwrap()
}

#[test]
fn a_number_written_in_the_text_is_sent_back() {
    let good = answer("purpose", 0);
    assert!(check("purpose", &good).accepted);
    let mut spec = good.clone();
    element_mut(&mut spec, "ask")["text"] =
        json!("What we ask\nApprove ¥64,000,000 by March 15, 2027.");
    let checked = check("purpose", &spec);
    assert!(!checked.accepted);
    let finding = checked
        .findings
        .iter()
        .find(|finding| finding.code == "literal-number")
        .unwrap();
    assert_eq!(finding.element.as_deref(), Some("ask"));
    assert!(finding.message.contains("¥64,000,000") && finding.message.contains("2027"));
    assert!(
        finding
            .hint
            .as_deref()
            .unwrap()
            .contains("{{request_amount}}")
    );
    let next = checked.next_request.unwrap();
    assert_eq!(next.attempt, 2);
    assert_eq!(next.diagnostics[0].code, "literal-number");

    // The page title and the deck's allowed literals are not literals.
    let mut titled = good;
    element_mut(&mut titled, "title")["alt"] = json!("{{page_title}}, page {{page}}");
    assert!(check("purpose", &titled).accepted);
    let (mut deck, data) = deck_and_data();
    element_mut(&mut titled, "why")["text"] = json!("Certified to ISO 9001");
    let refused = check_page(&deck, &fixtures(), &data, "purpose", &titled.to_string(), 1).unwrap();
    assert!(codes(&refused).contains(&"literal-number"));
    deck.allow_literals.push("ISO 9001".into());
    let allowed = check_page(&deck, &fixtures(), &data, "purpose", &titled.to_string(), 1).unwrap();
    assert!(allowed.accepted, "{:?}", allowed.findings);
}

#[test]
fn text_that_does_not_fit_is_sent_back() {
    let mut spec = answer("purpose", 0);
    spec["elements"].as_array_mut().unwrap().insert(
        4,
        json!({"id": "tight", "type": "text",
               "text": "Supercalifragilisticexpialidocious-and-even-longer-than-that",
               "style": {"font_size": 18, "overflow": "visible"}}),
    );
    spec["placement"]["tight"] = json!({"x": 48, "y": 420, "width": 60, "height": 24});
    let checked = check("purpose", &spec);
    assert!(!checked.accepted);
    let finding = checked
        .findings
        .iter()
        .find(|finding| finding.code == "text-overflow")
        .unwrap_or_else(|| panic!("{:?}", checked.findings));
    assert_eq!(finding.element.as_deref(), Some("tight"));
    assert!(finding.hint.is_some());
    let png = checked.rendered_png.as_deref().unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[test]
fn overlaps_margins_and_almost_aligned_edges_are_sent_back() {
    let mut spec = answer("purpose", 0);
    spec["placement"]["ask"]["x"] = json!(400);
    let checked = check("purpose", &spec);
    let overlap = checked
        .findings
        .iter()
        .find(|finding| finding.code == "overlap")
        .unwrap();
    assert!(overlap.message.contains("\"why\"") && overlap.message.contains("\"ask\""));
    assert!(overlap.message.contains("68 × 352"), "{}", overlap.message);

    let mut spec = answer("purpose", 0);
    spec["placement"]["why"]["x"] = json!(8);
    let checked = check("purpose", &spec);
    assert_eq!(codes(&checked), ["outside-margin"]);
    assert!(
        checked.findings[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("32–928")
    );

    let mut spec = answer("purpose", 0);
    spec["placement"]["ask"]["y"] = json!(122);
    let checked = check("purpose", &spec);
    assert!(!checked.accepted);
    assert!(codes(&checked).iter().all(|code| *code == "misaligned"));
    assert!(checked.findings[0].message.contains("top edges"));
    assert!(
        checked.findings[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("y of \"ask\" 120")
    );

    // Text on a card (one inside the other) is not an overlap.
    let mut spec = answer("purpose", 0);
    spec["elements"]
        .as_array_mut()
        .unwrap()
        .insert(4, json!({"id": "badge", "type": "text", "text": "Urgent"}));
    spec["placement"]["badge"] = json!({"x": 380, "y": 136, "width": 72, "height": 24});
    assert!(check("purpose", &spec).accepted);
}

#[test]
fn a_character_no_font_draws_is_sent_back() {
    let mut spec = answer("purpose", 0);
    element_mut(&mut spec, "why")["text"] = json!("Why\nUnassigned \u{0378} code point");
    let checked = check("purpose", &spec);
    if codes(&checked).contains(&"no-fonts") {
        // Without any font the drawn text cannot be checked; the warning
        // says so and the layout's estimate decides.
        return;
    }
    assert!(!checked.accepted);
    let finding = checked
        .findings
        .iter()
        .find(|finding| finding.code == "missing-glyph")
        .unwrap();
    assert_eq!(finding.element.as_deref(), Some("why"));
    assert!(finding.message.contains("U+0378"));
}

#[test]
fn bindings_to_unknown_fields_and_broken_specs_are_sent_back() {
    let mut spec = answer("purpose", 0);
    element_mut(&mut spec, "why")["text"] = json!("{{nope}}");
    element_mut(&mut spec, "ask")["text"] = json!("{{line");
    let checked = check("purpose", &spec);
    assert!(codes(&checked).contains(&"undefined-field"));
    assert!(codes(&checked).contains(&"invalid-binding"));
    let (deck, data) = deck_and_data();
    let checked = check_page(
        &deck,
        &fixtures(),
        &data,
        "purpose",
        "Here is your slide!",
        1,
    )
    .unwrap();
    assert_eq!(codes(&checked), ["schema"]);
    assert!(check_page(&deck, &fixtures(), &data, "nope", "{}", 1).is_err());
}

#[test]
fn every_starter_page_passes_the_checks_on_any_deck() {
    for kind in PageKind::ALL {
        assert!(!document_svg::deck::guidance(kind).is_empty());
        for (width, height, margin) in [(960.0, 540.0, 32.0), (1280.0, 720.0, 48.0)] {
            let deck: Deck = serde_json::from_value(json!({
                "deck_version": "1.0", "id": "starter", "title": "Starter",
                "canvas": {"width": width, "height": height}, "margin": margin,
                "fields": {}, "pages": [{"id": "p", "kind": kind, "title": "Page"}]
            }))
            .unwrap();
            let data = read_json_value(json!([{}])).unwrap();
            let spec = starter(kind, width, height, margin);
            let checked = check_page(&deck, &fixtures(), &data, "p", &spec.to_string(), 1).unwrap();
            let errors: Vec<_> = checked
                .findings
                .iter()
                .filter(|finding| finding.severity == document_svg::visual_spec::Severity::Error)
                .collect();
            assert!(checked.accepted, "{} at {width}: {errors:?}", kind.name());
        }
    }
}

#[test]
fn a_page_that_never_passes_leaves_no_deck_and_says_why() {
    let folder = tempfile::tempdir().unwrap();
    let mut provider = answers();
    provider
        .pages
        .insert("cost".into(), vec![answer("cost", 0)]);
    provider.pages.remove("approval");
    let report = compose_deck_files(
        &deck_path(),
        &data_path(),
        &mut provider,
        folder.path(),
        &DeckOptions {
            max_attempts: 1,
            ..DeckOptions::default()
        },
    )
    .unwrap();
    assert!(!report.complete);
    assert!(report.outputs.is_empty());
    assert!(!folder.path().join("deck.pptx").exists());
    assert!(folder.path().join("deck.report.json").is_file());
    let cost = &report.pages[2];
    assert!(!cost.accepted);
    assert_eq!(cost.attempts[0].findings[0].code, "literal-number");
    let approval = &report.pages[4];
    assert_eq!(approval.attempts[0].findings[0].code, "provider");
    // Pages that passed are still written.
    assert!(folder.path().join("pages/01-purpose.svg").is_file());
    // With one attempt the overlapping page is not given another chance.
    assert!(!report.pages[1].accepted);
}

#[test]
fn bad_decks_and_data_are_refused_before_any_model_is_asked() {
    let (deck, mut data) = deck_and_data();
    let mut provider = RecordedAnswers::default();
    let folder = tempfile::tempdir().unwrap();
    let mut broken = deck.clone();
    broken
        .fields
        .insert("page".into(), document_svg::templates::Field::default());
    broken.pages.push(broken.pages[0].clone());
    let rejected = document_svg::deck::compose_deck(
        &broken,
        &fixtures(),
        &data,
        &mut provider,
        folder.path(),
        &DeckOptions::default(),
    )
    .unwrap_err();
    let found: Vec<_> = rejected.diagnostics.iter().map(|d| d.code).collect();
    assert!(
        found.contains(&"reserved-field") && found.contains(&"duplicate-id"),
        "{found:?}"
    );
    data.records[0]
        .values
        .insert("a_initial".into(), json!("lots"));
    let rejected = document_svg::deck::compose_deck(
        &deck,
        &fixtures(),
        &data,
        &mut provider,
        folder.path(),
        &DeckOptions::default(),
    )
    .unwrap_err();
    assert_eq!(rejected.diagnostics[0].code, "invalid-value");
    assert!(provider.requests.is_empty());
}

#[test]
fn the_deck_schema_describes_the_deck_document() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(
        SCHEMA,
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/deck-1.0.schema.json")
        )
        .unwrap()
    );
    let (deck, _) = deck_and_data();
    let written: Value = serde_json::to_value(&deck).unwrap();
    let properties = schema["properties"].as_object().unwrap();
    for key in written.as_object().unwrap().keys() {
        assert!(properties.contains_key(key), "{key} is not in the schema");
    }
    let page = schema["$defs"]["page"]["properties"].as_object().unwrap();
    for key in written["pages"][0].as_object().unwrap().keys() {
        assert!(page.contains_key(key), "{key} is not in the page schema");
    }
    let kinds: Vec<&str> = schema["$defs"]["page"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind.as_str().unwrap())
        .collect();
    assert_eq!(kinds, PageKind::ALL.map(PageKind::name));
}

/// The constructs of the visual spec schema that OpenAI's documented strict
/// Structured Outputs subset does not take. Not checked against the API:
/// this keeps the reason docsvg validates and retries instead of passing a
/// strict schema, and fails when the schema changes enough to revisit it.
#[test]
fn the_visual_spec_schema_is_not_strict_structured_outputs() {
    fn visit(node: &Value, path: &str, found: &mut BTreeSet<String>) {
        match node {
            Value::Object(map) => {
                for keyword in ["oneOf", "allOf", "if", "propertyNames"] {
                    if map.contains_key(keyword) {
                        found.insert(keyword.to_owned());
                    }
                }
                if map
                    .get("additionalProperties")
                    .is_some_and(Value::is_object)
                {
                    found.insert("additionalProperties as a map".to_owned());
                }
                if map.get("type") == Some(&json!("object"))
                    && let Some(properties) = map.get("properties").and_then(Value::as_object)
                {
                    let required: BTreeSet<&str> = map
                        .get("required")
                        .and_then(Value::as_array)
                        .map(|list| list.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    if properties
                        .keys()
                        .any(|key| !required.contains(key.as_str()))
                    {
                        found.insert("optional properties".to_owned());
                    }
                }
                for (key, value) in map {
                    visit(value, &format!("{path}/{key}"), found);
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, path, found);
                }
            }
            _ => {}
        }
    }
    let schema: Value = serde_json::from_str(document_svg::visual_spec::SCHEMA).unwrap();
    let mut found = BTreeSet::new();
    visit(&schema, "", &mut found);
    for construct in [
        "oneOf",
        "allOf",
        "if",
        "propertyNames",
        "additionalProperties as a map",
        "optional properties",
    ] {
        assert!(
            found.contains(construct),
            "{construct} is gone: revisit docs/guide/en/approval-decks.md"
        );
    }
}

#[test]
fn colours_and_fonts_come_out_of_a_converted_slide() {
    let folder = tempfile::tempdir().unwrap();
    compose_deck_files(
        &deck_path(),
        &data_path(),
        &mut answers(),
        folder.path(),
        &DeckOptions {
            pptx: false,
            pdf: false,
            ..DeckOptions::default()
        },
    )
    .unwrap();
    let svg = std::fs::read_to_string(folder.path().join("pages/03-cost.svg")).unwrap();
    let sample = extract_style(&svg);
    assert_eq!(sample.theme.colors["primary"], "#1f4e79");
    assert!(sample.theme.font_family.is_some());
    // Only values: none of the slide's words.
    let json = serde_json::to_string(&sample).unwrap();
    assert!(!json.contains("Overhaul") && !json.contains("64,000,000"));
}

#[test]
fn the_cli_runs_the_deck_checks_one_answer_and_prints_the_schema() {
    let folder = tempfile::tempdir().unwrap();
    let output = folder.path().join("out");
    let docsvg = env!("CARGO_BIN_EXE_docsvg");
    let run = Command::new(docsvg)
        .args(["compose", "deck"])
        .arg(deck_path())
        .arg("--data")
        .arg(data_path())
        .arg("--answers")
        .arg(fixtures().join("press-line-renewal.answers.json"))
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("passed after 2 attempt(s)"), "{stdout}");
    assert!(stdout.contains("editable in PowerPoint"));
    assert!(output.join("deck.pptx").is_file() && output.join("deck.pdf").is_file());

    let request = Command::new(docsvg)
        .args(["compose", "deck"])
        .arg(deck_path())
        .arg("--data")
        .arg(data_path())
        .args(["--page", "cost"])
        .output()
        .unwrap();
    assert!(request.status.success());
    let request: Value = serde_json::from_slice(&request.stdout).unwrap();
    assert_eq!(request["attempt"], 1);
    assert_eq!(request["context"]["page"]["kind"], "cost");

    let bad = folder.path().join("bad.json");
    std::fs::write(&bad, answer("cost", 0).to_string()).unwrap();
    let png = folder.path().join("bad.png");
    let checked = Command::new(docsvg)
        .args(["compose", "deck"])
        .arg(deck_path())
        .arg("--data")
        .arg(data_path())
        .args(["--page", "cost", "--check"])
        .arg(&bad)
        .arg("--png")
        .arg(&png)
        .output()
        .unwrap();
    assert_eq!(checked.status.code(), Some(1));
    let checked: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(checked["findings"][0]["code"], "literal-number");
    assert_eq!(checked["next_request"]["attempt"], 2);

    let schema = Command::new(docsvg)
        .args(["compose", "deck", "--schema"])
        .output()
        .unwrap();
    assert!(schema.status.success());
    assert_eq!(String::from_utf8_lossy(&schema.stdout), SCHEMA);

    let style = Command::new(docsvg)
        .args(["compose", "deck", "--extract-style"])
        .arg(output.join("pages/01-purpose.svg"))
        .output()
        .unwrap();
    assert!(style.status.success());
    let style: Value = serde_json::from_slice(&style.stdout).unwrap();
    assert_eq!(style["theme"]["colors"]["primary"], "#1f4e79");
}
