//! The accuracy a tone trace reports for itself should rank tiles the way
//! rendering the SVG back and comparing it with the image does.

use document_svg::svg::{SvgOptions, write_page};
use document_svg::vectorize::{ToneTraceOptions, TraceTile, vectorize_tones_with_options};

const TILE: usize = 64;

fn lighthouse() -> (usize, usize, Vec<u8>) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/samples/source/codex-lighthouse.png"
    );
    let image = image::open(path).expect("sample image").to_luma8();
    let (width, height) = image.dimensions();
    (width as usize, height as usize, image.into_raw())
}

/// Renders the SVG over white and returns its gray levels.
fn render(svg: &[u8], width: usize, height: usize) -> Vec<u8> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).expect("svg");
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width as u32, height as u32).expect("pixmap");
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    let size = tree.size();
    let fit = resvg::tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, fit, &mut pixmap.as_mut());
    pixmap
        .pixels()
        .iter()
        .map(|pixel| {
            let pixel = pixel.demultiply();
            ((u32::from(pixel.red()) * 299
                + u32::from(pixel.green()) * 587
                + u32::from(pixel.blue()) * 114)
                / 1000) as u8
        })
        .collect()
}

/// Average ranks, ties sharing the mean of the ranks they span.
fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut ranks = vec![0.0; values.len()];
    let mut start = 0;
    while start < order.len() {
        let mut end = start;
        while end + 1 < order.len() && values[order[end + 1]] == values[order[start]] {
            end += 1;
        }
        let rank = (start + end) as f64 / 2.0;
        for &index in &order[start..=end] {
            ranks[index] = rank;
        }
        start = end + 1;
    }
    ranks
}

fn spearman(a: &[f64], b: &[f64]) -> f64 {
    let (a, b) = (ranks(a), ranks(b));
    let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;
    let (mean_a, mean_b) = (mean(&a), mean(&b));
    let covariance: f64 = a
        .iter()
        .zip(&b)
        .map(|(x, y)| (x - mean_a) * (y - mean_b))
        .sum();
    let spread = |values: &[f64], mean: f64| {
        values
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    covariance / (spread(&a, mean_a) * spread(&b, mean_b))
}

#[test]
fn reported_accuracy_ranks_tiles_like_a_rendered_comparison() {
    let (width, height, pixels) = lighthouse();
    let (mut reported, mut rendered) = (Vec::new(), Vec::new());
    for y in (0..height).step_by(TILE) {
        for x in (0..width).step_by(TILE) {
            let trace = vectorize_tones_with_options(
                width,
                height,
                &pixels,
                &ToneTraceOptions {
                    tile: Some(TraceTile::new(x, y, TILE, TILE)),
                    measure_accuracy: true,
                    ..ToneTraceOptions::new(1)
                },
            )
            .expect("trace");
            let mut svg = Vec::new();
            write_page(
                &trace.page,
                &mut svg,
                SvgOptions {
                    include_metadata: false,
                    ..SvgOptions::default()
                },
            )
            .expect("svg");
            let shown = render(&svg, TILE, TILE);
            let wrong = (0..TILE * TILE)
                .filter(|&index| {
                    let source = pixels[(y + index / TILE) * width + x + index % TILE];
                    (shown[index] < 128) != (source < 128)
                })
                .count();
            reported.push(trace.accuracy.expect("measured").mismatch);
            rendered.push(wrong as f64 / (TILE * TILE) as f64);
        }
    }
    let correlation = spearman(&reported, &rendered);
    assert!(
        correlation >= 0.9,
        "rank correlation {correlation:.3}\nreported {reported:?}\nrendered {rendered:?}"
    );
}

/// A boundary passed to the tracer, with the image clamped to a window
/// around it, follows the image's own dark layer at least as closely as
/// remapping the image so the boundary lands on 128.
#[test]
fn a_passed_threshold_does_as_well_as_remapping_the_image_onto_mid_gray() {
    let (width, height, pixels) = lighthouse();
    for threshold in [60u8, 100, 150, 200] {
        let measure = |pixels: &[u8], thresholds: Option<Vec<f32>>, window: Option<f32>| {
            vectorize_tones_with_options(
                width,
                height,
                pixels,
                &ToneTraceOptions {
                    thresholds,
                    threshold_window: window,
                    measure_accuracy: true,
                    ..ToneTraceOptions::new(1)
                },
            )
            .expect("trace")
            .accuracy
            .expect("measured")
            .layers[0]
                .iou
        };
        let boundary = Some(vec![f32::from(threshold)]);
        let plain = measure(&pixels, boundary.clone(), None);
        let narrow = measure(&pixels, boundary.clone(), Some(32.0));
        let wide = measure(&pixels, boundary, Some(64.0));
        // What a caller without the option does: stretch the luminance so
        // the boundary falls on 128. Darker than 128 after the stretch is
        // darker than the threshold before it, so the layers compared match.
        let remapped: Vec<u8> = pixels
            .iter()
            .map(|&value| {
                (128.0 + (f64::from(value) - f64::from(threshold)) * 2.0).clamp(0.0, 255.0) as u8
            })
            .collect();
        let stretched = measure(&remapped, None, None);
        assert!(
            wide >= stretched - 0.005 && narrow > stretched && narrow > plain,
            "threshold {threshold}: plain {plain:.4}, window 32 {narrow:.4}, window 64 {wide:.4}, remapped {stretched:.4}"
        );
    }
}
