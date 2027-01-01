//! EMF+ records (MS-EMFPLUS), which GDI+ writes into comments of an EMF.
//! Most files also say the same in plain records, in fewer colours and with
//! dots for soft shadows; Office draws the EMF+ ones, and so does this. Plain
//! records count between `GetDC` and the next EMF+ record.

use std::collections::HashMap;
use std::fmt::Write;

use super::bitmap::{Bitmap, Mixing};
use super::canvas::{
    Canvas, ClipMode, Font, IDENTITY, Matrix, Point, TextLine, fmt, precise, then,
};
use super::emf::Record;

const MAX_POINTS: usize = 8_000_000;
/// The most regions in one region, one inside of another.
const MAX_DEPTH: usize = 32;

/// A colour and how much of it is seen.
#[derive(Clone, Debug)]
struct Shade(String, f64);

impl Shade {
    fn of(argb: u32) -> Self {
        let [blue, green, red, alpha] = argb.to_le_bytes();
        Self(
            format!("#{red:02X}{green:02X}{blue:02X}"),
            f64::from(alpha) / 255.0,
        )
    }

    fn mixed(from: u32, to: u32, share: f64) -> Self {
        let (from, to) = (from.to_le_bytes(), to.to_le_bytes());
        let mut mixed = [0u8; 4];
        for ((channel, from), to) in mixed.iter_mut().zip(from).zip(to) {
            *channel = (f64::from(from) + (f64::from(to) - f64::from(from)) * share)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
        Self::of(u32::from_le_bytes(mixed))
    }

    /// The colour as an attribute: `fill` or `stroke`.
    fn attribute(&self, name: &str) -> String {
        if self.1 < 1.0 {
            format!(
                r#" {name}="{}" {name}-opacity="{}""#,
                self.0,
                crate::svg::number(self.1, 3)
            )
        } else {
            format!(r#" {name}="{}""#, self.0)
        }
    }
}

#[derive(Clone, Debug)]
enum Paint {
    Solid(Shade),
    Linear {
        frame: [f64; 4],
        wrap: u32,
        transform: Matrix,
        stops: Vec<(f64, Shade)>,
    },
    /// From the middle of a shape to its edge.
    Radial {
        frame: [f64; 4],
        centre: Point,
        transform: Matrix,
        stops: Vec<(f64, Shade)>,
    },
}

#[derive(Clone, Debug)]
struct Stroke {
    paint: Paint,
    width: f64,
    /// Whether the width counts dots, not units of the drawing.
    dots: bool,
    caps: [i32; 2],
    heads: [Option<Head>; 2],
    join: i32,
    miter: f64,
    dashes: Vec<f64>,
}

/// An arrowhead: shapes in units of the line's width, the line's end being at
/// 0, 0 and the head pointing up.
#[derive(Clone, Debug)]
struct Head {
    figures: Vec<Figure>,
    filled: bool,
    scale: f64,
    /// How far before its end the line stops.
    inset: f64,
}

#[derive(Clone, Debug, Default)]
struct Figure {
    /// The start, and lines and curves from there.
    start: Point,
    parts: Vec<Part>,
    closed: bool,
}

#[derive(Clone, Copy, Debug)]
enum Part {
    Line(Point),
    Curve([Point; 3]),
}

impl Part {
    fn end(self) -> Point {
        match self {
            Self::Line(point) => point,
            Self::Curve(points) => points[2],
        }
    }
}

enum Object {
    Paint(Paint),
    Stroke(Box<Stroke>),
    Path(Vec<Figure>),
    Region(Region),
    Image(Option<Bitmap>),
    /// With the unit of its size.
    Font(Font, u32),
    Other,
}

enum Region {
    Everything,
    Nothing,
    Frame([f64; 4]),
    Path(Vec<Figure>),
    Both(u32, Box<Region>, Box<Region>),
}

#[derive(Clone)]
struct State {
    world: Matrix,
    page: f64,
    /// Where the coordinates of a container start.
    container: Matrix,
    clip: Option<usize>,
}

#[derive(Default)]
pub(super) struct Plus {
    active: bool,
    /// Whether the plain records that follow count.
    open: bool,
    objects: HashMap<u8, Object>,
    /// An object that goes on in the next record: its bytes so far.
    pending: Vec<u8>,
    state: State,
    saved: Vec<(u32, State)>,
    /// Dots to the inch.
    inch: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            world: IDENTITY,
            page: 1.0,
            container: IDENTITY,
            clip: None,
        }
    }
}

impl Plus {
    /// Whether plain records that draw say something again.
    pub fn is_speaking(&self) -> bool {
        self.active && !self.open
    }

    pub fn play(&mut self, mut bytes: &[u8], canvas: &mut Canvas) {
        canvas.flush();
        let before = canvas.context.clone();
        while bytes.len() >= 12 && !canvas.is_full() {
            let record = Record(bytes);
            let (Some(kind), Some(flags), Some(size), Some(length)) =
                (record.u16(0), record.u16(2), record.u32(4), record.u32(8))
            else {
                break;
            };
            let data = bytes
                .get(12..12usize.saturating_add(length as usize))
                .unwrap_or_default();
            self.open = false;
            let _ = self.record(kind, flags, Record(data), canvas);
            let size = (size as usize).max(12).min(bytes.len());
            bytes = &bytes[size..];
        }
        canvas.context = before;
    }

    /// Sets the canvas to the coordinates and the clip of these records.
    fn prepare(&self, canvas: &mut Canvas) {
        canvas.reset_coordinates();
        let State {
            world,
            page,
            container,
            clip,
        } = &self.state;
        canvas.context.world = then(then(*world, [*page, 0.0, 0.0, *page, 0.0, 0.0]), *container);
        canvas.context.raster_operation = 13;
        canvas.context.winding = false;
        canvas.set_clip(*clip);
    }

    #[allow(clippy::too_many_lines)]
    fn record(
        &mut self,
        kind: u16,
        flags: u16,
        data: Record<'_>,
        canvas: &mut Canvas,
    ) -> Option<()> {
        let id = (flags & 0xFF) as u8;
        let prepended = flags & 0x2000 == 0;
        let combined = |world: Matrix, next: Matrix| {
            if prepended {
                then(next, world)
            } else {
                then(world, next)
            }
        };
        self.prepare(canvas);
        match kind {
            0x4001 => {
                self.active = true;
                self.inch = f64::from(data.u32(8)?).max(1.0);
            }
            0x4004 => self.open = true,
            0x4008 => self.object(flags, data)?,
            0x4009 => {
                let shade = Shade::of(data.u32(0)?);
                canvas.raw_path("M-1e5 -1e5H1e5V1e5H-1e5Z", &shade.attribute("fill"));
            }
            0x400A => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let count = data.u32(4)? as usize;
                for frame in frames(data, 8, count, flags)? {
                    let path = canvas.rectangle_path(frame);
                    fill(canvas, &path, &paint);
                }
            }
            0x400B => {
                let count = data.u32(0)? as usize;
                for [left, top, right, bottom] in frames(data, 4, count, flags)? {
                    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
                    self.outline(canvas, id, &[polygon(&corners, true)?])?;
                }
            }
            0x400C => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let count = data.u32(4)? as usize;
                let corners = places(data, 8, count, flags)?;
                let path = drawn(canvas, &[polygon(&corners, true)?]);
                fill(canvas, &path, &paint);
            }
            0x400D => {
                let count = data.u32(0)? as usize;
                let corners = places(data, 4, count, flags)?;
                let line = polygon(&corners, flags & 0x2000 != 0)?;
                self.outline(canvas, id, &[line])?;
            }
            0x400E | 0x4010 => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let (at, angles) = if kind == 0x4010 {
                    (12, (data.f32(4)?, data.f32(8)?))
                } else {
                    (4, (0.0, 360.0))
                };
                let frame = *frames(data, at, 1, flags)?.first()?;
                let path = drawn(canvas, &[ellipse(frame, angles, kind == 0x4010, true)]);
                fill(canvas, &path, &paint);
            }
            0x400F | 0x4011 | 0x4012 => {
                let whole = kind == 0x400F;
                let (at, angles) = if whole {
                    (0, (0.0, 360.0))
                } else {
                    (8, (data.f32(0)?, data.f32(4)?))
                };
                let frame = *frames(data, at, 1, flags)?.first()?;
                let figure = ellipse(frame, angles, kind == 0x4011, kind != 0x4012);
                self.outline(canvas, id, &[figure])?;
            }
            0x4013 => {
                let paint = self.paint(flags, data.u32(0)?)?;
                if let Object::Region(region) = self.objects.get(&id)? {
                    let path = match region {
                        Region::Frame(frame) => canvas.rectangle_path(*frame),
                        Region::Path(figures) => drawn(canvas, figures),
                        _ => return None,
                    };
                    fill(canvas, &path, &paint);
                }
            }
            0x4014 => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let Object::Path(figures) = self.objects.get(&id)? else {
                    return None;
                };
                let path = drawn(canvas, figures);
                fill(canvas, &path, &paint);
            }
            0x4015 => {
                let Object::Path(figures) = self.objects.get(&id)? else {
                    return None;
                };
                let figures = figures.clone();
                self.outline(canvas, (data.u32(0)? & 0xFF) as u8, &figures)?;
            }
            0x4019 => {
                let count = data.u32(0)? as usize;
                let points = places(data, 4, count, flags)?;
                let parts = points.get(1..)?.chunks_exact(3);
                let figure = Figure {
                    start: points[0],
                    parts: parts
                        .map(|curve| Part::Curve([curve[0], curve[1], curve[2]]))
                        .collect(),
                    closed: false,
                };
                self.outline(canvas, id, &[figure])?;
            }
            0x401A | 0x401B => self.picture(kind, flags, data, canvas)?,
            0x401C => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let count = data.u32(8)? as usize;
                let (x, y) = (data.f32(12)?, data.f32(16)?);
                let text = wide(data, 28, count)?;
                self.text(canvas, id, &paint, |size, ascent| {
                    vec![(text, (x + size / 6.0, y + ascent), Vec::new())]
                })?;
            }
            0x4036 => {
                let paint = self.paint(flags, data.u32(0)?)?;
                let (options, moved) = (data.u32(4)?, data.u32(8)? != 0);
                let count = data.u32(12)? as usize;
                // Without this they are numbers of shapes in the font.
                if options & 1 == 0 {
                    return None;
                }
                let text = wide(data, 16, count)?;
                let at = 16 + count.checked_mul(2)?;
                let points = places(data, at, if options & 4 != 0 { 1 } else { count }, 0)?;
                if moved {
                    let matrix = matrix(data, at + points.len() * 8)?;
                    canvas.context.world = then(matrix, canvas.context.world);
                }
                // One line of text with places of its own for each character.
                let first = *points.first()?;
                let level = points.iter().all(|point| (point.1 - first.1).abs() < 1e-3);
                self.text(canvas, id, &paint, |size, _| {
                    if points.len() < 2 || points.len() != text.chars().count() {
                        vec![(text, first, Vec::new())]
                    } else if level {
                        let mut advances = points
                            .windows(2)
                            .map(|pair| pair[1].0 - pair[0].0)
                            .collect::<Vec<_>>();
                        advances.push(size / 2.0);
                        vec![(text, first, advances)]
                    } else {
                        text.chars()
                            .zip(&points)
                            .map(|(character, point)| (character.into(), *point, Vec::new()))
                            .collect()
                    }
                })?;
            }
            0x4025 | 0x4028 => self.saved.push((data.u32(0)?, self.state.clone())),
            0x4027 => {
                let rectangle = |at: usize| {
                    Some([
                        data.f32(at)?,
                        data.f32(at + 4)?,
                        data.f32(at + 8)?,
                        data.f32(at + 12)?,
                    ])
                };
                let (target, source) = (rectangle(0)?, rectangle(16)?);
                self.saved.push((data.u32(32)?, self.state.clone()));
                let scale = (target[2] / source[2], target[3] / source[3]);
                if scale.0.is_finite() && scale.1.is_finite() {
                    let moved = [
                        scale.0,
                        0.0,
                        0.0,
                        scale.1,
                        target[0] - source[0] * scale.0,
                        target[1] - source[1] * scale.1,
                    ];
                    self.state.container = then(moved, canvas.context.world);
                    self.state.world = IDENTITY;
                    self.state.page = 1.0;
                }
            }
            0x4026 | 0x4029 => {
                let id = data.u32(0)?;
                let index = self.saved.iter().rposition(|(saved, _)| *saved == id)?;
                self.state = self.saved[index].1.clone();
                self.saved.truncate(index);
            }
            0x402A => self.state.world = matrix(data, 0)?,
            0x402B => self.state.world = IDENTITY,
            0x402C => self.state.world = combined(self.state.world, matrix(data, 0)?),
            0x402D => {
                let moved = [1.0, 0.0, 0.0, 1.0, data.f32(0)?, data.f32(4)?];
                self.state.world = combined(self.state.world, moved);
            }
            0x402E => {
                let scaled = [data.f32(0)?, 0.0, 0.0, data.f32(4)?, 0.0, 0.0];
                self.state.world = combined(self.state.world, scaled);
            }
            0x402F => {
                let (sine, cosine) = data.f32(0)?.to_radians().sin_cos();
                let turned = [cosine, sine, -sine, cosine, 0.0, 0.0];
                self.state.world = combined(self.state.world, turned);
            }
            0x4030 => {
                // World, display, dot, point, inch, document, millimetre.
                let unit = match flags & 0xFF {
                    3 => self.inch / 72.0,
                    4 => self.inch,
                    5 => self.inch / 300.0,
                    6 => self.inch / 25.4,
                    _ => 1.0,
                };
                self.state.page = unit * data.f32(0)?;
            }
            0x4031 => self.state.clip = None,
            0x4032..=0x4034 => {
                let mode = u32::from(flags >> 8 & 0xF);
                let region = match kind {
                    0x4032 => {
                        let frame = *frames(data, 0, 1, 0)?.first()?;
                        &Region::Frame(frame)
                    }
                    0x4033 => match self.objects.get(&id)? {
                        Object::Path(figures) => &Region::Path(figures.clone()),
                        _ => return None,
                    },
                    _ => match self.objects.get(&id)? {
                        Object::Region(region) => region,
                        _ => return None,
                    },
                };
                clip(canvas, region, mode, 0);
                self.state.clip = canvas.clip();
            }
            0x4035 => {
                canvas.move_clip((data.f32(0)?, data.f32(4)?));
                self.state.clip = canvas.clip();
            }
            _ => {}
        }
        Some(())
    }

    fn object(&mut self, flags: u16, data: Record<'_>) -> Option<()> {
        let id = (flags & 0xFF) as u8;
        let whole;
        let bytes = if flags & 0x8000 != 0 {
            let total = data.u32(0)? as usize;
            self.pending.extend_from_slice(data.0.get(4..)?);
            if self.pending.len() < total {
                return Some(());
            }
            whole = std::mem::take(&mut self.pending);
            &whole[..]
        } else if self.pending.is_empty() {
            data.0
        } else {
            whole = [std::mem::take(&mut self.pending), data.0.to_vec()].concat();
            &whole[..]
        };
        let data = Record(bytes);
        let object = match flags >> 8 & 0x7F {
            1 => paint(data).map(Object::Paint),
            2 => stroke(data, self.inch).map(|stroke| Object::Stroke(Box::new(stroke))),
            3 => figures(data).map(Object::Path),
            4 => region(data, &mut 8, 0).map(Object::Region),
            5 => Some(Object::Image(picture(bytes))),
            6 => font(data).map(|(font, unit)| Object::Font(font, unit)),
            _ => None,
        };
        self.objects.insert(id, object.unwrap_or(Object::Other));
        Some(())
    }

    /// The brush of a record, or the colour that stands in its place.
    fn paint(&self, flags: u16, value: u32) -> Option<Paint> {
        if flags & 0x8000 != 0 {
            return Some(Paint::Solid(Shade::of(value)));
        }
        match self.objects.get(&((value & 0xFF) as u8))? {
            Object::Paint(paint) => Some(paint.clone()),
            _ => None,
        }
    }

    fn outline(&self, canvas: &mut Canvas, pen: u8, figures: &[Figure]) -> Option<()> {
        let Object::Stroke(stroke) = self.objects.get(&pen)? else {
            return None;
        };
        let scale = canvas.scale();
        let width = if stroke.dots {
            stroke.width
        } else {
            stroke.width * scale
        }
        .max(1.0);
        let unit = width / scale.max(1e-9);
        let mut attributes = attribute(canvas, &stroke.paint, "stroke")?;
        let _ = write!(
            attributes,
            r#" fill="none" stroke-width="{}" stroke-linejoin="{}""#,
            fmt(width),
            match stroke.join {
                1 => "bevel",
                2 => "round",
                _ => "miter",
            }
        );
        if !matches!(stroke.join, 1 | 2) {
            let _ = write!(attributes, r#" stroke-miterlimit="{}""#, fmt(stroke.miter));
        }
        match stroke.caps[0] & 0xF {
            1 if stroke.caps[0] < 16 => attributes.push_str(r#" stroke-linecap="square""#),
            2 if stroke.caps[0] < 16 => attributes.push_str(r#" stroke-linecap="round""#),
            _ => {}
        }
        if !stroke.dashes.is_empty() {
            let dashes = stroke.dashes.iter().map(|dash| fmt(dash * width));
            let _ = write!(
                attributes,
                r#" stroke-dasharray="{}""#,
                dashes.collect::<Vec<_>>().join(" ")
            );
        }
        let mut lines = figures.to_vec();
        let mut heads = Vec::new();
        for line in &mut lines {
            if line.closed || line.parts.is_empty() {
                continue;
            }
            for (end, head) in stroke.heads.iter().enumerate() {
                if let Some(head) = head {
                    heads.extend(
                        line.take_head(head, end == 1, unit)
                            .map(|figures| (drawn(canvas, &figures), head.filled)),
                    );
                }
            }
        }
        let path = drawn(canvas, &lines);
        canvas.raw_path(&path, &attributes);
        if !heads.is_empty() {
            let filled = attribute(canvas, &stroke.paint, "fill")?;
            let edge = attribute(canvas, &stroke.paint, "stroke")?;
            for (path, is_filled) in heads {
                if is_filled {
                    canvas.raw_path(&path, &filled);
                } else {
                    let edge = format!(r#"{edge} fill="none" stroke-width="{}""#, fmt(width));
                    canvas.raw_path(&path, &edge);
                }
            }
        }
        Some(())
    }

    fn picture(&self, kind: u16, flags: u16, data: Record<'_>, canvas: &mut Canvas) -> Option<()> {
        let Object::Image(Some(image)) = self.objects.get(&((flags & 0xFF) as u8))? else {
            return None;
        };
        let source = *frames(data, 8, 1, 0)?.first()?;
        let place = if kind == 0x401A {
            let [left, top, right, bottom] = *frames(data, 24, 1, flags)?.first()?;
            [right - left, 0.0, 0.0, bottom - top, left, top]
        } else {
            let corners = places(data, 28, 3, flags)?;
            let (first, across, down) = (corners[0], corners[1], corners[2]);
            [
                across.0 - first.0,
                across.1 - first.1,
                down.0 - first.0,
                down.1 - first.1,
                first.0,
                first.1,
            ]
        };
        let part = image.part(
            source[0].round() as i32,
            source[1].round() as i32,
            (source[2] - source[0]).round() as i32,
            (source[3] - source[1]).round() as i32,
        )?;
        canvas.context.world = then(place, canvas.context.world);
        canvas.picture(&part.mixed(Mixing::Seen), [0.0, 0.0, 1.0, 1.0], 1.0);
        Some(())
    }

    /// Writes texts, each with where its first letter stands.
    fn text(
        &self,
        canvas: &mut Canvas,
        font: u8,
        paint: &Paint,
        lines: impl FnOnce(f64, f64) -> Vec<(String, Point, Vec<f64>)>,
    ) -> Option<()> {
        let Object::Font(font, unit) = self.objects.get(&font)? else {
            return None;
        };
        let mut font = font.clone();
        let size = -font.height
            * match unit {
                3 => self.inch / 72.0,
                4 => self.inch,
                5 => self.inch / 300.0,
                6 => self.inch / 25.4,
                _ => 1.0,
            };
        font.height = -size;
        let (ascent, _) = crate::ooxml::font_metrics::reach_of(&font.face);
        let shade = match paint {
            Paint::Solid(shade) => shade.0.clone(),
            Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => stops.first()?.1.0.clone(),
        };
        canvas.context.font = font;
        canvas.context.text_color = shade;
        canvas.context.opaque = false;
        // On the line that the letters stand on.
        canvas.context.align = 24;
        for (text, at, advances) in lines(size, ascent * size) {
            canvas.text(TextLine {
                text,
                advances,
                rises: Vec::new(),
                at,
                rectangle: [0.0; 4],
                filled: false,
                clipped: false,
            });
        }
        Some(())
    }
}

impl Figure {
    /// Shortens the line at one end, and the head that goes there.
    fn take_head(&mut self, head: &Head, at_end: bool, unit: f64) -> Option<Vec<Self>> {
        let (tip, towards) = if at_end {
            let last = *self.parts.last()?;
            let from = match last {
                Part::Curve(points) if points[1] != points[2] => points[1],
                Part::Curve(points) => points[0],
                Part::Line(_) => self
                    .parts
                    .len()
                    .checked_sub(2)
                    .map_or(self.start, |before| self.parts[before].end()),
            };
            (last.end(), from)
        } else {
            let from = match self.parts[0] {
                Part::Line(point) => point,
                Part::Curve(points) if points[0] != self.start => points[0],
                Part::Curve(points) => points[1],
            };
            (self.start, from)
        };
        let (x, y) = (tip.0 - towards.0, tip.1 - towards.1);
        let length = x.hypot(y);
        if length < 1e-9 {
            return None;
        }
        let out = (x / length, y / length);
        let size = unit * head.scale;
        let place = |(x, y): Point| {
            (
                tip.0 + (out.0 * y - out.1 * x) * size,
                tip.1 + (out.1 * y + out.0 * x) * size,
            )
        };
        let figures = head.figures.iter().map(|figure| Self {
            start: place(figure.start),
            parts: figure
                .parts
                .iter()
                .map(|part| match part {
                    Part::Line(point) => Part::Line(place(*point)),
                    Part::Curve(points) => Part::Curve(points.map(place)),
                })
                .collect(),
            closed: figure.closed,
        });
        let figures = figures.collect();
        let inset = (head.inset * size).min(length * 0.99);
        let end = (tip.0 - out.0 * inset, tip.1 - out.1 * inset);
        if at_end {
            match self.parts.last_mut()? {
                Part::Line(point) => *point = end,
                Part::Curve(points) => points[2] = end,
            }
        } else {
            self.start = end;
        }
        Some(figures)
    }
}

/// Keeps what follows inside of a region of this kind: 0 replaces the one
/// there is, 1 is both, 2 to 5 are the others.
fn clip(canvas: &mut Canvas, region: &Region, mode: u32, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let how = match mode {
        0 => ClipMode::Replace,
        1 => ClipMode::Intersect,
        4 => ClipMode::Exclude,
        // More than there is: nothing is taken away.
        _ => {
            canvas.clear_clip();
            return;
        }
    };
    match region {
        Region::Everything => {
            if mode == 0 {
                canvas.clear_clip();
            }
        }
        Region::Nothing => canvas.clip_to("M0 0Z", how),
        Region::Frame(frame) => {
            let path = canvas.rectangle_path(*frame);
            canvas.clip_to(&path, how);
        }
        Region::Path(figures) => {
            let path = drawn(canvas, figures);
            canvas.clip_to(&path, how);
        }
        Region::Both(kind, first, second) if mode < 2 => {
            clip(canvas, first, mode, depth + 1);
            clip(canvas, second, *kind, depth + 1);
        }
        Region::Both(..) => {}
    }
}

/// Figures as a path in dots of the device.
fn drawn(canvas: &Canvas, figures: &[Figure]) -> String {
    let mut path = String::new();
    for figure in figures {
        let _ = write!(path, "M{}", canvas.to(figure.start));
        for part in &figure.parts {
            match part {
                Part::Line(point) => {
                    let _ = write!(path, "L{}", canvas.to(*point));
                }
                Part::Curve([first, second, end]) => {
                    let _ = write!(
                        path,
                        "C{} {} {}",
                        canvas.to(*first),
                        canvas.to(*second),
                        canvas.to(*end)
                    );
                }
            }
        }
        if figure.closed {
            path.push('Z');
        }
    }
    path
}

fn polygon(points: &[Point], closed: bool) -> Option<Figure> {
    let (start, rest) = points.split_first()?;
    Some(Figure {
        start: *start,
        parts: rest.iter().map(|point| Part::Line(*point)).collect(),
        closed,
    })
}

/// An ellipse or a part of one, by where it starts and how far it goes.
fn ellipse(frame: [f64; 4], (from, sweep): (f64, f64), pie: bool, closed: bool) -> Figure {
    let (width, height) = (frame[2] - frame[0], frame[3] - frame[1]);
    // The angles are those on a circle, which the ellipse stretches.
    let on_ellipse = |degrees: f64| {
        let angle = degrees.to_radians();
        let turned = (width * angle.sin()).atan2(height * angle.cos()) - angle;
        angle + (turned + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
            - std::f64::consts::PI
    };
    let (start, end) = (on_ellipse(from), on_ellipse(from + sweep));
    let points = Canvas::arc_points(frame, start, end - start);
    let curves = points[1..]
        .chunks_exact(3)
        .map(|curve| Part::Curve([curve[0], curve[1], curve[2]]));
    if pie {
        Figure {
            start: (
                f64::midpoint(frame[0], frame[2]),
                f64::midpoint(frame[1], frame[3]),
            ),
            parts: std::iter::once(Part::Line(points[0]))
                .chain(curves)
                .collect(),
            closed: true,
        }
    } else {
        Figure {
            start: points[0],
            parts: curves.collect(),
            closed,
        }
    }
}

fn fill(canvas: &mut Canvas, path: &str, paint: &Paint) {
    if let Some(mut attributes) = attribute(canvas, paint, "fill") {
        attributes.push_str(r#" fill-rule="evenodd""#);
        canvas.raw_path(path, &attributes);
    }
}

/// A brush as the value of `fill` or `stroke`.
fn attribute(canvas: &mut Canvas, paint: &Paint, name: &str) -> Option<String> {
    let stops = |stops: &[(f64, Shade)]| {
        let stops = stops.iter().map(|(place, Shade(color, seen))| {
            let seen = if *seen < 1.0 {
                format!(r#" stop-opacity="{}""#, crate::svg::number(*seen, 3))
            } else {
                String::new()
            };
            format!(
                r#"<stop offset="{}" stop-color="{color}"{seen}/>"#,
                crate::svg::number(*place, 4)
            )
        });
        stops.collect::<String>()
    };
    let world = canvas.context.world;
    let placed = |transform: Matrix| {
        let [a, b, c, d, e, f] = then(transform, world);
        format!(
            r#"gradientUnits="userSpaceOnUse" gradientTransform="matrix({} {} {} {} {} {})""#,
            precise(a),
            precise(b),
            precise(c),
            precise(d),
            fmt(e),
            fmt(f)
        )
    };
    let number = match paint {
        Paint::Solid(shade) if shade.1 <= 0.0 => return None,
        Paint::Solid(shade) => return Some(shade.attribute(name)),
        Paint::Linear {
            frame,
            wrap,
            transform,
            stops: colors,
        } => {
            let spread = match wrap {
                0 | 2 => "repeat",
                1 | 3 => "reflect",
                _ => "pad",
            };
            let definition = format!(
                r#"x1="{}" x2="{}" y1="{y}" y2="{y}" spreadMethod="{spread}" {}>{}</linearGradient>"#,
                precise(frame[0]),
                precise(frame[2]),
                placed(*transform),
                stops(colors),
                y = precise(frame[1]),
            );
            canvas.define(|number| format!(r#"<linearGradient id="p{number}" {definition}"#))
        }
        Paint::Radial {
            frame,
            centre,
            transform,
            stops: colors,
        } => {
            let radius = (frame[2] - frame[0]).max(frame[3] - frame[1]) / 2.0;
            let definition = format!(
                r#"cx="{}" cy="{}" r="{}" {}>{}</radialGradient>"#,
                precise(centre.0),
                precise(centre.1),
                precise(radius),
                placed(*transform),
                stops(colors),
            );
            canvas.define(|number| format!(r#"<radialGradient id="p{number}" {definition}"#))
        }
    };
    Some(format!(r#" {name}="url(#p{number})""#))
}

fn matrix(data: Record<'_>, at: usize) -> Option<Matrix> {
    let mut matrix = IDENTITY;
    for (index, value) in matrix.iter_mut().enumerate() {
        *value = data.f32(at + index * 4)?;
    }
    Some(matrix)
}

/// Rectangles as left, top, right and bottom; flag 0x4000 makes them short.
fn frames(data: Record<'_>, at: usize, count: usize, flags: u16) -> Option<Vec<[f64; 4]>> {
    let short = flags & 0x4000 != 0;
    let size = if short { 8 } else { 16 };
    if count > MAX_POINTS || data.0.len() < at.checked_add(count.checked_mul(size)?)? {
        return None;
    }
    (0..count)
        .map(|index| {
            let side = |side: usize| {
                let at = at + index * size;
                if short {
                    data.i16(at + side * 2).map(f64::from)
                } else {
                    data.f32(at + side * 4)
                }
            };
            let (left, top) = (side(0)?, side(1)?);
            Some([left, top, left + side(2)?, top + side(3)?])
        })
        .collect()
}

/// Points: short ones with flag 0x4000, each from the last with 0x800.
fn places(data: Record<'_>, at: usize, count: usize, flags: u16) -> Option<Vec<Point>> {
    if count > MAX_POINTS {
        return None;
    }
    if flags & 0x800 != 0 {
        let (mut at, mut last) = (at, (0.0, 0.0));
        let mut number = || {
            let byte = *data.0.get(at)?;
            if byte & 0x80 == 0 {
                at += 1;
                // Seven bits with their sign.
                Some(f64::from((byte << 1).cast_signed() >> 1))
            } else {
                let value = u16::from_be_bytes([byte & 0x7F, *data.0.get(at + 1)?]);
                at += 2;
                Some(f64::from((value << 1).cast_signed() >> 1))
            }
        };
        return (0..count)
            .map(|_| {
                last = (last.0 + number()?, last.1 + number()?);
                Some(last)
            })
            .collect();
    }
    let short = flags & 0x4000 != 0;
    let size = if short { 4 } else { 8 };
    if data.0.len() < at.checked_add(count.checked_mul(size)?)? {
        return None;
    }
    (0..count)
        .map(|index| {
            let at = at + index * size;
            if short {
                Some((f64::from(data.i16(at)?), f64::from(data.i16(at + 2)?)))
            } else {
                Some((data.f32(at)?, data.f32(at + 4)?))
            }
        })
        .collect()
}

fn wide(data: Record<'_>, at: usize, count: usize) -> Option<String> {
    let units = data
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

/// The stops of a gradient: colours with their places, or how the two
/// colours mix on the way.
fn gradient_stops(
    data: Record<'_>,
    at: &mut usize,
    flags: u32,
    from: u32,
    to: u32,
) -> Option<Vec<(f64, Shade)>> {
    let list = |at: &mut usize| {
        let count = data.u32(*at)? as usize;
        *at += 4;
        if count > 10_000 {
            return None;
        }
        let values = (0..count)
            .map(|index| data.f32(*at + index * 4))
            .collect::<Option<Vec<_>>>()?;
        *at += count * 4;
        Some(values)
    };
    if flags & 4 != 0 {
        let places = list(at)?;
        let stops = places
            .iter()
            .enumerate()
            .map(|(index, place)| Some((*place, Shade::of(data.u32(*at + index * 4)?))))
            .collect();
        *at += places.len() * 4;
        return stops;
    }
    if flags & 0x18 != 0 {
        let places = list(at)?;
        let shares = (0..places.len())
            .map(|index| data.f32(*at + index * 4))
            .collect::<Option<Vec<_>>>()?;
        *at += places.len() * 4;
        return Some(
            places
                .into_iter()
                .zip(shares)
                .map(|(place, share)| (place, Shade::mixed(from, to, share)))
                .collect(),
        );
    }
    Some(vec![(0.0, Shade::of(from)), (1.0, Shade::of(to))])
}

fn paint(data: Record<'_>) -> Option<Paint> {
    match data.u32(4)? {
        0 => Some(Paint::Solid(Shade::of(data.u32(8)?))),
        // A hatch, as the mean of its two colours.
        1 => Some(Paint::Solid(Shade::mixed(
            data.u32(12)?,
            data.u32(16)?,
            0.5,
        ))),
        3 => {
            let flags = data.u32(8)?;
            let centre = (data.f32(20)?, data.f32(24)?);
            let around = data.u32(28)? as usize;
            let edge = data.u32(32)?;
            let mut at = 32usize.checked_add(around.checked_mul(4)?)?;
            let size = data.u32(at)? as usize;
            let points = if flags & 1 != 0 {
                let path = data.0.get(at + 4..at.checked_add(4)?.checked_add(size)?)?;
                at += 4 + size;
                figures(Record(path))?
                    .iter()
                    .flat_map(|figure| {
                        std::iter::once(figure.start)
                            .chain(figure.parts.iter().map(|part| part.end()))
                            .collect::<Vec<_>>()
                    })
                    .collect()
            } else {
                let points = places(data, at + 4, size, 0)?;
                at += 4 + size * 8;
                points
            };
            let transform = if flags & 2 != 0 {
                at += 24;
                matrix(data, at - 24)?
            } else {
                IDENTITY
            };
            // The stops go from the edge to the middle.
            let mut stops = gradient_stops(data, &mut at, flags, edge, data.u32(16)?)?;
            for (place, _) in &mut stops {
                *place = 1.0 - *place;
            }
            stops.reverse();
            let mut frame = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for (x, y) in points {
                frame = [
                    frame[0].min(x),
                    frame[1].min(y),
                    frame[2].max(x),
                    frame[3].max(y),
                ];
            }
            (frame[0] < frame[2]).then_some(Paint::Radial {
                frame,
                centre,
                transform,
                stops,
            })
        }
        4 => {
            let flags = data.u32(8)?;
            let (x, y) = (data.f32(16)?, data.f32(20)?);
            let frame = [x, y, x + data.f32(24)?, y + data.f32(28)?];
            let (from, to) = (data.u32(32)?, data.u32(36)?);
            let mut at = 48;
            let transform = if flags & 2 != 0 {
                at += 24;
                matrix(data, 48)?
            } else {
                IDENTITY
            };
            Some(Paint::Linear {
                frame,
                wrap: data.u32(12)?,
                transform,
                stops: gradient_stops(data, &mut at, flags, from, to)?,
            })
        }
        _ => None,
    }
}

fn stroke(data: Record<'_>, inch: f64) -> Option<Stroke> {
    let (flags, unit) = (data.u32(8)?, data.u32(12)?);
    let mut at = 20;
    let mut scale = 1.0;
    if flags & 1 != 0 {
        let [a, b, c, d, ..] = matrix(data, at)?;
        scale = (a * d - b * c).abs().sqrt();
        at += 24;
    }
    let mut next = |bit: u32| -> Option<Option<usize>> {
        if flags & bit == 0 {
            return Some(None);
        }
        at += 4;
        data.u32(at - 4)?;
        Some(Some(at - 4))
    };
    let number = |at: Option<usize>| at.and_then(|at| data.i32(at));
    let caps = [number(next(2)?).unwrap_or(0), number(next(4)?).unwrap_or(0)];
    let join = number(next(8)?).unwrap_or(0);
    let miter = next(0x10)?.and_then(|at| data.f32(at)).unwrap_or(10.0);
    let style = number(next(0x20)?).unwrap_or(0);
    next(0x40)?;
    next(0x80)?;
    let list = |at: &mut usize| {
        let count = data.u32(*at)? as usize;
        if count > 1_000 {
            return None;
        }
        let first = *at + 4;
        *at = first + count * 4;
        (0..count)
            .map(|index| data.f32(first + index * 4))
            .collect::<Option<Vec<_>>>()
    };
    let mut dashes = match style {
        1 => vec![3.0, 1.0],
        2 => vec![1.0, 1.0],
        3 => vec![3.0, 1.0, 1.0, 1.0],
        4 => vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => Vec::new(),
    };
    if flags & 0x100 != 0 {
        dashes = list(&mut at)?;
    }
    if flags & 0x200 != 0 {
        at += 4;
    }
    if flags & 0x400 != 0 {
        list(&mut at)?;
    }
    let mut heads = [None, None];
    for (head, bit) in heads.iter_mut().zip([0x800, 0x1000]) {
        if flags & bit != 0 {
            let size = data.u32(at)? as usize;
            *head = self::head(Record(
                data.0.get(at + 4..at.checked_add(4)?.checked_add(size)?)?,
            ));
            at += 4 + size;
        }
    }
    for (head, cap) in heads.iter_mut().zip(caps) {
        if head.is_none() {
            *head = anchor(cap);
        }
    }
    let width = data.f32(16)?
        * match unit {
            3 => inch / 72.0,
            4 => inch,
            5 => inch / 300.0,
            6 => inch / 25.4,
            _ => scale,
        };
    Some(Stroke {
        paint: paint(Record(data.0.get(at..)?))?,
        width,
        dots: unit != 0,
        caps,
        heads,
        join,
        miter,
        dashes,
    })
}

/// The ends that GDI+ has ready: a square, a circle, a diamond, an arrow and
/// a triangle.
fn anchor(cap: i32) -> Option<Head> {
    let figure = match cap {
        3 => polygon(&[(-0.5, 0.0), (0.0, 0.5), (0.5, 0.0)], true)?,
        0x11 => polygon(&[(-0.7, -0.7), (0.7, -0.7), (0.7, 0.7), (-0.7, 0.7)], true)?,
        0x12 => ellipse([-1.0, -1.0, 1.0, 1.0], (0.0, 360.0), false, true),
        0x13 => polygon(&[(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)], true)?,
        0x14 => polygon(&[(0.0, 0.0), (1.0, -1.73), (-1.0, -1.73)], true)?,
        _ => return None,
    };
    Some(Head {
        figures: vec![figure],
        filled: true,
        scale: 1.0,
        inset: if cap == 0x14 { 1.0 } else { 0.0 },
    })
}

/// An end that the program made itself.
fn head(data: Record<'_>) -> Option<Head> {
    if data.u32(4)? == 1 {
        // An arrow by its width and its height.
        let (width, height) = (data.f32(8)?, data.f32(12)?);
        let (middle, filled) = (data.f32(16)?, data.u32(20)? != 0);
        let scale = data.f32(40)?;
        let mut corners = vec![(-width / 2.0, -height), (0.0, 0.0), (width / 2.0, -height)];
        if filled {
            corners.push((0.0, middle - height));
        }
        return Some(Head {
            figures: vec![polygon(&corners, filled)?],
            filled,
            scale,
            inset: if filled { height - middle } else { 0.0 },
        });
    }
    let flags = data.u32(8)?;
    let (inset, scale) = (data.f32(16)?, data.f32(36)?);
    let size = data.u32(56)? as usize;
    Some(Head {
        figures: figures(Record(data.0.get(60..60usize.checked_add(size)?)?))?,
        filled: flags & 1 != 0,
        scale,
        inset,
    })
}

fn figures(data: Record<'_>) -> Option<Vec<Figure>> {
    let count = data.u32(4)? as usize;
    let flags = data.u32(8)?;
    let points = places(data, 12, count, (flags & 0xFFFF) as u16)?;
    if flags & 0x800 != 0 {
        // The kinds of points follow points of unlike sizes: not in use.
        return None;
    }
    let at = 12 + count * if flags & 0x4000 != 0 { 4 } else { 8 };
    let kinds = data.0.get(at..)?;
    let kinds = if flags & 0x1000 != 0 {
        kinds
            .chunks_exact(2)
            .flat_map(|run| std::iter::repeat_n(run[1], usize::from(run[0] & 0x3F)))
            .take(count)
            .collect::<Vec<_>>()
    } else {
        kinds.get(..count)?.to_vec()
    };
    if kinds.len() < count {
        return None;
    }
    let mut figures = Vec::<Figure>::new();
    let mut index = 0;
    while index < count {
        let (kind, mut last) = (kinds[index] & 7, index);
        match (kind, figures.last_mut()) {
            (1, Some(figure)) => figure.parts.push(Part::Line(points[index])),
            (3, Some(figure)) if index + 2 < count => {
                figure.parts.push(Part::Curve([
                    points[index],
                    points[index + 1],
                    points[index + 2],
                ]));
                last = index + 2;
            }
            _ => figures.push(Figure {
                start: points[index],
                ..Figure::default()
            }),
        }
        if kinds[last] & 0x80 != 0
            && let Some(figure) = figures.last_mut()
        {
            figure.closed = true;
        }
        index = last + 1;
    }
    Some(figures)
}

/// A region from `at` on, which then stands after it.
fn region(data: Record<'_>, at: &mut usize, depth: usize) -> Option<Region> {
    if depth > MAX_DEPTH {
        return None;
    }
    let kind = data.u32(*at)?;
    *at += 4;
    match kind {
        1..=5 => {
            let first = region(data, at, depth + 1)?;
            let second = region(data, at, depth + 1)?;
            // `And` is 1 here as it is for a clip; `Exclude` is 4.
            Some(Region::Both(kind, Box::new(first), Box::new(second)))
        }
        0x1000_0000 => {
            *at += 16;
            Some(Region::Frame(*frames(data, *at - 16, 1, 0)?.first()?))
        }
        0x1000_0001 => {
            let size = data.u32(*at)? as usize;
            let start = at.checked_add(4)?;
            *at = start.checked_add(size)?;
            figures(Record(data.0.get(start..*at)?)).map(Region::Path)
        }
        0x1000_0002 => Some(Region::Nothing),
        _ => Some(Region::Everything),
    }
}

fn font(data: Record<'_>) -> Option<(Font, u32)> {
    let (size, unit, style) = (data.f32(4)?, data.u32(8)?, data.u32(12)?);
    let count = data.u32(20)? as usize;
    Some((
        Font {
            height: -size,
            weight: if style & 1 != 0 { 700 } else { 400 },
            italic: style & 2 != 0,
            underline: style & 4 != 0,
            strike_out: style & 8 != 0,
            face: wide(data, 24, count.min(1_000))?,
            ..Font::default()
        },
        unit,
    ))
}

/// The bitmap of an image object: a whole picture file, or its dots.
fn picture(object: &[u8]) -> Option<Bitmap> {
    let data = Record(object);
    // After the version: 1 is a bitmap, 2 another metafile.
    if data.u32(4)? != 1 {
        return None;
    }
    let (width, height, stride, format) =
        (data.i32(8)?, data.i32(12)?, data.i32(16)?, data.u32(20)?);
    let mut dots = object.get(28..)?;
    if data.u32(24)? == 1 {
        return Bitmap::from_file(dots);
    }
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let bits = (format >> 8 & 0xFF) as usize;
    let (columns, stride) = (width as usize, usize::try_from(stride).ok()?);
    if columns.checked_mul(height as usize)? > 64 * 1024 * 1024 {
        return None;
    }
    let mut palette = Vec::new();
    if format & 0x1_0000 != 0 {
        let count = (Record(dots).u32(4)? as usize).min(256);
        palette = (0..count)
            .map(|index| Record(dots).u32(8 + index * 4))
            .collect::<Option<Vec<_>>>()?;
        dots = dots.get(8 + count * 4..)?;
    } else if !matches!(bits, 24 | 32) {
        return None;
    }
    let premultiplied = format & 0x8_0000 != 0;
    let alpha = format & 0x4_0000 != 0;
    let mut rgba = Vec::new();
    for row in 0..height as usize {
        let start = row.checked_mul(stride)?;
        let line = dots.get(start..)?;
        for column in 0..columns {
            let [blue, green, red, seen] = if palette.is_empty() {
                let size = bits / 8;
                let dot = line.get(column * size..(column + 1) * size)?;
                [dot[0], dot[1], dot[2], if alpha { dot[3] } else { 255 }]
            } else {
                let byte = usize::from(*line.get(column * bits / 8)?);
                let shift = 8 - bits - column * bits % 8;
                let index = byte >> shift & ((1 << bits) - 1);
                palette.get(index).copied().unwrap_or(0).to_le_bytes()
            };
            let channel = |value: u8| {
                if premultiplied && seen > 0 {
                    (u16::from(value) * 255 / u16::from(seen)).min(255) as u8
                } else {
                    value
                }
            };
            rgba.extend([channel(red), channel(green), channel(blue), seen]);
        }
    }
    Bitmap::from_raw(width, height, rgba)
}
