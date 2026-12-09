//! Legacy Visio XML Drawing (`.vdx`) page preview.
//!
//! VDX carries the same ShapeSheet vocabulary as VSDX but stores pages in one
//! XML document instead of an OPC ZIP package. Each Page subtree is streamed
//! into the shared bounded Visio page renderer; no macros or external links
//! are evaluated.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::Writer;
use quick_xml::events::{BytesEnd, BytesStart, Event};

use crate::convert::{ConvertOptions, PageConsumer};
use crate::document::vsdx;
use crate::error::{Error, Result};
use crate::ooxml::{attribute, local_name};

const MAX_VDX_PAGE_BYTES: usize = 32 * 1024 * 1024;
const MAX_VDX_PAGES: usize = 10_000;
const MAX_VDX_DEPTH: usize = 256;
const MAX_VDX_MASTERS: usize = 10_000;

/// Pages waiting to be drawn. VDX lists background pages after the pages
/// that use them, so a page whose background has not been read yet waits,
/// and so do the pages after it, to keep their order.
#[derive(Default)]
struct PageQueue {
    seen: Vec<vsdx::PageRef>,
    background_xml: HashMap<String, Vec<u8>>,
    deferred: Vec<(vsdx::PageRef, Vec<u8>)>,
    backgrounds: vsdx::Backgrounds,
    rendered: usize,
}

impl PageQueue {
    fn page(
        &mut self,
        meta: vsdx::PageRef,
        xml: Vec<u8>,
        context: PageContext<'_>,
        sink: &mut dyn PageConsumer,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        self.seen.push(meta.clone());
        if meta.is_background {
            self.background_xml.insert(meta.id, xml);
            return Ok(());
        }
        if !self.deferred.is_empty() || !self.backgrounds_seen(&meta) {
            self.deferred.push((meta, xml));
            return Ok(());
        }
        self.render(&meta, &xml, context, sink, warnings)
    }

    fn finish(
        &mut self,
        context: PageContext<'_>,
        sink: &mut dyn PageConsumer,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        for (meta, xml) in std::mem::take(&mut self.deferred) {
            self.render(&meta, &xml, context, sink, warnings)?;
        }
        Ok(())
    }

    /// Whether every background behind `page` has been read already.
    fn backgrounds_seen(&self, page: &vsdx::PageRef) -> bool {
        let mut next = page.back_page.as_deref();
        for _ in 0..=vsdx::MAX_VSDX_BACKGROUND_DEPTH {
            let Some(id) = next else {
                return true;
            };
            match self.seen.iter().find(|seen| seen.id == id) {
                Some(seen) => next = seen.back_page.as_deref(),
                None => return false,
            }
        }
        true
    }

    fn render(
        &mut self,
        meta: &vsdx::PageRef,
        xml: &[u8],
        context: PageContext<'_>,
        sink: &mut dyn PageConsumer,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        let options = context.options;
        if self.rendered >= options.max_pages.min(MAX_VDX_PAGES) {
            return Err(Error::LimitExceeded(format!(
                "VDX document exceeds {} output pages",
                options.max_pages.min(MAX_VDX_PAGES)
            )));
        }
        self.rendered += 1;
        let mut parsed =
            vsdx::parse_page_with_colors(xml, options.max_xml_events, "VDX Page", context.colors)?;
        let mut notes = Vec::new();
        let background_xml = &self.background_xml;
        let behind = self
            .backgrounds
            .behind(meta, &self.seen, &mut notes, |background| {
                let Some(xml) = background_xml.get(&background.id) else {
                    return Ok(Vec::new());
                };
                Ok(vsdx::background_shapes(vsdx::parse_page_with_colors(
                    xml,
                    options.max_xml_events,
                    "VDX Page",
                    context.colors,
                )?))
            })?;
        parsed.shapes.splice(0..0, behind);
        let mut output = vsdx::render_page_with_masters(
            parsed,
            context.library,
            self.rendered,
            &meta.name,
            &meta.id,
        );
        for note in notes {
            output.warn(note);
        }
        if meta.name.is_empty() {
            output.warn(format!(
                "VDX page {} has no name; a generic title is used",
                self.rendered
            ));
        }
        if output.nodes.is_empty() {
            output.warn("Visio page contains no supported visible shapes");
        }
        for warning in &output.warnings {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
        sink.consume(output)
    }
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let max_bytes = options.max_input_bytes.min(512 * 1024 * 1024);
    let mut bytes = Vec::new();
    Read::take(File::open(path)?, max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "VDX input exceeds maximum limit of {max_bytes} bytes"
        )));
    }

    let mut reader = Reader::from_reader(bytes.as_slice());
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut root_namespaces = Vec::<(String, String)>::new();
    let mut root_seen = false;
    let mut depth = 0usize;
    let mut events = 0usize;
    let mut page_entry_count = 0usize;
    let mut queue = PageQueue::default();
    let mut writer: Option<Writer<Vec<u8>>> = None;
    let mut page: Option<vsdx::PageRef> = None;
    let mut page_depth = 0usize;
    let mut warnings = Vec::new();
    // Masters and the color table come before the pages in a VDX document.
    let mut library = vsdx::MasterLibrary::default();
    let mut colors = vsdx::DocumentTables::default();
    let mut master: Option<String> = None;
    let mut style_sheet = false;
    let mut master_count = 0usize;

    loop {
        events += 1;
        if events > options.max_xml_events {
            return Err(Error::LimitExceeded(format!(
                "VDX document exceeds {} XML events",
                options.max_xml_events
            )));
        }
        let event = reader.read_event_into(&mut buffer)?;
        match event {
            Event::Start(start) => {
                let name = local_name(start.name().as_ref()).to_vec();
                if !root_seen {
                    if name.as_slice() != b"VisioDocument" {
                        return Err(Error::InvalidInput(format!(
                            "VDX root is <{}>; expected <VisioDocument>",
                            String::from_utf8_lossy(&name)
                        )));
                    }
                    root_seen = true;
                    root_namespaces = namespace_attributes(&start);
                }
                depth += 1;
                if depth > MAX_VDX_DEPTH {
                    return Err(Error::LimitExceeded(format!(
                        "VDX document exceeds XML nesting limit {MAX_VDX_DEPTH}"
                    )));
                }
                if writer.is_none() && matches!(name.as_slice(), b"ColorEntry" | b"FaceName") {
                    vsdx::read_color_entry(&start, &mut colors);
                }
                if writer.is_none() && name.as_slice() == b"StyleSheet" {
                    style_sheet = true;
                    let mut style_writer = start_part(&root_namespaces, "StyleSheets")?;
                    style_writer.write_event(Event::Start(start.into_owned()))?;
                    writer = Some(style_writer);
                    page_depth = 1;
                } else if writer.is_none() && name.as_slice() == b"Master" {
                    master_count += 1;
                    if master_count > MAX_VDX_MASTERS {
                        return Err(Error::LimitExceeded(format!(
                            "VDX document exceeds {MAX_VDX_MASTERS} masters"
                        )));
                    }
                    master = Some(attribute(&start, b"ID").unwrap_or_default());
                    let mut master_writer = start_part(&root_namespaces, "MasterContents")?;
                    master_writer.write_event(Event::Start(start.into_owned()))?;
                    writer = Some(master_writer);
                    page_depth = 1;
                } else if writer.is_none() && name.as_slice() == b"Page" {
                    page_entry_count += 1;
                    if page_entry_count > MAX_VDX_PAGES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX document exceeds {MAX_VDX_PAGES} pages"
                        )));
                    }
                    let parsed_page = page_from_start(&start);
                    writer = Some(start_part(&root_namespaces, "PageContents")?);
                    writer
                        .as_mut()
                        .expect("writer was initialized")
                        .write_event(Event::Start(start.into_owned()))?;
                    page = Some(parsed_page);
                    page_depth = 1;
                } else if let Some(page_writer) = writer.as_mut() {
                    page_writer.write_event(Event::Start(start.into_owned()))?;
                    page_depth += 1;
                    if page_writer.get_ref().len() > MAX_VDX_PAGE_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX page exceeds {MAX_VDX_PAGE_BYTES} bytes"
                        )));
                    }
                }
            }
            Event::Empty(start) => {
                let name = local_name(start.name().as_ref()).to_vec();
                if !root_seen && name.as_slice() == b"VisioDocument" {
                    root_seen = true;
                    root_namespaces = namespace_attributes(&start);
                }
                if writer.is_none() && matches!(name.as_slice(), b"ColorEntry" | b"FaceName") {
                    vsdx::read_color_entry(&start, &mut colors);
                }
                if let Some(page_writer) = writer.as_mut() {
                    page_writer.write_event(Event::Empty(start.into_owned()))?;
                    if page_writer.get_ref().len() > MAX_VDX_PAGE_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX page exceeds {MAX_VDX_PAGE_BYTES} bytes"
                        )));
                    }
                } else if name.as_slice() == b"Page" {
                    page_entry_count += 1;
                    if page_entry_count > MAX_VDX_PAGES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX document exceeds {MAX_VDX_PAGES} pages"
                        )));
                    }
                    let page_meta = page_from_start(&start);
                    let mut page_writer = start_part(&root_namespaces, "PageContents")?;
                    page_writer.write_event(Event::Empty(start.into_owned()))?;
                    let page_xml = finish_part(page_writer, "PageContents")?;
                    queue.page(
                        page_meta,
                        page_xml,
                        PageContext {
                            options,
                            library: &library,
                            colors: &colors,
                        },
                        sink,
                        &mut warnings,
                    )?;
                }
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                if let Some(page_writer) = writer.as_mut() {
                    let root: &[u8] = if style_sheet {
                        b"StyleSheet"
                    } else if master.is_some() {
                        b"Master"
                    } else {
                        b"Page"
                    };
                    let is_page_end = local_name(end.name().as_ref()) == root && page_depth == 1;
                    page_writer.write_event(Event::End(end.to_owned()))?;
                    page_depth = page_depth.saturating_sub(1);
                    if page_writer.get_ref().len() > MAX_VDX_PAGE_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX page exceeds {MAX_VDX_PAGE_BYTES} bytes"
                        )));
                    }
                    if is_page_end && style_sheet {
                        style_sheet = false;
                        let style_writer = writer.take().expect("style writer exists");
                        let style_xml = finish_part(style_writer, "StyleSheets")?;
                        vsdx::add_style_sheets(
                            &mut library,
                            &style_xml,
                            options.max_xml_events,
                            "VDX StyleSheet",
                            &colors,
                        )?;
                        page_depth = 0;
                    } else if is_page_end && let Some(master_id) = master.take() {
                        let master_writer = writer.take().expect("master writer exists");
                        let master_xml = finish_part(master_writer, "MasterContents")?;
                        let parsed = vsdx::parse_page_with_colors(
                            &master_xml,
                            options.max_xml_events,
                            "VDX Master",
                            &colors,
                        )?;
                        vsdx::add_master(&mut library, master_id, parsed);
                        page_depth = 0;
                    } else if is_page_end {
                        let page_writer = writer.take().expect("page writer exists");
                        let page_xml = finish_part(page_writer, "PageContents")?;
                        let page_meta = page.take().expect("page metadata exists");
                        queue.page(
                            page_meta,
                            page_xml,
                            PageContext {
                                options,
                                library: &library,
                                colors: &colors,
                            },
                            sink,
                            &mut warnings,
                        )?;
                        page_depth = 0;
                    }
                }
            }
            Event::DocType(_) => {
                return Err(Error::InvalidInput(
                    "VDX document type declarations are not supported".into(),
                ));
            }
            Event::Eof => break,
            other => {
                if let Some(page_writer) = writer.as_mut() {
                    page_writer.write_event(other.into_owned())?;
                    if page_writer.get_ref().len() > MAX_VDX_PAGE_BYTES {
                        return Err(Error::LimitExceeded(format!(
                            "VDX page exceeds {MAX_VDX_PAGE_BYTES} bytes"
                        )));
                    }
                }
            }
        }
        buffer.clear();
    }
    if !root_seen {
        return Err(Error::InvalidInput("VDX document is empty".into()));
    }
    if writer.is_some() || page.is_some() || master.is_some() {
        return Err(Error::InvalidInput(
            "VDX document ended inside a Page entry".into(),
        ));
    }
    queue.finish(
        PageContext {
            options,
            library: &library,
            colors: &colors,
        },
        sink,
        &mut warnings,
    )?;
    if queue.rendered == 0 {
        return Err(Error::InvalidInput(
            "VDX document contains no foreground drawing pages".into(),
        ));
    }
    Ok(warnings)
}

#[derive(Clone, Copy)]
struct PageContext<'a> {
    options: &'a ConvertOptions,
    library: &'a vsdx::MasterLibrary,
    colors: &'a vsdx::DocumentTables,
}

fn start_part(namespaces: &[(String, String)], root: &str) -> Result<Writer<Vec<u8>>> {
    let mut writer = Writer::new(Vec::new());
    let mut wrapper = BytesStart::new(root);
    for (name, value) in namespaces {
        wrapper.push_attribute((name.as_str(), value.as_str()));
    }
    writer.write_event(Event::Start(wrapper))?;
    Ok(writer)
}

fn finish_part(mut writer: Writer<Vec<u8>>, root: &str) -> Result<Vec<u8>> {
    writer.write_event(Event::End(BytesEnd::new(root)))?;
    Ok(writer.into_inner())
}

fn namespace_attributes(start: &BytesStart<'_>) -> Vec<(String, String)> {
    start
        .attributes()
        .with_checks(false)
        .flatten()
        .filter_map(|attribute| {
            let name = std::str::from_utf8(attribute.key.as_ref()).ok()?;
            (name == "xmlns" || name.starts_with("xmlns:") || name == "xml:space").then(|| {
                (
                    name.to_owned(),
                    String::from_utf8_lossy(attribute.value.as_ref()).into_owned(),
                )
            })
        })
        .collect()
}

fn page_from_start(start: &BytesStart<'_>) -> vsdx::PageRef {
    let back_page = attribute(start, b"BackPage").unwrap_or_default();
    vsdx::PageRef {
        id: attribute(start, b"ID").unwrap_or_default(),
        name: attribute(start, b"NameU")
            .filter(|value| !value.is_empty())
            .or_else(|| attribute(start, b"Name"))
            .unwrap_or_default(),
        is_background: attribute(start, b"IsBackground")
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true")),
        back_page: (!back_page.is_empty()).then_some(back_page),
        ..vsdx::PageRef::default()
    }
}
