//! The interface for structure inferred from a flat picture.
//!
//! Separating a generated picture into text, background and decoration
//! layers — recognising text, matting parts out with alpha, painting in the
//! background behind them, offering candidates to a person — happens
//! outside this crate, behind [`LayerAdapter`]. The core never trusts what
//! comes back: [`propose`] reads it as a layer document with its files,
//! checks it like any other ([`super::LayeredAsset::validate`]), checks that
//! it records the source it was given by hash and did not change it, and
//! refuses to call a flat picture's structure source-derived.
//!
//! [`FakeAdapter`] answers without a model by splitting the picture by
//! colour, so the whole path runs offline and deterministically in tests and
//! CI. [`RecordedAdapter`] replays a saved answer, such as a live model's
//! output kept for comparison.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use super::edit::encode_png;
use super::{
    AssetEntry, AssetKind, AssetRole, Canvas, InMemory, Inference, Layer, LayerDocument, LayerKind,
    LayeredAsset, Limits, Origin, Provenance, Region, RunSettings, Severity, Source, SourceKind,
    Split, Structure, VERSION, Validation, sha256_hex,
};

/// What the host asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct DecomposeRequest {
    /// Where the document will find the source, relative to it.
    pub source_href: String,
    /// At most this many parts besides the background.
    pub max_layers: usize,
    /// What the host wants separated, in its words; adapters may ignore it.
    pub prompt: Option<String>,
}

impl Default for DecomposeRequest {
    fn default() -> Self {
        Self {
            source_href: "source.png".into(),
            max_layers: 6,
            prompt: None,
        }
    }
}

/// An adapter's answer: a layer document as JSON, and the files its assets
/// name, by href.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decomposition {
    pub document: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Something that turns a flat picture into layers: a model pipeline, a
/// replay of one, or [`FakeAdapter`].
pub trait LayerAdapter {
    fn name(&self) -> &str;
    /// The layers of `source` (the picture's bytes), or why there are none.
    fn decompose(&self, source: &[u8], request: &DecomposeRequest)
    -> Result<Decomposition, String>;
}

/// Counts that compare adapters without a clock or a reference.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProposalMetrics {
    pub layers: usize,
    pub text_layers: usize,
    pub picture_layers: usize,
    pub inferred_layers: usize,
    pub generated_assets: usize,
}

/// An adapter's answer, checked.
#[derive(Clone, Debug, Serialize)]
pub struct Proposal {
    pub adapter: String,
    #[serde(skip)]
    pub asset: Option<LayeredAsset>,
    pub validation: Validation,
    pub error: Option<String>,
    pub metrics: ProposalMetrics,
}

impl Proposal {
    /// The layers, if they parsed and have no errors.
    pub fn accepted(&self) -> Option<&LayeredAsset> {
        self.asset.as_ref().filter(|_| self.validation.ok())
    }
}

/// Ask `adapter` to decompose `source` and check its answer.
pub fn propose(
    adapter: &dyn LayerAdapter,
    source: &[u8],
    request: &DecomposeRequest,
    limits: &Limits,
) -> Proposal {
    let mut proposal = Proposal {
        adapter: adapter.name().to_string(),
        asset: None,
        validation: Validation::default(),
        error: None,
        metrics: ProposalMetrics::default(),
    };
    let decomposition = match adapter.decompose(source, request) {
        Ok(d) => d,
        Err(why) => {
            proposal.error = Some(format!("the adapter failed: {why}"));
            return proposal;
        }
    };
    if decomposition.document.len() > limits.max_document_bytes {
        proposal.error = Some(format!(
            "the adapter's document is more than {} bytes",
            limits.max_document_bytes
        ));
        return proposal;
    }
    let document = match LayerDocument::from_json(&decomposition.document) {
        Ok(d) => d,
        Err(why) => {
            proposal.error = Some(format!(
                "the adapter's answer is not a layer document: {why}"
            ));
            return proposal;
        }
    };
    let mut asset = LayeredAsset::load(document, &InMemory(&decomposition.files), limits);
    asset.source = Some(source.to_vec());
    let mut validation = asset.validate(limits);
    // A missing source picture was only reported because it is not among
    // the adapter's files; the host gave it.
    validation.issues.retain(|i| i.code != "source-missing");
    match &asset.document.source {
        None => validation.error(
            "source-hash",
            "/source",
            "the adapter did not record the source picture it was given",
        ),
        Some(s)
            if s.kind == SourceKind::FlatImage
                && asset.document.structure == Structure::SourceDerived =>
        {
            validation.error(
                "structure",
                "/structure",
                "a flat picture has no structure of its own; what an adapter finds in it is inferred",
            );
        }
        _ => {}
    }
    for (_, layer) in asset.document.walk() {
        proposal.metrics.layers += 1;
        match layer.kind {
            LayerKind::Text => proposal.metrics.text_layers += 1,
            LayerKind::Image => proposal.metrics.picture_layers += 1,
            _ => {}
        }
        if layer.provenance.as_ref().map(|p| p.origin) == Some(Origin::Inferred) {
            proposal.metrics.inferred_layers += 1;
        }
    }
    proposal.metrics.generated_assets = asset
        .document
        .assets
        .values()
        .filter(|a| a.role.is_generated())
        .count();
    debug_assert!(
        validation
            .issues
            .iter()
            .all(|i| matches!(i.severity, Severity::Error | Severity::Warning))
    );
    proposal.validation = validation;
    proposal.asset = Some(asset);
    proposal
}

/// Replays a saved answer.
#[derive(Clone, Debug, Default)]
pub struct RecordedAdapter {
    pub name: String,
    pub answer: Decomposition,
}

impl LayerAdapter for RecordedAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn decompose(&self, _: &[u8], _: &DecomposeRequest) -> Result<Decomposition, String> {
        Ok(self.answer.clone())
    }
}

/// A stand-in for a decomposition model: it splits the picture by colour.
/// The most common colours become parts (an RGBA matte each, cropped to
/// where the colour is). Colours along the border are the background, which
/// is filled in under the parts row by row between the background pixels on
/// either side — recorded as painted in, as a model's inpainting would be —
/// and every part is marked inferred with the share of its pixels that are
/// exactly its colour as confidence. It reads no text. Same picture, same
/// answer.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeAdapter;

/// The most pixels the fake adapter reads.
const MAX_FAKE_PIXELS: u64 = 4_000_000;
/// Colours closer than this on every channel are one colour.
const SAME_COLOUR: i32 = 40;

fn distance(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3)
        .map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2))
        .sum()
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

impl LayerAdapter for FakeAdapter {
    fn name(&self) -> &str {
        "fake"
    }

    fn decompose(
        &self,
        source: &[u8],
        request: &DecomposeRequest,
    ) -> Result<Decomposition, String> {
        let media_type = match crate::ooxml::sniff_image_mime(source) {
            Some(kind @ ("image/png" | "image/jpeg")) => kind,
            _ => return Err("the fake adapter reads PNG and JPEG pictures".into()),
        };
        let image = crate::similarity::decode_reference(source)?;
        let (w, h) = (image.width(), image.height());
        if u64::from(w) * u64::from(h) > MAX_FAKE_PIXELS {
            return Err(format!(
                "the picture has more than {MAX_FAKE_PIXELS} pixels"
            ));
        }
        let mut histogram: HashMap<[u8; 3], u32> = HashMap::new();
        let mut opaque = 0u32;
        for p in image.pixels() {
            if p[3] >= 128 {
                *histogram.entry([p[0], p[1], p[2]]).or_default() += 1;
                opaque += 1;
            }
        }
        if opaque == 0 {
            return Err("the picture is transparent".into());
        }
        let mut colours: Vec<([u8; 3], u32)> = histogram.into_iter().collect();
        colours.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let limit = request.max_layers.clamp(1, 8) + 1;
        let mut palette: Vec<[u8; 3]> = Vec::new();
        for (colour, count) in colours {
            if palette.len() >= limit || u64::from(count) * 200 < u64::from(opaque) {
                break;
            }
            if palette.iter().all(|p| {
                (0..3).any(|i| (i32::from(p[i]) - i32::from(colour[i])).abs() > SAME_COLOUR)
            }) {
                palette.push(colour);
            }
        }
        let nearest = |rgb: [u8; 3]| -> usize {
            (0..palette.len())
                .min_by_key(|&i| distance(palette[i], rgb))
                .unwrap_or(0)
        };
        // Each pixel's part, and how many pixels are exactly their part's
        // colour.
        let mut owner = vec![usize::MAX; (w * h) as usize];
        let mut counts = vec![0u32; palette.len()];
        let mut exact = vec![0u32; palette.len()];
        let mut bounds = vec![(u32::MAX, u32::MAX, 0u32, 0u32); palette.len()];
        for (x, y, p) in image.enumerate_pixels() {
            if p[3] == 0 {
                continue;
            }
            let rgb = [p[0], p[1], p[2]];
            let i = nearest(rgb);
            owner[(y * w + x) as usize] = i;
            counts[i] += 1;
            if rgb == palette[i] {
                exact[i] += 1;
            }
            let b = &mut bounds[i];
            *b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
        }
        // Colours that hold a good share of the border are the background.
        let mut border = vec![0u32; palette.len()];
        let mut border_pixels = 0u32;
        for (x, y, _) in image.enumerate_pixels() {
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                border_pixels += 1;
                if let Some(&i) = owner.get((y * w + x) as usize)
                    && i != usize::MAX
                {
                    border[i] += 1;
                }
            }
        }
        let background: Vec<usize> = (0..palette.len())
            .filter(|&i| border[i] * 100 >= border_pixels * 15)
            .collect();
        let mut order: Vec<usize> = (0..palette.len())
            .filter(|i| !background.contains(i))
            .collect();
        order.sort_by(|&a, &b| counts[b].cmp(&counts[a]).then(a.cmp(&b)));
        let mut assets = BTreeMap::new();
        let mut files = BTreeMap::new();
        let mut layers = Vec::new();
        let mut parts = Vec::new();
        let mut confidences = Vec::new();
        if !background.is_empty() {
            // Inpainting stand-in: background pixels stay, and each pixel of
            // a part is filled, row by row, between the nearest background
            // pixels to its left and right.
            // A part's soft edge blends into the background, so pixels
            // within two of a part are filled in too.
            let part = |x: u32, y: u32| {
                let o = owner[(y * w + x) as usize];
                o != usize::MAX && !background.contains(&o)
            };
            let mut near_part = vec![false; (w * h) as usize];
            for y in 0..h {
                for x in 0..w {
                    if part(x, y) {
                        for ny in y.saturating_sub(2)..(y + 3).min(h) {
                            for nx in x.saturating_sub(2)..(x + 3).min(w) {
                                near_part[(ny * w + nx) as usize] = true;
                            }
                        }
                    }
                }
            }
            let is_background = |x: u32, y: u32| !near_part[(y * w + x) as usize];
            let mut fill = image::RgbaImage::new(w, h);
            for y in 0..h {
                let mut left: Option<(u32, [u8; 4])> = None;
                for x in 0..w {
                    let p = image.get_pixel(x, y).0;
                    if is_background(x, y) {
                        fill.put_pixel(x, y, image::Rgba(p));
                        if p[3] > 0 {
                            left = Some((x, p));
                        }
                        continue;
                    }
                    let right = (x + 1..w)
                        .find(|&r| is_background(r, y) && image.get_pixel(r, y)[3] > 0)
                        .map(|r| (r, image.get_pixel(r, y).0));
                    let c = palette[background[0]];
                    let colour = match (left, right) {
                        (Some((lx, l)), Some((rx, r))) => {
                            let t = f64::from(x - lx) / f64::from(rx - lx);
                            let mix = |i: usize| {
                                (f64::from(l[i]) + (f64::from(r[i]) - f64::from(l[i])) * t).round()
                                    as u8
                            };
                            [mix(0), mix(1), mix(2), 255]
                        }
                        (Some((_, l)), None) => [l[0], l[1], l[2], 255],
                        (None, Some((_, r))) => [r[0], r[1], r[2], 255],
                        (None, None) => [c[0], c[1], c[2], 255],
                    };
                    fill.put_pixel(x, y, image::Rgba(colour));
                }
            }
            let png = encode_png(fill).map_err(|e| e.to_string())?;
            let href = "assets/background.png".to_string();
            assets.insert(
                "background".to_string(),
                AssetEntry {
                    kind: AssetKind::Raster,
                    href: href.clone(),
                    sha256: Some(sha256_hex(&png)),
                    role: AssetRole::Inpainted,
                    derived_from: None,
                    generated_regions: order
                        .iter()
                        .filter(|&&i| counts[i] > 0)
                        .map(|&i| Region {
                            x: f64::from(bounds[i].0),
                            y: f64::from(bounds[i].1),
                            width: f64::from(bounds[i].2 - bounds[i].0),
                            height: f64::from(bounds[i].3 - bounds[i].1),
                            method: Some("filled row by row between background pixels".into()),
                        })
                        .collect(),
                },
            );
            files.insert(href, png);
            let mut layer = Layer::new("background", LayerKind::Image);
            layer.name = Some(format!(
                "background {}",
                background
                    .iter()
                    .map(|&i| hex(palette[i]))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            layer.asset = Some("background".into());
            layer.provenance = Some(Provenance {
                origin: Origin::Generated,
                confidence: None,
                method: Some("background pixels kept, parts filled in between them".into()),
            });
            layers.push(layer);
        }
        for (n, &i) in order.iter().enumerate() {
            if counts[i] == 0 {
                continue;
            }
            let id = format!("part-{}", n + 1);
            let (x0, y0, x1, y1) = bounds[i];
            let mut matte = image::RgbaImage::new(x1 - x0, y1 - y0);
            let c = palette[i];
            for y in y0..y1 {
                for x in x0..x1 {
                    if owner[(y * w + x) as usize] == i {
                        let alpha = image.get_pixel(x, y)[3];
                        matte.put_pixel(x - x0, y - y0, image::Rgba([c[0], c[1], c[2], alpha]));
                    }
                }
            }
            let png = encode_png(matte).map_err(|e| e.to_string())?;
            let href = format!("assets/{id}.png");
            assets.insert(
                id.clone(),
                AssetEntry {
                    kind: AssetKind::Raster,
                    href: href.clone(),
                    sha256: Some(sha256_hex(&png)),
                    role: AssetRole::Matte,
                    derived_from: None,
                    generated_regions: Vec::new(),
                },
            );
            files.insert(href, png);
            let confidence = (f64::from(exact[i]) / f64::from(counts[i]) * 100.0).round() / 100.0;
            confidences.push(confidence);
            let mut layer = Layer::new(id.clone(), LayerKind::Image);
            layer.name = Some(format!("colour {}", hex(c)));
            layer.asset = Some(id.clone());
            layer.x = f64::from(x0);
            layer.y = f64::from(y0);
            layer.provenance = Some(Provenance {
                origin: Origin::Inferred,
                confidence: Some(confidence),
                method: Some("split by colour".into()),
            });
            layers.push(layer);
            parts.push(id);
        }
        let mut settings = serde_json::Map::new();
        settings.insert("maxLayers".into(), request.max_layers.into());
        settings.insert("sameColour".into(), SAME_COLOUR.into());
        let document = LayerDocument {
            schema: Some(super::SCHEMA_ID.into()),
            layer_asset: VERSION.into(),
            canvas: Canvas {
                width: f64::from(w),
                height: f64::from(h),
                background: None,
            },
            source: Some(Source {
                href: Some(request.source_href.clone()),
                sha256: sha256_hex(source),
                width: w,
                height: h,
                media_type: media_type.into(),
                kind: SourceKind::FlatImage,
            }),
            run: Some(RunSettings {
                adapter: "fake".into(),
                model: None,
                model_version: None,
                date: None,
                settings,
            }),
            structure: Structure::Inferred,
            assets,
            layers,
            inference: Inference {
                splits: if parts.is_empty() {
                    Vec::new()
                } else {
                    vec![Split {
                        confidence: Some(
                            (confidences.iter().sum::<f64>() / confidences.len() as f64 * 100.0)
                                .round()
                                / 100.0,
                        ),
                        layers: parts,
                        reason: "each flat colour of the picture is one part".into(),
                    }]
                },
                notes: vec![
                    "the fake adapter reads no text: words stay in the colour parts as pixels"
                        .into(),
                    "the background under the parts is filled in row by row, not inpainted by a model".into(),
                ],
            },
        };
        Ok(Decomposition {
            document: document.to_json(),
            files,
        })
    }
}
