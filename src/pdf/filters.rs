//! The filters that turn a stream's bytes into its data (ISO 32000-1 7.4),
//! apart from the image codecs. Damaged data gives what could be read of it,
//! as PDF viewers do.

use std::borrow::Cow;
use std::io::Read;

use lopdf::{Dictionary, Object, Stream};

use crate::error::{Error, Result};

/// The data of a stream with its filters undone.
pub(super) fn decoded_content(stream: &Stream, limit: usize) -> Result<Vec<u8>> {
    let mut data = Cow::Borrowed(stream.content.as_slice());
    for (name, parameters) in filters(&stream.dict) {
        data = Cow::Owned(undo(name, parameters, &data, limit)?);
    }
    within(data.into_owned(), limit)
}

fn within(data: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
    if data.len() > limit {
        return Err(Error::LimitExceeded(format!(
            "PDF stream exceeds {limit} bytes when decoded"
        )));
    }
    Ok(data)
}

/// The names of a stream's filters in the order they are undone, each with
/// its parameters.
fn filters(dictionary: &Dictionary) -> Vec<(&[u8], Option<&Dictionary>)> {
    let first = |keys: [&[u8]; 2]| keys.into_iter().find_map(|key| dictionary.get(key).ok());
    let names = match first([b"Filter", b"F"]) {
        Some(Object::Name(name)) => vec![name.as_slice()],
        Some(Object::Array(names)) => names
            .iter()
            .filter_map(|name| name.as_name().ok())
            .collect(),
        _ => Vec::new(),
    };
    let parameters = first([b"DecodeParms", b"DP"]);
    names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let own = match parameters {
                Some(Object::Array(all)) => all.get(index).and_then(|item| item.as_dict().ok()),
                // One dictionary for several filters is a mistake; it can
                // only be meant for the one that takes parameters.
                Some(Object::Dictionary(one)) => Some(one),
                _ => None,
            };
            (name, own)
        })
        .collect()
}

/// Undoes one filter.
pub(super) fn undo(
    name: &[u8],
    parameters: Option<&Dictionary>,
    data: &[u8],
    limit: usize,
) -> Result<Vec<u8>> {
    let data = match name {
        b"FlateDecode" | b"Fl" => unpredicted(inflate(data, limit), parameters),
        b"LZWDecode" | b"LZW" => {
            let early = integer(parameters, b"EarlyChange", 1) != 0;
            unpredicted(lzw(data, early, limit), parameters)
        }
        b"ASCII85Decode" | b"A85" => ascii85(data),
        b"ASCIIHexDecode" | b"AHx" => ascii_hex(data),
        b"RunLengthDecode" | b"RL" => run_length(data, limit),
        _ => {
            return Err(Error::InvalidInput(format!(
                "PDF stream filter {} is not supported",
                String::from_utf8_lossy(name)
            )));
        }
    };
    within(data, limit)
}

fn integer(parameters: Option<&Dictionary>, key: &[u8], default: i64) -> i64 {
    parameters
        .and_then(|parameters| parameters.get(key).ok())
        .and_then(|value| match value {
            Object::Integer(value) => Some(*value),
            Object::Real(value) => Some(*value as i64),
            _ => None,
        })
        .unwrap_or(default)
}

/// Pairs of hexadecimal digits up to `>`, anything else between them ignored;
/// a digit left over at the end counts as the high one (7.4.2).
pub(super) fn ascii_hex(data: &[u8]) -> Vec<u8> {
    let digits = data
        .iter()
        .take_while(|byte| **byte != b'>')
        .filter_map(|byte| (*byte as char).to_digit(16))
        .map(|digit| digit as u8)
        .collect::<Vec<_>>();
    digits
        .chunks(2)
        .map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0))
        .collect()
}

/// Five characters to four bytes, up to `~` (7.4.3).
fn ascii85(data: &[u8]) -> Vec<u8> {
    let data = data
        .iter()
        .position(|byte| !byte.is_ascii_whitespace() && *byte != 0)
        .map_or(data, |start| &data[start..]);
    let data = data.strip_prefix(b"<~").unwrap_or(data);
    let mut output = Vec::with_capacity(data.len() / 5 * 4 + 4);
    let mut group = [0u8; 5];
    let mut count = 0;
    let mut write = |group: &[u8; 5], length: usize| {
        let value = group.iter().fold(0u32, |value, digit| {
            value.wrapping_mul(85).wrapping_add(u32::from(*digit))
        });
        output.extend_from_slice(&value.to_be_bytes()[..length]);
    };
    for byte in data {
        match byte {
            b'~' => break,
            b'z' if count == 0 => write(&[0; 5], 4),
            b'!'..=b'u' => {
                group[count] = byte - b'!';
                count += 1;
                if count == 5 {
                    write(&group, 4);
                    count = 0;
                }
            }
            _ => {}
        }
    }
    if count > 1 {
        group[count..].fill(84);
        write(&group, count - 1);
    }
    output
}

/// Runs of literal and repeated bytes, up to the length byte 128 (7.4.5).
fn run_length(data: &[u8], limit: usize) -> Vec<u8> {
    let mut output = Vec::new();
    let mut position = 0;
    while let Some(length) = data.get(position).map(|byte| usize::from(*byte)) {
        position += 1;
        match length {
            0..=127 => {
                let end = (position + length + 1).min(data.len());
                output.extend_from_slice(&data[position..end]);
                position = end;
            }
            128 => break,
            _ => {
                let Some(byte) = data.get(position) else {
                    break;
                };
                output.resize(output.len() + 257 - length, *byte);
                position += 1;
            }
        }
        if output.len() > limit {
            break;
        }
    }
    output
}

/// Deflate data in its zlib wrapping. A wrong checksum or a cut-off end
/// gives what came before it; without a readable wrapping the data behind it
/// is tried.
fn inflate(data: &[u8], limit: usize) -> Vec<u8> {
    // One byte past the limit shows that there is more.
    let most = (limit as u64).saturating_add(1);
    let read = |source: &mut dyn Read| {
        let mut output = Vec::new();
        // An error leaves in `output` what was read before it.
        let _ = source.take(most).read_to_end(&mut output);
        output
    };
    // Read without its wrapping: a reader that checks the sum at the end loses
    // the last piece of the data when the sum is wrong.
    let unwrapped = |data: &[u8]| read(&mut flate2::read::DeflateDecoder::new(data));
    let wrapped = |data: &[u8]| {
        data.len() > 2
            && data[0] & 0x0F == 8
            && u16::from_be_bytes([data[0], data[1]]).is_multiple_of(31)
    };
    // A line end too many after `stream` moves the data by a byte or two.
    let start = data
        .iter()
        .take(4)
        .take_while(|byte| matches!(byte, b'\r' | b'\n'))
        .count();
    if !wrapped(data) && wrapped(&data[start..]) {
        return unwrapped(&data[start + 2..]);
    }
    data.get(2..).map(unwrapped).unwrap_or_default()
}

const LZW_CLEAR: usize = 256;
const LZW_END: usize = 257;

/// LZW data with codes of 9 to 12 bits, highest bit first (7.4.4). With
/// `early`, a code gets wider one entry sooner than it has to.
fn lzw(data: &[u8], early: bool, limit: usize) -> Vec<u8> {
    // Where in the output each entry was written, and its length: every
    // entry is the previous one and the byte that followed it.
    let mut entries: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let mut output: Vec<u8> = Vec::new();
    let mut previous: Option<(usize, usize)> = None;
    let mut bits = 0u32;
    let mut held = 0;
    let mut width = 9;
    let mut bytes = data.iter();
    loop {
        while held < width {
            let Some(byte) = bytes.next() else {
                return output;
            };
            bits = bits << 8 | u32::from(*byte);
            held += 8;
        }
        held -= width;
        let code = (bits >> held) as usize & ((1 << width) - 1);
        match code {
            LZW_CLEAR => {
                entries.clear();
                previous = None;
                width = 9;
                continue;
            }
            LZW_END => return output,
            _ => {}
        }
        let start = output.len();
        if code < 256 {
            output.push(code as u8);
        } else {
            let index = code - 258;
            let Some((from, length)) = entries.get(index).copied().or_else(|| {
                // The entry being made now: the previous one and its own
                // first byte, which is the next byte written.
                (index == entries.len())
                    .then_some(previous)
                    .flatten()
                    .map(|(from, length)| (from, length + 1))
            }) else {
                return output;
            };
            for offset in 0..length {
                output.push(output[from + offset]);
            }
        }
        if let Some((from, length)) = previous
            && entries.len() < 4096 - 258
        {
            entries.push((from, length + 1));
        }
        previous = Some((start, output.len() - start));
        // The decoder is one entry behind the encoder.
        let next = 258 + entries.len() + usize::from(early);
        width = match next {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
        if output.len() > limit {
            return output;
        }
    }
}

/// Undoes the predictor that the parameters name (7.4.4.4).
fn unpredicted(data: Vec<u8>, parameters: Option<&Dictionary>) -> Vec<u8> {
    let predictor = integer(parameters, b"Predictor", 1);
    if predictor < 2 {
        return data;
    }
    let positive =
        |key: &[u8], default| integer(parameters, key, default).clamp(1, 1 << 24) as usize;
    let colors = positive(b"Colors", 1).min(64);
    let bits = positive(b"BitsPerComponent", 8).min(32);
    let columns = positive(b"Columns", 1);
    let pixel = (colors * bits).div_ceil(8);
    let row = (columns * colors * bits).div_ceil(8);
    if predictor == 2 {
        tiff_unpredicted(data, row, colors, bits)
    } else {
        png_unpredicted(&data, row, pixel)
    }
}

/// Rows that each begin with the number of the PNG filter they use.
fn png_unpredicted(data: &[u8], row: usize, pixel: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let blank = vec![0u8; row];
    for (index, line) in data.chunks(row + 1).enumerate() {
        let filter = line[0];
        let start = output.len();
        output.extend_from_slice(&line[1..]);
        // The rows before this one are whole: only the last can be short.
        let (above, current) = output.split_at_mut(start);
        let above = if index == 0 {
            &blank[..]
        } else {
            &above[start - row..]
        };
        for position in 0..current.len() {
            let left = position
                .checked_sub(pixel)
                .map_or(0, |position| current[position]);
            let up = above[position];
            let corner = position
                .checked_sub(pixel)
                .map_or(0, |position| above[position]);
            let guess = match filter {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => nearest(left, up, corner),
                _ => 0,
            };
            current[position] = current[position].wrapping_add(guess);
        }
    }
    output
}

/// The Paeth predictor: whichever neighbour is nearest to left + up - corner.
fn nearest(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i16::from);
    let (to_left, to_up, to_corner) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
    if to_left <= to_up && to_left <= to_corner {
        left
    } else if to_up <= to_corner {
        up
    } else {
        corner
    }
}

/// Rows of differences between neighbouring samples of one colour.
fn tiff_unpredicted(mut data: Vec<u8>, row: usize, colors: usize, bits: usize) -> Vec<u8> {
    for line in data.chunks_mut(row) {
        match bits {
            8 => {
                for position in colors..line.len() {
                    line[position] = line[position].wrapping_add(line[position - colors]);
                }
            }
            16 => {
                for position in (2 * colors..line.len().saturating_sub(1)).step_by(2) {
                    let before = position - 2 * colors;
                    let sum = u16::from_be_bytes([line[position], line[position + 1]])
                        .wrapping_add(u16::from_be_bytes([line[before], line[before + 1]]));
                    line[position..position + 2].copy_from_slice(&sum.to_be_bytes());
                }
            }
            1 | 2 | 4 => {
                let mask = (1u8 << bits) - 1;
                let mut before = vec![0u8; colors];
                for sample in 0..line.len() * 8 / bits {
                    let shift = 8 - bits - sample * bits % 8;
                    let byte = &mut line[sample * bits / 8];
                    let previous = &mut before[sample % colors];
                    *previous = (*byte >> shift).wrapping_add(*previous) & mask;
                    *byte = *byte & !(mask << shift) | *previous << shift;
                }
            }
            _ => {}
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(filter: Object, parameters: Option<Object>, content: &[u8]) -> Stream {
        let mut dictionary = Dictionary::new();
        dictionary.set("Filter", filter);
        if let Some(parameters) = parameters {
            dictionary.set("DecodeParms", parameters);
        }
        Stream::new(dictionary, content.to_vec())
    }

    fn name(name: &str) -> Object {
        Object::Name(name.as_bytes().to_vec())
    }

    fn parameters(values: &[(&str, i64)]) -> Object {
        Object::Dictionary(Dictionary::from_iter(
            values
                .iter()
                .map(|(key, value)| (*key, Object::Integer(*value))),
        ))
    }

    fn deflated(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("compress");
        encoder.finish().expect("compress")
    }

    #[test]
    fn text_filters_ignore_what_is_not_data() {
        assert_eq!(ascii_hex(b"48 65\n6C6c6f 7>zz"), b"Hellop");
        assert_eq!(ascii85(b"<~87cURD]i,\"Ebo80~>"), b"Hello World!");
        assert_eq!(ascii85(b"87cUR D]i,\n\"Ebo8"), b"Hello World");
        assert_eq!(ascii85(b"z!!~>"), [0, 0, 0, 0, 0]);
    }

    #[test]
    fn run_lengths_stop_at_the_end_marker() {
        assert_eq!(
            run_length(&[2, 1, 2, 3, 254, 9, 128, 7], 100),
            [1, 2, 3, 9, 9, 9]
        );
        // Cut off in a literal run.
        assert_eq!(run_length(&[5, 1, 2], 100), [1, 2]);
    }

    #[test]
    fn lzw_follows_the_standards_example() {
        // ISO 32000-1 7.4.4.2, Example 2.
        let data = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        assert_eq!(
            lzw(&data, true, 100),
            [45, 45, 45, 45, 45, 65, 45, 45, 45, 66]
        );
    }

    /// Codes a string the way a writer does, to read back wider codes.
    fn lzw_coded(data: &[u8], early: bool) -> Vec<u8> {
        let mut output = Vec::new();
        let (mut bits, mut held) = (0u64, 0);
        let mut put = |code: usize, width: usize, last: bool| {
            bits = bits << width | code as u64;
            held += width;
            while held >= 8 || last && held > 0 {
                output.push(if held >= 8 {
                    bits >> (held - 8)
                } else {
                    bits << (8 - held)
                } as u8);
                held = held.saturating_sub(8);
            }
        };
        let mut table = std::collections::HashMap::<Vec<u8>, usize>::new();
        let mut width = 9;
        put(LZW_CLEAR, width, false);
        let mut current: Vec<u8> = Vec::new();
        let code_of = |table: &std::collections::HashMap<Vec<u8>, usize>, word: &[u8]| {
            if word.len() == 1 {
                usize::from(word[0])
            } else {
                table[word]
            }
        };
        for byte in data {
            let mut longer = current.clone();
            longer.push(*byte);
            if longer.len() == 1 || table.contains_key(&longer) {
                current = longer;
                continue;
            }
            put(code_of(&table, &current), width, false);
            table.insert(longer, 258 + table.len());
            let next = 258 + table.len() - 1 + usize::from(early);
            width = if next >= 2048 {
                12
            } else if next >= 1024 {
                11
            } else if next >= 512 {
                10
            } else {
                9
            };
            if table.len() == 3_800 {
                put(LZW_CLEAR, width, false);
                table.clear();
                width = 9;
            }
            current = vec![*byte];
        }
        put(code_of(&table, &current), width, false);
        put(LZW_END, width, true);
        output
    }

    #[test]
    fn long_lzw_data_with_either_code_change_comes_back() {
        let mut seed = 7u32;
        let data = (0..40_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8 % 11
            })
            .collect::<Vec<_>>();
        for early in [true, false] {
            assert!(
                lzw(&lzw_coded(&data, early), early, 1 << 20) == data,
                "{early}"
            );
        }
    }

    #[test]
    fn parameters_in_an_array_reach_their_filter() {
        // Two rows of three bytes, each predicted from the row above.
        let rows = deflated(&[2, 1, 2, 3, 2, 1, 1, 1]);
        let stream = stream(
            Object::Array(vec![name("ASCIIHexDecode"), name("FlateDecode")]),
            Some(Object::Array(vec![
                Object::Null,
                parameters(&[("Predictor", 12), ("Columns", 3)]),
            ])),
            rows.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
                .as_bytes(),
        );
        assert_eq!(
            decoded_content(&stream, 100).expect("data"),
            [1, 2, 3, 2, 3, 4]
        );
    }

    #[test]
    fn png_rows_undo_each_filter() {
        let data = [
            1, 1, 1, 1, 1, // left
            3, 1, 1, 1, 1, // average
            4, 1, 1, 1, 1, // nearest
            0, 9, 9, // a row cut short
        ];
        assert_eq!(
            png_unpredicted(&data, 4, 1),
            [1, 2, 3, 4, 1, 2, 3, 4, 2, 3, 4, 5, 9, 9]
        );
    }

    #[test]
    fn tiff_differences_add_up_at_every_depth() {
        assert_eq!(
            tiff_unpredicted(vec![1, 2, 3, 1, 1, 1], 6, 3, 8),
            [1, 2, 3, 2, 3, 4]
        );
        assert_eq!(
            tiff_unpredicted(vec![0, 255, 0, 1], 4, 1, 16),
            [0, 255, 1, 0]
        );
        // Eight one-bit samples: each flips when the difference is one.
        assert_eq!(tiff_unpredicted(vec![0b1010_0001], 1, 1, 1), [0b1100_0001]);
        assert_eq!(tiff_unpredicted(vec![0x12, 0x3F], 2, 1, 4), [0x13, 0x65]);
    }

    #[test]
    fn damaged_deflate_data_gives_what_was_read() {
        let text = b"BT /F1 12 Tf (Hello) Tj ET ".repeat(400);
        let whole = deflated(&text);
        let mut wrong_sum = whole.clone();
        *wrong_sum.last_mut().expect("bytes") ^= 0xFF;
        assert_eq!(inflate(&wrong_sum, 1 << 20), text);
        let mut late = b"\r\n".to_vec();
        late.extend_from_slice(&whole);
        assert_eq!(inflate(&late, 1 << 20), text);
    }

    #[test]
    fn the_limit_holds_for_every_filter() {
        let bomb = deflated(&vec![0; 100_000]);
        let result = decoded_content(&stream(name("FlateDecode"), None, &bomb), 1_000);
        assert!(matches!(result, Err(Error::LimitExceeded(_))));
        let runs = [129u8, 0].repeat(1_000);
        let result = decoded_content(&stream(name("RunLengthDecode"), None, &runs), 1_000);
        assert!(matches!(result, Err(Error::LimitExceeded(_))));
        assert!(decoded_content(&stream(name("Unknown"), None, b"x"), 1_000).is_err());
    }
}
