# Results on real documents

Twenty published files (government slides, papers, business processes, data models, building models) converted with docsvg, with what worked and what did not for each use.

The other guides use documents made for this repository. The ones on this page were made and published for other purposes. The figures and output here are what docsvg, built from `main`, really gave.

## Before you start {#before}

- docsvg; see [Installation](installation.md). The results on this page need the fixes made after 2.3.0.
- The list of files, [`examples/real-documents/corpus.json`](../../../examples/real-documents/corpus.json), with where each is published, its SHA-256 and its licence. The files themselves are not in the repository, except the two in the pictures below.

## Uses and results at a glance {#quick}

One command fetches the files on the list. A file whose hash does not match is thrown away. The cache names them `SHA256.format`; the commands below use the names they are published under.

```bash
python3 scripts/fetch-scout-corpus.py examples/real-documents/corpus.json --cache real-docs
docsvg scout run examples/real-documents/corpus.json --cache real-docs --output record.json
```

| What you want | Tried on | Result |
|---|---|---|
| [Read and share slides without Office](#slides) | 52 PowerPoint slides of Japan's Digital Agency | All 52 converted, no warnings |
| [Read a Word report in a browser](#word) | Two reports on a government data model | Both converted; one warning, for braces that are not drawn |
| [Let an AI read slides and papers](#ai) | The same slides and two software papers in PDF | About 16,600 tokens for 52 slides, 6,300 to 7,000 per paper |
| [Check an AI's answer against the source](#verify) | The same slides and an answer with mistakes put in | All 3 wrong claims of 5 found |
| [Go through a business process together](#process) | Four BPMN reference files | All four converted, two with warnings |
| [Turn a data model into a diagram](#models) | Four class diagrams of a government data model | All four show their fields, no warnings |
| [Take what you need from a large workbook](#sheets) | A government code list, 184 printed pages | All 184 pages converted, no warnings |
| [Look at a building or bridge without CAD](#models-3d) | A building and a bridge in IFC | The shape is clear; dimensions and properties are not shown |
| [Publish draw.io diagrams](#drawio) | A data flow, an ER diagram, a floor plan | Two without warnings; the floor plan's furniture becomes rectangles |

## Read and share slides without Office {#slides}

**The problem.** You need to look at a PowerPoint file from an agency or a client on a machine without Office, or in a browser, and must not send it to an online converter.

```bash
docsvg 411_GIF説明資料.pptx --output out/slides
```

Tried on the slides that explain the [Government Interoperability Framework (GIF)](https://github.com/digital-go-jp/GIF) (CC0, in Japanese): 52 slides of diagrams, tables, photos and SmartArt. Each becomes one SVG. Text stays text, so a browser can search it. To hand the slides on, [put the folder of SVG pages into one HTML gallery or a PDF](cli.md#reverse).

**What it does not do.**

- Lines do not break where PowerPoint breaks them. docsvg estimates the width of the text, so long paragraphs differ by a few characters a line.
- Animations and videos do not play.
- When the reader's machine lacks the font the file asks for (here Meiryo), another one is shown.

## Read a Word report in a browser {#word}

**The problem.** A specification or report arrives as a Word file. People who read it on a phone or a machine without Office should still see its numbered headings, figures and tables in order.

```bash
docsvg 451-9_実装データモデル_見積（β版）.docx --output out/report
```

Tried on two reports of the [GIF](https://github.com/digital-go-jp/GIF): the overview (430) and the estimate data model (451-9). Section numbers, shaded headings, first-line indents, ①②③ lists, the table of contents, footnotes, figures and tables that run over pages come out as one SVG per page.

**What it does not do.**

- Pages do not end where Word ends them. LibreOffice makes 16 and 15 pages of these reports, docsvg 15 and 13, mostly because table rows are set closer. Before you point somebody to "the table on page 9", compare with the Word file.
- Shapes without text are not drawn. The braces beside the picture of an estimate are missing, with one warning.
- Text does not flow around a picture.

## Let an AI read slides and papers {#ai}

**The problem.** The model cannot open the file, and from a picture of it, it pairs numbers with the wrong headings.

```bash
docsvg prompt 411_GIF説明資料.pptx --mode text > slides.txt
docsvg prompt 10.21105.joss.05713.pdf --mode text > paper.txt
```

```text
(82.9, 196) 法人番号
(118.9, 218.7) 自由に利用可能(*) 。国税庁の法人番号公表サイト、gBizInfoで確認可能
(82.9, 242.8) 学校コード
```

This is part of slide 36. Every line has its position from the top left, so the indent shows which explanation belongs to which heading. In the papers, the date and the reviewers' names in the left margin are told from the body text by their `x`.

| File | Size | Estimated tokens |
|---|---|---|
| The slides (PowerPoint) | 52 slides | about 16,600 |
| The paper [PyDGN](https://doi.org/10.21105/joss.05713) (PDF, CC BY 4.0) | 5 pages | about 7,000 |
| The paper [10.21105/joss.06599](https://doi.org/10.21105/joss.06599) (PDF, CC BY 4.0) | 5 pages | about 6,300 |
| Reports 430 and 451-9 (Word) | 15 and 13 pages | about 6,300 and 7,100 |
| The code list (Excel) | 184 pages | about 128,000 |

For a file as large as the code list, pass only the pages you need with `--pages`, or stop with `--max-tokens`.

**What it does not do.** It does not read text inside photos and screenshots. These slides, too, have tables pasted in as pictures.

## Check an AI's answer against the source {#verify}

**The problem.** The answer names pages and quotes, but someone still has to open the file to see whether they are there.

```bash
docsvg annotate verify-answer answer.json --input 411_GIF説明資料.pptx
```

To show what the check does, two right and three wrong claims were written by hand. They are not a model's answer.

```text
models supported (1 of 1 citation(s) found)
  citations[0] on page-0031 (matched at level whitespace): "コアデータモデルは、「連絡先」、「アクセシビリティ」、「子供預\nかり情報」の3つの追加データモデルが定義されています。"
where supported (1 of 1 citation(s) found)
  citations[0] on page-0036: "国税庁の法人番号公表サイト、gBizInfoで確認可能"
wrong-count number_mismatch (1 of 1 citation(s) found)
  citations[0] on page-0031: "3つの追加データモデルが定義されています"
  number_mismatch at values[0]: 4 is not in the cited text
wrong-page wrong_page (0 of 1 citation(s) found)
  wrong_page at citations[0]: the quote was not found in the indexed text of page-0035 but matched on page-0036
made-up quote_not_found (0 of 1 citation(s) found)
  quote_not_found at citations[0]: "不動産IDは2025年度に義務化" was not found in the indexed text at any normalisation level
unsupported: 2 of 5 claim(s) supported, 0 inferred only, 3 not; 3 of 5 citation(s) found on gif-411 (52 page(s), 52 index(es)), 2 dropped
Supported means the cited text exists where cited; it does not mean the claim is true.
```

A quote is found even where the slide breaks it over two lines. A changed number, a wrong page and a made-up quote are each refused for their own reason. How to write the answer is in [Grounded answers](grounded-answers.md).

**What it does not do.** It only says that the quote is there and the numbers agree. It does not judge whether the quote is read correctly or something important is left out.

## Go through a business process together {#process}

**The problem.** The process is drawn in a modelling tool that the people who have to check it do not have.

```bash
docsvg C.1.0.bpmn --output out/process
```

![A business process from receiving an invoice to paying it. Dashed arrows carry messages between two organisations](https://ryusui-hiro.github.io/document-svg/assets/samples/real/invoice-receipt.svg)

*Reference file C.1.0 of the BPMN Model Interchange Working Group ([CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)), converted with docsvg.*

The [reference files](https://github.com/bpmn-miwg/bpmn-miwg-test-suite) are published to test whether tools can pass diagrams to each other. Messages between organisations, data, notes and the symbols for deadlines and the like appear where the author put them.

| File | Result |
|---|---|
| A.4.1, C.1.0 | No warnings |
| B.2.0 | A warning that 3 elements without a shape were left out |
| C.7.0 | A warning that 1 shape that names no element was left out |

**What it does not do.** The symbols for the kind of task (manual, service and so on) and the marks for loops are not drawn. A BPMN file without positions cannot be converted. Whether the process itself is right is not checked.

## Turn a data model into a diagram {#models}

**The problem.** The data model is kept as Mermaid text, which the business people who should check the fields cannot read.

```bash
docsvg 451-9-1_見積データモデル_クラス図.mmd --output out/model
```

![Class diagram of an estimate. The estimate has 17 fields, with arrows to its service, expense and miscellaneous items](https://ryusui-hiro.github.io/document-svg/assets/samples/real/estimate-model.svg)

*The estimate data model of the Digital Agency of Japan's GIF ([CC0](https://creativecommons.org/publicdomain/zero/1.0/)), converted with docsvg.*

Tried on four class diagrams: shelters, health checks, procurement and estimates. All four show their fields, relationship names and multiplicities without a warning. Keep the text in Git and [let CI draw the SVG again](ci.md), and the diagram in the design document does not go stale.

**What it does not do.** docsvg chooses the layout, so boxes are not where Mermaid's own tool puts them. Many classes with many fields side by side make a wide picture.

## Take what you need from a large workbook {#sheets}

**The problem.** From a code list spread over 16 sheets, you want to check one category or give it to a model.

```bash
docsvg 491-2_コード_コード一覧_20240814.xlsx --output out/codes
grep -l "<title>交通" out/codes/*.svg
docsvg prompt 491-2_コード_コード一覧_20240814.xlsx --mode text --pages 77-88
```

The list, 184 pages when printed, was split as its print settings say. Each page's title is its sheet and the page within it, such as `交通 (1/12)` (transport), so the `grep` above finds the pages of the sheet you need.

**What it does not do.** Formulas are not calculated again; the values saved in the file are shown. There is no sorting or filtering.

## Look at a building or bridge without CAD {#models-3d}

**The problem.** You want to see whether an IFC file is the one you expected without opening special software.

```bash
docsvg Infra-Bridge.ifc --output out/bridge
```

Tried on a building and a bridge from the [buildingSMART samples](https://github.com/buildingSMART/Sample-Test-Files) (CC BY 4.0). The roof and the piers can be made out.

**What it does not do.** Materials, properties, units and grid lines are not shown, and both files came with warnings that say so. It is a picture from one side: you cannot measure in it or look inside. The building's file has a compass symbol far away from it, and to fit both, the building was drawn small.

## Publish draw.io diagrams {#drawio}

**The problem.** You draw in draw.io but want readers to see only the diagram, not an editor.

```bash
docsvg data-flow.drawio --output out/diagram
```

Tried on three of draw.io's [public examples](https://github.com/jgraph/drawio-diagrams) (Apache-2.0). The data flow and the ER diagram gave no warnings.

**What it does not do.** The furniture in the floor plan comes from a shape library, so it was drawn as rectangles, with 17 distinct warnings. Walls, doors and dimensions are there. Pass draw.io's shape library file with `--stencils` to have those shapes drawn too.

## Things to watch for {#pitfalls}

> [!WARNING]
> **These are twenty files.** Another file of the same format may come out differently. Try your own and read the warnings in `conversion.json`.

> [!WARNING]
> **No warnings does not mean it looks the same as the original.** It means docsvg knows of nothing it left out. Different line breaks and fonts give no warning. Look at the pages before you pass them on.

> [!WARNING]
> **Converting a document does not change its copyright.** Whether you may pass on the converted pages depends on the original's licence, even for a published document. Photos and illustrations in it may have terms of their own.

## Related pages {#related}

- [Look for defects in public files](scout.md): try public files you chose and record what goes wrong.
- [PDF and Office documents](office.md): what is drawn and what is left out in each format.
- [Diagrams](diagrams.md): draw.io, BPMN, Mermaid and the others.
- [Grounded answers](grounded-answers.md): how to write an answer, and every verdict.
- [Reading conversion reports](reports.md): what warnings mean and which pages a person should check.
