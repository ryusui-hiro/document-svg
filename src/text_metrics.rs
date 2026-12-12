//! Text widths estimated without fonts, shared by every target.

/// Rough advance width of `text` at `size`: half an em for Latin letters and
/// digits, a full em for CJK and other wide characters. Good enough to find
/// text that runs off a page or out of its box, not to lay text out.
pub(crate) fn estimate_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|character| {
            if character.is_whitespace() {
                0.28
            } else if (character as u32) >= 0x1100 {
                1.0
            } else if character.is_ascii_uppercase() || "mwMW@%".contains(character) {
                0.65
            } else {
                0.52
            }
        })
        .sum::<f64>()
        * size
}
