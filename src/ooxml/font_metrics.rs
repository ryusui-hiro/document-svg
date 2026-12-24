//! How wide the Japanese fonts of Office set their text.
//!
//! The proportional ones (ＭＳ Ｐゴシック, ＭＳ Ｐ明朝, the HGP fonts) set kana
//! and punctuation narrower than the full em that other Japanese fonts give
//! them, by a sixth on average. Counted as full-width, their text wraps
//! before Office wraps it. The widths are thousandths of the font size, as
//! found in PDF files that Word, Excel and PowerPoint wrote.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::text_advance_factor;

/// ＭＳ Ｐゴシック.
const MS_P_GOTHIC: &str = "
\"523 #582 %714 &688 '218 (305 )305 *500 ,305 -500 .305 /500 0500 1500 2500 3500 4500
5500 6500 7500 8500 9500 :305 <500 =500 >500 ?582 @727 A664 B598 C699 D648 E566 F551
G680 H641 I246 J508 K613 L539 M742 N641 O707 P617 Q766 R602 S503 T625 U691 V663 W742
X656 Y625 [332 ]332 _305 a453 b500 c500 d500 e500 f254 g555 h500 i211 j285 k504 l211
m703 n500 o500 p500 r348 s414 t352 u469 v520 w602 x461 y477 z472 {352 }352 ’500 “500
”500 、664 。664 「500 」500 『500 』500 【500 】500 あ941 い945 う707 え902 お945
か1000 が1000 き793 ぎ852 く590 ぐ695 け945 げ855 こ797 ご895 さ766 ざ840 し766 じ777
す961 ず1000 せ1000 ぜ1000 そ922 ぞ895 た922 だ922 ち902 っ805 つ953 づ914 て902 で902
と766 ど883 な902 に941 ぬ949 ね1000 の1000 は1000 ば1000 ひ1000 び961 ふ988 ぶ1000
へ1000 べ1000 ほ917 ぼ894 ま891 み1000 む1000 め980 も805 や1000 ょ687 よ863 ら805 り746
る863 れ1000 ろ793 わ1000 を855 ん961 ァ750 ア898 ィ652 イ824 ウ941 ェ742 エ941 ォ809
オ934 カ809 ガ922 キ961 ギ895 ク805 グ883 ケ930 ゲ906 コ797 ゴ824 サ1000 ザ1000 シ898
ジ898 ス902 ズ902 セ914 ソ805 タ766 ダ922 チ910 ッ734 ツ840 テ887 デ961 ト648 ド707
ナ922 ニ910 ネ930 ノ707 ハ1000 バ1000 パ898 ヒ675 ビ863 ピ863 フ805 ブ945 プ883 ヘ941
ベ945 ペ1000 ホ883 ボ883 ポ953 マ902 ミ609 ム977 メ719 モ941 ャ805 ヤ938 ュ793 ユ961
ョ629 ラ809 リ746 ル1000 レ832 ロ863 ワ754 ン863 ヶ765 ・500 ー961 ＃1000 ％1000 ＆1000
（500 ）500 ＊1000 ＋1000 －1000 ．664 ／1000 ０660 １684 ２684 ３623 ４684 ５621 ６621
７660 ８660 ９660 ：500 ＜1000 ＝1000 ＞1000 ？1000 Ａ805 Ｂ715 Ｃ762 Ｄ715 Ｅ672 Ｆ617
Ｈ1000 Ｉ359 Ｊ602 Ｌ678 Ｎ691 Ｏ762 Ｐ664 Ｑ761 Ｒ727 Ｓ668 Ｔ719 Ｕ855 Ｖ758 Ｗ977
ａ578 ｂ586 ｅ543 ｇ656 ｈ613 ｉ195 ｌ188 ｍ875 ｎ613 ｏ574 ｒ414 ｓ570 ｔ418 ｗ781
ｘ519 ｙ496 ～1000 ､395 ｰ641 ｻ664 ｼ664 ｽ668 ﾃ703 ﾄ460 ﾈ648 ﾊ637 ﾌ625 ﾏ605
ﾑ727 ﾒ507 ﾘ512 ﾙ656 ﾛ547 ﾝ562 ﾞ250";

/// ＭＳ Ｐ明朝.
const MS_P_MINCHO: &str = "
\"523 #582 %714 &688 '218 (305 )305 *500 ,305 -500 .305 /500 0500 1500 2500 3500 4500
5500 6500 7500 8499 9500 :305 <500 =500 >500 ?582 @727 A664 B598 C699 D691 E597 F597
G680 H723 I289 J508 K613 L586 M801 N664 O765 P563 Q766 R602 S503 T625 U691 V663 W871
X656 Y625 [332 ]332 _305 a453 b500 c500 d500 e473 f254 g555 h500 i242 j285 k504 l242
m703 n500 o500 p500 r367 s414 t352 u469 v520 w602 x469 y477 z472 {352 }352 ’500 “500
”500 、664 。666 「500 」500 『500 』500 【500 】500 あ883 い953 う617 え898 お1000
か945 が949 き793 ぎ852 く645 ぐ695 け914 げ855 こ754 ご867 さ754 ざ840 し777 じ777
す1000 ず1000 せ1000 ぜ1000 そ922 ぞ895 た906 だ949 ち902 っ855 つ1000 づ914 て902 で943
と703 ど844 な902 に949 ぬ949 ね1000 の949 は969 ば1000 ひ1000 び1000 ふ988 ぶ1000
へ1000 べ1000 ほ917 ぼ894 ま824 み1000 む1000 め953 も758 や1000 ょ687 よ785 ら766 り641
る793 れ984 ろ793 わ953 を855 ん961 ァ750 ア891 ィ668 イ777 ウ801 ェ805 エ941 ォ809
オ941 カ809 ガ926 キ961 ギ895 ク746 グ883 ケ883 ゲ906 コ793 ゴ824 サ953 ザ961 シ902
ジ902 ス820 ズ902 セ930 ソ805 タ785 ダ922 チ965 ッ734 ツ840 テ902 デ1000 ト590 ド707
ナ922 ニ910 ネ922 ノ699 ハ1000 バ977 パ898 ヒ675 ビ852 ピ863 フ844 ブ945 プ945 ヘ941
ベ1000 ペ1000 ホ883 ボ883 ポ922 マ930 ミ609 ム863 メ676 モ941 ャ789 ヤ938 ュ793 ユ941
ョ598 ラ809 リ609 ル980 レ832 ロ785 ワ754 ン863 ヶ765 ・500 ー1000 ＃1000 ％1000 ＆1000
（500 ）500 ＊1000 ＋1000 －1000 ．664 ／1000 ０660 １621 ２621 ３623 ４621 ５621 ６621
７660 ８660 ９660 ：500 ＜1000 ＝1000 ＞1000 ？1000 Ａ805 Ｂ715 Ｃ762 Ｄ715 Ｅ672 Ｆ617
Ｈ1000 Ｉ359 Ｊ602 Ｌ678 Ｎ691 Ｏ762 Ｐ664 Ｑ761 Ｒ727 Ｓ668 Ｔ719 Ｕ855 Ｖ758 Ｗ977
ａ578 ｂ586 ｅ543 ｇ656 ｈ613 ｉ195 ｌ188 ｍ875 ｎ613 ｏ574 ｒ414 ｓ570 ｔ418 ｗ781
ｘ519 ｙ496 ～1000 ､395 ｰ641 ｻ664 ｼ664 ｽ668 ﾃ703 ﾄ460 ﾈ648 ﾊ637 ﾌ625 ﾏ605
ﾑ727 ﾒ507 ﾘ512 ﾙ656 ﾛ547 ﾝ562 ﾞ250";

/// HGPゴシックM, and near enough the other HGP fonts.
const HGP_GOTHIC: &str = "
\"523 #582 %714 &688 '218 (348 )348 *582 ,203 -582 .199 /582 0582 1582 2582 3582 4582
5582 6582 7582 8582 9582 :203 <582 =582 >582 ?582 @727 A660 B598 C621 D598 E551 F523
G633 H574 I176 J508 K613 L527 M707 N582 O637 P555 Q637 R582 S559 T598 U574 V629 W848
X613 Y633 [367 ]367 _332 a492 b500 c496 d500 e508 f383 g555 h473 i184 j285 k504 l176
m719 n469 o520 p492 r359 s484 t363 u469 v520 w723 x527 y508 z472 {352 }352 ’500 “500
”500 、664 。664 「500 」500 『500 』500 【500 】500 あ875 い875 う664 え867 お898
か938 が914 き820 ぎ852 く527 ぐ695 け867 げ855 こ746 ご820 さ738 ざ840 し707 じ707
す949 ず914 せ961 ぜ953 そ875 ぞ895 た875 だ859 ち801 っ797 つ891 づ914 て879 で855
と695 ど773 な918 に855 ぬ949 ね996 の898 は910 ば891 ひ922 び895 ふ988 ぶ984 へ961
べ965 ほ917 ぼ894 ま848 み969 む945 め898 も746 や934 ょ687 よ820 ら746 り582 る801
れ996 ろ793 わ949 を836 ん914 ァ781 ア859 ィ676 イ746 ウ773 ェ773 エ891 ォ824 オ934
カ809 ガ871 キ918 ギ895 ク754 グ883 ケ891 ゲ906 コ723 ゴ824 サ949 ザ949 シ844 ジ840
ス883 ズ895 セ887 ソ746 タ754 ダ863 チ895 ッ746 ツ840 テ898 デ902 ト500 ド555 ナ922
ニ891 ネ898 ノ617 ハ938 バ922 パ898 ヒ675 ビ742 ピ723 フ773 ブ855 プ840 ヘ941 ベ941
ペ941 ホ918 ボ883 ポ922 マ848 ミ652 ム930 メ695 モ898 ャ824 ヤ938 ュ828 ユ957 ョ598
ラ809 リ574 ル965 レ762 ロ688 ワ754 ン816 ヶ765 ・500 ー949 ＃1000 ％1000 ＆1000 （500
）500 ＊1000 ＋1000 －1000 ．664 ／1000 ０660 １660 ２660 ３660 ４660 ５660 ６660 ７660
８660 ９660 ：500 ＜1000 ＝1000 ＞1000 ？1000 Ａ793 Ｂ715 Ｃ746 Ｄ715 Ｅ672 Ｆ617 Ｈ688
Ｉ188 Ｊ602 Ｌ629 Ｎ691 Ｏ762 Ｐ664 Ｑ761 Ｒ727 Ｓ668 Ｔ719 Ｕ855 Ｖ758 Ｗ1000 ａ578
ｂ586 ｅ602 ｇ656 ｈ559 ｉ195 ｌ188 ｍ867 ｎ621 ｏ613 ｒ414 ｓ570 ｔ418 ｗ871 ｘ519
ｙ496 ～1000 ､395 ｰ426 ｻ664 ｼ664 ｽ668 ﾃ703 ﾄ460 ﾈ648 ﾊ637 ﾌ625 ﾏ605 ﾑ727
ﾒ507 ﾘ512 ﾙ656 ﾛ547 ﾝ562 ﾞ250";

/// メイリオ, whose Japanese characters are all full width.
const MEIRYO: &str = "
\"449 $621 &727 '259 (439 )439 +804 ,349 -439 .349 /449 0621 1621 2621 3621 4621 5621
6621 7621 8621 9621 :430 ;430 <804 =804 >804 A678 B673 C672 D749 E618 F571 G728 H743
I403 J444 K661 L557 M831 N741 O762 P596 Q762 R683 S635 T636 U729 V683 X669 Y631 Z651
[439 \\621 ]439 _621 a580 b608 c507 d608 e577 f335 g607 h618 i254 j329 k551 l254 m959
n618 o594 p608 q608 r413 s498 t379 u618 v566 w833 x556 y566 {600 |439 }600 »659 ×804
‘259 ≒804";

/// A kana or full-width letter the tables above leave out.
const OTHER_PROPORTIONAL: f64 = 0.85;

type Widths = HashMap<char, f64>;

fn table(source: &str) -> Widths {
    source
        .split_whitespace()
        .filter_map(|entry| {
            let mut rest = entry.chars();
            let character = rest.next()?;
            Some((character, rest.as_str().parse::<f64>().ok()? / 1_000.0))
        })
        .collect()
}

static P_GOTHIC: LazyLock<Widths> = LazyLock::new(|| table(MS_P_GOTHIC));
static P_MINCHO: LazyLock<Widths> = LazyLock::new(|| table(MS_P_MINCHO));
static HGP: LazyLock<Widths> = LazyLock::new(|| table(HGP_GOTHIC));
static MEIRYO_WIDTHS: LazyLock<Widths> = LazyLock::new(|| table(MEIRYO));

#[derive(Clone, Copy)]
enum Metrics {
    Proportional(&'static Widths),
    /// Full-width Japanese with letters of its own widths.
    Latin(&'static Widths),
    /// ＭＳ ゴシック and ＭＳ 明朝: every letter is half an em.
    Fixed,
}

/// The metrics of one font name, if it is one of those known here.
fn metrics(name: &str) -> Option<Metrics> {
    let name = name
        .trim()
        .trim_matches(['\'', '"'])
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            // Names are written in full-width letters or in plain ones.
            '\u{ff01}'..='\u{ff5e}' => {
                char::from_u32(u32::from(character) - 0xfee0).unwrap_or(character)
            }
            _ => character,
        })
        .collect::<String>()
        .to_lowercase();
    Some(match name.as_str() {
        "mspゴシック" | "mspgothic" | "ms-pgothic" => Metrics::Proportional(&P_GOTHIC),
        "msp明朝" | "mspmincho" | "ms-pmincho" => Metrics::Proportional(&P_MINCHO),
        "msゴシック" | "msgothic" | "ms-gothic" | "ms明朝" | "msmincho" | "ms-mincho" => {
            Metrics::Fixed
        }
        "meiryo" | "メイリオ" | "meiryoui" => Metrics::Latin(&MEIRYO_WIDTHS),
        _ if name.starts_with("hgp") => Metrics::Proportional(&HGP),
        _ => return None,
    })
}

/// Measures text in a font stack: Latin letters in its first font, Japanese
/// in the first one that is known here.
#[derive(Clone, Copy)]
pub(crate) struct FontMetrics {
    latin: Option<Metrics>,
    japanese: Option<Metrics>,
}

impl FontMetrics {
    pub(crate) fn of(font_family: &str) -> Self {
        let mut names = font_family.split(',').map(metrics);
        let latin = names.next().flatten();
        Self {
            latin,
            japanese: latin.or_else(|| names.flatten().next()),
        }
    }

    /// The advance of `character` as a share of the font size.
    pub(crate) fn advance(self, character: char) -> f64 {
        let general = text_advance_factor(character);
        if general <= 0.0 || character == '\t' {
            return general;
        }
        let ascii = character.is_ascii();
        match if ascii { self.latin } else { self.japanese } {
            Some(Metrics::Fixed) if ascii => 0.5,
            Some(Metrics::Proportional(widths) | Metrics::Latin(widths)) if ascii => {
                let space = if character == ' ' { 0.32 } else { general };
                widths.get(&character).copied().unwrap_or(space)
            }
            Some(Metrics::Proportional(_)) if character == '\u{3000}' => 0.664,
            Some(Metrics::Proportional(widths)) => widths.get(&character).copied().unwrap_or({
                if matches!(character, '\u{3041}'..='\u{30fc}' | '\u{ff10}'..='\u{ff5a}') {
                    OTHER_PROPORTIONAL
                } else {
                    general
                }
            }),
            _ => general,
        }
    }

    /// Whether Japanese text in this font is narrower than in the font a
    /// computer without it shows instead.
    pub(crate) fn is_proportional(self) -> bool {
        matches!(self.japanese, Some(Metrics::Proportional(_)))
    }
}

/// The font `name` followed by fonts of its kind that other systems have.
///
/// A name alone leaves the choice to the browser, which sets Japanese text
/// in ＭＳ Ｐゴシック as Mincho, and Calibri as Times, where the font is
/// missing.
pub(crate) fn with_fallback(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.contains(',') {
        return name.to_owned();
    }
    let lower = name.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| lower.contains(part));
    // Half-width kana (ＨＧPｺﾞｼｯｸM) and full-width forms are part of these names.
    let japanese_serif = has(&["明朝", "mincho", "教科書", "楷書", "行書", "kyokasho"]);
    let japanese_sans = has(&[
        "ゴシック",
        "ｺﾞｼｯｸ",
        "メイリオ",
        "meiryo",
        "角ゴ",
        "丸ゴ",
        "丸ｺﾞ",
        "ポップ",
        "ﾎﾟｯﾌﾟ",
        "ms gothic",
        "ms pgothic",
        "ms ui gothic",
        "yu gothic",
        "biz ud",
    ]) || (lower.starts_with("hg") && has(&["gothic"]));
    let fallback = if japanese_serif {
        "'Hiragino Mincho ProN', 'Yu Mincho', 'Noto Serif CJK JP', serif"
    } else if japanese_sans {
        "'Hiragino Sans', 'Yu Gothic', Meiryo, 'Noto Sans CJK JP', sans-serif"
    } else if has(&[
        "arial",
        "calibri",
        "aptos",
        "segoe",
        "verdana",
        "tahoma",
        "helvetica",
        "trebuchet",
        "century gothic",
        "franklin gothic",
        "corbel",
        "candara",
        "gill sans",
        "open sans",
        "roboto",
        "noto sans",
    ]) {
        "sans-serif"
    } else {
        return name.to_owned();
    };
    format!("{name}, {fallback}")
}

#[cfg(test)]
mod tests {
    use super::{FontMetrics, with_fallback};

    fn width(family: &str, text: &str) -> f64 {
        let metrics = FontMetrics::of(family);
        text.chars()
            .map(|character| metrics.advance(character))
            .sum()
    }

    #[test]
    fn proportional_japanese_fonts_are_narrower_than_full_width() {
        let text = "インプットデータを処理・加工するものを指す。";
        let full = width("'Yu Gothic'", text);
        assert_eq!(full, 22.0);
        for family in [
            "ＭＳ Ｐゴシック",
            "MS PGothic, sans-serif",
            "HGPｺﾞｼｯｸM",
            "ＭＳ Ｐ明朝",
        ] {
            let narrow = width(family, text);
            assert!((17.5..20.5).contains(&narrow), "{family}: {narrow}");
        }
        assert_eq!(width("ＭＳ ゴシック", text), full);
        assert_eq!(width("ＭＳ ゴシック", "ABC il"), 3.0);
    }

    #[test]
    fn letters_take_the_first_font_and_japanese_the_first_known_one() {
        let stack = "Arial, 'ＭＳ Ｐゴシック', sans-serif";
        assert_eq!(width(stack, "ABC"), width("Arial", "ABC"));
        assert_eq!(width(stack, "かな"), width("ＭＳ Ｐゴシック", "かな"));
    }

    #[test]
    fn a_missing_font_is_replaced_by_one_of_its_kind() {
        for (name, generic) in [
            ("ＭＳ Ｐゴシック", ", sans-serif"),
            ("HGPｺﾞｼｯｸM", ", sans-serif"),
            ("MS PGothic", ", sans-serif"),
            ("ＭＳ 明朝", ", serif"),
            ("Yu Mincho", ", serif"),
            ("Calibri", ", sans-serif"),
        ] {
            let stack = with_fallback(name);
            assert!(
                stack.starts_with(name) && stack.ends_with(generic),
                "{stack}"
            );
        }
        assert_eq!(with_fallback("Garamond"), "Garamond");
        assert_eq!(with_fallback("Arial, serif"), "Arial, serif");
    }
}
