//! Putting the protected foreground back on top of a generated picture.

use image::{Rgba, RgbaImage};
use serde::Serialize;

use super::{
    Fit, Manifest, ProtectedText, Source, UnresolvedFont, UnresolvedImage, check_size,
    clear_outside, concat, pixel_span, unresolved_fonts, unresolved_images,
};
use crate::{Error, Result};

/// How [`composite`] places the layout on the generated picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompositeOptions {
    /// How the condition frame sits on a generated picture of other
    /// proportions: letterboxed (`contain`), cropped (`cover`) or distorted
    /// (`stretch`). Required when the proportions differ; a picture of the
    /// frame's proportions is scaled to it.
    pub fit: Option<Fit>,
}

/// Where one protected element landed on the composite.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlacedElement {
    pub id: String,
    /// Its box on the composite: left, top, width, height, in pixels. May
    /// reach past the picture when the frame was cropped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox_pixels: Option<[f64; 4]>,
    /// Part of it lies outside the generated picture and was cut off.
    pub cropped: bool,
}

/// What [`composite`] did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CompositeReport {
    /// The composite's size: the generated picture's.
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
    /// [a, b, c, d, e, f] from condition-frame pixels to composite pixels.
    pub frame_to_image: [f64; 6],
    /// [a, b, c, d, e, f] from the SVG's user units to composite pixels.
    pub page_to_pixel: [f64; 6],
    /// Where the condition frame lands: left, top, width, height.
    pub frame_in_image: [f64; 4],
    pub protected: Vec<PlacedElement>,
    /// The texts the protected elements write, to compare with what the
    /// composite must say.
    pub texts: Vec<ProtectedText>,
    pub unresolved_fonts: Vec<UnresolvedFont>,
    pub unresolved_images: Vec<UnresolvedImage>,
    pub warnings: Vec<String>,
}

/// A composite picture and its report.
#[derive(Clone, Debug)]
pub struct Composite {
    /// Straight-alpha RGBA, the generated picture's size.
    pub image: RgbaImage,
    pub report: CompositeReport,
}

/// Draw the protected elements the manifest names from `svg`, at the
/// generated picture's resolution, and lay them over it.
///
/// `svg` must be the file the manifest was exported from (its SHA-256 is
/// checked). The elements are drawn again from the vector source rather
/// than resampled from the foreground picture, so text and logos stay
/// sharp at any size. A fully opaque protected pixel replaces the generated
/// one exactly; anti-aliased edges are blended over it.
pub fn composite(
    svg: &[u8],
    manifest: &Manifest,
    generated: &RgbaImage,
    options: &CompositeOptions,
) -> Result<Composite> {
    let foreground = manifest.foreground.as_ref().ok_or_else(|| {
        Error::InvalidInput(
            "the conditions protect nothing; export them with protected ids to composite".into(),
        )
    })?;
    let source = Source::open(svg)?;
    if source.sha256 != manifest.source.sha256 {
        return Err(Error::InvalidInput(
            "the SVG is not the one the conditions were exported from (its SHA-256 differs)".into(),
        ));
    }
    let ids: Vec<String> = foreground
        .elements
        .iter()
        .map(|element| element.id.clone())
        .collect();
    let protected = source.locate_all(&ids, "protect")?;
    let (frame_width, frame_height) = (manifest.frame.width, manifest.frame.height);
    check_size(frame_width, frame_height)?;
    let (width, height) = generated.dimensions();
    check_size(width, height)?;
    let (fw, fh) = (f64::from(frame_width), f64::from(frame_height));
    let (gw, gh) = (f64::from(width), f64::from(height));
    let same_shape = (fw * gh / fh - gw).abs() <= 1.0 && (fh * gw / fw - gh).abs() <= 1.0;
    let fit = match options.fit {
        Some(fit) => fit,
        None if same_shape => Fit::Stretch,
        None => {
            return Err(Error::InvalidInput(format!(
                "the generated picture is {width} x {height} but the conditions are {frame_width} x {frame_height}; choose a fit: contain (letterbox), cover (crop) or stretch"
            )));
        }
    };
    let frame_to_image = fit.place([0.0, 0.0, fw, fh], gw, gh);
    let page_to_pixel = concat(frame_to_image, manifest.page_to_pixel);
    let region = manifest.frame.region;
    let content = pixel_span(
        [region.x, region.y, region.width, region.height],
        page_to_pixel,
        width,
        height,
    );
    let (mut pixmap, drawn) = source.draw(&protected, width, height, page_to_pixel)?;
    clear_outside(&mut pixmap, content);

    let mut image = RgbaImage::new(width, height);
    for ((out, over), under) in image
        .pixels_mut()
        .zip(pixmap.data().chunks_exact(4))
        .zip(generated.pixels())
    {
        *out = over_pixel(over, under);
    }

    let map = |x: f64, y: f64| {
        let [a, b, c, d, e, f] = frame_to_image;
        (a * x + c * y + e, b * x + d * y + f)
    };
    let (fx, fy) = map(0.0, 0.0);
    let (fx1, fy1) = map(fw, fh);
    let frame_in_image = [fx, fy, fx1 - fx, fy1 - fy];
    let mut warnings = Vec::new();
    if !same_shape {
        match fit {
            Fit::Contain => warnings.push(format!(
                "the layout is letterboxed: it fills {:.0} x {:.0} of the {width} x {height} picture, which keeps the generated pixels around it",
                fx1 - fx,
                fy1 - fy
            )),
            Fit::Cover => warnings.push(format!(
                "the layout is cropped: it is scaled to {:.0} x {:.0} and cut to the {width} x {height} picture",
                fx1 - fx,
                fy1 - fy
            )),
            Fit::Stretch => warnings.push(format!(
                "the layout is stretched from {frame_width} x {frame_height} to {width} x {height}, distorting the protected elements"
            )),
        }
    }
    let mut placed = Vec::new();
    for element in &foreground.elements {
        let bbox = element.bbox_pixels.map(|[x, y, w, h]| {
            let (left, top) = map(f64::from(x), f64::from(y));
            let (right, bottom) = map(f64::from(x + w), f64::from(y + h));
            [left, top, right - left, bottom - top]
        });
        let cropped = bbox.is_some_and(|[x, y, w, h]| {
            x < -0.5 || y < -0.5 || x + w > gw + 0.5 || y + h > gh + 0.5
        });
        if cropped {
            warnings.push(format!(
                "protected {:?} reaches past the generated picture and is cut off",
                element.id
            ));
        }
        if bbox.is_none() {
            warnings.push(format!(
                "protected {:?} drew nothing in the conditions' frame",
                element.id
            ));
        }
        placed.push(PlacedElement {
            id: element.id.clone(),
            bbox_pixels: bbox,
            cropped,
        });
    }
    let fonts = unresolved_fonts(&drawn);
    let images = unresolved_images(&source, &protected, &drawn);
    if !fonts.is_empty() {
        warnings.push(format!(
            "{} protected text(s) were not drawn with the font they ask for; see unresolved_fonts",
            fonts.len()
        ));
    }
    if !images.is_empty() {
        warnings.push(format!(
            "{} protected picture(s) were not drawn; see unresolved_images",
            images.len()
        ));
    }
    Ok(Composite {
        image,
        report: CompositeReport {
            width,
            height,
            fit,
            frame_to_image,
            page_to_pixel,
            frame_in_image,
            protected: placed,
            texts: foreground.texts.clone(),
            unresolved_fonts: fonts,
            unresolved_images: images,
            warnings,
        },
    })
}

/// A premultiplied pixel over a straight-alpha one, as straight alpha.
fn over_pixel(over: &[u8], under: &Rgba<u8>) -> Rgba<u8> {
    let fa = u32::from(over[3]);
    if fa == 255 {
        return Rgba([over[0], over[1], over[2], 255]);
    }
    let ga = u32::from(under[3]);
    // Premultiplied by 255 * 255 to keep the arithmetic in integers.
    let rest = (255 - fa) * ga;
    let alpha = fa * 255 + rest;
    if alpha == 0 {
        return Rgba([0, 0, 0, 0]);
    }
    let channel = |index: usize| {
        let premultiplied = u32::from(over[index]) * 255 * 255 + u32::from(under[index]) * rest;
        ((premultiplied + alpha / 2) / alpha).min(255) as u8
    };
    Rgba([
        channel(0),
        channel(1),
        channel(2),
        ((alpha + 127) / 255).min(255) as u8,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_foreground_replaces_and_partial_blends() {
        let under = Rgba([0, 0, 255, 255]);
        assert_eq!(
            over_pixel(&[200, 10, 20, 255], &under),
            Rgba([200, 10, 20, 255])
        );
        assert_eq!(over_pixel(&[0, 0, 0, 0], &under), under);
        // Half-covered white over opaque blue.
        let half = over_pixel(&[128, 128, 128, 128], &under);
        assert_eq!(half[3], 255);
        assert!(
            half[0] == 128 && half[1] == 128 && half[2] == 255,
            "{half:?}"
        );
        assert_eq!(
            over_pixel(&[0, 0, 0, 0], &Rgba([9, 9, 9, 0])),
            Rgba([0, 0, 0, 0])
        );
    }
}
