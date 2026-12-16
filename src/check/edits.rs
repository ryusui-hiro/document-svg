//! Comparing two versions of an SVG element by element, matched by id: what
//! was added, removed or changed, and links left pointing at ids that are
//! gone.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use super::{CheckReport, push_issue, tree};
use crate::prompt::attribute;

/// What an edit changed, element by element, matched by id.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct EditReport {
    /// Ids in the new SVG that were not in the old one.
    pub added: Vec<String>,
    /// Ids in the old SVG that are gone.
    pub removed: Vec<String>,
    /// Ids whose element, attributes, own text or parts without an id
    /// changed, with what changed: attribute names, `text`, `element` or
    /// `content`. Changes outside every element with an id are charged to
    /// `(document)`.
    pub changed: Vec<(String, Vec<String>)>,
    /// Elements with an id that are exactly as they were.
    pub unchanged: usize,
    /// Ids used by more than one element in the new SVG: only the first is
    /// compared, and links to the id are ambiguous.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub duplicates: Vec<String>,
    /// Why the comparison cannot be trusted: a file that does not parse as
    /// one SVG root, or an id used twice in either file. When set, empty
    /// edit lists are not a pass, and nothing is approved against `allow`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison_issue: Option<String>,
}

/// The id that stands for everything outside the elements with an id.
pub const DOCUMENT: &str = "(document)";

/// An element with an id: its name, its other attributes, its own text, and
/// the elements without an id inside it, written out.
#[derive(Default)]
struct IdElement {
    element: String,
    attributes: Vec<(String, String)>,
    text: String,
    // Direct text runs paired with offsets into the anonymous markup. This
    // preserves where each run appeared without folding in named children.
    text_runs: Vec<(usize, String)>,
    content: String,
}

fn sorted_attributes(
    element: &quick_xml::events::BytesStart<'_>,
    skip_id: bool,
) -> Vec<(String, String)> {
    let mut attributes: Vec<(String, String)> = element
        .attributes()
        .with_checks(false)
        .flatten()
        .filter(|attr| !skip_id || attr.key.as_ref() != b"id")
        .map(|attr| {
            let raw = String::from_utf8_lossy(&attr.value).into_owned();
            let value = quick_xml::escape::unescape(&raw)
                .map(|v| v.into_owned())
                .unwrap_or(raw);
            (
                String::from_utf8_lossy(attr.key.as_ref()).into_owned(),
                value.trim().to_string(),
            )
        })
        .collect();
    attributes.sort();
    attributes
}

/// Every element with an id, by id, in document order, and the ids used
/// more than once. A file that is not one well-formed SVG root is an error,
/// rather than a comparison of the prefix that happened to parse.
type ElementsById = (Vec<(String, IdElement)>, Vec<String>);

fn elements_by_id(svg: &str) -> std::result::Result<ElementsById, String> {
    let mut reader = Reader::from_str(svg);
    let mut has_root = false;
    let mut found: Vec<(String, IdElement)> = vec![(DOCUMENT.to_string(), IdElement::default())];
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut duplicates = Vec::new();
    // For each open element: the entry its content belongs to, and whether
    // it is that entry's own element.
    let mut open: Vec<(usize, bool, String)> = Vec::new();
    let owner = |open: &Vec<(usize, bool, String)>| open.last().map_or(0, |o| o.0);
    let push_text =
        |found: &mut Vec<(String, IdElement)>, open: &Vec<(usize, bool, String)>, text: &str| {
            let entry = owner(open);
            if open.last().is_some_and(|o| o.1) {
                let element = &mut found[entry].1;
                let offset = element.content.len();
                if let Some((pos, run)) = element.text_runs.last_mut()
                    && *pos == offset
                {
                    run.push_str(text);
                } else {
                    element.text_runs.push((offset, text.to_owned()));
                }
            } else {
                found[entry].1.content.push_str(text.trim());
            }
        };
    loop {
        match reader.read_event() {
            Ok(event @ (Event::Start(_) | Event::Empty(_))) => {
                let (element, empty) = match &event {
                    Event::Start(element) => (element, false),
                    Event::Empty(element) => (element, true),
                    _ => unreachable!(),
                };
                let name = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
                if open.is_empty() {
                    if has_root || name != "svg" {
                        return Err("expected exactly one SVG root".into());
                    }
                    has_root = true;
                }
                let id = attribute(element, b"id")
                    .map(|id| {
                        quick_xml::escape::unescape(&id)
                            .map(|id| id.into_owned())
                            .unwrap_or(id)
                    })
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty());
                match id {
                    Some(id) if !index.contains_key(&id) => {
                        found.push((
                            id.clone(),
                            IdElement {
                                element: name.clone(),
                                attributes: sorted_attributes(element, true),
                                ..IdElement::default()
                            },
                        ));
                        index.insert(id, found.len() - 1);
                        if !empty {
                            open.push((found.len() - 1, true, name));
                        }
                    }
                    other => {
                        if let Some(id) = other
                            && !duplicates.contains(&id)
                        {
                            duplicates.push(id);
                        }
                        let entry = owner(&open);
                        let attributes = sorted_attributes(element, false)
                            .into_iter()
                            .map(|(k, v)| format!(" {k}={v:?}"))
                            .collect::<String>();
                        found[entry]
                            .1
                            .content
                            .push_str(&format!("<{name}{attributes}>"));
                        if empty {
                            found[entry].1.content.push_str(&format!("</{name}>"));
                        } else {
                            open.push((entry, false, name));
                        }
                    }
                }
            }
            Ok(Event::Text(text)) => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                if open.is_empty() && !raw.trim().is_empty() {
                    return Err("non-whitespace text outside the SVG root".into());
                }
                push_text(&mut found, &open, &raw);
            }
            Ok(Event::GeneralRef(name)) => {
                let raw = format!("&{};", String::from_utf8_lossy(&name));
                let resolved = quick_xml::escape::unescape(&raw)
                    .map(|v| v.into_owned())
                    .unwrap_or(raw);
                push_text(&mut found, &open, &resolved);
            }
            Ok(Event::CData(text)) => {
                let raw = String::from_utf8_lossy(&text).into_owned();
                push_text(&mut found, &open, &raw);
            }
            Ok(Event::End(_)) => match open.pop() {
                Some((entry, false, name)) => {
                    found[entry].1.content.push_str(&format!("</{name}>"));
                }
                Some(_) => {}
                None => return Err("unmatched closing tag".into()),
            },
            Ok(Event::Eof) => break,
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
    }
    if !has_root || !open.is_empty() {
        return Err("missing or unclosed SVG root".into());
    }
    for (_, entry) in &mut found {
        let normalize = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let direct_text: String = entry
            .text_runs
            .iter()
            .map(|(_, text)| text.as_str())
            .collect();
        entry.text = normalize(&direct_text);
        entry.text_runs.retain_mut(|(_, run)| {
            *run = normalize(run);
            !run.is_empty()
        });
    }
    Ok((found, duplicates))
}

/// What changed between `before` and `after`, matched by id. A change to an
/// element without an id is charged to the nearest element around it that
/// has one, or to [`DOCUMENT`]: name the parts a model may change, as
/// Chat2SVG (arXiv:2411.16602) has a model name the ids it edited, so that
/// everything else can be held to "unchanged".
///
/// This is a source comparison, not a rendered guarantee: inherited
/// resources and the paint order of named siblings can still change the
/// picture. A file that does not parse leaves the comparison undone, and an
/// id used twice in either file leaves it ambiguous; both are reported in
/// [`EditReport::comparison_issue`].
pub fn compare_edits(before: &str, after: &str) -> EditReport {
    let parsed = (
        elements_by_id(before).map_err(|error| format!("Before SVG: {error}")),
        elements_by_id(after).map_err(|error| format!("After SVG: {error}")),
    );
    let ((old, old_duplicates), (new, duplicates)) = match parsed {
        (Ok(old), Ok(new)) => (old, new),
        (Err(error), _) | (_, Err(error)) => {
            return EditReport {
                comparison_issue: Some(error),
                ..EditReport::default()
            };
        }
    };
    let comparison_issue = old_duplicates
        .first()
        .map(|id| format!("Before SVG: duplicate ID {id:?}"))
        .or_else(|| {
            duplicates
                .first()
                .map(|id| format!("After SVG: duplicate ID {id:?}"))
        });
    let old_index: std::collections::HashMap<&str, &IdElement> =
        old.iter().map(|(id, e)| (id.as_str(), e)).collect();
    let new_ids: std::collections::HashSet<&str> = new.iter().map(|(id, _)| id.as_str()).collect();
    let mut report = EditReport {
        duplicates,
        comparison_issue,
        ..EditReport::default()
    };
    for (id, element) in &new {
        let Some(previous) = old_index.get(id.as_str()) else {
            report.added.push(id.clone());
            continue;
        };
        let mut what = Vec::new();
        if previous.element != element.element {
            what.push("element".to_string());
        }
        let mut names: Vec<&String> = element
            .attributes
            .iter()
            .chain(&previous.attributes)
            .map(|(name, _)| name)
            .collect();
        names.sort();
        names.dedup();
        for name in names {
            let value = |list: &Vec<(String, String)>| {
                list.iter()
                    .find(|(other, _)| other == name)
                    .map(|(_, value)| value.clone())
            };
            if value(&element.attributes) != value(&previous.attributes) {
                what.push(name.clone());
            }
        }
        if previous.text != element.text {
            what.push("text".to_string());
        }
        if previous.content != element.content
            || (previous.text == element.text && previous.text_runs != element.text_runs)
        {
            what.push("content".to_string());
        }
        if what.is_empty() {
            if id != DOCUMENT {
                report.unchanged += 1;
            }
        } else {
            report.changed.push((id.clone(), what));
        }
    }
    for (id, _) in &old {
        if !new_ids.contains(id.as_str()) {
            report.removed.push(id.clone());
        }
    }
    report
}

/// A `<use>` that names an id not in the file, or that leads back to
/// itself, draws nothing.
pub(super) fn report_broken_references(
    report: &mut CheckReport,
    elements: &tree::Tree,
    mut broken: Vec<(usize, tree::Broken)>,
) {
    // A use inside others may be reached more than once.
    broken.sort_by_key(|(index, _)| *index);
    broken.dedup_by_key(|(index, _)| *index);
    for (index, problem) in broken {
        let (href, why) = match problem {
            tree::Broken::Missing(href) => (href, "is not in the file"),
            tree::Broken::Circular(href) => (href, "leads back to itself"),
        };
        let message = format!("a <use> refers to {href}, which {why}, so it draws nothing");
        let subject = attribute(&elements.nodes[index].element, b"id").or(Some(href));
        push_issue(report, "broken-reference", message, subject);
    }
}
