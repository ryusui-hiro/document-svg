//! Pictures: the ones shapes carry in `image=`, and those in html labels.
//! Only embedded data is drawn; nothing is fetched.
//!
//! Where a shape's picture goes and how `clipPath` is read follow the source of
//! mxGraph and draw.io (Apache-2.0) closely. See `THIRD_PARTY_NOTICES.md`.

use super::*;

/// The size mxSwimlane draws its picture at, whatever the style says.
const SWIMLANE_PICTURE: f64 = 16.0;

/// Draws the picture a shape carries. draw.io shows one on an image shape,
/// where it fills the box, on the plain box that is its default shape, and in
/// a corner of a swimlane; other shapes ignore `image`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_image(
    cell: &Cell,
    rect: Rect,
    name: &str,
    transform: Matrix,
    nodes: &mut Vec<Node>,
    warnings: &mut Vec<String>,
    clips: &mut Vec<ClipPath>,
) {
    let style = &cell.style;
    let Some(source) = style.get("image").filter(|source| !source.is_empty()) else {
        return;
    };
    let mut area = match name {
        "image" => rect,
        "swimlane" => Rect {
            x: if style.get("horizontal") == Some("0") {
                rect.x
            } else {
                rect.right() - SWIMLANE_PICTURE
            },
            width: SWIMLANE_PICTURE,
            height: SWIMLANE_PICTURE,
            ..rect
        },
        "rectangle" | "text" if matches!(style.get("shape"), None | Some("label")) => {
            let width = style.number("imagewidth", 24.0);
            let height = style.number("imageheight", 24.0);
            // mxLabel keeps its picture 5 px and the spacing off the sides.
            let inset = style.number("spacing", 0.0) + 5.0;
            Rect {
                x: match style.get("imagealign") {
                    Some("center") => rect.center().0 - width / 2.0,
                    Some("right") => rect.right() - width - inset,
                    _ => rect.x + inset,
                },
                y: match style.get("imageverticalalign") {
                    Some("top") => rect.y + inset,
                    Some("bottom") => rect.bottom() - height - inset,
                    _ => rect.center().1 - height / 2.0,
                },
                width,
                height,
            }
        }
        _ => return,
    };
    let href = match image_href(source) {
        Ok(href) => href,
        Err(reason) => {
            if !warnings.contains(&reason) {
                warnings.push(reason);
            }
            return;
        }
    };
    let clip_id = match style.get("clippath").map(|value| crop(value, area)) {
        None | Some(Crop::Whole) => None,
        Some(Crop::Nothing) => return,
        Some(Crop::Part(whole, d)) => {
            area = whole;
            let id = unique_clip_id(clips, &format!("drawio-{}-image-clip", safe_id(&cell.id)));
            clips.push(ClipPath {
                id: id.clone(),
                d,
                transform,
                fill_rule: "nonzero".into(),
                parent_id: None,
                additional_paths: Vec::new(),
            });
            Some(id)
        }
    };
    if name == "image" && style.number("imageaspect", 1.0) == 1.0 {
        // The picture keeps its proportions in the middle of the box.
        if let Some(ratio) = PictureSize::of(&href).frame {
            area = fitted(ratio, area);
        }
    }
    if area.width <= 0.0 || area.height <= 0.0 {
        return;
    }
    nodes.push(Node::Image {
        id: format!("drawio-{}-image", cell.id),
        href,
        x: area.x,
        y: area.y,
        width: area.width,
        height: area.height,
        transform,
        opacity: (style.number("opacity", 100.0) / 100.0).clamp(0.0, 1.0),
        clip_id,
        meta: SourceMeta {
            kind: "drawio-image".into(),
            source_id: cell.id.clone(),
            ..SourceMeta::default()
        },
    });
}

/// The picture behind a page and where it lies, from the JSON the model's
/// `backgroundImage` holds.
pub(super) fn background_picture(declared: &str) -> std::result::Result<(String, Rect), String> {
    let unread = || "drawio background image could not be read; it is left out".to_owned();
    let value: serde_json::Value = serde_json::from_str(declared).map_err(|_| unread())?;
    let source = value["src"].as_str().ok_or_else(unread)?;
    let href = image_href(source).map_err(|_| {
        "drawio background image is not an embedded picture that can be drawn (a URL or another page, for example); it is left out"
            .to_owned()
    })?;
    let side = |name: &str| {
        let value = &value[name];
        value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())
            .map(bounded)
    };
    let own = PictureSize::of(&href);
    let width = side("width").or(own.width);
    let height = side("height").or(own.height);
    match (width, height) {
        (Some(width), Some(height)) if width > 0.0 && height > 0.0 => Ok((
            href,
            Rect {
                x: side("x").unwrap_or(0.0),
                y: side("y").unwrap_or(0.0),
                width,
                height,
            },
        )),
        _ => Err(unread()),
    }
}

/// The largest box with these proportions in the middle of `area`.
fn fitted(ratio: f64, area: Rect) -> Rect {
    let width = area.width.min(area.height * ratio);
    let height = width / ratio;
    Rect {
        x: area.center().0 - width / 2.0,
        y: area.center().1 - height / 2.0,
        width,
        height,
    }
}

/// What a `clipPath` leaves of a picture.
enum Crop {
    /// All of it: the shape is none that draw.io knows.
    Whole,
    /// Nothing to see.
    Nothing,
    /// The box of the whole picture, and the outline of the part that is kept.
    Part(Rect, String),
}

/// draw.io's `clipPath`, which crops a picture: `inset(20% 0% 0% 10% round 5%)`,
/// `circle(…)`, `ellipse(…)` or `polygon(…)`. The part that is kept fills
/// `area`.
fn crop(value: &str, area: Rect) -> Crop {
    let Some((kind, rest)) = value.trim().split_once('(') else {
        return Crop::Whole;
    };
    let parts: Vec<&str> = rest
        .split(')')
        .next()
        .unwrap_or_default()
        .split([' ', ','])
        .filter(|part| !part.is_empty())
        .collect();
    // draw.io reads the last value again for each one that is missing.
    let part = |index: usize| -> f64 {
        match parts.get(index).or(parts.last()).copied().unwrap_or("") {
            "center" => 0.5,
            "top" | "left" => 0.0,
            length => length
                .trim_end_matches(|character: char| !character.is_ascii_digit())
                .parse::<f64>()
                .map_or(1.0, |percent| (percent / 100.0).clamp(0.0, 1.0)),
        }
    };
    let around = |x: f64, y: f64, rx: f64, ry: f64| Rect {
        x: x - rx,
        y: y - ry,
        width: 2.0 * rx,
        height: 2.0 * ry,
    };
    let corners: Vec<(f64, f64)> = (0..parts.len().div_ceil(2))
        .map(|index| (part(2 * index), part(2 * index + 1)))
        .collect();
    let kept = match kind.trim() {
        "inset" => Rect {
            x: part(3),
            y: part(0),
            width: 1.0 - part(1) - part(3),
            height: 1.0 - part(0) - part(2),
        },
        "circle" => around(part(2), part(3), part(0), part(0)),
        "ellipse" => around(part(3), part(4), part(0), part(1)),
        "polygon" => {
            let low = |values: &dyn Fn(&(f64, f64)) -> f64| {
                corners.iter().map(values).fold(f64::INFINITY, f64::min)
            };
            let (x, y) = (low(&|corner| corner.0), low(&|corner| corner.1));
            Rect {
                x,
                y,
                width: -low(&|corner| -corner.0) - x,
                height: -low(&|corner| -corner.1) - y,
            }
        }
        _ => return Crop::Whole,
    };
    // Sides that cross leave nothing, as in `inset(60%)`.
    if !(kept.width > 0.001 && kept.height > 0.001) {
        return Crop::Nothing;
    }
    let (width, height) = (area.width / kept.width, area.height / kept.height);
    let whole = Rect {
        x: area.x - width * kept.x,
        y: area.y - height * kept.y,
        width,
        height,
    };
    let d = match kind.trim() {
        "inset" => {
            let round = if parts.get(4) == Some(&"round") {
                part(5)
            } else {
                0.0
            };
            oval_rect_path(area, round * width, round * height)
        }
        "polygon" => polygon_path(
            &corners
                .iter()
                .map(|(x, y)| (whole.x + x * width, whole.y + y * height))
                .collect::<Vec<_>>(),
        ),
        _ => ellipse_path(area),
    };
    Crop::Part(whole, d)
}

/// How large an embedded picture is, in pixels, as far as it says so.
#[derive(Clone, Copy, Debug, Default)]
struct PictureSize {
    width: Option<f64>,
    height: Option<f64>,
    /// Its width over its height.
    ratio: Option<f64>,
    /// The proportions it keeps in a box of others. An SVG without a
    /// `viewBox`, or with `preserveAspectRatio="none"`, fills any box.
    frame: Option<f64>,
}

impl PictureSize {
    fn of(href: &str) -> Self {
        Self::read(href).unwrap_or_default()
    }

    fn read(href: &str) -> Option<Self> {
        let (header, payload) = href.strip_prefix("data:")?.split_once(',')?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .ok()?;
        let data = std::io::Cursor::new(&bytes);
        let (width, height): (f64, f64) = match header.split(';').next()? {
            "image/svg+xml" => return Self::of_svg(&bytes),
            "image/gif" => {
                let decoder = gif::DecodeOptions::new().read_info(data).ok()?;
                (decoder.width().into(), decoder.height().into())
            }
            "image/webp" => {
                let (width, height) = image_webp::WebPDecoder::new(data).ok()?.dimensions();
                (width.into(), height.into())
            }
            _ => {
                let reader = image::ImageReader::new(data).with_guessed_format().ok()?;
                let (width, height) = reader.into_dimensions().ok()?;
                (width.into(), height.into())
            }
        };
        let ratio = (width > 0.0 && height > 0.0).then_some(width / height);
        Some(Self {
            width: Some(width),
            height: Some(height),
            ratio,
            frame: ratio,
        })
    }

    fn of_svg(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader::from_reader(bytes);
        let mut buffer = Vec::new();
        loop {
            match reader.read_event_into(&mut buffer).ok()? {
                Event::Start(root) | Event::Empty(root) => {
                    let side = |name: &[u8]| {
                        attribute(&root, name)
                            .and_then(|value| crate::reverse::parse_svg_length(&value))
                            .map(|points| bounded(points / POINTS_PER_PIXEL))
                            .filter(|value| *value > 0.0)
                    };
                    let (width, height) = (side(b"width"), side(b"height"));
                    let view = attribute(&root, b"viewBox").and_then(|value| {
                        let values: Vec<f64> = value
                            .split(|character: char| {
                                character.is_ascii_whitespace() || character == ','
                            })
                            .filter_map(|part| part.parse().ok())
                            .collect();
                        match values[..] {
                            [_, _, width, height] if width > 0.0 && height > 0.0 => {
                                Some((bounded(width), bounded(height)))
                            }
                            _ => None,
                        }
                    });
                    let shape = view.map(|(width, height)| width / height);
                    let free = attribute(&root, b"preserveAspectRatio")
                        .is_some_and(|value| value.trim_start().starts_with("none"));
                    let sides = width.or(height).is_some();
                    return Some(Self {
                        width: width.or(view.filter(|_| !sides).map(|view| view.0)),
                        height: height.or(view.filter(|_| !sides).map(|view| view.1)),
                        ratio: width.zip(height).map(|(w, h)| w / h).or(shape),
                        frame: shape.filter(|_| !free),
                    });
                }
                Event::Eof => return None,
                _ => {}
            }
            buffer.clear();
        }
    }

    /// Its size when neither side is given, or one of them is.
    fn with(&self, width: Option<f64>, height: Option<f64>) -> Option<(f64, f64)> {
        let (width, height) = match (width, height) {
            (None, None) => (self.width, self.height),
            sides => sides,
        };
        match (width, height, self.ratio) {
            (Some(width), Some(height), _) => Some((width, height)),
            (Some(width), None, Some(ratio)) => Some((width, width / ratio)),
            (None, Some(height), Some(ratio)) => Some((height * ratio, height)),
            _ => None,
        }
    }
}

/// A width that may be a share of the room there is.
#[derive(Clone, Copy, Debug)]
enum PictureWidth {
    Pixels(f64),
    Percent(f64),
}

impl PictureWidth {
    fn read(value: &str, font_size: f64) -> Option<Self> {
        match value.trim().strip_suffix('%') {
            Some(percent) => percent.trim().parse().ok().map(Self::Percent),
            None => css_length(value, font_size).map(Self::Pixels),
        }
        .filter(|width| match width {
            Self::Pixels(value) | Self::Percent(value) => *value >= 0.0 && value.is_finite(),
        })
    }

    /// `None` for a share of a room that is not known.
    fn of(self, room: Option<f64>) -> Option<f64> {
        match self {
            Self::Pixels(pixels) => Some(bounded(pixels)),
            Self::Percent(percent) => Some(bounded(room? * percent / 100.0)),
        }
    }
}

/// A picture standing in a line of an html label.
#[derive(Clone, Debug)]
pub(super) struct LinePicture {
    /// The picture, unless it is one that is not drawn. Its place is kept.
    pub(super) href: Option<String>,
    pub(super) width: f64,
    pub(super) height: f64,
    /// Whether `vertical-align: middle` puts its middle, not its lower edge,
    /// on the line.
    centered: bool,
    own: PictureSize,
    /// The sides the tag asks for.
    asked: (Option<PictureWidth>, Option<f64>),
    most: Option<PictureWidth>,
}

impl LinePicture {
    /// The picture of an `<img>` tag, in text of the given size. `None` for
    /// one that takes no room.
    pub(super) fn read(attributes: &[(String, String)], font_size: f64) -> Option<Self> {
        let href = attribute_value(attributes, "src").and_then(|source| image_href(source).ok());
        // The older attributes count in pixels without saying so.
        let side = |name: &str| {
            css_property(attributes, name).or_else(|| {
                attribute_value(attributes, name).map(|value| {
                    let value = value.trim();
                    if value.ends_with(|last: char| last.is_ascii_digit()) {
                        format!("{value}px")
                    } else {
                        value.to_owned()
                    }
                })
            })
        };
        let width = side("width").and_then(|value| PictureWidth::read(&value, font_size));
        // A share of the height is one of nothing known, and does not count.
        let height = side("height")
            .and_then(|value| PictureWidth::read(&value, font_size))
            .and_then(|height| height.of(None));
        let mut picture = Self {
            own: href.as_deref().map(PictureSize::of).unwrap_or_default(),
            href,
            width: 0.0,
            height: 0.0,
            centered: css_property(attributes, "vertical-align").as_deref() == Some("middle"),
            asked: (width, height),
            most: css_property(attributes, "max-width")
                .and_then(|value| PictureWidth::read(&value, font_size)),
        };
        picture.fit(None);
        (picture.is_relative() || (picture.width > 0.0 && picture.height > 0.0)).then_some(picture)
    }

    /// Whether its size depends on the room there is.
    pub(super) fn is_relative(&self) -> bool {
        [self.asked.0, self.most]
            .iter()
            .any(|width| matches!(width, Some(PictureWidth::Percent(_))))
    }

    /// Sizes it for a room of this width, or as if it asked for no share of it.
    pub(super) fn fit(&mut self, room: Option<f64>) {
        let width = self.asked.0.and_then(|width| width.of(room));
        let mut size = self.own.with(width, self.asked.1).unwrap_or_default();
        if let Some(most) = self.most.and_then(|most| most.of(room))
            && size.0 > most
        {
            size = self
                .own
                .with(Some(most), self.asked.1)
                .unwrap_or((most, size.1));
        }
        (self.width, self.height) = (bounded(size.0), bounded(size.1));
    }

    /// Where in its box the picture itself is. Only an SVG keeps its
    /// proportions in a box of others.
    pub(super) fn area(&self, place: Rect) -> Rect {
        match self.own.frame {
            Some(ratio)
                if self
                    .href
                    .as_deref()
                    .is_some_and(|href| href.starts_with("data:image/svg+xml")) =>
            {
                fitted(ratio, place)
            }
            _ => place,
        }
    }

    /// How far it reaches above and below the line, in text of a given size.
    pub(super) fn reach(&self, font_size: f64) -> (f64, f64) {
        // CSS puts the middle half an x-height above the baseline.
        let below = if self.centered {
            self.height / 2.0 - font_size * 0.26
        } else {
            0.0
        };
        (self.height - below, below)
    }
}

/// Why pictures in an html label are not drawn, one reason for each that is
/// not.
pub(super) fn missing_label_pictures(label: &str) -> Vec<String> {
    let mut reasons = Vec::new();
    let mut rest = label;
    while let Some(index) = rest.find('<') {
        rest = &rest[index + 1..];
        if !rest
            .get(..3)
            .is_some_and(|name| name.eq_ignore_ascii_case("img"))
        {
            continue;
        }
        // Each tag is read once, and one that does not end is the last.
        let end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..end];
        rest = &rest[end..];
        if tag_name(tag) == "img"
            && let Some(source) = attribute_value(&html_attributes(tag), "src")
            && let Err(reason) = image_href(source)
        {
            reasons.push(reason);
        }
    }
    reasons
}

/// Normalise draw.io's `image=data:image/png,<base64>` into a data URI a
/// renderer accepts.
///
/// Only embedded data is used. A picture kept as a URL would have to be
/// fetched, which a local converter must not do. An embedded SVG is a second
/// document rather than pixels, so it has to pass the same checks that keep a
/// packaged SVG inert before it is copied into the output.
///
/// The reason comes back as the error, so the caller can say what was dropped.
pub(super) fn image_href(source: &str) -> std::result::Result<String, String> {
    let source = source.trim();
    let Some(rest) = source.strip_prefix("data:") else {
        return Err(
            "drawio image is a URL rather than embedded data; it is not fetched, and the shape is drawn without it"
                .to_owned(),
        );
    };
    let Some((header, payload)) = rest.split_once(',') else {
        return Err(
            "drawio image data URI has no payload; the shape is drawn without it".to_owned(),
        );
    };
    let mime = match header.strip_suffix(";base64").unwrap_or(header) {
        "image/png" => "image/png",
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/svg+xml" => "image/svg+xml",
        other => {
            return Err(format!(
                "drawio image type {other} is not embedded; the shape is drawn without it"
            ));
        }
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Err("drawio image data URI is empty; the shape is drawn without it".to_owned());
    }
    if payload.len() > MAX_IMAGE_CHARS {
        return Err(format!(
            "drawio image is larger than {MAX_IMAGE_CHARS} encoded bytes; the shape is drawn without it"
        ));
    }
    // draw.io leaves the `;base64` marker off, so confirm the payload really is
    // base64 before promising a renderer that it is. An SVG may instead be
    // written out as percent-encoded markup, `data:image/svg+xml,%3Csvg…`.
    let markup = mime == "image/svg+xml"
        && !header.ends_with(";base64")
        && (payload.starts_with('<')
            || payload
                .get(..3)
                .is_some_and(|start| start.eq_ignore_ascii_case("%3c")));
    let decoded = if markup {
        percent_decode(payload)
            .map_err(|error| {
                format!("drawio embedded SVG markup could not be decoded ({error}); the shape is drawn without it")
            })?
            .into_bytes()
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|error| {
                format!(
                    "drawio image payload is not base64 ({error}); the shape is drawn without it"
                )
            })?
    };
    if mime == "image/svg+xml" {
        crate::reverse::validate_svg_document(&decoded, 1).map_err(|error| {
            format!(
                "drawio embedded SVG image was refused ({error}); the shape is drawn without it"
            )
        })?;
    }
    if markup {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&decoded);
        return Ok(format!("data:{mime};base64,{encoded}"));
    }
    Ok(format!("data:{mime};base64,{payload}"))
}
