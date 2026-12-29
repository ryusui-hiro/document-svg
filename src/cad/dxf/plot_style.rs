//! Plot styles: what a drawing's colors are printed as.
//!
//! AutoCAD keeps them in files of their own. A color dependent table
//! (`.ctb`) gives each of the 255 numbered colors a pen: the color, the
//! strength and the line weight it is printed with. The tables AutoCAD
//! installs are known by name; others are read when they lie beside the
//! drawing.

use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

use crate::cad::color::{ACI_PALETTE, aci_to_hex, truecolor_to_hex};

/// Text and compression header in front of the zlib stream of a table.
const HEADER: usize = 60;
const MAX_TABLE_BYTES: u64 = 4 * 1024 * 1024;

/// How one numbered color is printed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    /// `None` for the color of the entity.
    pub color: Option<[u8; 3]>,
    pub grayscale: bool,
    /// How much ink, from 0 for none to 1.
    pub screening: f64,
    /// In millimetres; `None` for the line weight of the entity.
    pub weight: Option<f64>,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            color: None,
            grayscale: false,
            screening: 1.0,
            weight: None,
        }
    }
}

/// A color dependent plot style table: a pen for each of the colors 1 to
/// 255, at the index one below.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotTable {
    pens: Vec<Pen>,
}

/// The lowest index of each color of the palette.
static INDEXES: LazyLock<HashMap<String, u8>> = LazyLock::new(|| {
    let mut indexes = HashMap::new();
    for index in 1..=255_u8 {
        indexes.entry(aci_to_hex(i16::from(index))).or_insert(index);
    }
    indexes
});

/// The color of an index, with the index behind it (`#ff0000@10`) where a
/// lower one has the same color, so that their pens can be told apart.
pub(super) fn numbered_color(index: i16) -> String {
    let hex = aci_to_hex(index);
    match (INDEXES.get(&hex), u8::try_from(index)) {
        (Some(lowest), Ok(index)) if index != 0 && *lowest != index => format!("{hex}@{index}"),
        _ => hex,
    }
}

/// A color given in full, which no pen applies to. It says so (`@0`) where
/// it looks like one of the numbered colors.
pub(super) fn full_color(rgb: u32) -> String {
    let hex = truecolor_to_hex(rgb);
    if INDEXES.contains_key(&hex) {
        format!("{hex}@0")
    } else {
        hex
    }
}

/// The color alone, and its index if it is a numbered one.
pub(super) fn split_index(color: &str) -> (&str, Option<u8>) {
    match color.split_once('@') {
        Some((hex, index)) => (hex, index.parse().ok().filter(|index| *index > 0)),
        None => (color, INDEXES.get(color).copied()),
    }
}

impl PlotTable {
    fn uniform(pen: Pen) -> Self {
        Self {
            pens: vec![pen; 255],
        }
    }

    /// One of the tables that come with AutoCAD, except those that print a
    /// drawing in its own colors and one with fill patterns.
    #[must_use]
    pub fn standard(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        let screening = |share| Pen {
            screening: share,
            ..Pen::default()
        };
        Some(Self::uniform(match name.as_str() {
            "monochrome.ctb" => Pen {
                color: Some([0; 3]),
                ..Pen::default()
            },
            "grayscale.ctb" => Pen {
                grayscale: true,
                ..Pen::default()
            },
            "screening 25%.ctb" => screening(0.25),
            "screening 50%.ctb" => screening(0.5),
            "screening 75%.ctb" => screening(0.75),
            _ => return None,
        }))
    }

    /// Whether a drawing plotted with the table of this name looks as it is.
    #[must_use]
    pub fn changes_nothing(name: &str) -> bool {
        matches!(
            name.trim().to_ascii_lowercase().as_str(),
            "" | "acad.ctb" | "acad.stb" | "screening 100%.ctb" | "dwf virtual pens.ctb"
        )
    }

    /// Reads a `.ctb` file.
    #[must_use]
    pub fn read(bytes: &[u8]) -> Option<Self> {
        if !bytes.starts_with(b"PIAFILEVERSION") {
            return None;
        }
        let mut text = Vec::new();
        flate2::read::ZlibDecoder::new(bytes.get(HEADER..)?)
            .take(MAX_TABLE_BYTES)
            .read_to_end(&mut text)
            .ok()?;
        Self::parse(&String::from_utf8_lossy(&text))
    }

    /// The text of a table: `name=value` lines, in blocks that open with
    /// `name{` and close with `}`.
    fn parse(text: &str) -> Option<Self> {
        let mut path: Vec<&str> = Vec::new();
        let mut weights: HashMap<usize, f64> = HashMap::new();
        let mut table = Self::uniform(Pen::default());
        let mut weight_of = vec![0_usize; table.pens.len()];
        let mut found = false;
        for line in text.lines() {
            let line = line.trim();
            if line == "}" {
                path.pop();
                continue;
            }
            if let Some(name) = line.strip_suffix('{')
                && !name.contains('=')
            {
                path.push(name.trim());
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            // Some versions leave remains of a longer number behind it.
            let value = value.split_whitespace().next().unwrap_or_default();
            match path.as_slice() {
                ["custom_lineweight_table"] => {
                    if let (Ok(index), Ok(weight)) = (name.trim().parse(), value.parse::<f64>()) {
                        weights.insert(index, weight);
                    }
                }
                ["plot_style", index] => {
                    let Some(index) = index.parse::<usize>().ok().filter(|index| *index < 255)
                    else {
                        continue;
                    };
                    let pen = &mut table.pens[index];
                    let number = value.parse::<i64>();
                    match (name.trim(), number) {
                        ("color", Ok(color)) => {
                            found = true;
                            pen.color = printed_color(color);
                        }
                        ("color_policy", Ok(policy)) => pen.grayscale = policy & 2 != 0,
                        ("screen", Ok(screen)) => {
                            pen.screening = (screen as f64 / 100.0).clamp(0.0, 1.0);
                        }
                        ("lineweight", Ok(weight)) => {
                            weight_of[index] = usize::try_from(weight).unwrap_or(0);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        for (pen, weight) in table.pens.iter_mut().zip(weight_of) {
            pen.weight = Some(weight)
                .filter(|weight| *weight > 0)
                .and_then(|weight| weights.get(&weight).copied())
                .filter(|weight| (0.0..=10.0).contains(weight));
        }
        found.then_some(table)
    }

    fn pen(&self, index: u8) -> Pen {
        self.pens
            .get(usize::from(index).wrapping_sub(1))
            .copied()
            .unwrap_or_default()
    }
}

/// A packed color; `None` for "use object color".
fn printed_color(value: i64) -> Option<[u8; 3]> {
    let value = value as u32;
    let rgb = [(value >> 16) as u8, (value >> 8) as u8, value as u8];
    match value >> 24 {
        0xff | 0xc0 | 0xc1 if value & 0x00ff_ffff == 0x00ff_ffff => None,
        0xc3 => match value & 0x00ff_ffff {
            index @ 1..=255 => Some(ACI_PALETTE[index as usize]),
            _ => None,
        },
        _ => Some(rgb),
    }
}

/// What a color, and the weight that goes with it, are printed as.
pub(super) fn printed(table: Option<&PlotTable>, color: &str) -> (String, Option<f64>) {
    let (hex, index) = split_index(color);
    let Some(pen) = table.zip(index).map(|(table, index)| table.pen(index)) else {
        return (hex.to_owned(), None);
    };
    let own = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    let mut rgb = pen
        .color
        .unwrap_or([(own >> 16) as u8, (own >> 8) as u8, own as u8])
        .map(f64::from);
    if pen.grayscale {
        rgb = [rgb[0] * 0.299 + rgb[1] * 0.587 + rgb[2] * 0.114; 3];
    }
    let [r, g, b] = rgb.map(|part| (255.0 - (255.0 - part) * pen.screening).round() as u32);
    (truecolor_to_hex(r << 16 | g << 8 | b), pen.weight)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_of_the_palette_that_look_alike_keep_their_number() {
        assert_eq!(numbered_color(1), "#ff0000");
        assert_eq!(numbered_color(10), "#ff0000@10");
        assert_eq!(split_index("#ff0000@10"), ("#ff0000", Some(10)));
        assert_eq!(split_index("#ff0000"), ("#ff0000", Some(1)));
        assert_eq!(full_color(0x00ff_0000), "#ff0000@0");
        assert_eq!(split_index("#ff0000@0"), ("#ff0000", None));
        assert_eq!(full_color(0x0012_3456), "#123456");
    }

    #[test]
    fn a_table_gives_each_color_its_pen() {
        let table = PlotTable::parse(
            "description=\"\nplot_style{\n 0{\n  name=\"Color_1\n  color=-16777216\n  \
             color_policy=1\n  screen=100\n  lineweight=2\n }\n 1{\n  color=-1\n  \
             color_policy=3\n  screen=50\n  lineweight=0\n }\n 2{\n  color=-1023410176\n }\n}\n\
             custom_lineweight_table{\n 0=0.0\n 1=0.05\n 2=0.7000 (+7.Z+)\n}\n",
        )
        .expect("a table");
        let table = Some(&table);
        assert_eq!(printed(table, "#ff0000"), ("#000000".into(), Some(0.7)));
        // Yellow is as light as 226, and half of the ink is left out.
        assert_eq!(printed(table, "#ffff00"), ("#f0f0f0".into(), None));
        assert_eq!(printed(table, "#0000ff"), ("#0000ff".into(), None));
        // A color given in full keeps its look.
        assert_eq!(printed(table, "#ff0000@0"), ("#ff0000".into(), None));
        assert_eq!(printed(table, "#ff0000@10"), ("#ff0000".into(), None));
    }

    #[test]
    fn what_is_no_table_is_refused() {
        assert_eq!(PlotTable::read(b"PIAFILEVERSION_2.0"), None);
        assert_eq!(PlotTable::parse("{{{\n}}}}\n=\n"), None);
        assert!(PlotTable::standard("office.ctb").is_none());
    }
}
