//! Adobe's CJK character collections (ISO 32000-1, 9.7.3 and 9.7.5.2): which
//! character each CID is, and which CID a predefined CMap gives a code.
//!
//! A PDF may name such a font without embedding it, or show it through a
//! predefined CMap such as `90ms-RKSJ-H` without a `/ToUnicode` map, because
//! every reader is expected to know the collection already.

use std::collections::HashMap;
use std::sync::OnceLock;

use encoding_rs::Encoding;
use lopdf::{Dictionary, Document, Object};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Collection {
    Japan1,
    Gb1,
    Cns1,
    Korea1,
    Kr,
}

struct Table {
    /// By CID: its character, or `'\0'` where none is known.
    characters: Vec<char>,
    /// By CID: the character whose vertical form it is, or `'\0'`.
    vertical: HashMap<u32, char>,
    cids: HashMap<char, u32>,
    /// CIDs of the JIS X 0213:2004 forms.
    revised: HashMap<char, u32>,
    vertical_cids: HashMap<char, u32>,
}

impl Collection {
    /// The collection a CIDFont's `/CIDSystemInfo` names.
    pub(super) fn of_descendant(document: &Document, descendant: &Dictionary) -> Option<Self> {
        let info = descendant
            .get_deref(b"CIDSystemInfo", document)
            .and_then(Object::as_dict)
            .ok()?;
        let entry = |key: &[u8]| info.get_deref(key, document).and_then(Object::as_str).ok();
        if entry(b"Registry")? != b"Adobe" {
            return None;
        }
        Some(match entry(b"Ordering")? {
            b"Japan1" => Self::Japan1,
            b"GB1" => Self::Gb1,
            b"CNS1" => Self::Cns1,
            b"Korea1" => Self::Korea1,
            b"KR" => Self::Kr,
            _ => return None,
        })
    }

    fn table(self) -> &'static Table {
        static TABLES: [OnceLock<Table>; 5] = [const { OnceLock::new() }; 5];
        let source = match self {
            Self::Japan1 => include_str!("cid_tables/japan1.txt"),
            Self::Gb1 => include_str!("cid_tables/gb1.txt"),
            Self::Cns1 => include_str!("cid_tables/cns1.txt"),
            Self::Korea1 => include_str!("cid_tables/korea1.txt"),
            Self::Kr => include_str!("cid_tables/kr.txt"),
        };
        TABLES[self as usize].get_or_init(|| Table::parse(source))
    }

    /// The text of a CID. The vertical form of a character reads as the
    /// character; a rare variant that no encoding names has no text.
    pub(super) fn character(self, cid: u32) -> Option<char> {
        let table = self.table();
        table
            .characters
            .get(cid as usize)
            .copied()
            .filter(|character| *character != '\0')
            .or_else(|| table.vertical.get(&cid).copied())
    }

    /// Whether a CID is the vertical form of a character.
    pub(super) fn is_vertical_form(self, cid: u32) -> bool {
        self.table().vertical.contains_key(&cid)
    }

    /// First CID of the half-width ASCII letters, from the space on.
    fn half_width_latin(self) -> Option<u32> {
        match self {
            Self::Japan1 => Some(231),
            Self::Gb1 => Some(814),
            Self::Cns1 => Some(13_648),
            Self::Korea1 => Some(8_094),
            Self::Kr => None,
        }
    }
}

impl Table {
    fn parse(source: &str) -> Self {
        let mut table = Self {
            characters: Vec::new(),
            vertical: HashMap::new(),
            cids: HashMap::new(),
            revised: HashMap::new(),
            vertical_cids: HashMap::new(),
        };
        for line in source.lines().filter(|line| !line.starts_with('#')) {
            let (kind, rest) = match line.as_bytes().first() {
                Some(b'v' | b'=' | b'+') => (line.as_bytes()[0], &line[2..]),
                _ => (b' ', line),
            };
            let Some((first, characters)) = rest.split_once(' ') else {
                continue;
            };
            let Ok(first) = first.parse::<u32>() else {
                continue;
            };
            for (cid, character) in (first..).zip(characters.chars()) {
                match kind {
                    b' ' => {
                        if table.characters.len() <= cid as usize {
                            table.characters.resize(cid as usize + 1, '\0');
                        }
                        table.characters[cid as usize] = character;
                        // The lowest CID of a character is its usual form.
                        table.cids.entry(character).or_insert(cid);
                    }
                    b'v' => {
                        table.vertical.insert(cid, character);
                        table.vertical_cids.entry(character).or_insert(cid);
                    }
                    b'=' => {
                        table.cids.insert(character, first);
                    }
                    _ => {
                        table.revised.insert(character, first);
                    }
                }
            }
        }
        table
    }
}

/// How a predefined CMap's codes are written.
#[derive(Clone, Copy, Debug)]
enum Codes {
    Legacy(&'static Encoding),
    /// Seven-bit rows and cells of the character set `Encoding` holds with
    /// the high bits set, as in the CMaps `H` and `GB-H`.
    Rows(&'static Encoding),
    Utf8,
    Utf16,
    Utf32,
}

/// A predefined CMap (ISO 32000-1 Table 118): it splits the shown bytes into
/// characters and gives each its CID.
#[derive(Clone, Copy, Debug)]
pub(super) struct PredefinedCMap {
    pub(super) collection: Collection,
    codes: Codes,
    half_width_latin: bool,
    revised: bool,
    vertical: bool,
}

impl PredefinedCMap {
    pub(super) fn named(name: &[u8]) -> Option<Self> {
        use Codes::{Legacy, Rows, Utf8, Utf16, Utf32};
        use Collection::{Cns1, Gb1, Japan1, Korea1, Kr};
        let name = std::str::from_utf8(name).ok()?;
        let (base, vertical) = match name {
            "H" => ("", false),
            "V" => ("", true),
            _ => match name.strip_suffix("-H") {
                Some(base) => (base, false),
                None => (name.strip_suffix("-V")?, true),
            },
        };
        let (collection, codes) = match base {
            "83pv-RKSJ" | "90ms-RKSJ" | "90msp-RKSJ" | "90pv-RKSJ" | "Add-RKSJ" | "Ext-RKSJ"
            | "RKSJ" | "78-RKSJ" | "78ms-RKSJ" => (Japan1, Legacy(encoding_rs::SHIFT_JIS)),
            "EUC" | "78-EUC" => (Japan1, Legacy(encoding_rs::EUC_JP)),
            "" | "78" | "Add" | "Ext" | "NWP" => (Japan1, Rows(encoding_rs::EUC_JP)),
            "GB-EUC" | "GBpc-EUC" | "GBK-EUC" | "GBKp-EUC" | "GBT-EUC" | "GBTpc-EUC" => {
                (Gb1, Legacy(encoding_rs::GBK))
            }
            "GBK2K" => (Gb1, Legacy(encoding_rs::GB18030)),
            "GB" | "GBT" => (Gb1, Rows(encoding_rs::GBK)),
            "B5" | "B5pc" | "ETen-B5" | "HKscs-B5" | "ETenms-B5" | "ETHK-B5" => {
                (Cns1, Legacy(encoding_rs::BIG5))
            }
            "KSC-EUC" | "KSCms-UHC" | "KSCms-UHC-HW" | "KSCpc-EUC" => {
                (Korea1, Legacy(encoding_rs::EUC_KR))
            }
            "KSC" => (Korea1, Rows(encoding_rs::EUC_KR)),
            _ => {
                let (set, form) = base.split_once('-')?;
                let collection = match set {
                    "UniJIS" | "UniJISPro" | "UniJIS2004" | "UniJISX0213" | "UniJISX02132004" => {
                        Japan1
                    }
                    "UniGB" => Gb1,
                    "UniCNS" => Cns1,
                    "UniKS" => Korea1,
                    "UniAKR" => Kr,
                    _ => return None,
                };
                let codes = match form.trim_end_matches("-HW") {
                    "UTF8" => Utf8,
                    "UCS2" | "UTF16" => Utf16,
                    "UTF32" => Utf32,
                    _ => return None,
                };
                (collection, codes)
            }
        };
        let proportional = matches!(
            base,
            "90msp-RKSJ" | "90pv-RKSJ" | "83pv-RKSJ" | "GBKp-EUC" | "GBpc-EUC" | "GBTpc-EUC"
        ) || matches!(base, "B5pc" | "ETenms-B5" | "KSCms-UHC" | "KSCpc-EUC");
        let half_width_latin = base.ends_with("-HW")
            || (!proportional && matches!(codes, Legacy(_)) && collection != Korea1);
        Some(Self {
            collection,
            codes,
            half_width_latin,
            revised: base.contains("2004"),
            vertical,
        })
    }

    /// Whether ASCII letters, and so the space, are codes of one byte.
    pub(super) fn has_single_byte_codes(&self) -> bool {
        matches!(self.codes, Codes::Legacy(_) | Codes::Utf8)
    }

    /// The CIDs of the codes in `bytes`, each as two bytes. A code that the
    /// collection has no character for is CID 0.
    pub(super) fn translate(&self, bytes: &[u8]) -> Vec<u8> {
        let text = match self.codes {
            Codes::Legacy(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
            Codes::Rows(encoding) => {
                let high = bytes.iter().map(|byte| byte | 0x80).collect::<Vec<_>>();
                encoding.decode_without_bom_handling(&high).0.into_owned()
            }
            Codes::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Codes::Utf16 => char::decode_utf16(
                bytes
                    .chunks_exact(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]])),
            )
            .map(|item| item.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
            Codes::Utf32 => bytes
                .chunks_exact(4)
                .map(|code| {
                    char::from_u32(u32::from_be_bytes([code[0], code[1], code[2], code[3]]))
                        .unwrap_or(char::REPLACEMENT_CHARACTER)
                })
                .collect(),
        };
        text.chars()
            .flat_map(|character| {
                u16::try_from(self.cid(character))
                    .unwrap_or(0)
                    .to_be_bytes()
            })
            .collect()
    }

    /// Half-width letters and katakana of a font that gives them no width
    /// take half of the default one, not all of it.
    pub(super) fn fill_half_widths(&self, widths: &mut HashMap<u32, f64>, default_width: f64) {
        if !self.half_width_latin {
            return;
        }
        let letters = self
            .collection
            .half_width_latin()
            .map_or(0..0, |first| first..first + 95);
        let katakana = match self.collection {
            Collection::Japan1 => 326..390,
            _ => 0..0,
        };
        for cid in letters.chain(katakana) {
            widths.entry(cid).or_insert(default_width / 2.0);
        }
    }

    fn cid(&self, character: char) -> u32 {
        if self.half_width_latin
            && let ' '..='~' = character
            && let Some(first) = self.collection.half_width_latin()
        {
            return first + (character as u32 - 0x20);
        }
        let table = self.collection.table();
        if self.vertical
            && let Some(cid) = table.vertical_cids.get(&character)
        {
            return *cid;
        }
        if self.revised
            && let Some(cid) = table.revised.get(&character)
        {
            return *cid;
        }
        table.cids.get(&character).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(cmap: &str, bytes: &[u8]) -> String {
        let cmap = PredefinedCMap::named(cmap.as_bytes()).unwrap();
        cmap.translate(bytes)
            .chunks_exact(2)
            .map(|cid| {
                cmap.collection
                    .character(u32::from(u16::from_be_bytes([cid[0], cid[1]])))
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
            })
            .collect()
    }

    #[test]
    fn reads_every_way_of_writing_the_same_text() {
        let expected = "請求書ABC、ｶﾅ①髙";
        let (shift_jis, _, _) = encoding_rs::SHIFT_JIS.encode(expected);
        assert_eq!(text("90ms-RKSJ-H", &shift_jis), expected);
        assert_eq!(text("90msp-RKSJ-V", &shift_jis), expected);
        let utf16 = expected
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>();
        assert_eq!(text("UniJIS-UCS2-H", &utf16), expected);
        assert_eq!(text("UniJIS-UCS2-HW-H", &utf16), expected);
        assert_eq!(text("UniJIS2004-UTF16-H", &utf16), expected);
        assert_eq!(text("UniJIS-UTF8-H", expected.as_bytes()), expected);
        // ISO-2022-JP's row and cell bytes, as the CMap H has them.
        assert_eq!(text("H", b"\x40\x41\x35\x61\x3d\x71"), "請求書");
        assert_eq!(
            text("GBK-EUC-H", &encoding_rs::GBK.encode("中文").0),
            "中文"
        );
        assert_eq!(
            text("ETen-B5-H", &encoding_rs::BIG5.encode("繁體").0),
            "繁體"
        );
        assert_eq!(
            text("KSCms-UHC-H", &encoding_rs::EUC_KR.encode("한글").0),
            "한글"
        );
    }

    #[test]
    fn gives_the_cids_adobe_s_cmaps_do() {
        let cid = |name: &str, character: char| {
            PredefinedCMap::named(name.as_bytes())
                .unwrap()
                .cid(character)
        };
        assert_eq!(cid("90ms-RKSJ-H", 'A'), 264);
        assert_eq!(cid("90msp-RKSJ-H", 'A'), 34);
        assert_eq!(cid("UniJIS-UTF16-H", 'A'), 34);
        assert_eq!(cid("UniJIS-UCS2-HW-H", 'A'), 264);
        assert_eq!(cid("90ms-RKSJ-H", '、'), 634);
        assert_eq!(cid("90ms-RKSJ-V", '、'), 7887);
        assert_eq!(cid("90ms-RKSJ-H", 'ｱ'), 343);
        assert_eq!(cid("90ms-RKSJ-H", '亜'), 1125);
        // The two forms of 葛.
        let (old, new) = (cid("UniJIS-UTF16-H", '葛'), cid("UniJIS2004-UTF16-H", '葛'));
        assert_eq!((old, new), (1481, 7652));
        for cid in [old, new] {
            assert_eq!(Collection::Japan1.character(cid), Some('葛'));
        }
    }

    #[test]
    fn leaves_unnamed_cids_and_other_cmaps_alone() {
        assert_eq!(Collection::Japan1.character(0), None);
        assert_eq!(Collection::Japan1.character(60_000), None);
        assert!(PredefinedCMap::named(b"Identity-H").is_none());
        assert!(PredefinedCMap::named(b"KSC-Johab-H").is_none());
    }
}
