//! The presentation theme (colours, fonts, effect styles) and the slide
//! master's text styles.

use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::Event;

use super::style::FormatScheme;
use super::text::Bullet;
use super::{
    BulletSize, EMU_PER_POINT, PptxTextStyle, PresentationTextStyles, ShapeShadow, Spread,
    TabStops, apply_glow_color_transform, apply_paint_event, auto_number, drawingml_glow,
    drawingml_outer_shadow, kerned_from, letter_spacing, office_font_stack, run_typeface,
    start_color, text_level, transformed_alpha, transformed_drawingml_color,
};
use crate::error::{Error, Result};
use crate::ir::{GlowEffect, TextAnchor};
use crate::ooxml::{attribute, color_from_hex, local_name, parse_i64};

#[derive(Clone, Debug)]
pub(crate) struct Theme {
    colors: HashMap<String, String>,
    /// The master's `<p:clrMap>`: which theme colour `bg1`, `tx1` and the
    /// rest stand for. Empty means the usual light background, dark text.
    color_map: HashMap<String, String>,
    pub(super) format: FormatScheme,
    pub(crate) major_font: String,
    pub(crate) minor_font: String,
    /// The font of Japanese and Chinese text, or `""` to let the browser
    /// find one.
    pub(crate) major_east_asian_font: String,
    pub(crate) minor_east_asian_font: String,
    /// The font of Arabic and Hebrew, `<a:cs>`.
    pub(crate) major_complex_font: String,
    pub(crate) minor_complex_font: String,
    /// The major and minor font of each `<a:font script="Jpan">`.
    script_fonts: HashMap<String, [String; 2]>,
    effect_styles: Vec<ThemeEffectStyle>,
    /// The other names that a Word document gives its fonts.
    pub(crate) other_names: HashMap<String, String>,
    /// The fonts of a Word document that are no TrueType fonts for
    /// text, as far as it tells.
    pub(crate) device_fonts: HashSet<String>,
    /// Those for Arabic and Hebrew that the computer lacks.
    pub(crate) missing_complex: HashSet<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ThemeEffectStyle {
    pub(super) outer_shadow: Option<ShapeShadow>,
    pub(super) glow: Option<GlowEffect>,
}

impl Default for Theme {
    fn default() -> Self {
        let colors = HashMap::from([
            ("dk1".into(), "#000000".into()),
            ("lt1".into(), "#FFFFFF".into()),
            ("dk2".into(), "#1F1F1F".into()),
            ("lt2".into(), "#F2F2F2".into()),
            ("accent1".into(), "#4472C4".into()),
            ("accent2".into(), "#ED7D31".into()),
            ("accent3".into(), "#A5A5A5".into()),
            ("accent4".into(), "#FFC000".into()),
            ("accent5".into(), "#5B9BD5".into()),
            ("accent6".into(), "#70AD47".into()),
            ("hlink".into(), "#0563C1".into()),
            ("folHlink".into(), "#954F72".into()),
        ]);
        Self {
            colors,
            color_map: HashMap::new(),
            format: FormatScheme::default(),
            major_font: "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
            minor_font: "Arial, 'Hiragino Sans', 'Yu Gothic', sans-serif".into(),
            major_east_asian_font: String::new(),
            minor_east_asian_font: String::new(),
            major_complex_font: String::new(),
            minor_complex_font: String::new(),
            script_fonts: HashMap::new(),
            effect_styles: Vec::new(),
            other_names: HashMap::new(),
            device_fonts: HashSet::new(),
            missing_complex: HashSet::new(),
        }
    }
}

impl Theme {
    /// The colours under their names in the theme, `accent1` and so on.
    pub(crate) fn colors(&self) -> &HashMap<String, String> {
        &self.colors
    }

    pub(crate) fn parse(xml: &[u8], max_events: usize) -> Result<Self> {
        let mut theme = Self {
            format: FormatScheme::parse(xml, max_events)?,
            ..Self::default()
        };
        let mut reader = Reader::from_reader(xml);
        reader.config_mut().trim_text(true);
        let mut buffer = Vec::new();
        let mut stack = Vec::<String>::new();
        let mut current_effect_style = None::<ThemeEffectStyle>;
        let mut events = 0usize;
        loop {
            events += 1;
            if events > max_events {
                return Err(Error::LimitExceeded(
                    "theme XML event limit exceeded".into(),
                ));
            }
            match reader.read_event_into(&mut buffer)? {
                Event::Start(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "effectStyle"
                        && stack.last().is_some_and(|item| item == "effectStyleLst")
                    {
                        current_effect_style = Some(ThemeEffectStyle::default());
                    } else if apply_theme_effect_event(
                        &start,
                        &name,
                        &stack,
                        &theme,
                        current_effect_style.as_mut(),
                    ) {
                    } else if matches!(name.as_str(), "srgbClr" | "sysClr") {
                        if let Some(parent) = stack.last() {
                            let value = if name == "sysClr" {
                                attribute(&start, b"lastClr").or_else(|| attribute(&start, b"val"))
                            } else {
                                attribute(&start, b"val")
                            };
                            if let Some(value) = value {
                                theme
                                    .colors
                                    .insert(parent.clone(), color_from_hex(&value, "#000000"));
                            }
                        }
                    } else {
                        theme.read_font(&start, &name, &stack);
                    }
                    stack.push(name);
                }
                Event::Empty(start) => {
                    let name =
                        String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                    if name == "effectStyle"
                        && stack.last().is_some_and(|item| item == "effectStyleLst")
                    {
                        theme.effect_styles.push(ThemeEffectStyle::default());
                    } else if apply_theme_effect_event(
                        &start,
                        &name,
                        &stack,
                        &theme,
                        current_effect_style.as_mut(),
                    ) {
                    } else if matches!(name.as_str(), "srgbClr" | "sysClr") {
                        if let Some(parent) = stack.last() {
                            let value = if name == "sysClr" {
                                attribute(&start, b"lastClr").or_else(|| attribute(&start, b"val"))
                            } else {
                                attribute(&start, b"val")
                            };
                            if let Some(value) = value {
                                theme
                                    .colors
                                    .insert(parent.clone(), color_from_hex(&value, "#000000"));
                            }
                        }
                    } else {
                        theme.read_font(&start, &name, &stack);
                    }
                }
                Event::End(end) => {
                    if local_name(end.name().as_ref()) == b"effectStyle"
                        && let Some(style) = current_effect_style.take()
                    {
                        theme.effect_styles.push(style);
                    }
                    stack.pop();
                }
                Event::Eof => break,
                _ => {}
            }
            buffer.clear();
        }
        Ok(theme)
    }

    /// `<a:latin>`, `<a:ea>`, `<a:cs>` and the `<a:font script="Jpan">` that
    /// a theme names for a script when its `<a:ea>` or `<a:cs>` is empty.
    fn read_font(
        &mut self,
        start: &quick_xml::events::BytesStart<'_>,
        name: &str,
        stack: &[String],
    ) {
        let font = attribute(start, b"typeface").unwrap_or_default();
        let major = match stack.last().map(String::as_str) {
            Some("majorFont") => true,
            Some("minorFont") => false,
            _ => return,
        };
        if font.is_empty() {
            return;
        }
        let slot = match (name, major) {
            ("latin", true) => &mut self.major_font,
            ("latin", false) => &mut self.minor_font,
            ("ea", true) => &mut self.major_east_asian_font,
            ("ea", false) => &mut self.minor_east_asian_font,
            ("cs", true) => &mut self.major_complex_font,
            ("cs", false) => &mut self.minor_complex_font,
            ("font", _) if self.script_fonts.len() < 256 => {
                let script = attribute(start, b"script").unwrap_or_default();
                &mut self.script_fonts.entry(script).or_default()[usize::from(!major)]
            }
            _ => return,
        };
        *slot = office_font_stack(&font);
    }

    /// Takes the theme's own choice of Japanese fonts where it names no
    /// East Asian font, as Office does in a Japanese presentation.
    pub(crate) fn use_japanese_fonts(&mut self) {
        self.use_east_asian_fonts("Jpan");
    }

    /// As [`Self::use_japanese_fonts`], for another script by its ISO code.
    pub(crate) fn use_east_asian_fonts(&mut self, script: &str) {
        let [major, minor] = self.script_fonts.get(script).cloned().unwrap_or_default();
        if self.major_east_asian_font.is_empty() {
            self.major_east_asian_font = major;
        }
        if self.minor_east_asian_font.is_empty() {
            self.minor_east_asian_font = minor;
        }
    }

    /// Takes the theme's own choice of fonts for Arabic where it names none
    /// for complex scripts, as Word does.
    pub(crate) fn use_complex_fonts(&mut self) {
        let [major, minor] = self.script_fonts.get("Arab").cloned().unwrap_or_default();
        let or = |font: String, other: &str| if font.is_empty() { other.into() } else { font };
        if self.major_complex_font.is_empty() {
            self.major_complex_font = or(major, "Times New Roman");
        }
        if self.minor_complex_font.is_empty() {
            self.minor_complex_font = or(minor, "Arial");
        }
    }

    pub(crate) fn color(&self, name: &str) -> String {
        start_color();
        let mapped = self.color_map.get(name).map_or(name, String::as_str);
        let resolved = match mapped {
            "tx1" => "dk1",
            "tx2" => "dk2",
            "bg1" => "lt1",
            "bg2" => "lt2",
            _ => mapped,
        };
        self.colors
            .get(resolved)
            .cloned()
            .unwrap_or_else(|| "#000000".into())
    }

    /// Takes over the colour mapping of the `element` in `xml`: a master's
    /// `clrMap`, or the `overrideClrMapping` of a layout or slide. Without
    /// one the mapping stays as it is. Says whether there was one.
    pub(super) fn map_colors(&mut self, xml: &[u8], element: &str) -> bool {
        let mut reader = Reader::from_reader(xml);
        let mut buffer = Vec::new();
        loop {
            match reader.read_event_into(&mut buffer) {
                Ok(Event::Start(start) | Event::Empty(start))
                    if local_name(start.name().as_ref()) == element.as_bytes() =>
                {
                    for name in [
                        "bg1", "tx1", "bg2", "tx2", "accent1", "accent2", "accent3", "accent4",
                        "accent5", "accent6", "hlink", "folHlink",
                    ] {
                        if let Some(target) = attribute(&start, name.as_bytes()) {
                            self.color_map.insert(name.into(), target);
                        }
                    }
                    return true;
                }
                Ok(Event::Eof) | Err(_) => return false,
                _ => buffer.clear(),
            }
        }
    }

    pub(super) fn effect_style(&self, index: usize) -> Option<&ThemeEffectStyle> {
        index
            .checked_sub(1)
            .and_then(|index| self.effect_styles.get(index))
    }
}

fn apply_theme_effect_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    theme: &Theme,
    style: Option<&mut ThemeEffectStyle>,
) -> bool {
    let Some(style) = style else {
        return false;
    };
    match name {
        "outerShdw" if stack.iter().any(|item| item == "effectLst") => {
            let (effect, rotate_with_shape) = drawingml_outer_shadow(start);
            style.outer_shadow = Some(ShapeShadow {
                effect,
                rotate_with_shape,
            });
            true
        }
        "glow" if stack.iter().any(|item| item == "effectLst") => {
            style.glow = Some(drawingml_glow(start));
            true
        }
        "srgbClr" | "sysClr" | "schemeClr"
            if stack
                .iter()
                .any(|item| matches!(item.as_str(), "outerShdw" | "glow")) =>
        {
            let color = match name {
                "schemeClr" => theme.color(&attribute(start, b"val").unwrap_or_default()),
                "sysClr" => color_from_hex(
                    &attribute(start, b"lastClr")
                        .or_else(|| attribute(start, b"val"))
                        .unwrap_or_default(),
                    "#000000",
                ),
                _ => color_from_hex(&attribute(start, b"val").unwrap_or_default(), "#000000"),
            };
            if stack.iter().any(|item| item == "outerShdw") {
                if let Some(shadow) = style.outer_shadow.as_mut() {
                    shadow.effect.color = color;
                }
            } else if let Some(glow) = style.glow.as_mut() {
                glow.color = color;
            }
            true
        }
        "alpha" if stack.iter().any(|item| item == "outerShdw") => {
            if let Some(shadow) = style.outer_shadow.as_mut() {
                shadow.effect.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64
                    / 100_000.0)
                    .clamp(0.0, 1.0);
            }
            true
        }
        "alpha" if stack.iter().any(|item| item == "glow") => {
            if let Some(glow) = style.glow.as_mut() {
                glow.opacity = (parse_i64(attribute(start, b"val"), 100_000) as f64 / 100_000.0)
                    .clamp(0.0, 1.0);
            }
            true
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack.iter().any(|item| item == "outerShdw") =>
        {
            if let Some(shadow) = style.outer_shadow.as_mut() {
                let raw_value = parse_i64(attribute(start, b"val"), 0) as f64;
                if matches!(name, "alphaOff" | "alphaMod") {
                    shadow.effect.opacity =
                        transformed_alpha(shadow.effect.opacity, name, raw_value);
                } else {
                    shadow.effect.color =
                        transformed_drawingml_color(&shadow.effect.color, name, raw_value);
                }
            }
            true
        }
        "hueOff" | "hueMod" | "satOff" | "satMod" | "lumOff" | "lumMod" | "tint" | "shade"
        | "alphaOff" | "alphaMod"
            if stack.iter().any(|item| item == "glow") =>
        {
            if let Some(glow) = style.glow.as_mut() {
                apply_glow_color_transform(
                    glow,
                    name,
                    parse_i64(attribute(start, b"val"), 0) as f64,
                );
            }
            true
        }
        _ => false,
    }
}

pub(super) fn parse_master_text_styles(
    xml: &[u8],
    theme: &Theme,
    max_events: usize,
) -> Result<PresentationTextStyles> {
    let mut result = PresentationTextStyles::default();
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut section = String::new();
    let mut current = None::<(usize, PptxTextStyle)>;
    let mut stack = Vec::<String>::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(
                "PPTX master text-style event limit exceeded".into(),
            ));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                match name.as_str() {
                    "titleStyle" | "bodyStyle" | "otherStyle" => section.clone_from(&name),
                    _ => {
                        apply_master_text_style_event(&start, &name, &stack, theme, &mut current);
                    }
                }
                stack.push(name);
            }
            Event::Empty(start) => {
                let name = String::from_utf8_lossy(local_name(start.name().as_ref())).into_owned();
                apply_master_text_style_event(&start, &name, &stack, theme, &mut current);
            }
            Event::End(end) => {
                let name = String::from_utf8_lossy(local_name(end.name().as_ref())).into_owned();
                stack.pop();
                if text_level(&name).is_some()
                    && let Some((level, style)) = current.take()
                {
                    let target = match section.as_str() {
                        "titleStyle" => &mut result.title,
                        "bodyStyle" => &mut result.body,
                        _ => &mut result.other,
                    };
                    if target.len() <= level {
                        target.resize(level + 1, PptxTextStyle::default());
                    }
                    target[level] = style;
                } else if matches!(name.as_str(), "titleStyle" | "bodyStyle" | "otherStyle") {
                    section.clear();
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(result)
}

fn apply_master_text_style_event(
    start: &quick_xml::events::BytesStart<'_>,
    name: &str,
    stack: &[String],
    theme: &Theme,
    current: &mut Option<(usize, PptxTextStyle)>,
) {
    if let Some(level) = text_level(name) {
        let mut tabs = TabStops::default();
        tabs.read_every(start);
        *current = Some((
            level,
            PptxTextStyle {
                spread: Spread::read(start),
                tabs,
                alignment: attribute(start, b"algn").map(|alignment| match alignment.as_str() {
                    "ctr" => TextAnchor::Middle,
                    "r" => TextAnchor::End,
                    _ => TextAnchor::Start,
                }),
                margin_left: parse_i64(attribute(start, b"marL"), 0) as f64 / EMU_PER_POINT,
                indent: parse_i64(attribute(start, b"indent"), 0) as f64 / EMU_PER_POINT,
                ..PptxTextStyle::default()
            },
        ));
        return;
    }
    let Some((_, style)) = current.as_mut() else {
        return;
    };
    match name {
        "defRPr" => {
            if let Some(size) = attribute(start, b"sz") {
                style.font_size = size.parse::<f64>().unwrap_or(0.0) / 100.0;
            }
            style.bold =
                attribute(start, b"b").is_some_and(|value| value == "1" || value == "true");
            style.italic =
                attribute(start, b"i").is_some_and(|value| value == "1" || value == "true");
            style.capitals = attribute(start, b"cap");
            style.letter_spacing = letter_spacing(start);
            style.kerned_from = kerned_from(start);
        }
        "tab" => style.tabs.push(start),
        "latin" => style.latin = run_typeface(name, start, theme).or(style.latin.take()),
        "ea" => style.east_asian = run_typeface(name, start, theme).or(style.east_asian.take()),
        "spcPct" | "spcPts" => style.spacing.apply(start, name, stack),
        "buChar" => {
            style.bullet = attribute(start, b"char").map_or(Bullet::None, Bullet::Character);
        }
        "buAutoNum" => style.bullet = auto_number(start),
        "buFont" => style.bullet_font = attribute(start, b"typeface"),
        "buSzPct" | "buSzPts" => style.bullet_size = BulletSize::read(start, name),
        "buNone" => style.bullet = Bullet::None,
        // A bullet colour must not become the level's text colour.
        _ if stack.iter().any(|item| item == "buClr") => {
            apply_paint_event(&mut style.bullet_color, start, name, theme);
        }
        _ if !stack.iter().any(|item| item == "ln" || item == "effectLst") => {
            apply_paint_event(&mut style.fill, start, name, theme);
        }
        _ => {}
    }
}
