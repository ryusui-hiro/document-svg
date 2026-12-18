//! The printable card: the card's JSON drawn through a production template
//! (RFC #145, `card.template.json`) into SVG and PDF, with a crop of the
//! document page around each piece of evidence and the evidence outlined
//! by the SDK overlay (RFC #120).
//!
//! The JSON is the record; the SVG is a picture of it. The SVG carries the
//! card's JSON in a `<metadata id="docsvg-work-card">` element, so
//! [`card_from_svg`] reads it back only while that element survives; an
//! SVG without it gives back no task. A bundle ([`export_bundle`]) keeps the
//! JSON, the SVG, the PDF and the crops together with their SHA-256.

use std::collections::BTreeMap;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::model::{SourceEvidence, WorkCard};
use super::validate::CardValidation;
use crate::sdk::annotation::{Annotation, Body, Origin, Review, ReviewStatus, Target};
use crate::sdk::geometry::Rect;
use crate::sdk::manifest::IndexedDocument;
use crate::sdk::overlay::{OverlayOptions, compose};
use crate::sdk::resolve::{ResolutionStatus, resolve};

/// The production template the card is drawn with.
pub const CARD_TEMPLATE: &str = include_str!("card.template.json");

/// How many evidence crops the card draws; the rest are listed.
pub const MAX_CROPS: usize = 4;

/// The id of the metadata element that carries the card's JSON.
pub const METADATA_ID: &str = "docsvg-work-card";

/// Points around the evidence a crop keeps.
const CROP_MARGIN: f64 = 28.0;

/// A document as it is drawn, under its role on the card. Its pages need
/// their SVG (`IndexOptions::include_svg`) for crops.
#[derive(Clone, Copy)]
pub struct RenderDocument<'a> {
    pub role: &'a str,
    pub document: &'a IndexedDocument,
}

/// The card drawn.
#[derive(Clone, Debug)]
pub struct RenderedCard {
    /// The card as SVG, with its JSON in the metadata.
    pub svg: String,
    /// Each piece of evidence drawn, as a stand-alone SVG crop.
    pub crops: BTreeMap<String, String>,
    /// Evidence not drawn as a crop, and why.
    pub not_drawn: BTreeMap<String, String>,
    /// What the template left out, cut or could not fit.
    pub findings: Vec<String>,
    pub composition: crate::visual_spec::Composition,
}

fn evidence_annotation(evidence: &SourceEvidence) -> Annotation {
    Annotation {
        schema_version: crate::sdk::SCHEMA_VERSION.into(),
        id: evidence.evidence_id.clone(),
        target: Target {
            document_id: evidence.document_id.clone(),
            source_sha256: Some(evidence.source_sha256.clone()),
            rendition_id: Some(evidence.rendition_id.clone()),
            page_id: evidence.page_id.clone(),
            selectors: evidence.selectors.clone(),
        },
        body: Body {
            kind: "comment".into(),
            label: Some(evidence.evidence_id.clone()),
            ..Body::default()
        },
        origin: Origin::manual("work-card"),
        review: Review {
            status: ReviewStatus::Accepted,
            requires_review: false,
            history: Vec::new(),
        },
        revision: 1,
        created: None,
        modified: None,
        conflicts_with: Vec::new(),
        reanchored: None,
    }
}

/// Two decimals, written the way every SVG writer here does (`crate::svg::number`).
fn number(value: f64) -> String {
    crate::svg::number(value, 2)
}

/// The page around one piece of evidence, outlined, as SVG. Only drawn on
/// the revision and rendition the evidence was made on.
///
/// # Errors
///
/// When the document is another revision, the page has no SVG, or the
/// evidence does not resolve to one place.
pub fn evidence_crop(
    evidence: &SourceEvidence,
    document: &IndexedDocument,
) -> Result<String, String> {
    let manifest = &document.manifest;
    if manifest.source_sha256 != evidence.source_sha256
        || manifest.rendition_id != evidence.rendition_id
    {
        return Err("the document given is another revision or rendition; not drawn".into());
    }
    let Some(position) = manifest
        .pages
        .iter()
        .position(|page| page.page_id == evidence.page_id)
    else {
        return Err(format!("the document has no page {}", evidence.page_id));
    };
    let page = &manifest.pages[position];
    let Some(page_svg) = document
        .pages
        .get(position)
        .and_then(|page| page.svg.as_deref())
    else {
        return Err("the page was indexed without its SVG".into());
    };
    let indexes = document.indexes();
    let annotation = evidence_annotation(evidence);
    let resolution = resolve(&annotation, manifest, &indexes);
    if resolution.status != ResolutionStatus::Resolved {
        return Err(format!(
            "the evidence is {:?} on the page; not drawn",
            resolution.status
        ));
    }
    let bbox = resolution
        .bbox
        .or(evidence.bbox)
        .unwrap_or(Rect::from_corners(0.0, 0.0, page.width, page.height));
    let overlay = compose(
        page,
        page_svg.as_bytes(),
        &[&annotation],
        std::slice::from_ref(&resolution),
        &OverlayOptions {
            labels: false,
            stroke_width: 1.5,
            precision: 2,
            ..OverlayOptions::default()
        },
    );
    let width = (bbox.width + 2.0 * CROP_MARGIN).max(160.0).min(page.width);
    let height = (bbox.height + 2.0 * CROP_MARGIN)
        .max(100.0)
        .min(page.height);
    let x = (bbox.x + bbox.width / 2.0 - width / 2.0).clamp(0.0, (page.width - width).max(0.0));
    let y = (bbox.y + bbox.height / 2.0 - height / 2.0).clamp(0.0, (page.height - height).max(0.0));
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}pt\" height=\"{h}pt\" viewBox=\"{x} {y} {w} {h}\">\n  <clipPath id=\"crop\"><rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"/></clipPath>\n  <rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>\n  <g clip-path=\"url(#crop)\"><image width=\"{pw}\" height=\"{ph}\" preserveAspectRatio=\"none\" href=\"data:image/svg+xml;base64,{data}\"/></g>\n</svg>\n",
        w = number(width),
        h = number(height),
        x = number(x),
        y = number(y),
        pw = number(page.width),
        ph = number(page.height),
        data = base64::engine::general_purpose::STANDARD.encode(overlay.as_bytes())
    ))
}

fn status_line(card: &WorkCard, validation: Option<&CardValidation>) -> (bool, String) {
    match validation {
        None => (
            false,
            format!(
                "Not checked against its documents · review {}",
                card.review.status.name()
            ),
        ),
        Some(validation) if validation.executable => (
            true,
            format!(
                "Current on its documents, approved, and every capability offered by {}",
                validation
                    .capabilities
                    .as_ref()
                    .map_or("the adapter", |check| check.adapter_id.as_str())
            ),
        ),
        Some(validation) => (
            false,
            format!(
                "{} · not executable: {}",
                validation.status.name().to_uppercase(),
                validation.reasons.join("; ")
            ),
        ),
    }
}

/// The template record for a card: what each field of
/// [`CARD_TEMPLATE`] shows, and the crops drawn.
#[must_use]
pub fn card_record(
    card: &WorkCard,
    validation: Option<&CardValidation>,
    documents: &[RenderDocument<'_>],
) -> (Value, BTreeMap<String, String>, BTreeMap<String, String>) {
    let (ready, status) = status_line(card, validation);
    let mut crops = BTreeMap::new();
    let mut not_drawn = BTreeMap::new();
    // Evidence in the order the steps first use it, then the rest.
    let mut ordered: Vec<&SourceEvidence> = Vec::new();
    for id in card
        .steps
        .iter()
        .flat_map(|step| step.evidence.iter())
        .chain(card.evidence.iter().map(|item| &item.evidence_id))
    {
        if let Some(item) = card.evidence(id)
            && !ordered
                .iter()
                .any(|seen| seen.evidence_id == item.evidence_id)
        {
            ordered.push(item);
        }
    }
    let mut record = serde_json::Map::new();
    let mut slot = 0;
    for item in &ordered {
        let document = documents
            .iter()
            .find(|document| document.role == item.document);
        let crop = match document {
            Some(document) => evidence_crop(item, document.document),
            None => Err(format!("no {} document was given", item.document)),
        };
        match crop {
            Ok(svg) => {
                if slot < MAX_CROPS {
                    slot += 1;
                    record.insert(
                        format!("crop_{slot}"),
                        json!(format!(
                            "data:image/svg+xml;base64,{}",
                            base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
                        )),
                    );
                    record.insert(
                        format!("crop_{slot}_caption"),
                        json!(format!(
                            "{}: {} — {} p.{}{}",
                            item.evidence_id,
                            item.display(),
                            card.document(&item.document)
                                .map_or(item.document_id.as_str(), |document| document
                                    .document_id
                                    .as_str()),
                            item.page_number,
                            if item.basis == super::model::EvidenceBasis::Inferred {
                                " (inferred)"
                            } else {
                                ""
                            }
                        )),
                    );
                }
                crops.insert(item.evidence_id.clone(), svg);
            }
            Err(reason) => {
                not_drawn.insert(item.evidence_id.clone(), reason);
            }
        }
    }
    let more = ordered.len().saturating_sub(slot);
    let documents_text = card
        .documents
        .iter()
        .map(|document| {
            format!(
                "{} {} ({}, sha256 {}…)",
                document.role,
                document.document_id,
                document.source_format,
                &document.source_sha256[..document.source_sha256.len().min(12)]
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let objects_text = card
        .objects
        .iter()
        .map(|object| format!("{} {} ({})", object.object_id, object.label, object.kind))
        .collect::<Vec<_>>()
        .join(", ");
    let holds_text = card
        .safety_holds
        .iter()
        .map(|hold| {
            let released = card.released_holds().contains(&hold.hold_id.as_str());
            format!(
                "{} — {} (released by {}: {})",
                hold.hold_id,
                hold.description,
                hold.release_role,
                if released { "released" } else { "NOT released" }
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let preconditions_text = card
        .preconditions
        .iter()
        .map(|condition| condition.description.clone())
        .collect::<Vec<_>>()
        .join("; ");
    let order =
        super::validate::order(card).unwrap_or_else(|_| (0..card.steps.len()).collect::<Vec<_>>());
    let steps: Vec<Value> = order
        .iter()
        .enumerate()
        .map(|(n, &index)| {
            let step = &card.steps[index];
            json!({
                "n": n + 1,
                "id": step.step_id,
                "action": step.action.name().to_uppercase(),
                "text": step.description,
                "evidence": if step.evidence.is_empty() { "none".to_string() } else { step.evidence.join(", ") },
                "holds": if step.holds.is_empty() { String::new() } else { format!(" · HOLD {}", step.holds.join(", ")) },
            })
        })
        .collect();
    record.insert("card_id".into(), json!(card.card_id));
    record.insert("title".into(), json!(card.title));
    record.insert(
        "meta".into(),
        json!(format!(
            "Card {} · revision {} · review {} · {}",
            card.card_id,
            card.revision,
            card.review.status.name(),
            card.digest()
        )),
    );
    record.insert("status".into(), json!(status));
    record.insert("ready".into(), json!(ready));
    record.insert("documents".into(), json!(documents_text));
    record.insert("objects".into(), json!(objects_text));
    if !holds_text.is_empty() {
        record.insert("holds".into(), json!(holds_text));
    }
    if !preconditions_text.is_empty() {
        record.insert("preconditions".into(), json!(preconditions_text));
    }
    record.insert("steps".into(), json!(steps));
    if more > 0 {
        record.insert(
            "evidence_more".into(),
            json!(format!(
                "{more} more piece(s) of evidence are recorded in the card's JSON{}",
                if not_drawn.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; not drawn: {}",
                        not_drawn
                            .iter()
                            .map(|(id, reason)| format!("{id} ({reason})"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            )),
        );
    }
    record.insert(
        "notice".into(),
        json!(
            "The card's JSON is the record; this page is drawn from it. Each crop outlines where a value was read on the document revision named; page positions are not robot coordinates. Nothing on this card was run on a robot, a simulator or a model."
        ),
    );
    (Value::Object(record), crops, not_drawn)
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Draws `card` through [`CARD_TEMPLATE`], with crops from `documents`.
///
/// # Errors
///
/// When the template refuses the record or the spec cannot be drawn.
pub fn render_card(
    card: &WorkCard,
    validation: Option<&CardValidation>,
    documents: &[RenderDocument<'_>],
) -> Result<RenderedCard, String> {
    use crate::templates::{NoCopy, fill, instantiate, parse_template, read_json_value};
    let template = parse_template(CARD_TEMPLATE).map_err(|problems| {
        format!(
            "internal: the card template does not parse: {}",
            problems
                .iter()
                .map(|problem| problem.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        )
    })?;
    let (record, crops, not_drawn) = card_record(card, validation, documents);
    let data = read_json_value(json!([record])).map_err(|problems| {
        format!(
            "internal: the card record is refused: {}",
            problems
                .iter()
                .map(|problem| problem.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        )
    })?;
    let (filled, problems) = fill(&template, &data.records[0], &NoCopy);
    if crate::visual_spec::has_errors(&problems) {
        return Err(format!(
            "internal: the card record does not fill the template: {}",
            problems
                .iter()
                .map(|problem| problem.message.clone())
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    let instance = instantiate(&template, "a4", &filled).map_err(|problems| {
        problems
            .iter()
            .map(|problem| problem.message.clone())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let mut findings: Vec<String> = instance
        .dropped
        .iter()
        .filter(|dropped| dropped.kind != "condition")
        .map(|dropped| format!("{} {}: {}", dropped.element, dropped.kind, dropped.reason))
        .collect();
    findings.extend(instance.truncated.iter().map(|cut| {
        format!(
            "{} cut to {} of {} characters",
            cut.element, cut.kept, cut.chars
        )
    }));
    let mut composition = crate::visual_spec::compose(
        &instance.spec,
        &crate::visual_spec::InlineAssetsOnly,
        &crate::visual_spec::ComposeOptions::default(),
    )
    .map_err(|rejected| {
        rejected
            .diagnostics
            .iter()
            .map(|problem| problem.message.clone())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    findings.extend(
        composition
            .diagnostics
            .iter()
            .map(|problem| format!("{}: {}", problem.code, problem.message)),
    );
    let card_json = serde_json::to_string(card).map_err(|error| format!("internal: {error}"))?;
    let metadata = format!(
        "<metadata id=\"{METADATA_ID}\" data-card-id=\"{}\" data-digest=\"{}\">{}</metadata>\n",
        crate::xml_escape::quoted(&card.card_id),
        card.digest(),
        crate::xml_escape::text(&card_json)
    );
    if let Some(end) = composition.svg.rfind("</svg>") {
        composition.svg.insert_str(end, &metadata);
    }
    Ok(RenderedCard {
        svg: composition.svg.clone(),
        crops,
        not_drawn,
        findings,
        composition,
    })
}

/// The card an SVG drawn by [`render_card`] carries, checked against the
/// digest written beside it.
///
/// # Errors
///
/// When the SVG carries no card (the metadata was removed: the drawing
/// alone gives back no task), or the card does not match its digest.
pub fn card_from_svg(svg: &str) -> Result<WorkCard, String> {
    let marker = format!("<metadata id=\"{METADATA_ID}\"");
    let start = svg
        .find(&marker)
        .ok_or("no_card: the SVG carries no work card; a drawing alone gives back no task")?;
    let open_end = svg[start..]
        .find('>')
        .map(|offset| start + offset + 1)
        .ok_or("no_card: the metadata element is cut short")?;
    let close = svg[open_end..]
        .find("</metadata>")
        .map(|offset| open_end + offset)
        .ok_or("no_card: the metadata element is cut short")?;
    let head = &svg[start..open_end];
    let digest = head
        .split("data-digest=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default();
    let card: WorkCard = serde_json::from_str(&unescape(&svg[open_end..close]))
        .map_err(|error| format!("invalid_card: {error}"))?;
    if card.digest() != digest {
        return Err("changed: the card in the SVG does not match the digest drawn with it".into());
    }
    Ok(card)
}

/// One file of a bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleFile {
    pub path: String,
    pub sha256: String,
    /// `card`, `validation`, `svg`, `pdf`, `crop` or `sidecar`.
    pub role: String,
}

/// `bundle.json`: the card's files with their hashes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bundle {
    pub kind: String,
    pub card_id: String,
    pub revision: u64,
    pub card_digest: String,
    pub files: Vec<BundleFile>,
    /// Evidence drawn as a crop, and evidence not drawn with why.
    pub crops: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_drawn: BTreeMap<String, String>,
    /// What the template left out, cut or could not fit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
    /// What each format keeps.
    pub formats: BTreeMap<String, String>,
}

/// `kind` of a bundle.
pub const BUNDLE_KIND: &str = "document-svg/work-card-bundle";

/// Writes `card` into the folder `output`: `card.json` (the record),
/// `validation.json` when given, `card.svg` (with the card in its
/// metadata), `card.pdf` (appearance only), `evidence/ID.svg` per crop and
/// `bundle.json` with every file's SHA-256.
///
/// # Errors
///
/// When the card cannot be drawn or a file cannot be written.
#[cfg(not(target_arch = "wasm32"))]
pub fn export_bundle(
    card: &WorkCard,
    validation: Option<&CardValidation>,
    documents: &[RenderDocument<'_>],
    output: &std::path::Path,
) -> Result<Bundle, String> {
    use crate::visual_spec::{ExportOptions, OutputFormat, export};
    let rendered = render_card(card, validation, documents)?;
    let io = |error: std::io::Error| format!("io: {error}");
    std::fs::create_dir_all(output.join("evidence")).map_err(io)?;
    let mut composition = rendered.composition.clone();
    composition.svg.clone_from(&rendered.svg);
    let report = export(
        &composition,
        output,
        &ExportOptions {
            formats: vec![OutputFormat::Svg, OutputFormat::Pdf],
            stem: "card".into(),
        },
    )
    .map_err(|error| format!("render: {error}"))?;
    let mut written: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut card_json = serde_json::to_vec_pretty(card).map_err(|error| error.to_string())?;
    card_json.push(b'\n');
    written.push(("card.json".into(), "card".into(), card_json));
    if let Some(validation) = validation {
        let mut json = serde_json::to_vec_pretty(validation).map_err(|error| error.to_string())?;
        json.push(b'\n');
        written.push(("validation.json".into(), "validation".into(), json));
    }
    for (id, svg) in &rendered.crops {
        let safe: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        written.push((
            format!("evidence/{safe}.svg"),
            "crop".into(),
            svg.as_bytes().to_vec(),
        ));
    }
    for (path, _, bytes) in &written {
        std::fs::write(output.join(path), bytes).map_err(io)?;
    }
    let mut files: Vec<BundleFile> = written
        .iter()
        .map(|(path, role, bytes)| BundleFile {
            path: path.clone(),
            sha256: crate::sdk::manifest::sha256_hex(bytes),
            role: role.clone(),
        })
        .collect();
    for (path, role) in [
        ("card.svg", "svg"),
        ("card.pdf", "pdf"),
        ("card.sidecar.json", "sidecar"),
    ] {
        if let Ok(bytes) = std::fs::read(output.join(path)) {
            files.push(BundleFile {
                path: path.into(),
                sha256: crate::sdk::manifest::sha256_hex(&bytes),
                role: role.into(),
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut formats = BTreeMap::new();
    formats.insert(
        "json".to_string(),
        "the record: everything the card says".to_string(),
    );
    for output_report in &report.outputs {
        let name = output_report.format.extension().to_string();
        let keeps = if name == "svg" {
            "a drawing of the card with its JSON in metadata; without that metadata no task is read back"
        } else {
            "the appearance only; no task is read back from it"
        };
        formats.insert(name, keeps.to_string());
    }
    let bundle = Bundle {
        kind: BUNDLE_KIND.into(),
        card_id: card.card_id.clone(),
        revision: card.revision,
        card_digest: card.digest(),
        files,
        crops: rendered.crops.keys().cloned().collect(),
        not_drawn: rendered.not_drawn.clone(),
        findings: rendered.findings.clone(),
        formats,
    };
    let mut json = serde_json::to_vec_pretty(&bundle).map_err(|error| error.to_string())?;
    json.push(b'\n');
    std::fs::write(output.join("bundle.json"), json).map_err(io)?;
    Ok(bundle)
}

/// Reads a bundle back: every file's hash checked, the card parsed and
/// matched to its digest, and the card in the SVG compared with the JSON.
///
/// # Errors
///
/// When a file is missing or changed, or the SVG and the JSON disagree.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_bundle(folder: &std::path::Path) -> Result<(WorkCard, Bundle), String> {
    let read = |path: &str| {
        std::fs::read(folder.join(path)).map_err(|error| format!("io: {path}: {error}"))
    };
    let bundle: Bundle = serde_json::from_slice(&read("bundle.json")?)
        .map_err(|error| format!("invalid_bundle: {error}"))?;
    if bundle.kind != BUNDLE_KIND {
        return Err(format!("invalid_bundle: kind is {:?}", bundle.kind));
    }
    for file in &bundle.files {
        if file.path.contains("..") || file.path.starts_with('/') {
            return Err(format!("invalid_bundle: {} leaves the folder", file.path));
        }
        let bytes = read(&file.path)?;
        if crate::sdk::manifest::sha256_hex(&bytes) != file.sha256 {
            return Err(format!(
                "changed: {} is not the file the bundle recorded",
                file.path
            ));
        }
    }
    let card: WorkCard = serde_json::from_slice(&read("card.json")?)
        .map_err(|error| format!("invalid_card: {error}"))?;
    if card.digest() != bundle.card_digest {
        return Err("changed: card.json does not match the bundle's digest".into());
    }
    let svg = String::from_utf8(read("card.svg")?).map_err(|_| "invalid_svg: not UTF-8")?;
    let drawn = card_from_svg(&svg)?;
    if drawn != card {
        return Err("changed: the card drawn in card.svg is not card.json".into());
    }
    Ok((card, bundle))
}

#[cfg(test)]
mod number_tests {
    use super::number;

    #[test]
    fn evidence_numbers_keep_two_decimals_and_stay_readable_svg() {
        assert_eq!(number(12.345), "12.35");
        assert_eq!(number(2.5), "2.5");
        assert_eq!(number(3.0), "3");
        assert_eq!(number(-0.001), "0");
        // An exact half rounds away from zero, as in the page's own SVG.
        assert_eq!(number(92.625), "92.63");
        // So does a value a rounding error below a half (was `102.47`).
        assert_eq!(number(102.475), "102.48");
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(f64::INFINITY), "0");
        assert_eq!(number(f64::NEG_INFINITY), "0");
    }
}
