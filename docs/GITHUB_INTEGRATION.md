# GitHub and agent integration

How to reach `docsvg` from GitHub Actions, GitHub Copilot, the GitHub CLI,
Codex and Claude Code. Everything below lives in this repository; nothing
requires a second repository.

## GitHub Actions

### Install the CLI in a workflow

```yaml
- uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
  with:
    version: latest          # or a released version such as 2.0.0
- run: docsvg report.pdf --output preview/report
```

The action downloads the release archive for the runner's platform from this
repository's releases and verifies it against the release `SHA256SUMS` before
putting `docsvg` on `PATH`. No Rust toolchain is installed. Linux runners get
the statically linked musl build.

Outputs: `docsvg-path` and `version`.

### Preview the documents a pull request changes

Add this to any repository that keeps PDFs or Office files under review:

```yaml
name: Document preview
on:
  pull_request:
    paths: ['**.pdf', '**.pptx', '**.xlsx', '**.docx']
jobs:
  preview:
    uses: ryusui-hiro/document-svg/.github/workflows/document-preview.yml@main
    permissions:
      contents: read
      pull-requests: write
```

Each changed document is converted to SVG pages, the pages are attached to the
run as the `document-svg-preview` artifact, and a table of page counts and
warning counts is written to the job summary and posted as a pull request
comment. The comment step is skipped for pull requests from forks, where the
workflow token is read-only.

Inputs: `docsvg-version`, `max-documents` (default 20) and `comment`.

To build the report inside a workflow you already have, use the action directly:

```yaml
- uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
- uses: ryusui-hiro/document-svg/.github/actions/document-preview@main
  with:
    base: ${{ github.event.pull_request.base.sha }}
    head: ${{ github.event.pull_request.head.sha }}
```

Warnings are reported, not hidden. A non-zero warning count means the SVG pages
are not a guaranteed reproduction of the source document.

## GitHub Copilot

### In this repository

[`.github/copilot-instructions.md`](../.github/copilot-instructions.md) gives
Copilot Chat, Copilot in VS Code and the Copilot coding agent the build
commands, the conversion accuracy rules and the repository boundaries.
[`AGENTS.md`](../AGENTS.md) covers the same ground for Copilot CLI, which reads
that file instead.

[`.github/workflows/copilot-setup-steps.yml`](../.github/workflows/copilot-setup-steps.yml)
preinstalls the Rust, Node and Python toolchains in the coding agent's
environment, so a Copilot session starts with a warm build cache.

### In a repository that only consumes docsvg

Give the coding agent the CLI by adding the setup action to that repository's
`copilot-setup-steps.yml`:

```yaml
jobs:
  copilot-setup-steps:
    runs-on: ubuntu-latest
    steps:
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
```

Copilot can then run `docsvg <input> --output <directory>` while it works.

## GitHub CLI

```bash
./scripts/install-gh-extension.sh
gh docsvg --help
gh docsvg convert report.pdf --output preview/report
gh docsvg reverse preview/report --output rebuilt.pptx
gh docsvg formats vsdx --details
```

The installer makes the CLI available, then registers this checkout as a local
`gh` extension. It does not need `gh auth login`: a rerun recognises the
existing extension from `gh extension install`'s own refusal instead of
calling `gh extension list`, which requires a login.

**`gh extension install ryusui-hiro/document-svg` does not work, and cannot be
made to work from this repository.** The GitHub CLI requires an extension's
repository name to begin with `gh-`, so a one-command remote install would need
a separate `gh-docsvg` repository. The local installer above is the supported
path. If remote installation matters more than keeping one repository, that
separate repository is the only thing on this page that requires one.

Because `gh docsvg` only wraps a local converter and never calls the GitHub API,
`cargo install document-svg --locked` or a release download gives the same
capability without the GitHub CLI.

## Codex and Claude Code

```bash
./scripts/install-codex-plugin.sh    # Codex plugin, then invoke $document-svg
./scripts/install-claude-plugin.sh   # Claude Code plugin
```

Both installers build `docsvg` from the checkout when cargo is available and
otherwise install a checksum-verified release build, so neither requires a Rust
toolchain. Both need Python 3, which every wrapper uses to find the CLI. Run
again, they reuse the marketplace they registered, and they stop with exit 73
when a marketplace named `document-svg` already points to another checkout.

Claude Code users can add the marketplace without cloning:

```
/plugin marketplace add ryusui-hiro/document-svg
/plugin install document-svg@document-svg
```

That installs the plugin but not `docsvg`; `/document-svg:setup` checks for it
and lists the ways to install it.

The plugin provides the `document-svg` skill, eight commands and an MCP server:

| Command | Purpose |
|---|---|
| `/document-svg:convert` | Convert a document, diagram, CAD/3D, mesh, chart, data or raster file to SVG pages; passes `--stencils`, `--embed-drawio-source`, `--raster-tones` and other options through |
| `/document-svg:reverse` | Package SVG pages into PPTX, DOCX, XLSX, PDF, draw.io, CAD/CAM/3D, HTML, PNG, WebP or UI code |
| `/document-svg:transform` | Minify, clean, recolour, make responsive or compress one SVG or a page directory |
| `/document-svg:preview` | Render SVG pages to deterministic PNG previews |
| `/document-svg:formats` | Look up whether a format is supported and how faithfully |
| `/document-svg:library` | Keep conversions in the local library, and find, link, export or remove them |
| `/document-svg:prompt` | Read a document into the conversation as positioned text, and as compact SVG for the pages that need it, within a token budget |
| `/document-svg:check` | Check SVG the agent wrote, draw it as PNG, and fix what the picture confirms |
| `/document-svg:deck` | Write approval slides whose numbers are bound to data, check each page, and produce PPTX and PDF |
| `/document-svg:remarks` | Place a model's remarks from a meeting recording on a deck, for a person to accept or reject |
| `/document-svg:revise` | Apply accepted remarks to a finished deck, only to the elements they are about, with a change record |
| `/document-svg:verify-answer` | Check statements about a document against the cited pages, words and numbers |
| `/document-svg:goal` | Score a change against an improvement goal a person wrote |
| `/document-svg:setup` | Check the docsvg installation and show install options |

`plugins/document-svg/.mcp.json` starts `docsvg mcp` through `run-docsvg.sh`, so the server is resolved like every other wrapper and nothing is installed. It offers tools only (`convert_document`, `read_pages`, `check_svg`, `render_svg`, `play_media`, `fabricate_profile`, `spatial_map`, `library_search`, `capabilities`), the one capability Claude Code, Codex and GitHub Copilot all support, and refuses paths outside its start folder, `--root` and the library, because agents call tools without asking each time.

For GitHub Copilot, [`.github/agents/document-svg.agent.md`](../.github/agents/document-svg.agent.md) is a custom agent that starts the same server from the checkout, and [`.github/copilot-instructions.md`](../.github/copilot-instructions.md) gives the CLI equivalents.

The commands read `$ARGUMENTS` rather than `$1`/`$2`: Claude Code numbers
positional arguments from `$0`, so `$1` is the second argument. Their
`allowed-tools` rules list each script path twice, plain and with a leading
quote, because a plugin loaded from a folder whose path contains a space is run
as `"<path>/script.sh" ...`, which the plain rule does not match.

Codex loads the same skill through
[`.agents/plugins/marketplace.json`](../.agents/plugins/marketplace.json);
slash commands are a Claude Code feature.

The skill's `SKILL.md` stays short because it is loaded whenever the skill is
used. It says which operation fits a request and what each result keeps;
per-format limits come from `docsvg formats QUERY --details`, with
`references/format-limits.md` as the fallback for older builds.

`tests/test_plugin_integration.py` checks the manifests, the skill and command
files, the wrappers (against a stand-in `docsvg`) and the installers (against
stand-in `codex`, `claude`, `gh` and `cargo` commands with a temporary `HOME`).
`claude plugin validate --strict plugins/document-svg` checks the Claude Code
manifest and commands.

### Finding the CLI

Every wrapper resolves `docsvg` through
`plugins/document-svg/skills/document-svg/scripts/ensure-docsvg.sh`, in this
order:

1. `DOCSVG_BIN` (a value that is not an executable file is reported, then skipped)
2. `docsvg` on `PATH`
3. `~/.cargo/bin/docsvg`
4. the release cache (`~/.cache/document-svg/bin`, or `DOCSVG_CACHE_DIR`)
5. a `document-svg` checkout, through `cargo run`

When none of those exist the wrappers exit with code 69 and print the
installation options rather than installing anything. `ensure-docsvg.sh
--install` performs the verified release download on request.

## Why there is no MCP server

An MCP server would expose the same three operations that the skill already
covers, at the cost of keeping tool definitions in every agent's context on
every turn. The skill and the commands cost nothing until they are used. If a
client that cannot load skills needs `docsvg`, `gh docsvg` and the plain CLI
already serve it.
