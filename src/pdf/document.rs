//! Facts read from the document and its pages before drawing: inherited page
//! boxes, `/UserUnit`, resources and the page matrix, the optional content
//! groups the default configuration hides, geospatial viewports, and whether
//! the file carries embedded files, scripts, signatures or an XFA form.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::number;
use crate::error::Result;
use crate::ir::Matrix;

/// The optional content groups a document's default configuration hides.
///
/// Per PDF 32000-1:2008 8.11.4.3, `/OCProperties /D /BaseState` (default
/// `/ON`) sets every group's starting state, and `/ON`/`/OFF` name the
/// exceptions to it -- so under the (overwhelmingly common) default
/// `BaseState`, only `/OFF` matters, while a `BaseState` of `/OFF` hides
/// every group except those `/ON` names.
pub(super) fn hidden_optional_content_groups(document: &Document) -> HashSet<ObjectId> {
    let Some(configuration) = document
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get_deref(b"OCProperties", document).ok())
        .and_then(|value| value.as_dict().ok())
        .and_then(|properties| properties.get_deref(b"D", document).ok())
        .and_then(|value| value.as_dict().ok())
    else {
        return HashSet::new();
    };
    // `/ON`, `/OFF` and the top-level `/OCGs` array are each just as likely
    // to be indirect references as inline arrays -- a non-dereferencing
    // `get` silently (via `.ok()`) treats a reference here as "absent"
    // rather than following it, which previously hid nothing at all on a
    // document whose `/OFF` array happens to be its own indirect object.
    let object_ids = |key: &[u8]| -> HashSet<ObjectId> {
        configuration
            .get_deref(key, document)
            .and_then(Object::as_array)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_reference().ok())
            .collect()
    };
    let all_off = configuration
        .get(b"BaseState")
        .and_then(Object::as_name)
        .ok()
        == Some(b"OFF");
    if all_off {
        let all_groups = document
            .catalog()
            .ok()
            .and_then(|catalog| catalog.get_deref(b"OCProperties", document).ok())
            .and_then(|value| value.as_dict().ok())
            .and_then(|properties| {
                properties
                    .get_deref(b"OCGs", document)
                    .and_then(Object::as_array)
                    .ok()
            })
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_reference().ok())
            .collect::<HashSet<_>>();
        let visible = object_ids(b"ON");
        all_groups.difference(&visible).copied().collect()
    } else {
        object_ids(b"OFF")
    }
}

/// The part of the page a viewer shows: the CropBox clipped to the MediaBox
/// (PDF 32000-1:2008 14.11.2), both normalised so their corners may be given
/// in any order. A CropBox that misses the MediaBox altogether is ignored,
/// as PDF viewers do, rather than producing an empty page.
pub(super) fn visible_page_box(
    media_box: Option<[f64; 4]>,
    crop_box: Option<[f64; 4]>,
) -> [f64; 4] {
    fn normalised([x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
        [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
    }
    let media_box = media_box.map(normalised);
    let crop_box = crop_box.map(normalised);
    match (media_box, crop_box) {
        (Some(media), Some(crop)) => {
            let clipped = [
                crop[0].max(media[0]),
                crop[1].max(media[1]),
                crop[2].min(media[2]),
                crop[3].min(media[3]),
            ];
            if clipped[2] > clipped[0] && clipped[3] > clipped[1] {
                clipped
            } else {
                media
            }
        }
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => [0.0, 0.0, 612.0, 792.0],
    }
}

pub(super) fn inherited_page_array(
    document: &Document,
    mut page_id: ObjectId,
    key: &[u8],
) -> Option<[f64; 4]> {
    for _ in 0..64 {
        let page = document.get_dictionary(page_id).ok()?;
        if let Ok(array) = page.get_deref(key, document).and_then(Object::as_array) {
            // Entries may be indirect references to numbers, which poppler
            // and pdf.js follow; skipping them left a short array and the
            // page fell back to a default size.
            let values = array
                .iter()
                .filter_map(|object| {
                    number(Some(object)).or_else(|| {
                        document
                            .dereference(object)
                            .ok()
                            .and_then(|(_, value)| number(Some(value)))
                    })
                })
                .collect::<Vec<_>>();
            if values.len() >= 4 {
                return Some([values[0], values[1], values[2], values[3]]);
            }
        }
        page_id = page.get(b"Parent").and_then(Object::as_reference).ok()?;
    }
    None
}

pub(super) fn inherited_page_number(
    document: &Document,
    mut page_id: ObjectId,
    key: &[u8],
) -> Option<f64> {
    for _ in 0..64 {
        let page = document.get_dictionary(page_id).ok()?;
        if let Ok(value) = page.get_deref(key, document)
            && let Some(number) = number(Some(value))
        {
            return Some(number);
        }
        page_id = page.get(b"Parent").and_then(Object::as_reference).ok()?;
    }
    None
}

/// Only inspect the page-local viewport declaration, not map data or CRS strings.
/// A page may contain several inset maps; one warning covers all of them.
pub(super) fn has_geospatial_viewport(document: &Document, page_id: ObjectId) -> bool {
    let Ok(viewports) = document
        .get_dictionary(page_id)
        .and_then(|page| page.get_deref(b"VP", document))
        .and_then(Object::as_array)
    else {
        return false;
    };
    const MAX_VIEWPORTS_TO_INSPECT: usize = 4096;
    viewports
        .iter()
        .take(MAX_VIEWPORTS_TO_INSPECT)
        .any(|entry| {
            document
                .dereference(entry)
                .and_then(|(_, viewport)| viewport.as_dict())
                .and_then(|viewport| viewport.get_deref(b"Measure", document))
                .and_then(Object::as_dict)
                .and_then(|measure| measure.get_deref(b"Subtype", document))
                .and_then(Object::as_name)
                .is_ok_and(|name| name == b"GEO")
        })
}

/// The page's /UserUnit, with a warning when it is unusable. PDF viewers
/// draw a page whose UserUnit is missing its value, zero, negative or not a
/// number at the default of 1, so it does not fail the page.
pub(super) fn page_user_unit(
    document: &Document,
    page_id: ObjectId,
) -> Result<(f64, Option<String>)> {
    let page = document.get_dictionary(page_id)?;
    let Ok(value) = page.get(b"UserUnit") else {
        return Ok((1.0, None));
    };
    let value = document
        .dereference(value)
        .ok()
        .and_then(|(_, value)| number(Some(value)));
    match value {
        Some(value) if value.is_finite() && value > 0.0 && value <= 75_000.0 => Ok((value, None)),
        Some(value) => Ok((
            1.0,
            Some(format!(
                "PDF page UserUnit {value} is outside the supported positive range; the page was drawn at UserUnit 1"
            )),
        )),
        None => Ok((
            1.0,
            Some("PDF page UserUnit is not numeric; the page was drawn at UserUnit 1".into()),
        )),
    }
}

pub(super) fn page_resource_dicts(
    document: &Document,
    mut page_id: ObjectId,
) -> impl Iterator<Item = &Dictionary> {
    let mut result = Vec::new();
    for _ in 0..64 {
        let Ok(page) = document.get_dictionary(page_id) else {
            break;
        };
        if let Ok(resources) = page
            .get_deref(b"Resources", document)
            .and_then(Object::as_dict)
        {
            result.push(resources);
        }
        let Ok(parent) = page.get(b"Parent").and_then(Object::as_reference) else {
            break;
        };
        page_id = parent;
    }
    result.into_iter()
}

pub(super) fn page_matrix(bounds: [f64; 4], rotation: i32) -> Matrix {
    let [left, bottom, right, top] = bounds;
    match rotation {
        90 => [0.0, 1.0, 1.0, 0.0, -bottom, -left],
        180 => [-1.0, 0.0, 0.0, 1.0, right, -bottom],
        270 => [0.0, -1.0, -1.0, 0.0, top, right],
        _ => [1.0, 0.0, 0.0, -1.0, -left, top],
    }
}

/// Check document-level associations and the EmbeddedFiles name tree.
/// A file specification can point outside the PDF. Require an actual
/// embedded stream, but never decode it or expose a filename or payload.
pub(super) fn has_catalog_embedded_file(document: &Document) -> bool {
    const LIMIT: usize = 4096;
    let Ok(catalog) = document.catalog() else {
        return false;
    };
    let embedded = |entry: &Object| {
        let Ok(files) = document
            .dereference(entry)
            .and_then(|(_, object)| object.as_dict())
            .and_then(|spec| spec.get_deref(b"EF", document))
            .and_then(Object::as_dict)
        else {
            return false;
        };
        [b"F".as_slice(), b"UF", b"DOS", b"Mac", b"Unix"]
            .iter()
            .any(|key| {
                let Ok(Object::Stream(stream)) = files.get_deref(key, document) else {
                    return false;
                };
                !stream.dict.has(b"Type")
                    || stream
                        .dict
                        .get_deref(b"Type", document)
                        .and_then(Object::as_name)
                        .is_ok_and(|name| name == b"EmbeddedFile")
            })
    };
    if let Ok(Object::Array(associated)) = catalog.get_deref(b"AF", document)
        && associated.iter().take(LIMIT).any(embedded)
    {
        return true;
    }

    let Ok(root) = catalog
        .get_deref(b"Names", document)
        .and_then(Object::as_dict)
        .and_then(|names| names.get(b"EmbeddedFiles"))
    else {
        return false;
    };
    // Bound both queued nodes and the total number of name/value pairs.
    // A repeated leaf or a cycle cannot cause unbounded work.
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    let mut nodes_left = LIMIT - 1;
    let mut pairs_left = LIMIT;
    while let Some(object) = stack.pop() {
        let Ok((id, Object::Dictionary(node))) = document.dereference(object) else {
            continue;
        };
        if id.is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        if let Ok(Object::Array(names)) = node.get_deref(b"Names", document) {
            for pair in names.chunks_exact(2).take(pairs_left) {
                pairs_left -= 1;
                if matches!(document.dereference(&pair[0]), Ok((_, Object::String(..))))
                    && embedded(&pair[1])
                {
                    return true;
                }
            }
            if pairs_left == 0 {
                break;
            }
        }
        if let Ok(Object::Array(kids)) = node.get_deref(b"Kids", document) {
            let n = kids.len().min(nodes_left);
            stack.extend(kids[..n].iter().rev());
            nodes_left -= n;
        }
    }
    false
}

/// Whether opening the document in a viewer would run a script or start a
/// program: document-level JavaScript, or an action on opening, closing,
/// saving or printing. Going to a page on opening is not one of them. The
/// actions are only recognised, never followed.
pub(super) fn has_document_script(document: &Document) -> bool {
    const LIMIT: usize = 64;
    let runs = |object: &Object| {
        let mut current = Some(object);
        for _ in 0..LIMIT {
            let Some(action) = current
                .and_then(|object| document.dereference(object).ok())
                .and_then(|(_, object)| object.as_dict().ok())
            else {
                return false;
            };
            if action
                .get_deref(b"S", document)
                .and_then(Object::as_name)
                .is_ok_and(|kind| kind == b"JavaScript" || kind == b"Launch")
            {
                return true;
            }
            current = action.get(b"Next").ok();
        }
        false
    };
    let Ok(catalog) = document.catalog() else {
        return false;
    };
    catalog.get(b"OpenAction").is_ok_and(runs)
        || catalog
            .get_deref(b"AA", document)
            .and_then(Object::as_dict)
            .is_ok_and(|actions| actions.iter().take(LIMIT).any(|(_, action)| runs(action)))
        || catalog
            .get_deref(b"Names", document)
            .and_then(Object::as_dict)
            .and_then(|names| names.get_deref(b"JavaScript", document))
            .and_then(Object::as_dict)
            .is_ok_and(|tree| tree.has(b"Names") || tree.has(b"Kids"))
}

/// Observe populated signature values, not the appearance of a seal. Only
/// visit reachable form fields (including invisible ones), never old revisions
/// or detached objects. This is not a check of the byte ranges or the signer.
pub(super) fn has_signature_data(document: &Document) -> bool {
    const LIMIT: usize = 4096;
    let Ok(fields) = document
        .catalog()
        .and_then(|catalog| catalog.get_deref(b"AcroForm", document))
        .and_then(Object::as_dict)
        .and_then(|form| form.get_deref(b"Fields", document))
        .and_then(Object::as_array)
    else {
        return false;
    };
    let n = fields.len().min(LIMIT);
    let mut stack: Vec<_> = fields[..n]
        .iter()
        .rev()
        .map(|field| (field, false))
        .collect();
    let mut left = LIMIT - n;
    let mut seen = HashSet::new();
    while let Some((object, inherited)) = stack.pop() {
        let Ok((id, Object::Dictionary(field))) = document.dereference(object) else {
            continue;
        };
        if id.is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        let is_signature = if field.has(b"FT") {
            field
                .get_deref(b"FT", document)
                .and_then(Object::as_name)
                .is_ok_and(|name| name == b"Sig")
        } else {
            inherited
        };
        if is_signature
            && let Ok(value) = field.get_deref(b"V", document).and_then(Object::as_dict)
            && let Ok(Object::Array(ranges)) = value.get_deref(b"ByteRange", document)
            && ranges.len() >= 4
            && let Ok(Object::String(bytes, _)) = value.get_deref(b"Contents", document)
            // Ignore empty and zero-filled signing placeholders without
            // scanning arbitrary payloads or exposing them in the warning.
            && bytes.iter().take(64).any(|&byte| byte != 0)
        {
            return true;
        }
        if let Ok(Object::Array(kids)) = field.get_deref(b"Kids", document) {
            let n = kids.len().min(left);
            stack.extend(kids[..n].iter().rev().map(|child| (child, is_signature)));
            left -= n;
        }
    }
    false
}

/// XFA may be the only representation of the form, or it may accompany
/// usable static pages. Inspect the container only, never its XML packets.
pub(super) fn has_xfa_form(document: &Document) -> bool {
    let xfa = document
        .catalog()
        .and_then(|catalog| catalog.get_deref(b"AcroForm", document))
        .and_then(Object::as_dict)
        .and_then(|form| form.get_deref(b"XFA", document));
    match xfa {
        Ok(Object::Stream(_)) => true,
        Ok(Object::Array(packets)) => !packets.is_empty(),
        _ => false,
    }
}
