//! A small tree of XML elements, for the drawings and charts of a document, whose
//! parts point at one another.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::{Error, Result};
use crate::ooxml::{decode_xml_reference, local_name};

const MAX_DEPTH: usize = 128;

#[derive(Clone, Debug, Default)]
pub(in crate::ooxml) struct Element {
    /// The local name.
    pub(in crate::ooxml) name: String,
    /// Under the names the file writes, prefixes included.
    attributes: Vec<(String, String)>,
    pub(in crate::ooxml) children: Vec<Element>,
    pub(in crate::ooxml) text: String,
}

impl Element {
    /// Reads the elements of `xml`, which may have several roots, into one
    /// without a name.
    pub(in crate::ooxml) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(false);
        // A piece of a file may use the prefixes its root declares, and end
        // where its parent does.
        reader.config_mut().check_end_names = false;
        let mut buffer = Vec::new();
        let mut open = vec![Self::default()];
        for _ in 0..max_events {
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    if open.len() >= MAX_DEPTH {
                        return Err(Error::LimitExceeded(
                            "drawing nests too many elements".into(),
                        ));
                    }
                    open.push(Self::of(&start));
                }
                Event::Empty(start) => {
                    if let Some(parent) = open.last_mut() {
                        parent.children.push(Self::of(&start));
                    }
                }
                Event::End(_) => close(&mut open),
                Event::Text(text) => {
                    if let Some(element) = open.last_mut() {
                        element.text.push_str(&text.decode().map_err(|error| {
                            Error::InvalidInput(format!("invalid drawing text: {error}"))
                        })?);
                    }
                }
                Event::GeneralRef(reference) => {
                    if let Some(element) = open.last_mut() {
                        element
                            .text
                            .push_str(&decode_xml_reference(&reference, "drawing text")?);
                    }
                }
                Event::Eof => {
                    while open.len() > 1 {
                        close(&mut open);
                    }
                    return Ok(open.pop().unwrap_or_default());
                }
                _ => {}
            }
            buffer.clear();
        }
        Err(Error::LimitExceeded("drawing event limit exceeded".into()))
    }

    fn of(start: &BytesStart<'_>) -> Self {
        Self {
            name: String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned(),
            attributes: start
                .attributes()
                .with_checks(false)
                .flatten()
                // Word's own copy of a VML shape, in base 64.
                .filter(|attribute| local_name(attribute.key.as_ref()) != b"gfxdata")
                .map(|attribute| {
                    let value = String::from_utf8_lossy(&attribute.value).into_owned();
                    (
                        String::from_utf8_lossy(attribute.key.as_ref()).into_owned(),
                        quick_xml::escape::unescape(&value)
                            .map(|value| value.into_owned())
                            .unwrap_or(value),
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    /// An attribute by its name, or by its local name where it has a prefix.
    pub(in crate::ooxml) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .or_else(|| {
                self.attributes
                    .iter()
                    .find(|(key, _)| key.split_once(':').is_some_and(|(_, local)| local == name))
            })
            .map(|(_, value)| value.as_str())
    }

    /// The names, prefixes included, and values of all attributes.
    pub(in crate::ooxml) fn attributes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attributes
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    pub(in crate::ooxml) fn number(&self, name: &str) -> Option<f64> {
        self.attribute(name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    }

    pub(in crate::ooxml) fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name == name)
    }

    /// The first element of that name below this one.
    pub(in crate::ooxml) fn find(&self, name: &str) -> Option<&Self> {
        self.children.iter().find_map(|child| {
            if child.name == name {
                Some(child)
            } else {
                child.find(name)
            }
        })
    }

    pub(in crate::ooxml) fn has(&self, name: &str) -> bool {
        self.find(name).is_some()
    }
}

fn close(open: &mut Vec<Element>) {
    if open.len() < 2 {
        return;
    }
    if let Some(element) = open.pop()
        && let Some(parent) = open.last_mut()
    {
        parent.children.push(element);
    }
}
