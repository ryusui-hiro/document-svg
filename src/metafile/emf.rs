//! Enhanced metafiles (MS-EMF): reads the records and has the canvas draw
//! them. The records of EMF+ say the same again in another way, except in
//! files that hold nothing else; of those the pictures are drawn.

use std::collections::HashMap;

use super::bitmap::{Bitmap, Mixing, mixing_of};
use super::canvas::{
    Brush, Canvas, ClipMode, Font, IDENTITY, Matrix, Pen, Point, TextLine, color, then,
};
use super::plus::Plus;

/// Files hold a few thousand records; maps and drawings up to a million.
const MAX_RECORDS: usize = 4_000_000;
/// The most points in one record: more than fit in the largest files.
const MAX_POINTS: usize = 8_000_000;

enum Object {
    Pen(Pen),
    Brush(Brush),
    Font(Font),
}

/// The bytes of one record, from its type on.
#[derive(Clone, Copy)]
pub(super) struct Record<'a>(pub &'a [u8]);

impl Record<'_> {
    pub fn u16(self, at: usize) -> Option<u16> {
        let bytes = self.0.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes(bytes.try_into().ok()?))
    }

    pub fn i16(self, at: usize) -> Option<i16> {
        self.u16(at).map(u16::cast_signed)
    }

    pub fn u32(self, at: usize) -> Option<u32> {
        let bytes = self.0.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    pub fn i32(self, at: usize) -> Option<i32> {
        self.u32(at).map(u32::cast_signed)
    }

    pub fn f32(self, at: usize) -> Option<f64> {
        let value = f32::from_bits(self.u32(at)?);
        value.is_finite().then_some(f64::from(value))
    }

    /// A whole number as a coordinate.
    fn long(self, at: usize) -> Option<f64> {
        self.i32(at).map(f64::from)
    }

    fn point(self, at: usize) -> Option<Point> {
        Some((self.long(at)?, self.long(at + 4)?))
    }

    fn rectangle(self, at: usize) -> Option<[f64; 4]> {
        Some([
            self.long(at)?,
            self.long(at + 4)?,
            self.long(at + 8)?,
            self.long(at + 12)?,
        ])
    }

    fn matrix(self, at: usize) -> Option<Matrix> {
        let mut matrix = IDENTITY;
        for (index, value) in matrix.iter_mut().enumerate() {
            *value = self.f32(at + index * 4)?;
        }
        Some(matrix)
    }

    /// `count` points in two or four bytes a coordinate.
    fn points(self, at: usize, count: usize, short: bool) -> Option<Vec<Point>> {
        let size = if short { 4 } else { 8 };
        if count > MAX_POINTS || self.0.len() < at.checked_add(count.checked_mul(size)?)? {
            return None;
        }
        (0..count)
            .map(|index| {
                let at = at + index * size;
                if short {
                    Some((f64::from(self.i16(at)?), f64::from(self.i16(at + 2)?)))
                } else {
                    self.point(at)
                }
            })
            .collect()
    }
}

impl<'a> Record<'a> {
    fn bytes(self, offset: usize, length: usize) -> Option<&'a [u8]> {
        let (offset, length) = (self.u32(offset)? as usize, self.u32(length)? as usize);
        self.0.get(offset..offset.checked_add(length)?)
    }

    /// The bitmap whose header and dots four fields from `at` give.
    fn bitmap(self, at: usize) -> Option<Bitmap> {
        Bitmap::from_parts(self.bytes(at, at + 4)?, self.bytes(at + 8, at + 12)?)
    }
}

struct Player {
    canvas: Canvas,
    objects: HashMap<u32, Object>,
    plus: Plus,
}

/// The records of `bytes` as SVG.
pub(super) fn to_svg(bytes: &[u8]) -> Result<String, String> {
    let header = Record(bytes);
    let short = || "the EMF header is cut off".to_owned();
    if header.u32(0) != Some(1) || bytes.get(40..44) != Some(b" EMF") {
        return Err("no EMF header".into());
    }
    let bounds = header.rectangle(8).ok_or_else(short)?;
    let frame = header.rectangle(24).ok_or_else(short)?;
    let (device, millimetres) = (
        header.point(72).ok_or_else(short)?,
        header.point(80).ok_or_else(short)?,
    );
    let micrometres = (header.u32(4) >= Some(108))
        .then(|| header.point(100))
        .flatten()
        // Some programs write something else there.
        .filter(|size| {
            let near = |finer: f64, coarse: f64| (finer / 1_000.0 - coarse).abs() <= 1.0;
            near(size.0, millimetres.0) && near(size.1, millimetres.1)
        });
    // Dots to the millimetre.
    let resolution = |dots: f64, millimetres: f64, micrometres: Option<f64>| {
        let millimetres = micrometres.map_or(millimetres, |size| size / 1_000.0);
        if dots > 0.0 && millimetres > 0.0 {
            dots / millimetres
        } else {
            96.0 / 25.4
        }
    };
    let resolution = (
        resolution(device.0, millimetres.0, micrometres.map(|size| size.0)),
        resolution(device.1, millimetres.1, micrometres.map(|size| size.1)),
    );
    // The frame counts hundredths of a millimetre.
    let mut view = [
        frame[0] / 100.0 * resolution.0,
        frame[1] / 100.0 * resolution.1,
        (frame[2] - frame[0]) / 100.0 * resolution.0,
        (frame[3] - frame[1]) / 100.0 * resolution.1,
    ];
    if view[2] <= 0.0 || view[3] <= 0.0 {
        view = [
            bounds[0],
            bounds[1],
            bounds[2] - bounds[0] + 1.0,
            bounds[3] - bounds[1] + 1.0,
        ];
    }
    let widest = f64::from(i32::MAX);
    if [bounds, frame]
        .iter()
        .any(|sides| sides[2] - sides[0] > widest || sides[3] - sides[1] > widest)
    {
        return Err("the EMF picture is wider than 2^31 device units".into());
    }
    if view[2] <= 0.0 || view[3] <= 0.0 {
        return Err("the EMF picture has no size".into());
    }
    let mut player = Player {
        canvas: Canvas::new(resolution),
        objects: HashMap::new(),
        plus: Plus::default(),
    };
    let mut offset = 0usize;
    for _ in 0..MAX_RECORDS {
        let Some(size) = Record(bytes).u32(offset + 4) else {
            break;
        };
        let size = (size as usize).max(8);
        let end = offset.saturating_add(size).min(bytes.len());
        let record = Record(&bytes[offset..end]);
        let kind = record.u32(0).unwrap_or_default();
        if kind == 14 || player.canvas.is_full() {
            break;
        }
        // A record that is cut off or says nonsense is passed over, as
        // Windows does.
        let _ = player.play(kind, record);
        offset = end;
        if offset >= bytes.len() {
            break;
        }
    }
    let size = (
        view[2] / resolution.0 / 25.4 * 72.0,
        view[3] / resolution.1 / 25.4 * 72.0,
    );
    Ok(player.canvas.finish(view, size))
}

impl Player {
    #[allow(clippy::too_many_lines)]
    fn play(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let canvas = &mut self.canvas;
        // `LineTo` records join into one line.
        if !matches!(kind, 54 | 6 | 89 | 5 | 88 | 70) {
            canvas.flush();
        }
        // EMF+ records have said it already.
        let drawing = matches!(
            kind,
            2..=8 | 15 | 41..=47 | 53..=56 | 62..=64 | 71..=74 | 76..=81 | 83..=92 | 96 | 97
                | 108 | 114 | 116 | 118
        );
        if drawing && self.plus.is_speaking() {
            return Some(());
        }
        match kind {
            9 => canvas.context.window_extent = record.point(8)?,
            10 => canvas.context.window_origin = record.point(8)?,
            11 => canvas.context.viewport_extent = record.point(8)?,
            12 => canvas.context.viewport_origin = record.point(8)?,
            17 => canvas.context.map_mode = record.u32(8)?,
            18 => canvas.context.opaque = record.u32(8)? == 2,
            19 => canvas.context.winding = record.u32(8)? == 2,
            20 => canvas.context.raster_operation = record.u32(8)?,
            22 => canvas.context.align = record.u32(8)?,
            24 => canvas.context.text_color = color(record.u32(8)?),
            25 => canvas.context.background = color(record.u32(8)?),
            31 | 32 => {
                let factor = |at: usize| {
                    let divisor = record.long(at + 4)?;
                    (divisor != 0.0).then_some(record.long(at)? / divisor)
                };
                let (across, down) = (factor(8)?, factor(16)?);
                let extent = if kind == 31 {
                    &mut canvas.context.viewport_extent
                } else {
                    &mut canvas.context.window_extent
                };
                *extent = (extent.0 * across, extent.1 * down);
            }
            33 => canvas.save(),
            34 => canvas.restore(record.i32(8)?),
            35 => canvas.context.world = record.matrix(8)?,
            36 => {
                let matrix = record.matrix(8)?;
                canvas.context.world = match record.u32(32)? {
                    1 => IDENTITY,
                    2 => then(matrix, canvas.context.world),
                    3 => then(canvas.context.world, matrix),
                    _ => matrix,
                };
            }
            57 => canvas.context.clockwise = record.u32(8)? == 2,
            58 => canvas.context.miter_limit = f64::from(record.u32(8)?),
            37 | 38 | 39 | 40 | 82 | 93 | 94 | 95 => self.object(kind, record)?,
            26 | 28 | 29 | 30 | 67 | 75 => self.clip(kind, record)?,
            59 => canvas.begin_path(),
            60 => canvas.end_path(),
            61 => canvas.close_figure(),
            62 => canvas.paint_path(true, false),
            63 => canvas.paint_path(true, true),
            64 => canvas.paint_path(false, true),
            68 => canvas.abort_path(),
            27 => canvas.move_to(record.point(8)?),
            54 => canvas.continue_with(&[record.point(8)?], false),
            2..=8 | 85..=91 | 56 | 92 => self.lines(kind, record)?,
            15 => {
                let (x, y) = record.point(8)?;
                let brush = std::mem::replace(
                    &mut canvas.context.brush,
                    Brush::Solid(color(record.u32(16)?)),
                );
                let path = canvas.rectangle_path([x, y, x + 1.0, y + 1.0]);
                canvas.paint(&path, true, false);
                canvas.context.brush = brush;
            }
            41..=47 | 55 => self.round(kind, record)?,
            71 | 72 | 74 => self.region(kind, record)?,
            76 | 77 | 78 | 80 | 81 | 114 | 116 => self.bitmap(kind, record)?,
            118 => self.gradient(record)?,
            83 | 84 => {
                let line = text(record, 36, kind == 84, self.canvas.context.font.charset)?;
                self.canvas.text(line);
            }
            96 | 97 => {
                let count = record.u32(36)? as usize;
                for index in 0..count.min(10_000) {
                    let at = 40 + index * 40;
                    let line = text(record, at, kind == 97, self.canvas.context.font.charset)?;
                    self.canvas.text(line);
                }
            }
            108 => self.small_text(record)?,
            70 => {
                let length = record.u32(8)? as usize;
                if record.0.get(12..16) == Some(b"EMF+") {
                    let end = length.checked_add(12)?.min(record.0.len());
                    self.plus.play(record.0.get(16..end)?, &mut self.canvas);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn object(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let index = record.u32(8)?;
        let object = match kind {
            37 => {
                self.select(index);
                return Some(());
            }
            40 => {
                self.objects.remove(&index);
                return Some(());
            }
            38 => Object::Pen(Pen::of_style(
                record.u32(12)?,
                f64::from(record.i32(16)?.unsigned_abs()),
                color(record.u32(24)?),
                Vec::new(),
            )),
            39 => Object::Brush(brush(record.u32(12)?, record.u32(16)?, record.u32(20)?)),
            82 => Object::Font(font(record, 12)?),
            93 | 94 => Object::Brush(Brush::Picture(Box::new(record.bitmap(16)?))),
            _ => {
                let count = record.u32(48)?.min(64) as usize;
                let dashes = (0..count)
                    .map(|index| record.u32(52 + index * 4).map(f64::from))
                    .collect::<Option<Vec<_>>>()?;
                let style = record.u32(28)?;
                let brush = record.u32(36)?;
                let mut pen = Pen::of_style(
                    style,
                    f64::from(record.u32(32)?),
                    color(record.u32(40)?),
                    dashes,
                );
                pen.visible &= brush != 1;
                if pen.cosmetic {
                    // It is a pixel wide whatever it says.
                    pen.width = 0.0;
                }
                Object::Pen(pen)
            }
        };
        self.objects.insert(index, object);
        Some(())
    }

    fn select(&mut self, index: u32) {
        let context = &mut self.canvas.context;
        let solid = |color: &str| Brush::Solid(color.into());
        // Objects that Windows has ready.
        if index & 0x8000_0000 != 0 {
            match index & 0xFF {
                0 | 18 => context.brush = solid("#FFFFFF"),
                1 => context.brush = solid("#C0C0C0"),
                2 => context.brush = solid("#808080"),
                3 => context.brush = solid("#404040"),
                4 => context.brush = solid("#000000"),
                5 => context.brush = Brush::None,
                6 => {
                    context.pen = Pen {
                        color: "#FFFFFF".into(),
                        ..Pen::default()
                    }
                }
                7 | 19 => context.pen = Pen::default(),
                8 => context.pen = Pen::none(),
                10..=17 => context.font = Font::default(),
                _ => {}
            }
            return;
        }
        match self.objects.get(&index) {
            Some(Object::Pen(pen)) => context.pen = pen.clone(),
            Some(Object::Brush(brush)) => context.brush = brush.clone(),
            Some(Object::Font(font)) => context.font = font.clone(),
            None => {}
        }
    }

    fn clip(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let canvas = &mut self.canvas;
        match kind {
            29 | 30 => {
                let path = canvas.rectangle_path(record.rectangle(8)?);
                let mode = if kind == 30 {
                    ClipMode::Intersect
                } else {
                    ClipMode::Exclude
                };
                canvas.clip_to(&path, mode);
            }
            26 => canvas.move_clip(record.point(8)?),
            67 => {
                if let Some(mode) = clip_mode(record.u32(8)?) {
                    canvas.clip_to_path(mode);
                }
            }
            75 => {
                let mode = record.u32(12)?;
                if record.u32(8)? == 0 {
                    if mode == 5 {
                        canvas.clear_clip();
                    }
                    return Some(());
                }
                // The rectangles of a region count dots.
                let path = region_path(record, 16)?;
                if let Some(mode) = clip_mode(mode) {
                    canvas.clip_to(&path, mode);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn lines(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let short = kind >= 85;
        let canvas = &mut self.canvas;
        if matches!(kind, 7 | 8 | 90 | 91) {
            let figures = record.u32(24)? as usize;
            let mut at = 32usize.checked_add(figures.checked_mul(4)?)?;
            if at > record.0.len() {
                return None;
            }
            let closed = matches!(kind, 8 | 91);
            let mut path = String::new();
            for figure in 0..figures {
                let count = record.u32(32 + figure * 4)? as usize;
                let points = record.points(at, count, short)?;
                at += count * if short { 4 } else { 8 };
                path.push_str(&canvas.figure(&points, false, closed));
            }
            canvas.paint(&path, closed, true);
            return Some(());
        }
        let count = record.u32(24)? as usize;
        let points = record.points(28, count, short)?;
        if matches!(kind, 56 | 92) {
            let types = record
                .0
                .get(28 + count * if short { 4 } else { 8 }..)?
                .get(..count)?;
            self.drawn_path(&points, types);
            return Some(());
        }
        match if short { kind - 83 } else { kind } {
            2 => {
                let path = canvas.figure(&points, true, false);
                canvas.paint(&path, false, true);
            }
            3 => {
                let path = canvas.figure(&points, false, true);
                canvas.paint(&path, true, true);
            }
            4 => {
                let path = canvas.figure(&points, false, false);
                canvas.paint(&path, false, true);
            }
            5 => canvas.continue_with(&points, true),
            6 => canvas.continue_with(&points, false),
            _ => {}
        }
        Some(())
    }

    /// `PolyDraw`: each point says what it is.
    fn drawn_path(&mut self, points: &[Point], types: &[u8]) {
        let canvas = &mut self.canvas;
        let mut index = 0;
        while index < points.len() {
            let kind = types[index];
            match kind & 6 {
                6 => {
                    canvas.move_to(points[index]);
                    index += 1;
                }
                4 if index + 3 <= points.len() => {
                    canvas.continue_with(&points[index..index + 3], true);
                    index += 3;
                }
                _ => {
                    canvas.continue_with(&points[index..=index], false);
                    index += 1;
                }
            }
            if index > 0 && types[index - 1] & 1 != 0 {
                canvas.close_figure();
            }
        }
    }

    fn round(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let canvas = &mut self.canvas;
        let full = std::f64::consts::TAU;
        if kind == 41 {
            let (x, y) = record.point(8)?;
            let radius = f64::from(record.u32(16)?);
            let (from, sweep) = (record.f32(20)?.to_radians(), record.f32(24)?.to_radians());
            let points = Canvas::arc_points(
                [x - radius, y - radius, x + radius, y + radius],
                -from,
                -sweep.clamp(-full, full),
            );
            canvas.continue_with(&points[..1], false);
            canvas.continue_with(&points[1..], true);
            return Some(());
        }
        let frame = record.rectangle(8)?;
        match kind {
            42 => {
                let path = canvas.figure(&Canvas::arc_points(frame, 0.0, full), true, true);
                canvas.paint(&path, true, true);
            }
            43 => {
                let path = canvas.rectangle_path(frame);
                canvas.paint(&path, true, true);
            }
            44 => {
                let path = rounded(canvas, frame, record.point(24)?);
                canvas.paint(&path, true, true);
            }
            _ => {
                let (from, sweep) = canvas.arc_angles(frame, record.point(24)?, record.point(32)?);
                arc(canvas, kind - 45, frame, from, sweep);
            }
        }
        Some(())
    }

    fn region(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        let at = match kind {
            71 => 32,
            72 => 40,
            _ => 28,
        };
        let path = region_path(record, at)?;
        let before = self.canvas.context.brush.clone();
        if kind != 74 {
            self.select(record.u32(28)?);
        }
        if kind != 72 {
            self.canvas.paint(&path, true, false);
        }
        self.canvas.context.brush = before;
        Some(())
    }

    fn bitmap(&mut self, kind: u32, record: Record<'_>) -> Option<()> {
        // Where it goes: two records give the size of the source alone.
        let (target, source, fields) = match kind {
            81 => {
                let [x, y] = [record.long(24)?, record.long(28)?];
                (
                    [x, y, record.long(72)?, record.long(76)?],
                    [32, 36, 40, 44].map(|at| record.i32(at)),
                    48,
                )
            }
            80 => {
                let source = [32, 36, 40, 44].map(|at| record.i32(at));
                let size = (record.long(40)?, record.long(44)?);
                (
                    [record.long(24)?, record.long(28)?, size.0, size.1],
                    source,
                    48,
                )
            }
            _ => {
                let size = (record.long(32)?, record.long(36)?);
                let whole = kind == 76 || kind == 78;
                (
                    [record.long(24)?, record.long(28)?, size.0, size.1],
                    [
                        record.i32(44),
                        record.i32(48),
                        if whole {
                            record.i32(32)
                        } else {
                            record.i32(100)
                        },
                        if whole {
                            record.i32(36)
                        } else {
                            record.i32(104)
                        },
                    ],
                    84,
                )
            }
        };
        let operation = match kind {
            81 => record.u32(68)?,
            80 => 0x00CC_0020,
            114 | 116 => 0x00CC_0020,
            _ => record.u32(40)?,
        };
        let has_bitmap = record.u32(fields + 4).unwrap_or(0) > 0;
        let canvas = &mut self.canvas;
        if !has_bitmap {
            let plain = match operation >> 16 & 0xFF {
                0xF0 => None,
                0x00 => Some("#000000"),
                0xFF => Some("#FFFFFF"),
                _ => return Some(()),
            };
            let [x, y, width, height] = target;
            let path = canvas.rectangle_path([x, y, x + width, y + height]);
            let before = canvas.context.brush.clone();
            if let Some(color) = plain {
                canvas.context.brush = Brush::Solid(color.into());
            }
            canvas.paint(&path, true, false);
            canvas.context.brush = before;
            return Some(());
        }
        let bitmap = record.bitmap(fields)?;
        let (mixing, opacity) = match kind {
            114 => {
                let function = record.u32(40)?.to_le_bytes();
                let mixing = if function[3] & 1 != 0 {
                    Mixing::Alpha
                } else {
                    Mixing::Copy
                };
                (mixing, f64::from(function[2]) / 255.0)
            }
            116 => {
                let [red, green, blue, _] = record.u32(40)?.to_le_bytes();
                (Mixing::Except([red, green, blue]), 1.0)
            }
            _ => match mixing_of(operation) {
                Some(mixing) => (mixing, 1.0),
                None => return Some(()),
            },
        };
        let [x, y, width, height] = source;
        let (mut x, mut y, mut width, mut height) = (x?, y?, width?, height?);
        if matches!(kind, 76 | 77 | 114 | 116) {
            // The source has logical units of its own.
            let mut matrix = IDENTITY;
            for (index, value) in matrix.iter_mut().enumerate() {
                *value = record.f32(52 + index * 4)?;
            }
            let [a, _, _, d, e, f] = matrix;
            if a != 0.0 && d != 0.0 {
                x = (f64::from(x) * a + e).round() as i32;
                y = (f64::from(y) * d + f).round() as i32;
                width = (f64::from(width) * a).round() as i32;
                height = (f64::from(height) * d).round() as i32;
            }
        }
        if matches!(kind, 80 | 81) {
            // These count from the last line of a bitmap.
            y = bitmap
                .size()
                .1
                .cast_signed()
                .checked_sub(y)?
                .checked_sub(height.checked_abs()?)?;
        }
        let part = bitmap.part(x, y, width, height)?.mixed(mixing);
        // A mirrored source mirrors the picture.
        let mut target = target;
        if width < 0 {
            target = [target[0] + target[2], target[1], -target[2], target[3]];
        }
        if height < 0 {
            target = [target[0], target[1] + target[3], target[2], -target[3]];
        }
        canvas.picture(&part, target, opacity);
        Some(())
    }

    fn gradient(&mut self, record: Record<'_>) -> Option<()> {
        let (corners, shapes, mode) = (
            record.u32(24)? as usize,
            record.u32(28)? as usize,
            record.u32(32)?,
        );
        let corner = |index: u32| {
            let index = index as usize;
            let at = 36 + index.checked_mul(16).filter(|_| index < corners)?;
            let channel = |at: usize| Some(u32::from(record.u16(at)? >> 8));
            let shade = channel(at + 8)? | channel(at + 10)? << 8 | channel(at + 12)? << 16;
            Some((record.point(at)?, shade))
        };
        let first = corners.checked_mul(16)?.checked_add(36)?;
        for shape in 0..shapes.min(100_000) {
            if mode < 2 {
                let at = first + shape * 8;
                let (start, from) = corner(record.u32(at)?)?;
                let (end, to) = corner(record.u32(at + 4)?)?;
                self.canvas.gradient(
                    [start.0, start.1, end.0, end.1],
                    &color(from),
                    &color(to),
                    mode == 1,
                );
            } else {
                // A triangle is drawn in the mean of its colours.
                let at = first + shape * 12;
                let corners = [
                    corner(record.u32(at)?)?,
                    corner(record.u32(at + 4)?)?,
                    corner(record.u32(at + 8)?)?,
                ];
                let channel = |shift: u32| {
                    let sum: u32 = corners.iter().map(|(_, color)| color >> shift & 0xFF).sum();
                    (sum / 3) << shift
                };
                let shade = channel(0) | channel(8) | channel(16);
                let canvas = &mut self.canvas;
                let before =
                    std::mem::replace(&mut canvas.context.brush, Brush::Solid(color(shade)));
                let path = canvas.figure(&corners.map(|(point, _)| point), false, true);
                canvas.paint(&path, true, false);
                canvas.context.brush = before;
            }
        }
        Some(())
    }

    fn small_text(&mut self, record: Record<'_>) -> Option<()> {
        let count = record.u32(16)? as usize;
        let options = record.u32(20)?;
        let (rectangle, at): (_, usize) = if options & 0x100 != 0 {
            ([0.0; 4], 36)
        } else {
            (record.rectangle(36)?, 52)
        };
        let text = if options & 0x200 != 0 {
            record
                .0
                .get(at..at.checked_add(count)?)?
                .iter()
                .map(|byte| char::from(*byte))
                .collect()
        } else {
            wide(record, at, count)?
        };
        self.canvas.text(TextLine {
            text,
            advances: Vec::new(),
            rises: Vec::new(),
            at: record.point(8)?,
            rectangle,
            filled: options & 2 != 0,
            clipped: options & 4 != 0,
        });
        Some(())
    }
}

pub(super) fn clip_mode(mode: u32) -> Option<ClipMode> {
    match mode {
        1 => Some(ClipMode::Intersect),
        4 => Some(ClipMode::Exclude),
        5 => Some(ClipMode::Replace),
        // Or and exclusive or: the clip that is there stays.
        _ => None,
    }
}

/// The rectangles of a region as a path in dots of the device.
fn region_path(record: Record<'_>, at: usize) -> Option<String> {
    let count = record.u32(at + 8)? as usize;
    let first = at.checked_add(record.u32(at)? as usize)?;
    if record.0.len() < first.checked_add(count.checked_mul(16)?)? {
        return None;
    }
    let mut path = String::new();
    for index in 0..count {
        let [left, top, right, bottom] = record.rectangle(first + index * 16)?;
        path.push_str(&format!("M{left} {top}H{right}V{bottom}H{left}Z"));
    }
    Some(path)
}

pub(super) fn brush(style: u32, value: u32, hatch: u32) -> Brush {
    match style {
        0 => Brush::Solid(color(value)),
        2 => Brush::Hatch(hatch, color(value)),
        1 => Brush::None,
        _ => Brush::Solid(color(value)),
    }
}

/// A font as `LOGFONTW` gives it.
fn font(record: Record<'_>, at: usize) -> Option<Font> {
    let flag = |offset: usize| record.0.get(at + offset).copied();
    Some(Font {
        height: record.long(at)?,
        width: f64::from(record.i32(at + 4)?.unsigned_abs()),
        escapement: record.long(at + 8)?,
        weight: record.u32(at + 16)?,
        italic: flag(20)? != 0,
        underline: flag(21)? != 0,
        strike_out: flag(22)? != 0,
        charset: flag(23)?,
        face: {
            let name = wide(record, at + 28, 32)?;
            let name = name.split('\0').next().unwrap_or_default().trim();
            if name.is_empty() {
                "Arial".into()
            } else {
                name.to_owned()
            }
        },
    })
}

/// `count` units of UTF-16.
fn wide(record: Record<'_>, at: usize, count: usize) -> Option<String> {
    let units = record
        .0
        .get(at..at.checked_add(count.checked_mul(2)?)?)?
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    Some(
        char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

/// The text that an `EMRTEXT` at `at` gives.
fn text(record: Record<'_>, at: usize, is_wide: bool, charset: u8) -> Option<TextLine> {
    let count = record.u32(at + 8)? as usize;
    let start = record.u32(at + 12)? as usize;
    let options = record.u32(at + 16)?;
    let rectangle = record.rectangle(at + 20)?;
    let spacing = record.u32(at + 36)? as usize;
    // Numbers of shapes in the font, which only the font can name.
    let shapes = options & 0x10 != 0;
    let (text, units): (String, Vec<usize>) = if count == 0 || shapes {
        (String::new(), Vec::new())
    } else if is_wide {
        let text = wide(record, start, count)?;
        let units = text.chars().map(char::len_utf16).collect();
        (text, units)
    } else {
        super::decoded(record.0.get(start..start.checked_add(count)?)?, charset)
    };
    // Each unit has its room, and with ETO_PDY how far it goes down too.
    let step = if options & 0x2000 != 0 { 8 } else { 4 };
    let mut advances = Vec::with_capacity(units.len());
    let mut rises = Vec::new();
    if spacing != 0 {
        let mut unit = 0usize;
        for units in units {
            let room = (unit..unit + units)
                .map(|unit| record.long(spacing.checked_add(unit * step)?))
                .sum::<Option<f64>>();
            let Some(room) = room else {
                advances.clear();
                break;
            };
            advances.push(room);
            if step == 8 {
                rises.push(record.long(spacing.checked_add(unit * step + 4)?)?);
            }
            unit += units;
        }
    }
    Some(TextLine {
        text,
        advances,
        rises,
        at: record.point(at)?,
        rectangle,
        filled: options & 2 != 0,
        clipped: options & 4 != 0,
    })
}

/// A rectangle with corners of this size.
pub(super) fn rounded(canvas: &Canvas, frame: [f64; 4], corner: Point) -> String {
    use std::f64::consts::{FRAC_PI_2, PI};
    let [left, top, right, bottom] = frame;
    let (width, height) = (
        corner.0.abs().min((right - left).abs()),
        corner.1.abs().min((bottom - top).abs()),
    );
    let corners = [
        (left, top, PI),
        (right - width, top, -FRAC_PI_2),
        (right - width, bottom - height, 0.0),
        (left, bottom - height, FRAC_PI_2),
    ];
    let mut points = Vec::new();
    for (x, y, from) in corners {
        let arc = Canvas::arc_points([x, y, x + width, y + height], from, FRAC_PI_2);
        if let Some(last) = points.last().copied() {
            // The straight side, as a curve.
            points.extend([last, arc[0], arc[0]]);
        }
        let skipped = usize::from(!points.is_empty());
        points.extend(&arc[skipped..]);
    }
    canvas.figure(&points, true, true)
}

/// An arc (0), a chord (1), a pie (2), or an arc that the line goes on with
/// (10).
pub(super) fn arc(canvas: &mut Canvas, kind: u32, frame: [f64; 4], from: f64, sweep: f64) {
    let points = Canvas::arc_points(frame, from, sweep);
    match kind {
        1 => {
            let path = canvas.figure(&points, true, true);
            canvas.paint(&path, true, true);
        }
        2 => {
            let centre = (
                f64::midpoint(frame[0], frame[2]),
                f64::midpoint(frame[1], frame[3]),
            );
            let mut all = vec![centre, centre, points[0], points[0]];
            all.extend(&points[1..]);
            let path = canvas.figure(&all, true, true);
            canvas.paint(&path, true, true);
        }
        10 => {
            canvas.continue_with(&points[..1], false);
            canvas.continue_with(&points[1..], true);
        }
        _ => {
            let path = canvas.figure(&points, true, false);
            canvas.paint(&path, false, true);
        }
    }
}
