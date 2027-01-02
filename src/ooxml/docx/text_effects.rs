//! What makes letters look drawn: `<w:outline>`, `<w:shadow>`, `<w:emboss>` and
//! `<w:imprint>`, and the outline, fill, shadow and glow that Word 2010 added
//! (`<w14:textOutline>` and the others).

use std::rc::Rc;

use quick_xml::events::BytesStart;

use super::toggle_value;
use crate::ir::{
    GlowEffect, GradientStop, LineCap, LineJoin, LinearGradient, OuterShadow, Paint, Stroke,
};
use crate::ooxml::pptx::Theme;
use crate::ooxml::pptx::{start_color, transformed_drawingml_color, word_color};
use crate::ooxml::{attribute, color_from_hex, parse_f64};

const EMU_PER_POINT: f64 = 12_700.0;
const MAX_STOPS: usize = 64;

/// Whether this is one of the elements that Word 2010 added.
pub(super) fn is_effect(start: &BytesStart<'_>) -> bool {
    start.name().as_ref().starts_with(b"w14:")
}

/// A colour of the theme or of its own, and what is done to it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Color {
    name: String,
    of_theme: bool,
    changes: Vec<(String, f64)>,
    opacity: f64,
}

impl Color {
    fn settled(&self, theme: &Theme) -> String {
        let color = if self.of_theme {
            theme.color(&self.name)
        } else {
            color_from_hex(&self.name, "#000000")
        };
        let (mut times, mut plus) = (1.0, 0.0);
        for (change, value) in &self.changes {
            match change.as_str() {
                "lumMod" => (times, plus) = (times * value / 1e5, plus * value / 1e5),
                "lumOff" => plus += value / 1e5,
                _ => times = f64::NAN,
            }
        }
        if !self.changes.is_empty() && times.is_finite() {
            return word_color(&color, times, plus);
        }
        start_color();
        self.changes.iter().fold(color, |color, (change, value)| {
            transformed_drawingml_color(&color, change, *value)
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Fill {
    /// Nothing says how, so that the text keeps its colour.
    #[default]
    Own,
    None,
    Solid(Color),
    Gradient {
        stops: Vec<(f64, Color)>,
        /// Clockwise from left to right, in degrees.
        angle: f64,
    },
}

impl Fill {
    fn color(&mut self) -> Option<&mut Color> {
        match self {
            Self::Solid(color) => Some(color),
            Self::Gradient { stops, .. } => stops.last_mut().map(|(_, color)| color),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Shadow {
    blur: f64,
    distance: f64,
    direction: f64,
    scale: (f64, f64),
    align: String,
    color: Color,
}

/// Which of the effects the elements that follow are in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Inside {
    #[default]
    Nothing,
    Outline,
    Fill,
    Shadow,
    Glow,
}

/// The effects that a run or a style names. `None` leaves what is there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TextEffects {
    outlined: Option<bool>,
    shaded: Option<bool>,
    embossed: Option<bool>,
    imprinted: Option<bool>,
    outline: Option<(f64, Fill)>,
    fill: Option<Fill>,
    shadow: Option<Shadow>,
    glow: Option<(f64, Color)>,
    inside: Inside,
    /// They as they are drawn, once the theme is known.
    pub(super) drawn: Option<Rc<Drawn>>,
}

/// The text again, moved and in one colour.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Repeat {
    pub(super) offset: (f64, f64),
    pub(super) scale: (f64, f64),
    /// What stays in place when it is scaled, as shares of the text.
    pub(super) center: (f64, f64),
    /// That of the text if there is none.
    pub(super) color: Option<(String, f64)>,
    /// Whether it stands in front of the others.
    pub(super) front: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Drawn {
    fill: Option<Fill>,
    gradient: Vec<GradientStop>,
    solid: Option<(String, f64)>,
    /// The width of its line, and its colour if it is not that of the text.
    line: Option<(f64, Option<(String, f64)>)>,
    pub(super) shadow: Option<OuterShadow>,
    pub(super) glow: Option<GlowEffect>,
    pub(super) copies: Vec<Repeat>,
    /// The text itself shows in this colour behind its copies.
    ground: Option<&'static str>,
}

impl TextEffects {
    pub(super) fn merge(&mut self, other: &Self) {
        macro_rules! inherit {
            ($($field:ident),*) => {
                $(if other.$field.is_some() {
                    self.$field.clone_from(&other.$field);
                })*
            };
        }
        inherit!(
            outlined, shaded, embossed, imprinted, outline, fill, shadow, glow
        );
    }

    /// Reads an element inside of `<w:rPr>`. Returns whether it is one of
    /// these.
    pub(super) fn apply(&mut self, start: &BytesStart<'_>, name: &str) -> bool {
        if !is_effect(start) {
            self.inside = Inside::Nothing;
            let toggle = match name {
                "outline" => &mut self.outlined,
                "shadow" => &mut self.shaded,
                "emboss" => &mut self.embossed,
                "imprint" => &mut self.imprinted,
                _ => return false,
            };
            *toggle = Some(toggle_value(start));
            return true;
        }
        let number = |name: &[u8], default: f64| parse_f64(attribute(start, name), default);
        let points = |name: &[u8]| (number(name, 0.0) / EMU_PER_POINT).clamp(0.0, 1_584.0);
        match name {
            "textOutline" => {
                self.outline = Some((points(b"w"), Fill::Own));
                self.inside = Inside::Outline;
            }
            "textFill" => {
                self.fill = Some(Fill::Own);
                self.inside = Inside::Fill;
            }
            "shadow" => {
                let scale = |name: &[u8]| (number(name, 100_000.0) / 100_000.0).clamp(-10.0, 10.0);
                self.shadow = Some(Shadow {
                    blur: points(b"blurRad"),
                    distance: points(b"dist"),
                    direction: number(b"dir", 0.0) / 60_000.0,
                    scale: (scale(b"sx"), scale(b"sy")),
                    align: attribute(start, b"algn").unwrap_or_default(),
                    color: Color::default(),
                });
                self.inside = Inside::Shadow;
            }
            "glow" => {
                self.glow = Some((points(b"rad"), Color::default()));
                self.inside = Inside::Glow;
            }
            "reflection" | "props3d" | "scene3d" | "ligatures" | "numForm" | "numSpacing"
            | "stylisticSets" | "cntxtAlts" => {
                self.inside = Inside::Nothing;
                return false;
            }
            _ => self.apply_part(start, name),
        }
        true
    }

    fn apply_part(&mut self, start: &BytesStart<'_>, name: &str) {
        let value = || parse_f64(attribute(start, b"val"), 0.0);
        let fill = match self.inside {
            Inside::Outline => self.outline.as_mut().map(|(_, fill)| fill),
            Inside::Fill => self.fill.as_mut(),
            _ => None,
        };
        if let Some(fill) = fill {
            match name {
                "noFill" => *fill = Fill::None,
                "solidFill" => *fill = Fill::Solid(Color::default()),
                "gradFill" => {
                    *fill = Fill::Gradient {
                        stops: Vec::new(),
                        angle: 90.0,
                    };
                }
                "gs" => {
                    if let Fill::Gradient { stops, .. } = fill
                        && stops.len() < MAX_STOPS
                    {
                        let at = parse_f64(attribute(start, b"pos"), 0.0) / 100_000.0;
                        stops.push((at.clamp(0.0, 1.0), Color::default()));
                    }
                }
                "lin" => {
                    if let Fill::Gradient { angle, .. } = fill {
                        *angle = parse_f64(attribute(start, b"ang"), 0.0) / 60_000.0;
                    }
                }
                _ => {}
            }
        }
        let color = match self.inside {
            Inside::Outline => self.outline.as_mut().and_then(|(_, fill)| fill.color()),
            Inside::Fill => self.fill.as_mut().and_then(Fill::color),
            Inside::Shadow => self.shadow.as_mut().map(|shadow| &mut shadow.color),
            Inside::Glow => self.glow.as_mut().map(|(_, color)| color),
            Inside::Nothing => None,
        };
        let Some(color) = color else {
            return;
        };
        match name {
            "srgbClr" | "schemeClr" => {
                *color = Color {
                    name: attribute(start, b"val").unwrap_or_default(),
                    of_theme: name == "schemeClr",
                    changes: Vec::new(),
                    opacity: 1.0,
                };
            }
            // Word counts what is not seen.
            "alpha" => color.opacity = (1.0 - value() / 100_000.0).clamp(0.0, 1.0),
            "lumMod" | "lumOff" | "satMod" | "satOff" | "hueMod" | "hueOff" | "tint" | "shade"
                if color.changes.len() < MAX_STOPS =>
            {
                color.changes.push((name.to_owned(), value()));
            }
            _ => {}
        }
    }

    /// Takes the colours from the theme.
    pub(super) fn settle(&mut self, theme: &Theme, size: f64) {
        self.drawn = self.resolve(theme, size).map(Rc::new);
    }

    fn resolve(&self, theme: &Theme, size: f64) -> Option<Drawn> {
        let on = |toggle: Option<bool>| toggle == Some(true);
        let mut drawn = Drawn::default();
        // Measured in PDF files that Word exported.
        if on(self.embossed) || on(self.imprinted) {
            let side = if on(self.embossed) { -1.0 } else { 1.0 };
            drawn.ground = Some("#999999");
            drawn.copies = [2.0, 1.0]
                .map(|times| Repeat {
                    offset: (side * times, side * times),
                    scale: (1.0, 1.0),
                    center: (0.0, 0.0),
                    color: None,
                    front: true,
                })
                .to_vec();
        } else if on(self.shaded) {
            drawn.shadow = Some(OuterShadow {
                color: "#C0C0C0".into(),
                opacity: 1.0,
                blur_radius: 0.0,
                distance: size * 0.0446 * std::f64::consts::SQRT_2,
                direction_degrees: 45.0,
            });
        }
        if on(self.outlined) {
            drawn.line = Some((0.09 + size * 0.0057, None));
            drawn.fill = Some(Fill::None);
        }
        if let Some((width, fill)) = &self.outline
            && *width > 0.0
        {
            let color = match fill {
                Fill::Solid(color) => Some(color),
                Fill::Gradient { stops, .. } => stops.first().map(|(_, color)| color),
                _ => None,
            };
            if let Some(color) = color {
                drawn.line = Some((*width, Some((color.settled(theme), color.opacity))));
            }
        }
        if let Some(fill) = &self.fill {
            match fill {
                Fill::Own => {}
                Fill::None => drawn.fill = Some(Fill::None),
                Fill::Solid(color) => drawn.solid = Some((color.settled(theme), color.opacity)),
                Fill::Gradient { stops, .. } => {
                    drawn.gradient = stops
                        .iter()
                        .map(|(offset, color)| GradientStop {
                            offset: *offset,
                            color: color.settled(theme),
                            opacity: color.opacity,
                        })
                        .collect();
                    drawn.fill = Some(fill.clone());
                }
            }
        }
        if let Some(shadow) = &self.shadow
            && (shadow.distance > 0.0 || shadow.blur > 0.0)
            && shadow.scale.0 != 0.0
            && shadow.scale.1 != 0.0
            && shadow.color.opacity > 0.0
        {
            let color = shadow.color.settled(theme);
            if shadow.scale == (1.0, 1.0) {
                drawn.shadow = Some(OuterShadow {
                    color,
                    opacity: shadow.color.opacity,
                    blur_radius: shadow.blur,
                    distance: shadow.distance,
                    direction_degrees: shadow.direction,
                });
            } else {
                let (sin, cos) = shadow.direction.to_radians().sin_cos();
                let share = |near: char, far: char| {
                    if shadow.align.contains(near) && shadow.align != "ctr" {
                        0.0
                    } else if shadow.align.contains(far) && shadow.align != "ctr" {
                        1.0
                    } else {
                        0.5
                    }
                };
                drawn.copies.push(Repeat {
                    offset: (shadow.distance * cos, shadow.distance * sin),
                    scale: shadow.scale,
                    center: (share('l', 'r'), share('t', 'b')),
                    color: Some((color, shadow.color.opacity)),
                    front: false,
                });
            }
        }
        if let Some((radius, color)) = &self.glow
            && *radius > 0.0
            && color.opacity > 0.0
        {
            drawn.glow = Some(GlowEffect {
                color: color.settled(theme),
                opacity: color.opacity,
                radius: *radius,
            });
        }
        (drawn != Drawn::default()).then_some(drawn)
    }
}

impl Drawn {
    /// The colour of the text without its gradient, if the effects have one.
    pub(super) fn color(&self) -> Option<Paint> {
        self.solid.as_ref().map(|(color, opacity)| Paint::Solid {
            color: color.clone(),
            opacity: *opacity,
        })
    }

    /// The paint of the text, which stands in this box, where it is not its
    /// own.
    pub(super) fn paint(&self, [x, y, width, height]: [f64; 4]) -> Option<Paint> {
        if let Some(ground) = self.ground {
            return Some(Paint::solid(ground));
        }
        match &self.fill {
            Some(Fill::None) => Some(Paint::None),
            Some(Fill::Gradient { angle, .. }) if self.gradient.len() > 1 => {
                let (sin, cos) = angle.to_radians().sin_cos();
                let reach = (width * cos).abs() + (height * sin).abs();
                let middle = (x + width / 2.0, y + height / 2.0);
                Some(Paint::LinearGradient(Box::new(LinearGradient {
                    x1: middle.0 - cos * reach / 2.0,
                    y1: middle.1 - sin * reach / 2.0,
                    x2: middle.0 + cos * reach / 2.0,
                    y2: middle.1 + sin * reach / 2.0,
                    stops: self.gradient.clone(),
                })))
            }
            Some(Fill::Gradient { .. }) => self.gradient.first().map(|stop| Paint::Solid {
                color: stop.color.clone(),
                opacity: stop.opacity,
            }),
            _ => self.color(),
        }
    }

    pub(super) fn stroke(&self, own: &Paint) -> Stroke {
        let Some((width, color)) = &self.line else {
            return Stroke::default();
        };
        Stroke {
            paint: color.as_ref().map_or_else(
                || own.clone(),
                |(color, opacity)| Paint::Solid {
                    color: color.clone(),
                    opacity: *opacity,
                },
            ),
            width: *width,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Round,
            miter_limit: 10.0,
            ..Stroke::default()
        }
    }
}
