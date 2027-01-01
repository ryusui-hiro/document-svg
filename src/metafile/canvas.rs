//! What a Windows metafile draws on: the pens, brushes, fonts and coordinates
//! of a GDI device context, and the SVG that comes of them. EMF and WMF
//! records differ in how they are written, not in what they do here.

use std::fmt::Write;

use super::bitmap::Bitmap;
use crate::ooxml::font_metrics::{FontMetrics, is_east_asian, reach_of, with_fallback};
use crate::ooxml::symbol_font::symbol_font_text;

pub(super) type Point = (f64, f64);

/// The most characters of SVG that a metafile may come to.
const MAX_OUTPUT: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pen {
    pub color: String,
    /// In logical units; 0 is one dot of the device.
    pub width: f64,
    pub dashes: Vec<f64>,
    /// Dashes count in dots of the device, not in logical units.
    pub cosmetic: bool,
    pub cap: &'static str,
    pub join: &'static str,
    pub visible: bool,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            color: "#000000".into(),
            width: 0.0,
            dashes: Vec::new(),
            cosmetic: true,
            cap: "round",
            join: "round",
            visible: true,
        }
    }
}

/// The thinnest line that Office prints, in pixels of the picture.
const THINNEST: f64 = 0.2;

impl Pen {
    pub fn none() -> Self {
        Self {
            visible: false,
            ..Self::default()
        }
    }

    /// A pen by its GDI style: `PS_SOLID` to `PS_INSIDEFRAME`, with the cap
    /// and the join of a geometric pen in the higher bits.
    pub fn of_style(style: u32, width: f64, color: String, own_dashes: Vec<f64>) -> Self {
        let geometric = style & 0x1_0000 != 0;
        let unit = if geometric { width.max(1.0) } else { 1.0 };
        let pattern: &[f64] = match (style & 0xF, geometric) {
            (1, true) => &[3.0, 1.0],
            (2, true) => &[1.0, 1.0],
            (3, true) => &[3.0, 1.0, 1.0, 1.0],
            (4, true) => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            // A wide pen that is not geometric has no dashes.
            _ if width > 1.0 && !geometric => &[],
            (1, false) => &[18.0, 6.0],
            (2, false) => &[3.0, 3.0],
            (3, false) => &[9.0, 6.0, 3.0, 6.0],
            (4, false) => &[9.0, 3.0, 3.0, 3.0, 3.0, 3.0],
            (8, false) => &[1.0, 1.0],
            _ => &[],
        };
        let dashes = if style & 0xF == 7 {
            own_dashes
        } else {
            pattern.iter().map(|dash| dash * unit).collect()
        };
        Self {
            color,
            width,
            dashes,
            cosmetic: !geometric,
            cap: match style & 0xF00 {
                0x100 => "square",
                0x200 => "butt",
                _ => "round",
            },
            join: match style & 0xF000 {
                0x1000 => "bevel",
                0x2000 => "miter",
                _ => "round",
            },
            visible: style & 0xF != 5,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Brush {
    None,
    Solid(String),
    /// A GDI hatch, 0 to 5, in this colour.
    Hatch(u32, String),
    Picture(Box<Bitmap>),
}

#[derive(Clone, Debug)]
pub(super) struct Font {
    /// The height of a line, or the size of the letters where it is negative.
    pub height: f64,
    /// The mean width of a character, or 0.
    pub width: f64,
    /// Tenths of a degree, against the clock.
    pub escapement: f64,
    pub weight: u32,
    pub italic: bool,
    pub underline: bool,
    pub strike_out: bool,
    pub charset: u8,
    pub face: String,
}

impl Default for Font {
    fn default() -> Self {
        Self {
            height: -12.0,
            width: 0.0,
            escapement: 0.0,
            weight: 400,
            italic: false,
            underline: false,
            strike_out: false,
            charset: 0,
            face: "Arial".into(),
        }
    }
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
pub(super) type Matrix = [f64; 6];
pub(super) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// What does `first` and then `second`.
pub(super) fn then(first: Matrix, second: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = first;
    let [g, h, i, j, k, l] = second;
    [
        a * g + b * i,
        a * h + b * j,
        c * g + d * i,
        c * h + d * j,
        e * g + f * i + k,
        e * h + f * j + l,
    ]
}

#[derive(Clone, Debug)]
pub(super) struct Context {
    pub window_origin: Point,
    pub window_extent: Point,
    pub viewport_origin: Point,
    pub viewport_extent: Point,
    pub map_mode: u32,
    pub world: Matrix,
    pub pen: Pen,
    pub brush: Brush,
    pub font: Font,
    pub text_color: String,
    pub background: String,
    pub opaque: bool,
    pub align: u32,
    pub winding: bool,
    pub raster_operation: u32,
    pub position: Point,
    pub clockwise: bool,
    pub miter_limit: f64,
    clip: Option<usize>,
}

/// How a region joins the one that is there.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ClipMode {
    Intersect,
    Exclude,
    Replace,
}

/// A text to draw, and how.
pub(super) struct TextLine {
    pub text: String,
    /// The room of each character in logical units, where the record says.
    pub advances: Vec<f64>,
    /// How much higher than the last each next one stands, or nothing.
    pub rises: Vec<f64>,
    pub at: Point,
    /// What lies behind the text, and where it ends.
    pub rectangle: [f64; 4],
    pub filled: bool,
    pub clipped: bool,
}

pub(super) struct Canvas {
    pub context: Context,
    saved: Vec<Context>,
    definitions: String,
    body: String,
    /// The regions drawn inside so far: what each lies in, and its path.
    clips: Vec<(Option<usize>, String)>,
    patterns: usize,
    /// The path between `BeginPath` and `EndPath`.
    path: Option<String>,
    ended_path: String,
    /// Whether the last figure of the path has begun.
    figure: bool,
    /// Lines drawn one after another with `LineTo`.
    lines: String,
    /// Device dots to the millimetre, across and down.
    resolution: Point,
}

impl Canvas {
    pub fn new(resolution: Point) -> Self {
        Self {
            context: Context {
                window_origin: (0.0, 0.0),
                window_extent: (1.0, 1.0),
                viewport_origin: (0.0, 0.0),
                viewport_extent: (1.0, 1.0),
                map_mode: 1,
                world: IDENTITY,
                pen: Pen::default(),
                brush: Brush::Solid("#FFFFFF".into()),
                font: Font::default(),
                text_color: "#000000".into(),
                background: "#FFFFFF".into(),
                opaque: true,
                align: 0,
                winding: false,
                raster_operation: 13,
                position: (0.0, 0.0),
                clockwise: false,
                miter_limit: 10.0,
                clip: None,
            },
            saved: Vec::new(),
            definitions: String::new(),
            body: String::new(),
            clips: Vec::new(),
            patterns: 0,
            path: None,
            ended_path: String::new(),
            figure: false,
            lines: String::new(),
            resolution,
        }
    }

    /// Goes back to coordinates that count dots of the device.
    pub fn reset_coordinates(&mut self) {
        self.context.map_mode = 1;
        self.context.window_origin = (0.0, 0.0);
        self.context.viewport_origin = (0.0, 0.0);
        self.context.world = IDENTITY;
    }

    pub fn is_full(&self) -> bool {
        self.body.len() + self.definitions.len() > MAX_OUTPUT
    }

    /// The picture, `view` being the part of the device that it shows and
    /// `size` what that measures in points.
    pub fn finish(mut self, view: [f64; 4], size: Point) -> String {
        self.flush();
        let [x, y, width, height] = view.map(fmt);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{}pt" height="{}pt" viewBox="{x} {y} {width} {height}" preserveAspectRatio="none"><defs><clipPath id="c0"><path d="M{x} {y}h{width}v{height}h-{width}Z"/></clipPath>{}</defs><g clip-path="url(#c0)">{}</g></svg>"#,
            fmt(size.0),
            fmt(size.1),
            self.definitions,
            self.body
        )
    }

    // Coordinates

    /// What takes logical coordinates to dots of the device.
    fn page(&self) -> Matrix {
        let context = &self.context;
        let millimetre = |units: f64| {
            (
                self.resolution.0 / units,
                // Up is plus in these.
                -self.resolution.1 / units,
            )
        };
        let (across, down) = match context.map_mode {
            2 => millimetre(10.0),
            3 => millimetre(100.0),
            4 => millimetre(100.0 / 25.4),
            5 => millimetre(1000.0 / 25.4),
            6 => millimetre(1440.0 / 25.4),
            7 | 8 => {
                let ratio = |viewport: f64, window: f64| {
                    if window == 0.0 {
                        1.0
                    } else {
                        viewport / window
                    }
                };
                let (mut across, mut down) = (
                    ratio(context.viewport_extent.0, context.window_extent.0),
                    ratio(context.viewport_extent.1, context.window_extent.1),
                );
                if context.map_mode == 7 {
                    let least = across.abs().min(down.abs());
                    across = least.copysign(across);
                    down = least.copysign(down);
                }
                (across, down)
            }
            _ => (1.0, 1.0),
        };
        [
            across,
            0.0,
            0.0,
            down,
            context.viewport_origin.0 - context.window_origin.0 * across,
            context.viewport_origin.1 - context.window_origin.1 * down,
        ]
    }

    fn matrix(&self) -> Matrix {
        then(self.context.world, self.page())
    }

    fn device(&self, (x, y): Point) -> Point {
        let [a, b, c, d, e, f] = self.matrix();
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// How much longer a length gets on the device.
    pub fn scale(&self) -> f64 {
        let [a, b, c, d, ..] = self.matrix();
        (a * d - b * c).abs().sqrt()
    }

    // State

    pub fn save(&mut self) {
        if self.saved.len() < 1_024 {
            self.saved.push(self.context.clone());
        }
    }

    /// Goes back to a saved state: -1 is the last, 1 the first.
    pub fn restore(&mut self, which: i32) {
        self.flush();
        let count = self.saved.len();
        let index = if which < 0 {
            count.checked_sub(which.unsigned_abs() as usize)
        } else {
            (which as usize).checked_sub(1)
        };
        if let Some(index) = index.filter(|index| *index < count) {
            self.context = self.saved[index].clone();
            self.saved.truncate(index);
        }
    }

    // Lines and areas

    pub fn to(&self, point: Point) -> String {
        let (x, y) = self.device(point);
        format!("{} {}", fmt(x), fmt(y))
    }

    pub fn move_to(&mut self, point: Point) {
        self.flush();
        self.context.position = point;
        self.figure = false;
    }

    /// Goes on from the position, as `LineTo` and the like do.
    pub fn continue_with(&mut self, points: &[Point], curved: bool) {
        let Some(last) = points.last() else {
            return;
        };
        let mut data = String::new();
        if !self.figure || (self.path.is_none() && self.lines.is_empty()) {
            let _ = write!(data, "M{}", self.to(self.context.position));
        }
        data.push_str(&self.segments(points, curved));
        self.context.position = *last;
        self.figure = true;
        match &mut self.path {
            Some(path) => path.push_str(&data),
            None => self.lines.push_str(&data),
        }
    }

    fn segments(&self, points: &[Point], curved: bool) -> String {
        let mut data = String::new();
        if curved {
            for curve in points.chunks_exact(3) {
                let _ = write!(
                    data,
                    "C{} {} {}",
                    self.to(curve[0]),
                    self.to(curve[1]),
                    self.to(curve[2])
                );
            }
        } else {
            for point in points {
                let _ = write!(data, "L{}", self.to(*point));
            }
        }
        data
    }

    /// The path through these points.
    pub fn figure(&self, points: &[Point], curved: bool, closed: bool) -> String {
        let Some((first, rest)) = points.split_first() else {
            return String::new();
        };
        let end = if closed { "Z" } else { "" };
        format!("M{}{}{end}", self.to(*first), self.segments(rest, curved))
    }

    pub fn rectangle_path(&self, [left, top, right, bottom]: [f64; 4]) -> String {
        self.figure(
            &[(left, top), (right, top), (right, bottom), (left, bottom)],
            false,
            true,
        )
    }

    /// An arc of the ellipse in `frame` from one angle to another, as the
    /// points of curves, the first being where it starts.
    pub fn arc_points([left, top, right, bottom]: [f64; 4], from: f64, sweep: f64) -> Vec<Point> {
        let (centre_x, centre_y) = (f64::midpoint(left, right), f64::midpoint(top, bottom));
        let (radius_x, radius_y) = ((right - left) / 2.0, (bottom - top) / 2.0);
        let count = (sweep.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
            .ceil()
            .max(1.0);
        let step = sweep / count;
        let reach = 4.0 / 3.0 * (step / 4.0).tan();
        let at = |x: f64, y: f64| (centre_x + radius_x * x, centre_y + radius_y * y);
        let mut points = vec![at(from.cos(), from.sin())];
        for index in 0..count as usize {
            let start = from + step * index as f64;
            let end = start + step;
            points.push(at(
                start.cos() - reach * start.sin(),
                start.sin() + reach * start.cos(),
            ));
            points.push(at(
                end.cos() + reach * end.sin(),
                end.sin() - reach * end.cos(),
            ));
            points.push(at(end.cos(), end.sin()));
        }
        points
    }

    /// Where an arc begins and how far it goes, from the points that its two
    /// rays go through.
    pub fn arc_angles(&self, frame: [f64; 4], start: Point, end: Point) -> (f64, f64) {
        let [left, top, right, bottom] = frame;
        let centre = (f64::midpoint(left, right), f64::midpoint(top, bottom));
        let radius = (
            ((right - left) / 2.0).abs().max(1e-9),
            ((bottom - top) / 2.0).abs().max(1e-9),
        );
        let angle = |(x, y): Point| ((y - centre.1) / radius.1).atan2((x - centre.0) / radius.0);
        let full = std::f64::consts::TAU;
        let (from, to) = (angle(start), angle(end));
        // Angles grow with the clock where y points down.
        let [a, b, c, d, ..] = self.matrix();
        let mirrored = a * d - b * c < 0.0;
        let sweep = if self.context.clockwise != mirrored {
            (to - from).rem_euclid(full)
        } else {
            -(from - to).rem_euclid(full)
        };
        (from, if sweep.abs() < 1e-9 { full } else { sweep })
    }

    /// Draws what this path outlines, or adds it to the open path.
    pub fn paint(&mut self, data: &str, filled: bool, outlined: bool) {
        if let Some(path) = &mut self.path {
            path.push_str(data);
            self.figure = false;
            return;
        }
        self.flush();
        self.draw(data, filled, outlined);
    }

    fn draw(&mut self, data: &str, filled: bool, outlined: bool) {
        if data.is_empty() || self.is_full() {
            return;
        }
        // 11 leaves what is there, 1 and 16 make it black and white.
        let fixed = match self.context.raster_operation {
            11 => return,
            1 => Some("#000000"),
            16 => Some("#FFFFFF"),
            _ => None,
        };
        let fill = if filled { self.fill() } else { None };
        let fill = match (fill, fixed) {
            (Some(_), Some(color)) => Some(color.to_owned()),
            (fill, _) => fill,
        };
        let outlined = outlined && self.context.pen.visible;
        if fill.is_none() && !outlined {
            return;
        }
        let _ = write!(
            self.body,
            r#"<path d="{data}" fill="{}""#,
            fill.as_deref().unwrap_or("none")
        );
        if fill.is_some() && !self.context.winding {
            self.body.push_str(r#" fill-rule="evenodd""#);
        }
        if outlined {
            let scale = self.scale();
            let pen = &self.context.pen;
            // A pen without a width is a pixel wide at any size. Another is as
            // thin as it says; a printer's dot is the least.
            let width = if pen.width > 0.0 {
                (pen.width * scale).max(THINNEST)
            } else {
                1.0
            };
            let _ = write!(
                self.body,
                r#" stroke="{}" stroke-width="{}" stroke-linecap="{}" stroke-linejoin="{}""#,
                fixed.unwrap_or(&pen.color),
                fmt(width),
                pen.cap,
                pen.join
            );
            if pen.join == "miter" {
                let _ = write!(
                    self.body,
                    r#" stroke-miterlimit="{}""#,
                    fmt(self.context.miter_limit.max(1.0))
                );
            }
            if !pen.dashes.is_empty() {
                let unit = if pen.cosmetic { 1.0 } else { scale };
                let dashes = pen.dashes.iter().map(|dash| fmt(dash * unit));
                let _ = write!(
                    self.body,
                    r#" stroke-dasharray="{}""#,
                    dashes.collect::<Vec<_>>().join(" ")
                );
            }
        }
        self.end_element();
    }

    fn end_element(&mut self) {
        self.clip_attribute();
        self.body.push_str("/>");
    }

    fn clip_attribute(&mut self) {
        if let Some(clip) = self.context.clip {
            let _ = write!(self.body, r#" clip-path="url(#c{clip})""#);
        }
    }

    /// What the brush fills with, as the value of a `fill`.
    fn fill(&mut self) -> Option<String> {
        let (width, height, drawing) = match &self.context.brush {
            Brush::None => return None,
            Brush::Solid(color) => return Some(color.clone()),
            Brush::Hatch(kind, color) => {
                let lines = match kind {
                    0 => "M0 4H8",
                    1 => "M4 0V8",
                    2 => "M-1 -1L9 9M-1 7L1 9M7 -1L9 1",
                    3 => "M-1 9L9 -1M-1 1L1 -1M7 9L9 7",
                    4 => "M0 4H8M4 0V8",
                    _ => "M-1 -1L9 9M-1 9L9 -1",
                };
                let behind = if self.context.opaque {
                    format!(
                        r#"<rect width="8" height="8" fill="{}"/>"#,
                        self.context.background
                    )
                } else {
                    String::new()
                };
                (
                    8.0,
                    8.0,
                    format!(r#"{behind}<path d="{lines}" stroke="{color}"/>"#),
                )
            }
            Brush::Picture(bitmap) => {
                let (width, height) = bitmap.size();
                (
                    f64::from(width),
                    f64::from(height),
                    format!(
                        r#"<image width="{width}" height="{height}" xlink:href="{}"/>"#,
                        bitmap.href()?
                    ),
                )
            }
        };
        self.patterns += 1;
        let _ = write!(
            self.definitions,
            r#"<pattern id="p{}" width="{}" height="{}" patternUnits="userSpaceOnUse">{drawing}</pattern>"#,
            self.patterns,
            fmt(width),
            fmt(height)
        );
        Some(format!("url(#p{})", self.patterns))
    }

    /// Draws the lines that wait for the next of their kind.
    pub fn flush(&mut self) {
        if !self.lines.is_empty() {
            let lines = std::mem::take(&mut self.lines);
            self.draw(&lines, false, true);
            self.figure = false;
        }
    }

    // The path between `BeginPath` and `EndPath`

    pub fn begin_path(&mut self) {
        self.flush();
        self.path = Some(String::new());
        self.figure = false;
    }

    pub fn end_path(&mut self) {
        self.ended_path = self.path.take().unwrap_or_default();
        self.figure = false;
    }

    pub fn abort_path(&mut self) {
        self.path = None;
        self.ended_path.clear();
        self.figure = false;
    }

    pub fn close_figure(&mut self) {
        if let Some(path) = &mut self.path
            && self.figure
        {
            path.push('Z');
            self.figure = false;
        }
    }

    pub fn paint_path(&mut self, filled: bool, outlined: bool) {
        self.flush();
        let path = std::mem::take(&mut self.ended_path);
        self.draw(&path, filled, outlined);
    }

    pub fn clip_to_path(&mut self, mode: ClipMode) {
        let path = std::mem::take(&mut self.ended_path);
        self.clip_to(&path, mode);
    }

    // Clipping

    /// Keeps what follows inside (or outside) of a path in device dots.
    pub fn clip_to(&mut self, path: &str, mode: ClipMode) {
        self.flush();
        if path.is_empty() || self.is_full() {
            return;
        }
        let parent = self.context.clip.filter(|_| mode != ClipMode::Replace);
        let (all, rule) = if mode == ClipMode::Exclude {
            ("M-1e6 -1e6H2e6V2e6H-1e6Z", "evenodd")
        } else if self.context.winding {
            ("", "nonzero")
        } else {
            ("", "evenodd")
        };
        let path = format!(r#"<path d="{all}{path}" clip-rule="{rule}"/>"#);
        self.context.clip = Some(self.add_clip(parent, path));
    }

    fn add_clip(&mut self, parent: Option<usize>, path: String) -> usize {
        let number = self.clips.len() + 1;
        let inside =
            parent.map_or_else(String::new, |clip| format!(r#" clip-path="url(#c{clip})""#));
        let _ = write!(
            self.definitions,
            r#"<clipPath id="c{number}"{inside}>{path}</clipPath>"#
        );
        self.clips.push((parent, path));
        number
    }

    /// Moves the region that is drawn inside.
    pub fn move_clip(&mut self, by: Point) {
        let mut chain = Vec::new();
        let mut next = self.context.clip;
        while let Some(clip) = next
            && chain.len() < 64
        {
            let (parent, path) = self.clips[clip - 1].clone();
            chain.push(path);
            next = parent;
        }
        let (origin, end) = (self.device((0.0, 0.0)), self.device(by));
        let (x, y) = (end.0 - origin.0, end.1 - origin.1);
        self.context.clip = None;
        for path in chain.into_iter().rev() {
            // A path moved before keeps that move inside of the new one.
            let moved = match path.split_once(r#" transform=""#) {
                Some((start, moves)) => format!(
                    r#"{start} transform="translate({} {}) {moves}"#,
                    fmt(x),
                    fmt(y)
                ),
                None => path.replacen(
                    "<path",
                    &format!(r#"<path transform="translate({} {})""#, fmt(x), fmt(y)),
                    1,
                ),
            };
            self.context.clip = Some(self.add_clip(self.context.clip, moved));
        }
    }

    pub fn clip(&self) -> Option<usize> {
        self.context.clip
    }

    pub fn set_clip(&mut self, clip: Option<usize>) {
        self.context.clip = clip;
    }

    /// Adds a path in device dots with attributes of its own.
    pub fn raw_path(&mut self, data: &str, attributes: &str) {
        self.flush();
        if data.is_empty() || self.is_full() {
            return;
        }
        let _ = write!(self.body, r#"<path d="{data}"{attributes}"#);
        self.end_element();
    }

    /// Adds a definition `p` and the number that it is given.
    pub fn define(&mut self, definition: impl FnOnce(usize) -> String) -> usize {
        self.patterns += 1;
        self.definitions.push_str(&definition(self.patterns));
        self.patterns
    }

    pub fn clear_clip(&mut self) {
        self.flush();
        self.context.clip = None;
    }

    // Pictures

    /// Draws a bitmap over `frame`: left, top, width and height, which are
    /// negative where it is mirrored.
    pub fn picture(&mut self, bitmap: &Bitmap, frame: [f64; 4], opacity: f64) {
        self.flush();
        if self.is_full() {
            return;
        }
        let Some(href) = bitmap.href() else {
            return;
        };
        let [x, y, width, height] = frame;
        let scale = self.scale();
        let (columns, rows) = bitmap.size();
        // A few dots drawn large are fields, and GDI keeps their edges.
        let large =
            (width * height).abs() * scale * scale > 64.0 * f64::from(columns) * f64::from(rows);
        let look = if large {
            r#" image-rendering="optimizeSpeed" style="image-rendering:pixelated""#
        } else {
            ""
        };
        let (corner, right, below) = (
            self.device((x, y)),
            self.device((x + width, y)),
            self.device((x, y + height)),
        );
        let across = (right.0 - corner.0, right.1 - corner.1);
        let down = (below.0 - corner.0, below.1 - corner.1);
        self.body
            .push_str(r#"<image preserveAspectRatio="none" xlink:href=""#);
        self.body.push_str(&href);
        self.body.push('"');
        if across.1.abs() < 1e-6 && down.0.abs() < 1e-6 && across.0 > 0.0 && down.1 > 0.0 {
            let _ = write!(
                self.body,
                r#"{look} x="{}" y="{}" width="{}" height="{}""#,
                fmt(corner.0),
                fmt(corner.1),
                fmt(across.0),
                fmt(down.1)
            );
            if opacity < 1.0 {
                let _ = write!(self.body, r#" opacity="{}""#, fmt(opacity));
            }
            self.end_element();
        } else {
            // The clip is not turned with the picture.
            self.body
                .truncate(self.body.rfind("<image ").unwrap_or(self.body.len()));
            self.body.push_str("<g");
            self.clip_attribute();
            let _ = write!(
                self.body,
                r#"><image preserveAspectRatio="none" width="1" height="1"{look} opacity="{}" transform="matrix({} {} {} {} {} {})" xlink:href="{href}"/></g>"#,
                fmt(opacity),
                precise(across.0),
                precise(across.1),
                precise(down.0),
                precise(down.1),
                fmt(corner.0),
                fmt(corner.1)
            );
        }
    }

    /// Fills `frame` with a colour that runs from one end to the other.
    pub fn gradient(&mut self, frame: [f64; 4], from: &str, to: &str, upright: bool) {
        self.patterns += 1;
        let end = if upright {
            r#"x2="0" y2="1""#
        } else {
            r#"x2="1" y2="0""#
        };
        let _ = write!(
            self.definitions,
            r#"<linearGradient id="p{}" {end}><stop stop-color="{from}"/><stop offset="1" stop-color="{to}"/></linearGradient>"#,
            self.patterns
        );
        let brush = std::mem::replace(
            &mut self.context.brush,
            Brush::Solid(format!("url(#p{})", self.patterns)),
        );
        let path = self.rectangle_path(frame);
        self.paint(&path, true, false);
        self.context.brush = brush;
    }

    // Text

    /// The size of the letters in logical units, and how far they reach above
    /// and below the line they stand on.
    fn letters(&self) -> (f64, f64, f64) {
        let font = &self.context.font;
        let (ascent, descent) = reach_of(font.face.trim_start_matches('@'));
        let size = if font.height > 0.0 {
            font.height / (ascent + descent)
        } else if font.height < 0.0 {
            -font.height
        } else {
            // 12 points.
            12.0 * 25.4 / 72.0 * self.resolution.1 / self.scale().max(1e-9)
        };
        (size, size * ascent, size * descent)
    }

    pub fn text(&mut self, line: TextLine) {
        self.flush();
        let background = self.context.background.clone();
        if line.filled {
            let brush =
                std::mem::replace(&mut self.context.brush, Brush::Solid(background.clone()));
            let path = self.rectangle_path(line.rectangle);
            self.draw(&path, true, false);
            self.context.brush = brush;
        }
        let clip = self.context.clip;
        if line.clipped {
            let path = self.rectangle_path(line.rectangle);
            self.clip_to(&path, ClipMode::Intersect);
        }
        self.letters_of(&line, &background);
        self.context.clip = clip;
    }

    fn letters_of(&mut self, line: &TextLine, background: &str) {
        let font = self.context.font.clone();
        let (size, ascent, descent) = self.letters();
        let (upright, face) = match font.face.strip_prefix('@') {
            Some(face) => (true, face),
            None => (false, font.face.as_str()),
        };
        let bold = font.weight >= 600;
        let metrics = FontMetrics::of(face).bold(bold).italic(font.italic);
        let characters = symbol_font_text(face, &line.text)
            .unwrap_or_else(|| line.text.clone())
            .chars()
            .collect::<Vec<_>>();
        let advances = if line.advances.len() == characters.len() {
            line.advances.clone()
        } else {
            characters
                .iter()
                .map(|character| metrics.advance(*character) * size)
                .collect()
        };
        let total = advances.iter().sum::<f64>();
        let align = self.context.align;
        let at = if align & 1 != 0 {
            self.context.position
        } else {
            line.at
        };
        // The directions along and across the line. Text stands upright also
        // where the coordinates count upwards, and mirrored only where the
        // world is.
        let page = self.page();
        let seen = then(
            self.context.world,
            [page[0].abs(), 0.0, 0.0, page[3].abs(), 0.0, 0.0],
        );
        let (sine, cosine) = (font.escapement / 10.0).to_radians().sin_cos();
        let turned = |x: f64, y: f64| (seen[0] * x + seen[2] * y, seen[1] * x + seen[3] * y);
        let (along, down) = (turned(cosine, -sine), turned(sine, cosine));
        let start = match align & 6 {
            6 => -total / 2.0,
            2 => -total,
            _ => 0.0,
        };
        let below = match align & 24 {
            24 => 0.0,
            8 => -descent,
            _ => ascent,
        };
        let point = self.device(at);
        let place = |x: f64, y: f64| {
            (
                point.0 + along.0 * (start + x) + down.0 * (below + y),
                point.1 + along.1 * (start + x) + down.1 * (below + y),
            )
        };
        if align & 1 != 0 {
            let moved = match align & 6 {
                6 => 0.0,
                2 => -total,
                _ => total,
            };
            self.context.position = (at.0 + moved * cosine, at.1 - moved * sine);
        }
        if self.is_full() || self.context.raster_operation == 11 {
            return;
        }
        if self.context.opaque && !line.filled && total > 0.0 {
            let corners = [
                place(0.0, -ascent),
                place(total, -ascent),
                place(total, descent),
                place(0.0, descent),
            ]
            .map(|(x, y)| format!("{} {}", fmt(x), fmt(y)));
            let _ = write!(
                self.body,
                r#"<path d="M{}Z" fill="{background}""#,
                corners.join("L")
            );
            self.end_element();
        }
        if line.text.trim().is_empty() {
            return;
        }
        // Letters narrower or wider than the font has them.
        let stretch = if font.width > 0.0 {
            let usual = if metrics.is_proportional() {
                metrics.width("abcdefghijklmnopqrstuvwxyz ") / 27.0
            } else {
                0.5
            };
            let stretch = font.width / (usual * size).max(1e-9);
            if (0.9..1.1).contains(&stretch) {
                1.0
            } else {
                stretch.clamp(0.1, 10.0)
            }
        } else {
            1.0
        };
        let family = if face.eq_ignore_ascii_case("symbol") {
            "Symbol, 'Times New Roman', Times, serif".into()
        } else {
            with_fallback(face)
        };
        let mut look = format!(
            r#" font-family="{}" fill="{}""#,
            escaped(&family),
            self.context.text_color
        );
        if bold {
            look.push_str(r#" font-weight="700""#);
        }
        if font.italic {
            look.push_str(r#" font-style="italic""#);
        }
        let decoration = match (font.underline, font.strike_out) {
            (true, true) => "underline line-through",
            (true, false) => "underline",
            (false, true) => "line-through",
            (false, false) => "",
        };
        if !decoration.is_empty() {
            let _ = write!(look, r#" text-decoration="{decoration}""#);
        }
        if self.context.clip.is_some() {
            self.body.push_str("<g");
            self.clip_attribute();
            self.body.push('>');
        }
        let straight = along.1.abs() < 1e-9 && down.0.abs() < 1e-9 && along.0 > 0.0;
        let even = straight && (along.0 / down.1 - 1.0).abs() < 0.02 && stretch == 1.0;
        let mut x = 0.0;
        if upright {
            // A font for vertical text: its wide characters lie on their
            // side, so that they stand when the line goes down.
            for (character, advance) in characters.iter().zip(&advances) {
                let middle = x + advance / 2.0;
                x += advance;
                if character.is_whitespace() {
                    continue;
                }
                let half = (ascent - descent) / 2.0;
                let (axes, origin) = if is_east_asian(*character) {
                    ([-down.0, -down.1, along.0, along.1], place(middle, -half))
                } else {
                    ([along.0, along.1, down.0, down.1], place(middle, -half))
                };
                let _ = write!(
                    self.body,
                    r#"<text transform="matrix({} {} {} {} {} {})" y="{}" font-size="{}" text-anchor="middle"{look}>{}</text>"#,
                    precise(axes[0]),
                    precise(axes[1]),
                    precise(axes[2]),
                    precise(axes[3]),
                    fmt(origin.0),
                    fmt(origin.1),
                    fmt(half),
                    fmt(size),
                    escaped(&character.to_string())
                );
            }
        } else {
            let mut height = 0.0;
            let heights = line
                .rises
                .iter()
                .map(|rise| {
                    let now = height;
                    height -= rise;
                    now
                })
                .collect::<Vec<_>>();
            let risen = heights.len() == characters.len() && height != 0.0;
            let (origin, unit) = (place(0.0, 0.0), if even { along.0 } else { 1.0 / stretch });
            let base = if even { origin.0 } else { 0.0 };
            let mut places = Vec::with_capacity(characters.len());
            for advance in &advances {
                places.push(fmt(base + x * unit));
                x += advance;
            }
            self.body.push_str("<text ");
            let heights = |base: f64, unit: f64| {
                let heights = heights.iter().map(|height| fmt(base + height * unit));
                heights.collect::<Vec<_>>().join(" ")
            };
            if even {
                let _ = write!(
                    self.body,
                    r#"y="{}" font-size="{}""#,
                    if risen {
                        heights(origin.1, down.1)
                    } else {
                        fmt(origin.1)
                    },
                    fmt(size * down.1)
                );
            } else {
                let _ = write!(
                    self.body,
                    r#"transform="matrix({} {} {} {} {} {})" font-size="{}""#,
                    precise(along.0 * stretch),
                    precise(along.1 * stretch),
                    precise(down.0),
                    precise(down.1),
                    fmt(origin.0),
                    fmt(origin.1),
                    fmt(size)
                );
                if risen {
                    let _ = write!(self.body, r#" y="{}""#, heights(0.0, 1.0));
                }
            }
            let _ = write!(
                self.body,
                r#" x="{}"{look} xml:space="preserve">{}</text>"#,
                places.join(" "),
                escaped(&characters.iter().collect::<String>())
            );
        }
        if self.context.clip.is_some() {
            self.body.push_str("</g>");
        }
    }
}

/// The colour of a GDI `COLORREF`.
pub(super) fn color(value: u32) -> String {
    let [red, green, blue, _] = value.to_le_bytes();
    format!("#{red:02X}{green:02X}{blue:02X}")
}

pub(super) fn fmt(value: f64) -> String {
    crate::svg::number(value, 2)
}

pub(super) fn precise(value: f64) -> String {
    crate::svg::number(value, 6)
}

/// `text` for an attribute or the inside of an element, without what XML
/// does not allow.
fn escaped(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => output.push(' '),
            _ => output.push(character),
        }
    }
    output
}
