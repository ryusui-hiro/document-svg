//! Where a line of Japanese or Chinese text may break (kinsoku).

/// Whether a line may end with `before` and the next one start with `after`,
/// with no space between them. Lines break around kana, ideographs and
/// full-width forms, but not before closing punctuation, small kana and the
/// long vowel mark, nor after an opening bracket.
pub(super) fn breaks_between(before: char, after: char) -> bool {
    (is_cjk(before) || is_cjk(after))
        && !NO_LINE_START.contains(after)
        && !NO_LINE_END.contains(before)
}

/// The same as Word does it: unless the file asks for the `strict` rules,
/// small kana, the long vowel mark and dots may start a line.
pub(super) fn word_breaks_between(before: char, after: char, strict: bool) -> bool {
    let dots = matches!(after, '…' | '‥');
    let after = if !strict
        && LOOSE_LINE_START.contains(after)
        && (!dots || (is_cjk(before) && before != after))
    {
        'あ'
    } else {
        after
    };
    breaks_between(before, after) && !matches!(after, '℃' | '°' | '′' | '″' | '‰' | '￠' | '¢')
}

const LOOSE_LINE_START: &str = "ーぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ〜～…‥";

/// Whether Office lets the character hang past the end of a full line
/// instead of moving the character before it to the next one.
pub(super) fn hangs(character: char) -> bool {
    matches!(character, '、' | '。' | '，' | '．')
}

const NO_LINE_START: &str = "、。，．・：；？！ー）」』】〕〉》｝］〙〗”’ゝゞヽヾ々ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ〜～…‥％)]},.!?:;%";
const NO_LINE_END: &str = "（「『【〔〈《｛［〘〖“‘([{";

fn is_cjk(character: char) -> bool {
    matches!(character as u32,
        0x2E80..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF)
}
