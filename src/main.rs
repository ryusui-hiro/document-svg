use std::io::Read;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use document_svg::{ConvertOptions, ReverseOptions, convert_path, svg_to_document};
use serde::{Deserialize, Serialize};

const MAX_TRANSFORM_INPUT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg",
    version,
    about = "Convert documents, comic archives, diagrams, CAD/CAM/3D, simulation, raster, chart, and math inputs to SVG pages; use 'reverse' to export SVG pages",
    after_help = "Examples:\n  docsvg report.pdf --output preview/report\n  docsvg reverse preview/report --output report.pptx\n  docsvg transform diagram.svg --output small.svg --minify\n  docsvg formats pdf --details\nFor AI: library, prompt, check, media, condition, mcp (<cmd> --help)\n\nAll supported formats and fidelity notes: https://ryusui-hiro.github.io/document-svg/formats.html"
)]
struct Cli {
    /// Source document, diagram, image, data, or SVG file. See the format reference for details.
    input: PathBuf,

    /// Directory that receives page-NNNN.svg and conversion.json.
    #[arg(short, long)]
    output: PathBuf,

    #[command(flatten)]
    convert: ConvertArgs,

    /// Write the complete conversion report as JSON to standard output.
    #[arg(long)]
    json: bool,
}

/// Options that decide how a file is converted, shared by `docsvg` and
/// `docsvg library add`.
#[derive(Debug, clap::Args)]
struct ConvertArgs {
    /// PDF page worker count. Office XML stays page-streamed.
    #[arg(short = 'j', long, default_value_t = 1)]
    jobs: usize,

    /// Maximum input size in MiB.
    #[arg(long, default_value_t = 512)]
    max_input_mib: u64,

    /// Maximum expanded PDF stream or ZIP part/image (Office, EPUB, 3MF, CBZ) in MiB.
    #[arg(long, default_value_t = 128)]
    max_entry_mib: u64,

    /// Maximum number of output pages/slides/sheets.
    #[arg(long, default_value_t = 10_000)]
    max_pages: usize,

    /// Maximum XML-like parser events per input part.
    #[arg(long, default_value_t = 5_000_000)]
    max_xml_events: usize,

    /// Omit provenance metadata from SVG output.
    #[arg(long)]
    no_metadata: bool,

    /// Floating-point precision for SVG coordinates.
    #[arg(long, default_value_t = 5)]
    precision: usize,

    /// Outline embedded PDF fonts for maximum fidelity instead of editable text.
    #[arg(long)]
    outline_embedded_pdf_text: bool,

    /// Keep a copy of the draw.io source in each SVG so it can be opened as an
    /// editable diagram again, in draw.io or with `docsvg reverse`.
    #[arg(long)]
    embed_drawio_source: bool,

    /// Gray levels a traced raster image keeps: 1 is black and white, more
    /// follow shading more closely in a larger file.
    #[arg(long, value_name = "N", default_value_t = 8,
          value_parser = clap::value_parser!(u8).range(1..=16))]
    raster_tones: u8,

    /// How closely a traced raster image follows its source: high is closer,
    /// in a file about two thirds larger.
    #[arg(long, value_name = "LEVEL", default_value = "standard",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::RasterFidelity::NAMES))]
    raster_fidelity: String,

    /// Write pages gzip-compressed as page-NNNN.svgz.
    #[arg(long)]
    svgz: bool,

    /// draw.io stencil XML file or directory to draw shape libraries with.
    /// Repeat for more than one.
    #[arg(long = "stencils", value_name = "PATH")]
    stencil_paths: Vec<PathBuf>,
}

impl ConvertArgs {
    fn options(self) -> ConvertOptions {
        ConvertOptions {
            max_input_bytes: self.max_input_mib.saturating_mul(1024 * 1024),
            max_zip_entry_bytes: self.max_entry_mib.saturating_mul(1024 * 1024),
            max_pages: self.max_pages,
            max_xml_events: self.max_xml_events,
            include_metadata: !self.no_metadata,
            precision: self.precision.min(12),
            jobs: self.jobs,
            outline_embedded_pdf_text: self.outline_embedded_pdf_text,
            embed_drawio_source: self.embed_drawio_source,
            raster_tones: self.raster_tones,
            raster_fidelity: document_svg::RasterFidelity::from_name(&self.raster_fidelity)
                .expect("the argument parser accepts only known names"),
            svgz: self.svgz,
            stencil_paths: self.stencil_paths,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg reverse",
    about = "Package SVG pages into Office, draw.io, CAD/CAM/3D, simulation, diagram, table, math, image, or UI-code formats"
)]
struct ReverseCli {
    /// Source SVG file or directory containing SVG pages.
    input: PathBuf,

    /// Destination Office, draw.io, CAD/CAM/3D, simulation, diagram, table, math, PNG, WebP, HTML, UI-code, or Data URI file.
    #[arg(short, long)]
    output: PathBuf,

    /// Maximum combined SVG input size in MiB.
    #[arg(long, default_value_t = 512)]
    max_input_mib: u64,

    /// Maximum number of SVG pages.
    #[arg(long, default_value_t = 10_000)]
    max_pages: usize,

    /// Rebuild PPTX, DOCX, XLSX or draw.io output as editable shapes, text,
    /// paragraphs and cells instead of one picture per page. Elements that
    /// cannot be rebuilt stay pictures, and the report lists them.
    #[arg(long)]
    editable: bool,

    /// Write the complete reverse report as JSON to standard output.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg transform",
    about = "Transform and optimize SVG files (minify, monochrome, responsive, clean paths, strip empty groups), and convert between SVG and gzip-compressed SVGZ",
    after_help = "Examples:\n  docsvg transform diagram.svg --output small.svg --minify\n  docsvg transform page.svgz --output page.svg\n  docsvg transform page.svg --output page.svgz"
)]
struct TransformCli {
    /// Source SVG or SVGZ file (maximum 512 MiB, expanded), or '-' for standard input.
    input: PathBuf,

    /// Destination SVG file, or '-' for standard output. A name ending in
    /// .svgz is written gzip-compressed.
    #[arg(short, long)]
    output: PathBuf,

    /// Remove comments, empty spaces, and minify SVG output.
    #[arg(long)]
    minify: bool,

    /// Unify all fill and stroke colors to a single monochrome color (e.g. "#000000").
    #[arg(long)]
    monochrome: Option<String>,

    /// Remove fixed width/height; requires a viewBox or positive absolute dimensions.
    #[arg(long)]
    responsive: bool,

    /// Round coordinates and path numbers to N decimal digits (0-12).
    #[arg(long)]
    precision: Option<usize>,

    /// Remove <metadata>, <desc>, and data-* attributes.
    #[arg(long)]
    remove_metadata: bool,

    /// Clean and optimize SVG path data (remove redundant zero-length segments and duplicate closes).
    #[arg(long)]
    clean_paths: bool,

    /// Strip empty <g> groups that contain no child rendering elements.
    #[arg(long)]
    strip_empty_groups: bool,

    /// Move repeated presentation attributes (fill, stroke, font-family, ...) into one
    /// <style> rule each and give elements a class. Renders the same; tools that read
    /// attributes rather than CSS lose those styles.
    #[arg(long)]
    style_classes: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg library",
    about = "Keep converted files in a local library, and find, list and link their pages later",
    after_help = "Examples:\n  docsvg library add report.pdf --tag finance\n  docsvg library list finance\n  docsvg library path 3f9a --page 2\n  docsvg library find report.pdf\n\nThe library is DOCSVG_LIBRARY, or ~/.local/share/document-svg/library\n(%LOCALAPPDATA%\\document-svg\\library on Windows). Adding the same file\nwith the same options again reuses its entry instead of converting it."
)]
struct LibraryCli {
    /// Library folder. Defaults to DOCSVG_LIBRARY, then the per-user data folder.
    #[arg(long, global = true, value_name = "DIR")]
    library: Option<PathBuf>,

    #[command(subcommand)]
    command: LibraryCommand,
}

#[derive(Debug, clap::Subcommand)]
enum LibraryCommand {
    /// Convert a file into the library, or find the entry that already holds it.
    Add {
        /// Source document, diagram, image, data, or SVG file.
        input: PathBuf,
        /// Title to list the entry under. Defaults to the file name.
        #[arg(long)]
        title: Option<String>,
        /// Tag to file the entry under. Repeat for more than one.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// Keep a copy of the original file in the entry, under source/.
        #[arg(long)]
        keep_source: bool,
        /// Convert again even if the library already holds this file, and replace it.
        #[arg(long)]
        refresh: bool,
        #[command(flatten)]
        convert: ConvertArgs,
        /// Write the entry, and the conversion report if one ran, as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List entries, newest first, or those whose title, file name, format or tag contains QUERY.
    List {
        query: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show one entry and the paths of its pages.
    Show {
        /// Entry id, or its first 4 or more characters.
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Print the absolute path of an entry's folder, or of one of its pages.
    Path {
        id: String,
        /// Page number, from 1.
        #[arg(long)]
        page: Option<usize>,
    },
    /// List the entries converted from a file with the same bytes as FILE.
    Find {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Change an entry's title or tags.
    Edit {
        id: String,
        #[arg(long)]
        title: Option<String>,
        /// Tag to add. Repeat for more than one.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// Tag to remove. Repeat for more than one.
        #[arg(long = "untag", value_name = "TAG")]
        untags: Vec<String>,
    },
    /// Copy an entry's pages and conversion.json into a new, empty folder.
    Export {
        id: String,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Delete an entry and its pages from the library.
    Remove { id: String },
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg mcp",
    about = "Serve docsvg to an AI agent over the Model Context Protocol (standard input and output)",
    after_help = "Tools: convert_document, read_pages, check_svg, render_svg, play_media, library_search,\ncondition_export, condition_composite.\nThe server uses only the folders given with --root (default: the folder it starts in)\nand the library. Register it with an agent, for example:\n  claude mcp add docsvg -- docsvg mcp\n  codex mcp add docsvg -- docsvg mcp"
)]
struct McpCli {
    /// A folder the server may read and write in. Repeat for more.
    #[arg(long = "root", value_name = "DIR")]
    roots: Vec<PathBuf>,

    /// Library folder. Default: DOCSVG_LIBRARY, else the per-user data folder.
    #[arg(long, value_name = "DIR")]
    library: Option<PathBuf>,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg prompt",
    about = "Put the pages of a file into a language model's prompt: shrunk SVG, the text with positions, or both, within a token budget",
    after_help = "Examples:\n  docsvg prompt report.pdf --pages 1-3 > prompt.txt\n  docsvg prompt deck.pptx --mode text --max-tokens 20000\n  docsvg prompt \"$(docsvg library path 3f9a)\" --format json\n\nToken counts are estimates (characters / 3). Pages that do not fit the budget\nare named in an <omitted> tag rather than cut in half.\nA page that moves or plays sound as code (such as Qwen-SVG output) gets a\n<media> line; its audio coefficients are left out unless --keep-audio."
)]
struct PromptCli {
    /// A document docsvg converts, one SVG or SVGZ file, or a folder of pages.
    input: PathBuf,

    /// Pages to include, such as 1,3-5. Default: every page.
    #[arg(long)]
    pages: Option<String>,

    /// What each page contributes: both (text, then SVG), svg, text, or outline
    /// (text and the parts that have an id, with their boxes).
    #[arg(long, default_value = "both",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::prompt::PromptMode::NAMES))]
    mode: String,

    /// How the pages are written: xml tags, markdown, or json.
    #[arg(long, default_value = "xml",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::prompt::PromptFormat::NAMES))]
    format: String,

    /// Decimal places kept in the SVG and the text positions (0-6).
    #[arg(long = "prompt-precision", value_name = "N", default_value_t = 1)]
    prompt_precision: usize,

    /// Stop adding pages before the estimated tokens pass N.
    #[arg(long, value_name = "N")]
    max_tokens: Option<usize>,

    /// Keep <cosine> and <band> audio coefficients in an SVG that plays sound
    /// as code. By default they are left out and summed up in one line.
    #[arg(long)]
    keep_audio: bool,

    /// Write to this file instead of standard output.
    #[arg(short, long)]
    output: Option<PathBuf>,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg check",
    about = "Check SVG written by a person or a model: markup, unsafe content, shapes off the page, text that overflows its box or overlaps",
    after_help = "Exit status 0 means no issues, 1 means issues were found, 2 means a file could not be read or drawn.\nText widths are estimated from the font size: a finding is a reason to look.\nAn SVG that moves or plays sound as code is summed up in a media line: a PNG,\nPDF or Office copy of it is one still frame with no sound.\n\nExample:\n  docsvg check answer.svg --png answer.png"
)]
struct CheckCli {
    /// SVG or SVGZ files, or folders of pages.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,

    /// Also draw the (single) input as a PNG here, to look at or show a model.
    #[arg(long, value_name = "FILE")]
    png: Option<PathBuf>,

    /// Compare the (single) input, drawn, with this PNG or JPEG it should look
    /// like: pixels, structure (SSIM) and edges over white, and opacity before
    /// compositing (all from 0 to 1), plus the SVG size in tokens.
    #[arg(long, value_name = "IMAGE")]
    reference: Option<PathBuf>,

    /// With --reference, write a PNG that shows in red where the drawing and
    /// the reference differ in colour on white or in opacity.
    #[arg(long, value_name = "FILE", requires = "reference")]
    diff: Option<PathBuf>,

    /// Compare the (single) input with this earlier version of it, element by
    /// element by id: what was changed, added and removed.
    #[arg(long, value_name = "SVG")]
    before: Option<PathBuf>,

    /// With --before, the ids the edit was meant to change, such as
    /// kite-sail,title. Any other change, addition or removal is reported as
    /// unexpected-edit.
    #[arg(long, value_name = "IDS", requires = "before", value_delimiter = ',')]
    allow: Vec<String>,

    /// With --before, also draw both still SVGs at the same page size and
    /// scale and count the pixels that changed outside the --approve regions
    /// (protected-change), apart from the requested change inside them. A
    /// different page, motion, a script or a drawing that fails leaves the
    /// check unverified (protection-unverified), never passed.
    #[arg(long, requires = "before")]
    protect: bool,

    /// With --protect, a region the edit may change, as x,y,width,height in
    /// the SVG's viewBox units (the boxes `prompt --mode outline` shows).
    /// Repeat it for more regions; without it the whole page is protected.
    #[arg(long, value_name = "X,Y,W,H", requires = "protect")]
    approve: Vec<document_svg::check::PageRect>,

    /// With --protect, how far (0 to 255) a pixel's colour or opacity may
    /// move before it counts as changed. Default 0: the same renderer draws an
    /// unchanged pixel identically.
    #[arg(long, value_name = "N", requires = "protect", default_value_t = 0)]
    protect_tolerance: u8,

    /// For an SVG that moves: draw and compare it as a browser shows it this
    /// many seconds in, instead of at the start.
    #[arg(long, value_name = "SECONDS")]
    at: Option<f64>,

    /// Write the findings as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg media",
    about = "Play back an SVG that moves and speaks as code (such as Qwen-SVG output) without a browser: its sound as WAV, frames at given seconds as PNG, and when captions and sound happen",
    after_help = "Examples:\n  docsvg media scene.svg\n  docsvg media scene.svg --wav scene.wav\n  docsvg media scene.svg --frames frames --every 0.5\n  docsvg media scene.svg --frames frames --at 0,1.5,3\n\nThe sound is decoded as the Qwen-SVG report describes: windowed cosines on the\nhop grid, gains in dB and q9 coefficients. Background noise from <band> follows\neach band's level, not the file's own random sequence, which is not published.\nNo script in the file is run."
)]
struct MediaCli {
    /// SVG or SVGZ file.
    input: PathBuf,

    /// Write the decoded sound here as a 16-bit WAV file.
    #[arg(long, value_name = "FILE")]
    wav: Option<PathBuf>,

    /// Leave out the background noise the <band> elements describe.
    #[arg(long)]
    no_background: bool,

    /// Write PNG frames into this folder, as frame-0001-1.500s.png.
    #[arg(long, value_name = "DIR")]
    frames: Option<PathBuf>,

    /// With --frames, the seconds to draw, such as 0,1.5,3.
    #[arg(
        long,
        value_name = "SECONDS",
        value_delimiter = ',',
        conflicts_with = "every"
    )]
    at: Vec<f64>,

    /// With --frames, draw a frame every this many seconds until the motion
    /// (or the sound) ends.
    #[arg(long, value_name = "SECONDS")]
    every: Option<f64>,

    /// Write what was found as JSON.
    #[arg(long)]
    json: bool,
}

/// Most frames `docsvg media` draws in one run.
const MAX_FRAMES: usize = 600;

#[derive(Debug, Parser)]
#[command(
    name = "docsvg condition",
    about = "Turn an SVG layout into spatial conditions for image generation (outline, mask, ID mask, protected foreground) and put the protected parts back on a generated picture",
    after_help = "Examples:\n  docsvg condition export layout.svg --output cond --select heading,product \\\n      --region price-space=640,470,220,140 --protect price,logo --size 1024x768\n  docsvg condition composite generated.png --conditions cond --output final.png\n\nNo model is called. How closely a generated picture follows the conditions\ndepends on the model and is not checked; ID mask values index manifest.json's\nregions and are not semantic class labels."
)]
struct ConditionCli {
    #[command(subcommand)]
    command: ConditionCommand,
}

#[derive(Debug, clap::Subcommand)]
enum ConditionCommand {
    /// Draw outline.png, mask.png, id-mask.png, foreground.png and manifest.json.
    Export {
        /// The layout: one still SVG or SVGZ page.
        input: PathBuf,
        /// Folder that receives the pictures and manifest.json.
        #[arg(short, long)]
        output: PathBuf,
        /// Ids of the elements that become regions, in the order of their
        /// mask values. Without ids or --region, the whole page is one region.
        #[arg(long, value_name = "IDS", value_delimiter = ',')]
        select: Vec<String>,
        /// A rectangle region in the SVG's viewBox units, kept whatever is
        /// painted there, as name=x,y,width,height. Repeat for more.
        #[arg(long, value_name = "NAME=X,Y,W,H")]
        region: Vec<document_svg::condition::RectRegion>,
        /// Ids of the elements (text, logos, prices) drawn into the
        /// protected foreground layer that composite puts back.
        #[arg(long, value_name = "IDS", value_delimiter = ',')]
        protect: Vec<String>,
        /// Picture size in pixels, as WIDTHxHEIGHT.
        #[arg(long, value_name = "WxH", default_value = "1024x1024")]
        size: String,
        /// How the page is placed in a frame of other proportions.
        #[arg(long, default_value = "contain",
              value_parser = clap::builder::PossibleValuesParser::new(document_svg::condition::Fit::NAMES))]
        fit: String,
        /// Draw only this part of the page, as x,y,width,height in viewBox units.
        #[arg(long, value_name = "X,Y,W,H")]
        crop: Option<document_svg::check::PageRect>,
        /// viewBox units added around the page or the crop on every side.
        #[arg(long, value_name = "UNITS", default_value_t = 0.0)]
        padding: f64,
        /// Opacity (1-255) from which a pixel counts as covered.
        #[arg(long, value_name = "N", default_value_t = 128,
              value_parser = clap::value_parser!(u8).range(1..=255))]
        threshold: u8,
        /// Print the manifest as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Lay the protected foreground over a generated PNG or JPEG.
    Composite {
        /// The generated picture.
        generated: PathBuf,
        /// The exported folder, or its manifest.json.
        #[arg(long, value_name = "PATH")]
        conditions: PathBuf,
        /// The layout SVG. Default: the path the manifest records.
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        /// Where the composite PNG is written.
        #[arg(short, long)]
        output: PathBuf,
        /// How the layout sits on a picture of other proportions: contain
        /// (letterbox), cover (crop) or stretch. Required when they differ.
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(document_svg::condition::Fit::NAMES))]
        fit: Option<String>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg formats",
    about = "Search supported formats and fidelity notes"
)]
struct FormatsCli {
    /// File extension, product name, or format category to search. Omit to list categories.
    query: Option<String>,

    /// Language for names and notes.
    #[arg(long, default_value = "en", value_parser = ["en", "ja", "zh"])]
    lang: String,

    /// Show the fidelity notes for each result.
    #[arg(long)]
    details: bool,
}

#[derive(Deserialize)]
struct FormatCatalog {
    categories: Vec<FormatCategory>,
}

#[derive(Deserialize)]
struct FormatCategory {
    id: String,
    name: std::collections::HashMap<String, String>,
    items: Vec<FormatEntry>,
}

#[derive(Deserialize)]
struct FormatEntry {
    ext: String,
    #[serde(default)]
    keywords: Vec<String>,
    forward: Option<String>,
    reverse: Option<String>,
    note: std::collections::HashMap<String, String>,
}

fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().collect::<Vec<_>>();
    if arguments.get(1).is_some_and(|arg| arg == "convert") {
        arguments.remove(1);
    } else if arguments.get(1).is_some_and(|arg| arg == "reverse") {
        arguments.remove(1);
        arguments[0] = "docsvg reverse".into();
        return reverse(ReverseCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "transform") {
        arguments.remove(1);
        arguments[0] = "docsvg transform".into();
        return transform(TransformCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "formats") {
        arguments.remove(1);
        arguments[0] = "docsvg formats".into();
        return formats(FormatsCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "mcp") {
        arguments.remove(1);
        arguments[0] = "docsvg mcp".into();
        return mcp(McpCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "prompt") {
        arguments.remove(1);
        arguments[0] = "docsvg prompt".into();
        return prompt(PromptCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "check") {
        arguments.remove(1);
        arguments[0] = "docsvg check".into();
        return check(CheckCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "media") {
        arguments.remove(1);
        arguments[0] = "docsvg media".into();
        return media(MediaCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "condition") {
        arguments.remove(1);
        arguments[0] = "docsvg condition".into();
        return condition(ConditionCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "library") {
        arguments.remove(1);
        arguments[0] = "docsvg library".into();
        return library(LibraryCli::parse_from(arguments));
    }
    convert(Cli::parse_from(arguments))
}

fn formats(cli: FormatsCli) -> anyhow::Result<()> {
    let catalog: FormatCatalog =
        serde_json::from_str(include_str!("../site/assets/data/formats.json"))?;
    let Some(query) = cli.query.as_ref().map(|query| query.to_lowercase()) else {
        println!("Format categories (search with `docsvg formats QUERY`):");
        for category in &catalog.categories {
            let name = category.name.get(&cli.lang).unwrap_or(&category.id);
            println!("  {name}: {} formats", category.items.len());
        }
        return Ok(());
    };

    let mut count = 0;
    for category in &catalog.categories {
        let name = category.name.get(&cli.lang).unwrap_or(&category.id);
        let category_matches =
            category.id.to_lowercase().contains(&query) || name.to_lowercase().contains(&query);
        for item in &category.items {
            if !category_matches
                && !item.ext.to_lowercase().contains(&query)
                && !item
                    .keywords
                    .iter()
                    .any(|keyword| keyword.to_lowercase().contains(&query))
            {
                continue;
            }
            let forward = item.forward.as_deref().unwrap_or("-");
            let reverse = item.reverse.as_deref().unwrap_or("-");
            println!(
                "{}  |  to SVG: {forward}  |  from SVG: {reverse}  |  {name}",
                item.ext
            );
            if cli.details
                && let Some(note) = item.note.get(&cli.lang)
            {
                println!("  {note}");
            }
            count += 1;
        }
    }
    if count == 0 {
        anyhow::bail!("no supported formats match {query:?}");
    }
    println!("{count} format(s) matched. A = faithful, B = traced, C = rebuilt; - = unavailable.");
    Ok(())
}

fn convert(cli: Cli) -> anyhow::Result<()> {
    let options = cli.convert.options();
    let report = convert_path(&cli.input, &cli.output, &options).with_context(|| {
        format!(
            "failed to convert {} into {}",
            cli.input.display(),
            cli.output.display()
        )
    })?;
    if cli.json {
        write_json_report(&report)?;
    } else {
        println!(
            "converted {} {} page(s) to {} in {} ms",
            report.source_format, report.page_count, report.output_directory, report.elapsed_ms
        );
        if !report.warnings.is_empty() {
            eprintln!(
                "completed with {} distinct warning(s); see conversion.json",
                report.warnings.len()
            );
        }
    }
    Ok(())
}

fn reverse(cli: ReverseCli) -> anyhow::Result<()> {
    let options = ReverseOptions {
        max_input_bytes: cli.max_input_mib.saturating_mul(1024 * 1024),
        max_pages: cli.max_pages,
        editable: cli.editable,
    };
    let report = svg_to_document(&cli.input, &cli.output, &options).with_context(|| {
        format!(
            "failed to package {} into {}",
            cli.input.display(),
            cli.output.display()
        )
    })?;
    if cli.json {
        write_json_report(&report)?;
    } else {
        println!(
            "packaged {} SVG page(s) into {} ({})",
            report.page_count, report.output, report.output_format
        );
        for warning in &report.warnings {
            eprintln!("warning: {warning}");
        }
    }
    Ok(())
}

fn mcp(cli: McpCli) -> anyhow::Result<()> {
    let roots = if cli.roots.is_empty() {
        vec![std::env::current_dir()?]
    } else {
        cli.roots
    };
    for root in &roots {
        if !root.is_dir() {
            anyhow::bail!("--root {} is not a folder", root.display());
        }
    }
    let library = match cli.library {
        Some(root) => root,
        None => document_svg::library::Library::default_root()?,
    };
    let stdin = std::io::stdin();
    document_svg::mcp::serve(
        &document_svg::mcp::McpOptions {
            roots,
            library: document_svg::library::Library::open(library),
            convert: cli.convert.options(),
        },
        stdin.lock(),
        std::io::stdout().lock(),
    )?;
    Ok(())
}

fn prompt(cli: PromptCli) -> anyhow::Result<()> {
    use document_svg::prompt::{
        PromptFormat, PromptMode, PromptOptions, build, load_pages, parse_pages, render,
    };
    if cli.prompt_precision > 6 {
        anyhow::bail!("--prompt-precision must be between 0 and 6");
    }
    let pages = cli.pages.as_deref().map(parse_pages).transpose()?;
    let loaded = load_pages(&cli.input, &cli.convert.options())
        .with_context(|| format!("failed to read {}", cli.input.display()))?;
    let options = PromptOptions {
        mode: PromptMode::from_name(&cli.mode)
            .expect("the argument parser accepts only known modes"),
        precision: cli.prompt_precision,
        pages,
        max_tokens: cli.max_tokens,
        keep_audio: cli.keep_audio,
    };
    let bundle = build(
        &loaded.source,
        loaded.source_format,
        &loaded.pages,
        loaded.warnings,
        &options,
    )?;
    let text = render(
        &bundle,
        PromptFormat::from_name(&cli.format)
            .expect("the argument parser accepts only known formats"),
    )?;
    match &cli.output {
        Some(path) => std::fs::write(path, &text)
            .with_context(|| format!("failed to write {}", path.display()))?,
        None => {
            use std::io::Write;
            std::io::stdout().write_all(text.as_bytes())?;
        }
    }
    eprintln!(
        "{} of {} page(s), about {} tokens{}",
        bundle.pages.len(),
        bundle.page_count,
        bundle.approx_tokens,
        if bundle.omitted.is_empty() {
            String::new()
        } else {
            format!(
                "; {} page(s) left out to fit --max-tokens",
                bundle.omitted.len()
            )
        }
    );
    Ok(())
}

fn check(cli: CheckCli) -> anyhow::Result<()> {
    let mut files = Vec::new();
    for input in &cli.inputs {
        if input.is_dir() {
            files.extend(document_svg::prompt::page_files(input)?);
        } else {
            files.push(input.clone());
        }
    }
    if (cli.png.is_some() || cli.reference.is_some() || cli.before.is_some()) && files.len() != 1 {
        anyhow::bail!(
            "--png, --reference and --before take one SVG; {} were given",
            files.len()
        );
    }
    let mut results = Vec::new();
    let mut unreadable = false;
    // The first file as text, expanded from SVGZ, for --before, --png and
    // --reference.
    let mut first: Option<String> = None;
    for file in &files {
        let bytes = match std::fs::read(file) {
            Ok(bytes) if document_svg::svgz::is_compressed(&bytes) => {
                document_svg::svgz::decompress(&bytes, MAX_TRANSFORM_INPUT_BYTES)
                    .map_err(anyhow::Error::from)
            }
            Ok(bytes) => Ok(bytes),
            Err(error) => Err(error.into()),
        };
        match bytes {
            Ok(bytes) => {
                if first.is_none() {
                    first = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
                results.push((file, Some(document_svg::check::check_svg(&bytes))))
            }
            Err(error) => {
                eprintln!("{}: {error}", file.display());
                unreadable = true;
                results.push((file, None));
            }
        }
    }
    let old = cli.before.as_deref().map(read_svg_text).transpose()?;
    let edits = match &old {
        Some(old) => {
            let new = first.clone().unwrap_or_default();
            let edits = document_svg::check::compare_edits(old, &new);
            if let Some(Some(report)) = results.first_mut().map(|(_, report)| report.as_mut()) {
                // The new file's repeated ids are already findings; the old
                // file's are worth a word, since only its first was compared.
                for id in &edits.duplicates {
                    if !report.issues.iter().any(|issue| {
                        issue.kind == "duplicate-id" && issue.subject.as_deref() == Some(id)
                    }) {
                        report.issues.push(document_svg::check::CheckIssue {
                            kind: "duplicate-id",
                            message: format!("the id {id} is used by more than one element in one of the files; only the first was compared"),
                            subject: Some(id.clone()),
                        });
                    }
                }
                // An unparsable file or an ambiguous id leaves the edits
                // unverified: empty lists are not a pass.
                if let Some(message) = &edits.comparison_issue {
                    report.issues.push(document_svg::check::CheckIssue {
                        kind: "edit-unverified",
                        message: message.clone(),
                        subject: None,
                    });
                }
            }
            if !cli.allow.is_empty()
                && let Some(Some(report)) = results.first_mut().map(|(_, report)| report.as_mut())
            {
                let allowed = |id: &String| cli.allow.iter().any(|allowed| allowed == id);
                for (id, what) in edits.changed.iter().filter(|(id, _)| !allowed(id)) {
                    report.issues.push(document_svg::check::CheckIssue {
                        kind: "unexpected-edit",
                        message: format!(
                            "{id} changed ({}) but was not to be edited",
                            what.join(", ")
                        ),
                        subject: Some(id.clone()),
                    });
                }
                for (id, how) in edits
                    .added
                    .iter()
                    .map(|id| (id, "added"))
                    .chain(edits.removed.iter().map(|id| (id, "removed")))
                    .filter(|(id, _)| !allowed(id))
                {
                    report.issues.push(document_svg::check::CheckIssue {
                        kind: "unexpected-edit",
                        message: format!("{id} was {how} but was not to be edited"),
                        subject: Some(id.clone()),
                    });
                }
            }
            Some(edits)
        }
        None => None,
    };
    let protected = match (&old, cli.protect) {
        (Some(old), true) => {
            let report = document_svg::check::compare_protected(
                old,
                first.as_deref().unwrap_or_default(),
                &document_svg::check::ProtectOptions {
                    approved: cli.approve.clone(),
                    tolerance: cli.protect_tolerance,
                },
            );
            if let Some(Some(findings)) = results.first_mut().map(|(_, report)| report.as_mut()) {
                use document_svg::check::Preservation;
                match (&report.status, &report.preservation) {
                    (Preservation::Unverified, _) => {
                        findings.issues.push(document_svg::check::CheckIssue {
                            kind: "protection-unverified",
                            message: report
                                .unverified
                                .clone()
                                .unwrap_or_else(|| "the render check was not made".into()),
                            subject: None,
                        });
                    }
                    (Preservation::Changed, Some(kept)) => {
                        findings.issues.push(document_svg::check::CheckIssue {
                            kind: "protected-change",
                            message: format!(
                                "{} of {} protected pixel(s) changed outside the approved regions{}",
                                kept.changed_pixels,
                                kept.pixels,
                                kept.damage
                                    .map(|rect| format!(", within {}", describe_rect(&rect)))
                                    .unwrap_or_default()
                            ),
                            subject: None,
                        });
                    }
                    _ => {}
                }
            }
            Some(report)
        }
        _ => None,
    };
    let issues: usize = results
        .iter()
        .filter_map(|(_, report)| report.as_ref())
        .map(|report| report.issues.len())
        .sum();
    // A file that moves or plays sound is drawn as its still frame: the
    // renderer refuses scripts and animation elements.
    let moment = cli.at.unwrap_or(0.0);
    if !moment.is_finite() || moment < 0.0 {
        anyhow::bail!("--at is a number of seconds from 0");
    }
    let still = results
        .first()
        .and_then(|(_, report)| report.as_ref())
        .filter(|report| report.layers.is_media() || report.layers.scripts > 0 || cli.at.is_some())
        .and(first.as_deref())
        .map(|svg| document_svg::timeline::drawable(svg, moment));
    let staging = tempfile::tempdir()?;
    let drawable = match (&still, &first) {
        (Some((svg, _)), _) | (None, Some(svg)) => {
            let path = staging.path().join("still.svg");
            std::fs::write(&path, svg)?;
            path
        }
        (None, None) => files[0].clone(),
    };
    let similarity = match &cli.reference {
        Some(reference) => {
            match compare_with_reference(&drawable, reference, cli.diff.as_deref()) {
                Ok(score) => Some(score),
                Err(error) => {
                    eprintln!("could not compare with {}: {error:#}", reference.display());
                    unreadable = true;
                    None
                }
            }
        }
        None => None,
    };
    let svg_tokens = similarity
        .as_ref()
        .and(first.as_deref())
        .map(document_svg::prompt::approx_tokens);
    if cli.json {
        let list: Vec<_> = results
            .iter()
            .map(|(file, report)| {
                let mut item = serde_json::json!({"file": file, "report": report});
                if let Some(edits) = &edits {
                    item["edits"] = serde_json::to_value(edits).unwrap_or_default();
                }
                if let Some(protected) = &protected {
                    item["protected"] = serde_json::to_value(protected).unwrap_or_default();
                }
                if let Some((score, alpha)) = &similarity {
                    item["similarity"] = serde_json::json!({
                        "reference": cli.reference,
                        "pixels": score.pixels,
                        "alpha": alpha,
                        "structure": score.structure,
                        "edges": score.edges,
                        "notes": score.notes,
                        "width": score.width,
                        "height": score.height,
                        "svg_tokens": svg_tokens,
                    });
                    if let Some((_, notes)) = &still {
                        item["similarity"]["frame"] = serde_json::json!({
                            "at_seconds": moment,
                            "notes": notes,
                        });
                    }
                }
                item
            })
            .collect();
        write_json_report(&list)?;
    } else {
        for (file, report) in &results {
            let Some(report) = report else { continue };
            if report.ok() {
                println!(
                    "{}: ok ({} elements, {} lines of text)",
                    file.display(),
                    report.elements,
                    report.text_lines
                );
            }
            if report.layers.is_media() {
                println!(
                    "{}: media: {}; a PNG, PDF or Office copy is one still frame with no sound",
                    file.display(),
                    report.layers.summary()
                );
            }
            for issue in &report.issues {
                match &issue.subject {
                    Some(subject) => println!(
                        "{}: {}: {} [{subject}]",
                        file.display(),
                        issue.kind,
                        issue.message
                    ),
                    None => println!("{}: {}: {}", file.display(), issue.kind, issue.message),
                }
            }
        }
    }
    if !cli.json
        && let (Some((score, alpha)), Some(reference)) = (&similarity, &cli.reference)
    {
        println!(
            "{}: similarity to {}: pixels {:.3}, structure {:.3}, edges {:.3}, alpha {:.3} at {} x {}; the SVG is about {} tokens{}",
            files[0].display(),
            reference.display(),
            score.pixels,
            score.structure,
            score.edges,
            alpha,
            score.width,
            score.height,
            svg_tokens.unwrap_or(0),
            cli.diff
                .as_ref()
                .map(|diff| format!("; differences in red in {}", diff.display()))
                .unwrap_or_default()
        );
    }
    if !cli.json
        && let (Some(edits), Some(before)) = (&edits, &cli.before)
    {
        let mut parts = Vec::new();
        if !edits.changed.is_empty() {
            parts.push(format!(
                "changed {}",
                edits
                    .changed
                    .iter()
                    .map(|(id, what)| format!("{id} ({})", what.join(", ")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !edits.added.is_empty() {
            parts.push(format!("added {}", edits.added.join(", ")));
        }
        if !edits.removed.is_empty() {
            parts.push(format!("removed {}", edits.removed.join(", ")));
        }
        parts.push(format!("{} unchanged", edits.unchanged));
        println!(
            "{}: edits since {}: {}",
            files[0].display(),
            before.display(),
            parts.join("; ")
        );
    }
    if !cli.json
        && let (Some(protected), Some(before)) = (&protected, &cli.before)
    {
        use document_svg::check::Preservation;
        let name = files[0].display();
        let verdict = match (&protected.status, &protected.preservation) {
            (Preservation::Unverified, _) | (_, None) => format!(
                "unverified: {}",
                protected.unverified.as_deref().unwrap_or("not checked")
            ),
            (status, Some(kept)) => format!(
                "{}: {} of {} protected pixel(s) changed{} (tolerance {})",
                if *status == Preservation::Preserved {
                    "preserved"
                } else {
                    "changed"
                },
                kept.changed_pixels,
                kept.pixels,
                kept.damage
                    .map(|rect| format!(" within {}", describe_rect(&rect)))
                    .unwrap_or_default(),
                protected.tolerance
            ),
        };
        println!(
            "{name}: protected render check against {}: {verdict}",
            before.display()
        );
        if let Some(requested) = &protected.requested_change {
            println!(
                "{name}: requested change: {} of {} approved pixel(s) changed{}",
                requested.changed_pixels,
                requested.pixels,
                requested
                    .damage
                    .map(|rect| format!(" within {}", describe_rect(&rect)))
                    .unwrap_or_default()
            );
        }
        for note in &protected.notes {
            println!("{name}: protect note: {note}");
        }
    }
    if !cli.json
        && let Some((score, _)) = &similarity
    {
        if let Some((_, notes)) = &still {
            println!(
                "{}: similarity uses the drawn frame at {moment} s, without scripts or audio",
                files[0].display()
            );
            for note in notes {
                println!("{}: frame note: {note}", files[0].display());
            }
        }
        for note in &score.notes {
            println!("{}: note: {note}", files[0].display());
        }
    }
    // Draw after reporting, so the findings are shown even when the SVG is
    // one the renderer refuses (it refuses scripts and external references).
    if let Some(png) = &cli.png {
        match svg_to_document(&drawable, png, &ReverseOptions::default()) {
            Ok(_) if !cli.json && still.is_some() => {
                println!(
                    "drew {} as the frame at {moment} s, without its scripts and audio",
                    png.display()
                );
                if similarity.is_none() {
                    for note in still.iter().flat_map(|(_, notes)| notes) {
                        println!("note: {note}");
                    }
                }
            }
            Ok(_) if !cli.json => println!("drew {}", png.display()),
            Ok(_) => {}
            Err(error) => {
                eprintln!("could not draw {}: {error}", png.display());
                unreadable = true;
            }
        }
    }
    if unreadable {
        std::process::exit(2);
    }
    if issues > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// A page rectangle as x,y,width,height, as --approve takes it.
fn describe_rect(rect: &document_svg::check::PageRect) -> String {
    format!("{},{},{},{}", rect.x, rect.y, rect.width, rect.height)
}

/// An SVG or SVGZ file as text.
fn read_svg_text(path: &std::path::Path) -> anyhow::Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let bytes = if document_svg::svgz::is_compressed(&bytes) {
        document_svg::svgz::decompress(&bytes, MAX_TRANSFORM_INPUT_BYTES)?
    } else {
        bytes
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn media(cli: MediaCli) -> anyhow::Result<()> {
    use document_svg::codeaudio::{DecodeOptions, decode, wav};
    let svg = read_svg_text(&cli.input)?;
    let (layers, problems) = document_svg::layers::inspect(&svg);
    let scene = document_svg::timeline::Scene::parse(&svg)
        .with_context(|| format!("failed to read {}", cli.input.display()))?;
    let sound = if layers.has_audio() {
        match decode(
            &svg,
            DecodeOptions {
                background: !cli.no_background,
                limit_peaks: true,
            },
        ) {
            Ok(decoded) => Some(decoded),
            Err(error) => {
                eprintln!(
                    "{}: the audio cannot be decoded: {error}",
                    cli.input.display()
                );
                None
            }
        }
    } else {
        None
    };
    // Where speech or other main sound is, without the background noise.
    let main = sound.as_ref().and_then(|_| {
        decode(
            &svg,
            DecodeOptions {
                background: false,
                limit_peaks: false,
            },
        )
        .ok()
    });
    let sounding = main
        .as_ref()
        .map(|decoded| decoded.sounding(-45.0, 0.15))
        .unwrap_or_default();
    if let (Some(path), Some(decoded)) = (&cli.wav, &sound) {
        std::fs::write(path, wav(decoded))
            .with_context(|| format!("failed to write {}", path.display()))?;
    } else if cli.wav.is_some() {
        anyhow::bail!("{} has no sound to write", cli.input.display());
    }
    let length = [layers.motion_seconds, sound.as_ref().map(|d| d.seconds())]
        .into_iter()
        .flatten()
        .fold(0.0, f64::max);
    let mut times: Vec<f64> = cli.at.clone();
    if let Some(every) = cli.every {
        if !(every.is_finite() && every > 0.0) {
            anyhow::bail!("--every is a number of seconds above 0");
        }
        let count = ((length / every).floor() as usize + 1).min(MAX_FRAMES);
        times = (0..count).map(|i| i as f64 * every).collect();
    }
    if cli.frames.is_some() && times.is_empty() {
        times.push(0.0);
    }
    if times.iter().any(|t| !t.is_finite() || *t < 0.0) {
        anyhow::bail!("frame times are seconds from 0");
    }
    if times.len() > MAX_FRAMES {
        anyhow::bail!("at most {MAX_FRAMES} frames are drawn at once");
    }
    let mut written = Vec::new();
    let mut notes: Vec<String> = scene.notes().to_vec();
    if let Some(folder) = &cli.frames {
        std::fs::create_dir_all(folder)?;
        let staging = tempfile::tempdir()?;
        for (i, t) in times.iter().enumerate() {
            let frame = scene.frame(*t);
            for note in frame.notes {
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
            let still = staging.path().join("frame.svg");
            std::fs::write(&still, document_svg::layers::still_frame(&frame.svg).0)?;
            let png = folder.join(format!("frame-{:04}-{t:.3}s.png", i + 1));
            // A frame drawn by an earlier run is drawn again.
            if png.is_file() {
                std::fs::remove_file(&png)?;
            }
            svg_to_document(&still, &png, &ReverseOptions::default())
                .with_context(|| format!("failed to draw the frame at {t} s"))?;
            written.push((*t, png));
        }
    }
    if let Some(decoded) = &sound {
        notes.extend(decoded.notes.iter().cloned());
    }
    if cli.json {
        let report = serde_json::json!({
            "file": cli.input,
            "layers": layers,
            "audio_problems": problems.iter().map(|p| &p.message).collect::<Vec<_>>(),
            "sound": sound.as_ref().map(|d| serde_json::json!({
                "seconds": d.seconds(),
                "rate": d.rate,
                "frames": d.frames,
                "coefficients": d.coefficients,
                "bands": d.bands,
                "background": d.background,
                "scale": d.scale,
                "peak": d.peak,
                "sounding": sounding,
                "wav": cli.wav,
            })),
            "frames": written.iter().map(|(t, path)| serde_json::json!({"seconds": t, "png": path})).collect::<Vec<_>>(),
            "notes": notes,
        });
        return write_json_report(&report);
    }
    let name = cli.input.display();
    if !layers.is_media() {
        println!("{name}: a still picture: nothing moves and nothing plays");
    } else {
        println!("{name}: {}", layers.summary());
    }
    for caption in &layers.captions {
        println!(
            "{name}: caption {:.2}-{:.2} s: {}",
            caption.start, caption.end, caption.text
        );
    }
    if let Some(decoded) = &sound {
        let spans = sounding
            .iter()
            .map(|(a, b)| format!("{a:.2}-{b:.2} s"))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "{name}: sound {:.2} s at {} Hz, {} frame(s), {} coefficient(s), {} band(s); heard at {}",
            decoded.seconds(),
            decoded.rate,
            decoded.frames,
            decoded.coefficients,
            decoded.bands,
            if spans.is_empty() {
                "no time above -45 dBFS".to_string()
            } else {
                spans
            }
        );
        if decoded.scale < 1.0 {
            println!(
                "{name}: the peaks reached {:.2}, so the whole sound was scaled by {:.2}",
                decoded.peak, decoded.scale
            );
        }
    }
    for problem in &problems {
        println!("{name}: audio-code: {}", problem.message);
    }
    if let (Some(path), Some(_)) = (&cli.wav, &sound) {
        println!("wrote {}", path.display());
    }
    if let Some(folder) = &cli.frames {
        println!("drew {} frame(s) in {}", written.len(), folder.display());
    }
    for note in &notes {
        println!("note: {note}");
    }
    Ok(())
}

/// Draw `svg` and compare the drawing with `reference`, writing the
/// difference image to `diff` when asked.
fn compare_with_reference(
    svg: &std::path::Path,
    reference: &std::path::Path,
    diff: Option<&std::path::Path>,
) -> anyhow::Result<(document_svg::similarity::Similarity, f64)> {
    let target = document_svg::similarity::open_reference(reference).map_err(anyhow::Error::msg)?;
    let staging = tempfile::tempdir()?;
    let png = staging.path().join("drawing.png");
    svg_to_document(svg, &png, &ReverseOptions::default())
        .with_context(|| format!("failed to draw {}", svg.display()))?;
    let drawing = image::open(&png)?.to_rgba8();
    let score = document_svg::similarity::compare_with_alpha(&drawing, &target)
        .context("one of the pictures is empty")?;
    if let Some(diff) = diff {
        document_svg::similarity::difference_image(&drawing, &target)
            .save(diff)
            .with_context(|| format!("failed to write {}", diff.display()))?;
    }
    Ok(score)
}

fn library(cli: LibraryCli) -> anyhow::Result<()> {
    use document_svg::library::{AddOptions, EntryLabels, Library, LibraryEntry};

    let root = match cli.library {
        Some(root) => root,
        None => Library::default_root()?,
    };
    let library = Library::open(root);
    let describe = |entry: &LibraryEntry| {
        let tags = if entry.tags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", entry.tags.join(", "))
        };
        let warnings = if entry.warning_count == 0 {
            String::new()
        } else {
            format!(", {} warning(s)", entry.warning_count)
        };
        format!(
            "{}  {}  {} {} page(s){warnings}  {}{tags}",
            entry.id, entry.converted_at, entry.source_format, entry.page_count, entry.title
        )
    };
    let print_list = |entries: &[LibraryEntry], json: bool| -> anyhow::Result<()> {
        if json {
            return write_json_report(&entries);
        }
        for entry in entries {
            println!("{}", describe(entry));
        }
        Ok(())
    };

    match cli.command {
        LibraryCommand::Add {
            input,
            title,
            tags,
            keep_source,
            refresh,
            convert,
            json,
        } => {
            let options = AddOptions {
                labels: EntryLabels {
                    title,
                    add_tags: tags,
                    remove_tags: Vec::new(),
                },
                keep_source,
                refresh,
            };
            let outcome = library
                .add(&input, &convert.options(), &options)
                .with_context(|| format!("failed to add {} to the library", input.display()))?;
            if json {
                return write_json_report(&outcome);
            }
            let verb = if outcome.reused {
                "already in the library:"
            } else {
                "added"
            };
            println!("{verb} {}", describe(&outcome.entry));
            println!("{}", outcome.directory.display());
            if outcome.entry.warning_count > 0 {
                eprintln!(
                    "{} distinct warning(s); see {}",
                    outcome.entry.warning_count,
                    outcome.directory.join("conversion.json").display()
                );
            }
        }
        LibraryCommand::List { query, json } => {
            let entries = match query {
                Some(query) => library.search(&query)?,
                None => {
                    let (entries, unreadable) = library.list()?;
                    if unreadable > 0 {
                        eprintln!(
                            "skipped {unreadable} folder(s) without a readable entry.json in {}",
                            library.root().join("entries").display()
                        );
                    }
                    entries
                }
            };
            print_list(&entries, json)?;
            if entries.is_empty() && !json {
                eprintln!("no entries in {}", library.root().display());
            }
        }
        LibraryCommand::Show { id, json } => {
            let entry = library.get(&id)?;
            if json {
                return write_json_report(&entry);
            }
            let directory = library.entry_dir(&entry.id);
            println!("{}", describe(&entry));
            println!("source: {} ({})", entry.source.path, entry.source.sha256);
            println!("folder: {}", directory.display());
            for page in &entry.pages {
                println!("  {}", directory.join(page).display());
            }
            if let Some(kept) = &entry.kept_source {
                println!("kept source: {}", directory.join(kept).display());
            }
        }
        LibraryCommand::Path { id, page } => {
            let entry = library.get(&id)?;
            let directory = library.entry_dir(&entry.id);
            match page {
                None => println!("{}", directory.display()),
                Some(number) => {
                    let Some(file) = number
                        .checked_sub(1)
                        .and_then(|index| entry.pages.get(index))
                    else {
                        anyhow::bail!(
                            "entry {} has {} page(s); there is no page {number}",
                            entry.id,
                            entry.page_count
                        );
                    };
                    println!("{}", directory.join(file).display());
                }
            }
        }
        LibraryCommand::Find { file, json } => {
            let entries = library
                .find_source(&file)
                .with_context(|| format!("failed to read {}", file.display()))?;
            print_list(&entries, json)?;
            if entries.is_empty() && !json {
                eprintln!("{} is not in the library", file.display());
                std::process::exit(1);
            }
        }
        LibraryCommand::Edit {
            id,
            title,
            tags,
            untags,
        } => {
            let entry = library.edit(
                &id,
                &EntryLabels {
                    title,
                    add_tags: tags,
                    remove_tags: untags,
                },
            )?;
            println!("{}", describe(&entry));
        }
        LibraryCommand::Export { id, output } => {
            let copied = library.export(&id, &output)?;
            println!("copied {} file(s) to {}", copied.len(), output.display());
        }
        LibraryCommand::Remove { id } => {
            let entry = library.remove(&id)?;
            println!("removed {}", describe(&entry));
        }
    }
    Ok(())
}

fn read_svg_page(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    if document_svg::svgz::is_compressed(&bytes) {
        return Ok(document_svg::svgz::decompress(
            &bytes,
            MAX_TRANSFORM_INPUT_BYTES,
        )?);
    }
    Ok(bytes)
}

fn condition(cli: ConditionCli) -> anyhow::Result<()> {
    use document_svg::condition::{
        CompositeOptions, ConditionOptions, Fit, MANIFEST_FILE, Manifest, composite, export,
    };
    match cli.command {
        ConditionCommand::Export {
            input,
            output,
            select,
            region,
            protect,
            size,
            fit,
            crop,
            padding,
            threshold,
            json,
        } => {
            let (width, height) = size
                .split_once(['x', 'X'])
                .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
                .ok_or_else(|| anyhow::anyhow!("--size {size:?} is not WIDTHxHEIGHT"))?;
            let svg = read_svg_page(&input)?;
            let options = ConditionOptions {
                select,
                regions: region,
                protect,
                width,
                height,
                fit: Fit::from_name(&fit).expect("the argument parser accepts only known fits"),
                crop,
                padding,
                threshold,
            };
            let set = export(&svg, &options, Some(&input.to_string_lossy()))
                .with_context(|| format!("failed to export conditions from {}", input.display()))?;
            set.write(&output)
                .with_context(|| format!("failed to write {}", output.display()))?;
            if json {
                write_json_report(&set.manifest)?;
            } else {
                println!(
                    "wrote {} region(s) at {} x {} to {}",
                    set.manifest.regions.len(),
                    width,
                    height,
                    output.display()
                );
                for warning in &set.manifest.warnings {
                    eprintln!("warning: {warning}");
                }
            }
        }
        ConditionCommand::Composite {
            generated,
            conditions,
            svg,
            output,
            fit,
            json,
        } => {
            let manifest_path = if conditions.is_dir() {
                conditions.join(MANIFEST_FILE)
            } else {
                conditions.clone()
            };
            let manifest = Manifest::from_json(
                &std::fs::read_to_string(&manifest_path)
                    .with_context(|| format!("failed to read {}", manifest_path.display()))?,
            )?;
            let svg_path = match svg.or_else(|| manifest.source.path.as_ref().map(PathBuf::from)) {
                Some(path) => path,
                None => anyhow::bail!("the manifest records no SVG path; pass --svg"),
            };
            let svg = read_svg_page(&svg_path)?;
            let picture = document_svg::similarity::open_reference(&generated)
                .map_err(|problem| anyhow::anyhow!(problem))?;
            let options = CompositeOptions {
                fit: fit.as_deref().and_then(Fit::from_name),
            };
            let result = composite(&svg, &manifest, &picture, &options)?;
            result
                .image
                .save_with_format(&output, image::ImageFormat::Png)
                .with_context(|| format!("failed to write {}", output.display()))?;
            if json {
                write_json_report(&result.report)?;
            } else {
                println!(
                    "laid {} protected element(s) over {} x {} into {}",
                    result.report.protected.len(),
                    result.report.width,
                    result.report.height,
                    output.display()
                );
                for warning in &result.report.warnings {
                    eprintln!("warning: {warning}");
                }
            }
        }
    }
    Ok(())
}

fn write_json_report<T: Serialize>(report: &T) -> anyhow::Result<()> {
    use std::io::Write;
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();
    serde_json::to_writer(&mut writer, report)?;
    writer.write_all(b"\n")?;
    Ok(())
}

fn transform(cli: TransformCli) -> anyhow::Result<()> {
    if cli.precision.is_some_and(|precision| precision > 12) {
        anyhow::bail!("precision must be between 0 and 12");
    }
    let mut bytes = Vec::new();
    let is_stdin = cli.input.as_os_str() == "-";
    let is_stdout = cli.output.as_os_str() == "-";

    if is_stdin {
        Read::take(
            &mut std::io::stdin(),
            MAX_TRANSFORM_INPUT_BYTES.saturating_add(1),
        )
        .read_to_end(&mut bytes)
        .context("failed to read from standard input")?;
    } else {
        let mut file = std::fs::File::open(&cli.input)
            .with_context(|| format!("failed to open {}", cli.input.display()))?;
        Read::take(&mut file, MAX_TRANSFORM_INPUT_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .with_context(|| format!("failed to read {}", cli.input.display()))?;
    }

    if bytes.len() as u64 > MAX_TRANSFORM_INPUT_BYTES {
        anyhow::bail!("SVG transform input exceeds maximum bytes ({MAX_TRANSFORM_INPUT_BYTES})");
    }
    let input_len = bytes.len();
    let was_compressed = document_svg::svgz::is_compressed(&bytes);
    if was_compressed {
        bytes = document_svg::svgz::decompress(&bytes, MAX_TRANSFORM_INPUT_BYTES)
            .context("failed to expand SVGZ input")?;
    }
    let compress_output = !is_stdout
        && cli
            .output
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("svgz"));

    let options = document_svg::TransformOptions {
        minify: cli.minify,
        monochrome: cli.monochrome,
        responsive: cli.responsive,
        precision: cli.precision,
        remove_metadata: cli.remove_metadata,
        clean_paths: cli.clean_paths,
        strip_empty_groups: cli.strip_empty_groups,
        style_classes: cli.style_classes,
    };
    // Going between SVG and SVGZ with no transform asked for is a change of
    // container only: the SVG is checked, then passed through byte for byte.
    let unchanged = !options.minify
        && options.monochrome.is_none()
        && !options.responsive
        && options.precision.is_none()
        && !options.remove_metadata
        && !options.clean_paths
        && !options.strip_empty_groups
        && !options.style_classes;
    let repackaged = was_compressed || compress_output;
    let transformed = if unchanged && repackaged {
        document_svg::transform_svg(&bytes, &options).map(|_| bytes)
    } else {
        document_svg::transform_svg(&bytes, &options)
    }
    .with_context(|| {
        format!(
            "failed to transform {}",
            if is_stdin {
                "stdin".to_string()
            } else {
                cli.input.display().to_string()
            }
        )
    })?;
    let transformed = if compress_output {
        document_svg::svgz::compress(&transformed)?
    } else {
        transformed
    };

    if is_stdout {
        use std::io::Write;
        std::io::stdout().write_all(&transformed)?;
    } else {
        // Keep an existing symlink in place while replacing its target.
        let destination = if cli.output.is_symlink() {
            cli.output.canonicalize()?
        } else {
            cli.output.clone()
        };
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write;
        temporary.write_all(&transformed)?;
        if let Ok(metadata) = std::fs::metadata(&destination) {
            temporary
                .as_file()
                .set_permissions(metadata.permissions())?;
        }
        temporary
            .persist(&destination)
            .map_err(|error| error.error)
            .with_context(|| format!("failed to write {}", cli.output.display()))?;
        println!(
            "transformed {} ({} bytes) -> {} ({} bytes)",
            cli.input.display(),
            input_len,
            cli.output.display(),
            transformed.len()
        );
    }
    Ok(())
}
