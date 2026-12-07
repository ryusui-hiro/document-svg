//! Same-format round trips through `reverse --editable`: a sample document
//! becomes SVG pages (A), the pages are rebuilt as the same format, and that
//! file becomes SVG pages again (B). A and B are rendered and compared pixel
//! by pixel, so a change that moves text, drops a line end or rescales a
//! page shows up as a larger share of differing pixels.
//!
//! Both sides go through docsvg's own readers and the same renderer and
//! fonts, so the numbers measure what the rebuild loses, not how one
//! renderer differs from another.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use document_svg::{ConvertOptions, ReverseOptions, convert_path, svg_to_document};
use resvg::{tiny_skia, usvg};
use tempfile::TempDir;

/// Rendered width of every page, in pixels.
const WIDTH: u32 = 800;
/// A pixel differs when one of its channels differs by more than this.
const CHANNEL_THRESHOLD: u8 = 48;

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut database = usvg::fontdb::Database::new();
            database.load_system_fonts();
            Arc::new(database)
        })
        .clone()
}

fn pages(directory: &Path) -> Vec<PathBuf> {
    let mut pages = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "svg"))
        .collect::<Vec<_>>();
    pages.sort();
    pages
}

fn render(path: &Path) -> tiny_skia::Pixmap {
    let options = usvg::Options {
        fontdb: fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(&fs::read(path).unwrap(), &options).unwrap();
    let size = tree.size();
    let scale = WIDTH as f32 / size.width();
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, height).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap
}

/// The share of pixels, in percent, that differ between two renders. The
/// shorter page counts as white below its end.
fn differing_share(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> f64 {
    let height = a.height().max(b.height());
    let pixel = |pixmap: &tiny_skia::Pixmap, x: u32, y: u32| {
        pixmap.pixel(x, y).map_or([255, 255, 255], |pixel| {
            [pixel.red(), pixel.green(), pixel.blue()]
        })
    };
    let mut differing = 0usize;
    for y in 0..height {
        for x in 0..WIDTH {
            let (left, right) = (pixel(a, x, y), pixel(b, x, y));
            if left
                .iter()
                .zip(right)
                .any(|(left, right)| left.abs_diff(right) > CHANNEL_THRESHOLD)
            {
                differing += 1;
            }
        }
    }
    differing as f64 * 100.0 / (WIDTH as f64 * height as f64)
}

/// Runs the round trip and returns the share of differing pixels per page.
fn round_trip(sample: &str) -> Vec<f64> {
    let temporary = TempDir::new().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("samples/source")
        .join(sample);
    let extension = source.extension().unwrap().to_str().unwrap();
    let a = temporary.path().join("a");
    convert_path(&source, &a, &ConvertOptions::default()).unwrap();
    let rebuilt = temporary.path().join(format!("rebuilt.{extension}"));
    let options = ReverseOptions {
        editable: true,
        ..ReverseOptions::default()
    };
    let report = svg_to_document(&a, &rebuilt, &options).unwrap();
    let summary = report.editable.expect("an editable summary");
    assert_eq!(
        summary.pages_kept_as_pictures, 0,
        "{sample}: every page should be rebuilt, {summary:?}"
    );
    let b = temporary.path().join("b");
    convert_path(&rebuilt, &b, &ConvertOptions::default()).unwrap();
    let (a_pages, b_pages) = (pages(&a), pages(&b));
    assert_eq!(
        a_pages.len(),
        b_pages.len(),
        "{sample}: the round trip changed the page count"
    );
    a_pages
        .iter()
        .zip(&b_pages)
        .map(|(a, b)| differing_share(&render(a), &render(b)))
        .collect()
}

/// Pins the round trip below `mean_limit` percent on average and
/// `page_limit` percent on every page. The limits sit a little above what
/// the samples measure today (in the comments), so that a regression in the
/// rebuild or in the readers fails here while font differences between
/// machines do not.
fn assert_round_trip(sample: &str, mean_limit: f64, page_limit: f64) {
    let shares = round_trip(sample);
    let mean = shares.iter().sum::<f64>() / shares.len().max(1) as f64;
    assert!(
        mean <= mean_limit && shares.iter().all(|share| *share <= page_limit),
        "{sample}: {shares:.2?} percent of pixels differ per page (mean {mean:.2}); \
         the limits are {mean_limit} on average and {page_limit} on any page"
    );
}

#[test]
fn pptx_round_trip_stays_close_to_the_original() {
    // Measured: 0.00 and 0.00.
    assert_round_trip("sample.pptx", 0.5, 1.0);
}

#[test]
fn docx_round_trip_stays_close_to_the_original() {
    // Measured: 0.04 and 0.02.
    assert_round_trip("sample.docx", 0.5, 1.0);
}

#[test]
fn xlsx_round_trip_stays_close_to_the_original() {
    // Measured: 0.00, 0.00, 0.00 and 0.67.
    assert_round_trip("sample.xlsx", 1.0, 1.5);
}

#[test]
fn drawio_round_trip_stays_close_to_the_original() {
    // Measured: 0.09, 0.15 and 3.5. The third page is cropped to its text
    // cells' own boxes, which the SVG does not record, so it comes back a
    // few pixels shorter.
    assert_round_trip("sample.drawio", 2.0, 5.0);
}
