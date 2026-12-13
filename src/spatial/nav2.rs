//! Nav2 map_server files: a binary PGM and its YAML, written in one fixed
//! form, and read back by a parser that shares nothing with the writer.
//!
//! Readback follows Jazzy's trinary masks in nav2_map_server/src/map_io.cpp
//! (362ed55e, lines 256–277). The writer also requires a match under
//! Humble's strict double comparisons, so a boundary grey accepted by
//! one version cannot silently change state in the other.

use std::fmt::Write as _;

/// A cell's state in the occupancy map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Occupancy {
    Free,
    Occupied,
    Unknown,
}

impl Occupancy {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Occupied => "occupied",
            Self::Unknown => "unknown",
        }
    }

    /// The `nav_msgs/OccupancyGrid` value.
    #[must_use]
    pub fn value(self) -> i8 {
        match self {
            Self::Free => 0,
            Self::Occupied => 100,
            Self::Unknown => -1,
        }
    }
}

/// Jazzy map_server's trinary reading of a greyscale pixel.
#[must_use]
pub fn decode(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> Occupancy {
    // Eigen normalizes to float *before* inversion, and compares its
    // float array to scalar thresholds converted to the array type.
    let shade = f32::from(v) / 255.0;
    let p = if negate { shade } else { 1.0 - shade };
    // The free mask is applied last if the two limits round together.
    if p <= free_thresh as f32 {
        Occupancy::Free
    } else if p >= occupied_thresh as f32 {
        Occupancy::Occupied
    } else {
        Occupancy::Unknown
    }
}

/// The pixel written for each state: 254, 0 and 205 (map_saver's values)
/// when the thresholds read them back as meant, otherwise the nearest
/// values that do. `None` when the thresholds leave no value for a state.
#[must_use]
pub fn pixels(negate: bool, occupied_thresh: f64, free_thresh: f64) -> Option<[u8; 3]> {
    let reads = |v: u8, want: Occupancy| {
        let shade = f64::from(v) / 255.0;
        let p = if negate { shade } else { 1.0 - shade };
        let humble = if p > occupied_thresh {
            Occupancy::Occupied
        } else if p < free_thresh {
            Occupancy::Free
        } else {
            Occupancy::Unknown
        };
        humble == want && decode(v, negate, occupied_thresh, free_thresh) == want
    };
    let pick = |preferred: u8, want: Occupancy| {
        if reads(preferred, want) {
            return Some(preferred);
        }
        (0..=255u8)
            .filter(|v| reads(*v, want))
            .min_by_key(|v| (i16::from(*v) - i16::from(preferred)).abs())
    };
    let (free, occupied, unknown) = if negate { (0, 254, 50) } else { (254, 0, 205) };
    Some([
        pick(free, Occupancy::Free)?,
        pick(occupied, Occupancy::Occupied)?,
        pick(unknown, Occupancy::Unknown)?,
    ])
}

/// A binary PGM (P5) of `width` x `height`, rows from the top.
#[must_use]
pub fn pgm(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    let mut out = format!("P5\n{width} {height}\n255\n").into_bytes();
    out.extend_from_slice(pixels);
    out
}

/// A number as YAML writes it here: always with a decimal point.
#[must_use]
pub fn number(value: f64) -> String {
    let text = format!("{value}");
    if text.contains('.') || text.contains("inf") || text.contains("NaN") {
        text
    } else {
        format!("{text}.0")
    }
}

/// The map_server YAML, keys in a fixed order.
#[must_use]
pub fn yaml(
    image: &str,
    resolution: f64,
    origin: [f64; 2],
    negate: bool,
    occupied_thresh: f64,
    free_thresh: f64,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "image: {image}");
    let _ = writeln!(out, "mode: trinary");
    let _ = writeln!(out, "resolution: {}", number(resolution));
    let _ = writeln!(
        out,
        "origin: [{}, {}, 0.0]",
        number(origin[0]),
        number(origin[1])
    );
    let _ = writeln!(out, "negate: {}", u8::from(negate));
    let _ = writeln!(out, "occupied_thresh: {}", number(occupied_thresh));
    let _ = writeln!(out, "free_thresh: {}", number(free_thresh));
    out
}

// ---------------------------------------------------------------------------
// Reading back, without the writer's code.

/// A greyscale image read from a PGM.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    /// Rows from the top.
    pub pixels: Vec<u8>,
}

impl Image {
    /// The pixel in column `col`, row `row` from the top.
    #[must_use]
    pub fn at(&self, col: usize, row: usize) -> Option<u8> {
        (col < self.width && row < self.height).then(|| self.pixels[row * self.width + col])
    }
}

/// Read a PGM, binary (P5) or plain (P2), 8 bits per pixel.
pub fn read_pgm(bytes: &[u8]) -> Result<Image, String> {
    let mut at = 0usize;
    let mut token = |bytes: &[u8]| -> Result<String, String> {
        loop {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            if at < bytes.len() && bytes[at] == b'#' {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
                continue;
            }
            break;
        }
        let start = at;
        while at < bytes.len() && !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if start == at {
            return Err("the PGM header ends early".into());
        }
        Ok(String::from_utf8_lossy(&bytes[start..at]).into_owned())
    };
    let magic = token(bytes)?;
    let number = |text: String| -> Result<usize, String> {
        text.parse::<usize>()
            .map_err(|_| format!("{text:?} is not a PGM header number"))
    };
    let width = number(token(bytes)?)?;
    let height = number(token(bytes)?)?;
    let maxval = number(token(bytes)?)?;
    if maxval == 0 || maxval > 255 {
        return Err(format!("maxval {maxval}: only 8-bit PGM is read"));
    }
    let count = width.checked_mul(height).ok_or("the PGM is too large")?;
    let scale = |v: usize| -> u8 { ((v * 255 + maxval / 2) / maxval) as u8 };
    let pixels = match magic.as_str() {
        "P5" => {
            // One whitespace byte after maxval.
            let start = at + 1;
            let data = bytes
                .get(start..start + count)
                .ok_or_else(|| format!("the PGM has fewer than {count} pixels"))?;
            if bytes.len() != start + count {
                return Err(format!(
                    "the PGM has {} bytes after its pixels",
                    bytes.len() - start - count
                ));
            }
            data.iter().map(|&v| scale(usize::from(v))).collect()
        }
        "P2" => {
            let mut pixels = Vec::with_capacity(count);
            for _ in 0..count {
                pixels.push(scale(number(token(bytes)?)?));
            }
            pixels
        }
        other => return Err(format!("{other:?} is not a greyscale PGM (P5 or P2)")),
    };
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// The map_server YAML fields.
#[derive(Clone, Debug, PartialEq)]
pub struct MapYaml {
    pub image: String,
    pub mode: String,
    pub resolution: f64,
    pub origin: [f64; 3],
    pub negate: bool,
    pub occupied_thresh: f64,
    pub free_thresh: f64,
}

/// Read the flat `key: value` YAML map_server uses.
pub fn read_yaml(text: &str) -> Result<MapYaml, String> {
    let mut fields = std::collections::BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("{line:?} is not key: value"))?;
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        if fields.insert(key.trim().to_string(), value).is_some() {
            return Err(format!("{} is given twice", key.trim()));
        }
    }
    let take = |key: &str| -> Result<String, String> {
        fields
            .get(key)
            .cloned()
            .ok_or_else(|| format!("{key} is missing"))
    };
    let float = |key: &str| -> Result<f64, String> {
        let text = take(key)?;
        text.parse::<f64>()
            .map_err(|_| format!("{key}: {text:?} is not a number"))
    };
    let origin_text = take("origin")?;
    let inner = origin_text
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .ok_or("origin is not [x, y, yaw]")?;
    let values: Vec<f64> = inner
        .split(',')
        .map(|v| v.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| "origin is not three numbers".to_string())?;
    let [x, y, yaw] = values[..] else {
        return Err("origin is not three numbers".into());
    };
    let negate = match take("negate")?.as_str() {
        "0" | "false" => false,
        "1" | "true" => true,
        other => return Err(format!("negate: {other:?} is not 0 or 1")),
    };
    Ok(MapYaml {
        image: take("image")?,
        mode: fields
            .get("mode")
            .cloned()
            .unwrap_or_else(|| "trinary".into()),
        resolution: float("resolution")?,
        origin: [x, y, yaw],
        negate,
        occupied_thresh: float("occupied_thresh")?,
        free_thresh: float("free_thresh")?,
    })
}

impl MapYaml {
    /// The image column and row (from the top) holding map point `p`.
    #[must_use]
    pub fn pixel_of(&self, image: &Image, p: [f64; 2]) -> Option<(usize, usize)> {
        let col = ((p[0] - self.origin[0]) / self.resolution).floor();
        let up = ((p[1] - self.origin[1]) / self.resolution).floor();
        if col < 0.0 || up < 0.0 {
            return None;
        }
        let (col, up) = (col as usize, up as usize);
        (col < image.width && up < image.height).then(|| (col, image.height - 1 - up))
    }

    /// The occupancy of the pixel holding map point `p`.
    #[must_use]
    pub fn occupancy_at(&self, image: &Image, p: [f64; 2]) -> Option<Occupancy> {
        let (col, row) = self.pixel_of(image, p)?;
        image
            .at(col, row)
            .map(|v| decode(v, self.negate, self.occupied_thresh, self.free_thresh))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_saver_values_read_back_as_meant() {
        let [free, occupied, unknown] = pixels(false, 0.65, 0.196).unwrap();
        assert_eq!((free, occupied, unknown), (254, 0, 205));
        assert_eq!(decode(205, false, 0.65, 0.196), Occupancy::Unknown);
        // With free_thresh 0.25, 205 would read as free: another grey is used.
        let [_, _, unknown] = pixels(false, 0.65, 0.25).unwrap();
        assert_eq!(decode(unknown, false, 0.65, 0.25), Occupancy::Unknown);
        // Thresholds that leave no band for unknown cannot be written.
        assert!(pixels(false, 0.2, 0.3).is_none());
    }

    #[test]
    fn jazzy_trinary_includes_thresholds_after_float_conversion() {
        use Occupancy::{Free, Occupied, Unknown};
        // Independent Eigen results: negate 1 at 51/255 and 204/255,
        // and negate 0 with the same bytes in reverse.
        for negate in [false, true] {
            for (v, want) in [
                (50, Free),
                (51, Free),
                (52, Unknown),
                (203, Unknown),
                (204, Occupied),
                (205, Occupied),
            ] {
                let byte = if negate { v } else { 255 - v };
                assert_eq!(decode(byte, negate, 0.8, 0.2), want);
            }
        }
        // A double comparison or (255 - v) / 255 changes this result.
        assert_eq!(decode(153, false, 0.65, 0.39999999), Free);
        // No 8-bit grey satisfies both readers inside this narrow band.
        assert!(pixels(true, 0.200000001, 0.2).is_none());
        // Legacy strict readers still need a genuinely free/occupied byte.
        assert!(pixels(false, 0.65, 0.0).is_none());
        assert!(pixels(true, 1.0, 0.2).is_none());
    }

    #[test]
    fn pgm_and_yaml_round_trip() {
        let image = read_pgm(&pgm(3, 2, &[0, 205, 254, 254, 254, 0])).unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(image.at(1, 0), Some(205));
        let plain = read_pgm(b"P2\n# c\n2 1\n15\n0 15\n").unwrap();
        assert_eq!(plain.pixels, vec![0, 255]);
        let text = yaml("map.pgm", 0.05, [-1.5, 2.0], false, 0.65, 0.196);
        assert!(text.contains("origin: [-1.5, 2.0, 0.0]"));
        let read = read_yaml(&text).unwrap();
        assert_eq!(read.resolution, 0.05);
        assert_eq!(read.origin, [-1.5, 2.0, 0.0]);
        // Bottom-left cell: the last row of the image.
        assert_eq!(read.pixel_of(&image, [-1.49, 2.01]), Some((0, 1)));
    }
}
