# Copilot instructions

`document-svg` is a Rust workspace that converts 60+ document, diagram,
CAD/CAM/3D, CAE mesh, chart, geospatial, math, and data formats into
deterministic per-page SVG files, transforms SVG files, and packages SVG pages
back into OOXML, draw.io, HTML viewer, and WebP.
The supported entrypoint is the `docsvg` CLI; `bindings/node` and
`bindings/python` wrap the same Rust core.

Read [AGENTS.md](../AGENTS.md) for the repository map. It is the source of truth
for plugin, skill and extension layout; this file only adds Copilot-specific
notes.

## Build and check

```bash
cargo build --bin docsvg
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
python3 scripts/check-publication.py
```

Run the same checks as `.github/workflows/publication-check.yml` before
proposing a change. The pinned toolchain is Rust 1.93.0.

## Running the converter

```bash
cargo run --bin docsvg -- <input> --output <directory>
cargo run --bin docsvg -- reverse <svg-or-directory> --output <file.pptx|docx|xlsx|html|webp>
cargo run --bin docsvg -- transform <input.svg> --output <output.svg> [options]
```

Conversion writes `page-NNNN.svg` plus `conversion.json`. Always read
`conversion.json` and report every top-level warning and per-page
`warning_count`.

## Accuracy rules

These are correctness requirements, not style preferences.

- A non-empty `warnings` array or a positive `warning_count` means the output is
  **not** a guaranteed visual reproduction. Never describe such a result as
  perfect or lossless.
- Reverse conversion embeds SVG pages as vector images with PNG fallbacks. It
  does **not** reconstruct paragraphs, tables, cells, formulas, charts, comments
  or masters. Never call it a lossless restoration of the original document.
- `--outline-embedded-pdf-text` converts text to outlines. It trades editable
  text for fidelity and can raise font-rights warnings; report them and do not
  claim the text stays editable.
- The converter rejects encrypted PDFs by design. Do not add bypasses.
- The runner refuses non-empty output directories and refuses to overwrite an
  existing OOXML output. Preserve those guards.

## Boundaries

- Do not install the Codex plugin, Claude Code plugin or GitHub CLI extension
  just because the repository was opened. Install only when explicitly asked.
- Do not expose internal PDF/OOXML parser modules as a public interface; the
  `docsvg` CLI and the published bindings are the supported surface.
- Do not commit generated previews, compiled artifacts or sample documents that
  are not already tracked.
- Keep GitHub Actions pinned by commit SHA, matching the existing workflows.
- A new or bumped action SHA must also be added to the repository's Actions allowlist and to
  `.github/allowed-actions.txt`; otherwise GitHub refuses the run at startup. Remove the
  pin it replaces from both as well: the publication check fails on unused entries.

## Documents and SVG for the agent

The [`document-svg` custom agent](agents/document-svg.agent.md) starts
`docsvg mcp`, which offers `convert_document`, `read_pages`, `check_svg`,
`render_svg`, `play_media`, `animate_svg`, `read_motion_video` (an SVG that moves read as a video, read-only; no video is encoded), `layered_asset`, `compose_visual`, `render_template`, `web_page`, `fabricate_profile`, `simtest`, `counterexample`, `firmware_trace`, `kernel_eval`, `spatial_map`, `plan_work`, `validate_action_sketch` (action sketches for robot policies, read-only; no model is run), `library_search` and `capabilities`,
and the annotation tools `index_document`, `validate_annotations`, `resolve_annotations`,
`hit_test`, `draw_annotations` and `reanchor_annotations`, `verify_answer` (a model's grounded answer checked claim by claim against the cited pages and quotes, read-only; supported means the text exists, not that the claim is true), `compare_annotations` (several models' sidecars or grounded answers matched by place into agree, disagree, only_in, unresolved and set apart, read-only; nothing is decided by majority), `evaluate_bindings` for field observations on equipment drawings, `condition_export` and
`condition_composite` for image generation conditions, `read_session` and `validate_session` for annotation sessions, `workspace_render`, `workspace_query` and
`workspace_apply` for a visual workspace measured exactly, and the inspection recipe tools
`validate_recipe` and `plan_recipe` (a dry run; `docsvg recipe apply` applies), and `validate_work_card`
for robot work cards (read-only; nothing is sent to a robot). Without it, the same work is on the CLI:

```bash
cargo run --bin docsvg -- prompt report.pdf --mode text --max-tokens 20000
cargo run --bin docsvg -- check diagram.svg --png diagram.png
```

- Read documents as text with positions first, and add `--mode both` only for
  pages whose layout, colour or drawing matters.
- After writing or editing SVG, run `check`, look at the PNG, and fix what it
  confirms. Findings are estimates from font sizes.
- For SVG that moves or plays sound as code (Qwen-SVG style `<cosine>` and
  `<band>` audio windows), `check` prints a `media:` line and draws the frame
  at `--at SECONDS`, and `prompt` leaves the audio coefficients out unless
  `--keep-audio`. `docsvg media FILE.svg --wav out.wav --frames frames --at 1,3`
  plays it back without running its script.
- For SVG traced from a picture, `check --reference PICTURE --diff DIFF.png`
  scores the drawing; for an edit, `check --before OLD.svg --allow IDS` reports
  changes to other ids. `prompt --mode outline` lists the named parts.

## Using docsvg from your own workflow

```yaml
- uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
  with:
    version: latest
- run: docsvg report.pdf --output preview/report
```

See [docs/GITHUB_INTEGRATION.md](../docs/GITHUB_INTEGRATION.md) for the pull
request preview workflow and the agent integrations, MCP included.
