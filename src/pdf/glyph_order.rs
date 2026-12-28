//! The glyph numbers of common TrueType fonts, for a PDF that shows text by
//! glyph number and carries neither the font nor a map to Unicode.
//!
//! Such a file (`/Encoding /Identity-H` on a CIDFontType2 with no
//! `/FontFile2` and no `/ToUnicode`) can only be read by someone who has the
//! font. Printer drivers and report generators wrote many of them. The
//! numbers do not depend on the file: Arial, Times New Roman and Courier New
//! keep one order, which is the standard Macintosh order of the `post` table
//! (without its two unused places) followed by the other letters of the
//! WGL4 set. It was read back from the `/ToUnicode` maps of public PDFs that
//! embed these fonts with their original glyph numbers; Arial and Times New
//! Roman agree on every glyph below.

/// The characters of glyphs 3 and up.
const CORE_FONT_GLYPHS: &str = "\
\u{20}!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]\
^_`abcdefghijklmnopqrstuvwxyz{|}~ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõú\
ùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€\
‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔÒÚÛÙıˆ˜ˉ˘˙˚¸˝˛ˇŁłŠšŽž¦ÐðÝýÞþ−×¹²³½¼¾₣ĞğİŞş\
ĆćČčđ¯·ĂăĄąĎďĐĘęĚěĹĺĽľĿŀŃńŇňŐőŔŕŘřŚśŢţŤťŮůŰűŹźŻżΓΘΦαδεστφ‗‼ⁿ₧←\
↑→↓↔↕↨∟∩≡⌂⌐⌠⌡─│┌┐└┘├┤┬┴┼═║╒╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡╢╣╤╥╦╧╨╩╪╫╬▀▄█▌▐░▒▓■\
▬▲►▼◄○◘◙☺☻☼♀♂♠♣♥♦♪♫Ĳĳŉ′″℅ℓ□▪▫●◦ĀāĈĉĊċĒēĔĕĖėĜĝĠġĢģĤĥĦħĨĩĪīĬĭĮįĴ\
ĵĶķĸĻļŅņŊŋŌōŎŏŖŗŜŝŦŧŨũŪūŬŭŲųŴŵŶŷſǺǻǼǽǾǿ·ẀẁẂẃẄẅỲỳ‛‾₤℮⅛⅜⅝⅞΄΅ΆΈ\
ΉΊΌΎΏΐΑΒΔΕΖΗΙΚΛΜΝΞΟΠΡΣΤΥΧΨΩΪΫάέήίΰβγζηθικλμνξορςυχψωϊϋόύώЁЂЃЄЅ\
ІЇЈЉЊЋЌЎЏАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдежзийклмнопрстуф\
хцчшщъыьэюяёђѓєѕіїјљњћќўџҐґ―№π";

/// The glyph of the space, the first that shows a character.
const FIRST_GLYPH: u32 = 3;
/// Glyph of `~`, the last ASCII character.
const LAST_ASCII_GLYPH: u32 = 97;

/// How far a font's glyph numbers are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GlyphOrder {
    /// The fonts the table was read from.
    Core,
    /// The ASCII part alone, which nearly every TrueType font starts with:
    /// `.notdef`, `.null`, `nonmarkingreturn`, then the space and on.
    Ascii,
}

impl GlyphOrder {
    /// The order of the font of this name, or `None` where the numbers are
    /// known to be others: the ClearType fonts of Office 2007 number their
    /// glyphs from `A`, not from the space.
    pub(super) fn of_font(base_font: &str) -> Option<Self> {
        let name = base_font
            .rsplit('+')
            .next()
            .unwrap_or_default()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .flat_map(char::to_lowercase)
            .collect::<String>();
        const OTHER_ORDERS: [&str; 8] = [
            "calibri",
            "cambria",
            "candara",
            "consolas",
            "constantia",
            "corbel",
            "aptos",
            "bahnschrift",
        ];
        if OTHER_ORDERS.iter().any(|other| name.starts_with(other)) {
            return None;
        }
        let core = ["arial", "timesnewroman", "couriernew"]
            .iter()
            .any(|core| name.starts_with(core))
            && !name.contains("unicode");
        Some(if core { Self::Core } else { Self::Ascii })
    }

    /// Each glyph number with its character.
    pub(super) fn characters(self) -> impl Iterator<Item = (u32, char)> {
        let last = match self {
            Self::Core => u32::MAX,
            Self::Ascii => LAST_ASCII_GLYPH,
        };
        (FIRST_GLYPH..)
            .zip(CORE_FONT_GLYPHS.chars())
            .take_while(move |(glyph, _)| *glyph <= last)
            .filter(|(_, character)| *character != '\0')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(order: GlyphOrder, glyphs: &[u32]) -> String {
        glyphs
            .iter()
            .map(|glyph| {
                order
                    .characters()
                    .find(|(number, _)| number == glyph)
                    .map_or('?', |(_, character)| character)
            })
            .collect()
    }

    #[test]
    fn reads_the_glyph_numbers_of_the_core_fonts() {
        let order = GlyphOrder::of_font("ABCDEF+Arial,Bold").unwrap();
        assert_eq!(order, GlyphOrder::Core);
        assert_eq!(text(order, &[0x27, 0x28, 0x36, 0x26]), "DESC");
        assert_eq!(
            text(order, &[0xb3, 0x24, 0xb4, 0xb5, 0xb6]),
            "\u{201c}A\u{201d}\u{2018}\u{2019}"
        );
        // The accented letters of the top row of a Czech keyboard.
        assert_eq!(
            text(order, &[268, 227, 254, 284, 229, 234, 105, 116, 112]),
            "ěščřžýáíé"
        );
    }

    #[test]
    fn knows_only_ascii_of_other_fonts_and_nothing_of_cleartype_fonts() {
        let order = GlyphOrder::of_font("CenturyGothic,Bold").unwrap();
        assert_eq!(text(order, &[0x27, 0x62]), "D?");
        assert_eq!(GlyphOrder::of_font("Calibri"), None);
        assert_eq!(
            GlyphOrder::of_font("ArialUnicodeMS"),
            Some(GlyphOrder::Ascii)
        );
    }
}
