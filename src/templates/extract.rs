//! Cutting one element out of an SVG drawing as a picture a template can
//! use, with everything it needs to look the same on its own: the
//! transforms and inherited styles of the groups it sits in, and the
//! gradients, clip paths, masks, patterns, filters, markers, symbols and
//! images it refers to, followed through further references.

use std::collections::BTreeMap;
use std::str::FromStr;

use resvg::usvg::{self, roxmltree};
use serde::Serialize;

use crate::xml_escape::quoted as escape;
use crate::{Error, Result};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
/// The largest drawing an element is cut from.
pub const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;

/// Elements that define something to refer to rather than draw.
const DEFINITIONS: [&str; 11] = [
    "defs",
    "symbol",
    "clipPath",
    "mask",
    "pattern",
    "marker",
    "linearGradient",
    "radialGradient",
    "filter",
    "style",
    "title",
];

/// Root attributes that set the viewport rather than how things look.
const VIEWPORT: [&str; 8] = [
    "width",
    "height",
    "viewBox",
    "x",
    "y",
    "preserveAspectRatio",
    "version",
    "baseProfile",
];

/// Something the element needs that was copied with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Dependency {
    pub id: String,
    /// The element it is, such as `linearGradient` or `clipPath`.
    pub element: String,
    /// The id of what refers to it.
    pub referenced_by: String,
}

/// An element cut out of a drawing as a standalone SVG.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ExtractedAsset {
    /// The standalone SVG.
    #[serde(skip)]
    pub svg: String,
    pub element: String,
    /// `[x, y, width, height]` in the source's user units: the area it
    /// draws, which is also the new picture's `viewBox`.
    pub view_box: [f64; 4],
    /// The `transform` of every group it sat in, outermost first; they are
    /// kept as groups around it, with the groups' other attributes.
    pub transforms: Vec<String>,
    /// How many groups around it were kept for their transforms and
    /// inherited styles.
    pub wrapped_in: usize,
    pub dependencies: Vec<Dependency>,
    /// `<style>` blocks copied, since their rules may apply to it.
    pub styles: usize,
    /// References to files or URLs, kept as they are and not fetched.
    pub external: Vec<String>,
    /// Ids it refers to that the drawing does not have.
    pub missing: Vec<String>,
}

/// Ids in `url(#id)` references in `text`.
fn url_ids(text: &str, out: &mut Vec<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("url(") {
        rest = &rest[start + 4..];
        let end = rest.find(')').unwrap_or(rest.len());
        let inner = rest[..end].trim().trim_matches(['"', '\'']).trim();
        if let Some(id) = inner.strip_prefix('#') {
            out.push(id.to_owned());
        }
        rest = &rest[end..];
    }
}

/// Every id `node` and its descendants refer to, with the id (or tag) of
/// the element that refers to it, and every reference to something outside
/// the drawing.
fn references(
    node: roxmltree::Node<'_, '_>,
    with_children: bool,
    found: &mut Vec<(String, String)>,
    external: &mut Vec<String>,
) {
    let nodes: Vec<_> = if with_children {
        node.descendants()
            .filter(roxmltree::Node::is_element)
            .collect()
    } else {
        vec![node]
    };
    for element in nodes {
        let by = element
            .attribute("id")
            .map_or_else(|| element.tag_name().name().to_owned(), str::to_owned);
        let mut ids = Vec::new();
        for attribute in element.attributes() {
            url_ids(attribute.value(), &mut ids);
            if attribute.name() == "href" {
                let value = attribute.value().trim();
                if let Some(id) = value.strip_prefix('#') {
                    ids.push(id.to_owned());
                } else if !value.starts_with("data:") && !value.is_empty() {
                    external.push(value.to_owned());
                }
            }
        }
        if element.tag_name().name() == "style"
            && let Some(text) = element.text()
        {
            url_ids(text, &mut ids);
        }
        found.extend(ids.into_iter().map(|id| (id, by.clone())));
    }
}

/// The attributes of `node` as SVG text, without `id` and those `skip`
/// names; attributes in namespaces other than SVG, XLink and XML are left
/// out, since their prefixes would need declaring.
fn attributes(node: roxmltree::Node<'_, '_>, skip: &[&str]) -> String {
    let mut out = String::new();
    for attribute in node.attributes() {
        let name = attribute.name();
        let prefix = match attribute.namespace() {
            None => "",
            Some(XLINK_NAMESPACE) => "xlink:",
            Some(XML_NAMESPACE) => "xml:",
            Some(_) => continue,
        };
        if (prefix.is_empty() && (name == "id" || skip.contains(&name))) || name.is_empty() {
            continue;
        }
        out.push_str(&format!(
            " {prefix}{name}=\"{}\"",
            escape(attribute.value())
        ));
    }
    out
}

/// Three decimals, written the way every SVG writer here does (`crate::svg::number`).
fn number(value: f64) -> String {
    crate::svg::number(value, 3)
}

/// Cuts the element with `id` out of the SVG `source` as a standalone SVG
/// whose `viewBox` is the area it draws. The groups it sits in are kept
/// around it (their `transform`, `clip-path`, `opacity`, `fill` and other
/// attributes, without their ids), the drawing's `<style>` blocks are
/// copied, and every element it refers to by `url(#...)` or `href="#..."`,
/// and every element those refer to, is copied into `<defs>` unchanged.
/// Files and URLs it refers to are kept as references and listed, never
/// fetched.
pub fn extract_asset(source: &[u8], id: &str) -> Result<ExtractedAsset> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "the drawing is more than {MAX_SOURCE_BYTES} bytes"
        )));
    }
    crate::reverse::validate_svg_document(source, 1)?;
    let text = std::str::from_utf8(source)
        .map_err(|problem| Error::InvalidInput(format!("the SVG is not UTF-8: {problem}")))?;
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 4_000_000,
            ..Default::default()
        },
    )
    .map_err(|problem| Error::InvalidInput(format!("the SVG cannot be parsed: {problem}")))?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" {
        return Err(Error::InvalidInput("the document is not an SVG".into()));
    }
    let mut by_id: BTreeMap<&str, roxmltree::Node<'_, '_>> = BTreeMap::new();
    for node in document.descendants().filter(roxmltree::Node::is_element) {
        if let Some(own) = node.attribute("id") {
            by_id.entry(own).or_insert(node);
        }
    }
    let target = *by_id
        .get(id)
        .ok_or_else(|| Error::InvalidInput(format!("no element has the id {id:?}")))?;
    if target == root {
        return Err(Error::InvalidInput(
            "the id names the whole drawing; name an element inside it".into(),
        ));
    }
    let mut ancestors: Vec<roxmltree::Node<'_, '_>> = target
        .ancestors()
        .skip(1)
        .filter(roxmltree::Node::is_element)
        .take_while(|node| *node != root)
        .collect();
    ancestors.reverse();
    for node in std::iter::once(&target).chain(&ancestors) {
        let tag = node.tag_name().name();
        if DEFINITIONS.contains(&tag) {
            return Err(Error::InvalidInput(format!(
                "{id:?} is inside a <{tag}>, which is not drawn by itself"
            )));
        }
        if tag == "svg" && *node != target {
            return Err(Error::InvalidInput(format!(
                "{id:?} is inside a nested <svg>, whose own viewport is not carried over"
            )));
        }
    }

    // What it refers to, then what those refer to, until nothing is new.
    let mut found = Vec::new();
    let mut external = Vec::new();
    references(target, true, &mut found, &mut external);
    for ancestor in &ancestors {
        references(*ancestor, false, &mut found, &mut external);
    }
    references(root, false, &mut found, &mut external);
    let styles: Vec<roxmltree::Node<'_, '_>> = document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "style")
        .collect();
    for style in &styles {
        references(*style, false, &mut found, &mut external);
    }
    let mut copied: Vec<roxmltree::Node<'_, '_>> = Vec::new();
    let mut dependencies = Vec::new();
    let mut missing = Vec::new();
    let inside = |node: roxmltree::Node<'_, '_>, outer: roxmltree::Node<'_, '_>| {
        node.ancestors().any(|ancestor| ancestor == outer)
    };
    let mut index = 0;
    while index < found.len() {
        let (wanted, by) = found[index].clone();
        index += 1;
        let Some(node) = by_id.get(wanted.as_str()).copied() else {
            if !missing.contains(&wanted) {
                missing.push(wanted);
            }
            continue;
        };
        if inside(node, target)
            || inside(target, node)
            || copied.iter().any(|outer| inside(node, *outer))
            || dependencies
                .iter()
                .any(|known: &Dependency| known.id == wanted)
        {
            continue;
        }
        dependencies.push(Dependency {
            id: wanted.clone(),
            element: node.tag_name().name().to_owned(),
            referenced_by: by,
        });
        copied.retain(|earlier| !inside(*earlier, node));
        copied.push(node);
        let mut more = Vec::new();
        references(node, true, &mut more, &mut external);
        found.extend(more);
    }
    copied.sort_by_key(|node| node.range().start);
    external.sort();
    external.dedup();

    // Namespaces the copied text may use.
    let mut namespaces = BTreeMap::new();
    for node in std::iter::once(target).chain(copied.iter().copied()) {
        for namespace in node.namespaces() {
            if let Some(prefix) = namespace.name()
                && prefix != "xml"
            {
                namespaces.insert(prefix.to_owned(), namespace.uri().to_owned());
            }
        }
    }
    namespaces.insert("xlink".into(), XLINK_NAMESPACE.into());
    let declarations: String = namespaces
        .iter()
        .map(|(prefix, uri)| format!(" xmlns:{prefix}=\"{}\"", escape(uri)))
        .collect();

    let mut body = String::new();
    body.push_str("<defs>");
    for style in &styles {
        body.push_str(&text[style.range()]);
    }
    for node in &copied {
        body.push_str(&text[node.range()]);
    }
    body.push_str("</defs>");
    let root_attributes = attributes(root, &VIEWPORT);
    let mut closers = 0;
    if !root_attributes.is_empty() {
        body.push_str(&format!("<g{root_attributes}>"));
        closers += 1;
    }
    let mut transforms = Vec::new();
    for ancestor in &ancestors {
        if let Some(transform) = ancestor.attribute("transform") {
            transforms.push(transform.to_owned());
        }
        body.push_str(&format!("<g{}>", attributes(*ancestor, &[])));
        closers += 1;
    }
    body.push_str(&text[target.range()]);
    body.push_str(&"</g>".repeat(closers));

    // The area it draws, in the source's user units.
    let source_box = root
        .attribute("viewBox")
        .and_then(|value| svgtypes::ViewBox::from_str(value).ok())
        .map(|view| [view.x, view.y, view.w, view.h]);
    let length = |name: &str| {
        root.attribute(name)
            .and_then(|value| svgtypes::Length::from_str(value).ok())
            .filter(|length| length.unit != svgtypes::LengthUnit::Percent && length.number > 0.0)
            .map_or(100.0, |length| length.number)
    };
    let view = source_box.unwrap_or([0.0, 0.0, length("width"), length("height")]);
    let probe = format!(
        "<svg xmlns=\"{SVG_NAMESPACE}\"{declarations} width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">{body}</svg>",
        view[2], view[3], view[0], view[1], view[2], view[3]
    );
    let options = crate::reverse::system_render_options();
    let tree = usvg::Tree::from_data(probe.as_bytes(), &options).map_err(|problem| {
        Error::InvalidInput(format!("the cut-out cannot be drawn: {problem}"))
    })?;
    if !tree.root().has_children() {
        return Err(Error::InvalidInput(format!("{id:?} draws nothing")));
    }
    let layer = tree.root().abs_layer_bounding_box();
    let scale_x = view[2] / f64::from(tree.size().width());
    let scale_y = view[3] / f64::from(tree.size().height());
    let view_box = [
        view[0] + f64::from(layer.x()) * scale_x,
        view[1] + f64::from(layer.y()) * scale_y,
        f64::from(layer.width()) * scale_x,
        f64::from(layer.height()) * scale_y,
    ];
    if !view_box.iter().all(|value| value.is_finite()) || view_box[2] <= 0.0 || view_box[3] <= 0.0 {
        return Err(Error::InvalidInput(format!("{id:?} draws nothing")));
    }
    let [x, y, width, height] = view_box.map(number);
    let svg = format!(
        "<svg xmlns=\"{SVG_NAMESPACE}\"{declarations} width=\"{width}\" height=\"{height}\" viewBox=\"{x} {y} {width} {height}\">{body}</svg>\n"
    );
    Ok(ExtractedAsset {
        svg,
        element: id.to_owned(),
        view_box,
        transforms,
        wrapped_in: ancestors.len(),
        dependencies,
        styles: styles.len(),
        external,
        missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_box_numbers_keep_three_decimals_and_stay_readable_svg() {
        assert_eq!(number(12.3456), "12.346");
        assert_eq!(number(0.0625), "0.063");
        assert_eq!(number(3.0), "3");
        assert_eq!(number(-0.0004), "0");
        // These were written as `NaN` and `inf`, which no SVG reader accepts.
        assert_eq!(number(f64::NAN), "0");
        assert_eq!(number(f64::INFINITY), "0");
        assert_eq!(number(f64::NEG_INFINITY), "0");
    }

    #[test]
    fn refuses_definitions_the_root_and_unknown_ids() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs><linearGradient id="g"/></defs><rect id="r" width="5" height="5" fill="url(#g)"/></svg>"##;
        assert!(extract_asset(svg, "g").is_err());
        assert!(extract_asset(svg, "nothing").is_err());
        let cut = extract_asset(svg, "r").unwrap();
        assert_eq!(cut.dependencies.len(), 1);
        assert_eq!(cut.view_box, [0.0, 0.0, 5.0, 5.0]);
    }
}
