---
name: document-svg
description: Convert PDF, Office/OpenDocument, draw.io/Visio/BPMN and other diagrams, CAD/CAM/3D, CAE meshes, raster images, charts, data and math files into per-page SVG with the local docsvg CLI; preview, minify or clean SVG; and package SVG pages into PPTX, DOCX, XLSX, PDF, draw.io, CAD, HTML viewer, PNG or WebP. Use for document previews, batch conversion, keeping conversions in a local library to find, link and reuse later, reading documents into a model's context as positioned text within a token budget, checking SVG a model wrote, tracing pictures into SVG, and round trips back to Office or draw.io. Always report conversion warnings; draw.io library shapes stay labelled placeholders unless their stencil files are passed, and reverse embeds SVG pages as pictures, so it never rebuilds Office text, tables, cells or formulas.
---

# Document SVG

`docsvg` converts one input file into a directory of `page-NNNN.svg` files plus
`conversion.json`, and packages SVG pages back into other formats. Every script
below lives in this skill's `scripts/` directory; call it by its absolute path.

## Choose the operation

| The user wants | Run | Notes |
|---|---|---|
| SVG pages from a document, diagram, CAD, mesh, chart, data or math file | `scripts/convert-document.sh INPUT [OUTPUT_DIR] [options]` | Default output: `<input-stem>-svg` beside the input |
| draw.io/Visio pages whose library shapes are drawn, not boxed | add `--stencils LIBRARY.xml` (repeatable; a file or directory) | Only stencil files the user supplies; the repository bundles none |
| SVG that opens again as an editable draw.io diagram | add `--embed-drawio-source` when converting a `.drawio` | Required for `reverse` to restore editable shapes |
| A photo, scan, drawing or logo as vector outlines | convert the PNG/JPEG/BMP/GIF/WebP; tune `--raster-tones N` (1–16, default 8; 1 = black and white) and `--raster-fidelity high` | Grayscale only: colour is not kept. `--svgz` shrinks large traces |
| PNG previews to show inline | `scripts/render-preview.sh SVG_FILE_OR_DIR NEW_PREVIEW_DIR [width]` | Needs Python 3 and `rsvg-convert` |
| Smaller or cleaner SVG | `scripts/transform-document.sh INPUT [OUTPUT] [options]` | Accepts one file or a page directory |
| PPTX, DOCX, XLSX, PDF, draw.io, CAD/CAM/3D, HTML, PNG, WebP, UI code from SVG | `scripts/reverse-document.sh SVG_FILE_OR_DIR NEW_OUTPUT_FILE` | Office semantics are not reconstructed |
| Keep a conversion to find or link later, or reuse one made before | `scripts/run-docsvg.sh library add INPUT [--tag T]` / `library find INPUT` | See "Library"; same bytes and options are not converted twice |
| A document's content in the conversation, cheaply | `scripts/run-docsvg.sh prompt INPUT --mode text [--pages P] [--max-tokens N]` | See "Reading for a model"; `--mode both` adds the drawing |
| Checking SVG you wrote or edited | `scripts/run-docsvg.sh check FILE.svg --png FILE.png --json` | Then look at the PNG; findings are estimates |
| Whether a format is supported and how faithfully | `scripts/run-docsvg.sh formats QUERY --details` | `A` faithful, `B` traced, `C` rebuilt |
| A new cloud or business architecture diagram | see "Architecture diagrams" below | Separate Python tooling; needs the repository checkout |

If the request is ambiguous (for example "make this editable"), ask which target
the user means instead of guessing; see "Reverse" for what each target keeps.

## Convert

1. Resolve the input to one local file. If you are unsure the format is
   supported, run `scripts/run-docsvg.sh formats <extension> --details`.
   If the user keeps conversions in the library, or says the file was
   converted before, use "Library" below instead.
2. Pick an output directory. Without one, the wrapper uses `<input-stem>-svg`
   beside the input. It refuses a non-empty directory (exit 73); never clear
   one unless the user asked.
3. Run `scripts/convert-document.sh INPUT [OUTPUT_DIR] [options]`. Options:
   - `--stencils PATH`: draw.io shape library XML, file or directory, repeatable.
   - `--embed-drawio-source`: keep the draw.io source in each SVG.
   - `--raster-tones N`, `--raster-fidelity standard|high`: raster tracing.
   - `--svgz`: write `page-NNNN.svgz` (gzip); not every viewer opens it.
   - `--jobs N`: parallel PDF pages only.
   - `--outline-embedded-pdf-text`: only when the user puts PDF visual fidelity
     above editable text; report every font-rights warning it produces.
   - Keep the default `--max-*` limits unless the user needs other bounds.
4. Read `OUTPUT_DIR/conversion.json` and report `page_count`, `source_format`,
   the output directory, every top-level `warnings` entry and each page's
   `warning_count`. Any warning means the result needs review; never call it a
   perfect reproduction.
5. Report placeholders explicitly. A warning such as "drawio shape
   'mxgraph.aws4.lambda' comes from a shape library" means that shape is a
   labelled rectangle. Name those shapes, say which ones were drawn from the
   stencils the user passed, and offer to convert again with `--stencils`.
6. When visual fidelity matters, render previews (below) and look at them.

For the limits of a specific format, prefer `formats QUERY --details`. Builds
older than 2.1.0 reject `formats` ("unexpected argument"); then search
[references/format-limits.md](references/format-limits.md) for the extension
instead of reading it whole.

## Library

The library keeps one folder per converted file under `DOCSVG_LIBRARY` (by
default `~/.local/share/document-svg/library`), records the source's name,
path and SHA-256, and reuses an entry when the same bytes are converted again
with the same drawing options and docsvg version. Use it when the user wants
to keep, find or link a conversion, or converts the same documents repeatedly.

- Before converting a file the user may have converted already, run
  `scripts/run-docsvg.sh library find INPUT --json`. Exit status 1 means it is
  not there. Otherwise tell the user which entry matched and use its pages.
- `library add INPUT [--title T] [--tag T]... [--keep-source] [options] --json`
  converts or reuses. Report `reused`, the entry `id`, `directory`,
  `page_count` and `warning_count`; when `report` is present, report its
  warnings as in "Convert". Every conversion option works here.
- `library list [QUERY] --json`, `library show ID --json` and
  `library path ID [--page N]` find entries and the absolute paths of their
  pages. An id can be shortened to 4 or more characters.
- For anything shared or published, `library export ID --output NEW_DIR`
  copies the pages out; a library path is only for the user's own notes. An
  entry folder can be passed straight to `reverse-document.sh`.
- `library remove ID` deletes the entry and its pages: confirm first.
- A build older than the library rejects these commands; say so and suggest
  updating docsvg instead of falling back silently.

## Reading for a model

`docsvg prompt INPUT` puts a document's pages into the conversation. INPUT is
a file docsvg converts, a library entry id's folder (`library path ID`), a
folder of pages or one SVG.

- `--mode text` (start here) gives each page as `(x, y) text` lines in reading
  order, in page units from the top left: a fraction of the SVG's tokens, and
  the positions still separate columns, headers and footers.
- `--mode both` adds the page as compact SVG (one decimal, no metadata) for
  questions about layout, colour, charts or shapes; use it on the few pages
  that need it. `--pages 1,3-5` and `--max-tokens N` bound the size; pages
  that do not fit are named in `<omitted>`, never cut in half.
- A `<warnings>` tag means the conversion was approximate (a `Page N:` line
  names the page): say so.

## Checking generated SVG

After writing or editing SVG, run
`scripts/run-docsvg.sh check FILE.svg --png FILE.png --json`, then read the
PNG. It finds markup that does not parse, scripts and external references,
shapes off the page, text running out of its box or off the page, and labels
drawn over each other. Widths are estimated from font size: fix what the
picture confirms, run it again, and stop after three rounds.

## SVG that moves or plays sound

Some SVG carries motion (SMIL elements, CSS `@keyframes`) and sound written as
code: Qwen-SVG keeps audio as `<cosine at=".." gainOffsetDb=".." bins="bin:coef ..">`
windows and `<band>` noise, played by a script in the file. `check` prints a
`media:` line (how long it moves, how many audio windows over which seconds),
reports malformed windows as `audio-code`, and `--png` draws the still frame.
`prompt` leaves the coefficients out and says so in a `<media>` line; pass
`--keep-audio` only when the coefficients themselves are the task. Do not edit
coefficients to change speech: change the subtitle `<text>`, name the time span
the audio must be regenerated for, and say that the sound was not changed. The
script is reported as active content: tell the user to open such a file on its
own or in a sandboxed frame, never inline, and that PNG, PDF and Office copies
are silent stills. `prompt` lists timed captions in a `<timeline>` and when
sound is heard, and `check` reports `caption-audio` when the decoded sound is
silent while a caption is shown.

To see or hear one without a browser, run `docsvg media FILE.svg` (captions
with their seconds and when sound is heard), add `--frames DIR --at 1,3.5` to
look at moments, or `--wav FILE.wav` to listen; `check --at SECONDS --png`
draws one moment. It decodes the audio code and applies SMIL and `@keyframes`
without running the file's script. Notes name what it did not play back
(`animateMotion`, click-started animation). `embedded-media` (`<video>`,
`<iframe>`, HTML `<audio src>`) and `embedded-image` (a `data:` image that is
not the type it claims, or is huge) are findings to fix or explain, not to
ignore.

## Closing the loop

- Traced or redrawn from a picture: `check FILE.svg --reference PICTURE.png
  --diff DIFF.png`. Read pixels, structure and edges (0 to 1) and the token
  count, look at the red differences, fix that part, about two rounds. A
  one-colour picture makes the pixel score meaningless; the output says so.
- Editing a named part: read the page with `prompt INPUT --mode outline`,
  change only the ids asked for, then `check NEW.svg --before OLD.svg --allow
  ID,ID` and undo any `unexpected-edit`.

## Remarks from a meeting recording

When the user has a model's remark candidates from a recorded review of a deck
(`docsvg annotate import-remarks --schema` prints their shape) and stills of
the recording listed with their seconds, run `scripts/run-docsvg.sh annotate
import-remarks REMARKS.json --frames FRAMES.json --input DECK --output
NOTES.json --report REPORT.json`. The page is decided by the frames and the
place by the quote; the model's page numbers are only compared. Report every
`unplaced` remark with its reason, every `page_claim_mismatch` flag, and that
every annotation is `needs_review`: it does not say the remark is right.
Never send a recording anywhere yourself; docsvg does not either.

## Long runs against a goal

When the user asks to improve conversion fidelity or a kernel over a long
(for example Persistent mode) run, work only against a goal file a person
wrote, on a dedicated branch: never push to main or merge, never edit the
goal, corpus or references, run the required checks yourself and score every
change with `scripts/run-docsvg.sh goal score GOAL --baseline LAST_KEPT.json
--check ID=passed --tokens N --output cards/NNNN.json`. Keep a change only
when the status is `accepted`; stop when `goal history` says so; end with a
pull request draft holding `goal table`. Details:
[references/improvement-goals.md](references/improvement-goals.md).

## Approval slides

When the user wants approval (稟議) slides whose numbers must match their data,
write a deck file (`scripts/run-docsvg.sh compose deck --schema`) with the
pages and data fields, write each page as a visual spec whose every number is a
`{{field}}` binding, and check it with `scripts/run-docsvg.sh compose deck
deck.json --data data.json --page ID --check page.json --png page.png`; fix
what it sends back (numbers typed into text, overflow, overlap, margins,
alignment, glyphs no font draws) and look at the PNG. Save the passing answers
as `{"pages": {"ID": [spec, ...]}}` and run with `--answers FILE --output DIR`
for `deck.pptx`, `deck.pdf` and `deck.report.json`. Report what the report says
stayed editable and became a picture, and its `known_limits` (PPTX connectors
are not glued). Details: `docs/guide/en/approval-decks.md`.

## Agents over MCP

`docsvg mcp` serves the same work as tools (`convert_document`, `read_pages`,
`check_svg`, `render_svg` with `at`, `play_media`, `animate_svg`, `read_motion_video` (an SVG that moves read as a video: frames of an interval at a chosen fps, size and crop, its sound, and a model's timed findings as annotations for review), `layered_asset`, `compose_visual`, `render_template`, `web_page`,
`fabricate_profile`, `simtest`, `counterexample`, `firmware_trace`, `kernel_eval`, `spatial_map`, `plan_work`, `validate_action_sketch`, `library_search`, `capabilities`) to any MCP client, and annotation tools that
need no model (`index_document` for page sizes, coordinate matrices and element
ids; `validate_annotations`, `resolve_annotations`, `hit_test`,
`draw_annotations`, `reanchor_annotations`; `verify_answer` checks a model's
grounded answer claim by claim against the cited pages, quotes and elements and
drops evidence that is not there, where supported means the text exists, not
that the claim is true; `compare_annotations` matches several models' sidecars
or grounded answers by place and returns agree, disagree, only_in, unresolved
and set apart, never deciding by majority; `read_session` and
`validate_session` read and dry-run an annotation session without writing), `evaluate_bindings` for field observations on
equipment drawings, `condition_export` and
`condition_composite`, which turn an SVG layout into outline and mask pictures
for an image generation model and put protected text back on its result,
`workspace_render`, `workspace_query` and `workspace_apply`, which keep a visual
workspace a model changes on a revision and measures exactly instead of guessing
from a picture, and
`validate_recipe` and `plan_recipe`, which check an inspection recipe and plan
it as a dry run (apply its proposals with `docsvg recipe apply`), and
`validate_work_card`, which checks a robot work card and whether its evidence
still resolves on the documents now, sending nothing to a robot. The Claude
Code plugin starts it for you; elsewhere register `docsvg mcp` as a stdio
server. It reads and writes only under the folder it starts in (or `--root`)
and the library.

## Preview

Markdown viewers, Quick Look and embedded browsers disagree about SVG, so show
a PNG companion:

```bash
scripts/render-preview.sh <svg-file-or-directory> <new-preview-directory> [width]
```

Read `preview.json` for page order, display the absolute `.png` paths and link
the original `.svg` files separately. The renderer refuses SVG with scripts,
external references or other active content, and refuses a non-empty output
directory; report a refusal rather than working around it.

## Transform

```bash
scripts/transform-document.sh <input.svg|page-directory> [output] [options]
```

Options: `--minify`, `--responsive`, `--monochrome '#000000'`,
`--precision N` (0–12), `--remove-metadata`, `--clean-paths`,
`--strip-empty-groups`. An output name ending in `.svgz` writes gzip; an
`.svgz` input with an `.svg` output decompresses.

- A file input defaults to `<stem>.transformed.svg` beside it, except inside a
  converted page directory (one holding `conversion.json`): there it defaults
  to `<directory>-transformed/<page name>` so the extra file cannot become an
  extra page in a later `reverse`.
- A directory input transforms every `.svg`/`.svgz` page into a new directory
  (default `<directory>-transformed`), keeping page names and order.

Report the size before and after each file and the options applied.

## Reverse

1. Resolve the input to one SVG/SVGZ file or a directory of pages. Pages are
   ordered by file name, so check that `page-NNNN.svg` names give the intended
   order, and that no unrelated `.svg` sits in the directory.
2. Choose a new output path; its extension selects the format: `.pptx`,
   `.docx`, `.xlsx`, `.pdf`, `.drawio`, `.dxf`, `.gcode`/`.nc`, `.gbr`, `.plt`,
   `.drl`, `.stl`, `.3mf`, `.obj`, `.ply`, `.step`, `.iges`, `.msh`, `.vtk`,
   `.dot`, `.mmd`, `.md`, `.csv`, `.tex`, `.png`, `.webp`, `.html`, UI code
   (`.jsx`, `.tsx`, `.vue`, `.svelte`) or `.datauri`. The wrapper refuses an
   existing output (exit 73).
3. Run `scripts/reverse-document.sh <input> <output> [options]` and report the
   format, page count and the warning lines it prints. It also names any file
   in the directory that is not a `page-NNNN.svg` page.
4. Always disclose the fidelity:
   - PPTX, DOCX and XLSX embed each page as an SVG picture with a PNG fallback
     (one per slide, page or sheet). Paragraphs, tables, cells, formulas,
     charts, comments and masters are not reconstructed. Never call it a
     restoration of the original document.
   - PDF output draws each page as a raster image at the page's exact size:
     its text cannot be selected or searched.
   - When the user wants to edit the result rather than look at it, add
     `--editable --json` for `.pptx`, `.docx`, `.xlsx` or `.drawio` output.
     Shapes, text boxes, paragraphs, cells (only for worksheets docsvg drew
     from an `.xlsx`) and connectors are then rebuilt from the drawing. Report
     the `editable` counts and every element or page that stayed a picture,
     with its reason; say that positions and fonts are approximate and that the
     original document's styles, masters, formulas and real charts are still
     not recovered. Older docsvg builds without `--editable` refuse the option.
   - `.drawio` is the one way back to editable shapes, and only for SVG that
     still carries its diagram source (`--embed-drawio-source`, or draw.io's own
     "Include a copy of my diagram" export). Report the number of restored pages
     the warning gives; the rest are pictures inside a diagram.
   - CAD/CAM/CAE outputs carry native geometry, toolpaths or meshes derived from
     the SVG shapes, not the original model.

## Architecture diagrams

Drawing a new cloud or business architecture diagram is authoring, not
conversion. It uses Python tooling in the repository checkout, which the
installed plugin does not contain:

- Read `docs/CLOUD_ARCHITECTURE.md`, then resolve real official icon IDs with
  `python3 authoring/cloud_icons.py search QUERY --provider azure|aws|gcp`.
  Fetch missing assets with `python3 authoring/cloud_icons.py fetch`. Never
  invent or redraw a vendor icon.
- For business diagrams, read `docs/BUSINESS_ARCHITECTURE.md`, start from a v2
  template (`python3 authoring/cloud_icons.py templates`), run `validate`, then
  `render ... --report`. Use sharp orthogonal connectors unless asked otherwise,
  inspect the SVG/PNG, and report the validator's warnings. Validation checks
  geometry, not whether the design would deploy.

Without a checkout, say so and offer to convert an existing diagram instead.

## When docsvg is missing

Every wrapper finds the CLI through `scripts/ensure-docsvg.sh` (in order:
`DOCSVG_BIN`, `PATH`, `~/.cargo/bin`, the release cache, a repository checkout
via `cargo run`). Exit code 69 means it found none and printed the options.
Show them and let the user choose; never run `ensure-docsvg.sh --install` or any
other installation without being asked. In Claude Code, `/document-svg:setup`
walks through the same choice.

## Safety

- Encrypted PDFs are rejected; do not try to bypass access controls.
- Macros, scripts and external references in inputs are never executed or
  fetched; say so if the user expects them.
- DICOM previews omit patient attributes from the page, but burned-in pixel
  text remains. Do not describe a DICOM preview as anonymized.
