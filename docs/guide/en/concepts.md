# How document-svg works

This page explains what happens during a conversion, so that you can predict the result: what is kept exactly, what is approximated, and what is never attempted.

## Before you begin {#before}

- Nothing to install to read this page. To follow along, docsvg and a checkout of the repository for `samples/source/`.

## See it on one file {#quick}

```bash
docsvg samples/source/sample.docx --output out/sow
jq '{source_format, page_count, pages: [.pages[] | {number, warnings}]}' out/sow/conversion.json
```

The report names the detected format, the number of pages and, for each page, what was approximated. The sections below explain where each of those comes from.

## From a file to pages {#pipeline}

Every conversion goes through the same four steps:

1. **Detect.** The format is chosen from the extension, with a look at the first bytes when the extension is missing or generic. ZIP-based formats (Office, EPUB, 3MF) are recognised by their contents.
2. **Read.** A reader for that format parses the file with safety limits on size, pages, expanded parts and XML steps. Nothing in the file is executed or fetched.
3. **Lay out.** The reader produces a page model: positioned paths, text runs, images and groups, in points. This is the same for every format, which is why a slide, a floor plan and a BPMN process all come out as the same kind of SVG.
4. **Write.** Each page is written as one SVG, as soon as it is ready. Large documents are therefore converted page by page with memory bounded by the largest page, not the whole file.

The report (`conversion.json`, or the object `convert()` and `preview()` return) is written last, and lists each page with its size and warnings.

## How faithful is the result? {#tiers}

Formats are rated on the [formats page](https://ryusui-hiro.github.io/document-svg/formats.html) with four letters:

| Rating | Meaning | Examples |
|---|---|---|
| **A** drawn | The file's own contents are drawn, without guessing. What is left out is in the format's description. | PDF, PowerPoint, Excel, Word, draw.io, BPMN, DXF, Gerber, CSV, most formats |
| **B** traced | Outlines are traced from pixels, so shapes are close but not exact. | PNG, JPEG, BMP, GIF, WebP and PNM images |
| **C** rebuilt | Structure such as tables or connections is inferred from the drawing. Check the result. | Old binary Word (`.doc`) and PowerPoint (`.ppt`); most `reverse` outputs that rebuild tables or code from SVG |
| **D** summary | Names, counts or header details are listed. The drawing, text or values are not shown. | `.idml`, `.accdb`, `.3dm`, `.jt`, and `.dwg` newer than R12 |

The same letters rate `reverse`: writing SVG into a format is **A** when the geometry carries over as it is (PDF, DXF, PNG), and **C** when docsvg has to infer structure, such as cells for a CSV file.

A rating describes the format as a whole. A particular file can still use features that are approximated; those show up as warnings.

## Warnings {#warnings}

A warning is document-svg telling you that it could not draw something exactly. Typical ones:

| Warning is about | What happened |
|---|---|
| A font | The document asks for a font that is not embedded. The SVG names the font with fallbacks; the viewer's fonts decide the final shapes. |
| An effect | Shadows, glows, 3-D or blend modes are simplified to their nearest flat form. |
| Word pagination | Word has no fixed pages; docsvg lays out pages itself, so line and page breaks can differ from Word's. |
| An embedded object | A chart, video or OLE object without a drawable preview is shown as a placeholder. |
| A library shape | A draw.io shape from a library that was not passed with `--stencils` is drawn as a labelled box. |

`needs_review` (`needsReview` in Node.js) is true when any warning exists. An empty list means docsvg knows of no approximation, not that the result is guaranteed identical to the original application; fonts and rendering engines still differ.

## Text stays text {#text}

Text is written as SVG `<text>`, so it can be selected, searched and read by screen readers and language models. Two exceptions: `--outline-embedded-pdf-text` draws the fonts embedded in PDF and Word files as shapes for exact appearance, and traced images contain no text at all.

## Writing back with reverse {#reverse}

`reverse` packages SVG pages into another format. It does not reconstruct the original application's structure: by default a page becomes a vector picture on a slide or in a document, not editable paragraphs, cells or slide layouts. The exceptions are draw.io (an SVG made with `--embed-drawio-source` is restored as editable shapes) and the CAD, CAM and 3D formats, which receive the SVG's geometry as lines and shapes.

With `--editable`, PowerPoint, Word, Excel and draw.io output is rebuilt from what the page draws: shapes, text boxes, paragraphs, cells and connectors that can be edited. That is still a reading of the drawing, not of the original file, so styles, layouts and formulas are not recovered, positions and fonts are approximate, and whatever cannot be rebuilt stays a picture and is listed in the report. See [Editable shapes and text](cli.md#reverse-editable).

## Safety model {#safety}

- **Local only.** No network access, no telemetry, no update checks.
- **Inert input.** Macros, scripts, external relationships, remote images and DTDs are never executed, fetched or expanded.
- **Bounded work.** Every reader runs under limits on input size, expanded size, pages and XML parser steps, and stops with an error at the limit. These limits do not cap memory, so run files you do not trust in a process with a memory limit.
- **No overwrites.** The output folder must be new or empty.
- **Clean output.** The SVG contains no scripts, event handlers or external references. Still, show SVG from others through `<img>`, as explained in [Showing pages in a web page](web.md#safety).

What document-svg cannot promise, and how to report a vulnerability: [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html).

## Pitfalls {#pitfalls}

> [!WARNING]
> **An empty warning list is not a guarantee.** It means docsvg knows of no approximation. Fonts and rendering engines still differ from the original application.

> [!WARNING]
> **A rating describes a format, not a file.** A file rated A can still use a feature that is approximated; it shows up as a warning.

> [!WARNING]
> **`reverse` does not rebuild structure.** Pages become vector pictures, except in draw.io and the CAD, CAM and 3D formats. See [Writing back](#reverse).

> [!WARNING]
> **Clean output still belongs in an `<img>`.** Show SVG from others through `<img>`, as explained in [Showing pages in a web page](web.md#safety).

## Related pages {#related}

- [Reading conversion reports](reports.md): Every field of the report and how to act on it.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): The rating of every format.
- [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html): What document-svg cannot promise.
- [Inside document-svg](internals.md): The same pipeline, in the code.
