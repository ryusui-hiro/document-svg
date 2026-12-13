# Reading conversion reports

Every conversion returns a report that tells your program how many pages there are, how big each one is, and what could not be reproduced exactly.

This page describes its fields and shows how to act on them.

## Before you begin {#before}

- A conversion to look at, from any of the [guides](cli.md). The example uses the sample workbook in a checkout of the repository.

## An example {#example}

Convert the sample workbook, three sheets that print on five pages:

```bash
docsvg samples/source/sample.xlsx --output out/workbook
```

`out/workbook/conversion.json` then holds a report like this one, which `scripts/make_samples.py` wrote into `samples/svg/xlsx/` (shortened):

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source": "samples/source/sample.xlsx",
  "source_format": "xlsx",
  "output_directory": "samples/svg/xlsx",
  "elapsed_ms": 41,
  "input_bytes": 14426,
  "page_count": 5,
  "largest_page_ir_bytes": 801924,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 841.89,
      "height_points": 595.28,
      "node_count": 1,
      "warning_count": 0,
      "warnings": [],
      "estimated_ir_bytes": 154739
    }
  ],
  "warnings": []
}
```

## Where the report comes from {#where}

| Interface | Report |
|---|---|
| Command line | `conversion.json` in the output folder, or standard output with `--json` |
| Python | The `dict` that `convert()` and `preview()` return |
| Node.js | The object that `convert()` and `preview()` resolve to |
| Rust | `ConversionReport` from `convert_path`, `ByteConversionReport` from `convert_bytes` |

The fields are the same everywhere. Python uses the names below as they are; Node.js uses camelCase (`pageCount`, `widthPoints`).

## Document fields {#document}

| Field | Meaning |
|---|---|
| `converter`, `version` | Always `document-svg`, and the version that wrote the report. Store it with cached pages so you know when to convert again. |
| `source` | The input path as given. |
| `source_format` | The detected format, such as `pdf`, `xlsx`, `bpmn`. Detection uses the file contents as well as the name, so a renamed file is still read correctly. |
| `output_directory` | Where the pages were written (not in `preview()`). |
| `elapsed_ms` | Time spent converting. Useful for timeouts and dashboards. |
| `input_bytes` | Size of the input. |
| `page_count` | Number of pages written. |
| `largest_page_ir_bytes` | Estimated memory of the largest page while it was being drawn. Use it to size workers. |
| `warnings` | Notes that apply to the whole document. |
| `needs_review` | Python and Node.js `preview()` only: `true` when the document or any page has a warning. |

## Page fields {#pages}

| Field | Meaning |
|---|---|
| `number` | Page number, starting at 1. |
| `svg` | File name of the page (`page-0001.svg`, or `.svgz` with `--svgz`). `preview()` returns the markup itself in `svg` instead. |
| `width_points`, `height_points` | Page size in points (1/72 inch). A4 portrait is 595.28 × 841.89. Use them to lay out thumbnails before the SVG loads. |
| `node_count` | Number of top-level drawing elements. |
| `warning_count`, `warnings` | What on this page was approximated, simplified or skipped. |
| `estimated_ir_bytes` | Estimated memory this page used. |

## What warnings mean {#warnings}

A warning is a plain sentence about one thing the converter could not reproduce exactly. Some examples from the samples:

- `ESRI ASCII Grid values use a deterministic continuous color ramp; data classification breaks and color tables are not read`
- `8 NODATA_VALUE cells were rendered transparent`
- `SVG pages are embedded as vector images; original document semantics are not reconstructed` (from `reverse`)
- `3 element(s) stayed pictures and are not editable: element with a filter (2), text along a path (1)` (from `reverse --editable`, whose report also has an `editable` entry with these counts)
- `nothing stayed a picture: everything drawn on the rebuilt pages is an editable PPTX object` (from `reverse --editable`, when every element was rebuilt)

Warnings are for people. Their wording can change between versions, so do not match on the text. Use the count to decide what to do, and show the sentences to whoever reviews the result.

A conversion that cannot produce a usable page fails with an error instead of returning warnings. See the error tables in the [Python](python.md#errors), [Node.js](node.md#errors) and [command line](cli.md#errors) guides.

## Acting on a report {#acting}

Check the document’s `warnings` as well as each page. For example, the converter can skip an SXF sheet with no paper size and warn only at the document level. The following Python example lists **page warnings only**.

```python
from document_svg import preview

result = preview("contract.pdf", max_pages=200)

flagged = [p["number"] for p in result["pages"] if p["warning_count"]]
if flagged:
    print("Ask someone to check pages", flagged)
    for page in result["pages"]:
        for warning in page["warnings"]:
            print(f'  page {page["number"]}: {warning}')
```

For a CI job, stop if conversion fails. Then use `jq -es` to require exactly one report, at least one page, a matching page count and no warnings at either level. `-s` groups all input values so a second, clean report cannot hide the first one.

```bash
docsvg contract.pdf --output out --json > report.json || exit 1
jq -es '
  length == 1 and (.[0] |
    .converter == "document-svg" and .warnings == [] and
    (.pages | type == "array" and length > 0) and
    .page_count == (.pages | length) and
    all(.pages[]; .warning_count == 0 and .warnings == [])
  )
' report.json >/dev/null || {
  echo "Check report.json for warnings or invalid data" >&2
  exit 1
}
```

For a notification only, `|| echo "Check the report"` prints a message. A successful `echo` returns zero, so keep the explicit `exit 1` in CI.

## Keeping reports {#keeping}

- Save `conversion.json` next to the pages. It is small, and it tells a later reader which version produced the pages and what was missing.
- Compare `version` before reusing a cache. A newer version may draw a page better or warn about something new.
- `elapsed_ms` changes from run to run. Leave it out if you commit reports to Git and want stable diffs.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Do not match on warning text.** The wording can change between versions. Use the counts to decide, and show the sentences to people.

> [!WARNING]
> **Errors are not warnings.** A conversion that cannot produce a usable page fails with an error and writes no report. See [What warnings mean](#warnings).

> [!WARNING]
> **`needs_review` exists only in `preview()`.** In `conversion.json` and in `convert()` results, count `warning_count` and `warnings` instead.

> [!WARNING]
> **`elapsed_ms` changes on every run.** Leave it out of reports you commit, or every conversion shows up as a change.

## Related pages {#related}

- [How document-svg works](concepts.md#warnings): Where warnings come from.
- [Command line](cli.md#json): Read the report in a shell script.
- [Python](python.md#errors): The exceptions a failed conversion raises.
- [CI and GitHub Actions](ci.md#gate): Fail a build on approximations.
