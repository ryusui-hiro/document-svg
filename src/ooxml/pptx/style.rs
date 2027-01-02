//! What a shape takes from the theme when it does not say so itself: the
//! fill, line and text colour its `<p:style>` names, and the background a
//! `<p:bgRef>` names, both resolved against the theme's format scheme.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::color::drawingml_preset_color;
use super::theme::Theme;
use super::{
    EMU_PER_POINT, GradientStop, Paint, Shape, ShapeKind, line_cap, preset_dash, start_color,
    transformed_alpha, transformed_drawingml_color,
};
use crate::error::{Error, Result};
use crate::ir::{LineCap, LineJoin};
use crate::ooxml::{attribute, color_from_hex, local_name, parse_i64};

/// Entries read from one list of a format scheme. Office writes three.
const MAX_STYLE_ENTRIES: usize = 64;
const MAX_STYLE_STOPS: usize = 256;

/// A `fillRef`, `lnRef`, `fontRef` or `bgRef`: which theme entry, and the
/// colour that takes the place of `phClr` in it.
#[derive(Clone, Debug)]
pub(super) struct StyleReference {
    index: usize,
    /// `None` when the reference names no colour (`fontRef idx="minor"/`).
    color: Option<String>,
    opacity: f64,
}

/// The references of one `<p:style>`.
#[derive(Clone, Debug, Default)]
pub(super) struct ShapeStyle {
    fill: Option<StyleReference>,
    line: Option<StyleReference>,
    font: Option<StyleReference>,
}

impl ShapeStyle {
    /// Whether the style gives the outline a width.
    pub(super) fn has_line(&self) -> bool {
        self.line.as_ref().is_some_and(|line| line.index > 0)
    }

    fn slot(&mut self, name: &str) -> Option<&mut Option<StyleReference>> {
        match name {
            "fillRef" => Some(&mut self.fill),
            "lnRef" => Some(&mut self.line),
            "fontRef" => Some(&mut self.font),
            _ => None,
        }
    }

    /// The colour the shape's text takes when neither its runs nor its list
    /// style name one.
    pub(super) fn text_paint(&self) -> Option<Paint> {
        let font = self.font.as_ref()?;
        Some(Paint::Solid {
            color: font.color.clone()?,
            opacity: font.opacity,
        })
    }
}

impl StyleReference {
    /// The entry `index` with `color` in place of `phClr`.
    pub(super) fn new(index: usize, color: Option<(String, f64)>) -> Self {
        let (color, opacity) = color.map_or((None, 1.0), |(color, opacity)| (Some(color), opacity));
        Self {
            index,
            color,
            opacity,
        }
    }

    pub(super) fn read(start: &BytesStart<'_>) -> Self {
        Self {
            index: parse_i64(attribute(start, b"idx"), 0).max(0) as usize,
            color: None,
            opacity: 1.0,
        }
    }

    /// Reads a colour element or a colour transform inside the reference.
    pub(super) fn apply(&mut self, start: &BytesStart<'_>, name: &str, theme: &Theme) {
        if let Some(color) = drawingml_color(start, name, theme) {
            self.color = Some(color);
        } else if let Some(color) = self.color.as_mut() {
            transform_color(color, &mut self.opacity, start, name);
        }
    }
}

/// Handles one event inside a shape's `<p:style>`. `effectRef` is read with
/// the shape's effects.
pub(super) fn apply_shape_style_event(
    start: &BytesStart<'_>,
    name: &str,
    stack: &[String],
    shape: &mut Shape,
    theme: &Theme,
) {
    if let Some(slot) = shape.style.slot(name) {
        *slot = Some(StyleReference::read(start));
        return;
    }
    if let Some(reference) = stack
        .iter()
        .rev()
        .find(|item| item.ends_with("Ref"))
        .and_then(|item| shape.style.slot(item))
        .and_then(Option::as_mut)
    {
        reference.apply(start, name, theme);
    }
}

/// Gives `shape` the theme fill and line its style names, wherever its own
/// `<p:spPr>` leaves them out.
pub(super) fn apply_shape_style(shape: &mut Shape, theme: &Theme) {
    if shape.kind == ShapeKind::Picture {
        return;
    }
    if shape.kind == ShapeKind::Shape
        && !shape.has_direct_fill
        && shape.picture_relationship_id.is_empty()
        && let Some(reference) = shape.style.fill.clone()
    {
        apply_theme_fill(shape, &reference, theme);
    } else if !shape.gradient.stops.is_empty()
        && shape.gradient.kind.is_empty()
        && let Some(reference) = &shape.style.fill
        && let Some(StyleFill::Gradient { angle, kind, .. }) = theme.format.fill(reference.index)
    {
        // Colours without a direction run as those of the style do.
        shape.gradient.angle = *angle;
        shape.gradient.kind.clone_from(kind);
    }
    let Some(reference) = shape.style.line.clone() else {
        return;
    };
    let line = theme.format.line(reference.index);
    if let Some(line) = line {
        shape.line_join = shape.line_join.or(line.join);
        shape.line_cap = shape.line_cap.or(line.cap);
    }
    if !shape.has_direct_line_paint {
        shape.stroke.paint = match line {
            Some(line) => match line.fill.first_color(&reference, theme) {
                Some((color, opacity)) => Paint::Solid { color, opacity },
                None => Paint::None,
            },
            None => Paint::None,
        };
    }
    if let Some(line) = line {
        if !shape.has_direct_line_width {
            // The dashes of the shape were made for the width it had.
            let scale = line.width.max(0.25) / shape.stroke.width.max(0.25);
            for dash in &mut shape.stroke.dash_array {
                *dash *= scale;
            }
            shape.stroke.width = line.width;
        }
        if !shape.has_direct_dash {
            shape.stroke.dash_array = preset_dash(line.dash.as_deref(), shape.stroke.width);
        }
    }
}

/// The theme fill `reference` names, for something that is not a shape.
pub(super) fn theme_paint(reference: &StyleReference, theme: &Theme) -> Paint {
    let mut shape = Shape::default();
    apply_theme_fill(&mut shape, reference, theme);
    super::finalize_shape_gradient(&mut shape);
    shape.fill
}

/// Paints `shape` with the theme fill `reference` names: 1 to 3 from the fill
/// styles, 1001 and up from the background fill styles.
pub(super) fn apply_theme_fill(shape: &mut Shape, reference: &StyleReference, theme: &Theme) {
    match theme.format.fill(reference.index) {
        None | Some(StyleFill::None) => shape.fill = Paint::None,
        Some(fill @ StyleFill::Solid(_)) => {
            shape.fill = match fill.first_color(reference, theme) {
                Some((color, opacity)) => Paint::Solid { color, opacity },
                None => Paint::None,
            };
        }
        Some(StyleFill::Gradient { stops, angle, kind }) => {
            shape.gradient.stops = stops
                .iter()
                .filter_map(|(offset, color)| {
                    let (color, opacity) = color.resolve(reference, theme)?;
                    Some(GradientStop {
                        offset: *offset,
                        color,
                        opacity,
                    })
                })
                .collect();
            shape.gradient.angle = *angle;
            shape.gradient.kind.clone_from(kind);
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum StyleColorBase {
    /// `phClr`: whatever colour the reference brings.
    Placeholder,
    Scheme(String),
    Fixed(String),
}

#[derive(Clone, Debug)]
pub(super) struct StyleColor {
    pub(super) base: StyleColorBase,
    pub(super) transforms: Vec<(String, f64)>,
}

impl StyleColor {
    pub(super) fn placeholder() -> Self {
        Self {
            base: StyleColorBase::Placeholder,
            transforms: Vec::new(),
        }
    }

    /// The colour outside a theme entry, where nothing takes the place of
    /// `phClr`.
    pub(super) fn color(&self, theme: &Theme) -> Option<(String, f64)> {
        self.resolve(&StyleReference::new(0, None), theme)
    }

    fn resolve(&self, reference: &StyleReference, theme: &Theme) -> Option<(String, f64)> {
        let (mut color, mut opacity) = match &self.base {
            StyleColorBase::Placeholder => (reference.color.clone()?, reference.opacity),
            StyleColorBase::Scheme(name) => (theme.color(name), 1.0),
            StyleColorBase::Fixed(color) => (color.clone(), 1.0),
        };
        start_color();
        for (operation, value) in &self.transforms {
            transform(&mut color, &mut opacity, operation, *value);
        }
        Some((color, opacity))
    }
}

#[derive(Clone, Debug)]
enum StyleFill {
    None,
    Solid(StyleColor),
    Gradient {
        stops: Vec<(f64, StyleColor)>,
        angle: f64,
        kind: String,
    },
}

impl StyleFill {
    /// The colour of a solid fill, or a gradient's first stop for a line,
    /// which is drawn in one colour.
    fn first_color(&self, reference: &StyleReference, theme: &Theme) -> Option<(String, f64)> {
        match self {
            Self::None => None,
            Self::Solid(color) => color.resolve(reference, theme),
            Self::Gradient { stops, .. } => stops.first()?.1.resolve(reference, theme),
        }
    }
}

#[derive(Clone, Debug)]
struct StyleLine {
    width: f64,
    fill: StyleFill,
    dash: Option<String>,
    join: Option<LineJoin>,
    cap: Option<LineCap>,
}

/// The theme's `<a:fmtScheme>`: the fills, lines and background fills that
/// style references count from 1.
#[derive(Clone, Debug)]
pub(super) struct FormatScheme {
    fills: Vec<StyleFill>,
    lines: Vec<StyleLine>,
    backgrounds: Vec<StyleFill>,
}

impl Default for FormatScheme {
    /// A theme without a format scheme: plain fills, and Office's line
    /// widths of 0.5, 1 and 1.5 points.
    fn default() -> Self {
        let solid = || StyleFill::Solid(StyleColor::placeholder());
        Self {
            fills: vec![solid(), solid(), solid()],
            lines: [0.5, 1.0, 1.5]
                .into_iter()
                .map(|width| StyleLine {
                    width,
                    fill: solid(),
                    dash: None,
                    join: None,
                    cap: None,
                })
                .collect(),
            backgrounds: vec![solid(), solid(), solid()],
        }
    }
}

impl FormatScheme {
    fn fill(&self, index: usize) -> Option<&StyleFill> {
        match index {
            0 | 1000 => None,
            1..=999 => self.fills.get(index - 1).or(self.fills.last()),
            _ => self
                .backgrounds
                .get(index - 1001)
                .or(self.backgrounds.last()),
        }
    }

    /// The width in points of the line `index`.
    pub(super) fn line_width(&self, index: usize) -> Option<f64> {
        self.line(index).map(|line| line.width)
    }

    fn line(&self, index: usize) -> Option<&StyleLine> {
        self.lines.get(index.checked_sub(1)?).or(self.lines.last())
    }

    pub(super) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut scheme = Self {
            fills: Vec::new(),
            lines: Vec::new(),
            backgrounds: Vec::new(),
        };
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut entry = None::<StyleLine>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "theme format scheme event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    read_scheme_event(&start, &name, &stack, &mut entry);
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    read_scheme_event(&start, &name, &stack, &mut entry);
                    if stack.last().is_some_and(|parent| is_style_list(parent)) {
                        scheme.push(stack.last(), entry.take());
                    }
                }
                Event::End(_) => {
                    stack.pop();
                    if stack.last().is_some_and(|parent| is_style_list(parent)) {
                        scheme.push(stack.last(), entry.take());
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        let fallback = Self::default();
        if scheme.fills.is_empty() {
            scheme.fills = fallback.fills;
        }
        if scheme.lines.is_empty() {
            scheme.lines = fallback.lines;
        }
        if scheme.backgrounds.is_empty() {
            scheme.backgrounds = fallback.backgrounds;
        }
        Ok(scheme)
    }

    fn push(&mut self, list: Option<&String>, entry: Option<StyleLine>) {
        let (Some(list), Some(entry)) = (list, entry) else {
            return;
        };
        match list.as_str() {
            "fillStyleLst" if self.fills.len() < MAX_STYLE_ENTRIES => self.fills.push(entry.fill),
            "bgFillStyleLst" if self.backgrounds.len() < MAX_STYLE_ENTRIES => {
                self.backgrounds.push(entry.fill);
            }
            "lnStyleLst" if self.lines.len() < MAX_STYLE_ENTRIES => self.lines.push(entry),
            _ => {}
        }
    }
}

fn is_style_list(name: &str) -> bool {
    matches!(name, "fillStyleLst" | "lnStyleLst" | "bgFillStyleLst")
}

fn read_scheme_event(
    start: &BytesStart<'_>,
    name: &str,
    stack: &[String],
    entry: &mut Option<StyleLine>,
) {
    if stack.last().is_some_and(|parent| is_style_list(parent)) {
        *entry = Some(StyleLine {
            width: parse_i64(attribute(start, b"w"), 9_525).max(0) as f64 / EMU_PER_POINT,
            fill: match name {
                "noFill" => StyleFill::None,
                "gradFill" => new_gradient(),
                // A picture or pattern fill is drawn in the colour the
                // reference names.
                _ => StyleFill::Solid(StyleColor::placeholder()),
            },
            dash: None,
            join: None,
            cap: attribute(start, b"cap").map(|cap| line_cap(&cap)),
        });
        return;
    }
    let Some(entry) = entry.as_mut() else {
        return;
    };
    match name {
        "noFill" if stack.last().is_some_and(|parent| parent == "ln") => {
            entry.fill = StyleFill::None;
        }
        "gradFill" => entry.fill = new_gradient(),
        "prstDash" => entry.dash = attribute(start, b"val"),
        "round" => entry.join = Some(LineJoin::Round),
        "bevel" => entry.join = Some(LineJoin::Bevel),
        "miter" => entry.join = Some(LineJoin::Miter),
        "gs" => {
            if let StyleFill::Gradient { stops, .. } = &mut entry.fill
                && stops.len() < MAX_STYLE_STOPS
            {
                let offset = parse_i64(attribute(start, b"pos"), 0) as f64 / 100_000.0;
                stops.push((offset.clamp(0.0, 1.0), StyleColor::placeholder()));
            }
        }
        "lin" => {
            if let StyleFill::Gradient { angle, kind, .. } = &mut entry.fill {
                *angle = parse_i64(attribute(start, b"ang"), 0) as f64 / 60_000.0;
                *kind = "linear".into();
            }
        }
        "path" => {
            if let StyleFill::Gradient { kind, .. } = &mut entry.fill {
                *kind = attribute(start, b"path").unwrap_or_else(|| "circle".into());
            }
        }
        _ if stack.iter().any(|item| item == "blip") => {}
        _ => {
            let color = match &mut entry.fill {
                StyleFill::None => None,
                StyleFill::Solid(color) => Some(color),
                StyleFill::Gradient { stops, .. } => stops.last_mut().map(|(_, color)| color),
            };
            let Some(color) = color else {
                return;
            };
            let value = attribute(start, b"val").unwrap_or_default();
            match name {
                "schemeClr" if value == "phClr" => color.base = StyleColorBase::Placeholder,
                "schemeClr" => color.base = StyleColorBase::Scheme(value),
                "srgbClr" => {
                    color.base = StyleColorBase::Fixed(color_from_hex(&value, "#000000"));
                }
                "sysClr" => color.base = StyleColorBase::Fixed(system_color(start)),
                "prstClr" => {
                    color.base = StyleColorBase::Fixed(drawingml_preset_color(&value));
                }
                _ if is_color_transform(name) && color.transforms.len() < 32 => {
                    color.transforms.push((
                        name.to_owned(),
                        parse_i64(attribute(start, b"val"), 0) as f64,
                    ));
                }
                _ => {}
            }
        }
    }
}

fn new_gradient() -> StyleFill {
    StyleFill::Gradient {
        stops: Vec::new(),
        angle: 0.0,
        kind: "linear".into(),
    }
}

pub(super) fn is_color_transform(name: &str) -> bool {
    matches!(
        name,
        "alpha"
            | "alphaOff"
            | "alphaMod"
            | "hueOff"
            | "hueMod"
            | "satOff"
            | "satMod"
            | "lumOff"
            | "lumMod"
            | "tint"
            | "shade"
    )
}

/// The colour a DrawingML colour element names, or `None` when `name` is not
/// one.
pub(super) fn drawingml_color(start: &BytesStart<'_>, name: &str, theme: &Theme) -> Option<String> {
    let value = || attribute(start, b"val").unwrap_or_default();
    if matches!(name, "schemeClr" | "srgbClr" | "sysClr" | "prstClr") {
        start_color();
    }
    Some(match name {
        "schemeClr" => theme.color(&value()),
        "srgbClr" => color_from_hex(&value(), "#000000"),
        "sysClr" => system_color(start),
        "prstClr" => drawingml_preset_color(&value()),
        _ => return None,
    })
}

/// A `<a:sysClr>` as the colour it had on the computer that saved the file,
/// or the usual one when that is not recorded.
fn system_color(start: &BytesStart<'_>) -> String {
    match attribute(start, b"lastClr") {
        Some(last) => color_from_hex(&last, "#000000"),
        None if attribute(start, b"val").as_deref() == Some("window") => "#FFFFFF".into(),
        None => "#000000".into(),
    }
}

/// Applies a colour transform element (`lumMod`, `alpha`, …) to a colour.
/// Anything else is left alone.
pub(super) fn transform_color(
    color: &mut String,
    opacity: &mut f64,
    start: &BytesStart<'_>,
    name: &str,
) {
    if is_color_transform(name) {
        let value = parse_i64(attribute(start, b"val"), 100_000) as f64;
        transform(color, opacity, name, value);
    }
}

fn transform(color: &mut String, opacity: &mut f64, operation: &str, value: f64) {
    match operation {
        "alpha" => *opacity = (value / 100_000.0).clamp(0.0, 1.0),
        "alphaOff" | "alphaMod" => *opacity = transformed_alpha(*opacity, operation, value),
        _ => *color = transformed_drawingml_color(color, operation, value),
    }
}
