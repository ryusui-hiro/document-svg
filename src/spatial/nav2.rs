//! Nav2 map_server files: a binary PGM and its YAML, written in one fixed
//! form, and read back by a parser that shares nothing with the writer.
//!
//! The reading follows Nav2 Jazzy's map_server
//! (`nav2_map_server/src/map_io.cpp`, `loadMapFromFile`, trinary mode):
//! a pixel `v` becomes the float `v / 255.0f`, turned into `1.0f - v /
//! 255.0f` unless `negate: 1`, and is occupied (100) when it is `>=
//! occupied_thresh`, free (0) when it is `<= free_thresh` and unknown (-1)
//! otherwise. The thresholds are read as doubles and compared as floats.
//! [`decode`] is that rule, written from the source. It is also held to a
//! record of what a running Jazzy map_server (nav2_map_server 1.3.14) made
//! of every grey under 534 threshold cases:
//! tests/fixtures/spatial/nav2-jazzy-map-server.record.txt, written by
//! scripts/record-nav2-jazzy-map-server.py and re-run by the
//! `Nav2 map_server record` workflow. That record covers map_server's
//! loading only, not Costmap2D, a planner or a robot.
//!
//! The writer also requires each grey to read as its state under Humble's
//! map_server, which compares `1.0 - v / 255.0` (`v / 255.0` with
//! `negate: 1`) in double precision, occupied when `> occupied_thresh` and
//! free when `< free_thresh` (`decode_humble`), so a grey on a boundary
//! cannot change state between the two versions.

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

/// Nav2 Jazzy map_server's trinary reading of pixel `v`.
///
/// `nav2_map_server/src/map_io.cpp` (Jazzy), `loadMapFromFile`:
///
/// ```text
/// normalized = gray_matrix.cast<float>() / 255.0f;
/// if (!load_parameters.negate) normalized = 1.0f - normalized;
/// occupied = normalized >= load_parameters.occupied_thresh;
/// free = normalized <= load_parameters.free_thresh;
/// result = UNKNOWN; occupied -> OCCUPIED; then free -> FREE
/// ```
///
/// Everything is `f32`, as there: `1.0f - v / 255.0f` is not always the
/// float nearest `(255 - v) / 255` (205 gives one float less than 50/255),
/// and a threshold on k/255 decides which side such a pixel falls on. The
/// free test comes last, so it wins where both hold.
#[must_use]
pub fn decode(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> Occupancy {
    let shade = f32::from(v) / 255.0f32;
    let occupancy = if negate { shade } else { 1.0f32 - shade };
    // The YAML's doubles, as float (Eigen compares a float array with them).
    let (occupied_thresh, free_thresh) = (occupied_thresh as f32, free_thresh as f32);
    if occupancy <= free_thresh {
        Occupancy::Free
    } else if occupancy >= occupied_thresh {
        Occupancy::Occupied
    } else {
        Occupancy::Unknown
    }
}

/// Nav2 Humble map_server's trinary reading of pixel `v`: the occupancy
/// in double precision, occupied when strictly above `occupied_thresh`,
/// free when strictly below `free_thresh`. Only the writer uses it, so that
/// a written grey means the same state under Humble as under [`decode`].
fn decode_humble(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> Occupancy {
    let shade = f64::from(v) / 255.0;
    let occupancy = if negate { shade } else { 1.0 - shade };
    if occupancy > occupied_thresh {
        Occupancy::Occupied
    } else if occupancy < free_thresh {
        Occupancy::Free
    } else {
        Occupancy::Unknown
    }
}

/// The pixel written for each state (free, occupied, unknown): 254, 0 and
/// 205 (map_saver's values; 0, 254 and 50 with `negate`) when both
/// [`decode`] (Jazzy) and Humble's strict double rule read them back as
/// meant, otherwise the nearest values that do. The error is the first
/// state no 8-bit value reads as under both.
pub fn pixels(negate: bool, occupied_thresh: f64, free_thresh: f64) -> Result<[u8; 3], Occupancy> {
    let reads = |v: u8, want: Occupancy| {
        decode(v, negate, occupied_thresh, free_thresh) == want
            && decode_humble(v, negate, occupied_thresh, free_thresh) == want
    };
    let pick = |preferred: u8, want: Occupancy| {
        if reads(preferred, want) {
            return Ok(preferred);
        }
        (0..=255u8)
            .filter(|v| reads(*v, want))
            .min_by_key(|v| (i16::from(*v) - i16::from(preferred)).abs())
            .ok_or(want)
    };
    let (free, occupied, unknown) = if negate { (0, 254, 50) } else { (254, 0, 205) };
    Ok([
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

    /// Nav2 Jazzy's map_server in trinary mode, written here straight from
    /// `nav2_map_server/src/map_io.cpp` (`loadMapFromFile`) and sharing
    /// nothing with [`decode`]:
    ///
    /// ```text
    /// normalized = gray_matrix.cast<float>() / 255.0f;
    /// if (!negate) normalized = 1.0f - normalized;
    /// occupied = normalized >= occupied_thresh;   // float comparison
    /// free     = normalized <= free_thresh;
    /// result = UNKNOWN; result = occupied ? OCCUPIED : result;
    /// result = free ? FREE : result;
    /// ```
    fn jazzy(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> i8 {
        let mut normalized = f32::from(v) / 255.0f32;
        if !negate {
            normalized = 1.0f32 - normalized;
        }
        let mut cell = -1;
        if normalized >= occupied_thresh as f32 {
            cell = 100;
        }
        if normalized <= free_thresh as f32 {
            cell = 0;
        }
        cell
    }

    /// Nav2 Humble's map_server in trinary mode, from the same file before
    /// Jazzy, sharing nothing with [`decode_humble`]:
    ///
    /// ```text
    /// double occ = (negate ? shade : 1.0 - shade);   // shade = v / 255.0
    /// if (occupied_thresh < occ) value = OCCUPIED;
    /// else if (occ < free_thresh) value = FREE;
    /// else value = UNKNOWN;
    /// ```
    fn humble(v: u8, negate: bool, occupied_thresh: f64, free_thresh: f64) -> i8 {
        let shade = f64::from(v) / 255.0;
        let occ = if negate { shade } else { 1.0 - shade };
        if occupied_thresh < occ {
            100
        } else if occ < free_thresh {
            0
        } else {
            -1
        }
    }

    /// Thresholds worth trying: the defaults, both ends, round decimals and
    /// every k/255, where a pixel lands exactly on a threshold.
    fn thresholds() -> Vec<f64> {
        let mut list = vec![0.0, 1.0, 0.196, 0.65, 0.25, 0.4, 0.403, 0.2, 0.2000001, 0.8];
        list.extend((1..100).map(|k| f64::from(k) / 100.0));
        list.extend((0..=255).map(|k| f64::from(k) / 255.0));
        list
    }

    #[test]
    fn decode_follows_jazzy_at_both_boundaries() {
        let (o, f, u) = (100, 0, -1);
        // (pixel, negate, occupied_thresh, free_thresh, Jazzy's cell)
        let cases = [
            // #422: negate 1, free_thresh 0.2: 51/255 is on the boundary.
            (50, true, 0.65, 0.2, f),
            (51, true, 0.65, 0.2, f),
            (52, true, 0.65, 0.2, u),
            // #422 reverse: negate 0, occupied_thresh 0.8: 1 - 51/255.
            (50, false, 0.8, 0.2, o),
            (51, false, 0.8, 0.2, o),
            (52, false, 0.8, 0.2, u),
            // The other boundary of each negate.
            (203, true, 0.8, 0.2, u),
            (204, true, 0.8, 0.2, o),
            (205, true, 0.8, 0.2, o),
            (203, false, 0.8, 0.2, u),
            (204, false, 0.8, 0.2, f),
            (205, false, 0.8, 0.2, f),
            // The ends: free_thresh 0 and occupied_thresh 1 still match.
            (255, false, 1.0, 0.0, f),
            (254, false, 1.0, 0.0, u),
            (0, false, 1.0, 0.0, o),
            (1, false, 1.0, 0.0, u),
            (0, true, 1.0, 0.0, f),
            (255, true, 1.0, 0.0, o),
            // A k/255 threshold: Jazzy's 1.0f - 205/255.0f is one float
            // below 50/255 as a float, so 205 is not occupied, but 50 with
            // negate is.
            (205, false, 50.0 / 255.0, 0.1, u),
            (50, true, 50.0 / 255.0, 0.1, o),
            // Defaults: map_saver's values.
            (254, false, 0.65, 0.196, f),
            (0, false, 0.65, 0.196, o),
            (205, false, 0.65, 0.196, u),
            (0, true, 0.65, 0.196, f),
            (254, true, 0.65, 0.196, o),
            (50, true, 0.65, 0.196, u),
        ];
        for (v, negate, occupied, free, want) in cases {
            assert_eq!(
                jazzy(v, negate, occupied, free),
                want,
                "reference: {v} negate {negate} {occupied} {free}"
            );
            assert_eq!(
                decode(v, negate, occupied, free).value(),
                want,
                "{v} negate {negate} occupied_thresh {occupied} free_thresh {free}"
            );
        }
    }

    #[test]
    fn decode_matches_jazzy_for_every_pixel() {
        let list = thresholds();
        for negate in [false, true] {
            for &free in &list {
                for &occupied in &list {
                    if free >= occupied {
                        continue;
                    }
                    for v in 0..=255u8 {
                        assert_eq!(
                            decode(v, negate, occupied, free).value(),
                            jazzy(v, negate, occupied, free),
                            "{v} negate {negate} occupied_thresh {occupied} free_thresh {free}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn written_pixels_read_back_under_jazzy_and_humble_or_are_refused() {
        let list = thresholds();
        for negate in [false, true] {
            for &free in &list {
                for &occupied in &list {
                    if free >= occupied {
                        continue;
                    }
                    let both = |v: u8| {
                        let cell = jazzy(v, negate, occupied, free);
                        (cell == humble(v, negate, occupied, free)).then_some(cell)
                    };
                    let exists = |want: i8| (0..=255u8).any(|v| both(v) == Some(want));
                    let all = exists(0) && exists(100) && exists(-1);
                    let at =
                        format!("negate {negate} occupied_thresh {occupied} free_thresh {free}");
                    match pixels(negate, occupied, free) {
                        Ok([fp, op, up]) => {
                            assert!(
                                all,
                                "written although no grey reads as a state under both: {at}"
                            );
                            assert_eq!(both(fp), Some(0), "free {fp}: {at}");
                            assert_eq!(both(op), Some(100), "occupied {op}: {at}");
                            assert_eq!(both(up), Some(-1), "unknown {up}: {at}");
                        }
                        Err(state) => assert!(
                            !exists(state.value()),
                            "refused for {} although a grey reads so under both: {at}",
                            state.name()
                        ),
                    }
                }
            }
        }
    }

    #[test]
    fn decode_humble_matches_humble_for_every_pixel() {
        let list = thresholds();
        for negate in [false, true] {
            for &free in &list {
                for &occupied in &list {
                    for v in 0..=255u8 {
                        assert_eq!(
                            decode_humble(v, negate, occupied, free).value(),
                            humble(v, negate, occupied, free),
                            "{v} negate {negate} occupied_thresh {occupied} free_thresh {free}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn custom_thresholds_pick_greys_jazzy_and_humble_read_as_meant() {
        // Defaults: map_saver's values, whatever the fix.
        assert_eq!(pixels(false, 0.65, 0.196), Ok([254, 0, 205]));
        assert_eq!(pixels(true, 0.65, 0.196), Ok([0, 254, 50]));
        // #422: 51 is free under Jazzy, so unknown is 52.
        assert_eq!(pixels(true, 0.65, 0.2), Ok([0, 254, 52]));
        // 153 is 1 - 0.4: free under Jazzy.
        assert_eq!(pixels(false, 0.65, 0.4), Ok([254, 0, 152]));
        // 50 is occupied under Jazzy with occupied_thresh 50/255.
        assert_eq!(pixels(true, 50.0 / 255.0, 0.1), Ok([0, 254, 49]));
        // Jazzy reads 255 as free at free_thresh 0 and 0 as occupied at
        // occupied_thresh 1, but Humble's strict comparisons read nothing
        // as free below 0 or occupied above 1: the ends are refused.
        assert_eq!(pixels(false, 1.0, 0.0), Err(Occupancy::Free));
        assert_eq!(pixels(true, 1.0, 0.0), Err(Occupancy::Free));
        assert_eq!(pixels(false, 1.0, 0.196), Err(Occupancy::Occupied));
        assert_eq!(pixels(true, 1.0, 0.196), Err(Occupancy::Occupied));
        // 0.2 and 0.2000001 are apart as doubles, but 51 is the only grey
        // between them and Jazzy reads it as free: nothing is unknown.
        assert_eq!(pixels(true, 0.2000001, 0.2), Err(Occupancy::Unknown));
        assert_eq!(pixels(false, 0.403, 0.4), Err(Occupancy::Unknown));
    }

    #[test]
    fn map_saver_values_read_back_as_meant() {
        let [free, occupied, unknown] = pixels(false, 0.65, 0.196).unwrap();
        assert_eq!((free, occupied, unknown), (254, 0, 205));
        assert_eq!(decode(205, false, 0.65, 0.196), Occupancy::Unknown);
        // With free_thresh 0.25, 205 would read as free: another grey is used.
        let [_, _, unknown] = pixels(false, 0.65, 0.25).unwrap();
        assert_eq!(decode(unknown, false, 0.65, 0.25), Occupancy::Unknown);
        // Thresholds that leave no band for unknown cannot be written.
        assert!(pixels(false, 0.2, 0.3).is_err());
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
        assert_eq!(pixels(true, 0.200000001, 0.2), Err(Unknown));
        // Legacy strict readers still need a genuinely free/occupied byte.
        assert_eq!(pixels(false, 0.65, 0.0), Err(Free));
        assert_eq!(pixels(true, 1.0, 0.2), Err(Occupied));
    }

    /// What a running Nav2 Jazzy map_server made of every grey, per
    /// threshold case: tests/fixtures/spatial/nav2-jazzy-map-server.record.txt,
    /// written by scripts/record-nav2-jazzy-map-server.py from the answers
    /// of the node's `load_map` service (the file names the image and the
    /// package version). Each entry is (negate, occupied_thresh,
    /// free_thresh, the cell of pixels 0..=255).
    fn map_server_record() -> Vec<(bool, f64, f64, Vec<i8>)> {
        let text = include_str!("../../tests/fixtures/spatial/nav2-jazzy-map-server.record.txt");
        text.lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let [negate, occupied, free, runs] = fields[..] else {
                    panic!("record line {line:?}");
                };
                let mut cells = Vec::new();
                for run in runs.split(',') {
                    let (state, count) = run.split_at(1);
                    let cell = match state {
                        "F" => 0,
                        "O" => 100,
                        "U" => -1,
                        other => panic!("state {other:?} in {line:?}"),
                    };
                    cells.extend(std::iter::repeat_n(cell, count.parse().unwrap()));
                }
                assert_eq!(cells.len(), 256, "{line}");
                (
                    negate == "1",
                    occupied.parse().unwrap(),
                    free.parse().unwrap(),
                    cells,
                )
            })
            .collect()
    }

    #[test]
    fn decode_reads_every_grey_as_the_recorded_jazzy_map_server_did() {
        let record = map_server_record();
        // Both negate values: the named cases and both thresholds on every
        // k/255.
        assert!(record.len() >= 500, "{} cases", record.len());
        for negate in [false, true] {
            // #422's two cases are in the record.
            for (occupied, free) in [(0.65, 0.2), (0.8, 0.2), (0.65, 0.196)] {
                assert!(
                    record
                        .iter()
                        .any(|case| (case.0, case.1, case.2) == (negate, occupied, free)),
                    "negate {negate} occupied_thresh {occupied} free_thresh {free}"
                );
            }
        }
        for (negate, occupied, free, cells) in &record {
            for v in 0..=255u8 {
                assert_eq!(
                    decode(v, *negate, *occupied, *free).value(),
                    cells[usize::from(v)],
                    "{v} negate {negate} occupied_thresh {occupied} free_thresh {free}"
                );
            }
        }
        // #422 as map_server answered it: 51 with negate at free_thresh 0.2
        // is free, and 51 without negate at occupied_thresh 0.8 is occupied.
        let cell = |negate: bool, occupied: f64, free: f64, v: usize| {
            record
                .iter()
                .find(|case| (case.0, case.1, case.2) == (negate, occupied, free))
                .unwrap()
                .3[v]
        };
        assert_eq!(cell(true, 0.65, 0.2, 51), 0);
        assert_eq!(cell(true, 0.65, 0.2, 52), -1);
        assert_eq!(cell(false, 0.8, 0.2, 51), 100);
        assert_eq!(cell(false, 0.8, 0.2, 52), -1);
    }

    #[test]
    fn written_greys_read_as_meant_in_the_recorded_jazzy_map_server() {
        let mut written = 0;
        for (negate, occupied, free, cells) in map_server_record() {
            let at = format!("negate {negate} occupied_thresh {occupied} free_thresh {free}");
            match pixels(negate, occupied, free) {
                Ok([fp, op, up]) => {
                    written += 1;
                    assert_eq!(cells[usize::from(fp)], 0, "free {fp}: {at}");
                    assert_eq!(cells[usize::from(op)], 100, "occupied {op}: {at}");
                    assert_eq!(cells[usize::from(up)], -1, "unknown {up}: {at}");
                }
                // A refusal stands when no grey is that state both in the
                // record and under Humble's rule (which the record does not
                // cover).
                Err(state) => assert!(
                    (0..=255u8).all(|v| decode_humble(v, negate, occupied, free) != state
                        || cells[usize::from(v)] != state.value()),
                    "refused for {} although a grey reads so: {at}",
                    state.name()
                ),
            }
        }
        assert!(written >= 400, "{written} cases written");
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
