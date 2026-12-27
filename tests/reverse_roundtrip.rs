//! Round trips through `reverse --editable`: a sample document becomes SVG
//! pages (A), the pages are rebuilt as the same format or as DOCX or XLSX,
//! and that file becomes SVG pages again (B). A and B are rendered and
//! compared pixel by pixel, so a change that moves text, drops a line end or
//! rescales a page shows up as a larger share of differing pixels. Every
//! word of A must also be in B.
//!
//! Both sides go through docsvg's own readers and the same renderer and
//! fonts, so the numbers measure what the rebuild loses, not how one
//! renderer differs from another.

use std::collections::BTreeMap;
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
    let tree = tree(path);
    let size = tree.size();
    render_in(&tree, size.width(), size.height(), (0.0, 0.0))
}

fn tree(path: &Path) -> usvg::Tree {
    let options = usvg::Options {
        fontdb: fonts(),
        ..usvg::Options::default()
    };
    usvg::Tree::from_data(&fs::read(path).unwrap(), &options).unwrap()
}

/// Renders `tree` into a frame `width` by `height` wide, moved by `shift`
/// in the tree's own units, at `WIDTH` pixels across the frame.
fn render_in(tree: &usvg::Tree, width: f32, height: f32, shift: (f32, f32)) -> tiny_skia::Pixmap {
    let scale = WIDTH as f32 / width;
    let rows = (height * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, rows).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale).pre_translate(shift.0, shift.1),
        &mut pixmap.as_mut(),
    );
    pixmap
}

/// draw.io has no page of its own: docsvg's reader, like draw.io's export,
/// crops a diagram to what is drawn on it, and records the crop as the
/// translation of the `drawio-page` group. Rendered back by that much, a
/// draw.io page lines up with the page it was rebuilt from.
fn drawio_crop(page: &Path) -> (f32, f32) {
    let svg = fs::read_to_string(page).unwrap();
    let document = usvg::roxmltree::Document::parse(&svg).unwrap();
    let values = document
        .descendants()
        .find(|node| node.attribute("id") == Some("drawio-page"))
        .and_then(|node| node.attribute("transform"))
        .expect("a draw.io page")
        .trim_start_matches("matrix(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(|value| value.parse::<f32>().unwrap())
        .collect::<Vec<_>>();
    // The tree is sized in pixels; the translation is in the page's own
    // units, which its viewBox names.
    let view_box_width = document
        .root_element()
        .attribute("viewBox")
        .and_then(|value| value.split_whitespace().nth(2))
        .and_then(|value| value.parse::<f32>().ok())
        .expect("a viewBox");
    let units = tree(page).size().width() / view_box_width;
    (values[4] * units, values[5] * units)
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

/// How many times each word appears in the pages' text, including the text
/// of vector pictures on them, such as a chart that a rebuilt sheet keeps as
/// a picture.
fn words(pages: &[PathBuf]) -> BTreeMap<String, usize> {
    let mut words = BTreeMap::new();
    for page in pages {
        count_words(&fs::read_to_string(page).unwrap(), &mut words);
    }
    words
}

fn count_words(svg: &str, words: &mut BTreeMap<String, usize>) {
    use base64::Engine as _;
    let document = usvg::roxmltree::Document::parse(svg).unwrap();
    for node in document.descendants() {
        if node.has_tag_name("text") {
            let text = node
                .descendants()
                .filter(|node| node.is_text())
                .filter_map(|node| node.text())
                .collect::<String>();
            for word in text.split_whitespace() {
                *words.entry(word.to_owned()).or_default() += 1;
            }
        } else if node.has_tag_name("image")
            && let Some(data) = node
                .attribute("href")
                .and_then(|href| href.strip_prefix("data:image/svg+xml;base64,"))
            && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
            && let Ok(inner) = String::from_utf8(bytes)
        {
            count_words(&inner, words);
        }
    }
}

fn extension(sample: &str) -> &str {
    Path::new(sample).extension().unwrap().to_str().unwrap()
}

/// Runs the round trip through the same format and returns the share of
/// differing pixels per page.
fn round_trip(sample: &str) -> Vec<f64> {
    let extension = Path::new(sample).extension().unwrap().to_str().unwrap();
    round_trip_to(sample, extension)
}

/// Runs the round trip through `target` and returns the share of
/// differing pixels per page.
fn round_trip_to(sample: &str, target: &str) -> Vec<f64> {
    let temporary = TempDir::new().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("samples/source")
        .join(sample);
    let a = temporary.path().join("a");
    convert_path(&source, &a, &ConvertOptions::default()).unwrap();
    let rebuilt = temporary.path().join(format!("rebuilt.{target}"));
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
        "{sample} → {target}: the round trip changed the page count"
    );
    let (before, after) = (words(&a_pages), words(&b_pages));
    let lost = before
        .iter()
        .filter(|(word, count)| after.get(*word).copied().unwrap_or(0) < **count)
        .collect::<Vec<_>>();
    assert!(lost.is_empty(), "{sample} → {target}: lost words {lost:?}");
    a_pages
        .iter()
        .zip(&b_pages)
        .map(|(a, b)| {
            let a_render = render(a);
            let b_render = if target == "drawio" && extension(sample) != "drawio" {
                let a_size = tree(a).size();
                let (x, y) = drawio_crop(b);
                render_in(&tree(b), a_size.width(), a_size.height(), (-x, -y))
            } else {
                render(b)
            };
            differing_share(&a_render, &b_render)
        })
        .collect()
}

/// Pins the round trip below `mean_limit` percent on average and
/// `page_limit` percent on every page. The limits sit a little above what
/// the samples measure today (in the comments), so that a regression in the
/// rebuild or in the readers fails here while font differences between
/// machines do not.
fn assert_round_trip(sample: &str, mean_limit: f64, page_limit: f64) {
    check_shares(sample, &round_trip(sample), mean_limit, page_limit);
}

fn assert_round_trip_to(sample: &str, target: &str, mean_limit: f64, page_limit: f64) {
    check_shares(
        &format!("{sample} → {target}"),
        &round_trip_to(sample, target),
        mean_limit,
        page_limit,
    );
}

fn check_shares(sample: &str, shares: &[f64], mean_limit: f64, page_limit: f64) {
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
    // Measured: 0.42, 0.00, 0.00, 0.71 and 0.12. The fifth page, the
    // summary sheet, keeps its chart as a picture.
    assert_round_trip("sample.xlsx", 1.0, 1.5);
}

#[test]
fn drawio_round_trip_stays_close_to_the_original() {
    // Measured: 0.09, 0.15 and 3.5. The third page is cropped to its text
    // cells' own boxes, which the SVG does not record, so it comes back a
    // few pixels shorter.
    assert_round_trip("sample.drawio", 2.0, 5.0);
}

// Into DOCX and XLSX from formats that are neither. In DOCX the page
// becomes paragraphs, and frames for text beside other text, over one
// picture of the drawing. In XLSX it becomes cells for its text, plain
// rectangles and rules, and drawings anchored to the cells for the rest.
// What XLSX still differs by is mostly text moved by up to half a pixel,
// because Excel's columns and rows are whole pixels, and hairline seams
// between filled cells in docsvg's own drawing of a sheet.

#[test]
fn pptx_into_docx_stays_close_to_the_original() {
    // Measured: 0.01 and 0.04. Before frames: 1.2 on average.
    assert_round_trip_to("sample.pptx", "docx", 0.5, 1.0);
}

#[test]
fn docx_into_pptx_stays_close_to_the_original() {
    // Measured: 1.33 and 1.44. The Word tables come back as native PowerPoint
    // tables; their text sits 0.7 pt lower than Word draws it, because a cell
    // cannot inset its text above the top of its first line.
    assert_round_trip_to("sample.docx", "pptx", 1.75, 2.0);
}

#[test]
fn drawio_into_docx_stays_close_to_the_original() {
    // Measured: 0.13, 0.12 and 0.00.
    assert_round_trip_to("sample.drawio", "docx", 0.5, 1.0);
}

#[test]
fn pptx_into_xlsx_stays_close_to_the_original() {
    // Measured: 1.53 and 0.47. Before, each slide was one picture on a sheet.
    assert_round_trip_to("sample.pptx", "xlsx", 2.5, 3.0);
}

#[test]
fn pdf_into_xlsx_stays_close_to_the_original() {
    // Measured: 0.95 and 1.08.
    assert_round_trip_to("sample.pdf", "xlsx", 1.5, 2.0);
}

#[test]
fn drawio_into_xlsx_stays_close_to_the_original() {
    // Measured: 0.08, 1.17 and 0.62.
    assert_round_trip_to("sample.drawio", "xlsx", 1.5, 2.0);
}

#[test]
fn docx_into_xlsx_stays_close_to_the_original() {
    // Measured: 3.42 and 2.82: two pages of small text, each line moved by
    // up to half a pixel.
    assert_round_trip_to("sample.docx", "xlsx", 4.0, 4.5);
}

// Into draw.io from formats that are not draw.io. The reader crops the page
// to the drawing, so B is lined up with A by the crop before the pixels are
// compared; what is left is what the rebuild moved. Curved connectors are
// fitted to the curve draw.io draws through their waypoints, which is what
// keeps the Graphviz and PlantUML edges close.

#[test]
fn dot_into_drawio_stays_close_to_the_original() {
    // Measured: 0.80. Before the curves were fitted, the edges came back as
    // flattened S curves.
    assert_round_trip_to("sample.dot", "drawio", 1.5, 1.5);
}

#[test]
fn plantuml_into_drawio_stays_close_to_the_original() {
    // Measured: 0.88.
    assert_round_trip_to("sample.puml", "drawio", 1.5, 1.5);
}

#[test]
fn pptx_into_drawio_stays_close_to_the_original() {
    // Measured: 0.87 and 1.27. Before docsvg's draw.io reader set a label
    // with `spacing=0` at its box's edge, as draw.io does, 2.25 and 3.48.
    assert_round_trip_to("sample.pptx", "drawio", 3.5, 4.5);
}

#[test]
fn bpmn_into_drawio_stays_close_to_the_original() {
    // Measured: 0.97. docsvg reads the labels where draw.io's own export of the
    // rebuilt file has them, which is 1 to 1.5 px below where the page had
    // them: the file is written without draw.io's rounding of label places.
    // The two agreed to 0.25 while docsvg read labels that much too high.
    assert_round_trip_to("sample.bpmn", "drawio", 1.25, 1.25);
}
