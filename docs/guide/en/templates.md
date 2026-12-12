# Production templates from data

`docsvg template render` fills one design from rows of a CSV or JSON file and draws every record at every size the design has: an A4 flyer, a web banner, a square social card, a 16:9 slide. It writes the files for each record and size, and a manifest of what went in and what each output lost, cut or could not draw.

A template is a [visual spec](compose.md) with `{{field}}` bindings, the types of the fields a record holds, declarative rules for what is shown, and the channel sizes. Prices, product codes and dates always come from the data, written by the rules the template gives (decimals, currency, date pattern, locale); nothing in a template is code that runs. When a record changes, only that record's outputs are drawn again.

## Before you begin {#before}

- docsvg newer than 2.3.0, or a checkout of the repository. See [Installation](installation.md).
- A template file. `docsvg template schema` prints the JSON Schema, which is also [`schemas/template-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/template-1.0.schema.json) in the repository. The [visual spec guide](compose.md) explains the `spec` inside it.
- The data: a `.csv` file with a header row, or a `.json` array of records. Pictures it names are files beside it, or `data:` URIs; nothing is fetched from the network.

## Render a template {#render}

<!-- tabs -->
### Command line

```bash
docsvg template render card.json --data products.csv --output out
docsvg template render card.json --data products.csv --output out --channel square,banner --record A-100
docsvg template render card.json --data products.csv --output out --changed
```

### Rust

```rust
use document_svg::templates::{render_files, NoCopy, RenderOptions};

let manifest = render_files(
    "card.json".as_ref(),
    "products.csv".as_ref(),
    "out".as_ref(),
    &RenderOptions::default(),
    &NoCopy,
)?;
for output in &manifest.outputs {
    println!("{} {}: {:?}, missing {:?}", output.record_id, output.channel, output.status, output.missing_fields);
}
```
<!-- /tabs -->

The output folder receives a folder per record, named by its id:

| File | What it is |
|---|---|
| `A-100/square.svg`, `.png`, `.pdf`, `.pptx` | The record drawn at the channel `square`, in the channel's formats |
| `A-100/square.sidecar.json` | Every element's id, frame and text, and the record's values with where each came from |
| `A-100/square.spec.json` | The visual spec the template made for this record and channel |
| `A-100/square.report.json` | The [compose report](compose.md#report) for it, without timings |
| `manifest.json` | Input hashes, the template revision, fonts, locale, what each format keeps, and an entry per record and channel |

## What a template holds {#template}

```json
{
  "template_version": "1.0",
  "id": "product-card",
  "revision": "2026.12-1",
  "locale": "ja-JP",
  "record_id": "sku",
  "fields": {
    "sku": {"required": true},
    "name": {"required": true, "max_chars": 40},
    "price": {"type": "money", "required": true, "currency_field": "currency"},
    "currency": {"default": "JPY"},
    "release": {"type": "date", "format": "YYYY年M月D日"},
    "image": {"type": "image"},
    "features": {"type": "list"}
  },
  "spec": {
    "version": "1.0",
    "assets": {"photo": {"src": "{{image}}"}},
    "elements": [
      {"id": "photo", "type": "image", "asset": "photo", "alt": "{{name}}"},
      {"id": "name", "type": "text", "text": "{{name}}"},
      {"id": "price", "type": "text", "text": "{{price}}"},
      {"id": "features", "type": "group", "children": [
        {"id": "feature", "type": "text", "text": "• {{item}}"}
      ]}
    ]
  },
  "rules": {"feature": {"repeat": {"field": "features", "max": 3}}},
  "channels": {
    "a4": {"units": "mm", "canvas": {"width": 210, "height": 297}, "placement": {"...": {}}},
    "banner": {"canvas": {"width": 1200, "height": 400}, "hide": ["features"], "rules": {"name": {"max_chars": 28}}},
    "square": {"canvas": {"width": 1080, "height": 1080}, "placement": {"...": {}}}
  }
}
```

| Section | Holds |
|---|---|
| `fields` | Each field's `type` and how it is written; `required` fields stop a record that lacks them |
| `spec` | A visual spec whose element `text` and `alt`, asset `src` and `meta` title may hold `{{field}}` |
| `rules` | By element id: `visible_when`, `repeat` and `max_chars` |
| `channels` | By channel id: `canvas`, `units`, `theme`, `placement`, `styles`, `rules`, `hide` and `formats` (default `svg`, `png`, `pdf`) |
| `brand` | A theme every channel starts from, with `status` `confirmed` or `candidate` |
| `fonts` | Font families the design needs; one that is not installed is reported |
| `example` | A record to check the template with when no data is given |

The record id names the output folder, so it must be letters, digits, `_`, `-` and `.`. Two records with the same id (letter case aside, as file systems may not tell them apart) are both refused rather than one overwriting the other.

## Field types and formatting {#fields}

| Type | Reads | Written as |
|---|---|---|
| `text` | Any text; line breaks are kept unless `single_line` | As given. `max_chars` reports a longer value |
| `number` | `12.5`, `-3`, `1e3`; not `1,980` | `decimals`, `grouping`, `prefix`, `suffix`, by locale |
| `money` | An amount, with `currency` or a `currency_field` | The currency's minor unit (`JPY` 0, `USD` 2), its symbol or `display: code`, by locale; `pattern` such as `{amount}円` |
| `date` | `YYYY-MM-DD`, checked against the calendar | `format` with `YYYY`, `MM`, `M`, `DD`, `D`, `MMM`, `MMMM`, literal text in `[...]` |
| `boolean` | `true`/`false`, `yes`/`no`, `1`/`0` | `labels` for true and false |
| `image` | A path relative to the data file, or a `data:` URI | The picture an asset shows |
| `list` | A JSON array, or text split at `separator` (default: a vertical bar) | Items joined with `join`, or one element per item with `repeat` |

Rounding is decimal, half away from zero, so `2.675` becomes `2.68`, not what binary floating point would give. Locales: English, Japanese, Chinese and Korean write `1,234.50`; German, Spanish, Italian, Dutch and Portuguese `1.234,50 €`; French and the Nordic languages use a space for thousands. Another locale is written the English way and reported.

A value that cannot be read as its type (a price of `1,980`, a date of `2026-02-30`) stops the record, as a missing required field does. Control characters are removed from text and reported.

## Rules: visibility, repeats and text limits {#rules}

```json
"rules": {
  "sale": {"visible_when": {"field": "on_sale", "equals": true}},
  "name_en": {"visible_when": {"field": "name_en", "present": true}},
  "feature": {"repeat": {"field": "features", "max": 3}},
  "name": {"max_chars": 40}
}
```

A condition is a `field` with one of `present`, `equals`, `not_equals`, `in`, `greater_than` and `less_than`, or `all`, `any` and `not` around others. A repeated element is copied once per list item as `feature-1`, `feature-2`, ..., inside a group whose `layout` places the copies; `{{item}}`, `{{item.KEY}}` and `{{index}}` refer to the item. Items past `max` are not drawn and are listed. `max_chars` cuts text to that many characters ending with `…` and lists it; without it, text that does not fit is shrunk, clipped or left to run over as the visual spec's `overflow` says, and reported.

Connectors and relations whose ends are hidden are left out too, and listed.

## The manifest {#manifest}

`manifest.json` records the inputs: the template's path, `revision` and SHA-256, the data's path, kind, SHA-256 and columns, the locale, the brand status, the required and missing fonts, each channel's size and formats, and a capability table that keeps apart formats that are editable (`keeps: "editable"`: SVG and PPTX) from those that only keep the appearance (`keeps: "appearance"`: PNG and PDF, one picture per page).

Each entry in `outputs` is one record at one channel:

| Field | Says |
|---|---|
| `status` | `written`, `unchanged` (with `--changed`), `skipped` (not asked for this run, with `up_to_date`) or `failed` |
| `input_sha256`, `key` | The record as read, and everything that decides the output |
| `files` | Every file, with its path, size and SHA-256 |
| `missing_fields`, `defaulted_fields`, `generated_fields` | Fields drawn empty, filled by their default, or filled by a copy candidate |
| `dropped` | Elements not drawn, each with `kind`: `hidden` by the channel, `condition`, `empty-list`, `beyond-max`, `joins-dropped` |
| `truncated`, `shrunk`, `overflow` | Text cut by `max_chars`, made smaller, or running out of its frame with the installed fonts |
| `missing_glyphs` | Characters no installed font draws |
| `unresolved_assets`, `assets` | Pictures that could not be read (drawn as a marked placeholder), and every picture's source field and SHA-256 |
| `formats` | Per format: `keeps`, editable counts and what became a picture |

`stale` lists the entries of the last manifest whose record or channel is gone; their files are left where they are. `--strict` makes the command fail when any output has missing fields, cut text, dropped list items, overflowing text, missing glyphs or unresolved pictures.

## Change one record, redraw one record {#changes}

With `--changed`, an output whose filled spec, pictures, formats and docsvg version are those the manifest recorded, and whose files are unchanged, is not drawn again. Change one row and run the same command: that record's outputs are written, the others are `unchanged`, and the order of the rows does not matter. A changed picture redraws the records that show it. `--record` and `--channel` draw only those; the other entries are kept as `skipped`.

The same template, data, settings and installed fonts give the same files byte for byte, the manifest included.

## Generated copy and models {#copy}

docsvg never calls a model. A `text` field with `"source": "generated"` takes a copy candidate when the data has no value for it. Candidates come from a `CopyProvider` an app puts its model behind, or from a file:

```json
{"provider": "copywriter v3", "records": {"A-100": {"tagline": "朝の一杯に、すっきりした香り。"}}}
```

```bash
docsvg template render card.json --data products.csv --output out --copy copy.json
```

Only text may be generated: a template that marks a price, a number or a date `generated` is refused. The data's own value always wins over a candidate, and the sidecar and the manifest say which fields were generated and by which provider. Tests run with a fixed file like the one above, so they need no network and no keys.

## Pictures cut from a drawing {#extract}

A logo or a badge often exists only as one part of a larger SVG, such as a brand sheet. `docsvg template extract` cuts it out as a picture a template can show:

```bash
docsvg template extract brand-sheet.svg --id badge --output assets/badge.svg
```

The new SVG keeps the groups the element sat in, with their `transform`, `clip-path`, `opacity` and inherited styles, the drawing's `<style>` blocks, and every gradient, clip path, mask, pattern, filter, marker, symbol and image it refers to, and what those refer to in turn (a gradient that takes its stops from another one brings both). Its `viewBox` is the area the element draws, so it looks on its own as it does in the drawing. The report lists the definitions kept, the transforms, references to files or URLs (kept as references, never fetched) and ids that do not exist. An element inside `<defs>`, or inside a nested `<svg>`, is refused.

## Check without drawing {#check}

```bash
docsvg template check card.json
docsvg template check card.json --data products.csv
```

The template is checked for bindings to fields that do not exist, rules on the wrong kind of field, unknown element ids in channels, and the visual spec each channel makes from the `example` record. With `--data`, every record is read and filled for every channel as rendering would, without writing files. Over MCP, the `render_template` tool takes the same `template`, `data`, `output`, `channels`, `records`, `formats`, `changed`, `copy` and `check_only`.

## Pitfalls {#pitfalls}

> [!WARNING]
> The layout measures text with fixed character widths, not fonts. A long name can fit the estimate and still run out of its frame when drawn: read `overflow` in the manifest, or look at the PNG, before printing.

> [!WARNING]
> PNG and PDF are pictures of the page at 96 dpi. They are not print-ready: there is no colour management, bleed or preflight. Use the SVG or the PPTX when someone has to edit the result.

> [!WARNING]
> A missing picture does not stop a record: a marked placeholder is drawn and the output is listed with `unresolved_assets`. Use `--strict` in CI so that such an output fails the run.

> [!WARNING]
> Write numbers in the data without thousands separators and with `.` as the decimal mark. `1,980` is refused rather than read as one thousand nine hundred and eighty or as 1.98.

## Related pages {#related}

- [Diagrams from a visual spec](compose.md): the `spec` inside a template, and the compose report.
- [Command line](cli.md): every other `docsvg` command.
- [SVG for AI prompts](ai.md): the MCP server and its tools.
- [Reading conversion reports](reports.md): the reports beside other outputs.
