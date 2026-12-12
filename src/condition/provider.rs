//! The contract between condition pictures and an image generation model.
//!
//! A model adapter implements [`ConditionProvider`]: it says which condition
//! pictures it takes and in what form ([`ProviderRequirements`]), and turns
//! one prepared request into one picture. The adapter owns everything about
//! the model: its API, credentials, prompts, class palettes and where its
//! pictures are kept. This module owns the boundary: [`prepare`] converts
//! the exported pictures to the adapter's conventions and [`validate`]
//! refuses a picture in the wrong form with an error that says what is
//! wrong, before any model sees it. [`generate_candidates`] asks for one
//! picture per style and puts the protected foreground back on each.
//!
//! Nothing here judges whether a generated picture follows the layout.

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::{
    Composite, CompositeOptions, ConditionSet, Fit, Interpolation, RegionEntry, composite,
};

/// A condition picture an adapter can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionKind {
    Outline,
    Mask,
    IdMask,
}

impl ConditionKind {
    fn name(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Mask => "mask",
            Self::IdMask => "ID mask",
        }
    }
}

/// Channels per pixel, 8 bits each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channels {
    Gray,
    Rgb,
    Rgba,
}

impl Channels {
    pub fn count(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

/// How a model wants a two-valued picture (a mask or an outline): its
/// channels, and the values of a set and an unset pixel. An inpainting
/// model that repaints white wants `on` 255 for the area to repaint; one
/// that keeps white wants it the other way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryConvention {
    pub channels: Channels,
    pub on: u8,
    pub off: u8,
}

impl Default for BinaryConvention {
    fn default() -> Self {
        Self {
            channels: Channels::Gray,
            on: 255,
            off: 0,
        }
    }
}

/// What an adapter needs, declared before any picture is prepared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderRequirements {
    /// The condition pictures it takes, in the order it wants them.
    pub conditions: Vec<ConditionKind>,
    /// Width and height must both be a multiple of this (8 or 64 for many
    /// diffusion models; 1 for any size).
    pub size_multiple: u32,
    /// Most pixels a picture may have.
    pub max_pixels: u64,
    pub mask: BinaryConvention,
    pub outline: BinaryConvention,
    /// How the model resizes a condition picture it is given. Masks and ID
    /// masks are refused unless this is nearest-neighbour.
    pub resample: Interpolation,
}

impl Default for ProviderRequirements {
    fn default() -> Self {
        Self {
            conditions: vec![ConditionKind::Outline, ConditionKind::Mask],
            size_multiple: 8,
            max_pixels: super::MAX_PIXELS,
            mask: BinaryConvention::default(),
            outline: BinaryConvention::default(),
            resample: Interpolation::Nearest,
        }
    }
}

/// One condition picture in an adapter's form: rows of pixels, 8 bits a
/// channel. An ID mask is always one channel of region values; turning it
/// into a model's classes or colours is the adapter's job.
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionInput {
    pub kind: ConditionKind,
    pub width: u32,
    pub height: u32,
    pub channels: Channels,
    pub pixels: Vec<u8>,
}

/// A picture in the wrong form, refused at the adapter boundary, or a
/// failure of the adapter itself.
#[derive(Debug)]
pub enum AdapterError {
    /// The picture's size does not suit the adapter.
    Size(String),
    /// A picture's pixels are not in the form the adapter declared.
    Format {
        kind: ConditionKind,
        problem: String,
    },
    /// The adapter would resize a mask in a way that changes its values.
    Interpolation(ConditionKind),
    /// The adapter could not make a picture.
    Provider {
        provider: String,
        style: String,
        message: String,
    },
    /// The protected foreground could not be put back.
    Composite(crate::Error),
}

impl std::fmt::Display for AdapterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size(problem) => write!(formatter, "condition size: {problem}"),
            Self::Format { kind, problem } => {
                write!(
                    formatter,
                    "{} is not in the adapter's form: {problem}",
                    kind.name()
                )
            }
            Self::Interpolation(kind) => write!(
                formatter,
                "the adapter resizes conditions with blending, which would give the {} values between its own; it must resize them nearest-neighbour",
                kind.name()
            ),
            Self::Provider {
                provider,
                style,
                message,
            } => write!(
                formatter,
                "{provider} failed for style {style:?}: {message}"
            ),
            Self::Composite(error) => write!(formatter, "composite failed: {error}"),
        }
    }
}

impl std::error::Error for AdapterError {}

/// One request for one picture.
#[derive(Clone, Debug)]
pub struct StyleRequest<'a> {
    /// The style, as the calling application words it (a prompt, a preset
    /// name); passed through untouched.
    pub style: &'a str,
    /// Which candidate this is, from 0; a deterministic seed for adapters
    /// that take one.
    pub candidate: usize,
    pub width: u32,
    pub height: u32,
    /// The pictures the adapter asked for, in its order.
    pub conditions: &'a [ConditionInput],
    /// The ID mask's values and what they stand for.
    pub regions: &'a [RegionEntry],
}

/// A model adapter: one implementation per model or service.
pub trait ConditionProvider {
    /// A name for reports and errors.
    fn name(&self) -> &str;
    /// What it needs; [`prepare`] holds every picture to this.
    fn requirements(&self) -> ProviderRequirements;
    /// Make one picture for one request. Any size is accepted; the
    /// composite places the layout on it by the fit it is given.
    fn generate(&mut self, request: &StyleRequest<'_>) -> Result<RgbaImage, String>;
}

/// One candidate: the generated picture and, when anything is protected,
/// the composite with the foreground on top.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub style: String,
    pub index: usize,
    pub generated: RgbaImage,
    pub composite: Option<Composite>,
}

fn check_requirements(
    set: &ConditionSet,
    requirements: &ProviderRequirements,
) -> Result<(), AdapterError> {
    let (width, height) = (set.mask.width(), set.mask.height());
    let multiple = requirements.size_multiple.max(1);
    if !width.is_multiple_of(multiple) || !height.is_multiple_of(multiple) {
        return Err(AdapterError::Size(format!(
            "{width} x {height} is not a multiple of {multiple}; export the conditions at a size the adapter takes rather than resizing the masks"
        )));
    }
    if u64::from(width) * u64::from(height) > requirements.max_pixels {
        return Err(AdapterError::Size(format!(
            "{width} x {height} is more than the {} pixels the adapter takes",
            requirements.max_pixels
        )));
    }
    for kind in &requirements.conditions {
        if *kind != ConditionKind::Outline && requirements.resample != Interpolation::Nearest {
            return Err(AdapterError::Interpolation(*kind));
        }
    }
    Ok(())
}

fn binary(
    kind: ConditionKind,
    picture: &image::GrayImage,
    convention: BinaryConvention,
) -> ConditionInput {
    let channels = convention.channels;
    let mut pixels = Vec::with_capacity(picture.len() * channels.count());
    for value in picture.iter() {
        let value = if *value != 0 {
            convention.on
        } else {
            convention.off
        };
        match channels {
            Channels::Gray => pixels.push(value),
            Channels::Rgb => pixels.extend_from_slice(&[value, value, value]),
            Channels::Rgba => pixels.extend_from_slice(&[value, value, value, 255]),
        }
    }
    ConditionInput {
        kind,
        width: picture.width(),
        height: picture.height(),
        channels,
        pixels,
    }
}

/// The pictures `requirements` asks for, converted to its conventions and
/// checked with [`validate`].
pub fn prepare(
    set: &ConditionSet,
    requirements: &ProviderRequirements,
) -> Result<Vec<ConditionInput>, AdapterError> {
    check_requirements(set, requirements)?;
    let mut inputs = Vec::new();
    for kind in &requirements.conditions {
        let input = match kind {
            ConditionKind::Outline => binary(*kind, &set.outline, requirements.outline),
            ConditionKind::Mask => binary(*kind, &set.mask, requirements.mask),
            ConditionKind::IdMask => ConditionInput {
                kind: *kind,
                width: set.id_mask.width(),
                height: set.id_mask.height(),
                channels: Channels::Gray,
                pixels: set.id_mask.as_raw().clone(),
            },
        };
        validate(&input, requirements, &set.manifest.regions)?;
        inputs.push(input);
    }
    Ok(inputs)
}

/// Check that a condition picture is in the form `requirements` declares:
/// its size and channels, and for a mask or an outline only the two values
/// of its convention (an anti-aliased or blended mask has others), the same
/// value in every colour channel and an opaque alpha; for an ID mask only
/// background and the values in `regions`.
pub fn validate(
    input: &ConditionInput,
    requirements: &ProviderRequirements,
    regions: &[RegionEntry],
) -> Result<(), AdapterError> {
    let format = |problem: String| AdapterError::Format {
        kind: input.kind,
        problem,
    };
    let multiple = requirements.size_multiple.max(1);
    if input.width == 0
        || input.height == 0
        || !input.width.is_multiple_of(multiple)
        || !input.height.is_multiple_of(multiple)
    {
        return Err(AdapterError::Size(format!(
            "the {} is {} x {}, which is not a non-zero multiple of {multiple}",
            input.kind.name(),
            input.width,
            input.height
        )));
    }
    let count = input.channels.count();
    let expected = input.width as usize * input.height as usize * count;
    if input.pixels.len() != expected {
        return Err(format(format!(
            "{} bytes for {} x {} pixels of {count} channel(s); expected {expected}",
            input.pixels.len(),
            input.width,
            input.height
        )));
    }
    let at = |index: usize| {
        let pixel = index / count;
        (pixel as u32 % input.width, pixel as u32 / input.width)
    };
    match input.kind {
        ConditionKind::IdMask => {
            if input.channels != Channels::Gray {
                return Err(format(
                    "an ID mask is one channel of region values; turn it into colours in the adapter, after this check".into(),
                ));
            }
            let mut known = [false; 256];
            known[0] = true;
            for region in regions {
                known[usize::from(region.value)] = true;
            }
            if let Some(index) = input
                .pixels
                .iter()
                .position(|value| !known[usize::from(*value)])
            {
                let (x, y) = at(index);
                return Err(format(format!(
                    "pixel ({x}, {y}) is {}, which is neither background (0) nor a region's value; was it resized with blending?",
                    input.pixels[index]
                )));
            }
        }
        ConditionKind::Mask | ConditionKind::Outline => {
            let convention = if input.kind == ConditionKind::Mask {
                requirements.mask
            } else {
                requirements.outline
            };
            if input.channels != convention.channels {
                return Err(format(format!(
                    "it has {:?} channels; the adapter declared {:?}",
                    input.channels, convention.channels
                )));
            }
            for (index, pixel) in input.pixels.chunks_exact(count).enumerate() {
                let value = pixel[0];
                let (x, y) = at(index * count);
                if value != convention.on && value != convention.off {
                    return Err(format(format!(
                        "pixel ({x}, {y}) is {value}; only {} (set) and {} (unset) are allowed, so the edge was blended or anti-aliased",
                        convention.on, convention.off
                    )));
                }
                let colours = if count == 4 { &pixel[..3] } else { pixel };
                if colours.iter().any(|channel| *channel != value) {
                    return Err(format(format!(
                        "pixel ({x}, {y}) has different values in its colour channels: {colours:?}"
                    )));
                }
                if count == 4 && pixel[3] != 255 {
                    return Err(format(format!(
                        "pixel ({x}, {y}) has alpha {}; the mask is in the colour channels and alpha must be 255",
                        pixel[3]
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Ask `provider` for one picture per style, from the same conditions, and
/// put the protected foreground back on each. `svg` is the file the
/// conditions were exported from; `fit` places the layout on a picture of
/// other proportions than the conditions'.
pub fn generate_candidates(
    svg: &[u8],
    set: &ConditionSet,
    provider: &mut dyn ConditionProvider,
    styles: &[String],
    fit: Option<Fit>,
) -> Result<Vec<Candidate>, AdapterError> {
    let name = provider.name().to_string();
    let requirements = provider.requirements();
    let inputs = prepare(set, &requirements)?;
    let mut candidates = Vec::new();
    for (index, style) in styles.iter().enumerate() {
        let request = StyleRequest {
            style,
            candidate: index,
            width: set.mask.width(),
            height: set.mask.height(),
            conditions: &inputs,
            regions: &set.manifest.regions,
        };
        let failed = |message: String| AdapterError::Provider {
            provider: name.clone(),
            style: style.clone(),
            message,
        };
        let generated = provider.generate(&request).map_err(failed)?;
        if generated.width() == 0 || generated.height() == 0 {
            return Err(failed("it returned an empty picture".into()));
        }
        let composite = match set.manifest.foreground {
            Some(_) => Some(
                composite(svg, &set.manifest, &generated, &CompositeOptions { fit })
                    .map_err(AdapterError::Composite)?,
            ),
            None => None,
        };
        candidates.push(Candidate {
            style: style.clone(),
            index,
            generated,
            composite,
        });
    }
    Ok(candidates)
}
