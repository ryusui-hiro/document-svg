//! Condition pictures for image generation: masks, outlines and protected
//! foregrounds line up with the page at any size, and survive a composite.

use document_svg::condition::provider::{
    AdapterError, BinaryConvention, Channels, ConditionInput, ConditionKind, ConditionProvider,
    ProviderRequirements, StyleRequest, generate_candidates, prepare, validate,
};
use document_svg::condition::{
    CompositeOptions, ConditionOptions, ConditionSet, Fit, Interpolation, MANIFEST_VERSION,
    Manifest, PageRect, RectRegion, RegionKind, composite, export,
};
use image::{Rgba, RgbaImage};
use serde_json::Value;

const LAYOUT: &[u8] = include_bytes!("fixtures/condition/layout.svg");

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| id.to_string()).collect()
}

fn options(select: &[&str], width: u32, height: u32) -> ConditionOptions {
    ConditionOptions {
        select: ids(select),
        width,
        height,
        ..ConditionOptions::default()
    }
}

/// The pixel a user point falls in, by the manifest's matrix.
fn pixel(manifest: &Manifest, x: f64, y: f64) -> (u32, u32) {
    let [a, b, c, d, e, f] = manifest.page_to_pixel;
    (
        (a * x + c * y + e).floor() as u32,
        (b * x + d * y + f).floor() as u32,
    )
}

fn id_at(set: &ConditionSet, x: f64, y: f64) -> u8 {
    let (px, py) = pixel(&set.manifest, x, y);
    set.id_mask.get_pixel(px, py)[0]
}

fn value_of(set: &ConditionSet, id: &str) -> u8 {
    set.manifest
        .regions
        .iter()
        .find(|region| region.id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no region {id}"))
        .value
}

#[test]
fn product_heading_and_margin_become_three_regions() {
    let mut options = options(&["heading", "product"], 800, 600);
    options.regions = vec!["price-space=640,470,220,140".parse().unwrap()];
    let set = export(LAYOUT, &options, Some("layout.svg")).unwrap();
    let manifest = &set.manifest;
    assert_eq!(manifest.version, MANIFEST_VERSION);
    assert_eq!(manifest.source.view_box, Some([100.0, 50.0, 800.0, 600.0]));
    assert_eq!(manifest.page_to_pixel, [1.0, 0.0, 0.0, 1.0, -100.0, -50.0]);
    assert_eq!(manifest.pixel_to_page, [1.0, 0.0, 0.0, 1.0, 100.0, 50.0]);
    assert_eq!(manifest.frame.content_pixels, [0, 0, 800, 600]);
    let table: Vec<_> = manifest
        .regions
        .iter()
        .map(|region| (region.value, region.id.clone().unwrap(), region.kind))
        .collect();
    assert_eq!(
        table,
        [
            (1, "heading".into(), RegionKind::Element),
            (2, "product".into(), RegionKind::Element),
            (3, "price-space".into(), RegionKind::Rect),
        ]
    );
    // Each region where it is on the page.
    assert_eq!(id_at(&set, 150.0, 100.0), 1, "heading band");
    assert_eq!(id_at(&set, 500.0, 350.0), 2, "product centre");
    assert_eq!(id_at(&set, 850.0, 600.0), 3, "price space");
    // The backdrop, the badge, the frame and the logo were not selected.
    assert_eq!(id_at(&set, 120.0, 70.0), 0);
    assert_eq!(id_at(&set, 300.0, 450.0), 0);
    assert_eq!(id_at(&set, 130.0, 480.0), 0);
    assert_eq!(id_at(&set, 765.0, 85.0), 0);
    // The heading box is exactly where its rectangle is.
    let heading = &manifest.regions[0];
    let [x, y, w, h] = heading.bbox_pixels.unwrap();
    assert_eq!((x, y), (40, 40));
    assert!((320..=330).contains(&w) && h == 70, "{w} x {h}");
    // The binary mask is every region; the outline runs along their edges.
    for (mask, id) in set.mask.iter().zip(set.id_mask.iter()) {
        assert_eq!(*mask == 255, *id != 0);
        assert!(*mask == 0 || *mask == 255);
    }
    assert!(set.outline.iter().all(|value| *value == 0 || *value == 255));
    let (px, py) = pixel(manifest, 639.0, 540.0);
    assert_eq!(
        set.outline.get_pixel(px, py)[0],
        255,
        "left edge of the price space"
    );
    assert_eq!(set.outline.get_pixel(400, 300)[0], 0, "inside the product");
    assert!(
        manifest
            .notes
            .iter()
            .any(|note| note.contains("not semantic class labels"))
    );
    assert!(
        manifest
            .notes
            .iter()
            .any(|note| note.contains("not a guarantee"))
    );
}

#[test]
fn masks_and_foreground_agree_at_every_size_and_fit() {
    // Non-zero viewBox, rotation, nested transforms and a clip, drawn at
    // several sizes and proportions.
    let cases = [
        (800, 600, Fit::Contain),
        (400, 300, Fit::Contain),
        (1000, 500, Fit::Contain),
        (512, 512, Fit::Cover),
        (600, 600, Fit::Stretch),
        (1200, 900, Fit::Contain),
    ];
    for (width, height, fit) in cases {
        let mut options = options(&["product", "badge", "logo"], width, height);
        options.fit = fit;
        options.protect = ids(&["logo"]);
        let set = export(LAYOUT, &options, None).unwrap();
        let manifest = &set.manifest;
        let case = format!("{width} x {height} {fit:?}");
        let product = value_of(&set, "product");
        let badge = value_of(&set, "badge");
        // Inside the rotated, scaled rectangle and inside the clip circle.
        assert_eq!(id_at(&set, 500.0, 350.0), product, "{case}");
        assert_eq!(id_at(&set, 450.0, 436.6), product, "{case}: local (0, 100)");
        // Inside the rectangle but outside the clip: local (0, 115).
        assert_eq!(id_at(&set, 442.5, 449.6), 0, "{case}: clipped away");
        // A diamond: rotated 45 degrees, so a square's corner is outside.
        assert_eq!(id_at(&set, 350.0, 450.0), badge, "{case}");
        assert_eq!(
            id_at(&set, 345.0, 495.0),
            0,
            "{case}: corner of the unrotated square"
        );
        // The logo's mask box and its foreground box are the same pixels.
        let logo = manifest
            .regions
            .iter()
            .find(|region| region.id.as_deref() == Some("logo"))
            .unwrap();
        let foreground = manifest.foreground.as_ref().unwrap();
        let protected = foreground.elements[0].bbox_pixels.unwrap();
        let masked = logo.bbox_pixels.unwrap();
        for side in 0..4 {
            assert!(
                masked[side].abs_diff(protected[side]) <= 1,
                "{case}: mask {masked:?} foreground {protected:?}"
            );
        }
        // And both are where the matrix puts the logo: (760, 80) to (850, 140).
        let (left, top) = pixel(manifest, 760.0, 80.0);
        let (right, bottom) = pixel(manifest, 850.0, 140.0);
        if fit != Fit::Cover {
            assert!(
                protected[0].abs_diff(left) <= 1,
                "{case}: {protected:?} vs {left}"
            );
            assert!(
                protected[1].abs_diff(top) <= 1,
                "{case}: {protected:?} vs {top}"
            );
            assert!((protected[0] + protected[2]).abs_diff(right) <= 1, "{case}");
            assert!(
                (protected[1] + protected[3]).abs_diff(bottom) <= 1,
                "{case}"
            );
        }
        // Foreground pixels are the logo's colours where the logo is opaque.
        let fg = set.foreground.as_ref().unwrap();
        let (gx, gy) = pixel(manifest, 763.0, 83.0);
        if gx < width && gy < height {
            assert_eq!(*fg.get_pixel(gx, gy), Rgba([0, 170, 85, 255]), "{case}");
        }
        assert_eq!(
            fg.get_pixel(
                pixel(manifest, 500.0, 350.0).0,
                pixel(manifest, 500.0, 350.0).1
            )[3],
            0
        );
    }
}

#[test]
fn letterbox_bars_and_cropped_parts_stay_background() {
    // The whole page, cropped to the product and letterboxed into a wide frame.
    let options = ConditionOptions {
        width: 480,
        height: 240,
        crop: Some(PageRect::new(380.0, 230.0, 240.0, 240.0).unwrap()),
        ..ConditionOptions::default()
    };
    let set = export(LAYOUT, &options, None).unwrap();
    let manifest = &set.manifest;
    assert_eq!(manifest.regions.len(), 1);
    assert_eq!(manifest.regions[0].kind, RegionKind::Page);
    assert_eq!(manifest.page_to_pixel, [1.0, 0.0, 0.0, 1.0, -260.0, -230.0]);
    assert_eq!(manifest.frame.content_pixels, [120, 0, 240, 240]);
    // The backdrop is drawn inside the crop and nowhere else.
    assert_eq!(set.id_mask.get_pixel(240, 120)[0], 1);
    assert_eq!(set.id_mask.get_pixel(125, 5)[0], 1);
    assert_eq!(set.id_mask.get_pixel(5, 120)[0], 0, "left bar");
    assert_eq!(set.id_mask.get_pixel(475, 120)[0], 0, "right bar");

    // Padding widens what is drawn, in user units.
    let padded = ConditionOptions {
        width: 280,
        height: 280,
        select: ids(&["product"]),
        crop: Some(PageRect::new(380.0, 230.0, 240.0, 240.0).unwrap()),
        padding: 20.0,
        ..ConditionOptions::default()
    };
    let set = export(LAYOUT, &padded, None).unwrap();
    assert_eq!(
        set.manifest.frame.region,
        PageRect::new(360.0, 210.0, 280.0, 280.0).unwrap()
    );
    assert_eq!(
        set.manifest.page_to_pixel,
        [1.0, 0.0, 0.0, 1.0, -360.0, -210.0]
    );
    assert_eq!(set.id_mask.get_pixel(140, 140)[0], 1);
}

#[test]
fn transparent_parts_and_unselected_elements_are_not_in_the_masks() {
    let mut options = options(&["frame", "price-space"], 800, 600);
    options.regions = vec![RectRegion {
        name: "margin".into(),
        rect: PageRect::new(640.0, 470.0, 220.0, 140.0).unwrap(),
    }];
    let set = export(LAYOUT, &options, None).unwrap();
    let frame = value_of(&set, "frame");
    assert_eq!(id_at(&set, 130.0, 480.0), frame, "the frame's ring");
    assert_eq!(
        id_at(&set, 200.0, 540.0),
        0,
        "the frame's hole is transparent"
    );
    // A fully transparent element covers nothing; a rectangle region does.
    let space = set
        .manifest
        .regions
        .iter()
        .find(|region| region.id.as_deref() == Some("price-space"))
        .unwrap();
    assert_eq!(space.pixels, 0);
    assert!(
        set.manifest
            .warnings
            .iter()
            .any(|warning| warning.contains("\"price-space\" covers no pixel")),
        "{:?}",
        set.manifest.warnings
    );
    assert_eq!(id_at(&set, 700.0, 500.0), value_of(&set, "margin"));
    // Nothing else on the page is in the mask.
    let covered = set.mask.iter().filter(|value| **value == 255).count() as u64;
    let expected: u64 = set
        .manifest
        .regions
        .iter()
        .map(|region| region.visible_pixels)
        .sum();
    assert_eq!(covered, expected);
}

#[test]
fn selections_that_cannot_be_drawn_alone_are_refused() {
    let error = export(LAYOUT, &options(&["round"], 100, 100), None).unwrap_err();
    assert!(error.to_string().contains("draws nothing"), "{error}");
    let error = export(
        LAYOUT,
        &options(&["missing", "product-box"], 100, 100),
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("\"missing\""), "{error}");
    let mut twice = options(&["product"], 100, 100);
    twice.regions = vec!["product=0,0,10,10".parse().unwrap()];
    assert!(
        export(LAYOUT, &twice, None)
            .unwrap_err()
            .to_string()
            .contains("named twice")
    );
    assert!(export(LAYOUT, &options(&[], 0, 100), None).is_err());
    assert!(export(LAYOUT, &options(&[], 9000, 100), None).is_err());
}

#[test]
fn export_is_deterministic() {
    let mut options = options(&["heading", "product"], 320, 240);
    options.protect = ids(&["logo"]);
    let first = export(LAYOUT, &options, None).unwrap();
    let second = export(LAYOUT, &options, None).unwrap();
    assert_eq!(first.manifest, second.manifest);
    assert_eq!(first.id_mask, second.id_mask);
    assert_eq!(first.outline, second.outline);
    assert_eq!(first.foreground, second.foreground);
}

fn noise(width: u32, height: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let v = (x * 7 + y * 13) as u8;
        Rgba([v, v.wrapping_mul(3), 255 - v, 255])
    })
}

#[test]
fn protected_text_and_logo_survive_the_composite() {
    let options = ConditionOptions {
        select: ids(&["product"]),
        protect: ids(&["price", "logo"]),
        width: 800,
        height: 600,
        ..ConditionOptions::default()
    };
    let set = export(LAYOUT, &options, None).unwrap();
    let foreground = set.manifest.foreground.as_ref().unwrap();
    assert!(
        foreground
            .texts
            .iter()
            .any(|text| text.text == "¥1,980" && text.id.as_deref() == Some("price"))
    );
    let layer = set.foreground.as_ref().unwrap();

    // Same size: every opaque foreground pixel is kept exactly.
    let generated = noise(800, 600);
    let result = composite(
        LAYOUT,
        &set.manifest,
        &generated,
        &CompositeOptions::default(),
    )
    .unwrap();
    assert_eq!(result.report.fit, Fit::Stretch);
    let mut opaque = 0;
    for ((out, fg), under) in result
        .image
        .pixels()
        .zip(layer.pixels())
        .zip(generated.pixels())
    {
        if fg[3] == 255 {
            assert_eq!(out, fg);
            opaque += 1;
        } else if fg[3] == 0 {
            assert_eq!(out, under);
        }
    }
    assert!(opaque > 4000, "{opaque} opaque protected pixels");
    let text_drawn = foreground.unresolved_fonts.is_empty();
    if text_drawn {
        // The price is drawn where the layout puts it: around (660..820, 520..570).
        let [x, y, w, h] = foreground.elements[0].bbox_pixels.unwrap();
        assert!(
            (555..=565).contains(&x) && y >= 460 && y + h <= 525 && w > 100,
            "{x},{y},{w},{h}"
        );
    }
    assert_eq!(*result.image.get_pixel(665, 35), Rgba([0, 170, 85, 255]));
    assert_eq!(result.report.texts, foreground.texts);

    // Twice the size, same proportions: drawn again at that resolution.
    let big = composite(
        LAYOUT,
        &set.manifest,
        &noise(1600, 1200),
        &CompositeOptions::default(),
    )
    .unwrap();
    assert_eq!(*big.image.get_pixel(1330, 70), Rgba([0, 170, 85, 255]));
    assert_eq!(
        big.report.page_to_pixel,
        [2.0, 0.0, 0.0, 2.0, -200.0, -100.0]
    );

    // Other proportions need a fit.
    let wide = noise(1200, 600);
    let error = composite(LAYOUT, &set.manifest, &wide, &CompositeOptions::default()).unwrap_err();
    assert!(error.to_string().contains("choose a fit"), "{error}");
    let boxed = composite(
        LAYOUT,
        &set.manifest,
        &wide,
        &CompositeOptions {
            fit: Some(Fit::Contain),
        },
    )
    .unwrap();
    assert_eq!(boxed.report.frame_in_image, [200.0, 0.0, 800.0, 600.0]);
    assert_eq!(*boxed.image.get_pixel(865, 35), Rgba([0, 170, 85, 255]));
    assert_eq!(
        boxed.image.get_pixel(100, 300),
        wide.get_pixel(100, 300),
        "the bar keeps the generated pixels"
    );
    assert!(
        boxed
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("letterboxed"))
    );

    // Cropping cuts the logo at the top and says so.
    let short = noise(800, 400);
    let cropped = composite(
        LAYOUT,
        &set.manifest,
        &short,
        &CompositeOptions {
            fit: Some(Fit::Cover),
        },
    )
    .unwrap();
    let logo = cropped
        .report
        .protected
        .iter()
        .find(|element| element.id == "logo")
        .unwrap();
    assert!(logo.cropped, "{:?}", cropped.report);
    assert!(
        cropped
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("\"logo\""))
    );

    // Another SVG is refused.
    let other = String::from_utf8_lossy(LAYOUT).replace("#00aa55", "#00aa56");
    let error = composite(
        other.as_bytes(),
        &set.manifest,
        &generated,
        &CompositeOptions::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("SHA-256"), "{error}");
}

#[test]
fn unresolved_fonts_and_pictures_are_reported_not_hidden() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100">
      <text id="claim" x="10" y="40" font-family="No Such Font docsvg" font-size="20">Only 9.99</text>
      <image id="photo" href="photo.png" x="100" y="10" width="80" height="80"/>
      <rect id="box" x="10" y="60" width="50" height="30" fill="#123456"/>
    </svg>"##;
    let options = ConditionOptions {
        select: ids(&["box", "photo"]),
        protect: ids(&["claim", "photo", "box"]),
        width: 200,
        height: 100,
        ..ConditionOptions::default()
    };
    let set = export(svg, &options, None).unwrap();
    let foreground = set.manifest.foreground.as_ref().unwrap();
    assert_eq!(foreground.unresolved_fonts.len(), 1);
    assert_eq!(
        foreground.unresolved_fonts[0].element.as_deref(),
        Some("claim")
    );
    assert_eq!(
        foreground.unresolved_fonts[0].families,
        ["No Such Font docsvg"]
    );
    assert_eq!(foreground.unresolved_images.len(), 1);
    assert_eq!(
        foreground.unresolved_images[0].href.as_deref(),
        Some("photo.png")
    );
    assert!(
        set.manifest
            .warnings
            .iter()
            .any(|warning| warning.contains("photo.png"))
    );
    assert_eq!(foreground.texts[0].text, "Only 9.99");
    let result = composite(
        svg,
        &set.manifest,
        &noise(200, 100),
        &CompositeOptions::default(),
    )
    .unwrap();
    assert_eq!(result.report.unresolved_fonts, foreground.unresolved_fonts);
    assert_eq!(result.report.unresolved_images.len(), 1);
    assert_eq!(
        *result.image.get_pixel(30, 75),
        Rgba([0x12, 0x34, 0x56, 255])
    );
}

/// A style, its candidate index and each condition's kind, channels and first byte.
type Seen = (String, usize, Vec<(ConditionKind, Channels, u8)>);

/// A provider that paints each style a flat colour, at a size of its own.
struct FakeProvider {
    requirements: ProviderRequirements,
    size: (u32, u32),
    seen: Vec<Seen>,
    fail_on: Option<String>,
}

impl ConditionProvider for FakeProvider {
    fn name(&self) -> &str {
        "fake"
    }

    fn requirements(&self) -> ProviderRequirements {
        self.requirements.clone()
    }

    fn generate(&mut self, request: &StyleRequest<'_>) -> Result<RgbaImage, String> {
        if self.fail_on.as_deref() == Some(request.style) {
            return Err("quota exhausted".into());
        }
        let first = request
            .conditions
            .iter()
            .map(|input| (input.kind, input.channels, input.pixels[0]))
            .collect();
        self.seen
            .push((request.style.to_string(), request.candidate, first));
        let shade = (request.candidate as u8 + 1) * 60;
        Ok(RgbaImage::from_pixel(
            self.size.0,
            self.size.1,
            Rgba([shade, 0, 255 - shade, 255]),
        ))
    }
}

fn fake(requirements: ProviderRequirements, size: (u32, u32)) -> FakeProvider {
    FakeProvider {
        requirements,
        size,
        seen: Vec::new(),
        fail_on: None,
    }
}

#[test]
fn one_layout_gives_several_candidates_through_a_provider() {
    let options = ConditionOptions {
        select: ids(&["heading", "product"]),
        regions: vec!["price-space=640,470,220,140".parse().unwrap()],
        protect: ids(&["logo", "price"]),
        width: 800,
        height: 600,
        ..ConditionOptions::default()
    };
    let set = export(LAYOUT, &options, None).unwrap();
    // An inpainting model that keeps white and wants three channels.
    let requirements = ProviderRequirements {
        conditions: vec![
            ConditionKind::Mask,
            ConditionKind::Outline,
            ConditionKind::IdMask,
        ],
        mask: BinaryConvention {
            channels: Channels::Rgb,
            on: 0,
            off: 255,
        },
        ..ProviderRequirements::default()
    };
    let mut provider = fake(requirements, (1024, 768));
    let styles = ids(&["warm studio light", "marble and gold", "forest morning"]);
    let candidates = generate_candidates(LAYOUT, &set, &mut provider, &styles, None).unwrap();
    assert_eq!(candidates.len(), 3);
    for (index, candidate) in candidates.iter().enumerate() {
        assert_eq!(candidate.index, index);
        assert_eq!(candidate.style, styles[index]);
        let composite = candidate.composite.as_ref().unwrap();
        assert_eq!(composite.image.dimensions(), (1024, 768));
        // The logo, scaled by 1.28, on every candidate.
        assert_eq!(*composite.image.get_pixel(852, 45), Rgba([0, 170, 85, 255]));
        // And the generated picture elsewhere.
        assert_eq!(
            composite.image.get_pixel(5, 5),
            candidate.generated.get_pixel(5, 5)
        );
    }
    assert_eq!(provider.seen.len(), 3);
    let (_, _, conditions) = &provider.seen[0];
    // The corner is outside every region: unset, which this model writes as 255.
    assert_eq!(conditions[0], (ConditionKind::Mask, Channels::Rgb, 255));
    assert_eq!(conditions[2], (ConditionKind::IdMask, Channels::Gray, 0));

    provider.fail_on = Some("marble and gold".into());
    let error = generate_candidates(LAYOUT, &set, &mut provider, &styles, None).unwrap_err();
    assert!(matches!(error, AdapterError::Provider { .. }));
    assert!(error.to_string().contains("quota exhausted"), "{error}");
}

#[test]
fn wrong_mask_formats_are_caught_at_the_adapter_boundary() {
    let set = export(LAYOUT, &options(&["product"], 800, 600), None).unwrap();
    // 600 is not a multiple of 64.
    let strict = ProviderRequirements {
        size_multiple: 64,
        ..ProviderRequirements::default()
    };
    let error = prepare(&set, &strict).unwrap_err();
    assert!(matches!(error, AdapterError::Size(_)), "{error}");
    // A model that blends masks when it resizes them.
    let blending = ProviderRequirements {
        conditions: vec![ConditionKind::IdMask],
        resample: Interpolation::Bilinear,
        ..ProviderRequirements::default()
    };
    let error = prepare(&set, &blending).unwrap_err();
    assert!(
        matches!(error, AdapterError::Interpolation(ConditionKind::IdMask)),
        "{error}"
    );
    // An outline may be blended.
    let outline_only = ProviderRequirements {
        conditions: vec![ConditionKind::Outline],
        resample: Interpolation::Bilinear,
        ..ProviderRequirements::default()
    };
    assert!(prepare(&set, &outline_only).is_ok());

    let requirements = ProviderRequirements::default();
    let mask = |pixels: Vec<u8>, channels| ConditionInput {
        kind: ConditionKind::Mask,
        width: 8,
        height: 8,
        channels,
        pixels,
    };
    // An anti-aliased edge.
    let mut soft = vec![0u8; 64];
    soft[10] = 128;
    let error = validate(&mask(soft, Channels::Gray), &requirements, &[]).unwrap_err();
    assert!(error.to_string().contains("pixel (2, 1) is 128"), "{error}");
    assert!(error.to_string().contains("blended"), "{error}");
    // Three channels where one was declared.
    let error = validate(&mask(vec![0; 192], Channels::Rgb), &requirements, &[]).unwrap_err();
    assert!(error.to_string().contains("channels"), "{error}");
    // The wrong number of bytes.
    let error = validate(&mask(vec![0; 60], Channels::Gray), &requirements, &[]).unwrap_err();
    assert!(error.to_string().contains("expected 64"), "{error}");
    // Colour channels that disagree, and a transparent alpha.
    let rgba = ProviderRequirements {
        mask: BinaryConvention {
            channels: Channels::Rgba,
            on: 255,
            off: 0,
        },
        ..ProviderRequirements::default()
    };
    let mut odd = [255u8, 255, 255, 255].repeat(64);
    odd[1] = 0;
    assert!(
        validate(&mask(odd, Channels::Rgba), &rgba, &[])
            .unwrap_err()
            .to_string()
            .contains("colour channels")
    );
    let clear = [255u8, 255, 255, 0].repeat(64);
    assert!(
        validate(&mask(clear, Channels::Rgba), &rgba, &[])
            .unwrap_err()
            .to_string()
            .contains("alpha 0")
    );
    // An ID mask value no region has.
    let mut ids = set.id_mask.as_raw().clone();
    ids[0] = 7;
    let input = ConditionInput {
        kind: ConditionKind::IdMask,
        width: 800,
        height: 600,
        channels: Channels::Gray,
        pixels: ids,
    };
    let error = validate(&input, &requirements, &set.manifest.regions).unwrap_err();
    assert!(error.to_string().contains("neither background"), "{error}");
}

/// Check a value against the subset of JSON Schema the manifest schema uses.
fn conforms(schema: &Value, value: &Value, defs: &Value, path: &str) -> Result<(), String> {
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference.trim_start_matches("#/$defs/");
        return conforms(&defs[name], value, defs, path);
    }
    if let Some(options) = schema["anyOf"].as_array() {
        return options
            .iter()
            .any(|option| conforms(option, value, defs, path).is_ok())
            .then_some(())
            .ok_or(format!("{path}: matches none of anyOf"));
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        return Err(format!("{path}: {value} is not {constant}"));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        return Err(format!("{path}: {value} not in {options:?}"));
    }
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind.as_str()],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !kinds.is_empty() {
        let ok = kinds.iter().any(|kind| match *kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => false,
        });
        if !ok {
            return Err(format!("{path}: {value} is not {kinds:?}"));
        }
    }
    if let Some(number) = value.as_f64() {
        if schema["minimum"]
            .as_f64()
            .is_some_and(|minimum| number < minimum)
        {
            return Err(format!("{path}: {number} below minimum"));
        }
        if schema["maximum"]
            .as_f64()
            .is_some_and(|maximum| number > maximum)
        {
            return Err(format!("{path}: {number} above maximum"));
        }
        if schema["exclusiveMinimum"]
            .as_f64()
            .is_some_and(|minimum| number <= minimum)
        {
            return Err(format!("{path}: {number} not above exclusiveMinimum"));
        }
    }
    if let Value::Object(object) = value {
        for required in schema["required"].as_array().into_iter().flatten() {
            let key = required.as_str().unwrap();
            if !object.contains_key(key) {
                return Err(format!("{path}: missing {key}"));
            }
        }
        for (key, item) in object {
            match schema["properties"].get(key) {
                Some(property) => conforms(property, item, defs, &format!("{path}.{key}"))?,
                None if schema["additionalProperties"] == Value::Bool(false) => {
                    return Err(format!("{path}: unexpected {key}"));
                }
                None => {}
            }
        }
    }
    if let Value::Array(items) = value {
        if schema["minItems"]
            .as_u64()
            .is_some_and(|minimum| (items.len() as u64) < minimum)
        {
            return Err(format!("{path}: too few items"));
        }
        if schema["maxItems"]
            .as_u64()
            .is_some_and(|maximum| (items.len() as u64) > maximum)
        {
            return Err(format!("{path}: too many items"));
        }
        if schema.get("items").is_some() {
            for (index, item) in items.iter().enumerate() {
                conforms(&schema["items"], item, defs, &format!("{path}[{index}]"))?;
            }
        }
    }
    Ok(())
}

#[test]
fn manifests_follow_the_versioned_schema() {
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/schemas/condition-1.0.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(schema["properties"]["version"]["const"], MANIFEST_VERSION);
    let defs = schema["$defs"].clone();
    let mut with_everything = options(&["heading", "product"], 400, 300);
    with_everything.regions = vec!["price-space=640,470,220,140".parse().unwrap()];
    with_everything.protect = ids(&["price", "logo"]);
    with_everything.crop = Some(PageRect::new(100.0, 50.0, 800.0, 600.0).unwrap());
    with_everything.padding = 10.0;
    for options in [
        with_everything,
        ConditionOptions {
            width: 64,
            height: 64,
            ..ConditionOptions::default()
        },
    ] {
        let set = export(LAYOUT, &options, Some("layout.svg")).unwrap();
        let value = serde_json::to_value(&set.manifest).unwrap();
        conforms(&schema, &value, &defs, "$").unwrap();
        // And it reads back.
        let text = serde_json::to_string(&set.manifest).unwrap();
        assert_eq!(Manifest::from_json(&text).unwrap(), set.manifest);
    }
    let mut value =
        serde_json::to_value(&export(LAYOUT, &options(&[], 8, 8), None).unwrap().manifest).unwrap();
    value["version"] = "2.0".into();
    assert!(
        Manifest::from_json(&value.to_string())
            .unwrap_err()
            .to_string()
            .contains("2.0")
    );
    value["format"] = "other".into();
    assert!(Manifest::from_json(&value.to_string()).is_err());
}

#[test]
fn the_command_line_exports_and_composites() {
    use std::process::Command;
    let folder = tempfile::tempdir().unwrap();
    let layout = folder.path().join("layout.svg");
    std::fs::write(&layout, LAYOUT).unwrap();
    let out = folder.path().join("conditions");
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["condition", "export"])
        .arg(&layout)
        .args(["--output"])
        .arg(&out)
        .args([
            "--select",
            "heading,product",
            "--region",
            "price-space=640,470,220,140",
            "--protect",
            "price,logo",
            "--size",
            "400x300",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(manifest["frame"]["width"], 400);
    for file in [
        "outline.png",
        "mask.png",
        "id-mask.png",
        "foreground.png",
        "manifest.json",
    ] {
        assert!(out.join(file).is_file(), "{file}");
    }
    let mask = image::open(out.join("id-mask.png")).unwrap();
    assert_eq!(mask.color(), image::ColorType::L8);

    let generated = folder.path().join("generated.png");
    noise(800, 600).save(&generated).unwrap();
    let final_png = folder.path().join("final.png");
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["condition", "composite"])
        .arg(&generated)
        .arg("--conditions")
        .arg(&out)
        .arg("--output")
        .arg(&final_png)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["width"], 800);
    let composite = image::open(&final_png).unwrap().to_rgba8();
    assert_eq!(*composite.get_pixel(665, 35), Rgba([0, 170, 85, 255]));

    // Other proportions without a fit fail with the reason.
    noise(900, 600).save(&generated).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["condition", "composite"])
        .arg(&generated)
        .arg("--conditions")
        .arg(out.join("manifest.json"))
        .arg("--output")
        .arg(&final_png)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("choose a fit"));
}
