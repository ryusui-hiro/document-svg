# SVG for AI prompts

docsvg turns the pages of a file into SVG, which a language model can read as text and imitate.

SVG is text. A language model can read it, quote it, compare it and write it. That makes docsvg a bridge between the files people use (slides, spreadsheets, CAD drawings, diagrams, scans) and the models that cannot open them: convert a file, and its pages become text a model understands, including where each shape is, what colour it has and what it says.

This guide shows three uses: giving a model documents to read, using converted SVG as **few-shot examples** so a model draws new pictures in your own style, and checking what a model wrote.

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

## Why SVG works well in a prompt {#why}

- **Text and layout together.** Labels stay as text (`<text>`), and every shape has coordinates. A model can answer "which box comes after *Validate order*?" from the SVG alone.
- **One format for many sources.** A PowerPoint slide, a draw.io diagram, a BPMN process and a DXF floor plan all become the same kind of SVG, so one prompt style works for all of them.
- **A style a model can copy.** Colours, stroke widths, fonts, corner radii and arrowheads are written out as attributes. Show a model two or three examples and it can reproduce them exactly. A picture of a diagram cannot teach that as precisely.
- **Output you can check.** What the model writes back is SVG too, so docsvg can parse it, render it to PNG and package it as PowerPoint or draw.io.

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

## Check what the model wrote {#check}

```bash
docsvg transform answer.svg --output checked.svg          # fails if it is not well-formed SVG
docsvg reverse answer.svg --output answer.png              # look at it
docsvg reverse answer.svg --output answer.pptx             # hand it to people who use PowerPoint
docsvg reverse answer.svg --output answer.drawio           # keep editing it in draw.io
```

Show a model's SVG to people only through an `<img>`, as for any SVG you did not write yourself ([why](web.md#safety)).

## Give a model documents to read {#read}

To ask questions about a slide deck, a spreadsheet or a drawing, convert it and include the pages:

```python
from document_svg import preview, transform

result = preview("q3-review.pptx", max_pages=20)
pages = [transform(p["svg"], minify=True, precision=1, remove_metadata=True) for p in result["pages"]]
prompt = "Here are the slides of our Q3 review as SVG, one per page.\n\n" + "\n\n".join(
    f"<page number=\"{i}\">\n{svg}\n</page>" for i, svg in enumerate(pages, start=1)
)
prompt += "\n\nWhich slide shows the revenue by region, and which region grew most?"
```

For long documents, send only the pages you need, or the text alone: in Rust, `convert_bytes` hands you each page's text spans with their positions.

## Let an assistant run docsvg {#assistants}

The Claude Code and Codex plugins teach an assistant to run `docsvg` itself, read `conversion.json` and say what was approximated. Install them as in [Installation](installation.md#assistants). The rules they follow are on the [AI agents](https://ryusui-hiro.github.io/document-svg/ai.html) page, and a summary for language models is in [`llms.txt`](https://ryusui-hiro.github.io/document-svg/llms.txt).

## Pitfalls {#pitfalls}

> [!WARNING]
> **Show a model's SVG only through an `<img>`.** What a model writes is SVG you did not write yourself. See [why](web.md#safety).

> [!WARNING]
> **Check the answer before you use it.** `docsvg transform` fails on SVG that is not well-formed, as in [Check what the model wrote](#check).

> [!WARNING]
> **Shrink, but keep ids.** Ids such as `bpmn-shape-Validate_Order` tell the model what each element is. `--remove-metadata` keeps them.

> [!WARNING]
> **Long documents do not fit.** Send only the pages you need, or the text alone, instead of every page of a long document.

## Related pages {#related}

- [Diagrams](diagrams.md): BPMN, draw.io and Mermaid, the sources of the few-shot example.
- [Command line](cli.md#transform): Every way to tidy and shrink an SVG.
- [AI agents](https://ryusui-hiro.github.io/document-svg/ai.html): The rules the Claude Code and Codex plugins follow.
- [llms.txt](https://ryusui-hiro.github.io/document-svg/llms.txt): A summary of document-svg for language models.
