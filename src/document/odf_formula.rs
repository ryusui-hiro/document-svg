//! OpenDocument Formula (`.odf` package, `.fodf` flat XML) previews.
//!
//! LibreOffice Math stores a formula as presentation MathML in `content.xml`
//! of an ODF package whose `mimetype` is `application/vnd.oasis.opendocument.formula`.
//! The MathML is rendered by the shared MathML formula reader under the same
//! bounds. Package styles, settings, metadata, thumbnails and the StarMath
//! annotation are not reproduced.
//!
//! An ODF package carries `META-INF/manifest.xml`, which is also what marks a
//! COMBINE/OMEX archive, so the formula `mimetype` is checked before OMEX.

use std::borrow::Cow;
use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer, read_limited_file};
use crate::document::mathml::{
    FormulaSource, MAX_MATHML_BYTES, is_math_element, render_formula, xml_limits,
};
use crate::error::{Error, Result};
use crate::geospatial::xml_tree::{XmlElement, parse_xml_tree};
use crate::ooxml::{ZipLimits, ZipPackage};

const ODF_MIMETYPE_LIMIT: u64 = 256;

const FORMULA_MIMETYPES: [&str; 2] = [
    "application/vnd.oasis.opendocument.formula",
    "application/vnd.oasis.opendocument.formula-template",
];

const ODF_FORMULA_SOURCE: FormulaSource = FormulaSource {
    source_format: "odf",
    title: "OpenDocument Formula",
    description: "OpenDocument Formula content.xml presentation MathML is rendered as a bounded inert formula summary; package styles, settings and metadata are not reproduced",
};

const PACKAGE_WARNING: &str = "OpenDocument Formula: only the presentation MathML in content.xml is rendered; package styles, settings, metadata, thumbnails, the StarMath annotation and LibreOffice Math typesetting (font, size, spacing) are not reproduced";

/// Whether `path` is a ZIP package whose `mimetype` entry names an
/// OpenDocument formula.
pub(crate) fn looks_like_package(path: &Path) -> bool {
    let Some(mut package) = ZipPackage::sniff(path, ZipLimits::per_entry(ODF_MIMETYPE_LIMIT))
    else {
        return false;
    };
    package
        .read_limited("mimetype", ODF_MIMETYPE_LIMIT)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|mimetype| FORMULA_MIMETYPES.contains(&mimetype.trim()))
}

pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let flat = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("fodf"));
    let (bytes, context) = if flat {
        let bytes = read_limited_file(
            path,
            options.max_input_bytes.min(MAX_MATHML_BYTES),
            "OpenDocument Formula input",
        )?;
        (bytes, "OpenDocument Formula")
    } else {
        (
            read_package_content(path, options)?,
            "OpenDocument Formula content.xml",
        )
    };
    let root = parse_xml_tree(
        &strip_external_doctype(&bytes),
        &xml_limits(options),
        context,
    )
    .map_err(|error| match error {
        Error::Xml(error) => {
            Error::InvalidInput(format!("{context} is not well-formed XML: {error}"))
        }
        error => error,
    })?;
    let math = find_math(&root).ok_or_else(|| {
        Error::InvalidInput(format!(
            "{context} has no MathML <math> element (expected it as the root or under office:body/office:formula)"
        ))
    })?;
    render_formula(
        math,
        options,
        sink,
        &ODF_FORMULA_SOURCE,
        vec![PACKAGE_WARNING.into()],
    )
}

fn read_package_content(path: &Path, options: &ConvertOptions) -> Result<Vec<u8>> {
    let mut package = ZipPackage::open(path, options.max_zip_entry_bytes)?;
    let mimetype = package
        .read_optional_limited("mimetype", ODF_MIMETYPE_LIMIT)?
        .ok_or_else(|| {
            Error::InvalidInput("OpenDocument Formula package has no mimetype entry".into())
        })?;
    let mimetype = std::str::from_utf8(&mimetype)
        .map_err(|error| {
            Error::InvalidInput(format!(
                "OpenDocument Formula mimetype is not UTF-8: {error}"
            ))
        })?
        .trim();
    if !FORMULA_MIMETYPES.contains(&mimetype) {
        return Err(Error::InvalidInput(format!(
            "unsupported OpenDocument Formula mimetype '{mimetype}'"
        )));
    }
    if !package.contains("content.xml") {
        return Err(Error::InvalidInput(
            "OpenDocument Formula package has no content.xml".into(),
        ));
    }
    package.read_limited("content.xml", MAX_MATHML_BYTES)
}

/// The `<math>` element of a formula document: the root itself, as
/// LibreOffice writes `content.xml`, or `office:body/office:formula/math`, as
/// in a flat document or an `office:document-content` wrapper.
fn find_math(root: &XmlElement) -> Option<&XmlElement> {
    if is_math_element(root) {
        return Some(root);
    }
    if !matches!(root.name.as_str(), "document" | "document-content") {
        return None;
    }
    root.children_named("body")
        .flat_map(|body| body.children_named("formula"))
        .flat_map(|formula| formula.children.iter())
        .find(|child| is_math_element(child))
}

/// Blank out a `<!DOCTYPE …>` that only names an external DTD.
///
/// OpenOffice.org wrote `<!DOCTYPE math:math PUBLIC "…" "math.dtd">` at the
/// top of a formula's `content.xml`. The DTD is never fetched, and without an
/// internal subset the declaration defines no entities, so dropping it changes
/// nothing about how the document reads. A declaration with an internal
/// subset (`[ … ]`) is left for the XML reader to reject.
fn strip_external_doctype(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut position = if bytes.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    loop {
        while bytes
            .get(position)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            position += 1;
        }
        let rest = &bytes[position..];
        if rest.starts_with(b"<?") {
            let Some(end) = find(rest, b"?>") else {
                return Cow::Borrowed(bytes);
            };
            position += end + 2;
        } else if rest.starts_with(b"<!--") {
            let Some(end) = find(rest, b"-->") else {
                return Cow::Borrowed(bytes);
            };
            position += end + 3;
        } else if rest.starts_with(b"<!DOCTYPE") {
            break;
        } else {
            return Cow::Borrowed(bytes);
        }
    }
    let start = position;
    let mut quote = None;
    let mut index = start + b"<!DOCTYPE".len();
    while let Some(&byte) = bytes.get(index) {
        match (quote, byte) {
            (Some(open), _) if byte == open => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'[') => return Cow::Borrowed(bytes),
            (None, b'>') => {
                let mut stripped = bytes.to_vec();
                stripped[start..=index].fill(b' ');
                return Cow::Owned(stripped);
            }
            (None, _) => {}
        }
        index += 1;
    }
    Cow::Borrowed(bytes)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::strip_external_doctype;

    #[test]
    fn blanks_only_an_external_doctype() {
        let legacy = b"<?xml version=\"1.0\"?>\n<!DOCTYPE math:math PUBLIC \"-//OpenOffice.org//DTD Modified W3C MathML 1.01//EN\" \"math.dtd\">\n<math:math/>";
        let stripped = strip_external_doctype(legacy);
        assert!(!stripped.windows(9).any(|window| window == b"<!DOCTYPE"));
        assert_eq!(stripped.len(), legacy.len());
        assert!(stripped.ends_with(b"<math:math/>"));

        let internal = b"<!DOCTYPE math [<!ENTITY x \"y\">]><math/>";
        assert_eq!(&*strip_external_doctype(internal), &internal[..]);

        let later = b"<math/><!DOCTYPE math>";
        assert_eq!(&*strip_external_doctype(later), &later[..]);
    }
}
