# Markdown, screenshot or SVG: giving a document to an LLM

There are three common ways to put a slide, a spreadsheet or a diagram in front of a language model; here they are tried on the same files, with what each one keeps, what it costs and when to use it.

A model cannot open a `.pptx`, `.xlsx`, `.drawio` or `.dxf` file. Something has to turn it into text or a picture first, and what that step keeps decides what the model can answer. Most of the time the question is not "can the model read this?" but "will it pair the right number with the right label?"

## Before you begin {#before}

- docsvg installed. See [Installation](installation.md).
- A checkout of the repository, for the sample files in `samples/source/`.
- To reproduce the Markdown column, [MarkItDown](https://github.com/microsoft/markitdown). The outputs below are from MarkItDown 0.1.10 and docsvg 2.3.0 built from `main`.

## Try it on one slide {#quick}

Slide 2 of the sample deck has four figures, a bar chart of quarterly revenue and three takeaways:

![Slide 2 of the sample deck: four figures, a bar chart of revenue from Q3 FY25 to Q3 FY26, and three takeaways](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

Ask for the same slide three ways:

```bash
markitdown samples/source/sample.pptx                                   # Markdown
docsvg prompt samples/source/sample.pptx --mode text --pages 2          # text with positions
docsvg prompt samples/source/sample.pptx --mode both --pages 2          # text, then the page as SVG
```

The Markdown export keeps every word, but the bar values and the quarter names come out as two separate lists, and in opposite orders:

```text
Quarterly revenue, $M

Key takeaways
48.2
Enterprise renewals drove 64% of new ARR; net revenue retention reached 118%.
Gross margin rose 2.1 pts after moving batch jobs to reserved compute.
Q4 focus: close the EMEA pipeline gap and launch Forecast Studio.
43.0
41.8

39.1
36.4

Q3 FY25
Q4 FY25
Q1 FY26
Q2 FY26
Q3 FY26
```

A model that pairs them in order says Q3 FY25 was $48.2M. It was $36.4M. With `docsvg prompt`, every line starts with where it is on the page, `(x, y)` in points from the top left, so the value above each label has nearly the same `x`:

```text
(316.6, 228.3) 48.2
(252.6, 240.8) 43.0
(188.6, 243.7) 41.8
(124.6, 250.2) 39.1
(60.6, 256.6) 36.4
…
(53.9, 365) Q3 FY25
(117.9, 365) Q4 FY25
(181.9, 365) Q1 FY26
(245.9, 365) Q2 FY26
(309.9, 365) Q3 FY26
```

The takeaways keep their place too: they start at `x = 432`, to the right of the chart, so they are not mixed into it.

Struck-through text arrives between `~~` marks, as Markdown writes it, so a crossed-out figure is not read as the current one: `(160, 92) ~~1,200,000~~` next to `(220, 92) 1,350,000`. Word, PowerPoint and Excel mark the struck runs themselves, and so do HTML (`<del>`, `<s>`, `<strike>`, `text-decoration: line-through`) and Markdown (`~~…~~`), table cells included but not code, which are also drawn with a line through them; in a PDF the strike is a separate line, and text counts as struck where a thin horizontal stroke (a stroked line or a thin filled bar) crosses it between 0.1 and 0.5 em above the baseline and ends within an em of it, which leaves out underlines and table rules.

## What each one keeps {#compare}

| | Markdown export | Screenshot (PNG) | docsvg `--mode text` | docsvg `--mode both` |
|---|---|---|---|---|
| Exact text | Yes | Read from pixels | Yes | Yes |
| Where each piece is | No | Seen, not given as numbers | Yes, `(x, y)` per line | Yes, plus every shape |
| Chart values tied to their labels | Not reliably | If the model reads them right | By position | By position and shape |
| Colours, shapes, lines | No | Yes | No | Yes, as SVG |
| A cell shown as `71.4%` | `0.714004` (the stored value) | `71.4%` | `71.4%` | `71.4%` |
| Slide 2, estimated tokens | about 200 | about 1,550 for a 1440 × 810 picture | about 360 | about 2,400 |
| Runs without a model or a GPU | Yes | Needs a renderer | Yes | Yes |

The Markdown and docsvg token figures are characters divided by three, as `docsvg prompt` estimates them. The picture figure uses Claude's rule of about width × height ÷ 750 tokens for an image ([Vision](https://platform.claude.com/docs/en/build-with-claude/vision)); other models count differently.

## Measured on the samples {#measured}

The same estimate for every page of each sample file:

| Sample | Markdown export | docsvg `--mode text` | docsvg `--mode svg` |
|---|---|---|---|
| PDF with a table, 2 pages | about 180 | about 260 | about 3,000 |
| PowerPoint, 2 slides | about 270 | about 470 | about 2,600 |
| Word with styled text, 2 pages | about 1,200 | about 1,700 | about 23,500 |
| Excel workbook, 5 sheets | about 4,700 | about 9,100 | about 159,000 |
| draw.io, 3 pages | about 1,900, the file's XML as it is | about 360 | about 2,500 |

Two things stand out:

- **Text with positions costs about the same as Markdown, up to twice as much.** The extra is the coordinates. Spreadsheets cost the most, because every cell carries its own position; send the sheets you need with `--pages`.
- **SVG is the expensive one.** Send it only for the pages whose drawing matters, with `--mode both --pages 7`.

A Markdown converter that does not know a format passes the file through as text. For a draw.io diagram that is its XML, which costs five times as much as docsvg's text and still says nothing about which box an arrow points to. A DXF drawing comes through as its raw group codes.

## Which one to use {#choose}

| You have | Use |
|---|---|
| Long reports, contracts or articles, to split into chunks for search (RAG) | A Markdown converter built for that, such as MarkItDown, [Docling](https://github.com/docling-project/docling) or [Marker](https://github.com/datalab-to/marker) |
| Scanned pages with no text layer | An OCR tool or a vision model; docsvg draws the scan but does not read the letters |
| Slides, dashboards, spreadsheets, forms: where a number means something because of what is next to it | `docsvg prompt --mode text` |
| A chart, a floor plan or a diagram whose shapes matter | `docsvg prompt --mode both` for those pages, a PNG too if colours matter |
| A question whose answer must say where it came from | `--mode outline` and [grounded answers](grounded-answers.md), so each claim names its page and is checked |
| A model that should draw slides or diagrams for people | SVG examples in, SVG out, then [`docsvg check`](ai.md#check) and `docsvg reverse --editable` to PowerPoint or draw.io |

These mix well. A common setup sends every page as text, adds the SVG of the two pages the question is about, and keeps a PNG for the one page a person will look at.

## Let an agent choose {#agents}

Given the MCP server, an agent such as Claude Code, Codex or GitHub Copilot picks the mode and the pages itself, and stops at a token budget:

```bash
claude mcp add docsvg -- docsvg mcp
```

The `read_pages` tool returns the same text as `docsvg prompt`; `convert_document` writes the SVG pages and `render_svg` draws one as PNG when the agent needs to look. The server reads and writes only inside the folders it was started for. Apps on the OpenAI Responses API can use the same tools; see [the Responses API guide](responses-api.md).

## Pitfalls {#pitfalls}

> [!WARNING]
> Token counts here are estimates: characters divided by three for text, width × height ÷ 750 for a Claude image. Your model's tokenizer will give other numbers, and pictures are counted differently by each provider. Compare approaches on your own files before you choose on cost.

> [!WARNING]
> Positions say where text is drawn, not what it means. Two numbers with the same `x` are usually in the same column, but a model can still pair them wrongly; ask it to quote the line it used, and check the answer with [grounded answers](grounded-answers.md) when it matters.

> [!WARNING]
> Text inside pictures is not read. A scanned PDF or a photo of a whiteboard gives a page with an image and no text lines; `docsvg prompt` then has nothing for the model to quote.

> [!WARNING]
> When a conversion has warnings, `docsvg prompt` puts them first, in a `<warnings>` tag. Leave them in the prompt: they tell the model which parts were approximated, such as a shape drawn as a placeholder.

## Related pages {#related}

- [SVG for AI prompts](ai.md): token budgets, few-shot examples, and checking what a model wrote.
- [Grounded answers](grounded-answers.md): claims that cite a page and a quotation, checked without a model.
- [Approval decks](approval-decks.md): a model lays out slides, and every number comes from your data.
- [The docsvg tools from the OpenAI Responses API](responses-api.md): the same tools for apps on OpenAI.
- [Command line](cli.md#ai): every `docsvg prompt` option.
