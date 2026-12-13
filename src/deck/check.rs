//! Checking one page a model wrote: the spec itself, numbers it typed,
//! bindings, the drawing (text that does not fit, characters no font has)
//! and the geometry (overlaps, margins, alignment), each finding with what
//! to do about it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use super::kinds;
use super::literals::number_literals;
use super::model::{BUILT_IN_FIELDS, Deck, DeckPage};
use crate::templates::{
    Brand, BrandStatus, Channel, DataSet, Field, FieldKind, FieldSource, NoCopy, Record,
    TEMPLATE_VERSION, Template, ValueSource, check_template, fill, instantiate, placeholders,
    valid_file_name,
};
use crate::visual_spec::{
    ComposeOptions, Composition, Diagnostic, Element, FolderAssets, Rejected, Severity, TextReport,
    Verdict, VisualSpec, check_text, compose, has_errors, parse_spec, valid_id,
};
use crate::workspace::{Answer, Query, Relation, Workspace};

/// The channel every page template is drawn in.
const CHANNEL: &str = "slide";
/// The largest example file a page may name.
pub const MAX_EXAMPLE_BYTES: u64 = 256 * 1024;
/// Most overlap and alignment findings sent back for one page; the rest are
/// counted.
pub const MAX_GEOMETRY_FINDINGS: usize = 12;
/// Edges closer than this are the same edge, not misaligned.
const SAME_EDGE: f64 = 0.5;

pub(crate) fn finding(
    severity: Severity,
    code: &'static str,
    path: impl Into<String>,
    element: Option<&str>,
    message: impl Into<String>,
    hint: Option<String>,
) -> Diagnostic {
    Diagnostic {
        severity,
        code,
        path: path.into(),
        element: element.map(str::to_owned),
        message: message.into(),
        hint,
    }
}

fn error(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    finding(Severity::Error, code, path, None, message, None)
}

fn pointer(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// An example page given to the model.
#[derive(Clone, Debug, Serialize)]
pub struct Example {
    /// As the deck names it.
    pub path: String,
    /// `application/json` for a visual spec, `image/svg+xml` for a slide.
    pub media_type: &'static str,
    pub text: String,
}

/// A deck read with its data: everything a page check needs.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    pub deck: Deck,
    pub base: PathBuf,
    pub record: Record,
    /// The deck's fields and the built-in ones.
    pub fields: BTreeMap<String, Field>,
    pub examples: Vec<Vec<Example>>,
    /// Findings about the deck and data that do not stop it.
    pub warnings: Vec<Diagnostic>,
}

fn built_in_fields() -> BTreeMap<String, Field> {
    let text = |required: bool| Field {
        required,
        ..Field::default()
    };
    let number = Field {
        kind: Some(FieldKind::Number),
        required: true,
        ..Field::default()
    };
    BTreeMap::from([
        ("deck_id".to_owned(), text(true)),
        ("deck_title".to_owned(), text(true)),
        ("page_title".to_owned(), text(true)),
        ("page".to_owned(), number.clone()),
        ("pages".to_owned(), number),
    ])
}

fn template(prepared_fields: &BTreeMap<String, Field>, deck: &Deck, spec: Value) -> Template {
    let canvas = deck.canvas();
    Template {
        schema: None,
        template_version: TEMPLATE_VERSION.to_owned(),
        id: deck.id.clone(),
        revision: None,
        title: Some(deck.title.clone()),
        locale: deck.locale.clone(),
        record_id: "deck_id".into(),
        fields: prepared_fields.clone(),
        brand: Some(Brand {
            status: BrandStatus::Confirmed,
            source: None,
            theme: deck.theme.clone(),
        }),
        fonts: Vec::new(),
        spec,
        rules: BTreeMap::new(),
        channels: BTreeMap::from([(
            CHANNEL.to_owned(),
            Channel {
                canvas: Some(canvas),
                units: Some(deck.units),
                ..Channel::default()
            },
        )]),
        example: None,
    }
}

fn read_example(base: &Path, name: &str, path: &str) -> Result<Example, Diagnostic> {
    let relative = Path::new(name);
    let inside = !name.is_empty()
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(error(
            "unresolved-example",
            path,
            format!("{name:?} must be a path inside the deck's folder"),
        ));
    }
    let media_type = match relative
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        _ => {
            return Err(error(
                "unresolved-example",
                path,
                format!("{name:?} is not a visual spec (.json) or an SVG (.svg)"),
            ));
        }
    };
    let full = base.join(relative);
    let size = std::fs::metadata(&full).map(|metadata| metadata.len());
    match size {
        Ok(size) if size > MAX_EXAMPLE_BYTES => {
            return Err(error(
                "unresolved-example",
                path,
                format!("{name:?} is {size} bytes, more than {MAX_EXAMPLE_BYTES}"),
            ));
        }
        Err(problem) => {
            return Err(error(
                "unresolved-example",
                path,
                format!("{name:?} cannot be read: {problem}"),
            ));
        }
        Ok(_) => {}
    }
    let text = std::fs::read_to_string(&full).map_err(|problem| {
        error(
            "unresolved-example",
            path,
            format!("{name:?} cannot be read: {problem}"),
        )
    })?;
    if media_type == "application/json" {
        parse_spec(&text).map_err(|problems| {
            error(
                "unresolved-example",
                path,
                format!(
                    "{name:?} is not a visual spec: {}",
                    problems
                        .first()
                        .map_or_else(String::new, |problem| problem.message.clone())
                ),
            )
        })?;
    }
    Ok(Example {
        path: name.to_owned(),
        media_type,
        text,
    })
}

/// Checks the deck and its data, before any model is asked.
pub(crate) fn prepare(deck: &Deck, base: &Path, data: &DataSet) -> Result<Prepared, Rejected> {
    let mut problems = Vec::new();
    if deck.deck_version != super::DECK_VERSION {
        problems.push(error(
            "unsupported-version",
            "/deck_version",
            format!(
                "deck_version {:?} is not {:?}",
                deck.deck_version,
                super::DECK_VERSION
            ),
        ));
    }
    if !valid_id(&deck.id) {
        problems.push(error(
            "invalid-id",
            "/id",
            format!("{:?} is not a valid deck id", deck.id),
        ));
    }
    let canvas = deck.canvas();
    let margin = deck.margin();
    let tolerance = deck.align_tolerance();
    if !(canvas.width.is_finite() && canvas.height.is_finite())
        || canvas.width <= 0.0
        || canvas.height <= 0.0
    {
        problems.push(error(
            "invalid-coordinate",
            "/canvas",
            "the canvas needs a width and height above 0",
        ));
    }
    if !margin.is_finite() || margin < 0.0 || 2.0 * margin >= canvas.width.min(canvas.height) {
        problems.push(error(
            "invalid-coordinate",
            "/margin",
            "the margin must be 0 or more and leave room on the canvas",
        ));
    }
    if !tolerance.is_finite() || tolerance < 0.0 {
        problems.push(error(
            "invalid-coordinate",
            "/align_tolerance",
            "align_tolerance must be 0 or more",
        ));
    }
    if deck.pages.is_empty() {
        problems.push(error(
            "schema",
            "/pages",
            "the deck needs at least one page",
        ));
    }
    let mut seen = HashSet::new();
    for (index, page) in deck.pages.iter().enumerate() {
        if !valid_file_name(&page.id) || page.id.contains('.') {
            problems.push(error(
                "invalid-id",
                format!("/pages/{index}/id"),
                format!(
                    "{:?} cannot be part of a file name: use letters, digits, _ and -",
                    page.id
                ),
            ));
        }
        if !seen.insert(page.id.to_lowercase()) {
            problems.push(error(
                "duplicate-id",
                format!("/pages/{index}/id"),
                format!("{:?} is used twice", page.id),
            ));
        }
    }
    for (name, field) in &deck.fields {
        let here = format!("/fields/{}", pointer(name));
        if BUILT_IN_FIELDS.contains(&name.as_str()) {
            problems.push(error(
                "reserved-field",
                here.clone(),
                format!("{name:?} is filled by docsvg on every page; give the field another name"),
            ));
        }
        if !matches!(
            field.kind(),
            FieldKind::Text
                | FieldKind::Number
                | FieldKind::Money
                | FieldKind::Date
                | FieldKind::Boolean
        ) {
            problems.push(error(
                "unsupported-field",
                here.clone(),
                format!(
                    "{name:?} is a {} field; a deck takes text, number, money, date and boolean fields",
                    field.kind().name()
                ),
            ));
        }
        if field.source == FieldSource::Generated {
            problems.push(error(
                "unsupported-field",
                here,
                format!("{name:?} is generated; every value of a deck comes from the data"),
            ));
        }
    }
    let mut fields = deck.fields.clone();
    fields.extend(built_in_fields());
    let probe = template(
        &fields,
        deck,
        json!({"version": "1.0", "canvas": {"width": canvas.width, "height": canvas.height}, "elements": []}),
    );
    let mut warnings = Vec::new();
    if problems.is_empty() {
        for diagnostic in check_template(&probe) {
            if diagnostic.severity == Severity::Error {
                problems.push(diagnostic);
            } else if diagnostic.code != "brand-unconfirmed" {
                warnings.push(diagnostic);
            }
        }
    }
    let record = match data.records.as_slice() {
        [record] => record.clone(),
        records => {
            problems.push(error(
                "invalid-data",
                "",
                format!(
                    "a deck is drawn from one record of data, and the data has {}",
                    records.len()
                ),
            ));
            Record {
                number: 1,
                location: String::new(),
                values: BTreeMap::new(),
            }
        }
    };
    for column in record.values.keys() {
        if BUILT_IN_FIELDS.contains(&column.as_str()) {
            problems.push(error(
                "reserved-field",
                record.location.clone(),
                format!("the data has {column:?}, which docsvg fills on every page"),
            ));
        } else if !deck.fields.contains_key(column) {
            warnings.push(finding(
                Severity::Warning,
                "unused-column",
                record.location.clone(),
                None,
                format!(
                    "the data has {column:?}, which is not a field of the deck; no page can show it"
                ),
                None,
            ));
        }
    }
    let mut examples = Vec::new();
    for (index, page) in deck.pages.iter().enumerate() {
        let mut list = Vec::new();
        for (position, name) in page.examples.iter().enumerate() {
            match read_example(base, name, &format!("/pages/{index}/examples/{position}")) {
                Ok(example) => list.push(example),
                Err(problem) => problems.push(problem),
            }
        }
        examples.push(list);
    }
    let prepared = Prepared {
        deck: deck.clone(),
        base: base.to_path_buf(),
        record,
        fields,
        examples,
        warnings,
    };
    if problems.is_empty() && !deck.pages.is_empty() {
        let (_, findings) = fill(&probe, &prepared.page_record(0), &NoCopy);
        problems.extend(
            findings
                .into_iter()
                .filter(|finding| finding.severity == Severity::Error),
        );
    }
    if has_errors(&problems) {
        return Err(Rejected {
            diagnostics: problems,
        });
    }
    Ok(prepared)
}

/// A value a page shows, where it came from and which elements show it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct UsedValue {
    pub field: String,
    /// The value as drawn.
    pub text: String,
    /// `data`, `default` (the field's default, the data had none) or
    /// `built-in` (filled by docsvg: the deck and page titles and numbers).
    pub source: &'static str,
    pub elements: Vec<String>,
}

/// A page that passed every check, drawn.
#[derive(Clone, Debug)]
pub(crate) struct PageOutcome {
    /// The spec as the model wrote it, with its bindings.
    pub model: VisualSpec,
    /// The spec with the data filled in, as drawn.
    pub spec: VisualSpec,
    pub composition: Composition,
    pub text: TextReport,
    pub values: Vec<UsedValue>,
}

impl Prepared {
    pub fn page(&self, index: usize) -> &DeckPage {
        &self.deck.pages[index]
    }

    /// The data record with the built-in fields of page `index`.
    pub fn page_record(&self, index: usize) -> Record {
        let mut record = self.record.clone();
        let page = self.page(index);
        for (name, value) in [
            ("deck_id", json!(self.deck.id)),
            ("deck_title", json!(self.deck.title)),
            ("page_title", json!(page.title)),
            ("page", json!(index + 1)),
            ("pages", json!(self.deck.pages.len())),
        ] {
            record.values.insert(name.to_owned(), value);
        }
        record
    }

    /// The fields as a page writes them, with their values as drawn.
    pub fn field_texts(&self, index: usize) -> Vec<(String, String, &Field)> {
        let probe = template(&self.fields, &self.deck, json!({}));
        let (filled, _) = fill(&probe, &self.page_record(index), &NoCopy);
        self.fields
            .iter()
            .map(|(name, field)| {
                let text = filled
                    .values
                    .get(name)
                    .map(|value| value.text.clone())
                    .unwrap_or_default();
                (name.clone(), text, field)
            })
            .collect()
    }

    /// The facts given to the model with every attempt at page `index`.
    pub fn context(&self, index: usize) -> Value {
        let deck = &self.deck;
        let page = self.page(index);
        let canvas = deck.canvas();
        let fields: Vec<Value> = self
            .field_texts(index)
            .into_iter()
            .map(|(name, text, field)| {
                let mut entry = json!({
                    "name": name,
                    "binding": format!("{{{{{name}}}}}"),
                    "type": field.kind().name(),
                    "text": text,
                });
                if BUILT_IN_FIELDS.contains(&name.as_str()) {
                    entry["built_in"] = json!(true);
                }
                if let Some(label) = &field.label {
                    entry["label"] = json!(label);
                }
                entry
            })
            .collect();
        json!({
            "deck": {"id": deck.id, "title": deck.title, "locale": deck.locale()},
            "page": {
                "id": page.id,
                "kind": page.kind.name(),
                "number": index + 1,
                "pages": deck.pages.len(),
                "title": page.title,
                "guidance": kinds::guidance(page.kind),
                "notes": page.notes,
            },
            "canvas": {"width": canvas.width, "height": canvas.height, "units": deck.units.name()},
            "theme": deck.theme,
            "margin": deck.margin(),
            "align_tolerance": deck.align_tolerance(),
            "fields": fields,
            "allow_literals": deck.allow_literals,
            "rules": [
                "Return one visual spec 1.0 JSON object (docsvg compose --schema) for this page and nothing else.",
                "Write every number, date and amount as the {{field}} binding of one of fields; text with a number of its own is sent back.",
                "Show the page title as {{page_title}} and the page number as {{page}} / {{pages}}.",
                "Keep every element that carries text or a picture at least margin from the canvas edge; boxes must not partly overlap; edges meant to line up must be equal.",
                "Use the theme's colour names (primary, on_primary, surface, text, muted, border, accent) or #RRGGBB.",
            ],
            "starter": kinds::starter(page.kind, canvas.width, canvas.height, deck.margin()),
            "examples": self.examples[index],
            "schema": "schemas/visual-spec-1.0.schema.json",
        })
    }
}

/// Visits every element with its JSON Pointer.
fn walk_with_paths<'a>(elements: &'a [Element], path: &str, out: &mut Vec<(&'a Element, String)>) {
    for (index, element) in elements.iter().enumerate() {
        let here = format!("{path}/{index}");
        out.push((element, here.clone()));
        walk_with_paths(&element.children, &format!("{here}/children"), out);
    }
}

/// Every text the model wrote that is drawn or read out: element text and
/// alternative text, and the page's title and description.
fn written_texts(spec: &VisualSpec) -> Vec<(String, Option<String>, String)> {
    let mut elements = Vec::new();
    walk_with_paths(&spec.elements, "/elements", &mut elements);
    let mut texts = Vec::new();
    for (element, path) in elements {
        for (property, text) in [("text", &element.text), ("alt", &element.alt)] {
            if let Some(text) = text {
                texts.push((
                    format!("{path}/{property}"),
                    Some(element.id.clone()),
                    text.clone(),
                ));
            }
        }
    }
    for (property, text) in [
        ("title", &spec.meta.title),
        ("description", &spec.meta.description),
    ] {
        if let Some(text) = text {
            texts.push((format!("/meta/{property}"), None, text.clone()));
        }
    }
    texts
}

fn literal_findings(
    spec: &VisualSpec,
    prepared: &Prepared,
    index: usize,
    out: &mut Vec<Diagnostic>,
) {
    let values = prepared.field_texts(index);
    for (path, element, text) in written_texts(spec) {
        let literals = number_literals(&text, &prepared.deck.allow_literals);
        if literals.is_empty() {
            continue;
        }
        let matches: Vec<String> = literals
            .iter()
            .flat_map(|literal| {
                values
                    .iter()
                    .filter(move |(_, value, _)| {
                        !value.is_empty() && value.contains(literal.as_str())
                    })
                    .map(|(name, value, _)| format!("{{{{{name}}}}} ({value})"))
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let hint = if matches.is_empty() {
            "numbers, dates and amounts are taken only from the data: write the {{field}} that holds this value, or leave it out; ask for a field if none holds it".to_owned()
        } else {
            format!(
                "write the binding instead of the value: {}",
                matches.join(", ")
            )
        };
        out.push(finding(
            Severity::Error,
            "literal-number",
            path,
            element.as_deref(),
            format!(
                "the text {text:?} writes {} itself instead of taking it from the data",
                literals
                    .iter()
                    .map(|literal| format!("{literal:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(hint),
        ));
    }
}

fn binding_findings(spec: &VisualSpec, prepared: &Prepared, out: &mut Vec<Diagnostic>) {
    for (path, element, text) in written_texts(spec) {
        match placeholders(&text) {
            Err(at) => out.push(finding(
                Severity::Error,
                "invalid-binding",
                path,
                element.as_deref(),
                format!("the {{{{ at byte {at} is not closed with }}}}"),
                Some("write a binding as {{field}}".into()),
            )),
            Ok(names) => {
                for name in names {
                    if !prepared.fields.contains_key(&name) {
                        out.push(finding(
                            Severity::Error,
                            "undefined-field",
                            path.clone(),
                            element.as_deref(),
                            format!("{{{{{name}}}}} names no field of the deck"),
                            Some(format!(
                                "use one of: {}",
                                prepared
                                    .fields
                                    .keys()
                                    .map(|name| format!("{{{{{name}}}}}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )),
                        ));
                    }
                }
            }
        }
    }
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// Overlaps, margins and alignment, measured with the workspace queries on
/// the spec as drawn.
fn geometry_findings(spec: &VisualSpec, margin: f64, tolerance: f64, out: &mut Vec<Diagnostic>) {
    let workspace = Workspace::new(spec.clone(), None);
    let units = spec.units.name();
    let Ok(answers) = workspace.query(&[
        Query::Overlaps {
            ids: Vec::new(),
            tolerance: None,
            include_touching: false,
        },
        Query::Elements {
            region: None,
            limit: Some(crate::workspace::MAX_ELEMENT_LIMIT),
            offset: None,
        },
    ]) else {
        return;
    };
    let mut counted = 0usize;
    let mut more = 0usize;
    if let Answer::Overlaps { pairs, .. } = &answers[0].answer {
        let partial: Vec<_> = pairs
            .iter()
            .filter(|pair| matches!(pair.relation, Relation::Overlapping | Relation::Crossing))
            .collect();
        let queries: Vec<Query> = partial
            .iter()
            .take(MAX_GEOMETRY_FINDINGS)
            .map(|pair| Query::Intersect {
                a: pair.a.clone(),
                b: pair.b.clone(),
                tolerance: None,
            })
            .collect();
        let shared = workspace.query(&queries).unwrap_or_default();
        for (position, pair) in partial.iter().enumerate() {
            if counted >= MAX_GEOMETRY_FINDINGS {
                more += 1;
                continue;
            }
            counted += 1;
            let region = shared
                .get(position)
                .and_then(|measurement| match &measurement.answer {
                    Answer::Relation {
                        overlap: Some(frame),
                        ..
                    } => Some(*frame),
                    _ => None,
                });
            let place = region.map_or_else(String::new, |frame| {
                format!(
                    " in the {} × {} {units} at x {}, y {}",
                    round(frame.width),
                    round(frame.height),
                    round(frame.x),
                    round(frame.y)
                )
            });
            out.push(finding(
                Severity::Error,
                "overlap",
                format!("/placement/{}", pointer(&pair.b)),
                Some(&pair.b),
                format!("{:?} and {:?} partly overlap{place}", pair.a, pair.b),
                Some(format!(
                    "move or resize {:?} or {:?} so they are apart, or put one wholly inside the other",
                    pair.a, pair.b
                )),
            ));
        }
    }
    let Answer::Elements { elements, .. } = &answers[1].answer else {
        return;
    };
    let canvas = (spec.canvas.width, spec.canvas.height);
    let slack = 0.01;
    for element in elements {
        let carries = match element.kind {
            "text" | "image" => true,
            "shape" => element
                .text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty()),
            _ => continue,
        };
        let edge = if carries { margin } else { 0.0 };
        let frame = element.frame;
        let (left, top, right, bottom) = (
            frame.x,
            frame.y,
            frame.x + frame.width,
            frame.y + frame.height,
        );
        if left < edge - slack
            || top < edge - slack
            || right > canvas.0 - edge + slack
            || bottom > canvas.1 - edge + slack
        {
            let what = if carries {
                format!("at least {edge} {units} inside the canvas")
            } else {
                "on the canvas".to_owned()
            };
            out.push(finding(
                Severity::Error,
                "outside-margin",
                format!("/placement/{}", pointer(&element.id)),
                Some(&element.id),
                format!(
                    "{:?} reaches x {}–{}, y {}–{}; it must stay {what} ({}–{} by {}–{})",
                    element.id,
                    round(left),
                    round(right),
                    round(top),
                    round(bottom),
                    edge,
                    round(canvas.0 - edge),
                    edge,
                    round(canvas.1 - edge)
                ),
                Some(format!(
                    "move or shrink {:?} to fit inside x {}–{}, y {}–{}",
                    element.id,
                    edge,
                    round(canvas.0 - edge),
                    edge,
                    round(canvas.1 - edge)
                )),
            ));
        }
    }
    if tolerance <= 0.0 {
        return;
    }
    let boxes: Vec<_> = elements
        .iter()
        .filter(|element| matches!(element.kind, "text" | "shape" | "image"))
        .collect();
    let inside = |a: &crate::visual_spec::Frame, b: &crate::visual_spec::Frame| {
        a.x <= b.x + slack
            && a.y <= b.y + slack
            && a.x + a.width >= b.x + b.width - slack
            && a.y + a.height >= b.y + b.height - slack
    };
    for (i, a) in boxes.iter().enumerate() {
        for b in boxes.iter().skip(i + 1) {
            if inside(&a.frame, &b.frame) || inside(&b.frame, &a.frame) {
                continue;
            }
            let mut edges = vec![
                ("left", "x", a.frame.x, b.frame.x),
                ("top", "y", a.frame.y, b.frame.y),
            ];
            if a.kind != "text" && b.kind != "text" {
                edges.push((
                    "right",
                    "x + width",
                    a.frame.x + a.frame.width,
                    b.frame.x + b.frame.width,
                ));
                edges.push((
                    "bottom",
                    "y + height",
                    a.frame.y + a.frame.height,
                    b.frame.y + b.frame.height,
                ));
            }
            for (edge, coordinate, first, second) in edges {
                let apart = (first - second).abs();
                if apart <= SAME_EDGE || apart > tolerance {
                    continue;
                }
                if counted >= MAX_GEOMETRY_FINDINGS {
                    more += 1;
                    continue;
                }
                counted += 1;
                out.push(finding(
                    Severity::Error,
                    "misaligned",
                    format!("/placement/{}", pointer(&b.id)),
                    Some(&b.id),
                    format!(
                        "the {edge} edges of {:?} ({}) and {:?} ({}) are {} {units} apart: almost, but not, lined up",
                        a.id,
                        round(first),
                        b.id,
                        round(second),
                        round(apart)
                    ),
                    Some(format!(
                        "make {coordinate} of {:?} {} like {:?}, or move it at least {tolerance} {units} away",
                        b.id,
                        round(first),
                        a.id
                    )),
                ));
            }
        }
    }
    if more > 0 {
        out.push(finding(
            Severity::Error,
            "overlap",
            "/placement",
            None,
            format!("{more} more overlap or alignment finding(s) not listed"),
            Some("fix the ones listed and the rest are measured again".into()),
        ));
    }
}

fn text_findings(composition: &Composition, text: &TextReport, out: &mut Vec<Diagnostic>) {
    let estimated = ["text-overflow", "text-clipped"];
    if text.font_faces == 0 {
        out.push(finding(
            Severity::Warning,
            "no-fonts",
            "",
            None,
            "no installed font was found, so the drawn text could not be checked; the layout's estimate decides instead",
            Some("install the fonts the theme names".into()),
        ));
        for diagnostic in &composition.diagnostics {
            if estimated.contains(&diagnostic.code) {
                let mut promoted = diagnostic.clone();
                promoted.severity = Severity::Error;
                out.push(promoted);
            } else {
                out.push(diagnostic.clone());
            }
        }
        return;
    }
    out.extend(
        composition
            .diagnostics
            .iter()
            .filter(|diagnostic| !estimated.contains(&diagnostic.code))
            .cloned(),
    );
    for missing in &text.missing_glyphs {
        out.push(finding(
            Severity::Error,
            "missing-glyph",
            format!("/placement/{}", pointer(&missing.element)),
            Some(&missing.element),
            format!(
                "no installed font draws {:?} ({}) in {:?}",
                missing.characters,
                missing.codepoints.join(" "),
                missing.element
            ),
            Some(
                "write those characters another way, or set a theme font_family that has them"
                    .into(),
            ),
        ));
    }
    for overflow in &text.overflow {
        let [left, top, right, bottom] = overflow.drawn_pt;
        let [frame_left, frame_top, frame_right, frame_bottom] = overflow.frame_pt;
        let code = if overflow.kind == "clipped" {
            "text-clipped"
        } else {
            "text-overflow"
        };
        out.push(finding(
            Severity::Error,
            code,
            format!("/placement/{}", pointer(&overflow.element)),
            Some(&overflow.element),
            format!(
                "drawn with the installed fonts, a line of {:?} takes {} × {} pt but has {} × {} pt",
                overflow.element,
                round(right - left),
                round(bottom - top),
                round(frame_right - frame_left),
                round(frame_bottom - frame_top)
            ),
            Some(format!(
                "make {:?} larger, its text shorter, or its font_size smaller",
                overflow.element
            )),
        ));
    }
}

/// Checks one answer of the model for page `index`.
pub(crate) fn check_answer(
    prepared: &Prepared,
    index: usize,
    output: &str,
) -> Verdict<PageOutcome> {
    let refuse = |diagnostics| Verdict::Refuse {
        diagnostics,
        rendered_png: None,
    };
    let model = match parse_spec(output) {
        Ok(spec) => spec,
        Err(diagnostics) => return refuse(diagnostics),
    };
    let mut findings = Vec::new();
    literal_findings(&model, prepared, index, &mut findings);
    binding_findings(&model, prepared, &mut findings);
    let canvas = prepared.deck.canvas();
    if (model.canvas.width - canvas.width).abs() > f64::EPSILON
        || (model.canvas.height - canvas.height).abs() > f64::EPSILON
        || model.units != prepared.deck.units
    {
        findings.push(finding(
            Severity::Warning,
            "canvas-replaced",
            "/canvas",
            None,
            format!(
                "the page is drawn on the deck's {} × {} {} canvas, not the {} × {} {} it names",
                canvas.width,
                canvas.height,
                prepared.deck.units.name(),
                model.canvas.width,
                model.canvas.height,
                model.units.name()
            ),
            Some("write the deck's canvas, so the placement is made for it".into()),
        ));
    }
    if has_errors(&findings) {
        return refuse(findings);
    }
    let value = match serde_json::to_value(&model) {
        Ok(value) => value,
        Err(problem) => return refuse(vec![error("schema", "", problem.to_string())]),
    };
    let page_template = template(&prepared.fields, &prepared.deck, value);
    let (filled, problems) = fill(&page_template, &prepared.page_record(index), &NoCopy);
    findings.extend(problems);
    let instance = match instantiate(&page_template, CHANNEL, &filled) {
        Ok(instance) => instance,
        Err(problems) => {
            findings.extend(problems);
            return refuse(findings);
        }
    };
    findings.extend(instance.diagnostics.iter().cloned());
    for name in &instance.missing_fields {
        findings.push(finding(
            Severity::Error,
            "missing-value",
            "",
            None,
            format!("{{{{{name}}}}} has no value in the data, so it would be drawn empty"),
            Some("leave it out, or ask for the value to be added to the data".into()),
        ));
    }
    let resolver = FolderAssets::new(&prepared.base);
    let composition = match compose(&instance.spec, &resolver, &ComposeOptions::default()) {
        Ok(composition) => composition,
        Err(rejected) => {
            findings.extend(rejected.diagnostics);
            return refuse(findings);
        }
    };
    let text = check_text(&composition);
    text_findings(&composition, &text, &mut findings);
    geometry_findings(
        &instance.spec,
        prepared.deck.margin(),
        prepared.deck.align_tolerance(),
        &mut findings,
    );
    if has_errors(&findings) {
        let rendered_png = crate::review::render_png(
            composition.svg.as_bytes(),
            &crate::review::RenderOptions::default(),
        )
        .ok()
        .map(|drawn| drawn.png);
        return Verdict::Refuse {
            diagnostics: findings,
            rendered_png,
        };
    }
    let mut values: Vec<UsedValue> = Vec::new();
    for binding in &instance.bindings {
        for field in &binding.fields {
            let Some(value) = filled.values.get(field) else {
                continue;
            };
            let source = if BUILT_IN_FIELDS.contains(&field.as_str()) {
                "built-in"
            } else if value.source == ValueSource::Default {
                "default"
            } else {
                "data"
            };
            match values.iter_mut().find(|used| used.field == *field) {
                Some(used) => {
                    if !used.elements.contains(&binding.element) {
                        used.elements.push(binding.element.clone());
                    }
                }
                None => values.push(UsedValue {
                    field: field.clone(),
                    text: value.text.clone(),
                    source,
                    elements: vec![binding.element.clone()],
                }),
            }
        }
    }
    values.sort_by(|a, b| a.field.cmp(&b.field));
    Verdict::Accept {
        value: PageOutcome {
            model,
            spec: instance.spec,
            composition,
            text,
            values,
        },
        diagnostics: findings,
    }
}
