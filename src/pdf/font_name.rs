//! Font names to CSS: cleaning a PDF font name of its subset tag, the CSS
//! font stack and style words, fallbacks for symbol fonts, and when text is
//! drawn as outlines instead.

pub(super) fn clean_font_name(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let name = name
        .split_once('+')
        .map_or(name.as_ref(), |(_, value)| value);
    match name {
        "ArialMT" => "Arial".into(),
        "Arial-BoldMT" => "Arial".into(),
        "Arial-ItalicMT" => "Arial".into(),
        "Arial-BoldItalicMT" => "Arial".into(),
        _ => name.replace([',', '-'], " "),
    }
}

pub(super) fn stable_pdf_symbol_fallback<'a>(family: &str, text: &'a str) -> Option<&'a str> {
    let normalized = family
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if !normalized.starts_with("wingdings") {
        return None;
    }
    match text {
        "\u{26ab}" => Some("\u{25cf}"),
        "\u{25c6}" | "\u{2713}" | "\u{27a2}" => Some(text),
        _ => None,
    }
}

pub(super) fn should_outline_pdf_text(
    requires_outline: bool,
    has_embedded_font: bool,
    explicit_fidelity_mode: bool,
) -> bool {
    requires_outline || (has_embedded_font && explicit_fidelity_mode)
}

pub(super) fn pdf_font_stack(family: &str) -> String {
    if family.contains(',') {
        return family.to_owned();
    }
    let normalized = family
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if normalized.contains("meiryo")
        || normalized.contains("msgothic")
        || normalized.contains("yugothic")
        || normalized.contains("gothic")
    {
        let hiragino = if normalized.contains("bold") {
            "Hiragino Sans W6"
        } else {
            "Hiragino Sans W3"
        };
        return format!(
            "'{family}', '{hiragino}', 'Hiragino Sans', 'Yu Gothic', YuGothic, sans-serif"
        );
    }
    if normalized.contains("mincho") {
        return format!("'{family}', 'Hiragino Mincho ProN', 'Yu Mincho', serif");
    }
    if normalized.contains("arial")
        || normalized.contains("calibri")
        || normalized.contains("trebuchet")
    {
        return format!("'{family}', Arial, Verdana, sans-serif");
    }
    // A PostScript name such as `Wingdings-Regular` or `Garamond,Bold`
    // becomes a family no installed font has, so a browser fell back to its
    // default font -- for a symbol font, letters instead of symbols. The
    // family without its style words follows as a fallback; weight and
    // style are set separately.
    let mut base = family.trim();
    while let Some((rest, last)) = base.rsplit_once(' ') {
        if !is_font_style_word(last) {
            break;
        }
        base = rest.trim_end();
    }
    // The standard 14 families (ISO 32000-1 9.6.2.2) are often not
    // installed under their PostScript names (Helvetica, Times and Courier
    // are absent on Windows and most Linux systems), so a stack without
    // a generic family fell back to the browser's default serif face:
    // Helvetica-Bold came out as a bold serif and Courier as proportional
    // text. Their metric-compatible stand-ins and generic family follow.
    let generic = {
        let base = base.to_ascii_lowercase();
        if base.starts_with("helvetica") {
            Some("Helvetica, Arial, 'Liberation Sans', sans-serif")
        } else if base.starts_with("times") {
            Some("'Times New Roman', Times, 'Liberation Serif', serif")
        } else if base.starts_with("courier") {
            Some("'Courier New', Courier, 'Liberation Mono', monospace")
        } else {
            None
        }
    };
    if let Some(generic) = generic {
        let rest = generic
            .split(", ")
            .filter(|entry| !entry.trim_matches('\'').eq_ignore_ascii_case(family.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        return format!("'{family}', {rest}");
    }
    if base != family.trim() && !base.is_empty() {
        return format!("'{family}', '{base}'");
    }
    family.to_owned()
}

fn is_font_style_word(word: &str) -> bool {
    [
        "regular",
        "roman",
        "normal",
        "book",
        "bold",
        "italic",
        "oblique",
        "bolditalic",
        "boldoblique",
        "semibold",
        "demibold",
        "light",
        "medium",
        "black",
    ]
    .contains(&word.to_ascii_lowercase().as_str())
}

pub(super) fn is_browser_font_family(family: &str) -> bool {
    let family = family.to_ascii_lowercase();
    // "symbol" and "zapfdingbats" are deliberately absent: this list only
    // ever matters for an *embedded* font (`requires_outline` is already
    // false for a non-embedded reference), and an embedded font merely
    // named "Symbol" or "ZapfDingbats" gives no guarantee it matches any
    // system font glyph-for-glyph. A word processor's own subsetted
    // "Symbol"-named font commonly encodes its glyphs at Private Use Area
    // code points that mean nothing outside that specific embedded font,
    // and trusting the name renders as a missing-glyph box everywhere the
    // literal PUA text is not backed by that exact font.
    [
        "arial",
        "helvetica",
        "times",
        "courier",
        "calibri",
        "cambria",
        "verdana",
        "georgia",
        "tahoma",
        "trebuchet",
        "meiryo",
        "yu gothic",
        "yugothic",
        "hiragino",
        "noto sans",
        "noto serif",
    ]
    .iter()
    .any(|candidate| family.contains(candidate))
}
