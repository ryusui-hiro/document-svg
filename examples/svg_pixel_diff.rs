//! Render pairs of SVG files with resvg and report how far their pixels differ.
//!
//! ```text
//! cargo run --release --example svg_pixel_diff -- [--scale N] [--tolerance N] BEFORE.svg AFTER.svg [BEFORE AFTER ...]
//! ```
//!
//! Prints one JSON object per pair: the largest difference in any channel
//! (0-255), how many pixels differ by more than `--tolerance` levels (default
//! 8) in some channel, and the total pixel count. `scripts/benchmark-svg-output.py` uses it as the
//! accuracy gate for writer changes: output that is meant to be smaller but
//! look the same has to render the same.

use std::path::Path;

use resvg::{tiny_skia, usvg};

fn main() {
    let mut arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let mut scale = 2.0f32;
    let mut tolerance = 8u8;
    loop {
        match arguments.first().map(String::as_str) {
            Some("--scale") => {
                scale = arguments
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .expect("--scale takes a number");
            }
            Some("--tolerance") => {
                tolerance = arguments
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .expect("--tolerance takes a number from 0 to 255");
            }
            _ => break,
        }
        arguments.drain(..2);
    }
    if arguments.is_empty() || arguments.len() % 2 != 0 {
        eprintln!(
            "usage: svg_pixel_diff [--scale N] [--tolerance N] BEFORE AFTER [BEFORE AFTER ...]"
        );
        std::process::exit(2);
    }
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let mut failed = false;
    for pair in arguments.chunks(2) {
        match compare(
            Path::new(&pair[0]),
            Path::new(&pair[1]),
            &options,
            scale,
            tolerance,
        ) {
            Ok((max, differing, total)) => println!(
                "{{\"before\":{:?},\"after\":{:?},\"max_channel_difference\":{max},\"differing_pixels\":{differing},\"pixels\":{total}}}",
                pair[0], pair[1]
            ),
            Err(error) => {
                failed = true;
                println!(
                    "{{\"before\":{:?},\"after\":{:?},\"error\":{:?}}}",
                    pair[0], pair[1], error
                );
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}

fn compare(
    before: &Path,
    after: &Path,
    options: &usvg::Options<'_>,
    scale: f32,
    tolerance: u8,
) -> Result<(u8, usize, usize), String> {
    let before = render(before, options, scale)?;
    let after = render(after, options, scale)?;
    if before.width() != after.width() || before.height() != after.height() {
        return Err(format!(
            "sizes differ: {}x{} and {}x{}",
            before.width(),
            before.height(),
            after.width(),
            after.height()
        ));
    }
    let mut max = 0u8;
    let mut differing = 0usize;
    for (a, b) in before.data().chunks(4).zip(after.data().chunks(4)) {
        let difference = a
            .iter()
            .zip(b)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        max = max.max(difference);
        if difference > tolerance {
            differing += 1;
        }
    }
    Ok((max, differing, before.data().len() / 4))
}

fn render(
    path: &Path,
    options: &usvg::Options<'_>,
    scale: f32,
) -> Result<tiny_skia::Pixmap, String> {
    let mut bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        bytes = document_svg::svgz::decompress(&bytes, 1 << 30).map_err(|e| e.to_string())?;
    }
    let tree = usvg::Tree::from_data(&bytes, options).map_err(|error| error.to_string())?;
    let size = tree.size();
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("page too large to render")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}
