# Codex / Claude Code installation

Both integrations ship in this repository and run the local `docsvg` CLI. They need Python 3 (the wrappers find `docsvg` with a Python script) and the host CLI. PNG previews also need `rsvg-convert` (librsvg). Rust is optional: without cargo the installers download a checksum-verified release build.

Run from a trusted repository checkout:

| Host | Install | Activate |
|---|---|---|
| Codex | `./scripts/install-codex-plugin.sh` | Start a new task, then invoke `$document-svg` |
| Claude Code | `./scripts/install-claude-plugin.sh` | Restart Claude Code |

Claude Code can also add the plugin without a checkout, with `/plugin marketplace add ryusui-hiro/document-svg` and `/plugin install document-svg@document-svg`. That installs the plugin but not `docsvg`: run `/document-svg:setup` to check for the CLI and choose how to install it.

## Using it

Ask in plain words; the skill picks the operation:

```text
Use document-svg to preview report.docx as SVG pages and report conversion warnings.
Convert network.drawio to SVG with the stencil library in shapes/, and keep it editable in draw.io.
document-svgを使ってslides.pptxをSVGプレビューにして、警告も確認して。
使用document-svg将report.pdf转换为逐页SVG预览，并检查转换警告。
```

Claude Code also has commands. Arguments are separated by spaces; quote a path that contains one.

| Command | What it does |
|---|---|
| `/document-svg:convert INPUT [OUTPUT_DIR] [options]` | File to `page-NNNN.svg` plus `conversion.json`, and a report of every warning. Options such as `--stencils lib.xml`, `--embed-drawio-source` and `--raster-tones 4` are passed through. |
| `/document-svg:preview SVG_OR_DIR [PREVIEW_DIR] [WIDTH]` | PNG previews to view inline |
| `/document-svg:transform SVG_OR_DIR [OUTPUT] [options]` | Minify, clean, recolour, make responsive or compress one file or a whole page directory |
| `/document-svg:reverse SVG_OR_DIR OUTPUT.ext` | Package pages into PPTX, DOCX, XLSX, PDF, draw.io, CAD, HTML, PNG, WebP and more |
| `/document-svg:formats QUERY` | Whether a format is supported, and how faithfully |
| `/document-svg:library add FILE`, `list`, `find FILE`, `path ID` | Keep conversions in a local library, find them again and link their pages; the same file is not converted twice |
| `/document-svg:prompt FILE [--pages P] [--mode text\|both] [--max-tokens N]` | Read a document into the conversation as text with positions, adding the drawing only for pages that need it |
| `/document-svg:check SVG [--png PREVIEW.png]` | Check SVG you or a model wrote, look at it drawn as PNG, and fix what is wrong |
| `/document-svg:deck DECK DATA [OUTPUT_DIR]` | Write approval slides whose numbers are bound to data, check each page, and produce PPTX and PDF |
| `/document-svg:remarks REMARKS FRAMES DECK_FILE` | Place a model's remarks from a meeting recording on the pages of a deck, for a person to accept or reject |
| `/document-svg:revise ANNOTATIONS DECK DATA FINISHED_DIR [NEW_DIR]` | Apply the accepted remarks to a finished deck, only to the elements they are about, with a change record |
| `/document-svg:verify-answer ANSWER DOCUMENT` | Check statements about a document against the cited pages, words and numbers |
| `/document-svg:goal GOAL [BASELINE]` | Score a change to conversion fidelity or a kernel against a goal a person wrote |
| `/document-svg:setup` | Check for `docsvg` and show the ways to install it |

The Claude Code plugin also starts `docsvg mcp`, an MCP server with the tools `convert_document`, `read_pages`, `check_svg`, `render_svg`, `play_media`, `fabricate_profile`, `spatial_map`, `library_search` and `capabilities`. It needs docsvg 2.2 or later and uses only the folder Claude Code runs in and the library. For Codex, run `codex mcp add docsvg -- docsvg mcp` to get the same tools; GitHub Copilot setups are in [Installation](guide/en/installation.md#mcp).

## What the results keep

- Conversion warnings are part of the result. A draw.io or Visio library shape (AWS, Azure, Cisco and so on) is a labelled placeholder rectangle unless you pass that library's stencil file with `--stencils`; the repository bundles none.
- `reverse` to PPTX, DOCX or XLSX embeds each page as a picture. Text, tables, cells, formulas and charts are not rebuilt. PDF output is one raster image per page. Only `.drawio` brings back editable shapes, and only for SVG converted with `--embed-drawio-source` or exported from draw.io with its diagram.
- New cloud or business architecture diagrams are drawn with the Python tools in `authoring/`, which need the repository checkout; see [Cloud architecture](CLOUD_ARCHITECTURE.md) and [Business architecture](BUSINESS_ARCHITECTURE.md).

## Troubleshooting

- **Exit code 69, "docsvg is unavailable".** No CLI was found. `/document-svg:setup` (Claude Code) or the printed options list the choices; nothing is installed until you pick one.
- **"marketplace 'document-svg' already points to ..." (exit 73).** The marketplace was added from another checkout. Remove it (`codex plugin marketplace remove document-svg` or `claude plugin marketplace remove document-svg`) and run the installer again.
- **A command keeps asking for permission to run its script.** Update to this version: earlier commands did not allow the quoted script path Claude Code uses when the plugin folder's path contains a space.

Installation is a user action; opening the repository does not trigger it.
