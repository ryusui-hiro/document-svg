//! Reading a file whose structure is too damaged to follow: no usable
//! cross-reference table, trailer or header. Every indirect object that is
//! there is read on its own, and the document is put together from them.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::filters::decoded_content;
use super::syntax::{Syntax, Token};

/// Most objects read from one file.
const MAX_OBJECTS: usize = 500_000;
/// Most nodes of a page tree looked at.
const MAX_PAGE_NODES: usize = 100_000;

/// The document in `bytes`, or `None` when no page tree can be found.
pub(super) fn salvage(bytes: &[u8], password: &str, stream_limit: usize) -> Option<Document> {
    let mut document = Document::with_version("1.7");
    let mut trailers = Vec::new();
    let mut generations = HashMap::new();
    let mut position = 0;
    while let Some(found) = next_keyword(bytes, position) {
        match found {
            Keyword::Trailer(end) => {
                position = end;
                let mut syntax = Syntax::of_file(bytes, end);
                if let Some(Object::Dictionary(trailer)) = syntax.object() {
                    trailers.push(trailer);
                }
            }
            Keyword::Object(id, end) => {
                if document.objects.len() >= MAX_OBJECTS {
                    return None;
                }
                let (object, end) = read_object(bytes, end);
                position = end;
                if let Object::Stream(stream) = &object
                    && stream.dict.has_type(b"XRef")
                {
                    trailers.push(stream.dict.clone());
                    continue;
                }
                // A later version of an object replaces an earlier one,
                // whatever its generation says.
                if let Some(earlier) = generations.insert(id.0, id.1) {
                    document.objects.remove(&(id.0, earlier));
                }
                document.objects.insert(id, object);
            }
        }
    }
    // The newest trailer that says something wins.
    for trailer in trailers.iter().rev() {
        for key in [b"Root".as_slice(), b"Encrypt", b"ID", b"Info"] {
            if !document.trailer.has(key)
                && let Ok(value) = trailer.get(key)
            {
                document.trailer.set(key, value.clone());
            }
        }
    }
    document.max_id = document.objects.keys().map(|id| id.0).max().unwrap_or(0);
    if document.trailer.has(b"Encrypt") {
        decrypt(&mut document, password)?;
    }
    forget_generations(&mut document);
    unpack_object_streams(&mut document, stream_limit);
    find_catalog(&mut document)?;
    mend_page_tree(&mut document)?;
    Some(document)
}

enum Keyword {
    /// An object's number and where its value starts.
    Object(ObjectId, usize),
    /// Where the dictionary of a trailer starts.
    Trailer(usize),
}

/// The next `N G obj` or `trailer` at or after `start`.
fn next_keyword(bytes: &[u8], start: usize) -> Option<Keyword> {
    let mut position = start;
    while position < bytes.len() {
        let rest = &bytes[position..];
        if rest.starts_with(b"trailer") {
            return Some(Keyword::Trailer(position + 7));
        }
        if rest.starts_with(b"obj")
            && let Some((number, generation, header)) = parse_object_header(bytes, position)
            && header >= start
            && number > 0
        {
            return Some(Keyword::Object((number, generation), position + 3));
        }
        position += 1;
    }
    None
}

/// Reads `N G` in front of the `obj` at `keyword`: the numbers and where the
/// first begins. A generation too large to be one counts as 0.
fn parse_object_header(bytes: &[u8], keyword: usize) -> Option<(u32, u16, usize)> {
    let number_before = |end: usize| {
        let end = bytes[..end]
            .iter()
            .rposition(|byte| !byte.is_ascii_whitespace())?
            + 1;
        let start = bytes[..end]
            .iter()
            .rposition(|byte| !byte.is_ascii_digit())
            .map_or(0, |position| position + 1);
        let digits = std::str::from_utf8(&bytes[start..end]).ok()?;
        (start < end).then_some((digits, start))
    };
    let (generation, between) = number_before(keyword)?;
    let (number, start) = number_before(between)?;
    let apart = bytes[between - 1].is_ascii_whitespace();
    (apart).then_some((number.parse().ok()?, generation.parse().unwrap_or(0), start))
}

/// Undoes the encryption. An object that does not decrypt stays as it is.
fn decrypt(document: &mut Document, password: &str) -> Option<()> {
    let (_, dictionary) = document
        .dereference(document.trailer.get(b"Encrypt").ok()?)
        .ok()?;
    // lopdf follows no references inside this dictionary.
    let dictionary = without_references(document, dictionary, 0);
    if leaves_document_readable(&dictionary) {
        document.trailer.remove(b"Encrypt");
        return Some(());
    }
    let id = document.add_object(dictionary);
    document.trailer.set("Encrypt", Object::Reference(id));
    document.authenticate_password(password).ok()?;
    let users = super::owner_password::user_password_from_owners(document, password);
    let password = users.as_deref().unwrap_or(password);
    let state = lopdf::EncryptionState::decode(document, password).ok()?;
    // `Identity` stands for data stored as it is; lopdf takes that name, like
    // any it does not know, for RC4.
    let plain = |name: &[u8]| state.version() >= 4 && !state.crypt_filters().contains_key(name);
    let plain_streams = plain(state.default_stream_filter());
    let plain_strings = plain(state.default_string_filter());
    for (own, object) in &mut document.objects {
        if *own == id {
            continue;
        }
        let stored = (plain_streams || plain_strings).then(|| object.clone());
        let _ = lopdf::encryption::decrypt_object(&state, *own, object);
        match (stored, object) {
            (Some(Object::Stream(stored)), Object::Stream(stream)) => {
                if plain_streams {
                    stream.set_content(stored.content);
                }
                if plain_strings {
                    stream.dict = stored.dict;
                }
            }
            (Some(stored), object) if plain_strings => *object = stored,
            _ => {}
        }
    }
    document.objects.remove(&id);
    document.trailer.remove(b"Encrypt");
    Some(())
}

/// Whether only attached files are encrypted: streams and strings then name
/// `Identity`, which is also what they get without a name (7.6.5).
fn leaves_document_readable(encryption: &Object) -> bool {
    let Ok(encryption) = encryption.as_dict() else {
        return false;
    };
    let plain = |key: &[u8]| {
        encryption
            .get(key)
            .and_then(Object::as_name)
            .map_or(true, |name| name == b"Identity")
    };
    let version = encryption.get(b"V").and_then(Object::as_i64);
    version.is_ok_and(|version| version >= 4) && plain(b"StmF") && plain(b"StrF")
}

/// A copy of a small object with what it refers to in place.
fn without_references(document: &Document, object: &Object, depth: usize) -> Object {
    if depth > 8 {
        return Object::Null;
    }
    let inner = |object: &Object| without_references(document, object, depth + 1);
    match object {
        Object::Reference(_) => document
            .dereference(object)
            .map_or(Object::Null, |(_, object)| inner(object)),
        Object::Array(items) => Object::Array(items.iter().map(inner).collect()),
        Object::Dictionary(dictionary) => Object::Dictionary(
            dictionary
                .iter()
                .map(|(key, value)| (key.clone(), inner(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Whether an encryption dictionary says something by reference.
pub(super) fn has_references(dictionary: &Dictionary) -> bool {
    let mut waiting = dictionary
        .iter()
        .map(|(_, value)| value)
        .collect::<Vec<_>>();
    while let Some(object) = waiting.pop() {
        match object {
            Object::Reference(_) => return true,
            Object::Array(items) => waiting.extend(items),
            Object::Dictionary(dictionary) => {
                waiting.extend(dictionary.iter().map(|(_, value)| value));
            }
            _ => {}
        }
    }
    false
}

/// Gives every object generation 0, and every reference with it, so that a
/// wrong generation on either side does not part them.
fn forget_generations(document: &mut Document) {
    document.objects = std::mem::take(&mut document.objects)
        .into_iter()
        .map(|((number, _), object)| ((number, 0), object))
        .collect();
    let mut waiting = document.objects.values_mut().collect::<Vec<_>>();
    waiting.extend(document.trailer.iter_mut().map(|(_, value)| value));
    while let Some(object) = waiting.pop() {
        match object {
            Object::Reference(id) => id.1 = 0,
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

/// Adds the objects that the table of a readable file points at and that
/// lopdf made nothing of, such as a font whose name holds a blank.
pub(super) fn add_missing_objects(bytes: &[u8], document: &mut Document) {
    // Offsets count from the header, which junk may precede.
    let header = bytes
        .windows(5)
        .take(4096)
        .position(|window| window == b"%PDF-")
        .unwrap_or(0);
    let missing = document
        .reference_table
        .entries
        .iter()
        .filter_map(|(number, entry)| match *entry {
            lopdf::xref::XrefEntry::Normal { offset, generation } => {
                Some(((*number, generation), header + offset as usize))
            }
            _ => None,
        })
        .filter(|(id, _)| !document.objects.contains_key(id))
        .take(MAX_OBJECTS)
        .collect::<Vec<_>>();
    for (id, offset) in missing {
        let mut syntax = Syntax::of_file(bytes, offset.min(bytes.len()));
        if syntax.object() == Some(Object::Integer(i64::from(id.0)))
            && syntax.object() == Some(Object::Integer(i64::from(id.1)))
            && syntax.next() == Some(Token::Word(b"obj"))
        {
            let (object, _) = read_object(bytes, syntax.position);
            if !object.is_null() {
                document.objects.insert(id, object);
            }
        }
    }
}

/// The object whose value starts at `start`, and where reading goes on.
fn read_object(bytes: &[u8], start: usize) -> (Object, usize) {
    let mut syntax = Syntax::of_file(bytes, start);
    let Some(object) = syntax.object() else {
        // A stream without a dictionary, or nothing at all.
        let mut probe = Syntax::of_file(bytes, start);
        return match probe.next() {
            Some(Token::Word(b"stream")) => read_stream(bytes, Dictionary::new(), probe.position),
            _ => (Object::Null, start),
        };
    };
    let end = syntax.position;
    // A number may turn out to be the first part of `12 0 R`.
    if let Object::Integer(number) = object {
        let generation = syntax.object();
        if let Some(Object::Integer(generation)) = generation
            && syntax.next() == Some(Token::Word(b"R"))
            && let (Ok(number), Ok(generation)) = (u32::try_from(number), u16::try_from(generation))
        {
            return (Object::Reference((number, generation)), syntax.position);
        }
        return (Object::Integer(number), end);
    }
    let Object::Dictionary(dictionary) = object else {
        return (object, end);
    };
    match syntax.next() {
        Some(Token::Word(b"stream")) => read_stream(bytes, dictionary, syntax.position),
        _ => (Object::Dictionary(dictionary), end),
    }
}

/// The data of a stream after the `stream` keyword: as long as /Length says
/// where `endstream` follows, otherwise up to `endstream` or `endobj`.
fn read_stream(bytes: &[u8], dictionary: Dictionary, keyword_end: usize) -> (Object, usize) {
    let mut start = keyword_end;
    match bytes.get(start..) {
        Some([b'\r', b'\n', ..]) => start += 2,
        Some([b'\r' | b'\n', ..]) => start += 1,
        _ => {}
    }
    let declared = dictionary
        .get(b"Length")
        .and_then(Object::as_i64)
        .ok()
        .and_then(|length| usize::try_from(length).ok())
        .and_then(|length| start.checked_add(length))
        .filter(|end| {
            *end <= bytes.len()
                && Syntax::of_file(bytes, *end).next() == Some(Token::Word(b"endstream"))
        });
    let end = declared.unwrap_or_else(|| {
        let mut end = start;
        while end < bytes.len()
            && !bytes[end..].starts_with(b"endstream")
            && !bytes[end..].starts_with(b"endobj")
        {
            end += 1;
        }
        if bytes[start..end].ends_with(b"\r\n") {
            end - 2
        } else if matches!(bytes[start..end].last(), Some(b'\r' | b'\n')) {
            end - 1
        } else {
            end
        }
    });
    let stream = Stream::new(dictionary, bytes[start..end].to_vec());
    (Object::Stream(stream), end)
}

/// Makes the value of a trailer key an object of its own, as lopdf expects.
fn give_number(document: &mut Document, key: &[u8]) {
    if let Ok(value @ Object::Dictionary(_)) = document.trailer.get(key) {
        let value = value.clone();
        let id = document.add_object(value);
        document.trailer.set(key, Object::Reference(id));
    }
}

/// Adds the objects that streams of objects hold (ISO 32000-1 7.5.7). One
/// that also stands on its own in the file stays as it stands.
fn unpack_object_streams(document: &mut Document, limit: usize) {
    let mut unpacked = Vec::new();
    for object in document.objects.values() {
        let Object::Stream(stream) = object else {
            continue;
        };
        if !stream.dict.has_type(b"ObjStm") {
            continue;
        }
        let Ok(data) = decoded_content(stream, limit) else {
            continue;
        };
        let first = stream
            .dict
            .get(b"First")
            .and_then(Object::as_i64)
            .ok()
            .and_then(|first| usize::try_from(first).ok())
            .unwrap_or(data.len());
        let mut header = Syntax::of_file(&data, 0);
        while header.position < first && unpacked.len() < MAX_OBJECTS {
            let (Some(Object::Integer(number)), Some(Object::Integer(offset))) =
                (header.object(), header.object())
            else {
                break;
            };
            let (Ok(number), Ok(offset)) = (u32::try_from(number), usize::try_from(offset)) else {
                break;
            };
            let (object, _) = read_object(&data, first.saturating_add(offset).min(data.len()));
            if !object.is_null() {
                unpacked.push(((number, 0), object));
            }
        }
    }
    for (id, object) in unpacked {
        document.max_id = document.max_id.max(id.0);
        document.objects.entry(id).or_insert(object);
    }
}

/// Points the trailer at the catalog.
fn find_catalog(document: &mut Document) -> Option<()> {
    give_number(document, b"Root");
    if document
        .catalog()
        .is_ok_and(|catalog| catalog.has(b"Pages"))
    {
        return Some(());
    }
    let named = |document: &Document, typed: bool| {
        document.objects.iter().rev().find_map(|(id, object)| {
            let dictionary = object.as_dict().ok()?;
            (dictionary.has(b"Pages") && (!typed || dictionary.has_type(b"Catalog"))).then_some(*id)
        })
    };
    let id = named(document, true).or_else(|| named(document, false));
    let id = id.or_else(|| {
        // No catalog at all: make one for the top of the page tree.
        let top = document.objects.iter().find_map(|(id, object)| {
            let dictionary = object.as_dict().ok()?;
            (dictionary.has(b"Kids") && !dictionary.has(b"Parent") && !dictionary.has(b"T"))
                .then_some(*id)
        })?;
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference(top));
        Some(document.add_object(catalog))
    })?;
    document.trailer.set("Root", Object::Reference(id));
    Some(())
}

/// Makes the page tree one that can be walked: nodes are objects of their
/// own, and each says whether it is a page or a group of pages.
pub(super) fn mend_page_tree(document: &mut Document) -> Option<()> {
    let root = document.catalog().ok()?.get(b"Pages").ok()?.clone();
    let top = match root {
        Object::Reference(id) => id,
        Object::Dictionary(_) => {
            let id = document.add_object(root);
            document
                .catalog_mut()
                .ok()?
                .set("Pages", Object::Reference(id));
            id
        }
        _ => return None,
    };
    let mut waiting = vec![top];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = waiting.pop() {
        if !seen.insert(id) || seen.len() > MAX_PAGE_NODES {
            continue;
        }
        let Ok(node) = document.get_dictionary(id) else {
            continue;
        };
        let kids = node
            .get_deref(b"Kids", document)
            .and_then(Object::as_array)
            .ok()
            .cloned();
        let is_page = kids.is_none() || node.has(b"Contents");
        let kids = kids.map(|kids| {
            kids.into_iter()
                .filter_map(|kid| match kid {
                    Object::Reference(id) => Some(id),
                    Object::Dictionary(_) => Some(document.add_object(kid)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        let Ok(node) = document.get_dictionary_mut(id) else {
            continue;
        };
        if is_page {
            node.set("Type", Object::Name(b"Page".to_vec()));
            continue;
        }
        node.set("Type", Object::Name(b"Pages".to_vec()));
        let kids = kids.unwrap_or_default();
        node.set(
            "Kids",
            Object::Array(kids.iter().map(|id| Object::Reference(*id)).collect()),
        );
        waiting.extend(kids);
    }
    // A tree that is a single page has no group above it.
    if document
        .get_dictionary(top)
        .is_ok_and(|node| node.has_type(b"Page"))
    {
        let mut group = Dictionary::new();
        group.set("Type", Object::Name(b"Pages".to_vec()));
        group.set("Kids", Object::Array(vec![Object::Reference(top)]));
        group.set("Count", 1);
        let id = document.add_object(group);
        document
            .catalog_mut()
            .ok()?
            .set("Pages", Object::Reference(id));
    }
    (!document.get_pages().is_empty()).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(document: &Document) -> Vec<Vec<u8>> {
        document
            .get_pages()
            .values()
            .map(|page| {
                super::super::page_content_with_limit(document, *page, 1 << 20).expect("content")
            })
            .collect()
    }

    #[test]
    fn a_file_without_a_table_is_read_object_by_object() {
        let file = b"junk\n1 0 obj <</Type /Catalog /Pages 2 0 R>> endobj\n\
            2 0 obj <</Kids [3 0 R <</Contents 5 0 R>>]>> endobj\n\
            3 0 obj <</Contents [4 0 R]>>\n\
            4 0 obj <</Length 999>> stream\nq Q\nendstream endobj\n\
            5 0 obj <</Length 3>> stream\nn n\nendstream endobj\n";
        let document = salvage(file, "", 1 << 20).expect("document");
        assert_eq!(contents(&document), [b"q Q\n", b"n n\n"]);
    }

    #[test]
    fn a_trailer_may_hold_the_catalog_itself() {
        let file = b"1 0 obj<</Kids[<</Contents[2 0 R]>>]>>\n\
            2 0 obj<<>>stream\nf\nendstream\nendobj\ntrailer<</Root<</Pages 1 0 R>>>>";
        let document = salvage(file, "", 1 << 20).expect("document");
        assert_eq!(contents(&document), [b"f\n"]);
    }

    #[test]
    fn the_newest_version_of_an_object_counts() {
        let file = b"1 0 obj <</Pages 2 0 R>> endobj 2 0 obj <</Kids [3 0 R]>> endobj\n\
            3 0 obj <</Contents 4 0 R>> endobj\n\
            4 0 obj <<>> stream\nold\nendstream endobj\n\
            4 0 obj <<>> stream\nnew\nendstream endobj trailer <</Root 1 0 R>>";
        let document = salvage(file, "", 1 << 20).expect("document");
        assert_eq!(contents(&document), [b"new\n"]);
    }

    #[test]
    fn objects_inside_streams_are_found() {
        let inner = "1 0 2 27 3 48 <</Type /Catalog /Pages 2 0 R>> <</Kids [3 0 R]     >> <</Contents 9 0 R>>";
        let first = inner.find('<').expect("start");
        let offsets = inner[first..]
            .match_indices(" <<")
            .map(|(at, _)| at + 1)
            .collect::<Vec<_>>();
        let header = format!("1 0 2 {} 3 {} ", offsets[0], offsets[1]);
        let body = format!("{header}{}", &inner[first..]);
        let file = format!(
            "8 0 obj <</Type /ObjStm /N 3 /First {}>> stream\n{body}\nendstream endobj\n\
             9 0 obj <<>> stream\nB\nendstream endobj",
            header.len()
        );
        let document = salvage(file.as_bytes(), "", 1 << 20).expect("document");
        assert_eq!(contents(&document), [b"B\n"]);
    }

    #[test]
    fn nothing_to_show_is_no_document() {
        assert!(salvage(b"%PDF-1.7\nhello", "", 100).is_none());
        assert!(salvage(b"1 0 obj <</Type /Catalog /Pages 2 0 R>> endobj", "", 100).is_none());
    }
}
