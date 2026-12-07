//! DrawingML fragments shared by the editable PPTX and DOCX writers.

use super::EMU_PER_POINT;
use super::scene::{Bounds, LineCap, LineJoin, Paint, Rgba, Segment, Stroke, escape_text};

/// Where a scene's page points land in the target, in EMU.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

impl Placement {
    pub(crate) fn x(&self, points: f64) -> i64 {
        emu(self.offset_x + points * self.scale * EMU_PER_POINT)
    }

    pub(crate) fn y(&self, points: f64) -> i64 {
        emu(self.offset_y + points * self.scale * EMU_PER_POINT)
    }

    pub(crate) fn length(&self, points: f64) -> i64 {
        emu(points * self.scale * EMU_PER_POINT).max(0)
    }

    /// The box's offset and extent, at least one EMU wide and high.
    pub(crate) fn rect(&self, bounds: &Bounds) -> (i64, i64, i64, i64) {
        let x = self.x(bounds.x0);
        let y = self.y(bounds.y0);
        let cx = (self.x(bounds.x1) - x).max(1);
        let cy = (self.y(bounds.y1) - y).max(1);
        (x, y, cx, cy)
    }
}

/// EMU, kept inside the coordinate range DrawingML allows.
pub(crate) fn emu(value: f64) -> i64 {
    if value.is_finite() {
        value
            .round()
            .clamp(-27_273_042_316_900.0, 27_273_042_316_900.0) as i64
    } else {
        0
    }
}

/// A DrawingML angle: 60000ths of a degree, in `[0, 360°)`.
pub(crate) fn angle(degrees: f64) -> i64 {
    let value = (degrees.rem_euclid(360.0) * 60_000.0).round() as i64;
    if value >= 21_600_000 { 0 } else { value }
}

pub(crate) fn color(color: &Rgba) -> String {
    let alpha = (color.a * 100_000.0).round() as i64;
    if alpha >= 100_000 {
        format!(r#"<a:srgbClr val="{}"/>"#, color.hex())
    } else {
        format!(
            r#"<a:srgbClr val="{}"><a:alpha val="{}"/></a:srgbClr>"#,
            color.hex(),
            alpha.max(0)
        )
    }
}

pub(crate) fn fill(paint: Option<&Paint>) -> String {
    match paint {
        None => "<a:noFill/>".into(),
        Some(Paint::Solid(value)) => format!("<a:solidFill>{}</a:solidFill>", color(value)),
        Some(Paint::Gradient(gradient)) => {
            let stops = gradient
                .stops
                .iter()
                .map(|(offset, value)| {
                    format!(
                        r#"<a:gs pos="{}">{}</a:gs>"#,
                        (offset * 100_000.0).round() as i64,
                        color(value)
                    )
                })
                .collect::<String>();
            let shade = if gradient.radial {
                r#"<a:path path="circle"><a:fillToRect l="50000" t="50000" r="50000" b="50000"/></a:path>"#.to_owned()
            } else {
                format!(r#"<a:lin ang="{}" scaled="0"/>"#, angle(gradient.angle))
            };
            format!(
                r#"<a:gradFill rotWithShape="1"><a:gsLst>{stops}</a:gsLst>{shade}</a:gradFill>"#
            )
        }
    }
}

pub(crate) fn line(stroke: Option<&Stroke>, placement: &Placement) -> String {
    let Some(stroke) = stroke else {
        return "<a:ln><a:noFill/></a:ln>".into();
    };
    let width = placement.length(stroke.width).max(1);
    let cap = match stroke.cap {
        LineCap::Butt => "flat",
        LineCap::Round => "rnd",
        LineCap::Square => "sq",
    };
    let paint = Paint::Solid(stroke.paint.representative());
    let dash = if stroke.dash.is_empty() || stroke.width <= 0.0 {
        String::new()
    } else {
        let percent = |value: f64| {
            ((value / stroke.width) * 100_000.0)
                .round()
                .clamp(1.0, 2_147_483_647.0) as i64
        };
        let pairs = stroke
            .dash
            .chunks(2)
            .map(|pair| {
                format!(
                    r#"<a:ds d="{}" sp="{}"/>"#,
                    percent(pair[0]),
                    percent(*pair.get(1).unwrap_or(&pair[0]))
                )
            })
            .collect::<String>();
        format!("<a:custDash>{pairs}</a:custDash>")
    };
    let join = match stroke.join {
        LineJoin::Round => "<a:round/>",
        LineJoin::Bevel => "<a:bevel/>",
        LineJoin::Miter => r#"<a:miter lim="800000"/>"#,
    };
    let head = if stroke.arrow_start {
        r#"<a:headEnd type="triangle"/>"#
    } else {
        ""
    };
    let tail = if stroke.arrow_end {
        r#"<a:tailEnd type="triangle"/>"#
    } else {
        ""
    };
    format!(
        r#"<a:ln w="{width}" cap="{cap}">{}{dash}{join}{head}{tail}</a:ln>"#,
        fill(Some(&paint))
    )
}

/// A custom geometry tracing `segments` inside the shape's own box.
pub(crate) fn custom_geometry(
    segments: &[Segment],
    bounds: &Bounds,
    placement: &Placement,
    filled: bool,
) -> String {
    let (x, y, cx, cy) = placement.rect(bounds);
    let point = |point: &super::scene::Point| {
        format!(
            r#"<a:pt x="{}" y="{}"/>"#,
            (placement.x(point.x) - x).clamp(0, cx),
            (placement.y(point.y) - y).clamp(0, cy)
        )
    };
    let mut path = String::new();
    for segment in segments {
        match segment {
            Segment::Move(target) => {
                path.push_str(&format!("<a:moveTo>{}</a:moveTo>", point(target)));
            }
            Segment::Line(target) => {
                path.push_str(&format!("<a:lnTo>{}</a:lnTo>", point(target)));
            }
            Segment::Cubic(first, second, end) => path.push_str(&format!(
                "<a:cubicBezTo>{}{}{}</a:cubicBezTo>",
                point(first),
                point(second),
                point(end)
            )),
            Segment::Close => path.push_str("<a:close/>"),
        }
    }
    let fill_mode = if filled { "" } else { r#" fill="none""# };
    format!(
        r#"<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="r" b="b"/><a:pathLst><a:path w="{cx}" h="{cy}"{fill_mode}>{path}</a:path></a:pathLst></a:custGeom>"#
    )
}

/// The run properties and text of one text run.
pub(crate) fn text_run(run: &super::scene::TextRun, scale: f64) -> String {
    let size = ((run.size * scale) * 100.0).round().clamp(100.0, 400_000.0) as i64;
    let mut attributes = format!(r#" lang="en-US" sz="{size}""#);
    if run.bold {
        attributes.push_str(r#" b="1""#);
    }
    if run.italic {
        attributes.push_str(r#" i="1""#);
    }
    if run.underline {
        attributes.push_str(r#" u="sng""#);
    }
    if run.strike {
        attributes.push_str(r#" strike="sngStrike""#);
    }
    match run.shift {
        super::scene::Shift::Super => attributes.push_str(r#" baseline="30000""#),
        super::scene::Shift::Sub => attributes.push_str(r#" baseline="-25000""#),
        super::scene::Shift::Baseline => {}
    }
    let face = super::scene::escape_attribute(&run.family);
    format!(
        r#"<a:r><a:rPr{attributes} dirty="0"><a:solidFill>{}</a:solidFill><a:latin typeface="{face}"/><a:ea typeface="{face}"/><a:cs typeface="{face}"/></a:rPr><a:t>{}</a:t></a:r>"#,
        color(&run.color),
        escape_text(&run.text)
    )
}
