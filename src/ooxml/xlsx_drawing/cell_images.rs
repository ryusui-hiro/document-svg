//! Pictures in cells: the pictures Excel 365 places in a cell (`Place in
//! cell`, or `IMAGE()`), read from the workbook's parts.

use std::collections::HashMap;
use std::io::{Read, Seek};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::{Relationships, ZipPackage, decode_xml_reference, local_name};

/// A picture Excel 365 placed in a cell (`Place in cell`, or `IMAGE()`).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::ooxml) enum CellImage {
    Local { part: String, alt_text: String },
    Web { address: String },
}

type FlatElement = (String, HashMap<String, String>, String);

fn flat_element(start: &BytesStart<'_>) -> FlatElement {
    let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
    let attributes = start
        .attributes()
        .with_checks(false)
        .flatten()
        .map(|item| {
            (
                String::from_utf8_lossy(local_name(item.key.as_ref())).into_owned(),
                String::from_utf8_lossy(item.value.as_ref()).into_owned(),
            )
        })
        .collect();
    (name, attributes, String::new())
}

/// Elements of a part as (local name, attributes, text), flat and in order.
fn flat_elements(xml: &[u8], max_events: usize, part: &str) -> Result<Vec<FlatElement>> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut elements = Vec::<FlatElement>::new();
    let mut open = Vec::<usize>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "{part} exceeds {max_events} XML events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                elements.push(flat_element(&start));
                open.push(elements.len() - 1);
            }
            Event::Empty(start) => elements.push(flat_element(&start)),
            Event::Text(text) => {
                if let Some(&index) = open.last() {
                    let decoded = text.decode().map_err(|error| {
                        Error::InvalidInput(format!("invalid text in {part}: {error}"))
                    })?;
                    elements[index].2.push_str(&decoded);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(&index) = open.last() {
                    elements[index]
                        .2
                        .push_str(&decode_xml_reference(&reference, part)?);
                }
            }
            Event::End(_) => {
                open.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(elements)
}

/// Resolve every cell value-metadata index (`<c vm="…">`) that stands for
/// a picture to that picture.
///
/// The chain is `metadata.xml` (value metadata → rich-value block), then
/// `richData/rdrichvalue.xml` (the rich value and its structure), then
/// `richData/richValueRel.xml` and its relationships (the image part), or
/// `richData/rdRichValueWebImage.xml` for an `IMAGE()` web picture.
pub(in crate::ooxml) fn parse_cell_images(
    package: &mut ZipPackage<impl Read + Seek>,
    workbook_relationships: &Relationships,
    workbook_part: &str,
    max_events: usize,
) -> Result<HashMap<usize, CellImage>> {
    let part_of = |suffix: &str, default: &str| {
        workbook_relationships
            .ids_of_type(suffix)
            .find_map(|(id, _)| workbook_relationships.target(id, workbook_part))
            .unwrap_or_else(|| default.to_owned())
    };
    let metadata_part = part_of("/sheetMetadata", "xl/metadata.xml");
    let Some(metadata) = package.read_optional(&metadata_part)? else {
        return Ok(HashMap::new());
    };
    let metadata = flat_elements(&metadata, max_events, &metadata_part)?;
    let mut type_names = Vec::new();
    let mut rich_blocks = Vec::<Option<usize>>::new();
    let mut value_blocks = Vec::<Option<(usize, usize)>>::new();
    let mut in_rich_future = false;
    let mut in_values = false;
    for (name, attributes, _) in &metadata {
        match name.as_str() {
            "metadataType" => type_names.push(attributes.get("name").cloned().unwrap_or_default()),
            "futureMetadata" => {
                in_rich_future = attributes
                    .get("name")
                    .is_some_and(|value| value == "XLRICHVALUE");
                in_values = false;
            }
            "valueMetadata" => {
                in_values = true;
                in_rich_future = false;
            }
            "cellMetadata" => {
                in_values = false;
                in_rich_future = false;
            }
            "bk" if in_rich_future => rich_blocks.push(None),
            "bk" if in_values => value_blocks.push(None),
            "rvb" if in_rich_future => {
                if let Some(last) = rich_blocks.last_mut() {
                    *last = attributes.get("i").and_then(|value| value.parse().ok());
                }
            }
            "rc" if in_values => {
                if let Some(last) = value_blocks.last_mut()
                    && last.is_none()
                {
                    let number = |key: &str| {
                        attributes
                            .get(key)
                            .and_then(|value| value.parse::<usize>().ok())
                    };
                    *last = number("t").zip(number("v"));
                }
            }
            _ => {}
        }
    }
    let structures_part = part_of(
        "/rdRichValueStructure",
        "xl/richData/rdrichvaluestructure.xml",
    );
    let mut structures = Vec::<(String, Vec<String>)>::new();
    if let Some(xml) = package.read_optional(&structures_part)? {
        for (name, attributes, _) in flat_elements(&xml, max_events, &structures_part)? {
            match name.as_str() {
                "s" => {
                    structures.push((attributes.get("t").cloned().unwrap_or_default(), Vec::new()))
                }
                "k" => {
                    if let Some(structure) = structures.last_mut() {
                        structure
                            .1
                            .push(attributes.get("n").cloned().unwrap_or_default());
                    }
                }
                _ => {}
            }
        }
    }
    let values_part = part_of("/rdRichValue", "xl/richData/rdrichvalue.xml");
    let mut values = Vec::<(usize, Vec<String>)>::new();
    if let Some(xml) = package.read_optional(&values_part)? {
        for (name, attributes, text) in flat_elements(&xml, max_events, &values_part)? {
            match name.as_str() {
                "rv" => values.push((
                    attributes
                        .get("s")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0),
                    Vec::new(),
                )),
                "v" => {
                    if let Some(value) = values.last_mut() {
                        value.1.push(text);
                    }
                }
                _ => {}
            }
        }
    }
    let relations_part = part_of("/richValueRel", "xl/richData/richValueRel.xml");
    let mut local_parts = Vec::<Option<String>>::new();
    if let Some(xml) = package.read_optional(&relations_part)? {
        let relationships = package.relationships(&relations_part, max_events)?;
        for (name, attributes, _) in flat_elements(&xml, max_events, &relations_part)? {
            if name == "rel" {
                local_parts.push(
                    attributes
                        .get("id")
                        .and_then(|id| relationships.target(id, &relations_part)),
                );
            }
        }
    }
    let web_part = part_of(
        "/rdRichValueWebImage",
        "xl/richData/rdRichValueWebImage.xml",
    );
    let mut web_addresses = Vec::<Option<String>>::new();
    if let Some(xml) = package.read_optional(&web_part)? {
        let relationships = package.relationships(&web_part, max_events)?;
        for (name, attributes, _) in flat_elements(&xml, max_events, &web_part)? {
            match name.as_str() {
                "webImageSrd" => web_addresses.push(None),
                "address" => {
                    if let Some(last) = web_addresses.last_mut() {
                        *last = attributes
                            .get("id")
                            .and_then(|id| relationships.external_target(id))
                            .map(str::to_owned);
                    }
                }
                _ => {}
            }
        }
    }
    let mut images = HashMap::new();
    for (index, block) in value_blocks.iter().enumerate() {
        let Some((type_index, block_index)) = *block else {
            continue;
        };
        if type_names
            .get(type_index.wrapping_sub(1))
            .map(String::as_str)
            != Some("XLRICHVALUE")
        {
            continue;
        }
        let Some((structure, fields)) = rich_blocks
            .get(block_index)
            .copied()
            .flatten()
            .and_then(|value| values.get(value))
        else {
            continue;
        };
        let Some((kind, keys)) = structures.get(*structure) else {
            continue;
        };
        let field = |key: &str| {
            keys.iter()
                .position(|item| item == key)
                .and_then(|position| fields.get(position))
        };
        let image = match kind.as_str() {
            "_localImage" => field("_rvRel:LocalImageIdentifier")
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|position| local_parts.get(position).cloned().flatten())
                .map(|part| CellImage::Local {
                    part,
                    alt_text: field("Text").cloned().unwrap_or_default(),
                }),
            "_webimage" => field("WebImageIdentifier")
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|position| web_addresses.get(position).cloned().flatten())
                .or_else(|| field("Address").cloned())
                .map(|address| CellImage::Web { address }),
            _ => None,
        };
        if let Some(image) = image {
            images.insert(index + 1, image);
        }
    }
    Ok(images)
}
