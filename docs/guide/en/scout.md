# Look for defects in public files

`docsvg scout` converts public files one after the other, notes what looks wrong, and turns what a model makes of it into issue drafts, each with a small made-up file that shows the same symptom.

Most conversion defects are found when somebody's own document comes out wrong. This looks for them first: you list published files, docsvg tries them overnight within limits you set, and a model you run says which signals look like defects. The public files never leave your cache. docsvg downloads nothing, calls no model and files no issue.

## Before you begin {#before}

- A corpus file you wrote. It names files by URL, SHA-256 and licence, and holds none of them.
- A cache folder outside any repository. Each file is `SHA256.FORMAT` in it. `scripts/fetch-scout-corpus.py` in the repository fills it over https and keeps only files with the listed hash; your own tool works too.
- A machine where opening files from the internet is all right.

```json
{"schema": "document-svg/scout-corpus", "schema_version": "1.0",
 "files": [
   {"id": "r-17", "url": "https://example.org/data/budget.xlsx",
    "sha256": "…64 hex digits…", "license": "CC-BY-4.0", "format": "xlsx",
    "expects": ["text", "ink"]}
 ]}
```

A file whose licence is unknown is refused. `expects` says what you know is in the file: `text`, or `ink` on every page. Only then can missing text or a blank page be noticed.

## Convert the files {#run}

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout \
  --max-files 200 --max-seconds 28800 --output record.json
```

```text
many_warnings r-17.1 x24: drawio shape '…' comes from a shape library; …
blank_page r-31.1 x2
200 files in 912.4 s, 2 suspicious, 41 untried; stopped: max_files
```

Each file is converted in a process of its own. A crash or a hang becomes a signal, and the next file is tried.

| Signal | What was seen |
|---|---|
| `crashed` | The process ended without a result, with the source file a panic names |
| `timed_out` | It took longer than `--file-seconds` (60) and was ended |
| `convert_failed` | docsvg refused the file |
| `many_warnings` | At least `--many-warnings` (10) warnings of one kind |
| `no_text` | Text was expected and none came out |
| `blank_page` | One of the first 10 pages is all one colour |
| `unlike_reference` | A page is unlike another program's picture of it, below `--min-structure` (0.6) |

Names, paths and numbers in messages are masked, so the record holds no words of the files, and the same symptom reads the same in two files.

For the last signal, draw the office files with LibreOffice and poppler first. Without them that check is left out.

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout --render references
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --references references --output record.json
```

Pages are compared by number. Two programs may break a spreadsheet into pages at different places, so look at both pages before you believe this signal.

## Draft the issues {#draft}

```bash
docsvg scout context corpus.json record.json --output context.json
# Give context.json to your model; it answers in answer_schema
docsvg scout draft corpus.json record.json --answer answer.json \
  --cache ~/.cache/docsvg-scout --output drafts
```

```text
reproduced one-shape: its made-up file shows the same symptom
  drafts/issues/one-shape.md
not_reproduced no-shape: its made-up file does not show the symptom
open r-31.1: called a defect, but no draft shows it
1 of 2 drafts kept. Nothing was filed; read each one first.
```

The model may name only signals and files of the record. It never gets the contents of a file from docsvg: it sees the signals and the URLs. Give it a page picture yourself if it needs one.

Every made-up file is converted the same way. A draft is kept only when the same symptom shows, and of several for one symptom only the smallest is. These are dropped:

- a file over 64 KiB, or of another format than the public one;
- a file that shares 256 bytes or more in a row with the public file;
- for missing text and blank pages, a file that names no words it should show: an empty file would have the symptom too;
- a draft for `unlike_reference`, because there is no other program's picture of a made-up file. Its signal is listed as open.

`drafts/issues/ID.md` holds the symptom, the expected result, the file, and the URL and licence of the public file. Text of the model is escaped, and an `@name` in it notifies nobody.

## Limits and going on {#limits}

```bash
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --resume record.json \
  --next r-203 --next r-88 --tokens 182000 --max-tokens 2000000 \
  --max-files 400 --output record-2.json
```

| Option | Stops |
|---|---|
| `--max-files` (100) | After so many files |
| `--max-seconds` (3600) | After so much time. A file cut off by it is not blamed and stays untried |
| `--max-tokens` | When the tokens you reported with `--tokens` reach it. docsvg counts none and knows no prices |

The totals of a resumed record count towards the limits. A record of another docsvg version or corpus is refused. `stopped` and `untried` say how far it came. The exit status is 0 when everything was tried, 1 when something is left, and 3 when an input was refused.

A mode that lets a model work for hours may have no budget of its own. Set these limits, and end the run from the provider's side as well.

## From Rust {#api}

```rust
use document_svg::scout::{Exploration, explore, parse_corpus};

let corpus = parse_corpus(&bytes)?;
let record = explore(&Exploration { corpus: &corpus, program: &docsvg, limits: &limits, /* … */ })?;
println!("{}: {} files", record.stopped.name(), record.totals.files);
```

There is no MCP tool. The schemas are `schemas/scout-*-1.0.schema.json`. To judge a fix against files you chose, use an [improvement goal](improvement-goals.md).

## Not verified {#unverified}

This was tested with made-up files, some broken on purpose, and made-up answers. No model was called and no long run was made.

- How often a model tells a defect from a damaged file.
- What a night costs in tokens.
- Whether 10 warnings and 0.6 are good limits for real files.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A signal is not a defect, and a quiet file is not right.** A wrong page that has text and ink and warns of nothing is noticed only with a reference picture.

> [!WARNING]
> **The same symptom does not prove the same cause.** Read the draft, look whether the issue exists already, and check that the made-up file is a valid one of its format.

> [!WARNING]
> **Files from the internet are opened.** docsvg limits their size and time, not the memory of the process, and it is not a sandbox. Run it in a container or a virtual machine when the source is not one you trust.

> [!WARNING]
> **A public file can hold personal data.** Keep the cache out of repositories and backups that others read.

## Related pages {#related}

- [Improvement goals and scorecards](improvement-goals.md): judging the fix of what was found.
- [Reading conversion reports](reports.md): what warnings mean.
- [SVG for AI prompts](ai.md): comparing one page with a picture (`docsvg check`).
