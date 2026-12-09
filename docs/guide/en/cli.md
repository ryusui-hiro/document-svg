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
| `--max-pages 20` | You only need the first pages, for example for a thumbnail. |
| `--precision 2` | You want smaller files. Positions on the page keep 2 decimal places instead of 5. Inside a group that is drawn enlarged or reduced, numbers keep more or fewer places to match, so what is drawn is just as exact. |
| `--no-metadata` | You do not want the source file name and converter version stored in each SVG. |
| `--svgz` | You want gzip-compressed `page-NNNN.svgz` files, about a third of the size. |
| `--json` | A script reads the result. The full report is printed to standard output as well as written to `conversion.json`. |
| `--stencils shapes.xml` | A draw.io diagram uses a custom shape library. Without the library, such shapes are drawn as labelled boxes. |
| `--embed-drawio-source` | You want to open the SVG in draw.io again as an editable diagram. |
| `--outline-embedded-pdf-text` | A PDF's embedded fonts must look exactly right and the text need not be selectable. Check that the font license allows this. |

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
- In Office output each page is a vector picture. The original slide layouts, paragraphs and cell formulas are not rebuilt. You can draw on the picture, resize it and add text around it.
- An SVG made with `--embed-drawio-source` comes back from `reverse … .drawio` as editable shapes; any other SVG becomes a picture inside the diagram.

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

## Use it from other tools {#integrations}

| Tool | How |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`, see [CI and GitHub Actions](ci.md) |
| GitHub CLI | `gh docsvg convert report.pdf --output preview/report` after `./scripts/install-gh-extension.sh` |
| AI assistants | The Claude Code and Codex plugins call `docsvg` for you, see [SVG for AI prompts](ai.md) |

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
> **`--outline-embedded-pdf-text` turns text into shapes.** The page looks exactly like the PDF, but its text can no longer be selected. Check that the font license allows it.

> [!WARNING]
> **`reverse` does not rebuild Office documents.** In PowerPoint, Word and Excel output each page is a vector picture; the original layouts, paragraphs and formulas are not rebuilt. See [Write SVG back into another format](#reverse).

## Related pages {#related}

- [Reference: command line](https://ryusui-hiro.github.io/document-svg/reference.html#cli): Every option and its default.
- [Reading conversion reports](reports.md): What `conversion.json` and `--json` contain.
- [CI and GitHub Actions](ci.md): Run docsvg in a workflow and preview changed documents.
- [Images to SVG](images.md): The tracing options for pictures and scans.
