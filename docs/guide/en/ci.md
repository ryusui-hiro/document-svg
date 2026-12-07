# CI and GitHub Actions

Documents in a repository are hard to review: a pull request that changes `pricing.pptx` shows only "binary file changed". document-svg turns such changes into pages a reviewer can look at, and gives any CI job a `docsvg` command it can trust. This guide covers both.

## Install docsvg in a workflow {#setup}

The `setup-docsvg` action downloads a release build, checks its checksum and puts `docsvg` on `PATH`. No Rust toolchain is needed.

```yaml
jobs:
  previews:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
        with:
          version: latest        # or a release such as 2.1.0
      - run: docsvg docs/handbook.pdf --output previews/handbook
      - uses: actions/upload-artifact@v4
        with:
          name: previews
          path: previews
```

| Input | Default | Meaning |
|---|---|---|
| `version` | `latest` | Release to install. Pin it (for example `2.1.0`) when output must not change unnoticed. |
| `destination` | `$RUNNER_TEMP/docsvg-bin` | Folder for the executable. |
| `token` | `github.token` | Token for the release download. |

The action's outputs are `docsvg-path` and `version`.

> For a workflow you depend on, pin the action to a commit instead of `@main`, as with any third-party action.

## Preview the documents a pull request changes {#preview}

The reusable `document-preview` workflow finds the PDF, PowerPoint, Excel, Word and draw.io files a pull request changed, converts each one and posts a summary comment, with the pages attached as an artifact:

```yaml
# .github/workflows/document-preview.yml in your repository
name: Document preview
on:
  pull_request:
    paths: ['**.pdf', '**.pptx', '**.xlsx', '**.docx', '**.drawio']

jobs:
  preview:
    uses: ryusui-hiro/document-svg/.github/workflows/document-preview.yml@main
    permissions:
      contents: read
      pull-requests: write
    with:
      max-documents: 20
      comment: true
```

| Input | Default | Meaning |
|---|---|---|
| `docsvg-version` | `latest` | Release to install. |
| `max-documents` | `20` | Most changed documents converted in one run. |
| `comment` | `true` | Post the report as a pull request comment. |

To build your own step instead, use the `document-preview` action after `setup-docsvg`. Its inputs are `base` (required: the base revision), `head` (default `HEAD`), `output` (default `document-svg-preview`), `summary` (default `preview-report.md`) and `max-documents`; its outputs are `report` and `document-count`.

## Keep diagrams in sync with their sources {#sync}

When a repository keeps diagrams as code (Mermaid, Graphviz DOT, D2, PlantUML, draw.io), CI can redraw the SVGs and fail when someone forgot to:

```yaml
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
      - name: Redraw diagrams
        run: |
          for f in docs/diagrams/*.{mmd,dot,d2,drawio}; do
            [ -e "$f" ] || continue
            name=$(basename "${f%.*}")
            rm -rf "/tmp/$name"
            docsvg "$f" --output "/tmp/$name" --no-metadata
            cp "/tmp/$name/page-0001.svg" "docs/diagrams/$name.svg"
          done
      - name: Fail if a diagram is out of date
        run: git diff --exit-code -- docs/diagrams
```

`--no-metadata` keeps the source path and converter version out of the SVG, so the output only changes when the drawing does.

## Fail a build on approximations {#gate}

`conversion.json` says what could not be drawn exactly. A job can stop when a document needs a person to check it:

```bash
docsvg release-notes.docx --output out/notes
jq -e '[.warnings[], .pages[].warnings[]] | length == 0' out/notes/conversion.json \
  || { echo "::warning::release-notes.docx has approximated content"; exit 1; }
```

## GitHub Copilot coding agent {#copilot}

Copilot's coding agent prepares its environment with a `copilot-setup-steps.yml` workflow. Add the setup action there, so the agent can run `docsvg` while it works:

```yaml
# .github/workflows/copilot-setup-steps.yml
name: Copilot setup steps
on: workflow_dispatch
jobs:
  copilot-setup-steps:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
```

## Other CI systems {#other}

Anywhere a shell runs, download the release for the runner, check `SHA256SUMS` and unpack it, as in [Installation](installation.md#cli-release). In a Python or Node.js pipeline, `pip install document-svg` or `npm install document-svg` is enough: both include the converter and need no network at run time.
