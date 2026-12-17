# SVG for AI prompts

docsvg turns the pages of a file into SVG, which a language model can read as text and imitate.

SVG is text. A language model can read it, quote it, compare it and write it. That makes docsvg a bridge between the files people use (slides, spreadsheets, CAD drawings, diagrams, scans) and the models that cannot open them: convert a file, and its pages become text a model understands, including where each shape is, what colour it has and what it says.

This guide shows how to give a model documents to read within a token budget, use converted SVG as **few-shot examples** so a model draws new pictures in your own style, check what a model wrote, and let an agent such as Claude Code, Codex or GitHub Copilot do all of it through docsvg's MCP server.

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A model to send the prompt to. The examples work with any current model.
- For the few-shot example, a checkout of the repository, which holds `samples/few-shot/`.

## Make SVG small enough for a prompt {#shrink}

Converted pages carry metadata and five decimal places. Remove what a model does not need:

```bash
docsvg process.bpmn --output out/process --no-metadata
docsvg transform out/process/page-0001.svg --output process.svg --minify --precision 1 --remove-metadata
```

For the process diagrams below, that turns about 12 KB into 9 KB, roughly 2,500–3,500 tokens per diagram. Two examples and a request fit comfortably in any current model's context.

| Option | Effect in a prompt |
|---|---|
| `--precision 1` | One decimal place is still finer than a model needs to place shapes. |
| `--remove-metadata` | Drops `<metadata>`, `<desc>` and `data-*` attributes. |
| `--minify` | Drops comments and indentation. |
| `--monochrome` | Use only when colour does not matter: it makes examples shorter and more uniform. |

## What SVG gives a model, and what it does not {#why}

- **Exact text with its place on the page.** Labels stay as text, each with coordinates, so a model can quote a figure, tell table columns apart and say where on page 3 it found something, without OCR guessing at the letters.
- **One format for many sources.** A PowerPoint slide, a draw.io diagram, a BPMN process and a DXF floor plan all become the same kind of SVG, so one prompt and one agent tool work for all of them.
- **A style a model can copy.** Colours, stroke widths, fonts, corner radii and arrowheads are written out, so two or three examples teach a model a house style exactly.
- **Output you can check.** What a model writes back is SVG too: docsvg can check it, draw it and package it as PowerPoint or draw.io.
- **Not a picture.** Research benchmarks find that models answer "what does it look like" questions about long SVG worse than about the same picture as an image, and worse as the SVG gets longer ([VGBench](https://arxiv.org/abs/2407.10972), [SVGenius](https://arxiv.org/abs/2506.03139)). Send the text first; add the page's SVG for structure, and a PNG when appearance matters.

## Use cases {#use-cases}

| You want to | Send the model | With |
|---|---|---|
| Ask questions about a 60-slide deck or a long report, and get the page and position of each answer | Text with positions, page by page, within a token budget | `docsvg prompt deck.pptx --mode text --max-tokens 30000` |
| Compare two versions of a spreadsheet or a contract | The text of both, side by side | `docsvg prompt v1.xlsx --mode text` and the same for v2 |
| Ask about a chart, a floor plan or a diagram | Text and the page's SVG for that page only; a PNG too if colours or shapes matter | `docsvg prompt report.pdf --pages 7 --mode both` |
| Draw a new diagram in your house style | Two or three converted diagrams as examples | [Few-shot example](#few-shot) |
| Change a label or add a step to an existing diagram | The diagram's SVG and the change; local edits are what models do best | `docsvg prompt flow.drawio --mode svg`, then `docsvg check` |
| Make sure a model's SVG is usable | Its answer, checked and drawn, then the findings back to the model | `docsvg check answer.svg --png answer.png` |
| Read, check or show an SVG that moves and plays sound as code (Qwen-SVG style) | Text, drawing and a one-line media summary, without the audio coefficients | [Code as media](#code-media) |
| Fix a drawing traced from a picture, or keep an edit to the parts asked for | The drawing scored against the picture, and the parts that changed by id | [Close the loop](#feedback) |
| Let an agent do all of this in your repository | Nothing by hand: the agent calls docsvg's tools | [Agents](#assistants) |

What a page costs, measured on the repository's samples with `docsvg prompt` (tokens are estimated as characters / 3):

| Sample (2 pages each) | `--mode text` | `--mode svg` | `--mode both` |
|---|---|---|---|
| PDF with a table | about 260 | about 2,900 | about 3,100 |
| PowerPoint with a chart | about 470 | about 2,600 | about 3,000 |
| Word document with styled text | about 1,700 | about 23,500 | about 25,200 |

Text is 5 to 14 times cheaper than SVG here, which is why `--mode text` is where to start. A page image has a fixed cost set by its size instead (Claude counts at most about 1,600 tokens for a standard image, see [Vision](https://platform.claude.com/docs/en/build-with-claude/vision)), but its text is read from pixels, not given exactly.

## Example: few-shot process diagrams {#few-shot}

The repository's [`samples/few-shot/`](../../../samples/few-shot/) folder holds a complete, reproducible example.

1. Two process diagrams are written in BPMN, a standard notation for business processes: [order fulfillment](../../../samples/source/sample.bpmn) and [invoice approval](../../../samples/few-shot/source/invoice-approval.bpmn).
2. docsvg converts each one to SVG and shrinks it as above. Both come out in the same house style: green start events, blue rounded tasks, yellow gateways, red end events, slate connectors.
3. The two SVGs go into [a prompt](../../../samples/few-shot/prompt.md) as examples, each after a one-sentence description of the process. The prompt ends with a description of a third process, *return handling*, that has no BPMN file.
4. A model (Claude) answers with a new SVG: [`return-handling.svg`](../../../samples/few-shot/response/return-handling.svg).

| Example 1 (from docsvg) | Example 2 (from docsvg) | Answer (written by the model) |
|---|---|---|
| ![Order fulfillment](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/order-fulfillment.svg) | ![Invoice approval](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/invoice-approval.svg) | ![Return handling](https://ryusui-hiro.github.io/document-svg/assets/samples/few-shot/return-handling.svg) |

The answer uses the same page, shapes, colours, fonts and arrowheads as the examples, without being told any of them: the examples carried the style. The structure is new: four steps instead of two, and the rejected item is routed around the right side to reach the end event without crossing its label.

The prompt has this shape:

```text
System: You draw business process diagrams as SVG in our house style. Use the same page size,
shapes, colours, stroke widths, fonts and arrowheads as the examples. Answer with one complete
SVG document and nothing else.

User: Draw the order fulfillment process. An order is received and validated. ...
Assistant: <svg ...>…</svg>

User: Draw the invoice approval process. An invoice is received and checked. ...
Assistant: <svg ...>…</svg>

User: Draw the return handling process. A return is requested, then the item is received and
inspected. A gateway asks "Item OK?": yes refunds the customer, no sends the item back. Both end
at "Closed".
```

`python3 scripts/make_samples.py` rebuilds the examples and the prompt from the BPMN files, and checks that the answer parses and renders.

### Tips for few-shot SVG {#tips}

- **Two or three examples in one style** teach more than one long example. Pick examples that use the shapes you want in the answer.
- **Describe each example in one or two sentences**, in the same words you will use for the request. The model learns the mapping from words to shapes.
- **Fix the page.** Same `viewBox` and page size in every example, so the model keeps the scale.
- **Shrink, but keep ids.** Ids such as `bpmn-shape-Validate_Order` tell the model what each element is; `--remove-metadata` keeps them.
- **Ask for SVG only**, then check it (next section) before you use it.

For slides, examples can also be company slides converted to SVG, or only the colours and fonts read out of them when the slides cannot leave: `docsvg compose deck` gives a model each page's examples, a starter page and the data fields, and takes numbers from the data, not from the model. See [Approval decks](approval-decks.md).

## Check what the model wrote {#check}

Generated SVG goes wrong in the same few ways: labels longer than their boxes, labels drawn over each other, shapes placed off the page, markup that does not parse, and now and then a script. `docsvg check` finds those and draws the result:

```bash
docsvg check answer.svg --png answer.png
```

```text
answer.svg: text-overflow: text at (390, 253) runs about 30 units past the edge of its box [Send item back]
```

Exit status 0 means nothing was found, 1 means findings, 2 means a file could not be read or drawn. Text widths are estimated from the font size, so a finding is a place to look: open the PNG to decide. A loop that works:

1. The model writes SVG.
2. `docsvg check answer.svg --png answer.png --json`.
3. Give the findings and the PNG back to the model and ask it to fix only what the picture confirms.
4. Repeat, at most three times.

A `<use>` is checked where it draws: the shape, group, symbol or nested `<svg>` it refers to, at that element's own coordinates moved by the use's `x` and `y`, under the transforms of the use and its ancestors. A use that names an id the file does not have, or that leads back to itself, draws nothing and is reported as `broken-reference`; a use of another file is an `external-reference` and is not fetched.

A part hidden with `display="none"`, as an attribute or in its `style`, is not drawn, so it is left out of the overlap, overflow and off-the-page checks; scripts, links and markup inside it are still checked. A `display` attribute is not taken as hiding anything when a style sheet sets `display`, nor an inline style when a style sheet has an `!important` rule, nor a `display` an animation changes.

In a file that moves, two lines drawn over each other are excused only when the times their own `<text>` elements are shown, by SMIL or CSS animation on them or on a group around them, never meet; one ending as the other begins is fine. Lines that are not timed, that are on screen together for a while, or whose timing is not followed (an event or another animation's end as `begin`, `min`, `max`, splines, a CSS selector that is not applied) are reported. Captions are told apart by element, not by their words, and scripts are never run.

Then hand the result on:

```bash
docsvg reverse answer.svg --output answer.pptx    # for people who use PowerPoint
docsvg reverse answer.svg --output answer.drawio  # to keep editing it in draw.io
```

Show a model's SVG to people only through an `<img>`, as for any SVG you did not write yourself ([why](web.md#safety)).

## Give a model documents to read {#read}

`docsvg prompt` converts a file and writes its pages ready for a prompt:

```bash
docsvg prompt q3-review.pptx --mode text --max-tokens 20000 > pages.txt
```

```text
<document source="q3-review.pptx" format="pptx" pages="2">
<page number="2" width="720" height="405">
<text>
(36, 58) Q3 at a glance: record quarter, margin up
(48, 101) REVENUE
(213, 101) YOY GROWTH
(48, 130.8) $48.2M
(213, 130.8) +32.4%
…
</text>
</page>
</document>
```

- Each line is `(x, y) text` in page units, origin at the top left, in reading order. The positions let a model keep table columns and headers apart and say where an answer came from.
- `--mode both` adds the page as compact SVG after its text; `--mode svg` sends only the SVG. Use them for the pages whose drawing matters.
- `--pages 1,3-5` picks pages. `--max-tokens N` stops before the estimate passes N; pages that do not fit are named in an `<omitted>` tag, never cut in half.
- `--format markdown` or `--format json` write the same pages for other prompt styles or your own code.
- The input can be a file docsvg converts, a folder of pages, a library entry folder (`docsvg library path ID`) or one SVG. Conversion warnings come first in a `<warnings>` tag: tell the model the pages are approximate. The document's own warnings come before those of the pages sent, which name their page (`Page 3: …`, in the order the pages are given, once each); pages that are not sent add none, and the warnings count toward `--max-tokens`.

From Python, `preview()` and `transform()` build the same thing by hand:

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
```

### Ask for answers with evidence {#grounded}

To check an answer against the document instead of trusting it, ask for claims with locations, and allow "not in the document" as an answer:

```bash
docsvg prompt estimate.pdf --mode outline --format json > pages.json
docsvg annotate answer-schema --strict > grounded-answer.strict.schema.json
```

```text
Answer only from the pages below and return JSON that matches the schema.
Split the answer into claims. For every claim give the page number as shown,
copy the exact words from the page text into quote.exact, and add the element
id from the outline when the words are in a table cell. If the pages do not
answer the question, return answerStatus "not_in_document" and no claims.
```

`docsvg annotate verify-answer answer.json --input estimate.pdf` (or the read-only `verify_answer` tool) then looks every citation up and drops the ones that are not there; see [Grounded answers](grounded-answers.md). `supported` means the cited words exist where cited, not that the claim is true.

To set two models' answers or annotations side by side, `docsvg annotate compare a.json b.json --input estimate.pdf` (or the read-only `compare_annotations` tool) matches them by place and shows only where they disagree or one of them is silent; nothing is decided by majority. See [Comparing models' annotations](model-comparison.md).

For remarks made about a deck in a recorded meeting, ask a video-reading model for remark candidates in the shape `docsvg annotate import-remarks --schema` prints; `docsvg annotate import-remarks remarks.json --frames frames.json --input deck.pptx` decides each remark's page by comparing the recording's frames with the pages and its place by the quote, and keeps the rest with the reason. The model's page numbers are only compared, and every annotation needs review. See [Remarks from a meeting recording](meeting-remarks.md).

For gauges filmed on an inspection round, `docsvg binding video-question binding.json --recording round.mp4` writes the question for a video-reading model (tags and units, never the normal range), and `docsvg binding import-video` turns its answers into observations for `docsvg binding evaluate`: every value inferred, its evidence the recording's SHA-256 and seconds, sounds kept as notes. See [Readings from an inspection video](bindings.md#video).

## Agents: Claude Code, Codex and GitHub Copilot {#assistants}

`docsvg mcp` is a [Model Context Protocol](https://modelcontextprotocol.io/) server. An agent that connects to it gets these tools:

| Tool | What the agent does with it |
|---|---|
| `library_search` | Finds documents already converted, by title, tag or file name |
| `convert_document` | Converts a file into the [library](library.md), or reuses the entry it already has |
| `read_pages` | Reads pages as text with positions, or with their SVG, within a token budget |
| `check_svg` | Checks SVG it wrote, as `docsvg check` does |
| `render_svg` | Draws SVG as a PNG image it can look at |
| `compose_visual` | Draws a diagram from a [visual spec](compose.md) into SVG, PNG, PDF and PPTX, and says what each keeps editable |
| `workspace_render`, `workspace_query`, `workspace_apply` | Looks at, measures exactly and changes a scene on the revision it read, with conflicts instead of overwrites: see [Visual workspace](workspace.md) |
| `render_template` | Fills a [production template](templates.md) from CSV or JSON rows and draws every record at every channel size, with a manifest of what each output lost or kept editable |
| `condition_export`, `condition_composite` | Turns an SVG layout into outline, mask and ID mask pictures for an image generation model, and puts protected text and logos back on what it draws: see [Layouts as conditions](conditions.md) |
| `read_motion_video` | Reads an SVG that moves as video for a model that chooses its seconds, frame rate, size and crop: frames, the interval's sound and a record, and timed findings as annotations, read-only: see [Show a model SVG motion as video](video-read.md) |
| `layered_asset` | Checks, previews, edits, extracts and exports a picture split into layers, and says which layers stay pictures: see [Layered assets from a picture](layered.md) |
| `fabricate_profile` | Makes a plate with through holes from the outlines of an SVG or DXF, in real units, and reads the files back; see [Fabrication](fabrication.md) |
| `simtest` | Checks a simulation test contract before running, runs it on the built-in fake kinematic adapter or judges a recorded trace, read-only: see [Simulation tests](simtest.md) |
| `counterexample` | Checks a counterexample specification or generates and judges its cases in memory on the built-in fake adapter, read-only: see [Counterexamples](counterexample.md) |
| `firmware_trace` | Links SVG elements, an action log and firmware instruction traces of one run and answers element, operation, time and code queries, read-only; refuses another drawing revision or build: see [Drawing elements and firmware traces](firmware-trace.md) |
| `kernel_eval` | Runs a kernel evaluation plan, compares two kernels or attaches an external measurement trace in memory, read-only: see [Kernel quality and cost](kernel-eval.md) |
| `validate_action_sketch` | Checks an action sketch drawn on a camera frame, reads an edited overlay SVG back as a patch and previews what a policy would be given, read-only; no model is run: see [Action sketches for robot policies](action-sketches.md) |
| `spatial_map` | Turns a calibrated SVG or DXF floor plan into a Nav2 occupancy map, keepout mask and zones file, and reads them back; refuses without a calibration; see [Floor plans to robot maps](spatial.md) |
| `plan_work` | Plans drawing and capture work from an SVG for a calibrated two-axis machine and checks it against the machine, without sending or writing anything; see [Work plans](work-plans.md) |
| `capabilities` | Lists what the server, or another runtime, can do, and why the rest is missing |
| `index_document`, `validate_annotations`, `resolve_annotations`, `hit_test`, `draw_annotations`, `reanchor_annotations` | Points at parts of a page and checks annotations without a model: see [Anchors and annotations](annotations.md) |
| `verify_answer` | Checks a model's grounded answer claim by claim on the document (cited page, quote, elements, box, numbers) and drops the evidence that is not there, read-only; supported means the cited text exists, not that the claim is true: see [Grounded answers](grounded-answers.md) |
| `compare_annotations` | Matches several models' sidecars or grounded answers by place on the document and sorts them into agree, disagree, only in some, unresolved and set apart (another revision), keeping who said what; only disagreements and one-sided findings are queued for a person, read-only: see [Comparing models' annotations](model-comparison.md) |
| `evaluate_bindings` | Shows recorded field observations on the equipment drawing elements a binding document names, with stale, missing, unreadable, unit-mismatched and unresolved points told apart from values, and lists re-observation requests: see [Observations on equipment drawings](bindings.md) |
| `read_session`, `validate_session` | Reads and checks the session an app keeps around a viewer, and dry-runs commands on a copy without writing: see [Annotation sessions](sessions.md) |
| `web_page` | Builds a responsive web page from one page of a document, with the structure and what is left open in `web.json` |
| `validate_recipe`, `plan_recipe` | Checks an inspection recipe and plans it as a dry run, without a model: see [Inspection recipes](inspection-recipes.md) |
| `validate_work_card` | Checks a robot work card and whether the evidence each step rests on still resolves on the documents now; nothing is sent to a robot: see [Robot work cards](work-cards.md) |

The server reads and writes only inside the folder it starts in (or the folders given with `--root`) and the library: agents call tools without asking you each time, so a path outside those is refused. How to connect each agent is in [Installation](installation.md#assistants).

For an app that calls the OpenAI Responses API, `docsvg mcp --transport responses` offers the same tools as function tools and runs each call on your computer, and `--transport http` serves them over Streamable HTTP on `127.0.0.1` with a bearer token. On these paths, whatever your app puts in its requests is sent to OpenAI: by default only read-only tools, the text of each result (`read_pages` stops at 20,000 estimated tokens, the bridge at 100,000 per output) and no pictures or sound, with each output's estimated tokens, pages and pictures reported to the app first. Standard input and output stays the default. See [Responses API](responses-api.md).

Things to ask an agent once it is connected:

- "Read the specs in `docs/specs/` and list every requirement that mentions latency, with the page it is on."
- "Which slide in `q3-review.pptx` shows revenue by region, and which region grew most?"
- "Redraw `flow.drawio` with the approval step after the review, check it, and show me the picture."
- "Draw our deployment as SVG in the style of `diagrams/`, check it, and package it as PowerPoint."

The Claude Code plugin also adds `/document-svg:prompt` and `/document-svg:check`, and the plugins' skill tells the agent when to use each command. The rules they follow are on the [AI agents](https://ryusui-hiro.github.io/document-svg/ai.html) page, and a summary for language models is in [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt).

## SVG that moves and speaks: code as media {#code-media}

[Qwen-SVG](https://github.com/QwenLM/Qwen-SVG) (Qwen team, December 2026) takes the idea of SVG as a model's language further: one SVG file holds a picture, its motion, its text and its sound, all as code a person can read and edit.

| Role in Qwen-SVG | Written as | What docsvg does with it |
|---|---|---|
| CodeImage: shapes and colour | `<path>`, `<linearGradient>`, `<g>` per part | Counts shapes, gradients and named groups; draws it |
| CodeVideo: motion | `<animateTransform>`, CSS `@keyframes` | Says how long it moves and whether it loops |
| CodeLanguage: text | `<text>` for subtitles, `<path>` for brush strokes | Reads the text with positions; captions whose own texts are never shown at the same time are not called overlapping |
| CodeAudio: sound | `<cosine at="9.536s" gainOffsetDb="-20" bins="50:-9"/>` windows and `<band>` noise, played by a script in the file | Counts windows and their time span, checks their attributes, and leaves the coefficients out of prompts |

The Qwen-SVG repository publishes the paper and examples only: no model weights, no code to run it and no licence, as of December 2026. docsvg does not generate these files. It is the part around a model that writes them:

```bash
docsvg check scene.svg --at 3.5 --png late.png
```

```text
scene.svg: media: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them; a PNG, PDF or Office copy is one still frame with no sound
scene.svg: caption-audio: the caption shown 2.5-4.8 s has no sound above -45 dBFS in the decoded audio: if it is dialogue, its sound is missing or out of step [Ships can find the harbour now.]
drew late.png as the frame at 3.5 s, without its scripts and audio
```

- **Before a model edits one.** `docsvg prompt scene.svg --mode both` gives the model the text, the drawing and a `<media>` line, and leaves out the audio coefficients, which are most of such a file and mean nothing read as text. `--keep-audio` keeps them.
- **After a model writes one.** `docsvg check` reads the audio as the Qwen-SVG technical report lays it out: an `<audio profile="mdct-r16000-h512-q9-…" rate samples>` element, `<g at gainDb>` spans of up to 16 frames, `<cosine at gainOffsetDb bins>` frames whose `at` lies on the hop grid (32 ms at 16 kHz) and whose `bins` are runs such as `52:-3,8,7` (a starting bin and up to 16 coefficients from -9 to 9 in the q9 profile), and `<band lo hi knots="t:dB …">` noise envelopes. What breaks that layout is reported as `audio-code`. CSS animation that overwrites an element's `transform`, rotates around the page corner for want of `transform-origin`, or runs two transform animations on one element is reported as `animation-transform`, `animation-origin` and `animation-conflict`. `--png` draws the frame at `--at` seconds (the start by default) so a model can see what it drew.
- **Changing a line of dialogue.** The subtitle `<text>` and the audio windows for that time must change together. `docsvg prompt` lists each caption with the seconds it is shown in a `<timeline>`, and `docsvg check` reports `caption-audio` for a caption during which the decoded audio is silent. A model can rewrite the subtitle; it cannot write the sound by editing coefficients by hand, so regenerate the audio for those seconds.
- **Showing one to people.** The sound needs the file's script, so it plays only when the SVG is opened on its own or in a sandboxed `<iframe>`, never inline. Through an `<img>` it is silent and still, which is the safe way to show what a model wrote.
- **Handing one on.** `docsvg reverse` and every PNG, PDF or Office copy keep one still frame. To keep motion and sound, keep the SVG.

The same commands work on any SVG that animates with SMIL or CSS, not only on Qwen-SVG output. The MCP tools `read_pages` (with `keep_audio`), `check_svg`, `render_svg` (with `at`) and `play_media` do the same for agents.

To give a still SVG motion of its own, bound to its element ids and exported as animated SVG or Lottie, see [Motion for SVG assets](motion.md). To turn a generated picture into layers you can edit and export, see [Layered assets from a picture](layered.md).

### Play it back without a browser {#media-playback}

`docsvg media` does what a browser and the file's script would, without running the script: it decodes the `<cosine>` and `<band>` code into sound the way the Qwen-SVG report describes (an MDCT with a sine window, coefficients scaled by `10^(gain/20)·(q/9)²`, frames overlapped by one hop, band noise between the knots), and draws the picture as it stands at any second, with SMIL `<set>`, `<animate>` and `<animateTransform>` and CSS `@keyframes` (timing functions, `steps()`, delays, directions and fill modes) applied.

```bash
docsvg media scene.svg --wav scene.wav --frames frames --at 1,3.5
```

```text
scene.svg: moves for 5.0 s (loops) with 0 animation element(s) and 3 @keyframes rule(s); 61 audio window(s), 0.3-2.2 s (16000 Hz, 32 ms hop, 5.0 s declared), with no script to play them
scene.svg: caption 0.22-2.22 s: The lamp is lit.
scene.svg: caption 2.52-4.82 s: Ships can find the harbour now.
scene.svg: sound 5.00 s at 16000 Hz, 61 frame(s), 183 coefficient(s), 0 band(s); heard at 0.20-2.25 s
wrote scene.wav
drew 2 frame(s) in frames
```

- `--wav FILE` writes the sound as 16-bit mono WAV, so a person can listen to what a model wrote. `--no-background` leaves out the band noise. The report does not publish its random sequence, so the noise has the right level in each band but not the same samples as the file's own decoder.
- `--frames DIR` with `--at 1,3.5` or `--every 0.5` draws PNG frames (up to 600). `docsvg check --at SECONDS` draws one moment with `--png`.
- `caption-audio` now listens: a caption is flagged when no decoded sound above -45 dBFS overlaps its time, not merely when no window is written there.
- `--json` gives the captions, the stretches where sound is heard, the problems in the audio code and notes on anything not played back, such as an `animateMotion`, a `begin="click"` or a CSS selector with a pseudo-class.

Over MCP, `play_media` returns the same list, frames at up to 8 seconds as images and, with `audio`, up to 60 s of the sound as WAV; `render_svg` takes `at`. `docsvg prompt` adds when sound is heard to the `<media>` line. For a model that chooses its own seconds, frame rate, size and crop and listens to an interval, `docsvg motion read` and the `read_motion_video` tool answer it as video, without encoding one: see [Show a model SVG motion as video](video-read.md).

### What check looks for inside the file {#media-security}

A model's SVG is untrusted input. Besides scripts, handlers and external links, `docsvg check` reports:

- a DOCTYPE that declares entities (`active-content`) and an `<?xml-stylesheet?>` instruction;
- `@import` and `url()` to other files in style sheets and style attributes, and `javascript:` or `expression()` in them;
- `<foreignObject>`, `<iframe>`, `<object>` and `<embed>`, an `<animate>` or `<set>` that changes an `href` to `javascript:`, and `xml:base`;
- `<video>`, `<iframe>`, `<object>`, `<embed>` and HTML `<audio src>` as `embedded-media`: they play only where the SVG is shown inline as HTML;
- `data:` images whose bytes are not the type they claim, that are not base64 or percent-encoded properly, that are over 16 MiB or wider or taller than 16,384 pixels (`embedded-image`), and SVG data images checked again inside;
- a file that stops before its elements are closed (`malformed`) and an id used twice (`duplicate-id`).

`check --before` also charges a change inside parts without an id to the nearest part that has one (or to the document), so a model cannot slip an edit past `--allow` by changing an unnamed child.

## Close the loop: compare, outline, hold edits {#feedback}

Research on SVG generation keeps finding the same three things: a model does better when it sees its drawing next to the target, when it can name the parts it changes, and when what it was not asked to change stays as it was. `docsvg` does each of these without a model of its own.

### Score a drawing against a picture {#reference}

When SVG is traced or redrawn from a picture, compare the two:

```bash
docsvg check answer.svg --reference target.png --diff diff.png
```

```text
answer.svg: similarity to target.png: pixels 0.971, structure 0.956, edges 0.744 at 320 x 180; the SVG is about 527 tokens; differences in red in diff.png
```

- **pixels**: one minus the mean colour difference. A target of one colour makes it say little, because an empty drawing scores high; docsvg adds a note when that happens.
- **structure**: SSIM over 8 × 8 blocks, shapes and contrast more than exact colour.
- **edges**: how far the outlines agree, blind to fills. A part in the wrong place shows up here first.
- **tokens**: the size of the SVG. Rendering-aware training penalises code much longer than needed, and so should you.

`diff.png` shows the target faded and the differences in red, so a model can fix the part that is wrong. Over MCP, `render_svg` with `reference` returns the drawing, the differences and the scores. About two rounds of draw, compare and fix are usually enough.

### A map of the parts {#outline}

`docsvg prompt FILE --mode outline` sends the text and an outline of every element that has an id, nested as in the file, with its box on the page, instead of the drawing:

```text
<outline>
rect#background [0, 0, 320, 180]
g#kite [135, 30, 185, 165] 2 shape(s)
  path#kite-sail [135, 30, 185, 100]
  path#kite-tail [156, 100, 169, 165]
g#captions [160, 170, 160, 170] 2 text(s)
</outline>
```

"Move `kite-tail` 10 units left" then names one element and says where it is. Ask the model for an edit by id, then send only the SVG of the parts it needs.

### Hold an edit to what was asked {#edits}

```bash
docsvg check edited.svg --before original.svg --allow kite-sail
```

```text
edited.svg: unexpected-edit: kite-tail changed (stroke) but was not to be edited [kite-tail]
edited.svg: edits since original.svg: changed kite-sail (fill), kite-tail (stroke); 5 unchanged
```

Elements are matched by ID. The nearest named ancestor also covers descendants without IDs (for example, paths within a named illustration or `tspan` inside a named caption). A descendant with its own ID is checked separately. This is a source comparison, not proof that other pixels stayed the same: Changes outside every element with an ID are reported as `(document)`, but inherited resources and the paint order of named elements can still change the rendering. Add `--protect` when visual preservation matters (next section). Malformed SVG or duplicate IDs leave the edit comparison unverified; an empty change list is not a pass in that case. Without `--allow` it only lists the edits. Over MCP, `check_svg` takes `before_svg` or `before_path` and `allow`.

### Check the pixels outside the edit {#protect}

```bash
docsvg check edited.svg --before original.svg --protect --approve 190,190,110,60
```

```text
edited.svg: protected-change: 128 of 255544 protected pixel(s) changed outside the approved regions, within 20,80,40,8
edited.svg: edits since original.svg: changed art (content), balloon (content); 0 unchanged
edited.svg: protected render check against original.svg: changed: 128 of 255544 protected pixel(s) changed within 20,80,40,8 (tolerance 0)
edited.svg: requested change: 140 of 6600 approved pixel(s) changed within 280,200,4,35
```

`--protect` draws both files with the renderer `--png` uses, at the same page size and scale, without running scripts or fetching anything, and counts the pixels that changed outside the `--approve` rectangles. A rectangle is `x,y,width,height` in the SVG's `viewBox` units, the units of the boxes in `--mode outline`; repeat `--approve` for more, or leave it out to protect the whole page. A pixel a rectangle touches counts as approved, so the anti-aliased edge of the requested change is not charged. Above, the balloon grew 4 units inside its rectangle, and an 8 × 8 prop moved outside it: 128 pixels, under 0.05 % of the page, which a whole-page similarity score would round away.

Preservation and the requested change are reported apart: how many protected pixels changed and the box around them (`damage`), then how many approved pixels changed and where, so an edit that drew nothing inside its region is visible too. `--protect-tolerance N` (0 to 255, default 0) lets a pixel's colour or opacity move by N before it counts; the same renderer draws an unchanged pixel identically, so 0 is the default. A shared style, an inherited definition and the paint order of overlapping shapes show up here although the source comparison above names no part, or only `(document)`.

The check is for still SVG. A different `width`, `height`, `viewBox` or `preserveAspectRatio`, motion or sound, a script, or a file the renderer refuses (external references, malformed markup) is `protection-unverified`, never passed; changed protected pixels are `protected-change`. Both end with exit status 1. In JSON, `protected` holds `status` (`preserved`, `changed` or `unverified`), `unverified` (the reason), `preservation` and `requested_change` (each with `pixels`, `changed_pixels`, `damage` and `damage_pixels`), `tolerance`, `approved`, `page` and the size in pixels; `preservation` is absent when nothing could be compared. Over MCP, `check_svg` takes `protect`, `approve` (a list of `{x, y, width, height}`) and `protect_tolerance` with `before_svg` or `before_path`. In Rust: `document_svg::check::compare_protected`.

## Research behind these features {#research}

| Work | What it found | What docsvg does with it |
|---|---|---|
| [Qwen-SVG](https://github.com/QwenLM/Qwen-SVG) technical report (2026) | Pictures, motion, text and sound as one SVG of code; the CodeAudio layout and named groups for parts | Counts each role, checks the audio layout, lists captions with their times, draws a still frame |
| [VGBench](https://arxiv.org/abs/2407.10972) (2024) | Models understand SVG worse as it gets longer, and better as higher-level text | `prompt` sends text first and keeps SVG short |
| [StarVector](https://arxiv.org/abs/2312.11556) (2023) | Pixel error misleads: an empty SVG scores well on a plain background | `--reference` adds structure and edge scores, and a note for one-colour pictures |
| [RLRF](https://arxiv.org/abs/2505.20793) (2025) | Rendering the SVG and rewarding pixel and edge similarity, with a penalty for long code, trains better image-to-SVG models | The same scores and the token count, without a learned model |
| [SVGEditBench](https://arxiv.org/abs/2404.13710) (2024), [UniSVG](https://arxiv.org/abs/2508.07766) (2025), [OmniSVG](https://arxiv.org/abs/2504.06263) (2025) | Score SVG answers by drawing them and comparing (MSE, SSIM, learned similarity); fewer decimals and separators cut tokens | `--reference`; `prompt` keeps one decimal |
| [Chat2SVG](https://arxiv.org/abs/2411.16602) (2024) | A model that names shapes by id and says which ids it edited keeps the rest intact; looking at the drawing fixes it in about two rounds | `--before` and `--allow`, `--mode outline`, `render_svg` with `reference` |
| [Keyframer](https://arxiv.org/abs/2402.06071) (2024) | Models animate SVG with CSS keyframes on named layers; inline transforms had to be removed first, and one element at a time works best | `animation-transform`, `animation-origin`, `animation-conflict` |
| [Vector Prism](https://arxiv.org/abs/2512.14336) (2025) | Grouping parts by meaning before animating them makes the motion coherent | The outline shows whether the parts are named and grouped |

Detailed learned metrics (DINO, LPIPS, CLIP) need a model docsvg does not ship; the scores here are the ones that need none.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Show a model's SVG only through an `<img>`.** What a model writes is SVG you did not write yourself. See [why](web.md#safety).

> [!WARNING]
> **Check the answer before you use it.** `docsvg check` finds broken markup, overflowing and overlapping labels and shapes off the page, as in [Check what the model wrote](#check). Its text widths are estimates: look at the PNG too.

> [!WARNING]
> **Shrink, but keep ids.** Ids such as `bpmn-shape-Validate_Order` tell the model what each element is. `--remove-metadata` keeps them.

> [!WARNING]
> **Long documents do not fit.** Start with `docsvg prompt --mode text --max-tokens N`, then add the SVG only for the pages that need it.

> [!WARNING]
> **Token counts are estimates.** `docsvg prompt` divides characters by three. Real tokenizers differ, so leave room in the budget.

> [!WARNING]
> **SVG does not replace a picture.** For questions about how a page looks, send a PNG as well (`docsvg check page.svg --png page.png` draws one).

> [!WARNING]
> **An SVG that plays sound needs its script.** Open it on its own or in a sandboxed frame, never inline; every PNG, PDF or Office copy is silent and still. See [Code as media](#code-media).

> [!WARNING]
> **Pixel scores mislead on plain pictures.** Read `structure` and `edges` too, and look at `diff.png`. See [Score a drawing against a picture](#reference).

## Related pages {#related}

- [Markdown, screenshot or SVG](llm-input.md): the same slide given to a model three ways, and which to use when.
- [Diagrams](diagrams.md): BPMN, draw.io and Mermaid, the sources of the few-shot example.
- [Command line](cli.md#ai): `prompt`, `check` and `mcp`, and every way to tidy and shrink an SVG.
- [Keep and find converted files](library.md): The library the agent tools use.
- [AI agents](https://ryusui-hiro.github.io/document-svg/ai.html): The rules the Claude Code and Codex plugins follow.
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): A summary of document-svg for language models.
