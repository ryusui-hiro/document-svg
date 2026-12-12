//! When each `<text>` of an animated SVG is shown, so that captions taking
//! turns at one spot are not reported as drawn on top of each other while
//! lines that are on screen together are.
//!
//! The times come from [`Scene`], which follows SMIL and CSS animation
//! without running the file's scripts. A text is sampled at the middle of
//! short steps up to the last moment anything is timed (four rounds of a
//! loop), and once after that, so two captions where one ends as the next
//! begins are never sampled at their shared edge.

use std::collections::HashMap;

use crate::timeline::Scene;

/// Most samples taken.
const MAX_SAMPLES: usize = 1_500;
/// Shortest step between samples, in seconds.
const MIN_STEP: f64 = 0.01;
/// Longest stretch sampled, in seconds.
const MAX_SECONDS: f64 = 600.0;
/// Most element states computed in all, so a large file is sampled less
/// finely rather than slowly.
const MAX_WORK: usize = 50_000_000;

pub(super) struct Showing {
    scene: Scene,
    samples: usize,
    /// For each `<text>` shown at some sample, by element number: the
    /// samples it is shown at.
    shown: HashMap<usize, Vec<bool>>,
    /// Whether the scene follows when each text asked about is shown.
    followed: HashMap<usize, bool>,
}

impl Showing {
    /// Sample `svg`. `None` when it cannot be read as a scene, so no text's
    /// times are known.
    pub(super) fn read(svg: &str, elements: usize) -> Option<Self> {
        let scene = Scene::parse(svg).ok()?;
        let (end, loops) = scene.motion_end();
        let end = end
            .unwrap_or(0.0)
            .max(scene.last_timed())
            .clamp(0.0, MAX_SECONDS);
        // A loop is followed for four rounds of the longest one.
        let horizon = if loops {
            (end * 4.0).min(MAX_SECONDS)
        } else {
            end
        };
        let most = (MAX_WORK / elements.max(1)).clamp(2, MAX_SAMPLES);
        let steps = ((horizon / MIN_STEP).ceil() as usize).clamp(1, most - 1);
        let step = (horizon / steps as f64).max(MIN_STEP);
        let mut times: Vec<f64> = (0..steps).map(|k| (k as f64 + 0.5) * step).collect();
        // After everything has begun and ended: what stays on screen.
        times.push(horizon + 1.0);
        let mut shown: HashMap<usize, Vec<bool>> = HashMap::new();
        for (sample, &seconds) in times.iter().enumerate() {
            for text in scene.shown_texts(seconds) {
                shown
                    .entry(text)
                    .or_insert_with(|| vec![false; times.len()])[sample] = true;
            }
        }
        Some(Self {
            scene,
            samples: times.len(),
            shown,
            followed: HashMap::new(),
        })
    }

    /// Whether the texts numbered `a` and `b` are never shown at the same
    /// time, as far as their timing is followed. Text whose timing is not
    /// followed may be shown at any time.
    pub(super) fn apart(&mut self, a: usize, b: usize) -> bool {
        for text in [a, b] {
            let scene = &self.scene;
            if !*self
                .followed
                .entry(text)
                .or_insert_with(|| scene.showing_is_followed(text))
            {
                return false;
            }
        }
        match (self.shown.get(&a), self.shown.get(&b)) {
            (Some(first), Some(second)) => {
                !(0..self.samples).any(|sample| first[sample] && second[sample])
            }
            // One of them is never shown.
            _ => true,
        }
    }
}
