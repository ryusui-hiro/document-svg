//! AutoCAD's shape fonts (`.shx`): letters drawn with single strokes of the
//! pen. They are kept in files of their own, which are read when they lie
//! beside the drawing.
//!
//! A file holds shapes by number: characters of the ASCII table or of
//! Unicode, or, in a big font, the two bytes of a Japanese, Chinese or
//! Korean character in its code page. Each is a short program for the pen.

use std::collections::HashMap;
use std::f64::consts::FRAC_PI_4;

use super::curve::{Point, Segment, Subpath, bulge_segment};

/// Shapes may draw other shapes.
const MAX_DEPTH: usize = 8;
/// Steps of the pen for one character.
const MAX_STEPS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Numbers of one byte refer to other shapes.
    Shapes,
    /// Numbers are those of Unicode, in two bytes.
    Unicode,
    Big,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeFile {
    kind: Kind,
    /// The height of a capital, in the units of the shapes.
    capitals: f64,
    /// The shapes that have a name, by its upper-case form.
    names: HashMap<String, u16>,
    /// Holds instructions that count only in vertical text.
    shapes: HashMap<u16, Vec<u8>>,
}

/// One character, in the units of its file.
#[derive(Clone, Debug, Default)]
pub(super) struct Glyph {
    pub paths: Vec<Subpath>,
    /// Where the next character begins.
    pub advance: f64,
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn signed(&mut self) -> Option<f64> {
        self.byte().map(|byte| f64::from(byte as i8))
    }

    fn vector(&mut self) -> Option<Point> {
        Some((self.signed()?, self.signed()?))
    }

    fn word(&mut self) -> Option<u16> {
        self.take(2)
            .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
    }
}

/// The name a record begins with, and what follows it.
fn named(record: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = record.iter().position(|byte| *byte == 0)?;
    Some((&record[..end], record.get(end + 1..)?))
}

fn after_name(record: &[u8]) -> Option<&[u8]> {
    named(record).map(|(_, program)| program)
}

impl ShapeFile {
    #[must_use]
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let end = bytes.iter().take(64).position(|byte| *byte == 0x1a)?;
        let signature = std::str::from_utf8(&bytes[..end]).ok()?.trim_end();
        let signature = signature.strip_prefix("AutoCAD-86 ")?;
        let rest = Bytes(&bytes[end + 1..]);
        if signature.starts_with("shapes") {
            Self::read_shapes(rest)
        } else if signature.starts_with("unifont") {
            Self::read_unicode(rest)
        } else if signature.starts_with("bigfont") {
            Self::read_big(rest, bytes)
        } else {
            None
        }
    }

    fn read_shapes(mut rest: Bytes<'_>) -> Option<Self> {
        rest.take(4)?;
        let count = rest.word()?;
        let mut sizes = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            sizes.push((rest.word()?, rest.word()?));
        }
        let mut shapes = HashMap::new();
        let mut names = HashMap::new();
        let mut capitals = 0.0;
        for (number, size) in sizes {
            let (name, program) = named(rest.take(usize::from(size))?)?;
            if number != 0 && !name.is_empty() {
                let name = String::from_utf8_lossy(name).to_uppercase();
                names.insert(name, number);
            }
            if number == 0 {
                capitals = f64::from(*program.first()?);
            } else {
                shapes.insert(number, program.to_vec());
            }
        }
        // A file of symbols has no size of its own.
        (!shapes.is_empty()).then_some(Self {
            kind: Kind::Shapes,
            capitals,
            names,
            shapes,
        })
    }

    fn read_unicode(mut rest: Bytes<'_>) -> Option<Self> {
        let count = rest.word()?;
        rest.take(2)?;
        let size = rest.word()?;
        let capitals = f64::from(*after_name(rest.take(usize::from(size))?)?.first()?);
        let mut shapes = HashMap::new();
        for _ in 1..count {
            let (Some(number), Some(size)) = (rest.word(), rest.word()) else {
                break;
            };
            let program = after_name(rest.take(usize::from(size))?)?;
            shapes.insert(number, program.to_vec());
        }
        Self::with(Kind::Unicode, capitals, shapes)
    }

    fn read_big(mut rest: Bytes<'_>, file: &[u8]) -> Option<Self> {
        rest.take(2)?;
        let count = rest.word()?;
        let ranges = rest.word()?;
        rest.take(usize::from(ranges) * 4)?;
        let mut shapes = HashMap::new();
        let mut capitals = 0.0;
        for _ in 0..count {
            let (number, size) = (rest.word()?, usize::from(rest.word()?));
            let offset = rest.take(4)?;
            let offset = u32::from_le_bytes([offset[0], offset[1], offset[2], offset[3]]) as usize;
            let record = file
                .get(offset..)
                .and_then(|record| record.get(..size))
                .and_then(after_name);
            // Unused places of the index are empty.
            let Some(program) = record else {
                continue;
            };
            if number == 0 {
                capitals = f64::from(*program.first()?);
            } else {
                shapes.insert(number, program.to_vec());
            }
        }
        Self::with(Kind::Big, capitals, shapes)
    }

    fn with(kind: Kind, capitals: f64, shapes: HashMap<u16, Vec<u8>>) -> Option<Self> {
        (capitals > 0.0 && !shapes.is_empty()).then_some(Self {
            kind,
            capitals,
            names: HashMap::new(),
            shapes,
        })
    }

    #[must_use]
    pub fn is_big_font(&self) -> bool {
        self.kind == Kind::Big
    }

    /// Whether the file has letters, rather than symbols.
    pub(super) fn is_font(&self) -> bool {
        self.capitals > 0.0
    }

    /// The outline of a symbol, by its upper-case name.
    pub(super) fn symbol(&self, name: &str) -> Option<Vec<Subpath>> {
        let glyph = self.glyph(*self.names.get(name)?)?;
        Some(glyph.paths)
    }

    /// The height of a capital, in the units of the glyphs.
    pub(super) fn capitals(&self) -> f64 {
        self.capitals
    }

    /// The glyph of a character of an ordinary font.
    pub(super) fn letter(&self, character: char) -> Option<Glyph> {
        // The older fonts keep these signs behind the ASCII table.
        let other = match character {
            '°' => 127,
            '±' => 128,
            'Ø' | '⌀' if self.kind == Kind::Unicode => 0x2205,
            'Ø' | '⌀' => 129,
            _ => 0,
        };
        let own = u16::try_from(u32::from(character)).ok()?;
        self.glyph(own).or_else(|| self.glyph(other))
    }

    /// The glyph of a number; `None` where the file has none, or draws it
    /// in a way that is not known here.
    pub(super) fn glyph(&self, number: u16) -> Option<Glyph> {
        let mut pen = Pen::default();
        pen.run(self, number, 0)?;
        pen.lift();
        Some(Glyph {
            advance: pen.at.0,
            paths: pen.paths,
        })
    }
}

/// The pen, as the program of a shape moves it.
struct Pen {
    at: Point,
    is_down: bool,
    scale: f64,
    stack: Vec<Point>,
    /// The stroke that is being drawn.
    stroke: Option<Subpath>,
    paths: Vec<Subpath>,
    steps: usize,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            at: (0.0, 0.0),
            is_down: true,
            scale: 1.0,
            stack: Vec::new(),
            stroke: None,
            paths: Vec::new(),
            steps: 0,
        }
    }
}

impl Pen {
    fn lift(&mut self) {
        self.paths.extend(self.stroke.take());
    }

    fn draw(&mut self, segment: Segment) {
        let end = segment.end();
        if self.is_down {
            let start = self.at;
            self.stroke
                .get_or_insert_with(|| Subpath {
                    start,
                    ..Subpath::default()
                })
                .segments
                .push(segment);
        } else {
            self.lift();
        }
        self.at = end;
    }

    fn step(&mut self, (x, y): Point, bulge: f64) {
        let end = (self.at.0 + x * self.scale, self.at.1 + y * self.scale);
        self.draw(bulge_segment(self.at, end, bulge));
    }

    /// An arc from one angle to another, in eighths of a circle, that begins
    /// where the pen is.
    fn arc(&mut self, radius: f64, from: f64, to: f64) {
        let radius = radius * self.scale;
        let (from, to) = (from * FRAC_PI_4, to * FRAC_PI_4);
        if radius <= 0.0 || from == to {
            return;
        }
        let center = (
            self.at.0 - radius * from.cos(),
            self.at.1 - radius * from.sin(),
        );
        self.draw(Segment::Arc {
            center,
            u: (radius, 0.0),
            v: (0.0, radius),
            t0: from,
            t1: to,
        });
    }

    fn run(&mut self, file: &ShapeFile, number: u16, depth: usize) -> Option<()> {
        let mut program = Bytes(file.shapes.get(&number)?);
        if depth > MAX_DEPTH {
            return None;
        }
        self.is_down = true;
        while let Some(code) = program.byte() {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return None;
            }
            // The next instruction counts only in vertical text.
            let is_skipped = code == 14;
            let code = if is_skipped { program.byte()? } else { code };
            let saved = is_skipped.then(|| (self.at, self.is_down, self.scale, self.stack.clone()));
            if is_skipped {
                self.lift();
                self.is_down = false;
            }
            match code {
                0 => return Some(()),
                1 => self.is_down = true,
                2 => {
                    self.is_down = false;
                    self.lift();
                }
                3 => self.scale /= f64::from(program.byte()?.max(1)),
                4 => self.scale *= f64::from(program.byte()?.max(1)),
                5 => self.stack.push(self.at),
                6 => {
                    self.lift();
                    self.at = self.stack.pop()?;
                }
                7 => {
                    let number = match file.kind {
                        Kind::Unicode => {
                            let bytes = program.take(2)?;
                            let number = u16::from_be_bytes([bytes[0], bytes[1]]);
                            if file.shapes.contains_key(&number) {
                                number
                            } else {
                                number.swap_bytes()
                            }
                        }
                        // A zero announces a part that is fitted into a
                        // box, which only some big fonts have.
                        _ => u16::from(program.byte().filter(|number| *number != 0)?),
                    };
                    if !is_skipped {
                        self.run(file, number, depth + 1)?;
                    }
                }
                8 => {
                    let vector = program.vector()?;
                    self.step(vector, 0.0);
                }
                9 => loop {
                    let vector = program.vector()?;
                    if vector == (0.0, 0.0) {
                        break;
                    }
                    self.step(vector, 0.0);
                },
                10 => {
                    let radius = f64::from(program.byte()?);
                    let (from, count, turn) = eighths(program.byte()?);
                    self.arc(radius, from, from + turn * count);
                }
                11 => {
                    let start = f64::from(program.byte()?) / 256.0;
                    let end = f64::from(program.byte()?) / 256.0;
                    let radius = program.take(2)?;
                    let radius = f64::from(u16::from_be_bytes([radius[0], radius[1]]));
                    let (from, count, turn) = eighths(program.byte()?);
                    // The last eighth is drawn as far as `end` says.
                    let whole = if end > 0.0 { count - 1.0 } else { count };
                    self.arc(radius, from + turn * start, from + turn * (whole + end));
                }
                12 => {
                    let vector = program.vector()?;
                    let bulge = program.signed()? / 127.0;
                    self.step(vector, bulge);
                }
                13 => loop {
                    let vector = program.vector()?;
                    if vector == (0.0, 0.0) {
                        break;
                    }
                    let bulge = program.signed()? / 127.0;
                    self.step(vector, bulge);
                },
                14 | 15 => {}
                _ => {
                    let length = f64::from(code >> 4);
                    let (x, y) = DIRECTIONS[usize::from(code & 15)];
                    self.step((x * length, y * length), 0.0);
                }
            }
            if let Some((at, is_down, scale, stack)) = saved {
                (self.at, self.is_down, self.scale, self.stack) = (at, is_down, scale, stack);
            }
        }
        Some(())
    }
}

/// The first eighth of a circle an arc begins with, how many it covers, and
/// which way it turns.
fn eighths(code: u8) -> (f64, f64, f64) {
    let turn = if code & 0x80 == 0 { 1.0 } else { -1.0 };
    let count = match code & 7 {
        0 => 8,
        count => count,
    };
    (f64::from(code >> 4 & 7), f64::from(count), turn)
}

/// The sixteen directions of a plain step, whose longer part is 1.
const DIRECTIONS: [Point; 16] = [
    (1.0, 0.0),
    (1.0, 0.5),
    (1.0, 1.0),
    (0.5, 1.0),
    (0.0, 1.0),
    (-0.5, 1.0),
    (-1.0, 1.0),
    (-1.0, 0.5),
    (-1.0, 0.0),
    (-1.0, -0.5),
    (-1.0, -1.0),
    (-0.5, -1.0),
    (0.0, -1.0),
    (0.5, -1.0),
    (1.0, -1.0),
    (1.0, -0.5),
];
