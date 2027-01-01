# Command line

The `docsvg` command converts one file per run into one SVG per page and a report.

This guide covers the everyday commands, the options you are most likely to need, converting many files, writing SVG back into Office and other formats, and tidying SVGs. Every option is listed in the [reference](https://ryusui-hiro.github.io/document-svg/reference.html#cli).

## Before you begin {#before}

- `docsvg` is installed and on your `PATH`: `docsvg --version` prints its version. See [Installation](installation.md#cli).
- A new or empty folder for the output of each conversion.

## Convert a file {#convert}

```bash
docsvg report.pdf --output preview/report
```

- The format comes from the file extension. When the extension is missing or generic (`.xml`, `.json`, `.txt`), docsvg also looks at the first bytes of the file.
- `--output` must be a new or empty folder. docsvg never overwrites or deletes files: if the folder has anything in it, the command stops before writing.
- The command exits with status 0 on success. On failure it exits with 1 and prints the problem to standard error. The `Caused by:` line starts with its kind: `invalid input`, `unsupported input`, `safety limit exceeded` or `I/O error`.

```text
Error: failed to convert report.pdf into preview/report

Caused by:
    invalid input: output directory must be empty
```

To check whether a format is supported before you try:

```bash
docsvg formats dxf --details
docsvg formats "visio" --lang ja
```

## Options you will use most {#options}

| Option | Use it when |
|---|---|
| `--jobs 4` | A PDF has many pages. Converts that many pages at once; other formats are converted page by page. |
| `--max-pages 20` | Reject a PDF with more than 20 pages. This does not convert just the first 20. To select pages for an AI prompt, use `docsvg prompt report.pdf --pages 1-3`. |
| `--precision 2` | You want smaller files. Positions on the page keep 2 decimal places instead of 5. Inside a group that is drawn enlarged or reduced, numbers keep more or fewer places to match, so what is drawn is just as exact. |
| `--no-metadata` | You do not want the source file name and converter version stored in each SVG. |
| `--svgz` | You want gzip-compressed `page-NNNN.svgz` files, about a third of the size. |
| `--json` | A script reads the result. The full report is printed to standard output as well as written to `conversion.json`. |
| `--stencils shapes.xml` | A draw.io diagram uses a custom shape library. Without the library, such shapes are drawn as labelled boxes. |
| `--embed-drawio-source` | You want to open the SVG in draw.io again as an editable diagram. |
| `--outline-embedded-pdf-text` | The fonts embedded in a PDF or a Word file must look exactly right and the text need not be selectable. Check that the font license allows this. |
| `--password PASSWORD` | A PDF needs a password to open. Other users of the same machine can see the command line while it runs. |

The safety limits (`--max-input-mib`, `--max-entry-mib`, `--max-xml-events`) stop oversized or hostile files. Lower them for untrusted uploads; do not raise them just to push one difficult file through.

## Read the result in a script {#json}

```bash
docsvg slides.pptx --output out/slides --json > report.json
jq '.page_count, [.pages[] | select(.warning_count > 0) | .number]' report.json
```

That prints the number of pages and the numbers of the pages that have warnings. `conversion.json` in the output folder has the same content.

## Convert many files {#batch}

docsvg takes one input per run, so a loop converts a folder. Each file gets its own output folder named after it:

```bash
for f in documents/*.{pdf,docx,xlsx,pptx}; do
  [ -e "$f" ] || continue
  docsvg "$f" --output "preview/$(basename "${f%.*}")" || echo "failed: $f" >&2
done
```

In PowerShell:

```powershell
Get-ChildItem documents -Include *.pdf,*.docx,*.xlsx,*.pptx -Recurse | ForEach-Object {
  docsvg $_.FullName --output "preview/$($_.BaseName)"
}
```

To use every core, run several conversions at once. With GNU parallel or xargs:

```bash
ls documents/*.pdf | xargs -P 4 -I{} sh -c 'docsvg "$1" --output "preview/$(basename "$1" .pdf)"' _ {}
```

A failed file does not stop the others. Check the exit status or the `failed:` lines to find the files that need a look.

## Write SVG back into another format {#reverse}

`docsvg reverse` packages SVG pages as another file. The output extension chooses the format:

```bash
docsvg reverse out/slides --output slides-copy.pptx    # one slide per SVG page
docsvg reverse out/report --output report.pdf
docsvg reverse diagram.svg --output diagram.drawio
docsvg reverse plan.svg --output plan.dxf
docsvg reverse page-0001.svg --output page.png
```

- A folder of pages becomes one multi-page file for PowerPoint, Word, Excel, PDF, draw.io and HTML. PNG, WebP, DXF, STL, code and most other formats take exactly one SVG.
- In Office output each page is a vector picture by default. The original slide layouts, paragraphs and cell formulas are not rebuilt. You can draw on the picture, resize it and add text around it.
- An SVG made with `--embed-drawio-source` comes back from `reverse … .drawio` as editable shapes; any other SVG becomes a picture inside the diagram, unless you add `--editable`.

### Editable shapes and text instead of pictures {#reverse-editable}

`--editable` rebuilds the page from what the SVG draws, for PowerPoint, Word, Excel and draw.io output:

```bash
docsvg reverse out/slides --output slides-editable.pptx --editable
docsvg reverse out/flow --output flow.drawio --editable --json
```

| Output | What becomes editable | What stays a picture |
|---|---|---|
| `.pptx` | Rectangles, ellipses, lines and outlines as shapes (with fills, gradients, dashes, and markers as the line end of their shape and nearest size: arrows, open arrows, dots and diamonds), text as text boxes, embedded PNG, JPEG and GIF images as pictures, groups as groups, and rectangles that tile a grid with their text, as docsvg draws a Word table, as one native table with merged cells. A drop shadow filter, as Figma, Inkscape or `feDropShadow` writes one, becomes the shape's shadow; an image fill, as Figma writes one, becomes a picture cut to its rectangle, rounded rectangle or ellipse, with its crop and outline | Anything with another filter (blur, glow, inner shadow), a mask, blend mode, tiled pattern, non-rectangular clip, nested `<svg>` or text along a path, each as its own small picture |
| `.docx` | Upright text as paragraphs in reading order, with fonts, sizes, colours and line spacing; embedded images and image fills anchored where they were drawn, with their crop, outline and shadow; text beside other text, which cannot follow in the flow, as text boxes at its place on the page | Lines, fills and other vector art, as one picture behind the text of each page; rotated text stays in that picture |
| `.xlsx` | Cells of a worksheet docsvg drew from an `.xlsx`: values (numbers with their number format), fonts, fills, borders, merged cells, column widths and row heights, page by page into one sheet per worksheet. The page setup is read back from where the cells sit on the page: paper size, orientation, margins, scale, horizontal centring and the rows repeated as print titles, so the sheet prints on the same pages. Any other page becomes a sheet whose columns and rows follow the drawing: text in cells (merged where a line spans several), plain rectangles as cell fills, straight horizontal and vertical rules as borders, and other shapes, lines, images and text that overlaps them, is rotated or mixes styles, as shapes, pictures and text boxes anchored to the cells. The paper is the page's size, fitted to one page, with the page as the print area. A gap taller than the 409 pt Excel allows a row, or wider than the 1785 px it allows a column, is spread over several rows or columns, so the page keeps its size, and Excel's grid is hidden on such sheets. Shapes keep their gradients | Unsupported elements on any other page, each as its own picture over the cells; drawings on a worksheet, as a picture over the cells |
| `.drawio` | Rectangles, rounded rectangles and ellipses as draw.io shapes, other outlines as shapes drawn with an inline stencil, centred text as the label of the shape it sits on, lines and curves as connectors attached to the shapes they touch (a curve's waypoints are fitted so draw.io's own curved connector follows it within a pixel), groups of the drawing as draw.io groups, drop shadows, and the flat copy draw.io draws under a shape as a hard shadow, as draw.io shadows, rounded routes with their corners as waypoints, markers as draw.io line ends of their shape and size (filled and open arrows, dots and diamonds), image fills as image cells cut to their shape | Images and unsupported elements, as image cells. Pages that carry their diagram source are restored from it, as without `--editable` |

This is a reading of the drawing, not of the file the drawing came from. Positions, fonts and line breaks are approximate, and the source application's styles, layouts, tables, charts and formulas are not recovered: a native PowerPoint table is rebuilt from cells drawn as a grid, without the source's table style. The warnings and the `editable` entry of the `--json` report count what was rebuilt and list every element that stayed a picture, with the reason; for PowerPoint output they count native tables (`tables`, with their cells in `cells`); for Word output they also count the pages whose vector art is one picture behind the text (`background_pictures`), and when nothing stayed a picture the report says so. A group that only places the whole page, such as draw.io's page or a worksheet's print region, is not kept as a group, so one click does not select the whole page. Shadows keep their colour, opacity and offset, but each application blurs them its own way, so their softness is approximate. Print settings that leave no trace on the page, such as headers, footers and print areas, are not recovered. A marker of a shape no target has, such as one drawn with curves, becomes a triangle, and the report says so. draw.io draws every gradient as a linear one; Word keeps gradients and rotated text in the picture behind the text. An SVG that draw.io itself exported with HTML labels holds them as `foreignObject`, which `reverse` refuses as active content. `--editable` is refused for other output formats.

Read back by docsvg itself, each sample in `samples/source/` comes back from its own format within 1.3 % of its pixels: 0.0 % for the deck, 0.04 % for the statement of work, 0.2 % for the workbook and 1.3 % for the diagram, whose third page is cropped to text cell boxes the SVG does not record. The statement of work comes back from PowerPoint within 1.4 %, its four tables as native tables whose text sits 0.7 pt lower than Word draws it. Into Word and Excel from the other samples, every word comes back, at the same size and within 0.1 % of the page of where it was. Word differs by at most 1 % of pixels; Excel by up to 2.2 %, mostly text moved by up to half a pixel, because Excel's columns and rows are whole pixels. An Excel sheet made from a page that was not a worksheet has no formulas and no named styles, and its grid is the drawing's, not a table the source had. Into draw.io, whose page is cropped to the drawing, the Graphviz, PlantUML and BPMN samples come back within 0.9 % of their pixels once the crop is lined up. `tests/reverse_roundtrip.rs` holds each format to its limit.

## Tidy, shrink and compress an SVG {#transform}

```bash
docsvg transform page-0001.svg --output small.svg --minify --precision 2 --remove-metadata
docsvg transform logo.svg --output logo-dark.svg --monochrome "#e5e7eb"
docsvg transform chart.svg --output chart-fluid.svg --responsive
docsvg transform page-0001.svg --output page-0001.svgz      # gzip it
docsvg transform page-0001.svgz --output page-0001.svg      # and back
cat input.svg | docsvg transform - --output - --minify > out.svg
```

> [!NOTE]
> With no option other than the output name, `transform` only switches between SVG and SVGZ and leaves the SVG itself byte for byte the same.

Pages that `docsvg` writes are already compact, so `--minify` mostly removes indentation. Path data is written with the shortest commands that draw the same thing: relative or absolute, whichever is shorter, `H` and `V` for straight lines, and no repeated command letters. Default attributes such as `stroke-width="1"` or `fill-opacity="1"` and transforms that change nothing are left out. The glyph positions of a text run share one `x` list. The pages render the same, text stays selectable, and ids, `data-*` attributes, layers and an embedded draw.io source are kept. `transform` does not apply this to SVG made by other programs: their path data changes only as `--precision` and `--clean-paths` change it. A clip sits on the element it clips when nothing lies between them, and a PDF path's y flip is moved into its points instead of a `matrix(1 0 0 -1 …)` on each path. A picture that appears more than once on a page, such as an icon repeated across a diagram, is written once in `<defs>` and each copy is a `<use>` with its own id and `data-*` attributes. The font family and size that most text on a page uses are written once on the root `<svg>`, and `xml:space="preserve"` only on text whose spaces would otherwise change.

`--style-classes` goes further: each set of `fill`, `stroke` and font attributes that repeats becomes one `<style>` rule, and the elements get a `class` instead.

```bash
docsvg transform sheet.svg --output sheet-small.svg --style-classes
```

The page renders the same. Use it when uncompressed size matters, for example SVG in a prompt or a file served without gzip: worksheets and diagrams shrink by about a fifth. After gzip it helps only large repetitive pages (about 6 % on a 10,000-row worksheet or a dense diagram); on small pages gzip already finds the repetition, and the stylesheet makes the file a little larger. It is off by default. Tools that read `fill="…"` attributes rather than CSS, including the plain `docsvg reverse` reader, lose these styles. An SVG that already has a `<style>` element, `class` attributes or animation is left as it is.

## Keep conversions in a library {#library}

`docsvg library add report.pdf` converts into a per-user library instead of a folder you name, and converting the same file with the same options again reuses that result. `docsvg library list`, `find` and `path` find entries and their pages later. See [Keep and find converted files](library.md).

## Prepare pages for AI {#ai}

| Command | What it does |
|---|---|
| `docsvg prompt FILE [--mode text\|both\|svg\|outline] [--pages 1,3-5] [--max-tokens N] [--format xml\|markdown\|json] [--keep-audio]` | Writes the pages ready for a prompt: text with positions in reading order, compact SVG, or both, within an estimated token budget. A file that moves or plays sound as code gets a media line, and its audio coefficients are left out unless `--keep-audio`.  `--mode outline` sends the text and the parts that have an id, with their boxes, instead of the drawing. |
| `docsvg check FILE.svg [--png FILE.png] [--json] [--reference IMAGE] [--before SVG] [--at SECONDS]` | Checks SVG a person or a model wrote: markup, scripts and external references, shapes off the page, text overflowing its box or overlapping. Exit status 1 means findings. It also says how long an SVG moves and how much sound it carries as code, checks its audio windows, and draws such a file as it stands at `--at SECONDS` (the start by default), decodes its sound to find captions with none, and reports embedded media, images that are not what they claim and DOCTYPE entities.  `--reference IMAGE [--diff FILE]` scores the drawing against a picture (pixels, structure, edges, tokens); `--before SVG [--allow IDS]` lists what an edit changed by id and reports changes outside `--allow`; `--protect [--approve X,Y,W,H]` draws both and counts pixels changed outside the approved rectangles. |
| `docsvg media FILE.svg [--wav FILE.wav] [--no-background] [--frames DIR] [--at S,S…\|--every S] [--json]` | Plays back an SVG that moves and speaks as code (Qwen-SVG style) without running its script: the captions with their seconds, when sound is heard, the decoded sound as WAV, and PNG frames at the given seconds. See [code as media](ai.md#media-playback). |
| `docsvg motion validate\|frames\|export\|sample\|draft\|schema ASSET.svg MOTION.json` | Editable motion for a still SVG: checks a motion document against the asset (ids that no longer resolve are named), draws PNG frames, writes one state as animated SVG or Lottie and says what was dropped. See [Motion for SVG assets](motion.md). |
| `docsvg motion read\|findings ASSET.svg [MOTION.json]` | An SVG that moves read as video, without encoding one: `--metadata`, or frames every 1/`--fps` s of `[--start, --end)` at `--size` and `--crop`, the interval's sound as WAV and `read.json`; `findings` saves a model's timed findings as annotations and refuses another revision. See [Show a model SVG motion as video](video-read.md). |
| `docsvg robotlog topics\|read\|findings\|deviations\|schema RUN.mcap` | A ROS 2 recording read without ROS: the camera's recorded frames nearest to the seconds asked for, with the difference and the robot's position, and a model's timed findings as annotations on the calibrated floor plan; `deviations` places what differs from the drawing where the laser confirms it. See [Robot recordings on the floor plan](robotlog.md). |
| `docsvg spatial map\|verify\|locate\|overlay\|update\|schema` | A calibrated floor plan as a Nav2 map, read back and traced to its elements; `update` proposes a new one from the deviations a person accepted. See [Floor plans to robot maps](spatial.md) and [Map updates from a robot's round](map-updates.md). |
| `docsvg layered validate\|preview\|edit\|extract\|export\|import\|review\|evaluate\|schema DOC.json` | Layered design assets from one picture: checks a layer document, shows it beside its source, moves, hides, recolours and re-words layers, extracts one part on its own, exports SVG, PNG or Office and says which layers stay pictures. See [Layered assets from a picture](layered.md). |
| `docsvg simtest bind\|check\|run\|evaluate\|adapters\|schema CONTRACT.json` | Simulation tests from a drawing: binds regions, keep-out areas, targets and paths to SVG elements with the drawing's revisions, refuses unit, frame, calibration and stale-drawing mismatches and unsupported inputs before running (exit status 3), runs the built-in fake kinematic adapter or judges a recorded trace, and draws the result over the drawing. See [Simulation tests](simtest.md). |
| `docsvg counterexample check\|generate\|replay\|schema SPEC.json` | Counterexamples from a drawing: varies shelf spacing, object placement, start, sensor dropout, noise, delay and speed of a simtest scene, refuses unit, frame, calibration and stale-revision mismatches, missing assets and unsupported physics before generating (exit status 3), runs each valid case on the built-in fake adapter, counts pass, fail, invalid, excluded and incomplete, shrinks each failure to a boundary and writes a dataset with SVG overlays; `replay` judges the recorded traces again. See [Counterexamples](counterexample.md). |
| `docsvg failure context\|test\|differences\|schema SPEC.json` | A model's hypotheses about why a recorded run failed, each tried by varying one variable of a counterexample specification: reproduced, not reproduced, inexpressible or untested, never a cause; a reproduced one is laid beside the recording at the same seconds. Exit status 3 when the specification or the answer is refused: see [Failure hypotheses](failure-hypotheses.md) |
| `docsvg demonstration context\|draft\|schema SETUP.json` | A draft work card and action sketches from the steps a model saw in a recording of a person showing the task: every quote is looked up in the documents, a step over a limit or in a keepout area is rejected with the reason, and one that could not be confirmed waits behind a safety hold. Nothing runs until a person approves it. Exit status 3 when the setup or the answer is refused: see [Work card drafts from a demonstration](demonstrations.md) |
| `docsvg scout list\|run\|context\|draft\|schema CORPUS.json` | Looks for conversion defects in public files listed by URL, SHA-256 and licence: converts each in a process of its own within limits, notes crashes, timeouts, many warnings, missing text and blank pages, and keeps an issue draft of a model only when its small made-up file shows the same symptom. Downloads nothing and files nothing. Exit status 1 when something is left, 3 when an input was refused: see [Look for defects in public files](scout.md) |
| `docsvg motion fit context\|round\|schema ASSET [MOTION]` | Brings a motion closer to a reference video with a model's keyframes: draws the SVG at the seconds of the video's frames, measures the difference by picture or by the places of the elements, and gives the worst seconds back until it is within an error or stops improving. Exit status 0 only when within: see [Fit a motion to a reference video](motion-fit.md) |
| `docsvg labelled scenes\|prepare\|collect\|agreement\|schema` | Makes labelled pictures for a robot's perception from a drawing: scenes with one thing changed and their masks for your own image model, what an inspector is told about each picture, a dataset of only the pictures that passed, and how often a model inspects as a person does: see [Make labelled pictures for a robot from a drawing](labelled-images.md) |
| `docsvg redraw lines\|context\|judge\|schema` | Draws only the lines a pen machine left out: takes the line layers of a layered picture, lays a photograph of the sheet over the work plan, checks a model's claims against the photograph's pixels, and writes the run with which `docsvg work gcode` draws the supported ones again. Exit status 1 when there are none: see [Draw only the missing lines again](redraw.md) |
| `docsvg trace index\|query\|overlay\|import\|adapters\|schema SESSION.json` | Drawing elements and firmware traces: links SVG elements, an action log and firmware instruction traces of one run (exact operation ids first, then bounded time windows; ambiguous matches are not chosen), refuses another run, drawing revision, calibration or build (exit status 3), answers element, operation, time, address, function and line queries and draws the activity over the drawing. See [Drawing elements and firmware traces](firmware-trace.md). |
| `docsvg kernel-eval kernels\|run\|import\|compare\|table\|schema` | Kernel quality against cost: runs geometry kernels (curve flattening, simplification, path compaction, rendering) over a sweep of parameters on SVG cases, judges each output against an independent reference in physical units, counts its cost (abstract instructions, points, bytes, pixels), writes `report.json` and `pareto.svg`, imports external measurement traces and compares a candidate kernel with a baseline, quality first; refusals exit with status 3. See [Kernel quality and cost](kernel-eval.md) |
| `docsvg sketch validate\|render\|import\|patch\|project\|resolve\|encode\|decode\|replay\|metrics\|profile\|schema SKETCH.json` | Action sketches for robot policies: boxes, points, arrows, paths and rotation cues on one observation with ids, revisions and provenance; checks them with codes, draws the editing overlay and the policy picture, reads a hand-edited SVG back as a patch, applies patches on their revision only, projects coordinates to view, device or page, resolves them through a supplied calibration with a status per place, encodes and decodes the Action-Sketcher answer format against recorded responses and replays recordings. No model or robot is used. See [Action sketches for robot policies](action-sketches.md). |
| `docsvg workspace init\|apply\|query\|render\|replay\|fork\|run\|schema` | A visual workspace for reasoning: applies typed geometry operations on a revision (a call on an older one is a conflict, exit status 3), measures overlaps, margins, distances and angles with their exactness, draws a cropped SVG or PNG and replays the log. See [Visual workspace](workspace.md). |
| `docsvg condition export FILE.svg --output DIR [--select IDS] [--region NAME=X,Y,W,H] [--protect IDS] [--size WxH]` and `docsvg condition composite IMAGE --conditions DIR --output FILE.png [--fit contain\|cover\|stretch]` | Draws an SVG layout as outline, mask and ID mask pictures for an image generation model, and lays the protected text and logos back over what it generates. See [Layouts as conditions for image generation](conditions.md). |
| `docsvg mcp [--root DIR] [--library DIR]` | Serves convert, read, check, draw and library search to an AI agent over MCP |
| `docsvg mcp --transport http`, `--transport responses` | Opt-in: the same tools over Streamable HTTP on `127.0.0.1` with a bearer token, or as function tools for an app that calls the OpenAI Responses API; see [Responses API](responses-api.md) |

See [SVG for AI prompts](ai.md) for examples and [Installation](installation.md#mcp) to connect an agent.

## Use it from other tools {#integrations}

| Tool | How |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`, see [CI and GitHub Actions](ci.md) |
| GitHub CLI | `gh docsvg convert report.pdf --output preview/report` after `./scripts/install-gh-extension.sh` |
| AI assistants | The Claude Code and Codex plugins call `docsvg` for you, and `docsvg mcp` serves it to any MCP client, see [SVG for AI prompts](ai.md) |

## Common errors {#errors}

| The `Caused by:` line starts with | Cause and fix |
|---|---|
| `invalid input: output directory must be empty` | The folder already has files. Use a new folder or empty this one. |
| `unsupported input` | The format was not recognised. Check the extension, or `docsvg formats <extension>`. |
| `safety limit exceeded` | The file is larger than a limit. The message names the limit; raise it only if you trust the file. |
| `I/O error` | The input does not exist or the folder cannot be written. |

## Pitfalls {#pitfalls}

> [!WARNING]
> **The output folder must be new or empty.** docsvg never overwrites or deletes files: if the folder has anything in it, the command stops before writing, with `invalid input: output directory must be empty`.

> [!WARNING]
> **One input per run.** To convert several files, loop over them with one output folder each, as in [Convert many files](#batch).

> [!WARNING]
> **Raising a safety limit is not a fix.** `--max-input-mib`, `--max-entry-mib` and `--max-xml-events` stop oversized or hostile files. Lower them for untrusted uploads, and raise one only for a file you trust.

> [!WARNING]
> **`--outline-embedded-pdf-text` turns text into shapes.** The page looks exactly like the PDF, or like the Word file as far as its embedded fonts go, but its text can no longer be selected. Check that the font license allows it.

> [!WARNING]
> **`reverse` does not rebuild Office documents.** In PowerPoint, Word and Excel output each page is a vector picture; the original layouts, paragraphs and formulas are not rebuilt. See [Write SVG back into another format](#reverse).

## Related pages {#related}

- [Reference: command line](https://ryusui-hiro.github.io/document-svg/reference.html#cli): Every option and its default.
- [Reading conversion reports](reports.md): What `conversion.json` and `--json` contain.
- [CI and GitHub Actions](ci.md): Run docsvg in a workflow and preview changed documents.
- [Images to SVG](images.md): The tracing options for pictures and scans.
