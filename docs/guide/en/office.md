# PDF and Office documents

PDF, Word, Excel and PowerPoint files each become one SVG per page, slide or printed page of a sheet.

They are what most people convert first. This guide explains what each one becomes, which options matter, and what to expect from older formats, so you can tell your users what they will see.

![Slide 2 of the sample quarterly review deck, converted to SVG](https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg)

## Before you begin {#before}

- docsvg or one of the packages installed. See [Installation](installation.md).
- For the examples, a checkout of the repository, which holds the files in `samples/source/`.

## What each format becomes {#mapping}

| Input | One SVG per | Tier | Notes |
|---|---|---|---|
| `.pdf` | Page | A | Vector content, text, images, annotations and form fields as they appear |
| `.pptx`, `.potx`, `.ppsx` | Slide | A | Shapes, text boxes, pictures, tables and charts |
| `.xlsx`, `.xlsm`, `.xltx` | Printed page of each sheet | A | Cell text, fills, borders, number formats, merged cells, repeated print titles, pictures, charts, headers and footers |
| `.docx`, `.dotx` | Page | A | Paragraph styles, lists, tables, images, headers and footers |
| `.odt`, `.ods`, `.odp` | Page, sheet or slide | A | OpenDocument; layout is approximated |
| `.rtf` | Page | A | Text and basic formatting, flowed onto pages |
| `.doc`, `.ppt` | Page | C | Text only, flowed onto A4 pages |

Strict OOXML (ISO/IEC 29500 Strict) is read as well as the usual Transitional form.

Try it on the samples, which are realistic documents from a fictional company:

```bash
docsvg samples/source/sample.pptx --output out/deck        # 2 slides
docsvg samples/source/sample.xlsx --output out/workbook    # 3 sheets, 5 printed pages
docsvg samples/source/sample.docx --output out/sow         # 2 pages
```

## PDF {#pdf}

Each page is drawn from its own content: paths, text, images, clipping, transparency and annotation appearances. Text stays text, placed glyph by glyph, so it can be searched and selected.

- **Large files.** `-j 4` (`jobs` in the bindings) draws up to four pages at once. Pages still come out in order.
- **Exact glyph shapes.** `--outline-embedded-pdf-text` draws text in embedded fonts as outlines. The page then looks exactly like the PDF on any machine, but the text can no longer be selected.
- **Forms.** Filled fields are shown as they would print. Password fields are masked. Nothing is submitted and no script runs.
- **Password-protected files** that need a password to open are converted when you give it with `--password` (`password` in the Rust `ConvertOptions`), and rejected with an error otherwise; docsvg does not guess passwords or try to get around access controls. A password on a command line can be seen by other users of the same machine while the command runs. Encrypted files that open without one are converted, including those that leave pages and text unencrypted, as Acrobat's "encrypt only attachments" option does.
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

Every visible sheet is converted, in workbook order, each with its own paper size, orientation, margins and scaling. A sheet set to fit a number of pages is shrunk until it does, never enlarged; "automatic" in one direction (fit to one page wide, any number tall) keeps going onto more pages in that direction.

- **Formulas** are not recalculated. The value Excel saved with the file is shown, including formulas that read other sheets.
- **Hidden sheets** (hidden and "very hidden") are left out, as Excel leaves them out when it prints the workbook, and a warning names each one. If every sheet is hidden, all of them are converted, each with a warning.
- **Chart sheets** become one page with the chart filling the printable area, as Excel prints them. Shapes and pictures drawn on the chart keep their place on it; a chart saved with no size of its own (openpyxl writes them like this) still fills the page, and the shapes on it keep their own size.
- **Pictures** in PNG, JPEG, GIF, SVG, EMF and WMF are drawn where their anchor puts them, with cropping, rotation and flips applied, in the shape, with the shadow and the soft edges of their style, and with their transparency, greyscale, duotone, brightness and contrast, or colour change. One that crosses a page break is cut there and continues on the next page. An SVG picture is preferred to the PNG copy Excel stores beside it. EMF and WMF are converted to SVG; one that cannot be converted becomes a labelled placeholder with a warning.
- **Shapes, text boxes, groups and connectors** are drawn with their fills (gradient fills included), outlines, theme colours, text and arrowheads. A picture with an outline of its own gets that border. They are drawn as those of a slide are, with shadows, dashes, vertical text and wrapped lines. Where a shape cuts text that is too long for it, the lines that do not fit are left out, as Excel leaves them out, with a warning. What is in a group turns and mirrors with it.
- **Wrapped text** breaks at word boundaries to the width of its cell or merged range and sits where its vertical alignment puts it (the bottom, unless the cell says otherwise). A row that stores no height grows to fit its wrapped lines or a large font, as Excel does when it opens such a file.
- **Cell text** keeps the fonts of its runs when one cell mixes them (a bold, coloured word in a sentence), also where the cell wraps or turns its text. Superscripts and subscripts are small and raised or lowered. An accounting format has its currency at the left edge and the number at the right. A number format's colour, such as `[Red]` for negative numbers, colours the value. "Shrink to fit" draws a line that is too wide for its cell in a smaller font.
- **Format as Table**: a table has the header, stripes, lines and totals of its style, one of the 60 that come with Excel or one of the workbook. A cell with a colour or a border of its own keeps it. The styles of pivot tables are not drawn.
- **Objects of other programs**, such as a CAD drawing or a Word document in a sheet, show the picture that Excel shows of them. One without a picture is named in a warning.
- **Form controls** are drawn with what they hold: check boxes and option buttons with their marks, lists and drop-down lists with the cells they read, buttons, labels, group boxes, scroll bars and spin buttons. One that Excel does not print, as most buttons, is left out.
- **Rotated and vertical text** is turned to the cell's angle, from 90° up to 90° down, and cut at the top and foot of its row. A cell with lines or a colour around such text slants with it, as in Excel, and so do the lines it shares with the cells beside it. Vertical text (letters stacked one above another) is drawn letter by letter. A row with no stored height grows to fit either.
- **Conditional formatting** draws colour scales, data bars and icon sets (arrows, traffic lights, flags, symbols, ratings and the rest of Excel's built-in sets), and hides the value when the rule says to show the icon only. Data bars written only in the Excel 2007 form are gradients that start at the left edge, the shortest at a tenth of the cell, negative values included; Excel 2010 bars (`x14:dataBar`) can be solid and put negative values left of an axis in their own colour. Sparklines (line, column and win/loss) are drawn in their cells with their markers, high and low points, negative colour and axis, reading their values from any sheet.
- **Charts** are drawn from the data cached in the file. A chart written without that copy, as openpyxl and some other tools write them, is read from the cells it refers to, leaving out rows and columns hidden on its sheet. Legends sit to the right, at the top right, to the left, above or below the plot, as the chart says. Value axes get Excel's automatic scale, tick labels, gridlines and axis titles; columns and lines combined in one chart share the category axis, with a second value axis on the right when the file gives one; horizontal bars list the first category at the bottom, as Excel does; smoothed lines are drawn as curves; and data labels show the values, percentages, categories or series names the chart asks for. The chart types of Office 2016 (waterfall, funnel, histogram, Pareto, box and whisker, treemap and sunburst) are drawn too; only maps are shown as the fallback picture Excel saves for older readers, with a warning. Data tables, trend lines, error bars, up and down bars and charts with depth are drawn too, with titles, legends and axes where Office puts them. SmartArt is not drawn and is named in a warning.
- **Headers and footers** print text, page numbers (`&P`, `&N`), the sheet and file names, and header pictures, when the sheet has a page setup. They are scaled with the sheet, as in Excel, unless it turns "Scale with document" off. The print date and time (`&D`, `&T`) and the file path (`&Z`) depend on when and where the file is printed, so they are left empty with a warning.
- **Pictures in cells** (Excel 365's "Place in Cell") are drawn inside their cells. A picture from `IMAGE()` lives on the web; docsvg does not fetch it, so the cell stays empty and a warning gives the address.
- **Sizes on paper** are those Excel prints with, which are not those on the screen: a column of Calibri at 11 points is about 7% wider on paper and a row 4% lower, and in ＭＳ 明朝 at 9 points a row is 9% lower. A sheet without a page setup keeps the sizes of the screen. Gridlines are drawn on such a sheet, and on one with a page setup only when it asks to print them.
- **Formats of whole rows and columns** show in the empty cells too. Where two cells give the edge between them a different line, the wider one is drawn, or else the darker one, as in Excel. Without a print area, text that runs past the last column is printed whole when the page has room.
- **Sheet backgrounds** are tiled behind the cells. Excel shows a background on screen but does not print it, so this is the one place where the result differs from a printout on purpose.
- **Comments and notes** are printed on pages of their own after the sheet when its page setup says "At end of sheet", each with its cell, author and text, as Excel lists them. Otherwise they are not drawn, as Excel does not print them by default; notes printed "As displayed on sheet" are not drawn either.
- **Very large sheets** can produce many pages. `--max-pages` caps the count and fails the conversion beyond it, so a huge export cannot fill your disk.

## Word {#docx}

Paragraphs are laid out onto pages using the document's page size, margins, styles, lists, tables, images, headers and footers. Fields such as page numbers show their values.

- **Headings and lists** take their numbers from the document's numbering, also where a heading style carries the number, in the forms Japanese documents use (①, ア, 一, full-width figures) as well as letters and Roman numerals.
- **Paragraphs** have the shading and borders of their style, first-line and hanging indents, given in points or in characters, and blank lines. Lines stand on the page's line grid where the document has one, as most Japanese ones do. A heading that is kept with its text moves to the next page with it.
- **Japanese and Chinese lines** do not start with `。`, `）` or a small kana, nor end with an opening bracket.
- **Pictures and shapes** lie over one another in the order the document gives, and text flows around their frame. A picture wider than its cell or its text box is cut there, and its border lies around it, not over its edge. Shapes of older versions (VML) follow the formulas of their type. A header that shows a heading (`STYLEREF`) has the one of its page.
- **Tables** get the widths of their columns as Word works them out each time it opens the file: from what the cells ask for, their longest words and the room, not from the widths that the file last had. Cells that stand apart (`tblCellSpacing`) have lines of their own, and striped shading is drawn as stripes.
- **Ruby** stands over its text, **line numbers** in the margin, and a **horizontal line** on a line of its own.
- **Equations** look as in Word: fractions, roots, scripts, sums and integrals with their limits, brackets that grow, matrices, accents and braces. Every letter stays text, so that it can be found and copied, and a screen reader hears the equation as a line such as `x=(-b±√(b^2-4ac))/2a`. They are set in Cambria, or in the reader's own serif font where it is missing.
- **Footnotes, forms and page counts**: a long footnote goes on at the foot of the next page, notes stand in the columns of their section and are counted anew on each page or in each section where the file says so, the check boxes of a form are drawn ticked or empty, and a total such as "page 1 of 12" is the number of pages that docsvg made.
- **Right-to-left languages**: Arabic and Hebrew have the font, size and weight the document gives for them. The first column of such a table stands at the right, and tab stops and indents count from there, with the bullets and numbers of lists. Arabic letters have the widths of their joined shapes, and a font that is missing is set as Arial, as Word does.
- **Fonts embedded in the document** (*Embed fonts in the file* in Word) give the widths and line heights of their text, so lines break where they do in Word. With `--outline-embedded-pdf-text` their letters are drawn too.
- **Documents stored in the document** (`altChunk`), which programs that make Word files often use: web pages, web archives, other Word files and plain text are laid out in their place, with their styles, lists, tables, pictures and notes. Other kinds, such as RTF, are left out, and a warning says so.

Line breaks are computed by docsvg rather than by Word, so a line can break at a different word and a page can end a line earlier or later. Check the report for anything else that was approximated.

## Older formats {#legacy}

`.doc` (Word 6.0/95 and Word 97–2007) and `.ppt` (PowerPoint 97–2007) are read for their text. The text is flowed onto A4 pages, and formatting, images and slide layouts are left out. Treat the result as a readable text preview, not as a picture of the document. Save the file in a current format for a faithful result.

Encrypted legacy files are rejected. Macros are never run, in any format.

## Fonts {#fonts}

The SVG names the fonts the document uses, such as Arial or Yu Gothic, and the browser or viewer that shows it picks them. On a machine without those fonts, another one of the same kind is used. Free fonts with the same widths come first, where the machine has them: Carlito for Calibri, Caladea for Cambria. In files of Word, Excel and PowerPoint, text in a font whose widths docsvg knows is then drawn narrower or wider to fill the room it has in the document, so lines keep their length. Japanese text in ＭＳ Ｐゴシック, ＭＳ Ｐ明朝 and other fonts with narrow kana asks for the narrow shapes of the font that is there, so brackets stay clear of the next character. Words in ＭＳ ゴシック and other fonts with half-width letters are fitted into that width, so their letters do not overlap, and a stand-in for a heavy or light font (HGPｺﾞｼｯｸE, Calibri Light) is about as heavy or light. In other files, text can be slightly wider or narrower than in the original.

- For previews in a web app, this is usually fine. The layout comes from the document, not from the font.
- When the exact look matters (print proofs, legal archives), convert to PDF first and use `--outline-embedded-pdf-text`.
- Japanese, Chinese and Korean text works when the viewer has fonts for it. Every common operating system does.

## How close it is to Office {#office-match}

The table compares pages with the PDFs that Word, Excel and PowerPoint exported from the same files: Japanese workbooks and decks that a company published with both, and published Word documents in some 30 languages. A line counts as in place when it starts within 3 points (1 mm) of where Office has it.

| | Lines in place | Files with as many pages | What still differs, and why |
| --- | --- | --- | --- |
| Excel | 98% (97% within 1 point) | 66 of 66 | Rows of a workbook in a font that was not measured (Yu Gothic among them) have the height the file gives, and a warning says so when they fill more than a page. MS Gothic and MS Mincho with their P and UI forms, HG fonts, Meiryo, Meiryo UI, Calibri and Arial were measured. Sheets that run from right to left are laid out from left to right, with a warning. Excel fits a printout to the printer and the screen, so another computer can give another result in Excel itself. |
| PowerPoint | 97% (94% within 1 point) | 9 of 9 | Fonts whose measures it does not know, text inside SmartArt, paragraphs that run from right to left, the perspective of shapes turned in depth (3-D rotation) and gradients that follow the outline of a shape other than a rectangle, which are drawn as circles. In 25 published decks in English and Chinese it was 92% (85% within 1 point). |
| Charts | 79% (74% within 1 point) | not measured | Measured on charts that Excel exported, 3-D ones among them. Office leaves out names on a crowded axis by rules that were worked out from examples, legends can stand 1 or 2 points off, and the walls of 3-D charts are drawn without their thickness. |
| Word | 90% on average over 274 documents (88% within 1 point) | 264 of 274 | Word does not say in the file where lines end, and docsvg works it out from the widths of some 120 fonts. A font whose widths it does not know gets those of Calibri, which Word shows in place of a missing font; a line can end elsewhere, and a warning names the font. Once a page break has moved, everything after it moves with it. Equations have their shape, but parts of one in mixed sizes, and the second line of a long one, can stand a few points off. WordArt bent to an outline, and fields that docsvg does not work out, such as `IF` outside headers and footers, also differ, as do PDFs that Word itself exported with a substitute for a missing font. |

EMF and WMF pictures, such as a chart pasted from another program, are drawn from the same instructions that Office follows, EMF+ included. A hatched EMF+ brush comes out in the mean of its two colours, and instructions that turn round the colours under them are left out.

Pictures and letters of Word documents have the effects of Word: soft edges, reflections, glows, double lines, outlined and embossed text, and WordArt stretched over its box. WordArt along a curve is drawn straight, and a shadow laid down in perspective is drawn upright. Comments in the margin are drawn as notes at the foot of the page. A page background is drawn only where the document shows it in Word.

What to do when it matters:

- **The page must be the same as in Office:** export a PDF from Office and convert that. The file then says where every letter stands.
- **The font is not on the reader's computer:** the text keeps the width it has in the document, but the letters have other shapes. Install the font there, or convert with `--outline-embedded-pdf-text`, which draws the letters of fonts embedded in a PDF or a Word file.
- **You want to know which pages to look at:** read `warnings` in the report. A shape without an outline of its own is drawn as its box, and rows of unknown height, chart types that are not drawn and formulas that could not be worked out are named there.

## Checking the result {#checking}

Every page in the report has a `warnings` list. Office files usually produce few warnings; when they do, it is something like a chart type that is not drawn or an image format that is not supported. See [Reading conversion reports](reports.md) for how to flag such pages for review.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Formulas are not recalculated.** An Excel cell shows the value Excel saved with the file.

> [!WARNING]
> **Password-protected files are rejected.** A PDF that needs a password to open fails with an error unless you give the password with `--password`. An encrypted `.doc` or `.ppt` always fails.

> [!WARNING]
> **Scanned PDFs have no text layer.** docsvg does not run OCR, so the page images cannot be searched.

> [!WARNING]
> **Word line breaks can differ.** docsvg lays out the lines itself, so a line or a page can break at a different place than in Word.

> [!WARNING]
> **`.doc` and `.ppt` give text only.** Formatting, images and slide layouts are left out. Save the file in a current format for a faithful result.

> [!WARNING]
> **Missing fonts change the look of text.** The viewer picks a similar font when the document's font is not installed, and text whose widths docsvg does not know gets wider or narrower. See [Fonts](#fonts).

## Related pages {#related}

- [Reading conversion reports](reports.md): Flag pages with warnings for review.
- [How document-svg works](concepts.md#tiers): What the A, B, C and D ratings mean.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): Every format and its rating, with search.
- [Frequently asked questions](faq.md#fonts): Why text can look slightly different.
