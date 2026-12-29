use quick_xml::XmlVersion;
use quick_xml::events::BytesStart;
use quick_xml::events::attributes::Attribute;
use quick_xml::name::{Namespace, NamespaceResolver, ResolveResult};

/// The relationships namespace of Transitional OOXML (ECMA-376 / ISO 29500-4).
pub(crate) const RELATIONSHIPS_NAMESPACE: &[u8] =
    b"http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// The relationships namespace of Strict OOXML (ISO/IEC 29500-1).
pub(crate) const STRICT_RELATIONSHIPS_NAMESPACE: &[u8] =
    b"http://purl.oclc.org/ooxml/officeDocument/relationships";

pub(crate) fn local_name(name: &[u8]) -> &[u8] {
    name.rsplit(|byte| *byte == b':').next().unwrap_or(name)
}

/// The attribute's text, with XML entities resolved.
///
/// `Attribute::value` holds the raw, still-escaped bytes. Taking them verbatim
/// means an alt text of `R&amp;D` reaches the SVG writer as the literal
/// `R&amp;D`, which is escaped again and shows up as `R&amp;D` on screen.
fn attribute_text(item: &Attribute<'_>) -> String {
    // OOXML parts are XML 1.0; none of them carry a 1.1 declaration.
    item.normalized_value(XmlVersion::Implicit1_0).map_or_else(
        |_| String::from_utf8_lossy(item.value.as_ref()).into_owned(),
        |value| value.into_owned(),
    )
}

pub(crate) fn attribute(start: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    start
        .attributes()
        .with_checks(false)
        .flatten()
        .find_map(|item| (local_name(item.key.as_ref()) == name).then(|| attribute_text(&item)))
}

pub(crate) fn qualified_attribute(start: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    start
        .attributes()
        .with_checks(false)
        .flatten()
        .find_map(|item| (item.key.as_ref() == name).then(|| attribute_text(&item)))
}

/// An attribute in the OOXML relationships namespace, such as `r:id`, found
/// by namespace and local name rather than by its prefix.
///
/// A document may bind the relationships namespace to any prefix (`rel:id` is
/// as valid as `r:id`), so the prefix says nothing. An unprefixed `id` or an
/// `id` in some other namespace is a different attribute and is not returned.
pub(crate) fn relationship_attribute(
    resolver: &NamespaceResolver,
    start: &BytesStart<'_>,
    local: &[u8],
) -> Option<String> {
    start
        .attributes()
        .with_checks(false)
        .flatten()
        .find_map(|item| {
            let (namespace, name) = resolver.resolve_attribute(item.key);
            let in_relationships = matches!(
                namespace,
                ResolveResult::Bound(Namespace(uri))
                    if uri == RELATIONSHIPS_NAMESPACE || uri == STRICT_RELATIONSHIPS_NAMESPACE
            );
            (in_relationships && name.as_ref() == local).then(|| attribute_text(&item))
        })
}

pub(crate) fn parse_i64(value: Option<String>, default: i64) -> i64 {
    value
        .as_deref()
        .and_then(|value| {
            // Some programs write fractions where the format has whole
            // numbers, and Office takes them.
            value.parse().ok().or_else(|| {
                let number = value.parse::<f64>().ok()?;
                (value.contains('.') && number.abs() < 1e15).then_some(number.round() as i64)
            })
        })
        .unwrap_or(default)
}

pub(crate) fn parse_f64(value: Option<String>, default: f64) -> f64 {
    value
        .as_deref()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// An OOXML or ODF colour (`RRGGBB`, with or without `#`) as upper-case
/// `#RRGGBB`, read with the crate's shared colour reader; `fallback` for
/// anything else (`auto`, a short form, a name).
pub(crate) fn color_from_hex(value: &str, fallback: &str) -> String {
    match crate::svg::color::parse_rrggbb(value.trim()) {
        Some([red, green, blue]) => format!("#{red:02X}{green:02X}{blue:02X}"),
        None => fallback.to_owned(),
    }
}

#[cfg(test)]
mod color_tests {
    use super::color_from_hex;

    #[test]
    fn six_hex_digits_are_a_colour_and_anything_else_is_the_fallback() {
        assert_eq!(color_from_hex("1f4e79", "#000000"), "#1F4E79");
        assert_eq!(color_from_hex("#1F4E79", "#000000"), "#1F4E79");
        assert_eq!(color_from_hex("  1f4e79\n", "#000000"), "#1F4E79");
        for value in [
            "",
            "auto",
            "abc",
            "#abc",
            "FF1F4E79",
            "1f4e7",
            "1f4e7g",
            "+f4e79",
            "red",
            "rgb(1,2,3)",
            "##1F4E79",
            "ああ",
        ] {
            assert_eq!(color_from_hex(value, "#123456"), "#123456", "{value}");
        }
        assert_eq!(color_from_hex("auto", ""), "");
    }
}
