# PDF and Office documents

PDF, Word, Excel and PowerPoint files are what most people convert first. This guide explains what each one becomes, which options matter, and what to expect from older formats, so you can tell your users what they will see.

![Slide 2 of the sample quarterly review deck, converted to SVG](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

## What each format becomes {#mapping}

| Input | One SVG per | Tier | Notes |
|---|---|---|---|
| `.pdf` | Page | A | Vector content, text, images, annotations and form fields as they appear |
| `.pptx`, `.potx`, `.ppsx` | Slide | A | Shapes, text boxes, pictures, tables and charts |
| `.xlsx`, `.xlsm`, `.xltx` | Printed page of each sheet | A | Cell text, fills, borders, number formats, merged cells, repeated print titles |
| `.docx`, `.dotx` | Page | A | Paragraph styles, lists, tables, images, headers and footers |
| `.odt`, `.ods`, `.odp` | Page, sheet or slide | A | OpenDocument; layout is approximated |
| `.rtf` | Page | A | Text and basic formatting, flowed onto pages |
| `.doc`, `.ppt` | Page | C | Text only, flowed onto A4 pages |

Strict OOXML (ISO/IEC 29500 Strict) is read as well as the usual Transitional form.

Try it on the samples, which are realistic documents from a fictional company:

```bash
docsvg samples/source/sample.pptx --output out/deck        # 2 slides
docsvg samples/source/sample.xlsx --output out/workbook    # 4 printed pages
docsvg samples/source/sample.docx --output out/sow         # 2 pages
```

## PDF {#pdf}

Each page is drawn from its own content: paths, text, images, clipping, transparency and annotation appearances. Text stays text, placed glyph by glyph, so it can be searched and selected.

- **Large files.** `-j 4` (`jobs` in the bindings) draws up to four pages at once. Pages still come out in order.
- **Exact glyph shapes.** `--outline-embedded-pdf-text` draws text in embedded fonts as outlines. The page then looks exactly like the PDF on any machine, but the text can no longer be selected.
- **Forms.** Filled fields are shown as they would print. Password fields are masked. Nothing is submitted and no script runs.
- **Password-protected files** that need a password to open are rejected with an error; docsvg does not try to get around access controls. Encrypted files that open without one are converted, including those that leave pages and text unencrypted, as Acrobat's "encrypt only attachments" option does.
- **Damaged files.** A file whose cross-reference table is missing, unreadable or points at the wrong bytes is rebuilt by scanning it for objects, and the page warnings say so. A stream whose recorded length is wrong, or that has no `endstream`, is read up to where it really ends, as PDF viewers read it, with a warning. A broken part of a page, such as an unreadable stretch of content or a form that draws itself, is left out with a warning and the rest of the page is drawn.
- **Limits.** A page draws at most 10 million content operations (nested forms and Type3 glyphs included) and 2 million bytes of text, and content nested more than 32 levels deep is skipped; each is named in a page warning. A document that would draw more than 10 million elements, or run 100 million operations, in all stops with an error, so a small hostile file cannot run for hours or fill a disk.
- **Scanned PDFs** come out as the page images they contain, including the JBIG2 and CCITT fax compression scanners use. docsvg does not run OCR, so there is no text layer to search. A scan's invisible OCR text, if it has one, stays invisible and selectable.
- **Vertical text.** Japanese, Chinese and Korean text set vertically (fonts with a vertical CMap such as `Identity-V`) runs top to bottom, as in the PDF.
- **Comments without their own appearance.** Rectangles, ellipses, lines, ink, polygons, highlights, underlines, strike-outs, squiggles and sticky notes saved without an appearance stream are drawn the way PDF viewers draw them, including the default black border, translucent fills and dimension-line leaders. Any other annotation type without one is left out and named in a page warning.
- **Blend modes** such as Multiply or Screen blend with what is drawn beneath them, not with the white page, as in PDF viewers.
- **Masks and layers.** An image cut by a stencil mask or a colour key is transparent where the mask says. Layers (optional content) hidden by default stay hidden, including ones whose visibility is an expression of other layers. A soft mask with a backdrop colour or a transfer function applies them across the whole page, as in PDF viewers.
- **Cropped and rotated pages.** A page shows the part of it a PDF viewer shows: its crop box, kept within its media box, turned by its `/Rotate`.
- **Form fields and stamps.** A checkbox or radio button with no state chosen shows its off state, and a stamp or note marked not to rotate stays upright on a rotated page, as in PDF viewers. A form, field or mask whose data cannot be read is left out with a warning; the rest of the page is still drawn.

```bash
docsvg contract.pdf --output out/contract -j 4
docsvg brochure.pdf --output out/print --outline-embedded-pdf-text
```

## PowerPoint {#pptx}

Each slide becomes one SVG at the slide's own size, usually 720 × 405 points for 16:9. Shapes, fills, outlines, pictures, tables and text boxes keep their positions.

Simple charts are drawn from the data cached in the file. Media, animations, transitions and speaker notes are not part of the picture.

A deck makes good thumbnails. The page size in the report lets you lay them out before the images load:

```python
from document_svg import preview

deck = preview("quarterly-review.pptx")
for slide in deck["pages"]:
    print(slide["number"], slide["width_points"], "×", slide["height_points"])
```

## Excel {#xlsx}

A workbook becomes the pages you would get by printing it. Each sheet is split into pages, and rows marked as print titles repeat at the top of every page. Cell values are shown with their number formats (currency, percentages, dates), along with fills, borders, fonts and merged cells.

- Formulas are not recalculated. The value Excel saved with the file is shown.
- A very large sheet can produce many pages. `--max-pages` caps the count and fails the conversion beyond it, so a huge export cannot fill your disk.
- Charts, pictures and comments on a sheet may be simplified or left out, with a warning.

## Word {#docx}

Paragraphs are laid out onto pages using the document's page size, margins, styles, lists, tables, images, headers and footers. Fields such as page numbers show their values.

Line breaks are computed by docsvg rather than by Word, so a line can break at a different word and a page can end a line earlier or later. Check the report for anything else that was approximated.

## Older formats {#legacy}

`.doc` (Word 97–2007) and `.ppt` (PowerPoint 97–2007) are read for their text. The text is flowed onto A4 pages, and formatting, images and slide layouts are left out. Treat the result as a readable text preview, not as a picture of the document. Save the file in a current format for a faithful result.

Encrypted legacy files are rejected. Macros are never run, in any format.

## Fonts {#fonts}

The SVG names the fonts the document uses, such as Arial or Yu Gothic, and the browser or viewer that shows it picks them. On a machine without those fonts, a similar font is used, so text can be slightly wider or narrower than in the original.

- For previews in a web app, this is usually fine. The layout comes from the document, not from the font.
- When the exact look matters (print proofs, legal archives), convert to PDF first and use `--outline-embedded-pdf-text`.
- Japanese, Chinese and Korean text works when the viewer has fonts for it. Every common operating system does.

## Checking the result {#checking}

Every page in the report has a `warnings` list. Office files usually produce few warnings; when they do, it is something like a chart type that is not drawn or an image format that is not supported. See [Reading conversion reports](reports.md) for how to flag such pages for review.
