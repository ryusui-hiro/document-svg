use std::io::Read;
use std::path::PathBuf;

use anyhow::Context;
use clap::Parser;
use document_svg::{ConvertOptions, ReverseOptions, convert_path, svg_to_document};
use serde::{Deserialize, Serialize};

mod binding_cli;
mod compare_cli;
mod counterexample_cli;
mod deck_cli;
mod demonstration_cli;
mod failure_cli;
mod fwtrace_cli;
mod goal_cli;
mod grounding_cli;
mod kernel_eval_cli;
mod labelled_cli;
mod layered_cli;
mod mcp_cli;
mod motion_cli;
mod recipe_cli;
mod redraw_cli;
mod remarks_cli;
mod robotlog_cli;
mod scout_cli;
mod sdk_cli;
mod simtest_cli;
mod sketch_cli;
mod spatial_cli;
mod work_cli;
mod workcard_cli;
mod workspace_cli;

const MAX_TRANSFORM_INPUT_BYTES: u64 = 512 * 1024 * 1024;

/// The end of `docsvg --help`. A build with format plugins names one more
/// subcommand; nothing else differs.
macro_rules! after_help {
    ($more:literal) => {
        concat!(
            "Examples:\n  docsvg report.pdf --output preview/report\n  docsvg reverse preview/report --output report.pptx\n  docsvg transform diagram.svg --output small.svg --minify\n  docsvg formats pdf --details\nAlso: library prompt check media motion compose template workspace annotate recipe condition web fabricate session mcp capabilities",
            $more,
            "\n\nFormat notes: https://ryusui-hiro.github.io/document-svg/formats.html"
        )
    };
}
#[cfg(feature = "format-plugins")]
const AFTER_HELP: &str = after_help!(" plugins");
#[cfg(not(feature = "format-plugins"))]
const AFTER_HELP: &str = after_help!("");

#[derive(Debug, Parser)]
#[command(
    name = "docsvg",
    version,
    about = "Convert documents, comic archives, diagrams, CAD/CAM/3D, simulation, raster, chart, and math inputs to SVG pages",
    after_help = AFTER_HELP
)]
struct Cli {
    /// Source document, diagram, image, data, or SVG file. See the format reference for details.
    input: PathBuf,

    /// Directory that receives page-NNNN.svg and conversion.json.
    #[arg(short, long)]
    output: PathBuf,

    #[command(flatten)]
    convert: ConvertArgs,

    #[cfg(feature = "format-plugins")]
    #[command(flatten)]
    plugins: PluginArgs,

    /// Print the complete conversion report as JSON.
    #[arg(long)]
    json: bool,
}

/// Format plugins for one run (builds with the `format-plugins` feature).
/// The flags are left out of `docsvg --help`, which is kept short;
/// `docsvg plugins --help` describes them.
#[cfg(feature = "format-plugins")]
#[derive(Clone, Debug, clap::Args)]
struct PluginArgs {
    /// Load the format plugin in DIR, or every plugin in its subfolders,
    /// for this run. A plugin's commands run with your rights, without a
    /// sandbox. Repeat for more than one.
    #[arg(long = "plugin-dir", value_name = "DIR", hide = true)]
    plugin_dirs: Vec<PathBuf>,

    /// Read the input as this plugin format, without detecting it.
    #[arg(long = "format", value_name = "PLUGIN:FORMAT", hide = true)]
    format: Option<String>,

    /// Print one audit line per plugin run to standard error.
    #[arg(long, hide = true)]
    verbose: bool,
}

#[cfg(feature = "format-plugins")]
#[derive(Debug, Parser)]
#[command(
    name = "docsvg plugins",
    about = "List format plugins and why each is or is not loaded",
    after_help = "Nothing is run. The managed policy, when the machine has one, is shown first.\n\nConverting with plugins (their commands run with your rights, without a sandbox):\n  docsvg FILE --output DIR --plugin-dir DIR   load the plugin in DIR, or every plugin in its subfolders, for this run; repeatable\n  docsvg FILE --output DIR --format PLUGIN:FORMAT   read FILE as this plugin format, without detecting it\n  docsvg FILE --output DIR --verbose   print one audit line per plugin run to standard error\n\nGuide: https://ryusui-hiro.github.io/document-svg/guide-format-plugins.html"
)]
struct PluginsCli {
    /// Also judge the plugin in DIR, or every plugin in its subfolders,
    /// as a conversion with the same flag would. Repeat for more than one.
    #[arg(long = "plugin-dir", value_name = "DIR")]
    plugin_dirs: Vec<PathBuf>,

    /// Print the list as JSON.
    #[arg(long)]
    json: bool,
}

/// Options that decide how a file is converted, shared by `docsvg` and
/// `docsvg library add`.
#[derive(Clone, Debug, clap::Args)]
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

    /// Decimal places for SVG coordinates.
    #[arg(long, default_value_t = 5)]
    precision: usize,

    /// Outline the fonts embedded in PDF and Word files for maximum fidelity instead of editable text.
    #[arg(long)]
    outline_embedded_pdf_text: bool,

    /// Password of an encrypted PDF.
    #[arg(long, value_name = "PASSWORD")]
    password: Option<String>,

    /// Keep the draw.io source in each SVG, to edit again in draw.io or with
    /// `docsvg reverse`.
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
            password: self.password,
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

    /// Thickness of STL, OBJ, PLY or 3MF output in millimetres (default 3,
    /// as `docsvg fabricate`).
    #[arg(long, value_name = "MM")]
    thickness: Option<f64>,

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
    name = "docsvg compose",
    about = "Draw a visual spec (a one-page diagram as JSON) into SVG, PNG, PDF and PPTX, with a sidecar of its ids, relations and data and a report of what each format keeps editable",
    after_help = "Examples:\n  docsvg compose diagram.json --output out\n  docsvg compose diagram.json --output out --format svg,pptx --change edits.json\n  docsvg compose diagram.json --check\n  docsvg compose --schema > visual-spec-1.0.schema.json\n  docsvg compose deck deck.json --data data.json --answers answers.json --output out\n\nPictures named by path are read from the spec's folder; nothing is fetched.\n`docsvg compose deck --help` covers approval decks (name a spec file called deck as ./deck)."
)]
struct ComposeCli {
    /// Visual spec JSON file.
    #[arg(required_unless_present = "schema")]
    input: Option<PathBuf>,

    /// Folder that receives NAME.svg/.png/.pdf/.pptx, NAME.sidecar.json,
    /// NAME.spec.json (the spec as drawn) and NAME.report.json.
    #[arg(short, long, required_unless_present_any = ["schema", "check"])]
    output: Option<PathBuf>,

    /// Formats to write, comma separated: svg, png, pdf, pptx.
    #[arg(long, value_delimiter = ',', default_value = "svg,png,pdf,pptx")]
    format: Vec<String>,

    /// JSON file of changes to apply to the spec first: an array of
    /// {"op": "set_text" | "set_theme" | "add_element" | ...}. Repeatable.
    #[arg(long = "change", value_name = "FILE")]
    changes: Vec<PathBuf>,

    /// File name of the outputs, without extension.
    #[arg(long, default_value = "diagram")]
    name: String,

    /// Draw a marked placeholder for a picture that cannot be loaded, and
    /// report it, instead of refusing the spec.
    #[arg(long)]
    allow_missing_assets: bool,

    /// Only check the spec and the changes, list the findings, and exit 1
    /// when there is an error.
    #[arg(long)]
    check: bool,

    /// Print the JSON Schema of the spec and exit.
    #[arg(long)]
    schema: bool,

    /// Write the report as JSON to standard output.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg template",
    about = "Fill a production template from CSV or JSON rows and draw each record at every channel size (print, banner, social, slide) into SVG, PNG, PDF and PPTX, with a manifest of inputs, findings and what each format keeps editable",
    after_help = "Examples:\n  docsvg template render card.json --data products.csv --output out\n  docsvg template render card.json --data products.csv --output out --channel square --record A-100\n  docsvg template render card.json --data products.csv --output out --changed\n  docsvg template check card.json --data products.csv\n  docsvg template extract sheet.svg --id badge --output badge.svg\n  docsvg template schema > template-1.0.schema.json\n\nPictures named by the template are read from its folder, pictures named by a record from the data's folder; nothing is fetched."
)]
struct TemplateCli {
    #[command(subcommand)]
    command: TemplateCommand,
}

#[derive(Debug, clap::Subcommand)]
enum TemplateCommand {
    /// Draw every record (or those asked for) at every channel (or those asked
    /// for) into OUTPUT/RECORD_ID/CHANNEL.* and write OUTPUT/manifest.json.
    Render {
        /// Template JSON file.
        template: PathBuf,
        /// Rows to fill it from: .csv with a header row, or .json records.
        #[arg(long)]
        data: PathBuf,
        /// Folder that receives one folder per record and manifest.json.
        #[arg(short, long)]
        output: PathBuf,
        /// Channels to draw, comma separated. Default: all.
        #[arg(long, value_delimiter = ',')]
        channel: Vec<String>,
        /// Record ids to draw, comma separated. Default: all.
        #[arg(long, value_delimiter = ',')]
        record: Vec<String>,
        /// Formats to write, over each channel's own: svg, png, pdf, pptx.
        #[arg(long, value_delimiter = ',')]
        format: Vec<String>,
        /// Draw only the records and channels whose inputs changed since the
        /// manifest already in the output folder.
        #[arg(long)]
        changed: bool,
        /// JSON copy candidates for generated text fields:
        /// {"provider": "...", "records": {"ID": {"field": "text"}}}.
        #[arg(long, value_name = "FILE")]
        copy: Option<PathBuf>,
        /// Exit 1 when any output has a missing field, cut text, dropped
        /// list items, overflowing text, missing glyphs or an unresolved picture.
        #[arg(long)]
        strict: bool,
        /// Write the manifest as JSON to standard output.
        #[arg(long)]
        json: bool,
    },
    /// Check the template, and with --data every record, without drawing.
    Check {
        template: PathBuf,
        #[arg(long)]
        data: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        copy: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Cut one element out of an SVG drawing as a standalone picture, with the
    /// transforms of its groups and the gradients, clip paths, patterns and
    /// other definitions it refers to.
    Extract {
        /// The SVG drawing.
        source: PathBuf,
        /// The id of the element to cut out.
        #[arg(long)]
        id: String,
        /// The SVG file to write.
        #[arg(short, long)]
        output: PathBuf,
        /// Write the report as JSON to standard output.
        #[arg(long)]
        json: bool,
    },
    /// Print the JSON Schema of the template format.
    Schema,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg mcp",
    about = "Serve docsvg to an AI agent over the Model Context Protocol (standard input and output, or opt-in Streamable HTTP on loopback and a Responses API function-tool bridge)",
    after_help = "Tools: convert_document, read_pages, check_svg, render_svg, play_media, animate_svg, read_motion_video, layered_asset, compose_visual, render_template, web_page, fabricate_profile, simtest, counterexample, firmware_trace, kernel_eval, spatial_map, plan_work, library_search, capabilities,\nindex_document, validate_annotations, resolve_annotations, hit_test, draw_annotations,\nreanchor_annotations, verify_answer, compare_annotations, evaluate_bindings, read_session, validate_session, validate_recipe, plan_recipe, condition_export, condition_composite,\nworkspace_render, workspace_query, workspace_apply, validate_work_card, validate_action_sketch.\nThe server uses only the folders given with --root (default: the folder it starts in)\nand the library. Register it with an agent, for example:\n  claude mcp add docsvg -- docsvg mcp\n  codex mcp add docsvg -- docsvg mcp\n\nOpt-in transports (standard input and output stays the default):\n  DOCSVG_MCP_TOKEN=... docsvg mcp --transport http --read-only\n    Streamable HTTP at http://127.0.0.1:8765/mcp. Loopback only unless\n    --allow-non-loopback; every request needs the bearer token (a new one is\n    printed when neither DOCSVG_MCP_TOKEN nor --token-file gives one).\n  docsvg mcp --transport responses [--allow-tool NAME --call-log calls.jsonl]\n    JSON Lines for an app that calls the OpenAI Responses API itself:\n    {\"op\":\"tools\"} gives function tools, {\"op\":\"call\",\"items\":[...]} runs\n    function_call items and gives function_call_output items. Read-only\n    tools only unless --allow-tool; pictures stay behind unless --send-images.\n    {\"op\":\"video\",\"path\":...} registers an SVG that moves as a video;\n    video_read_call items naming its video_id are answered from it, with\n    sound only under --send-audio.\nWhat an app sends from these outputs leaves this computer; docsvg itself\nnever calls a model or holds an API key."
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

    #[command(flatten)]
    transport: mcp_cli::TransportArgs,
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
    name = "docsvg fabricate",
    about = "Make a plate with through holes from the closed outlines of an SVG or DXF drawing, in real units: the operation history (fabrication.json), a mesh (STL, OBJ, GLB), a DXF cutting profile and a preview, each read back and checked",
    after_help = "Examples:\n  docsvg fabricate plate.svg --output out --thickness 3 --hole 20,20,6\n  docsvg fabricate logo.svg --output out --width 120 --thickness 5 --formats stl,obj,dxf\n  docsvg fabricate part.dxf --output out --thickness 2 --unit mm\n  docsvg fabricate --plan out/fabrication.json --set thickness=5 --output out-5mm\n\nThe size comes from the drawing only when it declares one (an SVG root width in mm,\ncm or in; DXF $INSUNITS). Otherwise give --scale or --width: px and pt are not\ntaken as physical lengths unless --assume-css-units, which marks the size estimated.\nOpen contours, self-intersections, crossing contours, holes off the material and\nwalls thinner than --min-feature stop the part, with the reason in fabrication.json.\nA proposal is data (profile, extrude, hole and placement operations); code in it is\nnever run.\n\nExit status 0 when every file was written and read back within the tolerance,\n1 when the part was refused or a read-back failed."
)]
struct FabricateCli {
    /// SVG or DXF drawing whose closed outlines make the profile. Not used with --plan.
    #[arg(required_unless_present = "plan")]
    input: Option<PathBuf>,

    /// Folder that receives fabrication.json and the requested files.
    #[arg(short, long)]
    output: PathBuf,

    /// Make the part again from a fabrication.json (or the folder that holds
    /// it); the drawing is not read again.
    #[arg(long, value_name = "FILE", conflicts_with = "input")]
    plan: Option<PathBuf>,

    /// Change a parameter, such as thickness=5, width=150 or hole1.diameter=4.
    /// Repeat for more.
    #[arg(long = "set", value_name = "NAME=VALUE")]
    set: Vec<String>,

    /// Unit of the part.
    #[arg(long, default_value = "mm", conflicts_with = "plan",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::fabrication::Unit::NAMES))]
    unit: String,

    /// Part units per drawing unit.
    #[arg(long, conflicts_with_all = ["width", "plan"])]
    scale: Option<f64>,

    /// Scale the profile uniformly to this width, in part units.
    #[arg(long, conflicts_with = "plan")]
    width: Option<f64>,

    /// Take an SVG drawn in px, pt or unitless lengths at 96 px per inch.
    /// The size is then marked estimated.
    #[arg(long, conflicts_with = "plan")]
    assume_css_units: bool,

    /// Plate thickness, in part units.
    #[arg(long, default_value_t = 3.0, conflicts_with = "plan")]
    thickness: f64,

    /// A round through hole at X,Y (part frame, from the origin) of diameter D.
    /// Repeat for more.
    #[arg(long = "hole", value_name = "X,Y,D", conflicts_with = "plan")]
    holes: Vec<document_svg::fabrication::HoleSpec>,

    /// Which point of the profile is the origin.
    #[arg(long, default_value = "bbox-min", conflicts_with = "plan",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::fabrication::Origin::NAMES))]
    origin: String,

    /// Largest deviation accepted, in part units. Default 0.01 mm.
    #[arg(long, conflicts_with = "plan")]
    tolerance: Option<f64>,

    /// Thinnest wall, narrowest gap and smallest hole accepted, in part units;
    /// 0 turns the check off. Default 0.5 mm.
    #[arg(long, conflicts_with = "plan")]
    min_feature: Option<f64>,

    /// Turn the finished part this many degrees about +z.
    #[arg(long, value_name = "DEGREES", conflicts_with = "plan")]
    rotate: Option<f64>,

    /// Leave out open contours, text, images, splines and blocks, listing them,
    /// instead of refusing.
    #[arg(long, conflicts_with = "plan")]
    skip_unusable: bool,

    /// Files to write: stl, stl-ascii, obj, dxf, svg, glb, 3mf. Default stl,dxf,svg.
    /// glb (only when listed) is one glTF 2.0 mesh in metres, Y up, with the
    /// part ID and pointers into fabrication.json; it is not parametric CAD.
    /// 3mf is the mesh as a 3MF package that declares the part's unit, for
    /// 3D printer slicers.
    #[arg(long, value_delimiter = ',',
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::fabrication::ExportFormat::NAMES))]
    formats: Vec<String>,

    /// A proposal (JSON: origin, prompt, summary, parameters, operations) to
    /// record beside the plan.
    #[arg(long, value_name = "FILE")]
    proposal: Option<PathBuf>,

    /// Use the proposal's parameters and operations instead of the plan's.
    #[arg(long, requires = "proposal")]
    accept_proposal: bool,

    /// Write the whole fabrication document as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg web",
    about = "Build a responsive web page from one page of a document: native HTML headings, paragraphs, lists, links and figures, a mobile-first style sheet that reflows at the widths you give, the document's pictures and drawings as assets, and web.json recording what was used, estimated, missing or left open",
    after_help = "Examples:\n  docsvg web deck.pptx --page 2 --widths 375,768,1280 --output site/launch\n  docsvg web deck.pptx --behavior behavior.json --output site/launch\n  docsvg web validate candidate/ --project site/launch/web.json\n\nButton-like parts whose behaviour is not in the document or in --behavior are\nshown as text and listed as unimplemented. Nothing in the document is run or\nfetched; the page has no script. Schema: schemas/web-page-1.0.schema.json"
)]
struct WebCli {
    /// Source document: PDF, PPTX, DOCX or any other input docsvg converts.
    input: PathBuf,

    /// Folder for index.html, styles.css, assets/ and web.json. It must not
    /// exist or be empty.
    #[arg(short, long)]
    output: PathBuf,

    /// Viewport widths in CSS pixels to lay the page out and check it at.
    #[arg(long, value_name = "PX,PX", value_delimiter = ',', default_values_t = document_svg::web::DEFAULT_WIDTHS)]
    widths: Vec<u32>,

    /// Page of the document to use, from 1.
    #[arg(long, default_value_t = 1)]
    page: usize,

    /// Behaviour specification (JSON): where buttons and links go, what
    /// forms send, text alternatives for figures.
    #[arg(long, value_name = "FILE")]
    behavior: Option<PathBuf>,

    /// Language of the text, such as en or ja. Detected when omitted.
    #[arg(long)]
    lang: Option<String>,

    /// Page title. The document's title or first heading when omitted.
    #[arg(long)]
    title: Option<String>,

    /// Write web.json to standard output as well.
    #[arg(long)]
    json: bool,

    #[command(flatten)]
    convert: ConvertArgs,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg web validate",
    about = "Check HTML and CSS written for a page (by hand, another tool or a model) against the page's web.json: text, numbers, links and figures kept, native named headings and links, no script, nothing positioned out of the flow, no button without a behaviour"
)]
struct WebValidateCli {
    /// Folder with the candidate's index.html, style sheets and assets/.
    candidate: PathBuf,

    /// The web.json of `docsvg web` for the same page.
    #[arg(long)]
    project: PathBuf,

    /// Write the findings as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Parser)]
#[command(
    name = "docsvg capabilities",
    about = "Say what this build can do: operations, input and output formats, limits and error codes, per runtime",
    after_help = "Examples:\n  docsvg capabilities\n  docsvg capabilities --json\n  docsvg capabilities --runtime wasm --json\n\nThe JSON follows schemas/sdk-capabilities.schema.json. Anything not listed as\nsupported, approximate or optional is not available in that runtime."
)]
struct CapabilitiesCli {
    /// Runtime to describe: native, node, python, wasm, cli or mcp.
    #[arg(long, default_value = "cli",
          value_parser = clap::builder::PossibleValuesParser::new(document_svg::capabilities::Runtime::NAMES))]
    runtime: String,

    /// Write the complete table as JSON.
    #[arg(long)]
    json: bool,
}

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
    name = "docsvg inspect-p21",
    about = "Inspect SXF / AP202 sheet metadata and entity counts without rendering or certifying a drawing"
)]
struct InspectP21Cli {
    /// One Part 21 drawing (ASSOCIATIVE_DRAUGHTING), at most 64 MiB.
    input: PathBuf,
    /// Include source literals, possibly hidden or unused; not OCR. Requires --json.
    #[arg(long, requires = "json", conflicts_with = "polyline_preview")]
    text: bool,
    /// Write a limited, visibly marked sheet polyline inspection (not a drawing).
    #[arg(long, value_name = "DIR")]
    polyline_preview: Option<PathBuf>,
    /// Write a machine-readable inventory instead of a summary.
    #[arg(long)]
    json: bool,
}

fn inspect_p21(cli: InspectP21Cli) -> anyhow::Result<()> {
    use document_svg::cad::sxf;
    let mut data = Vec::new();
    std::fs::File::open(&cli.input)
        .with_context(|| format!("cannot open {}", cli.input.display()))?
        .take(sxf::MAX_P21_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if cli.text {
        let report = sxf::inspect_text(&data)?;
        serde_json::to_writer_pretty(std::io::stdout().lock(), &report)?;
        println!();
        return Ok(());
    }
    if let Some(dir) = cli.polyline_preview {
        const FILE: &str = "p21-limited-polyline-inspection.svg";
        let (report, page) = sxf::inspect_polylines(&data)?;
        std::fs::create_dir_all(&dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        document_svg::svg::write_page(&page, temp.as_file_mut(), Default::default())?;
        let dest = dir.join(FILE);
        temp.persist_noclobber(&dest).with_context(|| {
            format!(
                "cannot create {}; choose a fresh output directory",
                dest.display()
            )
        })?;
        if cli.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "inspection":"limited_sheet_polylines",
                    "rendering":"unsupported",
                    "file":FILE,
                    "warnings":page.warnings,
                    "sheet":report.sheets[0],
                    "source_space":page.source_space,
                    "components":report.components,
                }))?
            );
        } else {
            println!("{}: {}", page.title, dest.display());
            println!("{}", page.description);
        }
        return Ok(());
    }
    let report = sxf::inspect_p21(&data)?;
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!(
        "{}: inventory only; rendering unsupported. No scale or visibility inferred.",
        report.schema
    );
    println!(
        "{} instances, {} sheets, {} layer assignments",
        report.instances,
        report.sheets.len(),
        report
            .components
            .get("PRESENTATION_LAYER_ASSIGNMENT")
            .copied()
            .unwrap_or(0)
    );
    for sheet in report.sheets {
        let extent = sheet.extent.map_or_else(
            || "unknown extent".to_owned(),
            |[x, y]| format!("{x} x {y}"),
        );
        println!(
            "Sheet {}: {extent} {}",
            sheet.id,
            sheet.unit.unwrap_or("(unit unknown)")
        );
    }
    println!(
        "Use --json for component counts. For a preview, export PDF or DXF from a compatible viewer."
    );
    Ok(())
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

    /// Also list the formats of the plugin in DIR, or of every plugin in
    /// its subfolders. Repeat for more than one.
    #[cfg(feature = "format-plugins")]
    #[arg(long = "plugin-dir", value_name = "DIR")]
    plugin_dirs: Vec<PathBuf>,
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
    } else if arguments.get(1).is_some_and(|arg| arg == "inspect-p21") {
        arguments.remove(1);
        arguments[0] = "docsvg inspect-p21".into();
        return inspect_p21(InspectP21Cli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "formats") {
        arguments.remove(1);
        arguments[0] = "docsvg formats".into();
        return formats(FormatsCli::parse_from(arguments));
    } else if cfg!(feature = "format-plugins")
        && arguments.get(1).is_some_and(|arg| arg == "plugins")
    {
        #[cfg(feature = "format-plugins")]
        {
            arguments.remove(1);
            arguments[0] = "docsvg plugins".into();
            return plugins(PluginsCli::parse_from(arguments));
        }
    } else if arguments.get(1).is_some_and(|arg| arg == "compose")
        && arguments.get(2).is_some_and(|arg| arg == "deck")
    {
        arguments.drain(1..3);
        arguments[0] = "docsvg compose deck".into();
        return deck_cli::run(deck_cli::DeckCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "compose") {
        arguments.remove(1);
        arguments[0] = "docsvg compose".into();
        return compose(ComposeCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "template") {
        arguments.remove(1);
        arguments[0] = "docsvg template".into();
        return template(TemplateCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "capabilities") {
        arguments.remove(1);
        arguments[0] = "docsvg capabilities".into();
        return capabilities(CapabilitiesCli::parse_from(arguments));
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
    } else if arguments.get(1).is_some_and(|arg| arg == "layered") {
        arguments.remove(1);
        arguments[0] = "docsvg layered".into();
        return layered_cli::run(layered_cli::LayeredCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "fabricate") {
        arguments.remove(1);
        arguments[0] = "docsvg fabricate".into();
        return fabricate(FabricateCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "spatial") {
        arguments.remove(1);
        arguments[0] = "docsvg spatial".into();
        return spatial_cli::run(spatial_cli::SpatialCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "condition") {
        arguments.remove(1);
        arguments[0] = "docsvg condition".into();
        return condition(ConditionCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "motion") {
        arguments.remove(1);
        arguments[0] = "docsvg motion".into();
        return motion_cli::run(motion_cli::MotionCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "manifest") {
        arguments.remove(1);
        arguments[0] = "docsvg manifest".into();
        return sdk_cli::manifest(sdk_cli::ManifestCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "binding") {
        arguments.remove(1);
        arguments[0] = "docsvg binding".into();
        return binding_cli::run(binding_cli::BindingCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "annotate") {
        arguments.remove(1);
        arguments[0] = "docsvg annotate".into();
        return sdk_cli::annotate(sdk_cli::AnnotateCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "recipe") {
        arguments.remove(1);
        arguments[0] = "docsvg recipe".into();
        return recipe_cli::recipe(recipe_cli::RecipeCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "workcard") {
        arguments.remove(1);
        arguments[0] = "docsvg workcard".into();
        return workcard_cli::workcard(workcard_cli::WorkcardCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "session") {
        arguments.remove(1);
        arguments[0] = "docsvg session".into();
        return sdk_cli::session(sdk_cli::SessionCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "counterexample") {
        arguments.remove(1);
        arguments[0] = "docsvg counterexample".into();
        return counterexample_cli::run(counterexample_cli::CounterexampleCli::parse_from(
            arguments,
        ));
    } else if arguments.get(1).is_some_and(|arg| arg == "demonstration") {
        arguments.remove(1);
        arguments[0] = "docsvg demonstration".into();
        return demonstration_cli::run(demonstration_cli::DemonstrationCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "redraw") {
        arguments.remove(1);
        arguments[0] = "docsvg redraw".into();
        return redraw_cli::run(redraw_cli::RedrawCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "labelled") {
        arguments.remove(1);
        arguments[0] = "docsvg labelled".into();
        return labelled_cli::run(labelled_cli::LabelledCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "scout") {
        arguments.remove(1);
        arguments[0] = "docsvg scout".into();
        return scout_cli::run(scout_cli::ScoutCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "failure") {
        arguments.remove(1);
        arguments[0] = "docsvg failure".into();
        return failure_cli::run(failure_cli::FailureCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "goal") {
        arguments.remove(1);
        arguments[0] = "docsvg goal".into();
        return goal_cli::run(goal_cli::GoalCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "kernel-eval") {
        arguments.remove(1);
        arguments[0] = "docsvg kernel-eval".into();
        return kernel_eval_cli::run(kernel_eval_cli::KernelEvalCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "sketch") {
        arguments.remove(1);
        arguments[0] = "docsvg sketch".into();
        return sketch_cli::run(sketch_cli::SketchCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "simtest") {
        arguments.remove(1);
        arguments[0] = "docsvg simtest".into();
        return simtest_cli::run(simtest_cli::SimtestCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "work") {
        arguments.remove(1);
        arguments[0] = "docsvg work".into();
        return work_cli::run(work_cli::WorkCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "robotlog") {
        arguments.remove(1);
        arguments[0] = "docsvg robotlog".into();
        return robotlog_cli::run(robotlog_cli::RobotLogCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "trace") {
        arguments.remove(1);
        arguments[0] = "docsvg trace".into();
        return fwtrace_cli::run(fwtrace_cli::TraceCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "workspace") {
        arguments.remove(1);
        arguments[0] = "docsvg workspace".into();
        return workspace_cli::run(workspace_cli::WorkspaceCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "web") {
        arguments.remove(1);
        if arguments.get(1).is_some_and(|arg| arg == "validate") {
            arguments.remove(1);
            arguments[0] = "docsvg web validate".into();
            return web_validate(WebValidateCli::parse_from(arguments));
        }
        arguments[0] = "docsvg web".into();
        return web(WebCli::parse_from(arguments));
    } else if arguments.get(1).is_some_and(|arg| arg == "library") {
        arguments.remove(1);
        arguments[0] = "docsvg library".into();
        return library(LibraryCli::parse_from(arguments));
    }
    convert(Cli::parse_from(arguments))
}

fn capabilities(cli: CapabilitiesCli) -> anyhow::Result<()> {
    use document_svg::capabilities::{Runtime, Support};
    let runtime =
        Runtime::from_name(&cli.runtime).expect("the argument parser accepts only known runtimes");
    let table = document_svg::capabilities::capabilities(runtime);
    if cli.json {
        return write_json_report(&table);
    }
    let name = |support: Support| match support {
        Support::Supported => "supported",
        Support::Approximate => "approximate",
        Support::Optional => "optional",
        Support::Unsupported => "unsupported",
        Support::Unverified => "unverified",
    };
    println!(
        "{} {} (core {}, revision {}) as seen from {}; capability schema {}",
        table.package.name,
        table.package.version,
        table.core.version,
        table.core.build_revision,
        runtime.name(),
        table.schema_version
    );
    println!("Operations:");
    for operation in &table.operations {
        let entry = operation.entry_point.as_deref().unwrap_or("-");
        match operation.reason {
            Some(reason) => println!(
                "  {:<15} {:<12} {entry}  ({reason})",
                operation.id,
                name(operation.status)
            ),
            None => println!(
                "  {:<15} {:<12} {entry}",
                operation.id,
                name(operation.status)
            ),
        }
    }
    let by_path = table
        .input_formats
        .iter()
        .filter(|format| format.routes.path != Support::Unsupported)
        .count();
    let by_bytes: Vec<_> = table
        .input_formats
        .iter()
        .filter(|format| format.routes.bytes != Support::Unsupported)
        .map(|format| format.id.as_str())
        .collect();
    println!(
        "Input formats: {by_path} read by path; from memory: {}",
        if by_bytes.is_empty() {
            "none".to_string()
        } else {
            by_bytes.join(", ")
        }
    );
    let written: Vec<_> = table
        .output_formats
        .iter()
        .filter(|format| format.status != Support::Unsupported)
        .map(|format| format.id)
        .collect();
    println!(
        "Output formats: {}",
        if written.is_empty() {
            "none".to_string()
        } else {
            written.join(", ")
        }
    );
    println!("Use --json for formats, limits and error codes.");
    Ok(())
}

/// The converter with the plugins this run loads: those of `--plugin-dir`
/// and those enabled by name in a settings file. `None` when there is none,
/// which leaves the run as it is without the feature.
#[cfg(feature = "format-plugins")]
fn plugin_converter(
    plugin_dirs: &[PathBuf],
    verbose: bool,
) -> anyhow::Result<Option<document_svg::plugin::Converter>> {
    use document_svg::plugin::{AuditLog, Converter, PluginSources, load_plugins};

    let loaded = load_plugins(&PluginSources::from_environment(plugin_dirs.to_vec()))?;
    for note in &loaded.notes {
        eprintln!("note: {note}");
    }
    if loaded.plugins.is_empty() {
        return Ok(None);
    }
    // The managed policy's caps and its audit log apply to every command.
    let limits = loaded.policy.limits();
    let mut audit = AuditLog::default().stderr(verbose);
    if let Some(path) = loaded.policy.audit_log() {
        audit = audit.file(path);
    }
    let mut builder = Converter::builder();
    for plugin in &loaded.plugins {
        builder = builder
            .plugin_with(plugin, limits, &audit)
            .with_context(|| {
                format!(
                    "failed to load plugin {} from {}",
                    plugin.label(),
                    plugin.root().display()
                )
            })?;
    }
    Ok(Some(builder.build()))
}

/// The lines `docsvg formats` adds for the formats of loaded plugins.
#[cfg(feature = "format-plugins")]
fn plugin_format_lines(
    converter: &document_svg::plugin::Converter,
    query: Option<&str>,
) -> Vec<String> {
    converter
        .formats()
        .iter()
        .filter(|format| {
            let Some(query) = query else {
                return true;
            };
            let origin = format.origin().unwrap_or_default();
            "plugin".contains(query)
                || format.id().contains(query)
                || format.name().to_lowercase().contains(query)
                || origin.to_lowercase().contains(query)
                || format
                    .extensions()
                    .iter()
                    .any(|extension| format!(".{extension}").contains(query))
        })
        .map(|format| {
            let extensions = if format.extensions().is_empty() {
                "(no extension; --format only)".to_owned()
            } else {
                format
                    .extensions()
                    .iter()
                    .map(|extension| format!(".{extension}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            format!(
                "{extensions}  |  to SVG: plugin  |  from SVG: -  |  plugin {} ({}, {})",
                format.origin().unwrap_or("?"),
                format.id(),
                format.name()
            )
        })
        .collect()
}

/// `docsvg plugins`: the managed policy and every plugin the sources name
/// or hold, with whether a conversion would load it and why.
#[cfg(feature = "format-plugins")]
fn plugins(cli: PluginsCli) -> anyhow::Result<()> {
    use document_svg::plugin::{PluginSources, survey_plugins};

    let sources = PluginSources::from_environment(cli.plugin_dirs);
    let survey = survey_plugins(&sources)?;
    let policy = &survey.policy;
    let limits = policy.limits();
    let managed_path = sources
        .managed_settings
        .as_ref()
        .map(|path| path.display().to_string());
    if cli.json {
        let plugins: Vec<serde_json::Value> = survey
            .statuses
            .iter()
            .map(|status| {
                let folder = status.plugin.as_ref().map(|plugin| plugin.folder_sha256());
                let formats: Vec<serde_json::Value> = status
                    .plugin
                    .iter()
                    .flat_map(|plugin| plugin.formats())
                    .map(|format| {
                        serde_json::json!({
                            "id": format.id(),
                            "name": format.name(),
                            "extensions": format.extensions(),
                            "timeoutSeconds": format.timeout().min(limits.max_timeout).as_secs(),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "name": status.name,
                    "version": status.plugin.as_ref().and_then(|plugin| plugin.version()),
                    "origin": status.origin,
                    "enabled": status.enabled,
                    "reason": status.reason,
                    "detail": status.detail,
                    "root": status.root.as_ref().map(|root| root.display().to_string()),
                    "manifestSha256": status.plugin.as_ref().map(|plugin| plugin.manifest_sha256()),
                    "folderSha256": folder.as_ref().and_then(|folder| folder.as_ref().ok()),
                    "folderSha256Error": folder
                        .as_ref()
                        .and_then(|folder| folder.as_ref().err())
                        .map(ToString::to_string),
                    "formats": formats,
                })
            })
            .collect();
        write_json_report(&serde_json::json!({
            "managedPolicy": {
                "path": managed_path,
                "present": policy.source().is_some() || survey.policy_error.is_some(),
                "error": survey.policy_error,
                "plugins": {
                    "enabled": policy.plugins_enabled() && survey.policy_error.is_none(),
                    "allowedPluginCount": policy.allowed_count(),
                    "blockedPlugins": policy.blocked(),
                    "allowPluginDir": policy.allows_plugin_dir(),
                    "allowProjectSettings": policy.allows_project_settings(),
                    "maxTimeoutSeconds": policy.max_timeout_seconds(),
                    "maxOutputBytes": policy.max_output_bytes(),
                    "auditLog": policy.audit_log().map(|path| path.display().to_string()),
                },
            },
            "limits": {
                "timeoutSeconds": limits.max_timeout.as_secs(),
                "outputBytes": limits.max_stdout_bytes,
            },
            "plugins": plugins,
            "notes": survey.notes,
        }))?;
    } else {
        let location = managed_path.as_deref().unwrap_or("-");
        if let Some(error) = &survey.policy_error {
            println!("Managed policy: cannot be read, so no plugin is loaded");
            println!("  {error}");
        } else if policy.source().is_none() {
            println!("Managed policy: none ({location} does not exist)");
        } else {
            let unset = || "(not set)".to_owned();
            println!("Managed policy: {location}");
            println!("  plugins.enabled: {}", policy.plugins_enabled());
            println!(
                "  plugins.allowedPlugins: {}",
                policy.allowed_count().map_or_else(
                    || "(not set: every plugin that is not blocked)".to_owned(),
                    |count| format!("{count} entries")
                )
            );
            println!(
                "  plugins.blockedPlugins: {}",
                if policy.blocked().is_empty() {
                    "(none)".to_owned()
                } else {
                    policy.blocked().join(", ")
                }
            );
            println!("  plugins.allowPluginDir: {}", policy.allows_plugin_dir());
            println!(
                "  plugins.allowProjectSettings: {}",
                policy.allows_project_settings()
            );
            println!(
                "  plugins.maxTimeoutSeconds: {}",
                policy
                    .max_timeout_seconds()
                    .map_or_else(unset, |seconds| seconds.to_string())
            );
            println!(
                "  plugins.maxOutputBytes: {}",
                policy
                    .max_output_bytes()
                    .map_or_else(unset, |bytes| bytes.to_string())
            );
            println!(
                "  plugins.auditLog: {}",
                policy
                    .audit_log()
                    .map_or_else(unset, |path| path.display().to_string())
            );
        }
        if survey.statuses.is_empty() {
            println!("Plugins: none found");
        } else {
            println!("Plugins:");
        }
        for status in &survey.statuses {
            let label = status
                .plugin
                .as_ref()
                .map_or_else(|| status.name.clone(), |plugin| plugin.label());
            println!(
                "  {label}  |  {}  |  {}",
                if status.enabled {
                    "enabled"
                } else {
                    "not loaded"
                },
                status.reason
            );
            println!("    {}", status.detail);
            if let Some(plugin) = &status.plugin {
                println!("    folder: {}", plugin.root().display());
                println!("    manifest sha256: {}", plugin.manifest_sha256());
                match plugin.folder_sha256() {
                    Ok(sha256) => println!("    folder sha256: {sha256}"),
                    Err(error) => println!("    folder sha256: none ({error})"),
                }
                let formats = plugin
                    .formats()
                    .iter()
                    .map(|format| {
                        let extensions = format
                            .extensions()
                            .iter()
                            .map(|extension| format!(".{extension}"))
                            .collect::<Vec<_>>()
                            .join(" ");
                        if extensions.is_empty() {
                            format.id().to_owned()
                        } else {
                            format!("{} ({extensions})", format.id())
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                println!("    formats: {formats}");
            }
        }
    }
    if let Some(error) = &survey.policy_error {
        anyhow::bail!("{error}");
    }
    Ok(())
}

fn formats(cli: FormatsCli) -> anyhow::Result<()> {
    let catalog: FormatCatalog =
        serde_json::from_str(include_str!("../site/assets/data/formats.json"))?;
    #[cfg(feature = "format-plugins")]
    let plugins = plugin_converter(&cli.plugin_dirs, false)?;
    let Some(query) = cli.query.as_ref().map(|query| query.to_lowercase()) else {
        println!("Format categories (search with `docsvg formats QUERY`):");
        for category in &catalog.categories {
            let name = category.name.get(&cli.lang).unwrap_or(&category.id);
            println!("  {name}: {} formats", category.items.len());
        }
        #[cfg(feature = "format-plugins")]
        if let Some(converter) = &plugins {
            println!("Plugin formats (read by a plugin's command; fidelity is not rated):");
            for line in plugin_format_lines(converter, None) {
                println!("  {line}");
            }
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
    #[cfg(feature = "format-plugins")]
    if let Some(converter) = &plugins {
        for line in plugin_format_lines(converter, Some(&query)) {
            println!("{line}");
            count += 1;
        }
    }
    if count == 0 {
        anyhow::bail!("no supported formats match {query:?}");
    }
    println!(
        "{count} format(s) matched. A = drawn, B = traced, C = rebuilt, D = summary only; - = unavailable."
    );
    Ok(())
}

/// Converts with the loaded plugins' formats beside the built-in ones.
#[cfg(feature = "format-plugins")]
fn convert_with_plugins(
    converter: &document_svg::plugin::Converter,
    format: Option<&str>,
    input: &std::path::Path,
    output: &std::path::Path,
    options: &ConvertOptions,
    json: bool,
) -> anyhow::Result<()> {
    let report = match format {
        Some(id) => converter.convert_as(id, input, output, options),
        None => converter.convert_path(input, output, options),
    }
    .with_context(|| {
        format!(
            "failed to convert {} into {}",
            input.display(),
            output.display()
        )
    })?;
    if json {
        write_json_report(&report)?;
    } else {
        println!(
            "converted {} {} page(s) to {} in {} ms",
            converter.format_name(&report.source_format),
            report.page_count,
            report.output_directory,
            report.elapsed_ms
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

fn convert(cli: Cli) -> anyhow::Result<()> {
    let options = cli.convert.options();
    #[cfg(feature = "format-plugins")]
    {
        match plugin_converter(&cli.plugins.plugin_dirs, cli.plugins.verbose)? {
            Some(converter) => {
                return convert_with_plugins(
                    &converter,
                    cli.plugins.format.as_deref(),
                    &cli.input,
                    &cli.output,
                    &options,
                    cli.json,
                );
            }
            None => {
                if let Some(id) = &cli.plugins.format {
                    anyhow::bail!(
                        "--format {id}: no plugin is loaded; pass --plugin-dir or enable the plugin in the settings file"
                    );
                }
            }
        }
    }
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

fn web(cli: WebCli) -> anyhow::Result<()> {
    let behavior = match &cli.behavior {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            serde_json::from_str(&text)
                .with_context(|| format!("{} is not a behaviour specification", path.display()))?
        }
        None => document_svg::web::BehaviorSpec::default(),
    };
    let options = document_svg::web::WebOptions {
        widths: cli.widths,
        page: cli.page,
        lang: cli.lang,
        title: cli.title,
        behavior,
        convert: cli.convert.options(),
    };
    let project =
        document_svg::web::generate(&cli.input, &cli.output, &options).with_context(|| {
            format!(
                "failed to build a web page from {} into {}",
                cli.input.display(),
                cli.output.display()
            )
        })?;
    if cli.json {
        write_json_report(&project)?;
        return Ok(());
    }
    let blocks = project.project.sources.len();
    println!(
        "wrote {} ({} block(s), {} asset(s), checked at {} px) to {}",
        project.project.entry,
        blocks,
        project.project.assets.len(),
        project
            .viewports
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        cli.output.display()
    );
    for item in &project.page.unimplemented {
        eprintln!(
            "unimplemented: {:?} ({}) is shown as text",
            item.label, item.id
        );
    }
    for item in &project.project.unresolved {
        if item.kind != "behavior" {
            eprintln!("unresolved {}: {}", item.kind, item.message);
        }
    }
    for warning in &project.warnings {
        eprintln!("warning: {warning}");
    }
    if !project.validation.passed {
        for issue in &project.validation.issues {
            eprintln!("check {}: {}", issue.code, issue.message);
        }
    }
    Ok(())
}

fn web_validate(cli: WebValidateCli) -> anyhow::Result<()> {
    let path = if cli.project.is_dir() {
        cli.project.join("web.json")
    } else {
        cli.project.clone()
    };
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let project: document_svg::web::WebProject = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a docsvg web.json", path.display()))?;
    let validation = document_svg::web::validate_folder(&cli.candidate, &project)
        .with_context(|| format!("failed to read {}", cli.candidate.display()))?;
    if cli.json {
        write_json_report(&validation)?;
    } else {
        println!(
            "text {:.0}%, links {:.0}%, figures {:.0}%: {}",
            validation.text_coverage * 100.0,
            validation.link_coverage * 100.0,
            validation.figure_coverage * 100.0,
            if validation.passed {
                "passed"
            } else {
                "failed"
            }
        );
        for issue in &validation.issues {
            println!("{}: {}", issue.code, issue.message);
        }
    }
    if !validation.passed {
        std::process::exit(1);
    }
    Ok(())
}

fn reverse(cli: ReverseCli) -> anyhow::Result<()> {
    let options = ReverseOptions {
        max_input_bytes: cli.max_input_mib.saturating_mul(1024 * 1024),
        max_pages: cli.max_pages,
        editable: cli.editable,
        thickness: cli.thickness,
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

fn compose(cli: ComposeCli) -> anyhow::Result<()> {
    use document_svg::visual_spec::{
        ComposeOptions, Diagnostic, ExportOptions, FolderAssets, OutputFormat, Severity,
        apply_changes, compose_files, has_errors, parse_changes, parse_spec, validate,
    };
    if cli.schema {
        print!("{}", document_svg::visual_spec::SCHEMA);
        return Ok(());
    }
    let input = cli.input.expect("clap requires the input without --schema");
    let print = |diagnostics: &[Diagnostic]| {
        for diagnostic in diagnostics {
            eprintln!("{diagnostic}");
        }
    };
    let mut changes = Vec::new();
    for path in &cli.changes {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        match parse_changes(&text) {
            Ok(mut list) => changes.append(&mut list),
            Err(diagnostics) => {
                print(&diagnostics);
                anyhow::bail!("{} is not a list of changes", path.display());
            }
        }
    }
    let options = ComposeOptions {
        allow_missing_assets: cli.allow_missing_assets,
        ..ComposeOptions::default()
    };
    if cli.check {
        let text = std::fs::read_to_string(&input)
            .with_context(|| format!("failed to read {}", input.display()))?;
        let diagnostics = match parse_spec(&text).and_then(|spec| apply_changes(&spec, &changes)) {
            Ok(spec) => {
                let base = input
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                validate(&spec, &FolderAssets::new(base), &options)
            }
            Err(diagnostics) => diagnostics,
        };
        if cli.json {
            write_json_report(&diagnostics)?;
        } else {
            print(&diagnostics);
        }
        if has_errors(&diagnostics) {
            anyhow::bail!("{} has errors", input.display());
        }
        if !cli.json {
            let warnings = diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Warning)
                .count();
            println!(
                "{} is a valid visual spec ({warnings} warning(s))",
                input.display()
            );
        }
        return Ok(());
    }
    let mut formats = Vec::new();
    for name in &cli.format {
        formats.push(OutputFormat::from_name(name).with_context(|| {
            format!("unknown format {name:?}; choose from svg, png, pdf, pptx")
        })?);
    }
    let output = cli
        .output
        .expect("clap requires --output without --schema or --check");
    let report = match compose_files(
        &input,
        &output,
        &changes,
        &options,
        &ExportOptions {
            formats,
            stem: cli.name,
        },
    ) {
        Ok(report) => report,
        Err(rejected) => {
            print(&rejected.diagnostics);
            anyhow::bail!("failed to compose {}", input.display());
        }
    };
    if cli.json {
        return write_json_report(&report);
    }
    println!(
        "composed {} element(s) ({} connector(s)) into {} in {:.0} ms",
        report.elements,
        report.connectors,
        output.display(),
        report.timings.validate_ms
            + report.timings.layout_ms
            + report.timings.svg_ms
            + report.export_ms
    );
    for item in &report.outputs {
        let counts = item.editable;
        println!(
            "  {:<4} {} ({} bytes, {}): {} text, {} shapes, {} connectors, {} images, {} pictures",
            format!("{:?}", item.format).to_uppercase(),
            item.path,
            item.bytes,
            item.fidelity,
            counts.text,
            counts.shapes,
            counts.connectors,
            counts.images,
            counts.pictures
        );
    }
    println!("  sidecar {}", report.sidecar);
    for missing in &report.text.missing_glyphs {
        eprintln!(
            "warning: no installed font draws {} in {:?}",
            missing.codepoints.join(" "),
            missing.element
        );
    }
    let mut overflowing: Vec<(&str, &str, usize)> = Vec::new();
    for finding in &report.text.overflow {
        match overflowing.last_mut() {
            Some((element, kind, count))
                if *element == finding.element && *kind == finding.kind =>
            {
                *count += 1;
            }
            _ => overflowing.push((&finding.element, &finding.kind, 1)),
        }
    }
    for (element, kind, count) in overflowing {
        eprintln!(
            "warning: {count} line(s) of {element:?} {} with the installed fonts",
            if kind == "clipped" {
                "are cut off at its frame"
            } else {
                "run out of its frame"
            }
        );
    }
    for id in &report.unresolved_assets {
        eprintln!("warning: asset {id:?} could not be loaded; a placeholder was drawn");
    }
    print(&report.diagnostics);
    Ok(())
}

fn template(cli: TemplateCli) -> anyhow::Result<()> {
    use document_svg::templates::{
        CopySet, DataKind, NoCopy, RenderOptions, Status, check_records, check_template,
        parse_template, read_data, render_files,
    };
    use document_svg::visual_spec::{Diagnostic, OutputFormat, Severity, has_errors};
    let print = |diagnostics: &[Diagnostic]| {
        for diagnostic in diagnostics {
            eprintln!("{diagnostic}");
        }
    };
    let read_copy = |path: &Option<PathBuf>| -> anyhow::Result<Option<CopySet>> {
        let Some(path) = path else { return Ok(None) };
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        Ok(Some(CopySet::from_json(&text).with_context(|| {
            format!("{} is not a copy set", path.display())
        })?))
    };
    match cli.command {
        TemplateCommand::Schema => {
            print!("{}", document_svg::templates::SCHEMA);
            Ok(())
        }
        TemplateCommand::Extract {
            source,
            id,
            output,
            json,
        } => {
            let bytes = std::fs::read(&source)
                .with_context(|| format!("failed to read {}", source.display()))?;
            let asset = document_svg::templates::extract_asset(&bytes, &id)
                .with_context(|| format!("failed to cut {id:?} out of {}", source.display()))?;
            std::fs::write(&output, asset.svg.as_bytes())
                .with_context(|| format!("failed to write {}", output.display()))?;
            if json {
                return write_json_report(&asset);
            }
            let [x, y, width, height] = asset.view_box;
            println!(
                "cut {id:?} into {} ({width} x {height} at {x}, {y}); kept {} group(s) around it and {} definition(s): {}",
                output.display(),
                asset.wrapped_in,
                asset.dependencies.len(),
                asset
                    .dependencies
                    .iter()
                    .map(|dependency| format!("{} <{}>", dependency.id, dependency.element))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            for reference in &asset.external {
                eprintln!(
                    "warning: {reference:?} is a file or URL; it is kept as a reference and not copied"
                );
            }
            for missing in &asset.missing {
                eprintln!("warning: #{missing} is referred to but the drawing has no such id");
            }
            Ok(())
        }
        TemplateCommand::Check {
            template,
            data,
            copy,
            json,
        } => {
            let text = std::fs::read_to_string(&template)
                .with_context(|| format!("failed to read {}", template.display()))?;
            let copy = read_copy(&copy)?;
            let provider: &dyn document_svg::templates::CopyProvider = match &copy {
                Some(copy) => copy,
                None => &NoCopy,
            };
            let mut diagnostics = match parse_template(&text) {
                Ok(parsed) => match &data {
                    None => check_template(&parsed),
                    Some(data) => {
                        let kind = DataKind::from_path(data)
                            .with_context(|| format!("{} is not .csv or .json", data.display()))?;
                        let rows = std::fs::read_to_string(data)
                            .with_context(|| format!("failed to read {}", data.display()))?;
                        match read_data(&rows, kind) {
                            Ok(rows) => check_records(&parsed, &rows, provider),
                            Err(problems) => problems,
                        }
                    }
                },
                Err(diagnostics) => diagnostics,
            };
            diagnostics.dedup();
            if json {
                write_json_report(&diagnostics)?;
            } else {
                print(&diagnostics);
            }
            if has_errors(&diagnostics) {
                anyhow::bail!("{} has errors", template.display());
            }
            if !json {
                let warnings = diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == Severity::Warning)
                    .count();
                println!(
                    "{} is a valid template ({warnings} warning(s))",
                    template.display()
                );
            }
            Ok(())
        }
        TemplateCommand::Render {
            template,
            data,
            output,
            channel,
            record,
            format,
            changed,
            copy,
            strict,
            json,
        } => {
            let mut formats = Vec::new();
            for name in &format {
                formats.push(OutputFormat::from_name(name).with_context(|| {
                    format!("unknown format {name:?}; choose from svg, png, pdf, pptx")
                })?);
            }
            let copy = read_copy(&copy)?;
            let provider: &dyn document_svg::templates::CopyProvider = match &copy {
                Some(copy) => copy,
                None => &NoCopy,
            };
            let manifest = match render_files(
                &template,
                &data,
                &output,
                &RenderOptions {
                    channels: channel,
                    records: record,
                    formats,
                    incremental: changed,
                },
                provider,
            ) {
                Ok(manifest) => manifest,
                Err(rejected) => {
                    print(&rejected.diagnostics);
                    anyhow::bail!("failed to render {}", template.display());
                }
            };
            if json {
                write_json_report(&manifest)?;
            } else {
                let summary = &manifest.summary;
                println!(
                    "{} record(s), {} output(s): {} written, {} unchanged, {} skipped, {} failed; manifest {}",
                    summary.records,
                    summary.outputs,
                    summary.written,
                    summary.unchanged,
                    summary.skipped,
                    summary.failed,
                    output
                        .join(document_svg::templates::MANIFEST_FILE)
                        .display()
                );
                for finding in &manifest.diagnostics {
                    eprintln!("warning {}: {}", finding.code, finding.message);
                }
                for entry in &manifest.outputs {
                    if entry.status == Status::Failed {
                        for finding in &entry.diagnostics {
                            eprintln!(
                                "error: {} {}: {}",
                                entry.record_id, entry.channel, finding.message
                            );
                        }
                        continue;
                    }
                    if !entry.has_findings() {
                        continue;
                    }
                    let mut notes = Vec::new();
                    if !entry.missing_fields.is_empty() {
                        notes.push(format!("missing {}", entry.missing_fields.join(", ")));
                    }
                    if !entry.truncated.is_empty() {
                        notes.push(format!("{} text(s) cut", entry.truncated.len()));
                    }
                    let beyond = entry
                        .dropped
                        .iter()
                        .filter(|d| d.kind == "beyond-max")
                        .count();
                    if beyond > 0 {
                        notes.push(format!("{beyond} list(s) past their max"));
                    }
                    if !entry.overflow.is_empty() {
                        notes.push(format!(
                            "{} line(s) out of their frame",
                            entry.overflow.len()
                        ));
                    }
                    if !entry.missing_glyphs.is_empty() {
                        notes.push(format!(
                            "no font draws {}",
                            entry
                                .missing_glyphs
                                .iter()
                                .map(|missing| missing.characters.as_str())
                                .collect::<String>()
                        ));
                    }
                    if !entry.unresolved_assets.is_empty() {
                        notes.push(format!(
                            "picture(s) {} not found, placeholder drawn",
                            entry.unresolved_assets.join(", ")
                        ));
                    }
                    eprintln!(
                        "warning: {} {}: {}",
                        entry.record_id,
                        entry.channel,
                        notes.join("; ")
                    );
                }
            }
            if manifest.summary.failed > 0 {
                anyhow::bail!("{} output(s) failed", manifest.summary.failed);
            }
            if strict && manifest.summary.with_findings > 0 {
                anyhow::bail!(
                    "{} output(s) have findings (--strict)",
                    manifest.summary.with_findings
                );
            }
            Ok(())
        }
    }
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
    let options = document_svg::mcp::McpOptions {
        roots,
        library: document_svg::library::Library::open(library),
        convert: cli.convert.options(),
        policy: cli.transport.policy(),
    };
    mcp_cli::run(&options, cli.transport)
}

fn prompt(cli: PromptCli) -> anyhow::Result<()> {
    use document_svg::prompt::{
        PreparedPrompt, PromptFormat, PromptMode, PromptOptions, parse_pages, render,
    };
    if cli.prompt_precision > 6 {
        anyhow::bail!("--prompt-precision must be between 0 and 6");
    }
    let pages = cli.pages.as_deref().map(parse_pages).transpose()?;
    let options = PromptOptions {
        mode: PromptMode::from_name(&cli.mode)
            .expect("the argument parser accepts only known modes"),
        precision: cli.prompt_precision,
        pages,
        max_tokens: cli.max_tokens,
        keep_audio: cli.keep_audio,
    };
    let bundle = PreparedPrompt::load(&cli.input, &cli.convert.options(), &options)
        .with_context(|| format!("failed to read {}", cli.input.display()))?
        .build()?;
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
                document_svg::review::add_edit_findings(report, &edits, &cli.allow);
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
                document_svg::review::add_protected_findings(findings, &report);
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
    decode_svg_text(bytes)
}

fn decode_svg_text(bytes: Vec<u8>) -> anyhow::Result<String> {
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

fn fabricate(cli: FabricateCli) -> anyhow::Result<()> {
    use document_svg::fabrication::{self, ExportFormat, Origin, PlanOptions, Status, Unit};
    let formats: Vec<ExportFormat> = cli
        .formats
        .iter()
        .map(|name| {
            ExportFormat::from_name(name).expect("the argument parser accepts only known formats")
        })
        .collect();
    let mut document = if let Some(plan) = &cli.plan {
        fabrication::load(&fabrication::document_path(plan))
            .with_context(|| format!("failed to read the plan {}", plan.display()))?
    } else {
        let input = cli
            .input
            .as_ref()
            .expect("the argument parser requires an input");
        let mut options = PlanOptions {
            unit: Unit::from_name(&cli.unit).expect("the argument parser accepts only known units"),
            scale: cli.scale,
            width: cli.width,
            assume_css_units: cli.assume_css_units,
            thickness: cli.thickness,
            holes: cli.holes.clone(),
            origin: Origin::from_name(&cli.origin)
                .expect("the argument parser accepts only known origins"),
            tolerance: cli.tolerance,
            min_feature: cli.min_feature,
            rotate_deg: cli.rotate,
            skip_unusable: cli.skip_unusable,
            ..PlanOptions::default()
        };
        if !formats.is_empty() {
            options.exports = formats.clone();
        }
        fabrication::plan(input, &options)
            .with_context(|| format!("failed to read the outline of {}", input.display()))?
    };
    if cli.plan.is_some() && !formats.is_empty() {
        document.exports = formats;
    }
    if let Some(path) = &cli.proposal {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read the proposal {}", path.display()))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("{} is not JSON", path.display()))?;
        fabrication::attach_proposal(&mut document, &value, cli.accept_proposal)?;
    }
    for assignment in &cli.set {
        let (name, value) = assignment
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("--set takes NAME=VALUE, not {assignment:?}"))?;
        let value: f64 = value
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("--set {name}: {value:?} is not a number"))?;
        fabrication::set_parameter(&mut document, name.trim(), value)?;
    }
    let document = fabrication::execute(&document, &cli.output)
        .with_context(|| format!("failed to write into {}", cli.output.display()))?;
    if cli.json {
        write_json_report(&document)?;
    } else {
        println!("{}", fabrication::describe(&document));
    }
    let status = document.result.as_ref().map(|result| result.status);
    if status != Some(Status::Ok) {
        std::process::exit(1);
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
