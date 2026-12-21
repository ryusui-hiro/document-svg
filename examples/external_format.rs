//! Register a format that lives outside this repository and convert a file
//! of it. Needs the unstable feature `format-plugins`:
//!
//! ```text
//! cargo run --features format-plugins --example external_format -- input.points output-directory
//! ```
//!
//! The made-up format, `.points`, is a text file with one `x y` pair per
//! line. Each pair becomes a dot on a 200 × 200 page.

use std::path::PathBuf;

use document_svg::ir::{IDENTITY, Node, Page, Paint, SourceMeta, Stroke};
use document_svg::plugin::{BoundedInput, Converter, ExternalFormat, PageOutput};
use document_svg::{ConvertOptions, Error, Result};

/// The reader. It gets the bytes through `input`, which refuses a file
/// larger than `ConvertOptions::max_input_bytes`, and hands its pages to
/// `pages`, which refuses the page after `ConvertOptions::max_pages`. Limits
/// on what is inside the file are the reader's own job.
fn read_points(
    input: &mut BoundedInput<'_>,
    _options: &ConvertOptions,
    pages: &mut dyn PageOutput,
) -> Result<Vec<String>> {
    const MAX_POINTS: usize = 10_000;

    let bytes = input.read_all()?;
    let text = String::from_utf8(bytes)
        .map_err(|_| Error::InvalidInput("a .points file must be UTF-8 text".into()))?;
    let mut page = Page::new(1, 200.0, 200.0, "Points");
    page.title = input.file_name().unwrap_or("points").to_owned();
    let mut warnings = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut numbers = line.split_whitespace().map(str::parse::<f64>);
        let (Some(Ok(x)), Some(Ok(y))) = (numbers.next(), numbers.next()) else {
            warnings.push(format!("line {} is not an `x y` pair", index + 1));
            continue;
        };
        if !(0.0..=200.0).contains(&x) || !(0.0..=200.0).contains(&y) {
            warnings.push(format!("line {} is outside the page", index + 1));
            continue;
        }
        if page.nodes.len() >= MAX_POINTS {
            return Err(Error::LimitExceeded(format!(
                "a .points file may hold {MAX_POINTS} points"
            )));
        }
        page.nodes.push(Node::Path {
            id: format!("point-{}", index + 1),
            d: format!("M {} {y} a 2 2 0 1 0 4 0 a 2 2 0 1 0 -4 0 Z", x - 2.0),
            fill_rule: "nonzero".into(),
            fill: Paint::solid("#246BCE"),
            stroke: Stroke::default(),
            transform: IDENTITY,
            clip_id: None,
            meta: SourceMeta {
                kind: "shape".into(),
                source_id: format!("line-{}", index + 1),
                ..SourceMeta::default()
            },
        });
    }
    pages.push_page(page)?;
    Ok(warnings)
}

fn main() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(input), Some(output)) = (arguments.next(), arguments.next()) else {
        eprintln!("usage: external_format <input.points> <output-directory>");
        std::process::exit(2);
    };

    // Registering `.pdf`, `.xml` or any other extension a built-in format
    // uses is an error here: an external format cannot override one.
    let converter = Converter::builder()
        .format(ExternalFormat::new(
            "points",
            "Points",
            ["points"],
            read_points,
        )?)?
        .build();

    let report = converter.convert_path(
        PathBuf::from(input),
        PathBuf::from(output),
        &ConvertOptions::default(),
    )?;
    println!(
        "converted {} ({}) to {} page(s) in {}",
        converter.format_name(&report.source_format),
        report.source_format,
        report.page_count,
        report.output_directory
    );
    Ok(())
}
