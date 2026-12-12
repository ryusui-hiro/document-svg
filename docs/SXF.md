# SXF / AP202: inventory first, drawing import next

[Native P21 import #365](https://github.com/ryusui-hiro/document-svg/issues/365) ·
[Dimensions, annotations and SFC #366](https://github.com/ryusui-hiro/document-svg/issues/366) ·
[Why conversion must not fall back to mechanical STEP #361](https://github.com/ryusui-hiro/document-svg/pull/361)

**現在は検査のみです（下記の限定プレビューを含む）。** 図面の用紙・単位・レイヤー割当や文字の有無を調べられますが、可視図形、縮尺、図面の正確さを保証しません。SVG が必要な場合は対応 CAD で PDF か DXF に書き出してください。以下のコマンドはリポジトリのルートで実行してください。

## Try the native reader / 検査の手順 / 检查步骤

For a reviewer asking “what is in this drawing?” No CAD installation, external service, OCF library or additional runtime dependency. From this checkout:

```sh
cargo run --bin docsvg -- inspect-p21 tests/fixtures/ap202-inventory.p21
cargo run --bin docsvg -- inspect-p21 tests/fixtures/ap202-inventory.p21 --json
cargo test --test cli_sxf
```

手元のファイルを調べるには `docsvg inspect-p21 drawing.p21 --json` と指定します。自作例では用紙 `#42` が 210 × 297 mm、レイヤー割り当てが 1 件です。寸法・単位が `null` の場合は推定しないでください。終了コード 0 は検査完了を表し、図面の変換成功ではありません。

在仓库根目录运行以上命令，再将路径换成自己的文件。示例图纸 `#42` 为 210 × 297 mm，有一项图层分配。无法确定的尺寸或单位为 `null`。检查成功不表示已生成 SVG。

The hand-written fixture has sheet `#42` (210 × 297 mm), one layer assignment, one polyline and several unit records. It is not a conformance sample. In an installed build, check `docsvg inspect-p21 --help`. In Rust, pass bounded bytes to `document_svg::cad::sxf::inspect_p21(&bytes)?`. The core uses no filesystem or OS calls. That is not a promise of a JS binding or a tested browser viewer.

- Exit 0 means **inspection only**. Default JSON: `schema`, `rendering: "unsupported"`, `warnings`, `instances`, `components` (sorted type → count), `sheets` (sorted by numeric ID). A complex instance contributes one instance but multiple components. Neither component counts nor `PRESENTATION_LAYER_ASSIGNMENT` counts imply visibility, unique layer names, scale or geometric coverage. Text literals stay opaque by default.
- Each sheet has a string `id`, raw `extent: [x,y]` or `null`, and `unit: "mm" | "m" | null`. Match `PRESENTATION_SIZE` to the sheet ID and referenced `PLANAR_BOX`. Resolve length **only** through that sheet’s 2D representation context, `GLOBAL_UNIT_ASSIGNED_CONTEXT`, and SI length unit. A model unit elsewhere in the file is not evidence. Missing/ambiguous links leave fields unknown and emit a warning. Extent is not a placed or rotated page rectangle.
- A rejected inspection returns nonzero and diagnostics on stderr, not a success JSON. Ordinary `docsvg drawing.p21 --output out --json` still rejects AP202: no new SVG or conversion manifest. No `formats` entry advertising SXF conversion, no 3D wireframe fallback, no claim that AP202 uniquely identifies SXF.
- Scope: ASCII / UTF-8, one `ASSOCIATIVE_DRAUGHTING` schema, one plain `DATA` section, simple and complex assignments. Not a general EXPRESS validator: it checks framing, balanced groups and duplicate IDs, not arbitrary parameter types, all references or authoring correctness. Unknown units and context remain unresolved. No SFC, P2Z/SFZ, SAF, raster links, write-back or electronic-delivery certification.

## Optional source text inspection

**文字列の取り出しは既定でオフです。** 次のコマンドでは、非表示要素や未使用の文字列も含まれる場合があります。画面上の文字、読み順、OCR 結果ではありません。実ファイルの出力を不用意に共有したり CI ログに残したりしないでください。

```sh
cargo run --bin docsvg -- inspect-p21 tests/fixtures/ap202-text.p21 --text --json
```

Use both flags deliberately. Text can include **hidden and unused records**. Do not route the output to shared logs. This local operation does not open referenced resources, create a drawing or invoke OCR. It cannot be combined with the geometry diagnostic. The default inventory never includes the literal values.

- Rust: `let report = document_svg::cad::sxf::inspect_text(&bytes)?;`. The report adds `inspection: "source_text_literals"`, `decoded_count`, `unresolved_count` and `literals` to the existing inventory. Each entry has a string ID, kind, text and issue. Only the second attribute of a simple `TEXT_LITERAL` or `TEXT_LITERAL_WITH_EXTENT` is selected. Order is file order, not reading order. A decoded empty string differs from `null`.
- The synthetic example returns five strings, including an escaped apostrophe, Japanese `東京`, a literal backslash and a record referenced by invisibility. [ISO 10303-21 §6.4.3](https://www.steptools.com/stds/step/IS_final_p21e3.html) defines string directives. This reader handles ordinary UTF-8, doubled apostrophes and reverse solidi, `\X\` hex, and `\X2\` / `\X4\` scalar groups ending in `\X0\`. No guessed legacy code page. Unknown directives, bad hex, invalid Unicode scalars and unsupported literal forms return `text: null` with a reason and count as unresolved. No partial decoded fragments.
- Record limit: 16,384 literal instances. A selected token including quotes is at most 32,769 bytes; at most 4 MiB of selected source tokens in total. Budget or structural errors fail before printing a success report. A well-framed inspection can have unresolved entries; always check the count. Decodability is not evidence of placement, glyph fidelity or visible content.

## Optional diagnostic: direct sheet polylines only

**限定ポリライン検査プレビューです。正式な図面ではありません。** 用紙が直接参照する 2D ポリラインだけを、専用ファイルに出力します。公的サンプル 4 件を含む対象外の図面は拒否します。通常の SVG 変換には影響しません。

```sh
cargo run --bin docsvg -- inspect-p21 tests/fixtures/ap202-direct.p21 --polyline-preview out/check --json
cargo run --bin docsvg -- check out/check/p21-limited-polyline-inspection.svg --png out/check/inspection.png
```

This is an opt-in geometry diagnostic for a deliberately narrow synthetic case, **not** an SXF drawing preview. Use a fresh folder. It never replaces an existing file, never writes `page-0001.svg` or `conversion.json`, and does not change ordinary conversion. CLI JSON identifies `inspection: "limited_sheet_polylines"`, `rendering: "unsupported"`, a diagnostic filename, warnings, the sheet, source transform and component counts. The SVG has a title and description and a fixed vector warning below the sheet, outside the paper area, readable even on systems without fonts. Do not use the larger SVG canvas as a physical sheet size.

- Rust: `let (inventory, page) = document_svg::cad::sxf::inspect_polylines(&bytes)?;` The inventory describes the input; the marked `ir::Page` is a separate diagnostic. `SourceMeta` carries polyline IDs. No other renderer is involved.
- Only one unambiguous sheet, its paper box and direct 2D polylines. Require an explicit nonzero axis aligned with a coordinate axis, a resolvable length unit, distinct vertices, no off-sheet vertices, and no unreferenced polyline. Allow at most 4,096 polylines and 100,000 vertex references. Unsupported components, including invisibility, styles, callouts, mapped views, text and curves, stop inspection before output. Layer assignment records are counted, not styled or interpreted. Run without the flag to inventory such files.
- [OCF's coordinate-system discussion](https://ocf.or.jp/pdf/referencebook/2017/reference_book_03_20170613.pdf#page=9) distinguishes lower-left, millimetre paper coordinates from subfigure coordinates. This test uses a translated paper origin (5, 10) mm on a 254 × 127 mm sheet. Subtract the origin, apply inverse placement, multiply by 72 / 25.4 and flip y once. In the 720 × 360 pt paper area, endpoints become (36, 288) and (144, 216) pt. A rotated control and a generic AP202 SI metre control produce the same path; metres are **not** an SXF profile claim. Synthetic geometry checks do not establish conformance or reproduce a real delivery drawing.

## Implementation gates

| Gate | Code boundary and acceptance test |
|---|---|
| 0. Inventory (implemented) | `cad::sxf` lexes one record at a time, skipping comments and preserving quoted literals. Index IDs and selected metadata; resolve forward links after scanning. Maintain STEP AP203/214/242 and IFC routing. Repeat inspection for identical JSON, check missing units, duplicate sizes, complex SI records, misleading quoted text, malformed framing and normal conversion rejection. |
| 1. Placed sheet geometry (#365) | Separate record framing from typed references as the graph grows. Resolve sheet → representation membership → styled occurrence → bounded geometry, not every point in DATA. Use an asymmetric rectangle and a line crossing the origin. Reject dangling links, zero-length axes, non-finite values, cycles and ambiguous units. Verify paper extent and both endpoints, including a non-zero placement, not just the presence of an SVG. |
| 2. Views, styles and layers (#365) | Build a shared feature layer with source IDs, model and paper units, explicit per-view scale, inverse placement and clipping. Resolve subfigure maps, nested rotation/reflection and layer usage/invisibility before painting. Normalize once: model → paper → points (mm × 72 / 25.4) → SVG y-down. A 90° view, two scales, hidden layer and repeated symbol must preserve order and placement. Distinguish helpers from visible geometry. |
| 3. Coverage and IR (#365) | Resolve polyline, line/circle trims (sense and wrap), arcs, line type/weight, then text placement and Part 21 encoded Japanese. Emit existing `ir::Page` / `Node` / `SourceMeta` and use the ordinary SVG renderer. Check paths, text, provenance, bounds, page count and manifest side by side. Require labels and protected dimensions to be readable before treating a drawing as useful. |
| 4. Reporting and release gate (#365) | Track exact/approximate/omitted features by sheet, type, count and bounded source-ID examples. A missing sheet, unresolved physical units or no drawable feature is a hard failure before publishing any page. Require explicit opt-in for partial results, warnings in both page and manifest and distinct partial/complete states in all exposed APIs. Verify CLI, library, Wasm and applicable bindings before advertising support. |
| 5. Dimensions and alternate encoding (#366) | Check displayed vs extracted dimensions, units, upper/lower tolerance, leader, rotation, symbols and Japanese reading order against known references. Then add a separate SFC reader into the same feature layer. Compare paired P21/SFC synthetic cases for geometry, text and omissions; do not route SFC through STEP. |

## Resource and evidence budget

Inspection accepts at most 64 MiB, 500,000 instances, 65,536 tokens per statement, nesting 64, 2,048 distinct component names (up to 96 ASCII bytes each), 4,096 sheets. Resolution supports up to 16 units per context. It scans input in memory, retains the current token list plus selected indexes, and does not recursively expand references or load external sources. For rendering, bound graph traversal, total expanded occurrences, paths, glyphs and output bytes independently. Measure peak RSS, wall time and output bytes separately on release builds; exercise multi-view reuse rather than assuming file length bounds expansion.

1. Use [MLIT design-delivery guidance](https://www.mlit.go.jp/gobuild/content/001990176.pdf#page=15) for workflow context, [NILIM's P21/SFC distinction](https://www.nilim.go.jp/lab/bcg/siryou/tnn/tnn0403pdf/ks0403009.pdf#page=2) for the two readers, and [OCF’s specification and test references](https://www.ocf.or.jp/kentei/gaiyou) for the applicable profile/version before adding features. These are not a certification of this software.
2. Locally extract P21 from [MLIT example drawings](https://www.cals-ed.go.jp/cri_ex_drawing/) D0PL001Z, D0SS003Z, D1SW002Z and D2VP001Z. Run inspection twice; independently check the declared sheet, size, context and length links. Check normal conversion rejects each in a fresh directory. Keep originals and derived drawings out of Git and CI.
3. In the initial local check, all four declared one 841 × 594 mm sheet; layer assignments were 15, 16, 13 and 15 respectively. D1SW002Z had only 8 POLYLINE records versus 1,217 TRIMMED_CURVE and 730 TEXT_LITERAL_WITH_EXTENT records. These **source** counts explain why a few rendered lines cannot establish visual coverage. No independent visual match is claimed. Future comparison needs a documented viewer/version, page crop, scale and font setup, per-feature geometric and text checks, and a list of unverified regions.
