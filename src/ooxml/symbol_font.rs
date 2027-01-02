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
        "wingdings2" => wingdings_2_character,
        "wingdings3" => wingdings_3_character,
        "webdings" => webdings_character,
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

/// What a sign of a symbol font is drawn with.
pub(crate) struct Drawn {
    pub(crate) font_family: &'static str,
    /// How much larger than in the symbol font the text is.
    pub(crate) scale: f64,
    /// How far it is raised, as a share of the size in the symbol font.
    pub(crate) raised: f64,
}

/// How to draw `shown`, the character that stands for a sign of `font`, as
/// large and as high as that font has it. Arial has these signs, and so has
/// Liberation Sans in the same size; those of other fonts differ much.
pub(crate) fn drawn_as(font: &str, shown: &str) -> Option<Drawn> {
    // The side of the sign and its middle above the baseline, and the same in
    // Arial, as shares of the font size.
    let ((side, middle), (side_in_arial, middle_in_arial)) =
        match (normalized_font(font).as_str(), shown) {
            ("symbol", "•") => ((0.357, 0.282), (0.271, 0.332)),
            ("wingdings", "■") => ((0.579, 0.361), (0.484, 0.299)),
            ("wingdings", "●") => ((0.579, 0.361), (0.430, 0.282)),
            ("wingdings", "▪") => ((0.290, 0.361), (0.248, 0.311)),
            _ => return None,
        };
    let scale = side / side_in_arial;
    Some(Drawn {
        font_family: "Arial, 'Liberation Sans', sans-serif",
        scale,
        raised: middle - middle_in_arial * scale,
    })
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
        0x21 => '✎',
        0x22 => '✂',
        0x23 => '✁',
        0x24 => '👓',
        0x25 => '🔔',
        0x26 => '📖',
        0x27 => '🕯',
        0x28 => '☎',
        0x29 => '✆',
        0x2A => '✉',
        0x2B => '✉',
        0x2C => '📪',
        0x2D => '📫',
        0x2E => '📬',
        0x2F => '📭',
        0x30 => '📁',
        0x31 => '📂',
        0x32 => '📄',
        0x33 => '📄',
        0x34 => '📑',
        0x35 => '🗄',
        0x36 => '⌛',
        0x37 => '⌨',
        0x38 => '🖰',
        0x39 => '🖲',
        0x3A => '💻',
        0x3B => '💽',
        0x3C => '💾',
        0x3D => '💾',
        0x3E => '✇',
        0x3F => '✍',
        0x40 => '✍',
        0x41 => '✌',
        0x42 => '👌',
        0x43 => '👍',
        0x44 => '👎',
        0x45 => '☜',
        0x46 => '☞',
        0x47 => '☝',
        0x48 => '☟',
        0x49 => '✋',
        0x4A => '☺',
        0x4B => '😐',
        0x4C => '☹',
        0x4D => '💣',
        0x4E => '☠',
        0x4F => '⚐',
        0x50 => '⚑',
        0x51 => '✈',
        0x52 => '☼',
        0x53 => '💧',
        0x54 => '❄',
        0x55 => '✝',
        0x56 => '✞',
        0x57 => '✠',
        0x58 => '✠',
        0x59 => '✡',
        0x5A => '☪',
        0x5B => '☯',
        0x5C => 'ॐ',
        0x5D => '☸',
        0x5E => '♈',
        0x5F => '♉',
        0x60 => '♊',
        0x61 => '♋',
        0x62 => '♌',
        0x63 => '♍',
        0x64 => '♎',
        0x65 => '♏',
        0x66 => '♐',
        0x67 => '♑',
        0x68 => '♒',
        0x69 => '♓',
        0x6A => '&',
        0x6B => '&',
        0x6C => '●',
        0x6D => '❍',
        0x6E => '■',
        0x6F => '□',
        0x70 => '□',
        0x71 => '❑',
        0x72 => '❒',
        0x73 => '⬧',
        0x74 => '⧫',
        0x75 => '◆',
        0x76 => '❖',
        0x77 => '⬥',
        0x78 => '⌧',
        0x79 => '⍓',
        0x7A => '⌘',
        0x7B => '❀',
        0x7C => '✿',
        0x7D => '❝',
        0x7E => '❞',
        0x80 => '⓪',
        0x81 => '①',
        0x82 => '②',
        0x83 => '③',
        0x84 => '④',
        0x85 => '⑤',
        0x86 => '⑥',
        0x87 => '⑦',
        0x88 => '⑧',
        0x89 => '⑨',
        0x8A => '⑩',
        0x8B => '⓿',
        0x8C => '❶',
        0x8D => '❷',
        0x8E => '❸',
        0x8F => '❹',
        0x90 => '❺',
        0x91 => '❻',
        0x92 => '❼',
        0x93 => '❽',
        0x94 => '❾',
        0x95 => '❿',
        0x9E => '·',
        0x9F => '•',
        0xA0 => '▪',
        0xA1 => '○',
        0xA2 => '○',
        0xA3 => '○',
        0xA4 => '◉',
        0xA5 => '◎',
        0xA6 => '❍',
        0xA7 => '▪',
        0xA8 => '◻',
        0xA9 => '▴',
        0xAA => '✦',
        0xAB => '★',
        0xAC => '✶',
        0xAD => '✴',
        0xAE => '✹',
        0xAF => '✵',
        0xB0 => '⌖',
        0xB1 => '⌖',
        0xB2 => '⟡',
        0xB3 => '⌑',
        0xB5 => '✪',
        0xB6 => '✰',
        0xB7 => '🕐',
        0xB8 => '🕑',
        0xB9 => '🕒',
        0xBA => '🕓',
        0xBB => '🕔',
        0xBC => '🕕',
        0xBD => '🕖',
        0xBE => '🕗',
        0xBF => '🕘',
        0xC0 => '🕙',
        0xC1 => '🕚',
        0xC2 => '🕛',
        0xC3 => '↲',
        0xC4 => '↳',
        0xC5 => '↰',
        0xC6 => '↱',
        0xC7 => '↩',
        0xC8 => '↪',
        0xC9 => '⤴',
        0xCA => '⤵',
        0xD5 => '⌫',
        0xD6 => '⌦',
        0xD7 => '⮘',
        0xD8 => '➢',
        0xD9 => '⮙',
        0xDA => '⮛',
        0xDB => '⮈',
        0xDC => '➲',
        0xDD => '⮉',
        0xDE => '⮋',
        0xDF => '←',
        0xE0 => '→',
        0xE1 => '↑',
        0xE2 => '↓',
        0xE3 => '↖',
        0xE4 => '↗',
        0xE5 => '↙',
        0xE6 => '↘',
        0xE7 => '⬅',
        0xE8 => '➔',
        0xE9 => '⬆',
        0xEA => '⬇',
        0xEB => '↖',
        0xEC => '↗',
        0xED => '↙',
        0xEE => '↘',
        0xEF => '⇦',
        0xF0 => '⇨',
        0xF1 => '⇧',
        0xF2 => '⇩',
        0xF3 => '⇔',
        0xF4 => '⇳',
        0xF5 => '⬁',
        0xF6 => '⬀',
        0xF7 => '⬃',
        0xF8 => '⬂',
        0xF9 => '▭',
        0xFA => '▫',
        0xFB => '✗',
        0xFC => '✓',
        0xFD => '☒',
        0xFE => '☑',
        _ => return None,
    })
}

/// The nearest character that fonts on other machines hold.
fn wingdings_2_character(code: u32) -> Option<char> {
    Some(match code {
        0x21 => '✒',
        0x22 => '✒',
        0x23 => '✎',
        0x24 => '✎',
        0x2A => '☎',
        0x4F => '✗',
        0x50 => '✓',
        0x51 => '☒',
        0x52 => '☑',
        0x53 => '☒',
        0x54 => '☒',
        0x55 => '⊗',
        0x56 => '🛇',
        0x57 => '⦸',
        0x69 => '⓪',
        0x6A => '①',
        0x6B => '②',
        0x6C => '③',
        0x6D => '④',
        0x6E => '⑤',
        0x6F => '⑥',
        0x70 => '⑦',
        0x71 => '⑧',
        0x72 => '⑨',
        0x73 => '⑩',
        0x74 => '⓿',
        0x75 => '❶',
        0x76 => '❷',
        0x77 => '❸',
        0x78 => '❹',
        0x79 => '❺',
        0x7A => '❻',
        0x7B => '❼',
        0x7C => '❽',
        0x7D => '❾',
        0x7E => '❿',
        0x94 => '⋅',
        0x95 => '∙',
        0x96 => '•',
        0x97 => '●',
        0x98 => '●',
        0x99 => '○',
        0x9A => '◯',
        0x9B => '◉',
        0x9C => '⊙',
        0x9D => '⦿',
        0x9E => '▫',
        0x9F => '▪',
        0xA0 => '◾',
        0xA1 => '■',
        0xA2 => '□',
        0xA3 => '□',
        0xA4 => '❏',
        0xA5 => '◻',
        0xA6 => '◼',
        0xA7 => '▣',
        0xA8 => '◘',
        0xA9 => '◈',
        0xAC => '⬩',
        0xAD => '⬥',
        0xAE => '◇',
        0xAF => '◈',
        0xB0 => '◈',
        0xB1 => '◆',
        0xB2 => '◈',
        0xB3 => '◇',
        0xB4 => '◇',
        0xB5 => '⬪',
        0xB6 => '⬧',
        0xB7 => '◊',
        0xB8 => '◊',
        0xB9 => '◖',
        0xBA => '◗',
        0xBD => '■',
        0xBE => '◆',
        0xBF => '⬟',
        0xC0 => '⬟',
        0xC1 => '⬣',
        0xC2 => '⬢',
        0xC3 => '⬢',
        0xC4 => '⬢',
        0xC5 => '+',
        0xC6 => '+',
        0xC7 => '+',
        0xC8 => '+',
        0xC9 => '+',
        0xCA => '+',
        0xCB => '+',
        0xCC => '×',
        0xCD => '×',
        0xCE => '×',
        0xCF => '×',
        0xD0 => '×',
        0xD1 => '×',
        0xD9 => '✱',
        0xDF => '✱',
        0xE0 => '✱',
        0xE1 => '✳',
        0xE2 => '✳',
        0xE3 => '✳',
        0xE4 => '✴',
        0xE5 => '✦',
        0xE6 => '✦',
        0xE7 => '★',
        0xE8 => '✶',
        0xE9 => '✴',
        0xEA => '✹',
        0xEB => '✷',
        0xEC => '✷',
        0xED => '✹',
        0xEE => '✹',
        0xEF => '✦',
        0xF0 => '✦',
        0xF1 => '✯',
        0xF2 => '✶',
        0xF3 => '✹',
        0xF6 => '※',
        0xF7 => '⁂',
        _ => return None,
    })
}

/// The nearest character that fonts on other machines hold.
fn wingdings_3_character(code: u32) -> Option<char> {
    Some(match code {
        0x21 => '←',
        0x22 => '→',
        0x23 => '↑',
        0x24 => '↓',
        0x25 => '↖',
        0x26 => '↗',
        0x27 => '↙',
        0x28 => '↘',
        0x29 => '↔',
        0x2A => '↕',
        0x30 => '↰',
        0x31 => '↱',
        0x32 => '↲',
        0x33 => '↳',
        0x66 => '←',
        0x67 => '→',
        0x68 => '↑',
        0x69 => '↓',
        0x6A => '↖',
        0x6B => '↗',
        0x6C => '↙',
        0x6D => '↘',
        0x70 => '▲',
        0x71 => '▼',
        0x72 => '△',
        0x73 => '▽',
        0x74 => '◀',
        0x75 => '▶',
        0x76 => '◁',
        0x77 => '▷',
        0x78 => '◣',
        0x79 => '◢',
        0x7A => '◤',
        0x7B => '◥',
        0x7C => '◀',
        0x7D => '▶',
        0x7E => '▲',
        0x80 => '▼',
        0x81 => '▲',
        0x82 => '▼',
        0x83 => '◀',
        0x84 => '▶',
        0xC6 => '←',
        0xC7 => '→',
        0xC8 => '↑',
        0xC9 => '↓',
        0xCA => '↖',
        0xCB => '↗',
        0xCC => '↙',
        0xCD => '↘',
        0xDC => '↖',
        0xDD => '↗',
        0xDE => '↘',
        0xDF => '↙',
        0xF0 => '⬅',
        _ => return None,
    })
}

/// The nearest character that fonts on other machines hold.
fn webdings_character(code: u32) -> Option<char> {
    Some(match code {
        0x33 => '◀',
        0x34 => '▶',
        0x35 => '▲',
        0x36 => '▼',
        0x37 => '⏪',
        0x38 => '⏩',
        0x39 => '⏮',
        0x3A => '⏭',
        0x3B => '⏸',
        0x3C => '⏹',
        0x3D => '⏺',
        0x59 => '♥',
        0x61 => '✔',
        0x63 => '□',
        0x67 => '■',
        0x69 => 'ℹ',
        0x6E => '●',
        0x72 => '✖',
        0x73 => '❓',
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
            symbol_font_text("Wingdings", "\u{F0FF}").unwrap(),
            "\u{F0FF}"
        );
        assert_eq!(symbol_font_text("Arial", "§"), None);
        assert_eq!(symbol_font_text("Wingdings 2", "P").unwrap(), "✓");
        assert_eq!(symbol_font_text("Wingdings 3", "\u{F07D}").unwrap(), "▶");
        assert_eq!(symbol_font_text("Webdings", "a").unwrap(), "✔");

        assert_eq!(symbol_font_bullet(Some("Courier New"), "o"), "o");
        assert_eq!(symbol_font_bullet(None, "\u{F0B7}"), "•");
        assert_eq!(symbol_font_bullet(None, "•"), "•");
    }
}
