//! How Arabic letters join, for the widths that they have then.

use std::collections::HashMap;
use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;

/// The shapes of a letter: alone, at the end of a joined group, at its start
/// and inside it. Those that join only to the letter before have two.
type Shapes = Vec<char>;

static SHAPES: LazyLock<HashMap<String, Shapes>> = LazyLock::new(|| {
    let mut shapes = HashMap::<String, Shapes>::new();
    // Unicode lists the shapes of each letter in this order.
    for code in (0xfb50..=0xfbb1)
        .chain(0xfbd3..=0xfbe7)
        .chain(0xfbfc..=0xfbff)
        .chain(0xfe80..=0xfefc)
    {
        let Some(shape) = char::from_u32(code) else {
            continue;
        };
        let letters = shape.to_string().nfkd().nfc().collect::<String>();
        shapes.entry(letters).or_default().push(shape);
    }
    shapes
});

/// Whether `text` has letters that join.
pub(crate) fn joins(text: &str) -> bool {
    text.chars()
        .any(|character| matches!(character, '\u{620}'..='\u{6d3}'))
}

/// Whether `character` is an Arabic letter, the shape of one, or a mark or
/// digit that only such fonts have.
pub(super) fn is_letter(character: char) -> bool {
    matches!(character, '\u{60c}' | '\u{61b}' | '\u{61f}'..='\u{6d3}' | '\u{fb50}'..='\u{fbff}' | '\u{fe80}'..='\u{fefc}')
}

/// Whether a common font has no Arabic letters, and Word takes those of Arial.
pub(crate) fn is_lacked_by(plain_name: &str) -> bool {
    plain_name.starts_with("aptos")
        || matches!(
            plain_name,
            "bookantiqua"
                | "cambria"
                | "candara"
                | "centurygothic"
                | "constantia"
                | "corbel"
                | "garamond"
                | "georgia"
                | "trebuchetms"
                | "verdana"
        )
}

/// The shape of each letter of `text`. Lam and the alef after it make one sign
/// where `holds` says that the font has it; the alef becomes a joiner then,
/// which takes no room.
pub(super) fn joined(text: &str, holds: impl Fn(char) -> bool) -> Vec<char> {
    let characters = text.chars().collect::<Vec<_>>();
    let is_mark = |character: char| super::text_advance_factor(character) <= 0.0;
    let shapes = |character: char| SHAPES.get(character.encode_utf8(&mut [0; 4]) as &str);
    // A letter joins to the next one if it has shapes for that.
    let reaches_on = |character: char| {
        character == '\u{640}' || shapes(character).is_some_and(|shapes| shapes.len() >= 4)
    };
    let takes_up = |character: char| {
        character == '\u{640}' || shapes(character).is_some_and(|shapes| shapes.len() >= 2)
    };
    let mut output = characters.clone();
    let mut before: Option<char> = None;
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if is_mark(character) {
            index += 1;
            continue;
        }
        let next = (index + 1..characters.len()).find(|next| !is_mark(characters[*next]));
        let from = before.is_some_and(reaches_on) && takes_up(character);
        if character == '\u{644}'
            && let Some(alef) = next
            && let Some(signs) =
                SHAPES.get(&[character, characters[alef]].iter().collect::<String>())
            && let Some(sign) = signs.get(usize::from(from)).copied()
            && holds(sign)
        {
            output[index] = sign;
            output[alef] = '\u{200d}';
            before = Some(characters[alef]);
            index = alef + 1;
            continue;
        }
        let on = reaches_on(character) && next.is_some_and(|next| takes_up(characters[next]));
        if let Some(shape) = shapes(character)
            .and_then(|shapes| shapes.get(usize::from(from) + 2 * usize::from(on)))
            .copied()
            .filter(|shape| holds(*shape))
        {
            output[index] = shape;
        }
        before = Some(character);
        index += 1;
    }
    output
}

#[cfg(test)]
mod tests {
    use super::joined;

    #[test]
    fn letters_have_the_shape_of_their_place() {
        let shapes = |text: &str| joined(text, |_| true).into_iter().collect::<String>();
        // Alone, and at the start, inside and at the end of a word.
        assert_eq!(shapes("ب"), "\u{fe8f}");
        assert_eq!(shapes("ببب"), "\u{fe91}\u{fe92}\u{fe90}");
        // Dal joins only to the letter before it.
        assert_eq!(shapes("بدب"), "\u{fe91}\u{feaa}\u{fe8f}");
        // Lam and alef are one sign, also behind a letter that joins.
        assert_eq!(shapes("لا"), "\u{fefb}\u{200d}");
        assert_eq!(shapes("بلا"), "\u{fe91}\u{fefc}\u{200d}");
        // A mark does not part two letters.
        assert_eq!(shapes("ب\u{64e}ب"), "\u{fe91}\u{64e}\u{fe90}");
        // A font without the shapes has the letters.
        assert_eq!(joined("لا", |_| false), ['ل', 'ا']);
        assert_eq!(shapes("abc 12"), "abc 12");
    }
}
