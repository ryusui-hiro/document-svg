//! `<w:background>`: what lies under the text of every page.

use std::io::{Read, Seek};

use crate::error::Result;
use crate::ir::{
    GradientStop, LinearGradient, Node, Page, Paint, SourceMeta, Stroke, TilingPatternDefinition,
};
use crate::ooxml::element::Element;
use crate::ooxml::pptx::{Theme, printed_size, transformed_drawingml_color};
use crate::ooxml::vml::color_value;
use crate::ooxml::xlsx_drawing::picture_from_bytes;
use crate::ooxml::{Relationships, ZipPackage, color_from_hex};

/// Word fills a page with pieces of a gradient this large, as it exports it.
const GRADIENT_TILE: f64 = 92.7;
const KIND: &str = "page-background";

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Background {
    Color(String),
    /// From the first to the second and back.
    Gradient {
        colors: [String; 2],
        across: bool,
    },
    Picture {
        href: String,
        /// The size of the pieces that fill the page; without one the picture
        /// is as large as the page.
        tile: Option<(f64, f64)>,
    },
}

impl Background {
    /// Reads that of `word/document.xml`. White is the paper itself.
    pub(super) fn read<R: Read + Seek>(
        xml: &[u8],
        package: &mut ZipPackage<R>,
        relationships: &Relationships,
        part: &str,
        theme: &Theme,
        max_events: usize,
    ) -> Result<Option<Self>> {
        let find = |needle: &[u8]| {
            xml.windows(needle.len())
                .position(|window| window == needle)
        };
        let (Some(start), Some(end)) = (find(b"<w:background"), find(b"<w:body")) else {
            return Ok(None);
        };
        let Some(Ok(tree)) = (start < end).then(|| Element::parse(&xml[start..end], max_events))
        else {
            return Ok(None);
        };
        let background = tree.find("background").unwrap_or(&tree);
        let color = named_color(background, theme);
        let solid = || {
            color
                .clone()
                .filter(|color| !color.eq_ignore_ascii_case("#FFFFFF"))
                .map(Self::Color)
        };
        let Some(fill) = background
            .child("background")
            .and_then(|vml| vml.child("fill"))
        else {
            return Ok(solid());
        };
        let kind = fill.attribute("type").unwrap_or_default();
        if kind.starts_with("gradient") {
            let first = background
                .child("background")
                .and_then(|vml| vml.attribute("fillcolor"))
                .and_then(color_value)
                .map_or_else(
                    || color.clone().unwrap_or_else(|| "#FFFFFF".into()),
                    |color| format!("#{color}"),
                );
            let Some(second) = fill.attribute("color2").and_then(color_value) else {
                return Ok(solid());
            };
            let angle = fill.number("angle").unwrap_or(0.0).rem_euclid(180.0);
            return Ok(Some(Self::Gradient {
                // The focus is where the first colour is.
                colors: [format!("#{second}"), first],
                across: (45.0..135.0).contains(&angle),
            }));
        }
        if !matches!(kind, "frame" | "tile" | "pattern") {
            return Ok(solid());
        }
        let Some(part) = fill
            .attribute("id")
            .or_else(|| fill.attribute("relid"))
            .and_then(|id| relationships.target(id, part))
        else {
            return Ok(solid());
        };
        let Some(bytes) = package.read_optional(&part)? else {
            return Ok(solid());
        };
        let size = printed_size(&bytes).filter(|(width, height)| *width >= 1.0 && *height >= 1.0);
        let Ok(picture) = picture_from_bytes(&part, bytes) else {
            return Ok(solid());
        };
        Ok(Some(Self::Picture {
            href: picture.href,
            tile: size.filter(|_| kind != "frame"),
        }))
    }

    /// Lays it under everything on the page.
    pub(super) fn draw(&self, page: &mut Page) {
        let (width, height) = (page.width, page.height);
        let meta = || SourceMeta {
            kind: KIND.into(),
            semantic_role: "decoration".into(),
            ..SourceMeta::default()
        };
        let path = |id: String, (width, height): (f64, f64), fill: Paint| Node::Path {
            id,
            d: format!("M0 0H{width}V{height}H0Z"),
            fill_rule: "nonzero".into(),
            fill,
            stroke: Stroke::default(),
            transform: crate::ir::IDENTITY,
            clip_id: None,
            meta: meta(),
        };
        let image = |id: String, href: &str, (width, height): (f64, f64)| Node::Image {
            id,
            href: href.to_owned(),
            x: 0.0,
            y: 0.0,
            width,
            height,
            transform: crate::ir::IDENTITY,
            opacity: 1.0,
            clip_id: None,
            meta: meta(),
        };
        let id = format!("docx-{KIND}-{}", page.number);
        let (size, tile) = match self {
            Self::Color(color) => {
                page.nodes
                    .insert(0, path(id, (width, height), Paint::solid(color)));
                return;
            }
            Self::Picture { href, tile: None } => {
                page.nodes.insert(0, image(id, href, (width, height)));
                return;
            }
            Self::Picture {
                href,
                tile: Some(size),
            } => (*size, image(format!("{id}-tile"), href, *size)),
            Self::Gradient { colors, across } => {
                let size = (GRADIENT_TILE, GRADIENT_TILE);
                let stop = |offset: f64, color: &String| GradientStop {
                    offset,
                    color: color.clone(),
                    opacity: 1.0,
                };
                let (x2, y2) = if *across {
                    (GRADIENT_TILE, 0.0)
                } else {
                    (0.0, GRADIENT_TILE)
                };
                // The colours run as a wave does, not evenly.
                let stops = [0.0, 1.0 / 6.0, 1.0 / 3.0, 0.5, 2.0 / 3.0, 5.0 / 6.0, 1.0]
                    .map(|at: f64| {
                        let share = (at * std::f64::consts::PI).sin().powf(0.9);
                        stop(at, &mixed(&colors[0], &colors[1], share))
                    })
                    .to_vec();
                let fill = Paint::LinearGradient(Box::new(LinearGradient {
                    x1: 0.0,
                    y1: 0.0,
                    x2,
                    y2,
                    stops,
                }));
                (size, path(format!("{id}-tile"), size, fill))
            }
        };
        let pattern = format!("{id}-pattern");
        page.patterns.push(TilingPatternDefinition {
            id: pattern.clone(),
            x: 0.0,
            y: 0.0,
            width: size.0,
            height: size.1,
            transform: crate::ir::IDENTITY,
            nodes: vec![tile],
        });
        let fill = Paint::PatternRef {
            id: pattern,
            opacity: 1.0,
        };
        page.nodes.insert(0, path(id, (width, height), fill));
    }
}

/// The colour that `w:themeColor` names, or `w:color`.
fn named_color(element: &Element, theme: &Theme) -> Option<String> {
    let Some(name) = element.attribute("themeColor") else {
        return element
            .attribute("color")
            .filter(|color| *color != "auto")
            .map(|color| color_from_hex(color, "#FFFFFF"));
    };
    Some(theme_color(
        theme,
        name,
        element.attribute("themeTint"),
        element.attribute("themeShade"),
    ))
}

/// A colour of the theme as `w:themeColor`, `w:themeTint` and `w:themeShade`
/// name it.
pub(super) fn theme_color(
    theme: &Theme,
    name: &str,
    tint: Option<&str>,
    shade: Option<&str>,
) -> String {
    let name = match name {
        "dark1" | "text1" => "dk1",
        "light1" | "background1" => "lt1",
        "dark2" | "text2" => "dk2",
        "light2" | "background2" => "lt2",
        "hyperlink" => "hlink",
        "followedHyperlink" => "folHlink",
        name => name,
    };
    let share = |share: Option<&str>| {
        let share = i64::from_str_radix(share?, 16).ok()?;
        Some((share as f64 / 255.0).clamp(0.0, 1.0) * 100_000.0)
    };
    let mut color = theme.color(name);
    if let Some(tint) = share(tint) {
        color = transformed_drawingml_color(&color, "lumMod", tint);
        color = transformed_drawingml_color(&color, "lumOff", 100_000.0 - tint);
    }
    if let Some(shade) = share(shade) {
        color = transformed_drawingml_color(&color, "lumMod", shade);
    }
    color
}

fn mixed(from: &str, to: &str, share: f64) -> String {
    let parts = |color: &str| {
        [1, 3, 5].map(|at| {
            color
                .get(at..at + 2)
                .and_then(|part| u8::from_str_radix(part, 16).ok())
                .map_or(0.0, f64::from)
        })
    };
    let (from, to) = (parts(from), parts(to));
    let [red, green, blue] = [0, 1, 2]
        .map(|part| (from[part] + (to[part] - from[part]) * share.clamp(0.0, 1.0)).round() as u8);
    format!("#{red:02X}{green:02X}{blue:02X}")
}
