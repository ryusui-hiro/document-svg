//! Windows metafiles (MS-WMF), the 16-bit ones before EMF. Clip art,
//! equations and old Office files hold them.

use super::bitmap::{Bitmap, mixing_of};
use super::canvas::{Brush, Canvas, ClipMode, Font, Pen, Point, TextLine, color};
use super::emf::{self, Record, arc, rounded};

const MAX_RECORDS: usize = 4_000_000;

enum Object {
    Pen(Pen),
    Brush(Brush),
    Font(Font),
    /// A palette or a region, which only takes a number.
    Other,
}

struct Player {
    canvas: Canvas,
    objects: Vec<Option<Object>>,
    /// The size of the picture, which a file without a placeable header says
    /// in its records.
    extent: Option<Point>,
    origin: Option<Point>,
}

pub(super) fn to_svg(bytes: &[u8]) -> Result<String, String> {
    let file = Record(bytes);
    // A header in front gives the place and the units to the inch.
    let placeable = file.u32(0) == Some(0x9AC6_CDD7);
    let mut view = None;
    let mut inch = 1_440.0;
    let mut offset = 0usize;
    if placeable {
        let side = |at: usize| file.i16(at).map(f64::from);
        if let (Some(left), Some(top), Some(right), Some(bottom), Some(units)) =
            (side(6), side(8), side(10), side(12), file.u16(14))
        {
            let (width, height) = ((right - left).abs(), (bottom - top).abs());
            if width > 0.0 && height > 0.0 {
                view = Some([left.min(right), top.min(bottom), width, height]);
            }
            if units > 0 {
                inch = f64::from(units);
            }
        }
        offset = 22;
    }
    let header = Record(bytes.get(offset..).unwrap_or_default());
    if !matches!(header.u16(0), Some(1 | 2)) || header.u16(2) != Some(9) {
        return Err("no WMF header".into());
    }
    offset += 18;
    let mut player = Player {
        // The drawing is made at the size of its window, one dot to a unit.
        canvas: Canvas::new((inch / 25.4, inch / 25.4)),
        objects: Vec::new(),
        extent: None,
        origin: None,
    };
    player.canvas.context.map_mode = 8;
    if let Some([x, y, width, height]) = view {
        player.canvas.context.window_origin = (x, y);
        player.canvas.context.window_extent = (width, height);
        player.canvas.context.viewport_extent = (width, height);
        player.canvas.context.viewport_origin = (x, y);
    }
    for _ in 0..MAX_RECORDS {
        let record = Record(bytes.get(offset..).unwrap_or_default());
        let (Some(words), Some(kind)) = (record.u32(0), record.u16(4)) else {
            break;
        };
        if kind == 0 || player.canvas.is_full() {
            break;
        }
        let size = (words as usize).saturating_mul(2).max(6);
        let end = offset.saturating_add(size).min(bytes.len());
        let _ = player.play(kind, Record(&bytes[offset..end]), view.is_some());
        offset = end;
    }
    let view = match (view, player.extent) {
        (Some(view), _) => view,
        (None, Some((width, height))) => [0.0, 0.0, width.abs(), height.abs()],
        (None, None) => return Err("the WMF picture has no size".into()),
    };
    let size = (view[2] / inch * 72.0, view[3] / inch * 72.0);
    Ok(player.canvas.finish(view, size))
}

impl Player {
    #[allow(clippy::too_many_lines)]
    fn play(&mut self, kind: u16, record: Record<'_>, placed: bool) -> Option<()> {
        // Arguments follow the size and the kind, the last one first.
        let word = |index: usize| record.i16(6 + index * 2).map(f64::from);
        let canvas = &mut self.canvas;
        if kind != 0x0213 {
            canvas.flush();
        }
        match kind {
            0x001E => canvas.save(),
            0x0127 => canvas.restore(i32::from(record.i16(6)?)),
            0x0102 => canvas.context.opaque = record.u16(6)? == 2,
            0x0104 => canvas.context.raster_operation = u32::from(record.u16(6)?),
            0x0106 => canvas.context.winding = record.u16(6)? == 2,
            0x012E => canvas.context.align = u32::from(record.u16(6)?),
            0x0201 => canvas.context.background = color(record.u32(6)?),
            0x0209 => canvas.context.text_color = color(record.u32(6)?),
            0x020B => {
                let origin = (word(1)?, word(0)?);
                canvas.context.window_origin = origin;
                if !placed && self.origin.is_none() {
                    self.origin = Some(origin);
                }
            }
            0x020C => {
                let extent = (word(1)?, word(0)?);
                if extent.0 == 0.0 || extent.1 == 0.0 {
                    return None;
                }
                canvas.context.window_extent = extent;
                if !placed && self.extent.is_none() {
                    self.extent = Some(extent);
                    canvas.context.viewport_extent = (extent.0.abs(), extent.1.abs());
                }
            }
            0x0410 | 0x0412 => {
                // The divisor and the factor, down first.
                let (down, across) = (word(1)? / word(0)?, word(3)? / word(2)?);
                if kind == 0x0410 && across.is_finite() && down.is_finite() {
                    let extent = &mut canvas.context.window_extent;
                    *extent = (extent.0 * across, extent.1 * down);
                }
            }
            0x020F => {
                let origin = &mut canvas.context.window_origin;
                *origin = (origin.0 + word(1)?, origin.1 + word(0)?);
            }
            0x0214 => canvas.move_to((word(1)?, word(0)?)),
            0x0213 => canvas.continue_with(&[(word(1)?, word(0)?)], false),
            0x0324 | 0x0325 => {
                let points = points(record, 8, usize::from(record.u16(6)?))?;
                let closed = kind == 0x0324;
                let path = canvas.figure(&points, false, closed);
                canvas.paint(&path, closed, true);
            }
            0x0538 => {
                let figures = usize::from(record.u16(6)?);
                let mut at = 8 + figures * 2;
                let mut path = String::new();
                for figure in 0..figures {
                    let count = usize::from(record.u16(8 + figure * 2)?);
                    path.push_str(&canvas.figure(&points(record, at, count)?, false, true));
                    at += count * 4;
                }
                canvas.paint(&path, true, true);
            }
            0x041B => {
                let path = canvas.rectangle_path([word(3)?, word(2)?, word(1)?, word(0)?]);
                canvas.paint(&path, true, true);
            }
            0x0418 => {
                let frame = [word(3)?, word(2)?, word(1)?, word(0)?];
                let whole = Canvas::arc_points(frame, 0.0, std::f64::consts::TAU);
                let path = canvas.figure(&whole, true, true);
                canvas.paint(&path, true, true);
            }
            0x061C => {
                let frame = [word(5)?, word(4)?, word(3)?, word(2)?];
                let path = rounded(canvas, frame, (word(1)?, word(0)?));
                canvas.paint(&path, true, true);
            }
            0x0817 | 0x0830 | 0x081A => {
                let frame = [word(7)?, word(6)?, word(5)?, word(4)?];
                let (from, sweep) =
                    canvas.arc_angles(frame, (word(3)?, word(2)?), (word(1)?, word(0)?));
                let kind = match kind {
                    0x0830 => 1,
                    0x081A => 2,
                    _ => 0,
                };
                arc(canvas, kind, frame, from, sweep);
            }
            0x041F => {
                let (x, y) = (word(3)?, word(2)?);
                let before = std::mem::replace(
                    &mut canvas.context.brush,
                    Brush::Solid(color(record.u32(6)?)),
                );
                let path = canvas.rectangle_path([x, y, x + 1.0, y + 1.0]);
                canvas.paint(&path, true, false);
                canvas.context.brush = before;
            }
            0x0415 | 0x0416 => {
                let path = canvas.rectangle_path([word(3)?, word(2)?, word(1)?, word(0)?]);
                let mode = if kind == 0x0416 {
                    ClipMode::Intersect
                } else {
                    ClipMode::Exclude
                };
                canvas.clip_to(&path, mode);
            }
            0x061D => {
                let operation = record.u32(6)?;
                let (x, y) = (word(5)?, word(4)?);
                self.fill(operation, [x, y, word(3)?, word(2)?]);
            }
            0x0521 | 0x0A32 => self.text(kind, record)?,
            0x0B41 | 0x0940 | 0x0F43 | 0x0922 | 0x0B23 | 0x0D33 => self.bitmap(kind, record)?,
            0x012D => {
                let context = &mut canvas.context;
                match self.objects.get(usize::from(record.u16(6)?))?.as_ref()? {
                    Object::Pen(pen) => context.pen = pen.clone(),
                    Object::Brush(brush) => context.brush = brush.clone(),
                    Object::Font(font) => context.font = font.clone(),
                    Object::Other => {}
                }
            }
            0x01F0 => {
                if let Some(object) = self.objects.get_mut(usize::from(record.u16(6)?)) {
                    *object = None;
                }
            }
            0x02FA | 0x02FC | 0x02FB | 0x0142 | 0x01F9 | 0x00F7 | 0x06FF => {
                let object = object(kind, record).unwrap_or(Object::Other);
                match self.objects.iter_mut().find(|object| object.is_none()) {
                    Some(free) => *free = Some(object),
                    None => self.objects.push(Some(object)),
                }
            }
            0x012C => {
                // Selecting no region takes the clip away.
                if record.u16(6)? == 0 {
                    canvas.clear_clip();
                }
            }
            _ => {}
        }
        Some(())
    }

    fn fill(&mut self, operation: u32, [x, y, width, height]: [f64; 4]) {
        let canvas = &mut self.canvas;
        let before = canvas.context.brush.clone();
        match operation >> 16 & 0xFF {
            0xF0 => {}
            0x00 => canvas.context.brush = Brush::Solid("#000000".into()),
            0xFF => canvas.context.brush = Brush::Solid("#FFFFFF".into()),
            _ => return,
        }
        let path = canvas.rectangle_path([x, y, x + width, y + height]);
        canvas.paint(&path, true, false);
        canvas.context.brush = before;
    }

    fn text(&mut self, kind: u16, record: Record<'_>) -> Option<()> {
        let word = |at: usize| record.i16(at).map(f64::from);
        let charset = self.canvas.context.font.charset;
        let line = if kind == 0x0521 {
            let count = usize::from(record.u16(6)?);
            let (text, _) = super::decoded(record.0.get(8..8 + count)?, charset);
            let after = 8 + count.next_multiple_of(2);
            TextLine {
                text,
                advances: Vec::new(),
                rises: Vec::new(),
                at: (word(after + 2)?, word(after)?),
                rectangle: [0.0; 4],
                filled: false,
                clipped: false,
            }
        } else {
            let at = (word(8)?, word(6)?);
            let count = usize::from(record.u16(10)?);
            let options = record.u16(12)?;
            let mut start = 14;
            let mut rectangle = [0.0; 4];
            if options & 6 != 0 {
                rectangle = [word(14)?, word(16)?, word(18)?, word(20)?];
                start += 8;
            }
            if options & 0x10 != 0 {
                return None;
            }
            let (text, units) = super::decoded(record.0.get(start..start + count)?, charset);
            let spacing = start + count.next_multiple_of(2);
            // With ETO_PDY each has its height after its room.
            let step = if options & 0x2000 != 0 { 4 } else { 2 };
            let rooms = |offset: usize| {
                let mut unit = 0;
                let rooms = units.iter().map(|units| {
                    let room = (unit..unit + units)
                        .map(|unit| word(spacing + unit * step + offset))
                        .sum::<Option<f64>>();
                    unit += units;
                    room
                });
                rooms.collect::<Option<Vec<_>>>().unwrap_or_default()
            };
            let advances = rooms(0);
            let rises = if step == 4 { rooms(2) } else { Vec::new() };
            TextLine {
                text,
                advances,
                rises,
                at,
                rectangle,
                filled: options & 2 != 0,
                clipped: options & 4 != 0,
            }
        };
        self.canvas.text(line);
        Some(())
    }

    fn bitmap(&mut self, kind: u16, record: Record<'_>) -> Option<()> {
        let word = |index: usize| record.i16(6 + index * 2);
        let operation = record.u32(6)?;
        // The places of the source, the target and the bitmap differ.
        let (source, target, dots) = match kind {
            // StretchDIB has a word more than DIBStretchBlt.
            0x0F43 => (
                [word(6)?, word(5)?, word(4)?, word(3)?],
                [word(10)?, word(9)?, word(8)?, word(7)?],
                28,
            ),
            0x0B41 | 0x0B23 => (
                [word(5)?, word(4)?, word(3)?, word(2)?],
                [word(9)?, word(8)?, word(7)?, word(6)?],
                26,
            ),
            0x0940 | 0x0922 => {
                // Without a bitmap there is a word in its place.
                let plain = record.0.len() <= 24 + 2;
                if plain {
                    let target = [word(8)?, word(7)?, word(6)?, word(5)?].map(f64::from);
                    self.fill(operation, target);
                    return Some(());
                }
                (
                    [word(3)?, word(2)?, word(5)?, word(4)?],
                    [word(7)?, word(6)?, word(5)?, word(4)?],
                    22,
                )
            }
            _ => (
                [word(4)?, word(3)?, word(6)?, word(5)?],
                [word(8)?, word(7)?, word(6)?, word(5)?],
                24,
            ),
        };
        // Bitmaps of the kind that depends on a device have no colours.
        if matches!(kind, 0x0922 | 0x0B23) {
            return None;
        }
        let bitmap = Bitmap::packed(record.0.get(dots..)?)?;
        let mixing = if kind == 0x0D33 {
            super::bitmap::Mixing::Copy
        } else {
            mixing_of(operation)?
        };
        let [x, y, width, height] = source.map(i32::from);
        let y = if kind == 0x0F43 || kind == 0x0D33 {
            bitmap.size().1.cast_signed() - y - height.abs()
        } else {
            y
        };
        let part = bitmap.part(x, y, width, height)?.mixed(mixing);
        self.canvas.picture(&part, target.map(f64::from), 1.0);
        Some(())
    }
}

fn points(record: Record<'_>, at: usize, count: usize) -> Option<Vec<Point>> {
    (0..count)
        .map(|index| {
            let at = at + index * 4;
            Some((f64::from(record.i16(at)?), f64::from(record.i16(at + 2)?)))
        })
        .collect()
}

fn object(kind: u16, record: Record<'_>) -> Option<Object> {
    match kind {
        0x02FA => Some(Object::Pen(Pen::of_style(
            u32::from(record.u16(6)?),
            f64::from(record.i16(8)?.unsigned_abs()),
            color(record.u32(12)?),
            Vec::new(),
        ))),
        0x02FC => Some(Object::Brush(emf::brush(
            u32::from(record.u16(6)?),
            record.u32(8)?,
            u32::from(record.u16(12)?),
        ))),
        0x0142 => Some(Object::Brush(Brush::Picture(Box::new(Bitmap::packed(
            record.0.get(10..)?,
        )?)))),
        0x02FB => {
            let byte = |at: usize| record.0.get(at).copied();
            let charset = byte(19)?;
            let name = record.0.get(24..)?;
            let name = name.get(..32).unwrap_or(name);
            let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
            let (name, _) = super::decoded(name, charset);
            Some(Object::Font(Font {
                height: f64::from(record.i16(6)?),
                width: f64::from(record.i16(8)?.unsigned_abs()),
                escapement: f64::from(record.i16(10)?),
                weight: u32::from(record.u16(14)?),
                italic: byte(16)? != 0,
                underline: byte(17)? != 0,
                strike_out: byte(18)? != 0,
                charset,
                face: if name.trim().is_empty() {
                    "Arial".into()
                } else {
                    name.trim().to_owned()
                },
            }))
        }
        _ => Some(Object::Other),
    }
}
