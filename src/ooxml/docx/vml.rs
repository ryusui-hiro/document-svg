//! VML, the drawings of Word 2007 and before (`w:pict`, `w:object`), put
//! into the DrawingML that Word writes for the same shape today.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::EMU_PER_POINT;
use super::model::{Anchor, Position, Rule, Side, Wrap};
use crate::ir::TextAnchor;
use crate::ooxml::element::Element;

/// The preset shape of each `_x0000_tNNN` shape type.
const PRESETS: &[(usize, &str)] = &[
    (1, "rect"),
    (2, "roundRect"),
    (3, "ellipse"),
    (4, "diamond"),
    (5, "triangle"),
    (6, "rtTriangle"),
    (7, "parallelogram"),
    (8, "trapezoid"),
    (9, "hexagon"),
    (10, "octagon"),
    (11, "plus"),
    (12, "star5"),
    (13, "rightArrow"),
    (15, "homePlate"),
    (16, "cube"),
    (19, "arc"),
    (20, "line"),
    (21, "plaque"),
    (22, "can"),
    (23, "donut"),
    (32, "line"),
    (33, "bentConnector2"),
    (34, "bentConnector3"),
    (35, "bentConnector4"),
    (36, "bentConnector5"),
    (37, "curvedConnector2"),
    (38, "curvedConnector3"),
    (39, "curvedConnector4"),
    (40, "curvedConnector5"),
    (53, "ribbon"),
    (54, "ribbon2"),
    (55, "chevron"),
    (56, "pentagon"),
    (57, "noSmoking"),
    (58, "star8"),
    (59, "star16"),
    (60, "star32"),
    (61, "wedgeRectCallout"),
    (62, "wedgeRoundRectCallout"),
    (63, "wedgeEllipseCallout"),
    (64, "wave"),
    (65, "foldedCorner"),
    (66, "leftArrow"),
    (67, "downArrow"),
    (68, "upArrow"),
    (69, "leftRightArrow"),
    (70, "upDownArrow"),
    (71, "irregularSeal1"),
    (72, "irregularSeal2"),
    (73, "lightningBolt"),
    (74, "heart"),
    (76, "quadArrow"),
    (77, "leftArrowCallout"),
    (78, "rightArrowCallout"),
    (79, "upArrowCallout"),
    (80, "downArrowCallout"),
    (84, "bevel"),
    (85, "leftBracket"),
    (86, "rightBracket"),
    (87, "leftBrace"),
    (88, "rightBrace"),
    (89, "leftUpArrow"),
    (90, "bentUpArrow"),
    (91, "bentArrow"),
    (92, "star24"),
    (93, "stripedRightArrow"),
    (94, "notchedRightArrow"),
    (95, "blockArc"),
    (96, "smileyFace"),
    (97, "verticalScroll"),
    (98, "horizontalScroll"),
    (102, "curvedRightArrow"),
    (103, "curvedLeftArrow"),
    (104, "curvedUpArrow"),
    (105, "curvedDownArrow"),
    (106, "cloudCallout"),
    (109, "flowChartProcess"),
    (110, "flowChartDecision"),
    (111, "flowChartInputOutput"),
    (112, "flowChartPredefinedProcess"),
    (113, "flowChartInternalStorage"),
    (114, "flowChartDocument"),
    (115, "flowChartMultidocument"),
    (116, "flowChartTerminator"),
    (117, "flowChartPreparation"),
    (118, "flowChartManualInput"),
    (119, "flowChartManualOperation"),
    (120, "flowChartConnector"),
    (121, "flowChartPunchedCard"),
    (122, "flowChartPunchedTape"),
    (123, "flowChartSummingJunction"),
    (124, "flowChartOr"),
    (125, "flowChartCollate"),
    (126, "flowChartSort"),
    (127, "flowChartExtract"),
    (128, "flowChartMerge"),
    (129, "flowChartOfflineStorage"),
    (130, "flowChartOnlineStorage"),
    (131, "flowChartMagneticTape"),
    (132, "flowChartMagneticDisk"),
    (133, "flowChartMagneticDrum"),
    (134, "flowChartDisplay"),
    (135, "flowChartDelay"),
    (176, "flowChartAlternateProcess"),
    (177, "flowChartOffpageConnector"),
    (183, "sun"),
    (184, "moon"),
    (185, "bracketPair"),
    (186, "bracePair"),
    (187, "star4"),
    (188, "doubleWave"),
    (202, "rect"),
];

/// Shape types a document has defined, by id, which its later shapes use.
#[derive(Debug, Default)]
pub(super) struct ShapeTypes(HashMap<String, Element>);

/// A VML drawing as DrawingML with its top left corner at (0, 0).
pub(super) struct VmlDrawing {
    pub(super) rule: Option<Rule>,
    pub(super) xml: String,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) alt_text: String,
    /// `None` for one that stands in the text.
    pub(super) anchor: Option<Anchor>,
}

impl ShapeTypes {
    /// The drawings in a `w:pict` or `w:object`.
    pub(super) fn read(&mut self, picture: &Element) -> Vec<VmlDrawing> {
        for kind in picture
            .children
            .iter()
            .filter(|child| child.name == "shapetype")
        {
            if let Some(id) = kind.attribute("id") {
                self.0.insert(id.to_owned(), kind.clone());
            }
        }
        picture
            .children
            .iter()
            .filter_map(|shape| self.drawing(shape))
            .collect()
    }

    fn drawing(&self, shape: &Element) -> Option<VmlDrawing> {
        if !is_shape(shape) {
            return None;
        }
        let style = Style::of(shape);
        if style.get("visibility") == Some("hidden") {
            return None;
        }
        let place = Place::of(shape, &style, 1.0)?;
        let mut xml = String::from("<docsvg>");
        self.write(
            shape,
            &Place {
                x: 0.0,
                y: 0.0,
                ..place
            },
            EMU_PER_POINT,
            &mut xml,
        );
        xml.push_str("</docsvg>");
        Some(VmlDrawing {
            rule: rule(shape, &place),
            xml,
            width: place.width,
            height: place.height,
            alt_text: shape
                .attribute("alt")
                .or_else(|| shape.attribute("title"))
                .unwrap_or_default()
                .to_owned(),
            anchor: (style.get("position") == Some("absolute"))
                .then(|| anchor(shape, &style, &place)),
        })
    }

    fn kind_of(&self, shape: &Element) -> (Option<usize>, Option<&Element>) {
        let Some(id) = shape
            .attribute("type")
            .map(|kind| kind.trim_start_matches('#'))
        else {
            return (None, None);
        };
        let kind = self.0.get(id);
        let number = kind
            .and_then(|kind| kind.number("spt"))
            .map(|number| number as usize)
            .or_else(|| id.rsplit_once("_t")?.1.parse().ok());
        (number, kind)
    }

    /// Writes a shape. `unit` is what a point of its place is in the numbers
    /// of the parent: EMU at the top, the group's own units inside one.
    fn write(&self, shape: &Element, place: &Place, unit: f64, xml: &mut String) {
        let style = Style::of(shape);
        let turn = style.rotation();
        let flip = style.get("flip").unwrap_or_default();
        let (mut flip_x, mut flip_y) = (flip.contains('x'), flip.contains('y'));
        if let Some((start, end)) = line_ends(shape) {
            flip_x = end.0 < start.0;
            flip_y = end.1 < start.1;
        }
        let transform = format!(
            r#"<a:xfrm rot="{:.0}" flipH="{}" flipV="{}"><a:off x="{:.0}" y="{:.0}"/><a:ext cx="{:.0}" cy="{:.0}"/>"#,
            turn * 60_000.0,
            u8::from(flip_x),
            u8::from(flip_y),
            place.x * unit,
            place.y * unit,
            place.width * unit,
            place.height * unit,
        );
        let name = escape(shape.attribute("id").unwrap_or_default());
        if shape.name == "group" {
            let (origin_x, origin_y) = pair(shape.attribute("coordorigin")).unwrap_or((0.0, 0.0));
            let (width, height) = pair(shape.attribute("coordsize")).unwrap_or((1_000.0, 1_000.0));
            let _ = write!(
                xml,
                r#"<p:grpSp><p:grpSpPr>{transform}<a:chOff x="{origin_x:.0}" y="{origin_y:.0}"/><a:chExt cx="{width:.0}" cy="{height:.0}"/></a:xfrm></p:grpSpPr>"#
            );
            for child in shape.children.iter().filter(|child| is_shape(child)) {
                let style = Style::of(child);
                if style.get("visibility") == Some("hidden") {
                    continue;
                }
                if let Some(place) = Place::of(child, &style, 0.0) {
                    self.write(child, &place, 1.0, xml);
                }
            }
            xml.push_str("</p:grpSp>");
            return;
        }
        let transform = format!("{transform}</a:xfrm>");
        let (number, kind) = self.kind_of(shape);
        let setting = |name: &str| {
            shape
                .attribute(name)
                .or_else(|| kind.and_then(|kind| kind.attribute(name)))
        };
        if let Some(image) = shape.child("imagedata")
            && let Some(id) = image
                .attribute("r:id")
                .or_else(|| image.attribute("relid"))
                .or_else(|| image.attribute("id"))
        {
            let crop = |side: &str| {
                image
                    .attribute(side)
                    .and_then(fraction)
                    .map_or(0.0, |share| share * 100_000.0)
            };
            let effects = picture_effects(image);
            let border = if shape.attribute("stroked").is_some_and(is_true) {
                self.outline(shape, setting("strokecolor"), setting("strokeweight"))
            } else {
                String::new()
            };
            let _ = write!(
                xml,
                r#"<p:pic><p:nvPicPr><p:cNvPr id="1" name="{name}"/></p:nvPicPr><p:blipFill><a:blip r:embed="{}">{effects}</a:blip><a:srcRect l="{:.0}" t="{:.0}" r="{:.0}" b="{:.0}"/></p:blipFill><p:spPr>{transform}<a:prstGeom prst="rect"/>{border}</p:spPr></p:pic>"#,
                escape(id),
                crop("cropleft"),
                crop("croptop"),
                crop("cropright"),
                crop("cropbottom"),
            );
            return;
        }
        let closed = !matches!(shape.name.as_str(), "line" | "polyline" | "arc" | "curve")
            && !matches!(number, Some(20 | 32..=40));
        let geometry = self.geometry(shape, number, kind, place);
        let filled = closed
            && setting("filled").is_none_or(is_true)
            && shape
                .child("fill")
                .and_then(|fill| fill.attribute("on"))
                .is_none_or(is_true)
            && !shape.has("textpath");
        let fill = if filled {
            fill(shape, setting("fillcolor"))
        } else {
            "<a:noFill/>".into()
        };
        let stroked = setting("stroked").is_none_or(is_true)
            && shape
                .child("stroke")
                .and_then(|stroke| stroke.attribute("on"))
                .is_none_or(is_true)
            && !shape.has("textpath");
        let outline = if stroked {
            self.outline(shape, setting("strokecolor"), setting("strokeweight"))
        } else {
            "<a:ln><a:noFill/></a:ln>".into()
        };
        let _ = write!(
            xml,
            r#"<p:sp><p:nvSpPr><p:cNvPr id="1" name="{name}"/></p:nvSpPr><p:spPr>{transform}{geometry}{fill}{outline}{}</p:spPr>"#,
            shadow(shape)
        );
        write_text(shape, &style, place, unit, xml);
        xml.push_str("</p:sp>");
    }

    fn geometry(
        &self,
        shape: &Element,
        number: Option<usize>,
        kind: Option<&Element>,
        place: &Place,
    ) -> String {
        let adjust = |index: usize| {
            shape
                .attribute("adj")?
                .split(',')
                .nth(index)?
                .trim()
                .parse::<f64>()
                .ok()
        };
        let guide = |name: &str, value: f64| {
            format!(
                r#"<a:gd name="{name}" fmla="val {:.0}"/>"#,
                value * 100_000.0
            )
        };
        let preset = |name: &str, guides: String| {
            format!(r#"<a:prstGeom prst="{name}"><a:avLst>{guides}</a:avLst></a:prstGeom>"#)
        };
        match shape.name.as_str() {
            "rect" => return preset("rect", String::new()),
            "oval" => return preset("ellipse", String::new()),
            "line" => return preset("line", String::new()),
            "roundrect" => {
                let size = shape.attribute("arcsize").and_then(fraction).unwrap_or(0.2);
                return preset("roundRect", guide("adj", size.clamp(0.0, 0.5)));
            }
            "arc" => {
                let angle = |name: &str, default: f64| {
                    ((shape.number(name).unwrap_or(default) - 90.0).rem_euclid(360.0)) * 0.6
                };
                return preset(
                    "arc",
                    guide("adj1", angle("startangle", 0.0))
                        + &guide("adj2", angle("endangle", 90.0)),
                );
            }
            "polyline" => {
                if let Some(points) = shape.attribute("points") {
                    return polyline(points, place);
                }
            }
            _ => {}
        }
        if let Some(name) = number.and_then(|number| {
            PRESETS
                .iter()
                .find(|(known, _)| *known == number)
                .map(|(_, name)| *name)
        }) {
            let guides = match (number, adjust(0), adjust(1)) {
                (Some(2 | 7 | 8 | 10 | 11 | 16 | 21 | 84 | 185 | 186), Some(first), _) => {
                    guide("adj", first / 21_600.0)
                }
                (Some(61..=63 | 106), Some(x), Some(y)) => {
                    guide("adj1", x / 21_600.0 - 0.5) + &guide("adj2", y / 21_600.0 - 0.5)
                }
                (Some(34 | 38), Some(first), _) => guide("adj1", first / 21_600.0),
                (Some(13), Some(head), side) => {
                    let short = place.width.min(place.height).max(0.01);
                    guide("adj1", 1.0 - 2.0 * side.unwrap_or(5_400.0) / 21_600.0)
                        + &guide("adj2", (1.0 - head / 21_600.0) * place.width / short)
                }
                _ => String::new(),
            };
            return preset(name, guides);
        }
        let path = shape
            .attribute("path")
            .or_else(|| kind.and_then(|kind| kind.attribute("path")));
        let size = pair(
            shape
                .attribute("coordsize")
                .or_else(|| kind.and_then(|kind| kind.attribute("coordsize"))),
        )
        .unwrap_or((1_000.0, 1_000.0));
        let origin = pair(shape.attribute("coordorigin")).unwrap_or((0.0, 0.0));
        path.filter(|path| !path.contains('@'))
            .and_then(|path| custom_path(path, origin, size))
            .unwrap_or_else(|| preset("rect", String::new()))
    }

    fn outline(&self, shape: &Element, color: Option<&str>, weight: Option<&str>) -> String {
        let stroke = shape.child("stroke");
        let width = stroke
            .and_then(|stroke| stroke.attribute("weight"))
            .or(weight)
            .and_then(points)
            .unwrap_or(0.75);
        let color = stroke
            .and_then(|stroke| stroke.attribute("color"))
            .or(color)
            .and_then(color_value)
            .unwrap_or_else(|| "000000".into());
        let dash = match stroke
            .and_then(|stroke| stroke.attribute("dashstyle"))
            .unwrap_or_default()
        {
            "1 1" | "shortdot" | "dot" => "sysDot",
            "shortdash" => "sysDash",
            "dash" => "dash",
            "longdash" => "lgDash",
            "dashdot" => "dashDot",
            "shortdashdot" => "sysDashDot",
            "longdashdot" => "lgDashDot",
            "longdashdotdot" => "lgDashDotDot",
            "shortdashdotdot" => "sysDashDotDot",
            _ => "solid",
        };
        let compound = match stroke
            .and_then(|stroke| stroke.attribute("linestyle"))
            .unwrap_or_default()
        {
            "thinThin" => "dbl",
            "thinThick" => "thinThick",
            "thickThin" => "thickThin",
            "thickBetweenThin" => "tri",
            _ => "sng",
        };
        let end = |name: &str, element: &str| {
            let kind = match stroke.and_then(|stroke| stroke.attribute(name))? {
                "block" => "triangle",
                "classic" => "stealth",
                "diamond" => "diamond",
                "oval" => "oval",
                "open" => "arrow",
                _ => return None,
            };
            Some(format!(r#"<a:{element} type="{kind}"/>"#))
        };
        format!(
            r#"<a:ln w="{:.0}" cmpd="{compound}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:prstDash val="{dash}"/>{}{}</a:ln>"#,
            width * EMU_PER_POINT,
            end("startarrow", "headEnd").unwrap_or_default(),
            end("endarrow", "tailEnd").unwrap_or_default(),
        )
    }
}

/// Reads a horizontal line.
fn rule(shape: &Element, place: &Place) -> Option<Rule> {
    let own = |name: &str| {
        shape
            .attribute(&format!("o:{name}"))
            .or_else(|| shape.attribute(name))
    };
    own("hr").filter(|value| is_true(value))?;
    let share = own("hrpct")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|share| (0.0..=1_000.0).contains(share));
    Some(Rule {
        length: match share {
            Some(share) if share > 0.0 => Ok(share / 1_000.0),
            _ if place.width > 0.0 => Err(place.width),
            _ => Ok(1.0),
        },
        thickness: place.height.clamp(0.25, 100.0),
        align: match own("hralign") {
            Some("left") => TextAnchor::Start,
            Some("right") => TextAnchor::End,
            _ => TextAnchor::Middle,
        },
        color: shape
            .attribute("fillcolor")
            .and_then(color_value)
            .unwrap_or_else(|| "#A0A0A0".into()),
        shaded: !own("hrnoshade").is_some_and(is_true),
    })
}

fn is_shape(element: &Element) -> bool {
    matches!(
        element.name.as_str(),
        "shape" | "rect" | "roundrect" | "oval" | "line" | "polyline" | "group" | "arc" | "image"
    )
}

fn is_true(value: &str) -> bool {
    !matches!(value, "f" | "false" | "0" | "no")
}

/// The declarations of a `style` attribute.
struct Style<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Style<'a> {
    fn of(shape: &'a Element) -> Self {
        Self(
            shape
                .attribute("style")
                .unwrap_or_default()
                .split(';')
                .filter_map(|declaration| declaration.split_once(':'))
                .map(|(name, value)| (name.trim(), value.trim()))
                .collect(),
        )
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    }

    fn length(&self, name: &str, unitless: f64) -> Option<f64> {
        length(self.get(name)?, unitless)
    }

    /// Degrees, or `fd` for 65,536ths of one.
    fn rotation(&self) -> f64 {
        self.get("rotation")
            .and_then(|value| match value.strip_suffix("fd") {
                Some(value) => Some(value.trim().parse::<f64>().ok()? / 65_536.0),
                None => value.trim_end_matches("deg").trim().parse::<f64>().ok(),
            })
            .filter(|value| value.is_finite())
            .unwrap_or(0.0)
    }
}

/// Where a shape stands: in points, or inside a group in the group's units.
#[derive(Clone, Copy, Debug)]
struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Place {
    /// `unitless` is 1 at the top, where a bare number is in pixels of the
    /// page, and 0 inside a group, whose numbers are kept.
    fn of(shape: &Element, style: &Style<'_>, unitless: f64) -> Option<Self> {
        if let Some((start, end)) = line_ends(shape) {
            return Some(Self {
                x: start.0.min(end.0),
                y: start.1.min(end.1),
                width: (end.0 - start.0).abs(),
                height: (end.1 - start.1).abs(),
            });
        }
        if shape.name == "polyline"
            && let Some(points) = shape.attribute("points")
        {
            let points = point_list(points);
            let bounds = |axis: fn(&(f64, f64)) -> f64| {
                points
                    .iter()
                    .map(axis)
                    .fold((f64::MAX, f64::MIN), |(low, high), value| {
                        (low.min(value), high.max(value))
                    })
            };
            let ((left, right), (top, bottom)) = (bounds(|point| point.0), bounds(|point| point.1));
            if points.len() < 2 {
                return None;
            }
            return Some(Self {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            });
        }
        let get = |names: [&str; 2]| {
            names
                .iter()
                .filter_map(|name| style.length(name, unitless))
                .sum::<f64>()
        };
        Some(Self {
            x: get(["left", "margin-left"]),
            y: get(["top", "margin-top"]),
            width: style.length("width", unitless)?.max(0.0),
            height: style.length("height", unitless)?.max(0.0),
        })
    }
}

/// The ends of a `v:line`.
fn line_ends(shape: &Element) -> Option<((f64, f64), (f64, f64))> {
    if shape.name != "line" {
        return None;
    }
    let point = |name: &str| {
        let (x, y) = shape.attribute(name)?.split_once(',')?;
        Some((length(x.trim(), 0.0)?, length(y.trim(), 0.0)?))
    };
    Some((point("from")?, point("to")?))
}

/// A CSS length in points. A bare number is kept with `unitless` 0, and
/// otherwise stands for pixels.
fn length(value: &str, unitless: f64) -> Option<f64> {
    let split = value
        .find(|character: char| {
            !(character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
        })
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number = number.trim().parse::<f64>().ok()?;
    let points = match unit.trim().to_ascii_lowercase().as_str() {
        "in" => number * 72.0,
        "cm" => number * 72.0 / 2.54,
        "mm" => number * 72.0 / 25.4,
        "pc" => number * 12.0,
        "px" => number * 0.75,
        "" if unitless > 0.0 => number * 0.75,
        "emu" => number / EMU_PER_POINT,
        _ => number,
    };
    points.is_finite().then(|| points.clamp(-1e7, 1e7))
}

/// A length whose bare numbers are EMU or points, as `strokeweight` has it.
fn points(value: &str) -> Option<f64> {
    length(value, 0.0).map(|value| value.clamp(0.0, 1_584.0))
}

fn pair(value: Option<&str>) -> Option<(f64, f64)> {
    let (x, y) = value?.split_once(',')?;
    let number = |value: &str| {
        let value = value.trim();
        if value.is_empty() {
            Some(0.0)
        } else {
            value.parse::<f64>().ok().filter(|value| value.is_finite())
        }
    };
    Some((number(x)?, number(y)?))
}

/// `.2`, `20%` or `13107f`, 65,536ths.
fn fraction(value: &str) -> Option<f64> {
    let value = value.trim();
    let share = if let Some(value) = value.strip_suffix('f') {
        value.parse::<f64>().ok()? / 65_536.0
    } else if let Some(value) = value.strip_suffix('%') {
        value.parse::<f64>().ok()? / 100.0
    } else {
        value.parse::<f64>().ok()?
    };
    share.is_finite().then(|| share.clamp(-1.0, 1.0))
}

/// What `<v:imagedata>` does to the colours of its picture, in DrawingML.
/// Word writes a washed-out picture as `gain="19661f" blacklevel="22938f"`.
fn picture_effects(image: &Element) -> String {
    let number = |name: &str| {
        let value = image.attribute(name)?.trim();
        let (value, unit) = match value.strip_suffix('f') {
            Some(value) => (value, 65_536.0),
            None => (value, 1.0),
        };
        value
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map(|value| value / unit)
    };
    let gain = number("gain").unwrap_or(1.0).max(0.0);
    let contrast = if gain > 1.0 {
        1.0 - 1.0 / gain
    } else {
        gain - 1.0
    };
    let bright = (number("blacklevel").unwrap_or(0.0) * 2.0).clamp(-1.0, 1.0);
    let mut effects = String::new();
    if image.attribute("bilevel").is_some_and(is_true) {
        effects.push_str(r#"<a:biLevel thresh="50000"/>"#);
    } else if image.attribute("grayscale").is_some_and(is_true) {
        effects.push_str("<a:grayscl/>");
    }
    if contrast != 0.0 || bright != 0.0 {
        let _ = write!(
            effects,
            r#"<a:lum bright="{:.0}" contrast="{:.0}"/>"#,
            bright * 100_000.0,
            contrast * 100_000.0
        );
    }
    effects
}

/// `#rrggbb`, `#rgb` or a name, with Word's palette index after it.
pub(super) fn color_value(value: &str) -> Option<String> {
    let value = value.split_whitespace().next()?;
    if let Some(hex) = value.strip_prefix('#') {
        return match hex.len() {
            6 if hex.is_ascii() => Some(hex.to_ascii_uppercase()),
            3 if hex.is_ascii() => Some(
                hex.chars()
                    .flat_map(|digit| [digit, digit])
                    .collect::<String>()
                    .to_ascii_uppercase(),
            ),
            _ => None,
        };
    }
    Some(
        match value.to_ascii_lowercase().as_str() {
            "black" | "windowtext" => "000000",
            "white" | "window" => "FFFFFF",
            "red" => "FF0000",
            "lime" => "00FF00",
            "green" => "008000",
            "blue" => "0000FF",
            "navy" => "000080",
            "yellow" => "FFFF00",
            "olive" => "808000",
            "aqua" | "cyan" => "00FFFF",
            "teal" => "008080",
            "fuchsia" | "magenta" => "FF00FF",
            "purple" => "800080",
            "maroon" => "800000",
            "silver" => "C0C0C0",
            "gray" | "grey" => "808080",
            "orange" => "FFA500",
            _ => return None,
        }
        .into(),
    )
}

fn fill(shape: &Element, color: Option<&str>) -> String {
    let element = shape.child("fill");
    let alpha = element
        .and_then(|fill| fill.attribute("opacity"))
        .and_then(fraction)
        .filter(|opacity| *opacity < 1.0)
        .map_or_else(String::new, |opacity| {
            format!(r#"<a:alpha val="{:.0}"/>"#, opacity * 100_000.0)
        });
    let color = element
        .and_then(|fill| fill.attribute("color"))
        .or(color)
        .and_then(color_value)
        .unwrap_or_else(|| "FFFFFF".into());
    let paint = |color: &str| format!(r#"<a:srgbClr val="{color}">{alpha}</a:srgbClr>"#);
    if let Some(fill) = element
        && fill
            .attribute("type")
            .is_some_and(|kind| kind.starts_with("gradient"))
        && let Some(second) = fill.attribute("color2").and_then(color_value)
    {
        // VML turns its gradient anticlockwise from bottom to top.
        let angle = fill.number("angle").unwrap_or(0.0);
        let towards = (270.0 - angle).rem_euclid(360.0) * 60_000.0;
        return format!(
            r#"<a:gradFill><a:gsLst><a:gs pos="0">{}</a:gs><a:gs pos="100000">{}</a:gs></a:gsLst><a:lin ang="{towards:.0}"/></a:gradFill>"#,
            paint(&color),
            paint(&second),
        );
    }
    if let Some(fill) = element
        && let Some(kind @ ("frame" | "tile")) = fill.attribute("type")
        && let Some(id) = fill
            .attribute("r:id")
            .or_else(|| fill.attribute("relid"))
            .or_else(|| fill.attribute("id"))
    {
        let id = escape(id);
        let seen = element
            .and_then(|fill| fill.attribute("opacity"))
            .and_then(fraction)
            .filter(|opacity| *opacity < 1.0)
            .map_or_else(String::new, |opacity| {
                format!(r#"<a:alphaModFix amt="{:.0}"/>"#, opacity * 100_000.0)
            });
        let way = if kind == "tile" {
            "<a:tile/>"
        } else {
            "<a:stretch><a:fillRect/></a:stretch>"
        };
        return format!(r#"<a:blipFill><a:blip r:embed="{id}">{seen}</a:blip>{way}</a:blipFill>"#);
    }
    format!("<a:solidFill>{}</a:solidFill>", paint(&color))
}

fn shadow(shape: &Element) -> String {
    let Some(shadow) = shape
        .child("shadow")
        .filter(|shadow| shadow.attribute("on").is_some_and(is_true))
    else {
        return String::new();
    };
    let offset = shadow.attribute("offset").and_then(|offset| {
        let (x, y) = offset.split_once(',')?;
        Some((length(x.trim(), 0.0)?, length(y.trim(), 0.0)?))
    });
    let (x, y) = offset.unwrap_or((2.0, 2.0));
    let color = shadow
        .attribute("color")
        .and_then(color_value)
        .unwrap_or_else(|| "808080".into());
    format!(
        r#"<a:effectLst><a:outerShdw dist="{:.0}" dir="{:.0}"><a:srgbClr val="{color}"/></a:outerShdw></a:effectLst>"#,
        x.hypot(y) * EMU_PER_POINT,
        y.atan2(x).to_degrees().rem_euclid(360.0) * 60_000.0,
    )
}

/// The place of the shape's text box, or the words of a WordArt.
fn write_text(shape: &Element, style: &Style<'_>, place: &Place, unit: f64, xml: &mut String) {
    if let Some(words) = shape
        .find("textpath")
        .and_then(|path| Some((path, path.attribute("string")?)))
        .filter(|(_, words)| !words.trim().is_empty())
    {
        // Inside a group the shape's size is in units not known here.
        if unit <= 1.0 {
            return;
        }
        let (path, words) = words;
        let font = Style::of(path)
            .get("font-family")
            .map(|name| name.trim_matches(['"', '\'']).to_owned())
            .unwrap_or_default();
        let wide: f64 = words
            .chars()
            .map(crate::ooxml::text_advance_factor)
            .sum::<f64>()
            .max(0.5);
        let size = (place.height * 0.9)
            .min(place.width / wide)
            .clamp(1.0, 1_000.0);
        let color = shape
            .attribute("fillcolor")
            .and_then(color_value)
            .unwrap_or_else(|| "000000".into());
        let alpha = shape
            .child("fill")
            .and_then(|fill| fill.attribute("opacity"))
            .and_then(fraction)
            .unwrap_or(1.0);
        let _ = write!(
            xml,
            r#"<p:txBody><a:bodyPr wrap="none" anchor="ctr" lIns="0" tIns="0" rIns="0" bIns="0"/><a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="{:.0}"><a:solidFill><a:srgbClr val="{color}"><a:alpha val="{:.0}"/></a:srgbClr></a:solidFill><a:latin typeface="{font}"/><a:ea typeface="{font}"/></a:rPr><a:t>{}</a:t></a:r></a:p></p:txBody>"#,
            size * 100.0,
            alpha * 100_000.0,
            escape(words),
            font = escape(&font),
        );
        return;
    }
    let Some(text) = shape.child("textbox") else {
        return;
    };
    let Some(index) = text
        .find(crate::ooxml::pptx::embedded::TEXT_BOX_ELEMENT)
        .and_then(|place| place.attribute("n"))
    else {
        return;
    };
    let mut insets = [7.2, 3.6, 7.2, 3.6];
    if let Some(given) = text.attribute("inset") {
        for (inset, value) in insets.iter_mut().zip(given.split(',')) {
            if let Some(value) = length(value.trim(), 0.0) {
                *inset = value.max(0.0);
            }
        }
    }
    let anchor = match style.get("v-text-anchor").unwrap_or_default() {
        anchor if anchor.starts_with("middle") => "ctr",
        anchor if anchor.starts_with("bottom") => "b",
        _ => "t",
    };
    let flow = Style::of(text);
    let vertical = match (
        flow.get("layout-flow").unwrap_or_default(),
        flow.get("mso-layout-flow-alt").unwrap_or_default(),
    ) {
        (_, "bottom-to-top") => "vert270",
        ("vertical-ideographic", _) => "eaVert",
        ("vertical", _) => "vert",
        _ => "horz",
    };
    let wrap = match style.get("mso-wrap-style") {
        Some("none") => "none",
        _ => "square",
    };
    let fit = match flow.get("mso-fit-shape-to-text") {
        Some("t" | "true") => "<a:spAutoFit/>",
        _ => "",
    };
    let _ = write!(
        xml,
        r#"<{} n="{index}"/><p:bodyPr anchor="{anchor}" vert="{vertical}" wrap="{wrap}" lIns="{:.0}" tIns="{:.0}" rIns="{:.0}" bIns="{:.0}">{fit}</p:bodyPr>"#,
        crate::ooxml::pptx::embedded::TEXT_BOX_ELEMENT,
        insets[0] * EMU_PER_POINT,
        insets[1] * EMU_PER_POINT,
        insets[2] * EMU_PER_POINT,
        insets[3] * EMU_PER_POINT,
    );
}

fn anchor(shape: &Element, style: &Style<'_>, place: &Place) -> Anchor {
    let wrap = shape.child("wrap");
    let relative = |side: &str, wrap_side: &str, text: &str| {
        let name = style
            .get(&format!("mso-position-{side}-relative"))
            .or_else(|| wrap.and_then(|wrap| wrap.attribute(wrap_side)))
            .unwrap_or("text");
        match name {
            "page" => "page",
            "margin" => "margin",
            _ => text,
        }
        .to_owned()
    };
    let align = |side: &str| {
        style
            .get(&format!("mso-position-{side}"))
            .filter(|align| *align != "absolute")
            .map(str::to_owned)
    };
    let distance = |side: &str, default: f64| {
        style
            .length(&format!("mso-wrap-distance-{side}"), 0.0)
            .unwrap_or(default)
            .max(0.0)
    };
    let level = style
        .get("z-index")
        .and_then(|value| value.parse::<f64>().ok())
        .unwrap_or(0.0) as i64;
    let wraps = matches!(
        wrap.and_then(|wrap| wrap.attribute("type")),
        Some("square" | "tight" | "through" | "topAndBottom")
    );
    Anchor {
        outline: Vec::new(),
        after: (0, 0),
        horizontal: Position {
            relative: relative("horizontal", "anchorx", "column"),
            offset: place.x,
            align: align("horizontal"),
            share: None,
        },
        vertical: Position {
            relative: relative("vertical", "anchory", "paragraph"),
            offset: place.y,
            align: align("vertical"),
            share: None,
        },
        // What the text goes round is never behind it.
        behind: level < 0 && !wraps,
        // Where DrawingML says that it is, this counts from the other end.
        level: if level < 0 && wraps {
            level + 503_316_480
        } else {
            level
        },
        wrap: match wrap.and_then(|wrap| wrap.attribute("type")) {
            Some("square" | "tight" | "through") => Wrap::Square(Side::Both),
            Some("topAndBottom") => Wrap::TopAndBottom,
            _ => Wrap::None,
        },
        distance: [
            distance("top", 0.0),
            distance("left", 9.0),
            distance("bottom", 0.0),
            distance("right", 9.0),
        ],
    }
}

fn point_list(points: &str) -> Vec<(f64, f64)> {
    let numbers: Vec<f64> = points
        .split([',', ' '])
        .filter(|value| !value.is_empty())
        .filter_map(|value| length(value, 0.0))
        .collect();
    numbers
        .chunks_exact(2)
        .map(|pair| (pair[0], pair[1]))
        .collect()
}

fn polyline(points: &str, place: &Place) -> String {
    let mut steps = String::new();
    for (index, (x, y)) in point_list(points).into_iter().enumerate() {
        let name = if index == 0 { "moveTo" } else { "lnTo" };
        let _ = write!(
            steps,
            r#"<a:{name}><a:pt x="{:.0}" y="{:.0}"/></a:{name}>"#,
            (x - place.x) * 100.0,
            (y - place.y) * 100.0
        );
    }
    format!(
        r#"<a:custGeom><a:pathLst><a:path w="{:.0}" h="{:.0}" fill="none">{steps}</a:path></a:pathLst></a:custGeom>"#,
        (place.width * 100.0).max(1.0),
        (place.height * 100.0).max(1.0)
    )
}

/// The outline of a drawn shape: `m`, `l`, `c` and their relative kinds,
/// quarter ellipses, `x` and `e`. Other commands end the outline.
fn custom_path(path: &str, origin: (f64, f64), size: (f64, f64)) -> Option<String> {
    let mut steps = String::new();
    let mut current = (0.0, 0.0);
    let point =
        |(x, y): (f64, f64)| format!(r#"<a:pt x="{:.0}" y="{:.0}"/>"#, x - origin.0, y - origin.1);
    let mut rest = path;
    let mut drawn = false;
    while !rest.is_empty() {
        let letters = rest
            .find(|character: char| !character.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let (command, after) = rest.split_at(letters);
        let end = after
            .find(|character: char| character.is_ascii_alphabetic())
            .unwrap_or(after.len());
        let (arguments, next) = after.split_at(end);
        rest = next;
        if command.is_empty() && arguments.is_empty() {
            break;
        }
        let numbers = numbers(arguments);
        // `x`, `e`, `nf` and `ns` take no numbers, and may run into the next
        // command: `xe`, `xem`.
        let mut command = command;
        loop {
            if let Some(after) = command.strip_prefix('x') {
                if drawn {
                    steps.push_str("<a:close/>");
                }
                command = after;
            } else if let Some(after) = command
                .strip_prefix('e')
                .or_else(|| command.strip_prefix("nf"))
                .or_else(|| command.strip_prefix("ns"))
            {
                command = after;
            } else {
                break;
            }
        }
        let pairs = || {
            numbers
                .chunks(2)
                .map(|pair| (pair[0], pair.get(1).copied().unwrap_or(0.0)))
        };
        match command {
            "" => {}
            "m" | "t" => {
                let (x, y) = pairs().next().unwrap_or((0.0, 0.0));
                current = if command == "t" {
                    (current.0 + x, current.1 + y)
                } else {
                    (x, y)
                };
                let _ = write!(steps, "<a:moveTo>{}</a:moveTo>", point(current));
            }
            "l" | "r" => {
                for (x, y) in pairs() {
                    current = if command == "r" {
                        (current.0 + x, current.1 + y)
                    } else {
                        (x, y)
                    };
                    drawn = true;
                    let _ = write!(steps, "<a:lnTo>{}</a:lnTo>", point(current));
                }
            }
            "c" | "v" => {
                let points: Vec<_> = pairs().collect();
                for curve in points.chunks_exact(3) {
                    let start = if command == "v" { current } else { (0.0, 0.0) };
                    let place = |(x, y): (f64, f64)| (start.0 + x, start.1 + y);
                    let _ = write!(
                        steps,
                        "<a:cubicBezTo>{}{}{}</a:cubicBezTo>",
                        point(place(curve[0])),
                        point(place(curve[1])),
                        point(place(curve[2]))
                    );
                    current = place(curve[2]);
                    drawn = true;
                }
            }
            "qx" | "qy" => {
                const ROUND: f64 = 0.552_284_75;
                let mut sideways = command == "qx";
                for end in pairs() {
                    let (dx, dy) = (end.0 - current.0, end.1 - current.1);
                    let (first, second) = if sideways {
                        (
                            (current.0 + dx * ROUND, current.1),
                            (end.0, end.1 - dy * ROUND),
                        )
                    } else {
                        (
                            (current.0, current.1 + dy * ROUND),
                            (end.0 - dx * ROUND, end.1),
                        )
                    };
                    let _ = write!(
                        steps,
                        "<a:cubicBezTo>{}{}{}</a:cubicBezTo>",
                        point(first),
                        point(second),
                        point(end)
                    );
                    current = end;
                    drawn = true;
                    sideways = !sideways;
                }
            }
            _ => return None,
        }
        if steps.len() > 1 << 20 {
            return None;
        }
    }
    drawn.then(|| {
        format!(
            r#"<a:custGeom><a:pathLst><a:path w="{:.0}" h="{:.0}">{steps}</a:path></a:pathLst></a:custGeom>"#,
            size.0.max(1.0),
            size.1.max(1.0)
        )
    })
}

/// Numbers with commas between them, where nothing stands for 0.
fn numbers(arguments: &str) -> Vec<f64> {
    let arguments = arguments.trim();
    if arguments.is_empty() {
        return Vec::new();
    }
    arguments
        .split(',')
        .flat_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                vec![0.0]
            } else {
                part.split_whitespace()
                    .map(|value| value.parse::<f64>().unwrap_or(0.0))
                    .collect()
            }
        })
        .collect()
}

fn escape(value: &str) -> String {
    quick_xml::escape::escape(value).into_owned()
}
