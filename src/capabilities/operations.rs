//! The operations table: which operations each runtime offers, how they are
//! called there, and why one is offered only in part or not at all.

use super::{Access, Operation, Runtime, Support};

struct OperationSpec {
    id: &'static str,
    inputs: &'static [&'static str],
    outputs: &'static [&'static str],
    /// Entry points per runtime: native, node, python, wasm, cli, mcp.
    entry: [Option<&'static str>; 6],
    temporary_files: [bool; 6],
    approximate: Option<&'static str>,
    /// Why each runtime without an entry point lacks it.
    missing: [Option<&'static str>; 6],
}

/// Operations a runtime offers only in part, with what it leaves out. The
/// status there is approximate whatever the operation's own status is.
const PARTIAL: &[(&str, Runtime, &str)] = &[
    (
        "compose_visual",
        Runtime::Wasm,
        "the browser build draws SVG and the sidecar only, with pictures from data: URIs; PNG, PDF and PPTX need docsvg compose",
    ),
    (
        "session",
        Runtime::Mcp,
        "the MCP server reads and validates sessions (a dry run of commands applies nothing); a host applies commands with the Rust crate, Node.js, the browser build or docsvg session",
    ),
    (
        "recipes",
        Runtime::Mcp,
        "the tools validate and plan as a dry run only; applying, replaying and exporting are docsvg recipe",
    ),
    (
        "work_cards",
        Runtime::Mcp,
        "the MCP server validates a card against the current documents only; generating, reviewing, signing off, drawing and running are the Rust crate or docsvg workcard",
    ),
    (
        "counterexample",
        Runtime::Mcp,
        "the MCP tool checks a specification and generates its cases in memory only; writing the dataset and overlays and replaying it are the Rust crate or docsvg counterexample",
    ),
    (
        "action_sketch",
        Runtime::Mcp,
        "the MCP tool validates a sketch, reads an edited overlay back and previews the policy input only; rendering, applying patches, resolving frames, decoding responses and replaying are the Rust crate or docsvg sketch",
    ),
    (
        "work_plan",
        Runtime::Mcp,
        "the MCP tool plans and checks against the machine only; simulating, writing G-code, resuming and reconciling runs are the Rust crate or docsvg work",
    ),
    (
        "kernel_eval",
        Runtime::Mcp,
        "the MCP tool returns the report, the comparison or the report with imported measurements without writing; report.json and pareto.svg are written by the Rust crate or docsvg kernel-eval",
    ),
    (
        "workspace",
        Runtime::Wasm,
        "the browser build applies calls, answers queries, replays and draws SVG; PNG needs docsvg workspace render --png",
    ),
];

pub(super) const NATIVE_ONLY: &str = "native-only: the module is not built for wasm32, so the browser build cannot offer it; use a native runtime";
pub(super) const NO_FILESYSTEM: &str =
    "the browser has no file system; read the file into memory and use convert_bytes";
const CLI_ONLY_NODE: &str = "not exposed by the Node.js binding; run the docsvg command";
const CLI_ONLY_PYTHON: &str = "not exposed by the Python binding; run the docsvg command";
pub(super) const NOT_A_TOOL: &str = "not offered as an MCP tool";
const CLI_READS_FILES: &str = "the command reads files; give it a path";

fn runtime_index(runtime: Runtime) -> usize {
    match runtime {
        Runtime::Native => 0,
        Runtime::Node => 1,
        Runtime::Python => 2,
        Runtime::Wasm => 3,
        Runtime::Cli => 4,
        Runtime::Mcp => 5,
    }
}

fn operation_specs() -> Vec<OperationSpec> {
    vec![
        OperationSpec {
            id: "capabilities",
            inputs: &[],
            outputs: &["capabilities"],
            entry: [
                Some("document_svg::capabilities::capabilities"),
                Some("capabilities"),
                Some("capabilities"),
                Some("capabilities"),
                Some("docsvg capabilities --json"),
                Some("capabilities"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None; 6],
        },
        OperationSpec {
            id: "convert_path",
            inputs: &["path"],
            outputs: &["svg_files", "report"],
            entry: [
                Some("document_svg::convert_path"),
                Some("convert"),
                Some("convert"),
                None,
                Some("docsvg <input> --output <directory>"),
                Some("convert_document"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None, None, None, Some(NO_FILESYSTEM), None, None],
        },
        OperationSpec {
            id: "convert_bytes",
            inputs: &["bytes"],
            outputs: &["svg_pages", "text_spans", "report"],
            entry: [
                Some("document_svg::convert_bytes"),
                Some("convertBytes"),
                Some("convert_bytes"),
                Some("convert_document"),
                None,
                None,
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                None,
                None,
                None,
                Some(CLI_READS_FILES),
                Some("the MCP server reads files inside its roots; use convert_document"),
            ],
        },
        OperationSpec {
            id: "preview",
            inputs: &["path"],
            outputs: &["svg_pages", "report"],
            entry: [None, Some("preview"), Some("preview"), None, None, None],
            temporary_files: [false, true, true, false, false, false],
            approximate: None,
            missing: [
                Some("use convert_bytes for memory, or convert_path"),
                None,
                None,
                Some(NO_FILESYSTEM),
                Some("the command writes pages to a folder; use convert_path"),
                Some("use read_pages"),
            ],
        },
        OperationSpec {
            id: "text_spans",
            inputs: &["path", "bytes"],
            outputs: &["text_spans"],
            entry: [
                Some("document_svg::SvgPage::text_spans"),
                Some("convertBytes({ textSpans: true }) / preview({ textSpans: true })"),
                Some("convert_bytes(text_spans=True) / preview(text_spans=True)"),
                Some("convert_document (BrowserSvgPage.textSpans)"),
                None,
                Some("read_pages"),
            ],
            temporary_files: [false, true, true, false, false, true],
            approximate: Some(
                "text boxes are estimated from font size; a path preview estimates them from the SVG text",
            ),
            missing: [
                None,
                None,
                None,
                None,
                Some("docsvg prompt --mode text lists text with positions"),
                None,
            ],
        },
        OperationSpec {
            id: "reverse",
            inputs: &["path"],
            outputs: &["document_file", "report"],
            entry: [
                Some("document_svg::svg_to_document"),
                Some("reverse"),
                Some("reverse"),
                None,
                Some("docsvg reverse <svg> --output <file>"),
                None,
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "Office output places pages as pictures; editable output is rebuilt from the drawing, not the source document",
            ),
            missing: [
                None,
                None,
                None,
                Some(NATIVE_ONLY),
                None,
                Some("not offered as an MCP tool; render_svg draws PNG"),
            ],
        },
        OperationSpec {
            id: "transform",
            inputs: &["svg"],
            outputs: &["svg"],
            entry: [
                Some("document_svg::transform_svg"),
                Some("transform"),
                Some("transform"),
                Some("transform_svg"),
                Some("docsvg transform <svg> --output <file>"),
                None,
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [None, None, None, None, None, Some(NOT_A_TOOL)],
        },
        OperationSpec {
            id: "check_svg",
            inputs: &["svg"],
            outputs: &["check_report"],
            entry: [
                Some("document_svg::review::check"),
                Some("checkSvg"),
                Some("check_svg"),
                None,
                Some("docsvg check <svg> --json"),
                Some("check_svg"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "heuristic: text widths are estimated, so findings are places to look, not proof",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "render_svg",
            inputs: &["svg"],
            outputs: &["png"],
            entry: [
                Some("document_svg::review::render_png"),
                Some("renderSvg"),
                Some("render_svg"),
                None,
                Some("docsvg check <svg> --png <file>"),
                Some("render_svg"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some(
                "an SVG that moves or plays sound is drawn as one still frame, without scripts or audio",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "svg_similarity",
            inputs: &["svg", "path", "bytes"],
            outputs: &["similarity_report", "png"],
            entry: [
                Some("document_svg::review::similarity"),
                Some("svgSimilarity"),
                Some("svg_similarity"),
                None,
                Some("docsvg check <svg> --reference <png> --json"),
                Some("render_svg (reference)"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some(
                "pixel, structure and edge scores without a learned model; notes say when they may mislead",
            ),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "prompt",
            inputs: &["path"],
            outputs: &["prompt_bundle", "text"],
            entry: [
                Some("document_svg::review::prompt"),
                Some("prompt"),
                Some("prompt"),
                None,
                Some("docsvg prompt <input>"),
                Some("read_pages"),
            ],
            temporary_files: [true, true, true, false, true, true],
            approximate: Some("token counts are estimates (characters / 3)"),
            missing: [None, None, None, Some(NATIVE_ONLY), None, None],
        },
        OperationSpec {
            id: "media",
            inputs: &["svg"],
            outputs: &["media_report", "png", "wav"],
            entry: [
                Some("document_svg::layers / document_svg::timeline"),
                None,
                None,
                None,
                Some("docsvg media <svg> --json"),
                Some("play_media"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: Some("audio is decoded without running the file's script"),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "motion",
            inputs: &["svg", "motion"],
            outputs: &["svg", "png", "lottie", "motion_report"],
            entry: [
                Some("document_svg::motion::export_svg"),
                None,
                None,
                None,
                Some("docsvg motion"),
                Some("animate_svg"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg motion"),
                Some("not exposed by the Python binding; run docsvg motion"),
                Some("native-only: the motion module is not built for wasm32; run docsvg motion"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "video_read",
            inputs: &["svg", "motion", "video_read_request", "video_findings"],
            outputs: &[
                "video_metadata",
                "png",
                "wav",
                "video_read_record",
                "annotations",
            ],
            entry: [
                Some(
                    "document_svg::motion::video::VideoSource::open / metadata / read, annotate_findings",
                ),
                None,
                None,
                None,
                Some("docsvg motion read|findings"),
                Some("read_motion_video"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "frames are drawn as docsvg motion frames draws them, which follows SMIL and CSS animation as listed for the timeline and not a browser; sound is decoded from <audio> code without running the file's script, with <band> noise that is not the file's own random sequence",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "layered",
            inputs: &["layer_asset", "png", "jpeg", "svg", "path"],
            outputs: &[
                "svg",
                "png",
                "pptx",
                "docx",
                "xlsx",
                "drawio",
                "pdf",
                "layer_asset",
                "layered_report",
            ],
            entry: [
                Some("document_svg::layered::LayeredAsset / document_svg::layered::export"),
                None,
                None,
                None,
                Some("docsvg layered validate|preview|edit|extract|export|import|review|evaluate"),
                Some("layered_asset"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg layered"),
                Some("not exposed by the Python binding; run docsvg layered"),
                Some("native-only: the layered module is not built for wasm32; run docsvg layered"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "compose_visual",
            inputs: &["visual_spec"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec_sidecar",
                "compose_report",
            ],
            entry: [
                Some("document_svg::visual_spec::compose_spec_files"),
                None,
                None,
                Some("compose_visual_spec"),
                Some("docsvg compose <spec.json> --output <directory>"),
                Some("compose_visual"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg compose"),
                Some("not exposed by the Python binding; run docsvg compose"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "template",
            inputs: &["template", "csv", "json", "svg"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec",
                "compose_report",
                "template_manifest",
            ],
            entry: [
                Some(
                    "document_svg::templates::render_files / document_svg::templates::check_template / document_svg::templates::extract_asset",
                ),
                None,
                None,
                None,
                Some("docsvg template render|check|extract|schema"),
                Some("render_template"),
            ],
            temporary_files: [true, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg template"),
                Some("not exposed by the Python binding; run docsvg template"),
                Some(
                    "native-only: template rendering is not built for wasm32; run docsvg template",
                ),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "condition",
            inputs: &["svg", "png", "jpeg", "condition_manifest"],
            outputs: &["png", "condition_manifest", "composite_report"],
            entry: [
                Some("document_svg::condition::export / document_svg::condition::composite"),
                None,
                None,
                None,
                Some("docsvg condition export|composite"),
                Some("condition_export / condition_composite"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg condition"),
                Some("not exposed by the Python binding; run docsvg condition"),
                Some(
                    "native-only: the condition module is not built for wasm32; run docsvg condition",
                ),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "web_page",
            inputs: &["path", "behavior_spec"],
            outputs: &["html", "css", "svg", "web_project"],
            entry: [
                Some("document_svg::web::generate"),
                None,
                None,
                None,
                Some("docsvg web <input> --output <directory>"),
                Some("web_page"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "headings, paragraphs, columns and text widths are estimated from positions and font sizes and marked so in web.json; the layout check is a model of the CSS, not a browser",
            ),
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg web"),
                Some("not exposed by the Python binding; run docsvg web"),
                Some("native-only: the web module is not built for wasm32; run docsvg web"),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "index_document",
            inputs: &["path", "bytes"],
            outputs: &["manifest", "element_index"],
            entry: [
                Some("document_svg::sdk::index_path / document_svg::sdk::index_bytes"),
                Some("indexDocument"),
                None,
                Some("index_document"),
                Some("docsvg manifest <input> --output <directory>"),
                Some("index_document"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "text boxes are estimated from font size and marked approximate; bytes are read for PDF, OOXML and Flat OPC only",
            ),
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg manifest"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "annotations",
            inputs: &["annotations", "manifest", "element_index"],
            outputs: &[
                "validation_report",
                "resolutions",
                "hits",
                "overlay_svg",
                "reanchor_results",
                "export",
            ],
            entry: [
                Some("document_svg::sdk::resolve_all"),
                Some(
                    "resolveAnnotations / validateAnnotations / hitTest / renderAnnotationOverlay / reanchorAnnotations / exportAnnotations",
                ),
                None,
                Some(
                    "resolve_annotations / validate_annotations / hit_test / render_annotation_overlay / reanchor_annotations / export_annotations",
                ),
                Some("docsvg annotate"),
                Some(
                    "resolve_annotations / validate_annotations / hit_test / draw_annotations / reanchor_annotations",
                ),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg annotate"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "session",
            inputs: &["session", "command", "manifest", "element_index"],
            outputs: &[
                "session",
                "events",
                "outcomes",
                "reopen_report",
                "session_validation",
            ],
            entry: [
                Some("document_svg::sdk::session::DocumentSession"),
                Some(
                    "openSession / applySessionCommand / replaySession / reopenSession / validateSession / sessionIdentity",
                ),
                None,
                Some(
                    "open_session / apply_session_command / replay_session / reopen_session / validate_session / session_identity",
                ),
                Some("docsvg session"),
                Some("read_session / validate_session"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg session"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "recipes",
            inputs: &["recipe", "manifest", "element_index", "annotations"],
            outputs: &[
                "recipe_validation",
                "recipe_run",
                "dry_run_report",
                "apply_report",
                "replay_report",
                "recipe_metrics",
            ],
            entry: [
                Some("document_svg::sdk::recipe"),
                Some(
                    "validateRecipe / planRecipe / dryRunRecipe / applyRecipe / replayRecipe / exportRecipe / recipeMetrics",
                ),
                None,
                Some(
                    "validate_recipe / plan_recipe / dry_run_recipe / apply_recipe / replay_recipe / export_recipe / recipe_metrics",
                ),
                Some("docsvg recipe"),
                Some("validate_recipe / plan_recipe"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                None,
                Some("not exposed by the Python binding; run docsvg recipe"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "workspace",
            inputs: &["workspace", "workspace_call", "workspace_queries"],
            outputs: &[
                "workspace",
                "workspace_diff",
                "measurements",
                "task_report",
                "svg",
                "png",
                "replay_report",
            ],
            entry: [
                Some(
                    "document_svg::workspace::Workspace::apply / Workspace::query / document_svg::workspace::render / replay",
                ),
                None,
                None,
                Some("workspace_apply / workspace_query / workspace_render / workspace_replay"),
                Some("docsvg workspace init|apply|query|render|replay|fork|run"),
                Some("workspace_apply / workspace_query / workspace_render"),
            ],
            temporary_files: [false, false, false, false, true, true],
            approximate: None,
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg workspace"),
                Some("not exposed by the Python binding; run docsvg workspace"),
                None,
                None,
                None,
            ],
        },
        OperationSpec {
            id: "library",
            inputs: &["path"],
            outputs: &["library_entry"],
            entry: [
                Some("document_svg::library::Library"),
                None,
                None,
                None,
                Some("docsvg library"),
                Some("library_search / convert_document"),
            ],
            temporary_files: [false; 6],
            approximate: None,
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "fabricate",
            inputs: &["path"],
            outputs: &[
                "fabrication_document",
                "mesh_files",
                "dxf_profile",
                "svg_preview",
            ],
            entry: [
                Some("document_svg::fabrication::fabricate"),
                None,
                None,
                None,
                Some("docsvg fabricate <svg-or-dxf> --output <directory>"),
                Some("fabricate_profile"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "closed outlines extruded into a plate with round through holes; no B-rep (STEP) solid, and the size is refused rather than guessed when the drawing declares none",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "observation_binding",
            inputs: &["binding_document", "observations", "path"],
            outputs: &[
                "binding_state",
                "overlay_svg",
                "reobserve_requests",
                "annotations",
                "reanchor_report",
                "reobserve_ledger",
            ],
            entry: [
                Some(
                    "document_svg::binding::evaluate / reanchor_bindings / reconcile / video_question / import_readings / video_requests",
                ),
                None,
                None,
                None,
                Some(
                    "docsvg binding check|evaluate|reanchor|reconcile|video-question|import-video|video-requests|schema",
                ),
                Some("evaluate_bindings"),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: Some(
                "recorded or fake observations only: no robot, camera or reading model is connected (a video-reading model's answers are imported as inferred estimates, never read here), and re-observation requests are data that never command equipment",
            ),
            missing: [
                None,
                Some("not exposed by the Node.js binding; run docsvg binding"),
                Some("not exposed by the Python binding; run docsvg binding"),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "simtest",
            inputs: &["simtest_contract", "svg", "simtest_trace"],
            outputs: &["simtest_contract", "simtest_trace", "simtest_result", "svg"],
            entry: [
                Some(
                    "document_svg::simtest::bind / preflight / run / evaluate / overlay (SimAdapter, KinematicAdapter)",
                ),
                None,
                None,
                None,
                Some("docsvg simtest bind|check|run|evaluate|adapters|schema"),
                Some("simtest"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "the built-in kinematic adapter is a fake (waypoint follower, point or differential-drive kinematics) in virtual time; no virtual MCU or physics engine adapter ships",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "spatial_map",
            inputs: &["path", "spatial_spec"],
            outputs: &["spatial_manifest", "nav2_map", "keepout_mask", "zones"],
            entry: [
                Some("document_svg::spatial::build"),
                None,
                None,
                None,
                Some("docsvg spatial map <svg-or-dxf> --spec <spec.json> --output <directory>"),
                Some("spatial_map"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "regions rasterised at the given resolution by stated touch and centre rules; files follow the Nav2 map_server format but are not loaded in ROS, and no planning or robot run is made",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "map_update",
            inputs: &["path", "spatial_spec", "spatial_manifest", "annotations"],
            outputs: &[
                "map_update",
                "spatial_spec",
                "svg",
                "nav2_map",
                "keepout_mask",
            ],
            entry: [
                Some("document_svg::spatial::update::propose"),
                None,
                None,
                None,
                Some(
                    "docsvg spatial update <map-directory> --drawing <svg-or-dxf> --spec <spec.json> --annotations <session-or-sidecar> --output <directory>",
                ),
                None,
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "a proposal beside the present map from deviations a person accepted; a DXF and elements other parts refer to are not edited but listed for a person; keepout zones carry an expiry Nav2 does not know; nothing is sent to a robot",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some("only from the docsvg spatial command; `docsvg mcp` has no tool for it"),
            ],
        },
        OperationSpec {
            id: "work_cards",
            inputs: &[
                "work_card_spec",
                "recipe",
                "manifest",
                "element_index",
                "annotations",
                "adapter_capabilities",
                "observation",
            ],
            outputs: &[
                "work_card",
                "work_card_validation",
                "evaluation",
                "work_run",
                "svg",
                "pdf",
                "work_card_bundle",
            ],
            entry: [
                Some(
                    "document_svg::workcard::generate / validate / review / sign_off / evaluate / run / export_bundle / load_bundle",
                ),
                None,
                None,
                None,
                Some("docsvg workcard generate|validate|review|sign-off|render|load|evaluate|run"),
                Some("validate_work_card"),
            ],
            temporary_files: [false, false, false, false, true, false],
            approximate: Some(
                "robot execution is only defined as an adapter boundary; the bundled adapter is a fake that reads fixed observations, so no motion, simulator or hardware is driven or verified",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "work_plan",
            inputs: &[
                "path",
                "work_job",
                "machine_profile",
                "work_run",
                "machine_journal",
            ],
            outputs: &[
                "motion_recipe",
                "work_run",
                "work_trace",
                "svg_overlay",
                "gcode",
            ],
            entry: [
                Some(
                    "document_svg::work_ir::plan / preflight / execute / reconcile / write_gcode / SimulationAdapter",
                ),
                None,
                None,
                None,
                Some("docsvg work validate|plan|check|simulate|reconcile|gcode"),
                Some("plan_work"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "planned for a calibrated two-axis machine with a pen and a camera; simulated, not verified on hardware, and the machine plans its own motion beyond straight segments",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "counterexample",
            inputs: &["counterexample_spec", "simtest_contract", "svg"],
            outputs: &[
                "counterexample_dataset",
                "simtest_contract",
                "simtest_trace",
                "simtest_result",
                "svg",
            ],
            entry: [
                Some(
                    "document_svg::counterexample::check / generate / replay (Spec, Inputs, Dataset, ReplayReport)",
                ),
                None,
                None,
                None,
                Some("docsvg counterexample check|generate|replay|schema"),
                Some("counterexample"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "cases run only on the built-in fake kinematic adapter of simtest, in virtual time; no physics engine, robot policy or robot is connected, and unmodelled physical properties are refused or listed as omitted",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "firmware_trace",
            inputs: &[
                "fwtrace_session",
                "fwtrace_actions",
                "fwtrace_instructions",
                "fwtrace_symbols",
                "svg",
                "fwtrace_index",
            ],
            outputs: &["fwtrace_index", "fwtrace_query", "svg"],
            entry: [
                Some(
                    "document_svg::fwtrace::build_index / correlate / query / overlay (InstructionAdapter, JsonlAdapter, RenodeTextAdapter)",
                ),
                None,
                None,
                None,
                Some("docsvg trace index|query|overlay|import|adapters|schema"),
                Some("firmware_trace"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "links by time are correlations within declared clock error bounds, not causes; the Renode text adapter is unverified and no ITM/SWO, ETM or QEMU adapter ships",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "kernel_eval",
            inputs: &[
                "kernel_eval_plan",
                "svg",
                "kernel_eval_report",
                "kernel_trace",
            ],
            outputs: &["kernel_eval_report", "kernel_eval_comparison", "svg"],
            entry: [
                Some(
                    "document_svg::kernel_eval::evaluate / evaluate_with / import_trace / compare / chart (Kernel, builtin_kernels)",
                ),
                None,
                None,
                None,
                Some("docsvg kernel-eval run|import|compare|table|kernels|schema"),
                Some("kernel_eval"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "costs are deterministic counts (abstract instructions from instrumented twins, points, bytes, pixels), not CPU cycles or time; cycle, instruction and time numbers come only from imported external traces, which docsvg does not measure or verify",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "action_sketch",
            inputs: &[
                "robot_sketch",
                "robot_sketch_patch",
                "robot_sketch_recording",
                "policy_profile",
                "svg",
            ],
            outputs: &["robot_sketch", "robot_sketch_patch", "svg", "png", "json"],
            entry: [
                Some(
                    "document_svg::action_sketch::validate / apply_patch / render / policy_raster / import_svg / project / resolve_physical / replay (RobotSketch, SketchPatch, PolicyAdapter, FrameResolutionAdapter)",
                ),
                None,
                None,
                None,
                Some(
                    "docsvg sketch validate|render|import|patch|project|resolve|encode|decode|replay|metrics|profile|schema",
                ),
                Some("validate_action_sketch"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "policies are recorded responses and a fake adapter only, and the official Action-Sketcher answer format is mapped as described in its paper and code, not verified against a run of the model; physical frames come only from a supplied plane, pinhole-and-depth or drawing calibration, and no grasp pose or robot command is produced",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "grounded_answer",
            inputs: &["grounded_answer", "manifest", "element_index"],
            outputs: &["grounding_report", "grounded_answer", "annotations"],
            entry: [
                Some(
                    "document_svg::sdk::grounding::verify / verify_value / kept_answer / evidence_annotations (GroundedAnswer, GroundingReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate verify-answer|answer-schema"),
                Some("verify_answer"),
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "checks that each cited quote, element and box exists where cited in this revision and that the claim's numbers are in the cited text, by string and number comparison only; supported does not mean the claim is true, and cited boxes are compared with text boxes estimated from font sizes",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "annotation_compare",
            inputs: &[
                "annotations",
                "grounded_answer",
                "manifest",
                "element_index",
                "session",
            ],
            outputs: &[
                "comparison_report",
                "annotations",
                "commands",
                "overlay_svg",
            ],
            entry: [
                Some(
                    "document_svg::sdk::compare::compare / review_set / review_commands / overlay (ComparisonReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate compare"),
                Some("compare_annotations"),
            ],
            temporary_files: [false, false, false, false, false, true],
            approximate: Some(
                "matches by text range overlap, the same elements or box overlap at given thresholds and compares labels, values and comments as strings and numbers; agree means the inputs say the same thing at the same place, not that it is right, and text boxes are estimated from font sizes",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                None,
            ],
        },
        OperationSpec {
            id: "meeting_remarks",
            inputs: &[
                "meeting_remarks",
                "png",
                "jpeg",
                "video_read_record",
                "manifest",
                "element_index",
                "session",
            ],
            outputs: &[
                "meeting_remarks_report",
                "annotations",
                "commands",
                "overlay_svg",
            ],
            entry: [
                Some(
                    "document_svg::sdk::remarks::import_remarks / page_images / merge_into / review_commands (ImportReport)",
                ),
                None,
                None,
                None,
                Some("docsvg annotate import-remarks"),
                None,
            ],
            temporary_files: [true, false, false, false, true, false],
            approximate: Some(
                "the page is decided by comparing the frames given with each page's drawing (structure and edge similarity after cutting the frame to what differs from its corner colour) at given thresholds, and the place by finding the quote; neither tells whether the model heard the remark right, and no recording is decoded: the caller gives the frames",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some(NOT_A_TOOL),
            ],
        },
        OperationSpec {
            id: "compose_deck",
            inputs: &["deck", "json", "csv", "visual_spec", "svg"],
            outputs: &[
                "svg",
                "png",
                "pdf",
                "pptx",
                "visual_spec",
                "visual_spec_sidecar",
                "deck_report",
            ],
            entry: [
                Some(
                    "document_svg::deck::compose_deck / revise_deck / requests_from_annotations / check_page / page_request / extract_style (DeckReport)",
                ),
                None,
                None,
                None,
                Some("docsvg compose deck"),
                None,
            ],
            temporary_files: [true, false, false, false, true, false],
            approximate: Some(
                "the checks measure the layout (overlaps, margins, alignment, text drawn with the installed fonts) and find numbers typed into text; they do not judge whether a statement is true, and numbers spelled out in words are not found",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some(
                    "not offered as an MCP tool: the deck asks a model through the app's SpecProvider; an agent checks one page with docsvg compose deck --page ID --check FILE",
                ),
            ],
        },
        OperationSpec {
            id: "robotlog",
            inputs: &[
                "mcap",
                "video_read_request",
                "robotlog_findings",
                "robotlog_deviations",
                "nav2_map",
                "spatial_manifest",
                "path",
            ],
            outputs: &[
                "video_metadata",
                "png",
                "robotlog_read_record",
                "annotations",
            ],
            entry: [
                Some(
                    "document_svg::robotlog::RobotLog::open / metadata / read, topics, annotate_findings, locate_deviations",
                ),
                None,
                None,
                None,
                Some("docsvg robotlog topics|read|findings|deviations|schema"),
                None,
            ],
            temporary_files: [false; 6],
            approximate: Some(
                "frames are the recorded ones nearest to the seconds asked for, with the difference; positions between two samples are interpolated and marked, and depend on the recording's clocks and localisation, which are not checked; no ROS node runs and no robot is commanded",
            ),
            missing: [
                None,
                Some(CLI_ONLY_NODE),
                Some(CLI_ONLY_PYTHON),
                Some(NATIVE_ONLY),
                None,
                Some("only from the docsvg robotlog command; `docsvg mcp` has no tool for it"),
            ],
        },
    ]
}

pub(super) fn operations(runtime: Runtime) -> Vec<Operation> {
    let index = runtime_index(runtime);
    operation_specs()
        .into_iter()
        .map(|spec| {
            let entry = spec.entry[index];
            let alternatives = Runtime::ALL
                .into_iter()
                .filter(|other| *other != runtime && spec.entry[runtime_index(*other)].is_some())
                .collect();
            let access = match (entry, runtime) {
                (None, _) => Access::None,
                (Some(_), Runtime::Cli) => Access::Command,
                (Some(_), Runtime::Mcp) => Access::Tool,
                (Some(_), _) => Access::Direct,
            };
            let partial = PARTIAL
                .iter()
                .find(|(id, only, _)| *id == spec.id && *only == runtime)
                .map(|(_, _, reason)| *reason);
            let (status, reason) = match entry {
                None => (Support::Unsupported, spec.missing[index]),
                Some(_) if partial.is_some() => (Support::Approximate, partial),
                Some(_) => match spec.approximate {
                    Some(reason) => (Support::Approximate, Some(reason)),
                    None => (Support::Supported, None),
                },
            };
            Operation {
                id: spec.id,
                status,
                access,
                entry_point: entry.map(str::to_string),
                inputs: spec.inputs.to_vec(),
                outputs: spec.outputs.to_vec(),
                temporary_files: entry.is_some() && spec.temporary_files[index],
                reason,
                alternatives,
            }
        })
        .collect()
}
