//! Loading a PDF and recovering damaged ones: rebuilding a cross-reference
//! table that does not parse, repairing stream lengths that are wrong,
//! undoing identity crypt filters, and reading the encryption dictionary.
//! The original bytes are never rewritten in place; repairs are appended.

use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::is_pdf_delimiter;
use super::owner_password::user_password_from_owners;
use super::salvage::{add_missing_objects, has_references, salvage};
#[cfg(test)]
use crate::convert::read_limited_file;
use crate::error::{Error, Result};

/// Largest number of indirect objects considered while rebuilding a damaged
/// cross-reference table.
const MAX_RECOVERED_OBJECTS: usize = 500_000;

/// Load a PDF, rebuilding its cross-reference table if the file as written
/// cannot be parsed.
///
/// Producers that emit 19-byte cross-reference entries, or that leave a stale
/// `startxref` behind, write files every mainstream viewer still opens. Rather
/// than reject them, scan the byte stream for the indirect objects that are
/// actually there and append a conforming cross-reference section describing
/// them. The original bytes are never rewritten in place, so object offsets
/// recorded elsewhere in the file stay valid.
#[cfg(test)]
pub(super) fn load_document(
    path: &Path,
    max_stream_bytes: u64,
    max_input_bytes: u64,
) -> Result<(Document, Vec<String>)> {
    let bytes = read_limited_file(path, max_input_bytes, "PDF input")?;
    load_document_bytes(&bytes, "", max_stream_bytes, max_input_bytes)
}

/// Loads a PDF with the password the caller gives, which is empty for a file
/// that opens without one.
pub(super) fn load_document_bytes(
    bytes: &[u8],
    password: &str,
    max_stream_bytes: u64,
    max_input_bytes: u64,
) -> Result<(Document, Vec<String>)> {
    let mut loaded = load_repaired(bytes, password, max_stream_bytes, max_input_bytes);
    let users = loaded
        .as_ref()
        .ok()
        .and_then(|(document, _)| users_password(bytes, document, password));
    if let Some(users) = &users {
        loaded = load_repaired(bytes, users, max_stream_bytes, max_input_bytes);
    }
    let password = users.as_deref().unwrap_or(password);
    let unreadable = match &loaded {
        Ok((document, _)) => {
            document.get_pages().is_empty()
                || document.was_encrypted()
                    && encryption_dictionary(bytes, document)
                        .is_some_and(|dictionary| has_references(&dictionary))
        }
        Err(Error::LimitExceeded(_)) => false,
        Err(_) => true,
    };
    let salvaged = unreadable
        .then(|| {
            let limit = usize::try_from(max_stream_bytes).unwrap_or(usize::MAX);
            salvage(bytes, password, limit)
        })
        .flatten()
        .map(|document| {
            let note = "PDF structure is damaged; the document was put together from the objects found in the file";
            (document, vec![note.to_owned()])
        });
    let (mut document, warnings) = match salvaged {
        Some(salvaged) => salvaged,
        None => loaded?,
    };
    resolve_plain_references(&mut document);
    resolve_stream_filters(&mut document);
    Ok((document, warnings))
}

/// Put numbers, names and truth values, and short arrays of them, in place
/// of references to them. The standard allows a reference anywhere a value
/// may stand, and some writers use one for a width in the middle of an array
/// of them.
fn resolve_plain_references(document: &mut Document) {
    const LONGEST_ARRAY: usize = 64;
    let single = |object: &Object| {
        matches!(
            object,
            Object::Integer(_) | Object::Real(_) | Object::Name(_) | Object::Boolean(_)
        )
    };
    replace_references(document, single);
    replace_references(document, |object| {
        object.as_array().is_ok_and(|items| {
            items.len() <= LONGEST_ARRAY
                && items
                    .iter()
                    .all(|item| single(item) || matches!(item, Object::Reference(_)))
        })
    });
}

/// Put every object that `chosen` picks in place of the references to it.
fn replace_references(document: &mut Document, chosen: impl Fn(&Object) -> bool) {
    let plain = document
        .objects
        .iter()
        .filter(|(_, object)| chosen(object))
        .map(|(id, object)| (*id, object.clone()))
        .collect::<HashMap<_, _>>();
    if plain.is_empty() {
        return;
    }
    let mut waiting = document.objects.values_mut().collect::<Vec<_>>();
    while let Some(object) = waiting.pop() {
        match object {
            Object::Reference(id) => {
                if let Some(value) = plain.get(id) {
                    *object = value.clone();
                }
            }
            Object::Array(items) => waiting.extend(items),
            Object::Dictionary(dictionary) => {
                waiting.extend(dictionary.iter_mut().map(|(_, value)| value));
            }
            Object::Stream(stream) => {
                waiting.extend(stream.dict.iter_mut().map(|(_, value)| value));
            }
            _ => {}
        }
    }
}

/// Put the filters of streams and their parameters in place of references to
/// them. The standard allows references there, and lopdf does not follow
/// them: such a page came out blank.
fn resolve_stream_filters(document: &mut Document) {
    const KEYS: [&[u8]; 2] = [b"Filter", b"DecodeParms"];
    let refers = |object: &Object| match object {
        Object::Reference(_) => true,
        Object::Array(items) => items.iter().any(|item| item.as_reference().is_ok()),
        _ => false,
    };
    let follow = |object: &Object| {
        document
            .dereference(object)
            .map_or(Object::Null, |(_, value)| value.clone())
    };
    let mut resolved = Vec::new();
    for (id, object) in &document.objects {
        let Ok(stream) = object.as_stream() else {
            continue;
        };
        for key in KEYS {
            let Some(value) = stream.dict.get(key).ok().filter(|value| refers(value)) else {
                continue;
            };
            let value = match follow(value) {
                Object::Array(items) => Object::Array(items.iter().map(follow).collect()),
                value => value,
            };
            resolved.push((*id, key, value));
        }
    }
    for (id, key, value) in resolved {
        if let Some(Object::Stream(stream)) = document.objects.get_mut(&id) {
            if value.is_null() {
                stream.dict.remove(key);
            } else {
                stream.dict.set(key, value);
            }
        }
    }
}

fn load_repaired(
    bytes: &[u8],
    password: &str,
    max_stream_bytes: u64,
    max_input_bytes: u64,
) -> Result<(Document, Vec<String>)> {
    if bytes.len() as u64 > max_input_bytes {
        return Err(Error::LimitExceeded(format!(
            "PDF input exceeds maximum limit of {max_input_bytes} bytes"
        )));
    }
    let options = lopdf::LoadOptions {
        max_decompressed_size: usize::try_from(max_stream_bytes).ok(),
        password: (!password.is_empty()).then(|| password.to_owned()),
        ..Default::default()
    };
    let (mut document, warning, loaded_bytes) =
        load_with_cross_reference_recovery(bytes, &options)?;
    let mut warnings = warning.into_iter().collect::<Vec<_>>();
    let missing = missing_page_nodes(&document);
    if missing > 0 {
        warnings.push(format!(
            "PDF page tree names {missing} object{} that the file does not have; the pages are missing",
            if missing == 1 { "" } else { "s" }
        ));
    }
    if document.was_encrypted() {
        undo_identity_crypt_filters(bytes, &mut document, &options);
    }
    let loaded_bytes = loaded_bytes.as_deref().unwrap_or(bytes);
    resolve_stream_crypt_filters(loaded_bytes, &mut document);
    // Streams whose /Length does not reach `endstream` are dropped (or left
    // empty) by the parser. Viewers read such streams up to `endstream`
    // instead, so append corrected copies and load the file again.
    // Encrypted files keep their trailer's /Encrypt and /ID, which the
    // appended update would have to copy; leave them as the parser read them.
    if contains_pdf_name(loaded_bytes, b"Encrypt") {
        return Ok((document, warnings));
    }
    let repaired =
        repair_stream_lengths(loaded_bytes, &document).and_then(|(repaired_bytes, count)| {
            let repaired = Document::load_mem_with_options(&repaired_bytes, options).ok()?;
            Some((repaired, repaired_bytes, count))
        });
    let Some((mut repaired, repaired_bytes, count)) = repaired else {
        add_missing_objects(loaded_bytes, &mut document);
        return Ok((document, warnings));
    };
    add_missing_objects(&repaired_bytes, &mut repaired);
    let note = format!(
        "PDF has {count} stream{} whose /Length does not match its data; {} read up to endstream",
        if count == 1 { "" } else { "s" },
        if count == 1 { "it was" } else { "they were" },
    );
    warnings.push(note);
    Ok((repaired, warnings))
}

/// Load a PDF, rebuilding its cross-reference table when the file as
/// written cannot be parsed or its table points at the wrong bytes. Returns
/// the rebuilt bytes when they, rather than the input, were loaded.
fn load_with_cross_reference_recovery(
    bytes: &[u8],
    options: &lopdf::LoadOptions,
) -> Result<(Document, Option<String>, Option<Vec<u8>>)> {
    let error = match Document::load_mem_with_options(bytes, options.clone()) {
        Ok(document) => {
            // A cross-reference table can parse and still point at the wrong
            // bytes (offsets shifted by an editor, or zeroed). The file then
            // loads with its pages or their content missing; rebuild it the
            // same way as one whose table does not parse at all.
            if contains_pdf_name(bytes, b"Encrypt") || !pages_are_unreadable(&document) {
                return Ok((document, None, None));
            }
            let rebuilt = rebuild_cross_references(bytes).and_then(|rebuilt| {
                Document::load_mem_with_options(&rebuilt, options.clone())
                    .ok()
                    .filter(|document| !pages_are_unreadable(document))
                    .map(|document| (document, rebuilt))
            });
            return Ok(match rebuilt {
                Some((rebuilt, rebuilt_bytes)) => (
                    rebuilt,
                    Some(
                        "PDF cross-reference table points at objects that are not there; it was rebuilt by scanning the file for indirect objects"
                            .into(),
                    ),
                    Some(rebuilt_bytes),
                ),
                None => (document, None, None),
            });
        }
        Err(error) => error,
    };
    // A damaged file that also claims to be encrypted must not be silently
    // rebuilt without its /Encrypt dictionary.
    if contains_pdf_name(bytes, b"Encrypt") {
        return Err(error.into());
    }
    let Some(rebuilt) = rebuild_cross_references(bytes) else {
        return Err(error.into());
    };
    let warning = format!(
        "PDF cross-reference table could not be parsed ({error}); it was rebuilt by scanning the file for indirect objects"
    );
    let document = Document::load_mem_with_options(&rebuilt, options.clone()).map_err(|_| error)?;
    Ok((document, Some(warning), Some(rebuilt)))
}

/// Name of the crypt filter that reverses lopdf's stand-in RC4 pass.
const UNDO_CRYPT_FILTER: &[u8] = b"DocsvgUndoRC4";
/// Name of a crypt filter that leaves data as it is.
const KEEP_CRYPT_FILTER: &[u8] = b"DocsvgKeep";

/// Restore streams and strings that an encrypted file leaves unencrypted
/// through the Identity crypt filter.
///
/// ISO 32000-1 7.6.5 lets a version 4 or 5 security handler name `Identity`
/// (or omit /StmF or /StrF, which means the same) for data that is stored in
/// the clear, as Acrobat's "encrypt only attachments" option does. lopdf
/// looks the name up in /CF, does not find it, and falls back to RC4, so it
/// scrambles data that was never encrypted. RC4 is its own inverse: running
/// the same keystream over the data again gives back the original bytes.
fn undo_identity_crypt_filters(
    bytes: &[u8],
    document: &mut Document,
    options: &lopdf::LoadOptions,
) {
    let Some(dictionary) = encryption_dictionary(bytes, document) else {
        return;
    };
    let version = dictionary.get(b"V").and_then(Object::as_i64).unwrap_or(0);
    if !matches!(version, 4 | 5) {
        return;
    }
    let filters = dictionary
        .get(b"CF")
        .and_then(Object::as_dict)
        .ok()
        .cloned()
        .unwrap_or_default();
    // The crypt filters lopdf itself understands; any other name falls back
    // to RC4 inside lopdf.
    let known = |name: &[u8]| {
        filters
            .get(name)
            .and_then(Object::as_dict)
            .is_ok_and(|filter| {
                (filter.get(b"Type").is_err() || filter.has_type(b"CryptFilter"))
                    && match filter.get(b"CFM") {
                        Err(_) => true,
                        Ok(method) => method.as_name().is_ok_and(|method| {
                            matches!(method, b"V2" | b"AESV2" | b"AESV3" | b"Identity")
                        }),
                    }
            })
    };
    let identity = |key: &[u8]| {
        let name = dictionary
            .get(key)
            .and_then(Object::as_name)
            .unwrap_or(b"Identity");
        name == b"Identity" && !known(name)
    };
    let streams = identity(b"StmF");
    let strings = identity(b"StrF");
    if !streams && !strings {
        return;
    }
    let mut undo = dictionary.clone();
    let mut undo_filters = filters.clone();
    undo_filters.set(
        UNDO_CRYPT_FILTER,
        Object::Dictionary(Dictionary::from_iter([(
            "CFM",
            Object::Name(b"V2".to_vec()),
        )])),
    );
    undo_filters.set(KEEP_CRYPT_FILTER, Object::Dictionary(Dictionary::new()));
    undo.set("CF", Object::Dictionary(undo_filters));
    let pick = |broken: bool| {
        if broken {
            UNDO_CRYPT_FILTER
        } else {
            KEEP_CRYPT_FILTER
        }
    };
    undo.set("StmF", Object::Name(pick(streams).to_vec()));
    undo.set("StrF", Object::Name(pick(strings).to_vec()));
    let mut keyed = Document::with_version("1.7");
    let encrypt_id = keyed.add_object(Object::Dictionary(undo));
    keyed.trailer.set("Encrypt", Object::Reference(encrypt_id));
    if let Ok(id) = document.trailer.get(b"ID") {
        keyed.trailer.set("ID", id.clone());
    }
    let Ok(state) =
        lopdf::EncryptionState::decode(&keyed, options.password.as_deref().unwrap_or(""))
    else {
        return;
    };
    // Only objects read directly from the file went through the decryption
    // pass; objects unpacked from an object stream did not.
    let direct = document
        .reference_table
        .entries
        .iter()
        .filter_map(|(number, entry)| match *entry {
            lopdf::xref::XrefEntry::Normal { generation, .. } => Some((*number, generation)),
            _ => None,
        })
        .collect::<Vec<_>>();
    for id in direct {
        if let Some(object) = document.objects.get_mut(&id) {
            let _ = lopdf::encryption::decrypt_object(&state, id, object);
        }
    }
    if !streams {
        return;
    }
    // lopdf tried to unpack the scrambled object streams while loading and
    // emptied them when that failed. Read each one again from the file,
    // where it is stored in the clear, and unpack it.
    let containers = document
        .reference_table
        .entries
        .values()
        .filter_map(|entry| match entry {
            lopdf::xref::XrefEntry::Compressed { container, .. } => Some(*container),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut scan_budget = bytes.len().saturating_mul(4).max(1 << 20);
    for container in containers {
        let Some(&lopdf::xref::XrefEntry::Normal { offset, generation }) =
            document.reference_table.entries.get(&container)
        else {
            continue;
        };
        let id = (container, generation);
        let Some(Object::Stream(mut stream)) =
            measured_stream_object(bytes, offset as usize, id, &mut scan_budget)
                .and_then(|object| parse_standalone_object(&object))
        else {
            continue;
        };
        if !stream.dict.has_type(b"ObjStm") {
            continue;
        }
        let Ok(unpacked) =
            lopdf::ObjectStream::new_with_limit(&mut stream, options.max_decompressed_size)
        else {
            continue;
        };
        for (object_id, object) in unpacked.objects {
            let belongs_here = matches!(
                document.reference_table.entries.get(&object_id.0),
                Some(lopdf::xref::XrefEntry::Compressed { container: owner, .. }) if *owner == container
            );
            if belongs_here {
                document.objects.entry(object_id).or_insert(object);
            }
        }
    }
}

/// Remove the `/Crypt` filter from streams that name one, so their other
/// filters can decode them.
///
/// ISO 32000-1 7.4.10 lets a stream of an encrypted file choose its own
/// crypt filter with a leading `/Crypt` entry in /Filter, whose decode
/// parameters name it (`Identity`, data stored in the clear, when /Name is
/// absent). lopdf decrypts such a stream with the filter it names only when
/// /DecodeParms is a dictionary; with a parameter array, as a /Filter array
/// takes, it applies the document's default filter, and no stream naming
/// `/Crypt` decodes at all, because lopdf has no decoder for it -- so one
/// such form failed the whole document. A stream left in the clear by
/// Identity is read again from the file; then the entry is dropped.
fn resolve_stream_crypt_filters(bytes: &[u8], document: &mut Document) {
    let encrypted = document.was_encrypted();
    let candidates = document
        .objects
        .iter()
        .filter_map(|(id, object)| match object {
            Object::Stream(stream) => stream
                .filters()
                .ok()
                .filter(|filters| filters.contains(&&b"Crypt"[..]))
                .map(|_| *id),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut scan_budget = bytes.len().saturating_mul(4).max(1 << 20);
    for id in candidates {
        let Some(Object::Stream(stream)) = document.objects.get(&id) else {
            continue;
        };
        let filters = match stream.dict.get(b"Filter") {
            Ok(Object::Array(filters)) => filters.clone(),
            Ok(filter) => vec![filter.clone()],
            Err(_) => continue,
        };
        let Some(index) = filters
            .iter()
            .position(|filter| filter.as_name().is_ok_and(|name| name == b"Crypt"))
        else {
            continue;
        };
        let (parameters, parameters_are_array) = match stream.dict.get(b"DecodeParms") {
            Ok(Object::Array(parameters)) => (Some(parameters.clone()), true),
            Ok(parameters) => (Some(vec![parameters.clone()]), false),
            Err(_) => (None, false),
        };
        let crypt_name = parameters
            .as_ref()
            .and_then(|parameters| parameters.get(if parameters_are_array { index } else { 0 }))
            .and_then(|parameters| document.dereference(parameters).ok())
            .and_then(|(_, parameters)| parameters.as_dict().ok())
            .and_then(|parameters| parameters.get(b"Name").and_then(Object::as_name).ok())
            .unwrap_or(b"Identity")
            .to_vec();
        let reread = (encrypted && parameters_are_array && crypt_name == b"Identity")
            .then(|| match document.reference_table.entries.get(&id.0) {
                Some(&lopdf::xref::XrefEntry::Normal { offset, generation })
                    if generation == id.1 =>
                {
                    measured_stream_object(bytes, offset as usize, id, &mut scan_budget)
                        .and_then(|object| parse_standalone_object(&object))
                }
                _ => None,
            })
            .flatten();
        let Some(Object::Stream(stream)) = document.objects.get_mut(&id) else {
            continue;
        };
        if let Some(Object::Stream(raw)) = reread {
            stream.set_content(raw.content);
        }
        let mut filters = filters;
        filters.remove(index);
        match filters.len() {
            0 => {
                stream.dict.remove(b"Filter");
            }
            1 if !parameters_are_array => stream.dict.set("Filter", filters.remove(0)),
            _ => stream.dict.set("Filter", Object::Array(filters)),
        }
        match parameters {
            Some(mut parameters) if parameters_are_array => {
                if index < parameters.len() {
                    parameters.remove(index);
                }
                if parameters
                    .iter()
                    .all(|parameters| matches!(parameters, Object::Null))
                {
                    stream.dict.remove(b"DecodeParms");
                } else {
                    stream.dict.set("DecodeParms", Object::Array(parameters));
                }
            }
            Some(_) => {
                stream.dict.remove(b"DecodeParms");
            }
            None => {}
        }
    }
}

/// Parse one serialised indirect object (`N G obj ... endobj`) on its own,
/// by loading it as the only object of a one-object file.
fn parse_standalone_object(object: &[u8]) -> Option<Object> {
    let body = find(object, b"obj")? + 3;
    let end = object
        .windows(b"endobj".len())
        .rposition(|window| window == b"endobj")
        .filter(|end| *end >= body)?;
    let mut file = b"%PDF-1.7\n1 0 obj".to_vec();
    file.extend_from_slice(&object[body..end]);
    file.extend_from_slice(b"\nendobj\n");
    let xref = file.len();
    file.extend_from_slice(
        format!("xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    Document::load_mem(&file).ok()?.objects.remove(&(1, 0))
}

/// The user password of a file that was opened with its owner's, where the
/// file has to be read again with that one.
fn users_password(bytes: &[u8], document: &Document, password: &str) -> Option<String> {
    if password.is_empty() || !document.was_encrypted() {
        return None;
    }
    let mut keyed = Document::with_version("1.7");
    let dictionary = keyed.add_object(encryption_dictionary(bytes, document)?);
    keyed.trailer.set("Encrypt", Object::Reference(dictionary));
    if let Ok(id) = document.trailer.get(b"ID") {
        keyed
            .trailer
            .set("ID", document.dereference(id).ok()?.1.clone());
    }
    user_password_from_owners(&keyed, password)
}

/// Read the /Encrypt dictionary of an encrypted file that lopdf has already
/// decrypted (and so dropped the dictionary from its object table).
fn encryption_dictionary(bytes: &[u8], document: &Document) -> Option<Dictionary> {
    // The last `/Encrypt N G R` belongs to the newest trailer.
    let (number, generation) = bytes
        .windows(b"/Encrypt".len())
        .enumerate()
        .filter(|(_, window)| *window == b"/Encrypt")
        .filter_map(|(position, _)| parse_reference(&bytes[position + b"/Encrypt".len()..]))
        .next_back()?;
    let lopdf::xref::XrefEntry::Normal {
        offset,
        generation: stored,
    } = *document.reference_table.entries.get(&number)?
    else {
        return None;
    };
    if stored != generation {
        return None;
    }
    const MAX_ENCRYPT_DICTIONARY_BYTES: usize = 64 * 1024;
    let start = offset as usize;
    let rest = bytes.get(start..)?;
    let rest = &rest[..rest.len().min(MAX_ENCRYPT_DICTIONARY_BYTES)];
    let body = find(rest, b"obj")? + 3;
    let end = body + find(&rest[body..], b"endobj")? + b"endobj".len();
    match parse_standalone_object(&rest[..end])? {
        Object::Dictionary(dictionary) => Some(dictionary),
        _ => None,
    }
}

/// Parse an `N G R` reference at the start of `bytes`, after whitespace.
fn parse_reference(bytes: &[u8]) -> Option<(u32, u16)> {
    let mut cursor = 0;
    let next_integer = |cursor: &mut usize| -> Option<u64> {
        let start = *cursor
            + bytes[*cursor..]
                .iter()
                .take(16)
                .position(|byte| !byte.is_ascii_whitespace())?;
        let length = bytes[start..]
            .iter()
            .take(10)
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if length == 0 || start == *cursor {
            return None;
        }
        *cursor = start + length;
        std::str::from_utf8(&bytes[start..start + length])
            .ok()?
            .parse()
            .ok()
    };
    let number = u32::try_from(next_integer(&mut cursor)?).ok()?;
    let generation = u16::try_from(next_integer(&mut cursor)?).ok()?;
    let rest = &bytes[cursor..];
    let skip = rest
        .iter()
        .take(16)
        .position(|byte| !byte.is_ascii_whitespace())?;
    (skip > 0 && rest[skip] == b'R').then_some((number, generation))
}

/// Largest number of streams whose /Length is repaired in one file.
const MAX_REPAIRED_STREAMS: usize = 10_000;

/// Append, as an incremental update, a copy of every stream object whose
/// /Length does not reach its `endstream` keyword, with the length measured
/// from the data. Returns the new bytes and the number of streams repaired,
/// or `None` when nothing needs repairing.
///
/// The parser reads an object whose stream length overshoots or undershoots
/// `endstream` as the bare dictionary, or drops it, and leaves a stream empty when its /Length is a reference to
/// an object that is missing. Both are common in files written by hand or
/// edited with a text editor, and every mainstream viewer reads them.
fn repair_stream_lengths(bytes: &[u8], document: &Document) -> Option<(Vec<u8>, usize)> {
    let mut repairs = Vec::new();
    // Each repair scans forward for `endstream`; bound the total so a file
    // full of unterminated streams cannot make the scan quadratic.
    let mut scan_budget = bytes.len().saturating_mul(4).max(1 << 20);
    for (number, entry) in &document.reference_table.entries {
        let lopdf::xref::XrefEntry::Normal { offset, generation } = *entry else {
            continue;
        };
        let id = (*number, generation);
        let needs_repair = match document.objects.get(&id) {
            None => true,
            Some(Object::Stream(stream)) => {
                stream.content.is_empty() && stream.start_position.is_some()
            }
            // When the stream does not parse, the parser falls back to the
            // dictionary in front of it and ignores the data.
            Some(Object::Dictionary(dictionary)) => dictionary.has(b"Length"),
            Some(_) => false,
        };
        if !needs_repair {
            continue;
        }
        if scan_budget == 0 {
            break;
        }
        if let Some(object) = measured_stream_object(bytes, offset as usize, id, &mut scan_budget) {
            repairs.push((id, object));
            if repairs.len() > MAX_REPAIRED_STREAMS {
                return None;
            }
        }
    }
    if repairs.is_empty() {
        return None;
    }
    let previous = last_startxref(bytes)?;
    let root = document.trailer.get(b"Root").ok()?.as_reference().ok()?;
    let size = repairs
        .iter()
        .map(|((number, _), _)| number + 1)
        .chain(std::iter::once(document.reference_table.size))
        .max()?;
    let mut output = bytes.to_vec();
    if !output.ends_with(b"\n") {
        output.push(b'\n');
    }
    let mut offsets = Vec::with_capacity(repairs.len());
    for (id, object) in &repairs {
        offsets.push((*id, output.len()));
        output.extend_from_slice(object);
    }
    let xref_start = output.len();
    output.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    for ((number, generation), offset) in &offsets {
        output
            .extend_from_slice(format!("{number} 1\n{offset:010} {generation:05} n \n").as_bytes());
    }
    output.extend_from_slice(
        format!(
            "trailer\n<< /Size {size} /Root {} {} R /Prev {previous} >>\nstartxref\n{xref_start}\n%%EOF\n",
            root.0, root.1
        )
        .as_bytes(),
    );
    let count = repairs.len();
    Some((output, count))
}

/// Re-serialise the stream object whose header starts at `offset`, with a
/// direct /Length that matches the bytes between `stream` and the first
/// `endstream` (or `endobj`, when `endstream` is missing).
fn measured_stream_object(
    bytes: &[u8],
    offset: usize,
    id: ObjectId,
    scan_budget: &mut usize,
) -> Option<Vec<u8>> {
    let rest = bytes.get(offset..)?;
    let rest = &rest[..rest.len().min(*scan_budget)];
    let (number, generation, start) = parse_object_header(rest, find(rest, b"obj")?)?;
    if start != 0 || (number, generation) != id {
        return None;
    }
    let body = find(rest, b"obj")? + 3;
    // The dictionary ends at the `>>` that precedes the `stream` keyword.
    const MAX_STREAM_DICTIONARY_BYTES: usize = 1 << 20;
    let head = &rest[body..rest.len().min(body + MAX_STREAM_DICTIONARY_BYTES)];
    let keyword = body + find(head, b"stream")?;
    let dictionary_end = rest[..keyword]
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())?
        + 1;
    if !rest[..dictionary_end].ends_with(b">>") {
        return None;
    }
    // Nothing between the header and `stream` may close the object first.
    if find(&rest[body..keyword], b"endobj").is_some() {
        return None;
    }
    let mut data_start = keyword + b"stream".len();
    if rest[data_start..].starts_with(b"\r\n") {
        data_start += 2;
    } else if matches!(rest.get(data_start), Some(b'\n' | b'\r')) {
        data_start += 1;
    }
    let data = &rest[data_start..];
    // A file cut off inside the stream has neither keyword; stop at the
    // cross-reference section or end-of-file marker that follows instead
    // of reading them as stream data.
    // Each later marker is only searched for before the earliest one found
    // so far, so the scan costs a few passes over the stream, not the file.
    let mut end = data.len();
    // `endobj` comes first: it closes even an object whose `endstream` is
    // missing, so the search for the others stays inside this object.
    for marker in [&b"endobj"[..], b"endstream", b"\nxref", b"\rxref", b"%%EOF"] {
        if let Some(position) = find(&data[..end], marker) {
            end = position;
        }
    }
    let mut data_end = end;
    if data[..data_end].ends_with(b"\r\n") {
        data_end -= 2;
    } else if matches!(data[..data_end].last(), Some(b'\n' | b'\r')) {
        data_end -= 1;
    }
    let data = &data[..data_end];
    *scan_budget = scan_budget.saturating_sub(data_start + end);
    let mut object = Vec::with_capacity(dictionary_end + data.len() + 64);
    object.extend_from_slice(&rest[..dictionary_end - 2]);
    // A later key overrides an earlier one, so the measured length wins over
    // the one the producer wrote.
    object.extend_from_slice(format!(" /Length {} >>\nstream\n", data.len()).as_bytes());
    object.extend_from_slice(data);
    object.extend_from_slice(b"\nendstream\nendobj\n");
    Some(object)
}

/// Offset recorded by the last `startxref` keyword in the file.
fn last_startxref(bytes: &[u8]) -> Option<usize> {
    let position = bytes
        .windows(b"startxref".len())
        .rposition(|window| window == b"startxref")?;
    let digits = bytes[position + b"startxref".len()..]
        .iter()
        .skip_while(|byte| byte.is_ascii_whitespace())
        .take_while(|byte| byte.is_ascii_digit())
        .map(|byte| *byte as char)
        .collect::<String>();
    digits.parse().ok()
}

/// Whether a loaded document has no pages, or a page whose content stream
/// reference leads nowhere: the signs of a table with wrong offsets.
fn pages_are_unreadable(document: &Document) -> bool {
    let pages = document.get_pages();
    if pages.is_empty() || missing_page_nodes(document) > 0 {
        return true;
    }
    pages.values().any(|page_id| {
        let Ok(page) = document.get_dictionary(*page_id) else {
            return true;
        };
        let references = match page.get(b"Contents") {
            Ok(Object::Reference(id)) => vec![*id],
            Ok(Object::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_reference().ok())
                .collect(),
            _ => Vec::new(),
        };
        references
            .iter()
            .any(|id| document.get_object(*id).is_err())
    })
}

/// How many entries of the page tree name an object that is not there. The
/// pages under them are left out of [`Document::get_pages`].
fn missing_page_nodes(document: &Document) -> usize {
    let kids = |node: &Dictionary| -> Vec<ObjectId> {
        node.get(b"Kids")
            .and_then(|kids| document.dereference(kids))
            .ok()
            .and_then(|(_, kids)| kids.as_array().ok())
            .map(|kids| {
                kids.iter()
                    .filter_map(|kid| kid.as_reference().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let Some(root) = document
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"Pages").ok())
        .and_then(|pages| document.dereference(pages).ok())
        .and_then(|(_, pages)| pages.as_dict().ok())
    else {
        return 0;
    };
    let mut waiting = kids(root);
    let mut seen = std::collections::HashSet::new();
    let mut missing = 0;
    while let Some(id) = waiting.pop() {
        if !seen.insert(id) {
            continue;
        }
        match document.get_dictionary(id) {
            Ok(node) => waiting.extend(kids(node)),
            Err(_) => missing += 1,
        }
    }
    missing
}

/// Append a conforming cross-reference section describing every indirect
/// object found in `bytes`. Returns `None` when the scan finds no objects or
/// no document catalog to point the trailer at.
pub(super) fn rebuild_cross_references(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut offsets: HashMap<u32, (u16, usize)> = HashMap::new();
    let mut index = 0usize;
    while let Some(found) = find(&bytes[index..], b"obj") {
        let position = index + found;
        index = position + 3;
        // `obj` must be a standalone keyword, not the tail of another name.
        if bytes
            .get(position + 3)
            .is_some_and(|byte| !is_pdf_delimiter(*byte))
        {
            continue;
        }
        let Some((number, generation, start)) = parse_object_header(bytes, position) else {
            continue;
        };
        // A later definition of the same object wins, matching how an
        // incremental update overrides an earlier revision.
        if number == 0 || number as usize > MAX_RECOVERED_OBJECTS {
            return None;
        }
        offsets.insert(number, (generation, start));
        if offsets.len() > MAX_RECOVERED_OBJECTS {
            return None;
        }
    }
    let highest = *offsets.keys().max()?;
    let root = find_catalog(bytes, &offsets)?;
    let root_generation = offsets.get(&root)?.0;
    let size = highest.checked_add(1)?;

    let mut output = bytes.to_vec();
    if !output.ends_with(b"\n") {
        output.push(b'\n');
    }
    let xref_start = output.len();
    output.extend_from_slice(b"xref\n");
    output.extend_from_slice(format!("0 {size}\n").as_bytes());
    output.extend_from_slice(b"0000000000 65535 f \n");
    for number in 1..=highest {
        match offsets.get(&number) {
            Some((generation, offset)) => {
                output.extend_from_slice(format!("{offset:010} {generation:05} n \n").as_bytes())
            }
            None => output.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    output.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root {root} {root_generation} R >>\nstartxref\n{xref_start}\n%%EOF\n")
            .as_bytes(),
    );
    Some(output)
}

/// Read the `<number> <generation> obj` header that ends at `keyword`,
/// returning the object number and the offset the header starts at.
fn parse_object_header(bytes: &[u8], keyword: usize) -> Option<(u32, u16, usize)> {
    let mut cursor = skip_whitespace_back(bytes, keyword)?;
    // generation
    let generation_end = cursor;
    while cursor > 0 && bytes[cursor - 1].is_ascii_digit() {
        cursor -= 1;
    }
    if cursor == generation_end {
        return None;
    }
    let generation = std::str::from_utf8(&bytes[cursor..generation_end])
        .ok()?
        .parse::<u16>()
        .ok()?;
    let mut cursor = skip_whitespace_back(bytes, cursor)?;
    // object number
    let number_end = cursor;
    while cursor > 0 && bytes[cursor - 1].is_ascii_digit() {
        cursor -= 1;
    }
    if cursor == number_end {
        return None;
    }
    // The header must start a token, not continue one.
    if cursor > 0 && !is_pdf_delimiter(bytes[cursor - 1]) {
        return None;
    }
    let number = std::str::from_utf8(&bytes[cursor..number_end])
        .ok()?
        .parse::<u32>()
        .ok()?;
    Some((number, generation, cursor))
}

/// Step back over the whitespace that precedes `position`, returning the
/// position of the first non-whitespace byte, or `None` if there was none.
fn skip_whitespace_back(bytes: &[u8], position: usize) -> Option<usize> {
    let mut cursor = position;
    let start = cursor;
    while cursor > 0 && bytes[cursor - 1].is_ascii_whitespace() {
        cursor -= 1;
    }
    (cursor != start).then_some(cursor)
}

/// Find the object number of the document catalog.
fn find_catalog(bytes: &[u8], offsets: &HashMap<u32, (u16, usize)>) -> Option<u32> {
    // The object around a `/Catalog` name is the one with the greatest
    // offset before it, unless that one has ended: then the name is in an
    // earlier revision of an object, which `offsets` does not list. The last
    // catalog is the newest.
    let mut end = bytes.len();
    while let Some(marker) = rfind(&bytes[..end], b"/Catalog") {
        let around = offsets
            .iter()
            .filter(|(_, (_, offset))| *offset <= marker)
            .max_by_key(|(_, (_, offset))| *offset);
        if let Some((number, (_, offset))) = around
            && find(&bytes[*offset..marker], b"endobj").is_none()
        {
            return Some(*number);
        }
        end = marker;
    }
    // A catalog without its /Type is still named by the trailer's /Root
    // (the last one, as an incremental update's trailer comes last), which
    // PDF viewers fall back to.
    bytes
        .windows(b"/Root".len())
        .enumerate()
        .filter(|(_, window)| *window == b"/Root")
        .filter_map(|(position, _)| parse_reference(&bytes[position + b"/Root".len()..]))
        .map(|(number, _)| number)
        .rfind(|number| offsets.contains_key(number))
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(super) fn contains_pdf_name(bytes: &[u8], name: &[u8]) -> bool {
    // PDF names can use #xx escapes. A recovery guard must not lose an
    // encryption dictionary merely because its name uses that spelling.
    bytes.split(|byte| *byte == b'/').skip(1).any(|part| {
        let end = part
            .iter()
            .position(|byte| is_pdf_delimiter(*byte))
            .unwrap_or(part.len());
        let token = &part[..end];
        let mut index = 0;
        let mut matched = 0;
        while index < token.len() {
            let value = if token[index] == b'#' {
                let Some(pair) = token.get(index + 1..index + 3) else {
                    return false;
                };
                let Some(high) = char::from(pair[0]).to_digit(16) else {
                    return false;
                };
                let Some(low) = char::from(pair[1]).to_digit(16) else {
                    return false;
                };
                index += 3;
                (high * 16 + low) as u8
            } else {
                let byte = token[index];
                index += 1;
                byte
            };
            if name.get(matched) != Some(&value) {
                return false;
            }
            matched += 1;
        }
        matched == name.len()
    })
}
