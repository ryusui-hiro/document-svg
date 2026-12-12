//! Symbol and Wingdings characters as Unicode.
//!
//! Word and PowerPoint write a character in the Symbol or Wingdings font as
//! that font's own code, often moved to the private use area (`U+F0B7` for
//! Word's default bullet) or as an ordinary letter that the font draws as a
//! picture (`§` is a small square in Wingdings, `Ø` an arrowhead, `ü` a check
//! mark). Without the font these showed as an empty box or as the letter
//! itself, so they are swapped for the Unicode character the font draws.

/// The text that `text`, written in `font`, shows; `None` when `font` is not
/// Symbol or Wingdings. Codes the tables below do not know are kept as they
/// are.
pub(crate) fn symbol_font_text(font: &str, text: &str) -> Option<String> {
    let table: fn(u32) -> Option<char> = match normalized_font(font).as_str() {
        "symbol" => symbol_character,
        "wingdings" => wingdings_character,
        _ => return None,
    };
    Some(
        text.chars()
            .map(|character| {
                let code = u32::from(character);
                let code = if (0xF020..=0xF0FF).contains(&code) {
                    code - 0xF000
                } else {
                    code
                };
                if code > 0xFF {
                    return character;
                }
                table(code).unwrap_or(character)
            })
            .collect(),
    )
}

/// The text of a list bullet written in `font`. A bullet in the private use
/// area with no font named is read as Symbol, the font of Word's default
/// bullet `U+F0B7`.
pub(crate) fn symbol_font_bullet(font: Option<&str>, text: &str) -> String {
    if let Some(mapped) = font.and_then(|font| symbol_font_text(font, text)) {
        return mapped;
    }
    if font.is_none()
        && text
            .chars()
            .any(|character| ('\u{F020}'..='\u{F0FF}').contains(&character))
    {
        return symbol_font_text("Symbol", text).unwrap_or_else(|| text.to_owned());
    }
    text.to_owned()
}

fn normalized_font(font: &str) -> String {
    font.chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Adobe's Symbol encoding: Greek letters, mathematical signs and arrows.
fn symbol_character(code: u32) -> Option<char> {
    const UPPER: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
    const LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
    let character = match code {
        0x41..=0x5A => UPPER.chars().nth((code - 0x41) as usize)?,
        0x61..=0x7A => LOWER.chars().nth((code - 0x61) as usize)?,
        0x22 => '∀',
        0x24 => '∃',
        0x27 => '∍',
        0x2A => '∗',
        0x2D => '−',
        0x40 => '≅',
        0x5C => '∴',
        0x5E => '⊥',
        0x7E => '∼',
        0xA1 => 'ϒ',
        0xA2 => '′',
        0xA3 => '≤',
        0xA4 => '⁄',
        0xA5 => '∞',
        0xA6 => 'ƒ',
        0xA7 => '♣',
        0xA8 => '♦',
        0xA9 => '♥',
        0xAA => '♠',
        0xAB => '↔',
        0xAC => '←',
        0xAD => '↑',
        0xAE => '→',
        0xAF => '↓',
        0xB0 => '°',
        0xB1 => '±',
        0xB2 => '″',
        0xB3 => '≥',
        0xB4 => '×',
        0xB5 => '∝',
        0xB6 => '∂',
        0xB7 => '•',
        0xB8 => '÷',
        0xB9 => '≠',
        0xBA => '≡',
        0xBB => '≈',
        0xBC => '…',
        0xC5 => '⊕',
        0xC6 => '∅',
        0xC7 => '∩',
        0xC8 => '∪',
        0xD0 => '∠',
        0xD1 => '∇',
        0xD5 => '∏',
        0xD6 => '√',
        0xD7 => '⋅',
        0xD8 => '¬',
        0xD9 => '∧',
        0xDA => '∨',
        0xDB => '⇔',
        0xDC => '⇐',
        0xDD => '⇑',
        0xDE => '⇒',
        0xDF => '⇓',
        0xE0 => '◊',
        0xE5 => '∑',
        0xF2 => '∫',
        // The rest of ASCII (digits, brackets, `+`, `=` …) is the same.
        0x20..=0x7E => char::from_u32(code)?,
        _ => return None,
    };
    Some(character)
}

/// The Wingdings characters that documents use most: bullets, boxes, check
/// marks, arrows and a few pictures.
fn wingdings_character(code: u32) -> Option<char> {
    Some(match code {
        0x22 => '✂',
        0x28 => '☎',
        0x2A => '✉',
        0x46 => '☞',
        0x4A => '☺',
        0x4C => '☹',
        0x6C => '●',
        0x6D => '❍',
        0x6E => '■',
        0x6F => '□',
        0x71 => '❑',
        0x72 => '❒',
        0x74 => '⧫',
        0x75 => '◆',
        0x76 => '❖',
        0x77 => '⬥',
        0xA1 => '○',
        0xA7 => '▪',
        0xA8 => '◻',
        0xD8 => '➢',
        0xE8 => '➔',
        0xF0 => '⇨',
        0xFB => '✗',
        0xFC => '✓',
        0xFD => '☒',
        0xFE => '☑',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_symbol_and_wingdings_codes_as_unicode() {
        assert_eq!(symbol_font_text("Symbol", "\u{F0B7}").unwrap(), "•");
        assert_eq!(symbol_font_text("Symbol", "a+b").unwrap(), "α+β");
        assert_eq!(symbol_font_text("Wingdings", "§").unwrap(), "▪");
        assert_eq!(symbol_font_text("Wingdings", "Ø").unwrap(), "➢");
        assert_eq!(symbol_font_text("Wingdings", "\u{F0FC}").unwrap(), "✓");
        assert_eq!(symbol_font_text("Wingdings", "\u{F06C}").unwrap(), "●");
        // Codes the table does not know stay as they are.
        assert_eq!(
            symbol_font_text("Wingdings", "\u{F031}").unwrap(),
            "\u{F031}"
        );
        assert_eq!(symbol_font_text("Arial", "§"), None);
        assert_eq!(symbol_font_text("Wingdings 2", "P"), None);

        assert_eq!(symbol_font_bullet(Some("Courier New"), "o"), "o");
        assert_eq!(symbol_font_bullet(None, "\u{F0B7}"), "•");
        assert_eq!(symbol_font_bullet(None, "•"), "•");
    }
}
