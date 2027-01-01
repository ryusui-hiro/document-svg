# Module map

Every top-level entry of `src/`, what it is for and where to start reading it, grouped by the part of a conversion it belongs to.

## Before you begin {#before}

- [Architecture](architecture.md) read first: this page names the code behind each box of its diagrams.
- A clone of the repository, so the paths below open in your editor.
- `cargo doc --open` if you want the public API as rustdoc next to this page.

## The tree at a glance {#overview}

```text
src/
├── lib.rs  main.rs  convert.rs  error.rs     entry points, detection, dispatch, errors
├── plugin.rs  plugin/                        formats registered from outside the repository, plugin folders
├── ir.rs  svg.rs  svg/  svgz.rs              the page model and the SVG writer and reader
├── pdf.rs  pdf/  pdf_base14.rs               PDF
├── ooxml/  document/  drawio/  diagram/       Office, ~200 document and data formats, diagrams
├── cad/  geospatial/  metafile/               CAD, CAM, 3D, simulation, GIS, EMF and WMF
├── chart/  table/  math/  qr/                 shared renderers: charts, tables, formulas, codes
├── vectorize/  jpeg2000.rs  local_resource.rs raster tracing and shared helpers
└── transform/  reverse/  code/  web/  library.rs  after conversion: tidy, go back, code, web, keep
    prompt.rs  check.rs  mcp.rs  mcp/  mcp_cli.rs  for AI: prompt pages, check SVG, MCP server and its transports
    sdk/  sdk_cli.rs  recipe_cli.rs           anchors, annotations and inspection recipes
    sdk/grounding/  grounding_cli.rs          grounded answers checked against documents
    sdk/compare.rs  compare_cli.rs            several models' annotations compared by place
    sdk/remarks.rs  remarks_cli.rs            meeting recording remarks placed by frames and quotes
    binding/  binding_cli.rs                  field observations bound to drawing elements
    robotlog/  robotlog_cli.rs                robot recordings read as video, findings placed on a plan
    deck/  deck_cli.rs                        approval decks checked page by page
    workspace/  workspace_cli.rs              a visual workspace for reasoning with geometry
    simtest/  simtest_cli.rs                  simulation test contracts from a drawing
    counterexample/  counterexample_cli.rs    counterexample scenarios varied from a drawing
    failure/  failure_cli.rs                  hypotheses about a failed run, tried in simulation
    demonstration/  demonstration_cli.rs      draft work cards from a recorded demonstration
    scout/  scout_cli.rs                      looks for conversion defects in public files
    fwtrace/  fwtrace_cli.rs                  drawing elements linked to firmware traces
    kernel_eval/  kernel_eval_cli.rs          geometry kernel quality against cost
    goal/  goal_cli.rs                        improvement goals and scorecards for long runs
    action_sketch/  sketch_cli.rs             action sketches for robot policies
    work_ir/  work_cli.rs                     work plans for drawing and capture machines
    workcard/  workcard_cli.rs                robot work cards with evidence from documents
```

Each reader lives in the folder of its family and exposes one `convert` function that [Contributing a format](contributing-format.md#entry) walks through.

## Entry points {#entry}

| Path | What it is for | Start reading at |
|---|---|---|
| `src/lib.rs` | The public API: what Rust callers and the bindings can use | the `pub use` lines |
| `src/main.rs` | The `docsvg` command line: arguments, subcommands, exit codes | the `Cli` struct |
| `src/convert.rs` | `ConvertOptions`, `SourceFormat::detect`, the dispatch from format to reader, `PageSink`, `convert_path`, `convert_bytes`, `read_limited_file` | `convert_path` |
| `src/error.rs` | `Error` and the message prefix each variant prints | `impl Display for Error` |
| `src/plugin.rs` | `Converter`, `ExternalFormat`, `FormatId`, `BoundedInput`, `PageOutput`: formats registered from outside the repository (feature `format-plugins`, unstable) | `Converter::detect` |
| `src/plugin/` | Plugin folders: `manifest.rs` reads `.docsvg-plugin/plugin.json` and turns a command's answer into pages, `command.rs` runs the command under its timeout and output limit, `settings.rs` decides which plugins the user asked for, `policy.rs` reads the administrator's managed settings file, whose policy wins over the user's and a project's settings, `folder.rs` hashes a plugin folder for a policy that pins it, and `audit.rs` writes one line per run of a command | `load_plugins` in `settings.rs` |

## The page model and SVG {#model}

| Path | What it is for | Start reading at |
|---|---|---|
| `src/ir.rs` | `Page`, `Node`, `Paint`, `Stroke` and the rest of the model every reader builds | `pub struct Page` |
| `src/picture_contents.rs` | What an embedded picture may bring into a page: keeps the part that is drawn and takes out data after the image, large metadata and scripts in SVG pictures, with warnings | `clean` |
| `src/svg.rs` | `write_page` and `SvgOptions`: the only place SVG text is written | `pub fn write_page` |
| `src/svg/` | Reading SVG back (`reader.rs`), colours and geometry, for `reverse` and `transform` | `reader.rs` |
| `src/svgz.rs` | Gzip-compressed `.svgz` in and out | `encoder` |

## Readers {#readers}

| Path | What it reads |
|---|---|
| `src/pdf.rs`, `src/pdf/`, `src/pdf_base14.rs` | PDF: content streams, fonts, images, annotations; the widths of the 14 standard fonts |
| `src/ooxml/` | PowerPoint, Excel and Word, including legacy `.xls` and binary `.xlsb`; the ZIP package reader `package.rs` |
| `src/document/` | About 200 smaller formats: HTML, EPUB, data and config files, BPMN, scientific and medical formats |
| `src/drawio/` | draw.io diagrams, their shapes, labels, edges and stencils |
| `src/fabrication/` | `docsvg fabricate`: closed outlines from SVG or DXF in real units, checked, extruded into a plate with through holes by recorded operations, written as STL, OBJ, DXF and a preview, and read back |
| `src/spatial/` | `docsvg spatial`: SVG or DXF floor plans calibrated to metres by control points or a declared unit and scale, regions picked by id, group or layer, rasterised to a Nav2 occupancy map (PGM + map_server YAML), keepout mask and zones file, and read back by an independent reader; `plan.rs` compares measured points with a written map, `update.rs` proposes a new map from accepted deviations |
| `src/spatial_cli.rs` | The `docsvg spatial` subcommands (`map`, `verify`, `locate`, `overlay`, `update`, `schema`) |
| `src/robotlog/` | `docsvg robotlog`: ROS 2 recordings without ROS. `mcap.rs` reads the container (chunks, compression, checksums, one pass with the SHA-256), `cdr.rs` the five message types, `mod.rs` the clock, the frames with their time difference and the poses, `findings.rs` a model's findings placed on the calibrated drawing, `deviations.rs` the differences from the drawing that the laser confirms |
| `src/robotlog_cli.rs` | The `docsvg robotlog` subcommands (`topics`, `read`, `findings`, `deviations`, `schema`) |
| `src/diagram/` | Graphviz DOT, Mermaid, D2, PlantUML and Excalidraw, with a layered layout |
| `src/cad/` | DXF, DWG, STEP, SXF (P21 and SFC) drawings in `sxf/`, IGES, IFC, meshes, PCB, G-code and simulation formats, and CAD output for `reverse` |
| `src/geospatial/` | GeoJSON, Shapefile, GeoPackage, KML, GPX and other GIS formats; the bounded XML tree `xml_tree.rs` |
| `src/metafile/` | Windows EMF and WMF |
| `src/chart/`, `src/table/`, `src/math/`, `src/qr/` | Shared renderers for charts, paginated tables, LaTeX formulas, and QR codes and barcodes |
| `src/vectorize/` | Tracing PNG, JPEG and other raster images into vector paths |
| `src/jpeg2000.rs` | Reading the header of a JPEG 2000 image, within limits |
| `src/library.rs` | The library of converted files behind `docsvg library`: entry folders, ids from the source's SHA-256 and the drawing options, lookup by title, tag or contents |
| `src/digest.rs` | SHA-256 and lower-case hex, shared by the library, manifests, templates, motion, review and MCP |
| `src/prompt.rs` | Pages ready for a model's prompt behind `docsvg prompt`: text with positions in reading order, compact SVG, a rough token count and a page budget |
| `src/check.rs`, `src/check/` | Checks behind `docsvg check` for SVG a person or a model wrote: markup, unsafe content, shapes off the page (a `<use>` where it is drawn), text overflowing its box or overlapping (captions by when they are shown) |
| `src/layered/` | Layered design assets made from one picture, behind `docsvg layered`: the versioned layer asset format, loading and validation through the shared SVG checks, composition with per-layer ids, extraction of one part with its definitions, the side-by-side preview, move, hide, recolour, text and trace edits, SVG, PNG and Office export with what stays a picture, the review of low-confidence text, unresolved fonts and inferred splits, import of a source's own groups, evaluation, and the adapter interface for inferred structure |
| `src/layered_cli.rs` | The `docsvg layered` subcommands of the command line |
| `src/layers.rs` | What an SVG draws, moves, writes and plays, in the four roles of code-as-media SVG such as Qwen-SVG: shapes, motion length, text, `<cosine>`/`<band>` audio windows; strips audio, or audio, scripts and animation for a still frame |
| `src/codeaudio.rs` | Decodes the `<cosine>` and `<band>` audio code of Qwen-SVG style SVG into sound, as the Qwen-SVG report describes: MDCT frames overlapped by one hop, span and frame gains, band noise; finds when sound is heard and writes WAV, behind `docsvg media` and `caption-audio` |
| `src/timeline.rs` | Draws an SVG that moves as it stands at a given second: applies SMIL `set`/`animate`/`animateTransform` and CSS `@keyframes` with the cascade, timing functions and fill modes, bakes CSS transforms the renderer ignores, and times captions by when they are shown |
| `src/motion/` | Editable motion for still SVG assets behind `docsvg motion`: the versioned motion format, validation against the asset's ids, sampling and app states, frames drawn through `timeline.rs`, animated SVG (SMIL) and Lottie export with a report of what was dropped, recolouring and text replacement, limits, and the adapter interface for model-generated motion; `video.rs` reads a state or an SVG's own timeline as video (metadata, frames at chosen seconds, size and crop, the interval's sound, read records) and turns timed findings into annotations |
| `src/motion_cli/` | Read-only checks of timed review notes against indexed motion samples; `docsvg motion read` and `findings` |
| `src/motion_cli.rs` | The `docsvg motion` subcommands of the command line |
| `src/text_encoding.rs` | Decoding CSV, TSV, Markdown and text saved as UTF-16, Shift_JIS or EUC-JP, when the encoding can be told apart with confidence |
| `src/similarity.rs` | How close a drawn SVG is to the picture it should match, behind `docsvg check --reference`: pixel, structural (SSIM) and edge similarity, notes where pixel scores mislead, and an image of the differences |
| `src/simtest/` | Simulation test contracts behind `docsvg simtest`: conditions bound to SVG elements with the drawing's revisions, checks that refuse unit, frame, calibration and stale-drawing mismatches and unsupported inputs before running, the adapter seam with a fake kinematic adapter, the coordinator that steps virtual time, the trace reader and evaluator, and the result overlay |
| `src/simtest_cli.rs` | The `docsvg simtest` subcommands |
| `src/counterexample/` | Counterexample scenarios behind `docsvg counterexample`: the specification of a base scene and a declarative variation space, checks that refuse unit, frame and calibration mismatches, stale drawings, contracts and assets, unsupported parameters and physical properties, the one-at-a-time, grid and seeded random generator, placement checks, runs on a simtest adapter, the shrinking search, the dataset with its manifest and overlays, and replay |
| `src/counterexample_cli.rs` | The `docsvg counterexample` subcommands |
| `src/failure/` | Hypotheses about a failed run behind `docsvg failure`: `recording.rs` reads the returned frames and checks their hashes, `context.rs` what a model is told and its answer schema, `examine.rs` makes a counterexample specification per hypothesis and sorts the outcomes, `compare.rs` draws a reproducing case as a motion beside the recorded frames, `report.rs` the overlay, annotations and Markdown, `gap.rs` the differences a model names |
| `src/failure_cli.rs` | The `docsvg failure` subcommands (`context`, `test`, `differences`, `schema`) |
| `src/demonstration/` | Drafts from a demonstration behind `docsvg demonstration`: `context.rs` what a model is told and its answer schema, `examine.rs` looks the quotes up, checks the limits and fills the card through `workcard`, `place.rs` lays a sketch on the map's keepout areas, `report.rs` the Markdown and the seconds annotations carry |
| `src/demonstration_cli.rs` | The `docsvg demonstration` subcommands (`context`, `draft`, `schema`) |
| `src/scout/` | The search for defects behind `docsvg scout`: `explore.rs` tries the files within the limits, `probe.rs` converts one in a process of its own and masks its messages, `draft.rs` tries a model's made-up files and writes the issue drafts |
| `src/scout_cli.rs` | The `docsvg scout` subcommands (`list`, `run`, `context`, `draft`, `schema`) |
| `src/motion/fit.rs` | Bringing a motion closer to a reference video behind `docsvg motion fit`: what a model is told, its keyframe tracks put into the motion, and the difference at every reference frame |
| `src/labelled/`, `src/labelled_cli.rs` | Labelled pictures from a drawing behind `docsvg labelled`: scenes with one change each, pictures and masks made ready for inspection, the dataset of those that passed, and the agreement of models with people |
| `src/redraw/`, `src/redraw_cli.rs` | Drawing only the missing lines again behind `docsvg redraw`: the layers with lines, a photograph laid over the work plan, ink measured along each line, and the run that is left to do |
| `src/fwtrace/` | The firmware trace index behind `docsvg trace`: the session, symbol table, action log and instruction trace formats, the line reader with limits and the adapter seam (docsvg JSON Lines, unverified Renode text), the correlator that refuses another run, revision or build and links spans to operations by exact id then bounded time window, the queries in both directions, and the activity overlay |
| `src/fwtrace_cli.rs` | The `docsvg trace` subcommands |
| `src/kernel_eval/` | Kernel evaluation behind `docsvg kernel-eval`: the plan, report and comparison model, SVG cases pinned by revision with their physical scale, the built-in kernels with their instrumented twins, the independent reference geometry and quality measures (Hausdorff, area and length error, topology, raster IoU), Pareto fronts, the importer of external measurement traces and the comparison of two kernels |
| `src/kernel_eval_cli.rs` | The `docsvg kernel-eval` subcommands |
| `src/goal/` | Improvement goals behind `docsvg goal`: the goal file, the scorecard measured with the default converter, kernel-eval comparisons and the safety limits and judged against a baseline scorecard, and the history with its stop conditions; runs no command and calls no model |
| `src/goal_cli.rs` | The `docsvg goal` subcommands |
| `src/action_sketch/` | Action sketches behind `docsvg sketch`: the RobotSketchDocument model and its limits, validation with codes, view steps and coordinate projection, the editing overlay and policy picture, the SVG reader that turns hand edits into patches, revisioned patches, receipts and the idempotent command ledger, policy profiles and the Action-Sketcher adapter with recorded and fake backends, frame resolution through plane, pinhole-and-depth and spatial calibrations, recordings and their replay, and offline metrics |
| `src/sketch_cli.rs` | The `docsvg sketch` subcommands |
| `src/condition/` | Spatial conditions for image generation behind `docsvg condition`: outline, mask and ID mask pictures of selected elements with a manifest of coordinates, the protected foreground and its composite, and the contract for model adapters |
| `src/mcp.rs` | The Model Context Protocol server behind `docsvg mcp`: reads requests, checks that paths stay in the folders it is given, and passes each tool call by name to its group in `src/mcp/` |
| `src/mcp/` | The other ways to reach those tools: `policy.rs` (which tools are offered, `--read-only` and `--allow-tool`, and the size of a result), `http.rs` (Streamable HTTP on loopback with a bearer token, Origin and Host checks and limits), `responses.rs` (the Responses API function-tool bridge with its call log); and tool groups split out of `mcp.rs`, each with its schemas and tests beside its handlers: `workspace.rs` (`workspace_render`, `workspace_query`, `workspace_apply`), `annotations.rs` (`index_document`, `validate_annotations`, `resolve_annotations`, `hit_test`, `draw_annotations`, `reanchor_annotations`), `recipes.rs` (`validate_recipe`, `plan_recipe`, `validate_work_card`, `validate_action_sketch`, `verify_answer`, `compare_annotations`), `sessions.rs` (`evaluate_bindings`, `read_session`, `validate_session`), `machines.rs` (`fabricate_profile`, `simtest`, `counterexample`, `firmware_trace`, `kernel_eval`, `spatial_map`, `plan_work`), `media.rs` (`play_media`, `animate_svg`, `read_motion_video`), `generation.rs` (`condition_export`, `condition_composite`, `layered_asset`), `visual.rs` (`compose_visual`, `render_template`), `documents.rs` (`convert_document`, `read_pages`, `web_page`, `library_search`), `svg.rs` (`check_svg`, `render_svg`), `capabilities.rs` (`capabilities`) |
| `src/mcp_cli.rs` | The transport options of `docsvg mcp` |
| `src/sdk/` | Anchors and annotations behind `docsvg manifest`, `docsvg annotate` and `docsvg session`: the manifest and element index of a converted document, selectors, the annotation contract, resolution, hit testing, re-anchoring, overlays, exports, experimental time and layer anchors, the fixture benchmark, annotation sessions (`session.rs`), and the inspection recipes (`sdk/recipe/`) behind `docsvg recipe` |
| `src/sdk_cli.rs` | The `docsvg manifest`, `docsvg annotate` and `docsvg session` subcommands |
| `src/sdk/grounding/` | Grounded answers behind `docsvg annotate verify-answer`: the answer and report model, the quote normalisation levels (exact, whitespace, NFKC, hyphenation) with a map back to the page text, numbers and units, the formula of computed claims, and the verifier that resolves each citation with the annotation resolver, judges each claim and keeps or drops its evidence |
| `src/grounding_cli.rs` | The `docsvg annotate verify-answer` and `answer-schema` subcommands |
| `src/sdk/compare.rs` | Comparing several models' sidecars and grounded answers behind `docsvg annotate compare`: resolution on one revision, matching by text range, elements and box overlap, exact and normalised statements, the agree, disagree, only_in, unresolved and set-apart groups, the review queue and its session commands, and the colour-coded overlay |
| `src/compare_cli.rs` | The `docsvg annotate compare` subcommand |
| `src/sdk/remarks.rs` | Meeting recording remarks behind `docsvg annotate import-remarks`: the remark candidates, frames cut to the shared screen and compared with each page's drawing, the frame and page decisions, quotes found with the grounded answer verifier, annotations with `media_time_range` evidence, what is kept without a place, the report and its session commands |
| `src/remarks_cli.rs` | The `docsvg annotate import-remarks` subcommand: frame lists and `docsvg motion read` records, page pictures, the recording's hash check |
| `src/recipe_cli.rs` | The `docsvg recipe` subcommand: validate, plan, dry-run, apply and replay inspection recipes |
| `src/workcard/` | Robot work cards behind `docsvg workcard`: the card and spec model, generation from a recipe and annotations, validation of every piece of evidence on the current revision, review and sign-off bound to the content digest, evaluation on observations, resumable runs through the `RobotAdapter` boundary with a fake adapter, and the printable card (`card.template.json`) |
| `src/workcard_cli.rs` | The `docsvg workcard` subcommands |
| `src/workspace_cli.rs` | The `docsvg workspace` subcommands |
| `src/binding/` | Observation bindings behind `docsvg binding`: the binding contract between drawing elements and equipment data points, the evaluator that applies observations and works out states and re-observation requests, unit conversion, the state overlay, re-anchoring to a new drawing revision, the request ledger, the recorded and fake observation adapters, and readings from an inspection video (`video.rs`: the question for a video-reading model without the normal range, its answers turned into inferred observations with the recording's hash and seconds, and the requests as what to film next) |
| `src/binding_cli.rs` | The `docsvg binding` subcommands, including `video-question`, `import-video` and `video-requests` and the recording's hash |
| `src/work_cli.rs` | The `docsvg work` subcommand: validate, plan, check, simulate, reconcile and write G-code |
| `src/capabilities.rs`, `src/capabilities/` | What each runtime (Rust, Node.js, Python, browser, CLI, MCP) can do, behind `docsvg capabilities` and every `capabilities()`: operations, formats by path and from memory, text positions, limits and stable error codes, each with a support level and a reason |
| `src/review.rs` | `check`, `render_png`, `similarity` and `prompt` as values for the Node.js and Python packages, and text spans estimated from finished SVG |
| `src/text_encoding.rs` | Plain-text inputs (CSV, TSV, Markdown, text) saved as UTF-16, Shift_JIS or EUC-JP, decoded only when the encoding is clear, with a warning naming it |
| `src/local_resource.rs` | Resolving a file that an input refers to relative to itself, without leaving its folder |
| `src/xml_escape.rs` | Escaping text written into XML and SVG, shared by every writer: `text` and `attr` for SVG, and `markup`, `quoted` and `single_line` for overlays, draw.io, templates and `reverse`; characters XML does not allow are dropped |

> [!TIP]
> To find the reader for an extension, search `src/convert.rs` for it in quotes, for example `"dxf" =>`. The arm of the `match format` in `convert_path_with` then names the reader's module.

## After conversion {#after}

| Path | What it is for |
|---|---|
| `src/transform/` | `transform_svg`: minify, round numbers, recolour, make responsive; `docsvg transform` also reads and writes SVGZ through `src/svgz.rs` |
| `src/reverse/` | `svg_to_document`: SVG pages into Office, PDF, draw.io, images and, through `src/cad/`, CAD and 3D files; `scene.rs` reads an SVG into shapes, text and pictures for `--editable`, and `pptx.rs`, `docx.rs`, `xlsx.rs` and `drawio_shapes.rs` write them |
| `src/code/` | SVG into React (JSX or TSX), Vue, Svelte and HTML code, or a data URI |
| `src/visual_spec/` | Diagrams from a visual spec behind `docsvg compose`: the versioned model, validation with reasons, layout, compilation into the page model, the sidecar, changes, the model-provider seam, and the PNG, PDF and PPTX export report |
| `src/templates/` | Production templates behind `docsvg template`: the template model, CSV and JSON records, typed values written by locale (numbers, money, dates), bindings, visibility and repeat rules, per-channel specs, and the run that draws every record and writes the manifest |
| `src/deck/` | Approval decks behind `docsvg compose deck`: the deck model and recorded answers, the page kinds and their starter pages, the number-literal check, the page check (bindings filled as a template fills them, the drawn text, workspace overlap, margin and alignment queries), the run through the visual spec's retry loop, the deck PPTX and PDF with the editable-or-picture report, colours and fonts read out of a converted slide, and `revise.rs`, which applies accepted remarks to a finished deck and shows that the rest stayed |
| `src/deck_cli.rs` | The `docsvg compose deck` subcommand |
| `src/web/` | `docsvg web`: one document page into a responsive web project. `scene.rs` lists what the page holds, `structure.rs` finds headings, paragraphs, figures, panels, links and actions, `assets.rs` cuts figures out as SVG, `html.rs` is the built-in adapter, `layout.rs` checks the layout at each width and `validate.rs` checks any HTML against the page |
| `src/workspace/` | The visual workspace behind `docsvg workspace`: a visual-spec scene with revisions, typed operations and their diff, conflicts, snapshots, forks and replay, exact geometry queries with their exactness, the sheet task, cropped and bounded views, and the agent seam with a fake agent and run metrics |
| `src/work_ir/` | `docsvg work`: an SVG's lines, shapes and curves as a work plan (MotionRecipe) for a calibrated two-axis machine, with explicit frames from SVG to surface to machine, flattening to a physical tolerance, refusals before any output, runs keyed by run, operation and input digest that resume without doing anything twice, a simulated machine with a trace and overlay, and G-code from the machine profile |

## Outside src/ {#outside}

| Path | What it is for |
|---|---|
| `bindings/python`, `bindings/node`, `bindings/wasm` | Thin bindings that translate options, reports and errors and call the same Rust functions |
| `tests/*.rs` | Rust integration tests, for example `conversion.rs`, `reverse.rs` and `visual_verification.rs` |
| `tests/test_*.py` | Checks for the scripts, the site, the samples and releases |
| `scripts/` | Building samples, the site and the diagrams, installers and release checks |
| `site/assets/data/formats.json` | The format list that `docsvg formats`, the site and the tests read |

## Where to look when… {#where}

| You want to change | Look in |
|---|---|
| Which reader a file goes to | `SourceFormat::detect` in `src/convert.rs` |
| What one format draws or warns about | Its reader in `src/<family>/` and its entry in `formats.json` |
| How every page's SVG is written | `src/svg.rs` |
| A limit's default | `ConvertOptions` in `src/convert.rs`; the reader's `MAX_*` constants for its own caps |
| A command-line option | `src/main.rs`, then the developer reference in `content.json` |
| An option in Python or Node.js | `bindings/python/src/lib.rs` or `bindings/node/src/lib.rs`, and their type definitions |
| What `reverse` writes | `src/reverse/mod.rs`, and `src/cad/` for CAD and 3D targets |

## Where to change what, by format {#by-format}

Each table lists the files for one format and the tests that cover them. Run one table's tests with the file and the word in brackets, for example:

```bash
cargo test --locked --test conversion drawio
```

### draw.io {#by-format-drawio}

| To change | Look in |
|---|---|
| Reading pages, cells and layers | `convert` in `src/drawio/mod.rs` |
| What a shape draws | `src/drawio/shapes.rs`; BPMN shapes in `src/drawio/bpmn.rs` |
| Connectors and arrowheads | `src/drawio/edge.rs` |
| Label text and wrapping | `src/drawio/label.rs` |
| Shape libraries (`--stencils`) | `src/drawio/stencil.rs` |
| Tests | `tests/conversion.rs` (`drawio`), `tests/reverse.rs` (`drawio`) |
| Sample | `samples/source/sample.drawio`, from `build_drawio` in `scripts/make_samples.py` |

### Visio {#by-format-visio}

| To change | Look in |
|---|---|
| `.vsdx`, `.vsdm`, `.vstx`, `.vstm` | `src/document/vsdx.rs`: `parse_page` and `render_page` |
| `.vdx` (Visio XML) | `src/document/vdx.rs`, which draws each page with the same `render_page` |
| `.vsd` and other binary files | `src/document/legacy_visio.rs`: a summary page; the drawing is not decoded |
| Which file goes to which reader | the `SourceFormat::Visio` arm in `src/convert.rs` |
| Tests | `tests/conversion.rs` (`visio`), `tests/visual_verification.rs` (`vsdx`, `vdx`, `visio`) |

### PDF {#by-format-pdf}

| To change | Look in |
|---|---|
| Pages, content streams, text, images, annotations | `src/pdf.rs`: `convert` for files, `convert_bytes` for memory |
| Content stream interpreter: running operations within the page budget and dispatching each operator; its other methods, one file for each kind of operator | `src/pdf/interpreter.rs`, `src/pdf/interpreter/` |
| Interpreter, text operators: moving the text position, showing strings and their advances, Type3 glyphs, text clips | `src/pdf/interpreter/text.rs` |
| Interpreter, path painting: filling and stroking the current path, the clip that `W` and `W*` install | `src/pdf/interpreter/path.rs` |
| Interpreter, colour operators: colour spaces, the current colour, patterns turned into paints (gradients, function-based and mesh shadings, tiling patterns) | `src/pdf/interpreter/color.rs` |
| Interpreter, the shading operator `sh`: gradients over the current clip, function-based, non-nested radial and mesh shadings | `src/pdf/interpreter/shading.rs` |
| Interpreter, form XObjects drawn by `Do`: lookup, optional content, the form drawn inside its matrix, clip, group and soft mask | `src/pdf/interpreter/xobject.rs` |
| Interpreter, images drawn by `Do` and inline images: samples of each filter and colour space, JPX images and their soft masks, image masks, the image node | `src/pdf/interpreter/image.rs` |
| Interpreter, annotations: links recorded as hyperlinks with their borders, appearance streams in the annotation rectangle, fallbacks for annotations and form fields without one | `src/pdf/interpreter/annotation.rs` |
| Interpreter, graphics state parameters set by `d` and `gs`: the dash pattern, ExtGState entries, the soft mask an ExtGState installs | `src/pdf/interpreter/ext_gstate.rs` |
| Interpreter, named resources: a name looked up in the resource dictionaries of the current content stream, innermost first | `src/pdf/interpreter/resource.rs` |
| Interpreter, optional content: whether a group or membership dictionary is visible, with visibility expressions, for marked content, XObjects and annotations | `src/pdf/interpreter/optional_content.rs` |
| Interpreter, marked content with an `/ActualText`: which nodes a sequence drew, and the text to extract in place of theirs | `src/pdf/interpreter/actual_text.rs` |
| Widths of the 14 standard fonts | `src/pdf_base14.rs` |
| Fonts: building decoders from encodings, widths and CMaps, and glyph outlines for embedded fonts | `src/pdf/font.rs` |
| Font names: subset tags removed, CSS font stacks, symbol fallbacks, when text is drawn as outlines | `src/pdf/font_name.rs` |
| Form fields: choice options, text strings for display, the default appearance string and its fill colours | `src/pdf/form.rs` |
| Loading and repairing damaged files: cross-reference rebuild, stream lengths, crypt filters | `src/pdf/load.rs` |
| Appearances drawn for annotations that have none: free text, lines, polygons, ink, line endings | `src/pdf/annotation.rs` |
| Blend modes, knockout groups and luminosity masks on the drawn nodes | `src/pdf/blend.rs` |
| CMaps: ToUnicode maps and embedded CID CMaps | `src/pdf/cmap.rs` |
| Colour spaces: component counts and conversion to sRGB | `src/pdf/color.rs` |
| Content streams: ASCIIHex and lenient decoding within the page budget, chunking long streams at operator boundaries, comments, token search | `src/pdf/content.rs` |
| Document and page facts: inherited page boxes, user unit, resources and page matrix, hidden optional content, geospatial viewports, embedded files, signatures, XFA | `src/pdf/document.rs` |
| Functions for shadings, transfer functions and tints (sampled, exponential, stitching, calculator) | `src/pdf/function.rs` |
| Image samples: PNG predictors, padding to size, stencil masks, JPX matte, resampling with a soft mask | `src/pdf/image.rs` |
| Image data: inline images, CCITT fax and the repair of damaged rows, JBIG2, JPEG, colour-key masks, soft masks and their transfer functions | `src/pdf/codec.rs` |
| Mesh shadings: reading triangle and patch meshes and cutting them into triangles | `src/pdf/mesh.rs` |
| Shadings: extending axial and radial gradients, function-based shadings drawn as cells, radial shadings whose circles do not contain each other, nodes for mesh triangles | `src/pdf/shading.rs` |
| Fonts made for unit tests | `src/pdf/font_test_data.rs` |
| Tests | `tests/conversion.rs` (`pdf`), `tests/visual_verification.rs` (`pdf`), `tests/reverse.rs` (`pdf`) |
| Sample | `samples/source/sample.pdf`, from `build_pdf` in `scripts/make_samples.py` |

### Excel (XLSX) {#by-format-xlsx}

| To change | Look in |
|---|---|
| Sheets, cells, print areas, pages | `src/ooxml/xlsx.rs`: `convert` and `convert_bytes` |
| Charts in a sheet | `src/ooxml/chart.rs` |
| Opening the ZIP package | `src/ooxml/package.rs` |
| `.xls` and `.xlsb` | `src/ooxml/xls.rs`, `src/ooxml/xlsb.rs` |
| Tests | `tests/conversion.rs` (`xlsx`), `tests/reverse.rs` (`xlsx`) |
| Sample | `samples/source/sample.xlsx`, from `build_xlsx` in `scripts/make_samples.py` |

### reverse {#by-format-reverse}

| To change | Look in |
|---|---|
| Which extension writes which format | `ReverseFormat` in `src/reverse/mod.rs` |
| Reading the SVG pages | `src/svg/reader.rs` |
| PowerPoint, Word, Excel, PDF | `write_pptx`, `write_docx`, `write_xlsx`, `write_pdf` in `src/reverse/mod.rs` |
| draw.io, and editable shapes from an embedded source | `write_drawio` in `src/reverse/mod.rs`; `extract_embedded_source` in `src/svg/reader.rs` |
| Putting the source into a page (`--embed-drawio-source`) | `write_page` in `src/svg.rs` |
| CAD and 3D files | the `writer` module of each format in `src/cad/`, such as `src/cad/dxf/` |
| Tests | `tests/reverse.rs`; a word such as `drawio`, `dxf` or `pptx` picks one target. `tests/reverse_editable.rs` and `tests/reverse_roundtrip.rs` cover `--editable` |

## Pitfalls {#pitfalls}

> [!WARNING]
> **`src/document/` is not one module.** Each file is a reader of its own; read the one for your format, not the folder.

> [!WARNING]
> **A private module is not public API.** `convert`, `drawio`, `ooxml`, `pdf` and `reverse` are private in `src/lib.rs`; only what `lib.rs` re-exports is stable for callers and bindings.

> [!WARNING]
> **Keep this page complete.** `tests/test_site.py` fails when an entry of `src/` is missing from this page in any language.

## Related pages {#related}

- [Inside document-svg](internals.md): Setting up, the checks CI runs, bindings and releases.
- [Architecture](architecture.md): How a conversion flows through these modules.
- [Contributing a format](contributing-format.md): Adding a reader, step by step.
- [Reference](https://ryusui-hiro.github.io/document-svg/reference.html): The public API, for callers.
