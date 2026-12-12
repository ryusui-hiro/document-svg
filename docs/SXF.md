# SXF / AP202: inventory and checked drawing import

[Native P21 import #365](https://github.com/ryusui-hiro/document-svg/issues/365) ·
[Dimensions, annotations and SFC #366](https://github.com/ryusui-hiro/document-svg/issues/366) ·
[Why conversion must not fall back to mechanical STEP #361](https://github.com/ryusui-hiro/document-svg/pull/361)

**検査と、確認済み範囲の図面変換ができます。** `docsvg inspect-p21` は描かずに用紙・単位・要素数を調べます。通常の変換（`docsvg drawing.p21 --output out`）は、用紙寸法・用紙単位・描ける要素を解決できた SXF (P21) 図面だけを用紙寸法の SVG にし、範囲外の要素を `conversion.json` に種類・件数・用紙ごとに記録します。`inspect-p21 --polyline-preview` は用紙直下のポリラインだけを警告付きで描く限定的な検査用出力で、通常の変換とは別物です。部分図は2次元の配置と正の均一縮尺に対応します。国交省の公開例4件で用紙・配置・一部の線の座標を照合しましたが、4件とも部分変換（`partial: true`）です。元のCAD表示との一致は未確認です。SXF 準拠・OCF 認証・電子納品の適合を示すものではありません。以下のコマンドはリポジトリのルートで実行してください。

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
- A rejected inspection returns nonzero and diagnostics on stderr, not a success JSON. Inspection never draws: `rendering` stays `"unsupported"` even for a file that ordinary conversion draws (below). No 3D wireframe fallback, no claim that AP202 uniquely identifies SXF.
- Scope: ASCII / UTF-8, one `ASSOCIATIVE_DRAUGHTING` schema, one plain `DATA` section, simple and complex assignments. Not a general EXPRESS validator: it checks framing, balanced groups and duplicate IDs, not arbitrary parameter types, all references or authoring correctness. Unknown units and context remain unresolved. No SFC, P2Z/SFZ, SAF, raster links, write-back or electronic-delivery certification.

## Drawing a sheet (#365)

```sh
cargo run --bin docsvg -- tests/fixtures/sxf/sheet_views.p21 --output out --json
cargo run --bin docsvg -- tests/fixtures/sxf/subfigure.p21 --output out-detail --json
cargo run --bin docsvg -- tests/fixtures/sxf/partial.p21 --output out-partial --json
```

A Part 21 file whose header names `ASSOCIATIVE_DRAUGHTING` in `FILE_SCHEMA` (read as in #361: comments and quoted lookalikes do not count) is routed to `src/cad/sxf/` whatever its extension (`.p21`, `.stp`, `.step`, or content sniffing). Mechanical STEP (AP203/AP214/AP242), IFC and other Part 21 files keep their readers; `src/cad/step` still refuses the schema if anything reaches it.

| Module | Role |
|---|---|
| `part21.rs` | Lossless reader for the whole exchange structure: header records, simple and complex (external mapping) instances, typed parameters, enumerations, lists, raw string bytes. Malformed syntax or a duplicate id is an error. The mechanical STEP reader is not reused: it reads line by line and drops strings and records. |
| `strings.rs` | Part 21 string escapes: `\X2\…\X0\` (UTF-16, surrogate pairs joined), `\X4\…\X0\`, `\X\HH`, `\S\c` in the alphabet `\PA\`…`\PI\` (ISO 8859-1 to -9), `\\`. Raw octets above 127 are not Part 21: they are read as UTF-8 or Shift_JIS (lead/trail pairs, so a `0x5C` trail byte is not an escape) only when they decode cleanly, and always reported; otherwise U+FFFD. Unknown escapes are kept as written and reported. |
| `drawing.rs` | Sheet → view → styled item → geometry resolution into `ir::Page` / `Node` / `SourceMeta`, and the per-sheet report. |
| `geometry.rs` | 2D affine maps. |
| `inspect.rs` | `inspect_p21`, the inventory (gate 0), with its own statement lexer. |
| `preview.rs` | `inspect_polylines`, the opt-in `--polyline-preview` diagnostic below: a visitor on `inspect.rs`'s statements. |
| `text.rs` | `inspect_text`, the opt-in `--text --json` listing of source literals below: a visitor on `inspect.rs`'s statements with its own strict decoder. |

Opt-in inspections that read records or literals (#376, #377) belong in this module. New ones should reuse `part21::parse` for records and `strings::decode` for literals rather than a third lexer or decoder. The polyline diagnostic (#376) and the text listing (#377) were written against the inventory's statement lexer and keep it: the diagnostic reads no literals and rejects every record outside its short list before writing anything, and rewiring it would not change what it accepts. The text listing keeps its own decoder because its contract is stricter than `strings::decode` and reuse would change its output: it reports `\S\` and `\P…\` directives as `unsupported_directive` where the drawing reader decodes them through ISO 8859, reads `\X2\` groups as Unicode scalars (a surrogate is `invalid_code_point`) where the drawing reader joins UTF-16 surrogate pairs. Raw UTF-8 is accepted by both (the drawing reader adds a warning, since Part 21 strings are ASCII); a file with raw Shift_JIS bytes is rejected by the inventory lexer, and so by `--text`, while the drawing reader decodes it with a warning. So the same literal can be `null` in `--text` and drawn, with a warning in `conversion.json`, by conversion. `decode` returns the text and a list of problems; a strict caller that must not show partial text treats a non-empty list as "unresolved" and reports `null` with the reason. Those inspections stay separate commands: they never write `page-NNNN.svg` or `conversion.json`, and ordinary conversion never depends on them.

**Sheet.** `DRAWING_SHEET_REVISION` or `PRESENTATION_AREA` given a `PLANAR_BOX` by `PRESENTATION_SIZE`; the paper unit is the length unit of the sheet's own context (`GLOBAL_UNIT_ASSIGNED_CONTEXT`, SI with any prefix, or `CONVERSION_BASED_UNIT` through `*_MEASURE_WITH_UNIT`). The page is the box in millimetres × 72 / 25.4. A drawing number comes from `DRAWING_SHEET_REVISION_USAGE` → `DRAWING_REVISION` → `DRAWING_DEFINITION` when present.

**Views.** A `MAPPED_ITEM` on the sheet whose `REPRESENTATION_MAP` maps a `DRAUGHTING_MODEL`, `PRESENTATION_VIEW` (or another representation) with its own context and length unit (the drawing unit). The target is an `AXIS2_PLACEMENT_2D` or a `CARTESIAN_TRANSFORMATION_OPERATOR_2D` (last four attributes: axis1, axis2 — only its side, for mirroring — local origin, scale; scale must be positive). Model → paper is `target · scale(model unit / parent unit) · origin⁻¹`, composed with the sheet box placement and paper unit into one matrix per view, then the fixed paper (y up) → page (y down) map; every point goes through it once. A non-uniform or sheared result is not drawn. Nested mapped items are followed to depth 16; a representation that maps itself is cut off as a reference cycle.

**Subfigures / 部分図 ([#382](https://github.com/ryusui-hiro/document-svg/issues/382)).** Follow an `ANNOTATION_SUBFIGURE_OCCURRENCE` through its styled item to an `ANNOTATION_SYMBOL`, then a `SYMBOL_REPRESENTATION_MAP` with its origin in a `DRAUGHTING_SUBFIGURE_REPRESENTATION`. Both simple and complex occurrences are covered. The [symbol target](https://ap238.org/SMRL_v8_final/data/resource_docs/visual_presentation/sys/5_schema.htm) must supply an `AXIS2_PLACEMENT_2D` and equal positive x/y ratios. It scales the local axes, not the target translation. A parent mapping can reflect geometry; mirrored text stays readable with a warning. Negative or unequal ratios are not treated as mirrors or circles stretched into ellipses. Unsupported targets, missing references, ambiguous units and cycles leave a partial sheet when other items are drawable. A cycle is cut where a representation would be placed inside itself, through any chain of occurrences, before its items are drawn a second time. A sheet whose only body is a subfigure that cannot be placed has nothing drawable: it is an error and nothing is written.

The synthetic `subfigure.p21` places the same 1 m segment twice: from (10,20) to (60,20) mm at 1:20, then from (150,30) to (150,55) mm at 1:40. In `source_report.views`, `id` identifies the reused definition, `mapped_item` the symbol and `subfigure_occurrence` the placement. Nested geometry counts toward the outer view. A view with zero `elements` is **not** evidence of a drawn body. Check `partial`, `unsupported` and `subfigure_issues` (first 50 distinct messages, with occurrence and definition IDs where available). Generic symbols and dimension callouts are not expanded.

**Items.** `ANNOTATION_CURVE_OCCURRENCE`, `ANNOTATION_TEXT_OCCURRENCE`, `ANNOTATION_OCCURRENCE`, `DRAUGHTING_ANNOTATION_OCCURRENCE`, `STYLED_ITEM`, `OVER_RIDING_STYLED_ITEM` (simple or complex) with:

- `POLYLINE`; `TRIMMED_CURVE` of a `LINE` or `CIRCLE`, trimmed by `CARTESIAN_POINT` or `PARAMETER_VALUE` (circle parameters in the context's plane angle unit; without one the item is unresolved), honouring sense agreement; `CIRCLE`; `COMPOSITE_CURVE` of those.
- `CURVE_STYLE`: `COLOUR_RGB` or the eight pre-defined colours (`white` is drawn black on the white sheet), width in paper units (not scaled by the view), pre-defined curve fonts as fixed dash lengths (an approximation, reported), `CURVE_STYLE_FONT` patterns.
- `TEXT_LITERAL` and its `_WITH_EXTENT`/`_WITH_DELINEATION`/… subtypes, `COMPOSITE_TEXT`: placement direction × view rotation, `BOX_HEIGHT` (or the extent's height) × view scale, alignment (`baseline`/`bottom`, `centre`, `top` × `left`, `centre`, `right`), colour from `TEXT_STYLE_FOR_DEFINED_FONT`. Fonts are substitutes (reported); slant, box rotation and paths other than `.RIGHT.` are reported.
- Layers from `PRESENTATION_LAYER_ASSIGNMENT` become groups (`data-semantic-role="cad:layer:NAME"`) in sheet and view groups (`sxf:sheet`, `sxf:view`, with the view's scale, rotation and origin in `aria-label`); `INVISIBILITY` of a layer or item hides it and is counted.

**Report.** Each page entry in `conversion.json` has `source_report` (`kind: "sxf-sheet"`): `verified_scope`, `partial`, `sheet` (id, name, revision, drawing and sheet number, paper unit, size in mm), `views` (scale, `scale_ratio`, `paper_per_model`, rotation, `origin_mm`, model unit, mirrored), `layers`, `drawn` counts, `hidden_elements`, `texts` (paper mm, rotation, height; first 1,000), `unsupported` (`entity`, `count`, `sheet`), `unresolved_references`, `limits_reached`, `notes`. Anything unsupported, unresolved or cut off by a limit makes the sheet partial: the report, a page warning and the SVG `<title>` say so. Dimensions and callouts, other symbols, fill areas, ellipses, splines, 3D points, camera images and everything else are counted, never guessed (#366 for dimensions).

**Failure.** Malformed Part 21, no sheet with a size, no resolvable paper unit, or no drawable item on any sheet is an error naming the reason; nothing is written. A sheet that cannot be drawn beside one that can is skipped with a document warning.

**Bounds.** 128 MiB input, 500,000 instances, 8,000,000 parameters, list nesting 32, 1 MiB per string, reference depth 16, 200,000 drawn elements, 2,000,000 points, 100,000 mapped-item placements. Header routing reads at most 256 KiB.

## Dimension and leader source links / 寸法・引出線の参照 (#366)

**参照の診断だけです。** 寸法・引出線の文字を単独で描くと、どの線の値かを誤解するおそれがあります。通常変換では、図面に描いた文字と、未対応の寸法・引出線が参照する文字を分けます。後者はIDだけを記録し、値・単位・公差や表示位置を推測しません。

A [draughting callout](https://ap238.org/SMRL_v8_final/data/resource_docs/draughting/sys/5_schema.htm) can refer to an annotation text occurrence also used by a second callout. To review these links without drawing a detached dimension label:

1. Convert normally and inspect the optional `pages[].source_report.callout_text_references` in `conversion.json`. Its `references` rows are grouped by **placement and text occurrence**, not by literal, label value or definition. `placement` lists enclosing occurrence/mapped-item IDs from outer to inner (`[]` on paper); `callouts` preserves source references and their entity types. A structured dimension and a linear dimension referencing the same occurrence produce one row with two owners. Reusing the same subfigure produces another row.
2. Only if the source text is needed, run `docsvg inspect-p21 FILE --text --json` on **the same file** and match each row's `literal` to `literals[].id`. Treat `null` or a missing ID as unresolved; never recover a measurement from geometry or assume that a label is visible. Keep the text listing private.
3. Do **not** add these rows to `drawn.texts`. A callout remains unsupported and the page partial; a link is not a rendered value or a guarantee that an occurrence is absent from other drawing paths.

Scope: direct `DRAUGHTING_CALLOUT` contents (including complex instances and styled wrappers), through `ANNOTATION_TEXT_OCCURRENCE` to `TEXT_LITERAL` or `TEXT_LITERAL_WITH_EXTENT`. Known invisible links, missing targets, indirect contents and unsupported forms are skipped. A missing section does not prove the absence of dimensions. Per file, inspect at most 50,000 member slots and retain at most 1,000 links; affected sections have `truncated: true`. The diagnostic does not consume the geometry budget. Run `cargo test --test cli_sxf sxf_callout` for the hand-written controls.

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

This is an opt-in geometry diagnostic for a deliberately narrow synthetic case, **not** an SXF drawing preview. Use a fresh folder. It never replaces an existing file, never writes `page-0001.svg` or `conversion.json`, and does not change ordinary conversion. Ordinary conversion of the same fixture is the drawing reader above; `tests/cli_sxf.rs` checks that it puts the polyline on the same points, (36, 288) to (144, 216) pt, in its own `page-0001.svg` without the diagnostic's label. CLI JSON identifies `inspection: "limited_sheet_polylines"`, `rendering: "unsupported"`, a diagnostic filename, warnings, the sheet, source transform and component counts. The SVG has a title and description and a fixed vector warning below the sheet, outside the paper area, readable even on systems without fonts. Do not use the larger SVG canvas as a physical sheet size.

- Rust: `let (inventory, page) = document_svg::cad::sxf::inspect_polylines(&bytes)?;` The inventory describes the input; the marked `ir::Page` is a separate diagnostic. `SourceMeta` carries polyline IDs. No other renderer is involved.
- Only one unambiguous sheet, its paper box and direct 2D polylines. Require an explicit nonzero axis aligned with a coordinate axis, a resolvable length unit, distinct vertices, no off-sheet vertices, and no unreferenced polyline. Allow at most 4,096 polylines and 100,000 vertex references. Unsupported components, including invisibility, styles, callouts, mapped views, text and curves, stop inspection before output. Layer assignment records are counted, not styled or interpreted. Run without the flag to inventory such files.
- [OCF's coordinate-system discussion](https://ocf.or.jp/pdf/referencebook/2017/reference_book_03_20170613.pdf#page=9) distinguishes lower-left, millimetre paper coordinates from subfigure coordinates. This test uses a translated paper origin (5, 10) mm on a 254 × 127 mm sheet. Subtract the origin, apply inverse placement, multiply by 72 / 25.4 and flip y once. In the 720 × 360 pt paper area, endpoints become (36, 288) and (144, 216) pt. A rotated control and a generic AP202 SI metre control produce the same path; metres are **not** an SXF profile claim. Synthetic geometry checks do not establish conformance or reproduce a real delivery drawing.

## Implementation gates

| Gate | Code boundary and acceptance test |
|---|---|
| 0. Inventory (implemented) | `cad::sxf` lexes one record at a time, skipping comments and preserving quoted literals. Index IDs and selected metadata; resolve forward links after scanning. Maintain STEP AP203/214/242 and IFC routing. Repeat inspection for identical JSON, check missing units, duplicate sizes, complex SI records, misleading quoted text, malformed framing, and that ordinary conversion rejects a sheet with nothing drawable. |
| 1. Placed sheet geometry (#365, implemented for the fixtures) | Separate record framing from typed references as the graph grows. Resolve sheet → representation membership → styled occurrence → bounded geometry, not every point in DATA. Use an asymmetric rectangle and a line crossing the origin. Reject dangling links, zero-length axes, non-finite values, cycles and ambiguous units. Verify paper extent and both endpoints, including a non-zero placement, not just the presence of an SVG. |
| 2. Views, styles and layers (#365, implemented for the fixtures; uniform subfigure reuse in #382, not clipping or general symbols) | Build a shared feature layer with source IDs, model and paper units, explicit per-view scale, inverse placement and clipping. Resolve subfigure maps, nested rotation/reflection and layer usage/invisibility before painting. Normalize once: model → paper → points (mm × 72 / 25.4) → SVG y-down. A 90° view, two scales, hidden layer and repeated symbol must preserve order and placement. Distinguish helpers from visible geometry. |
| 3. Coverage and IR (#365, implemented for the fixtures) | Resolve polyline, line/circle trims (sense and wrap), arcs, line type/weight, then text placement and Part 21 encoded Japanese. Emit existing `ir::Page` / `Node` / `SourceMeta` and use the ordinary SVG renderer. Check paths, text, provenance, bounds, page count and manifest side by side. Require labels and protected dimensions to be readable before treating a drawing as useful. |
| 4. Reporting and release gate (#365, CLI and library; partial results are returned with warnings rather than behind an opt-in; Wasm and bindings not checked, `convert_bytes` does not read Part 21) | Track exact/approximate/omitted features by sheet, type, count and bounded source-ID examples. A missing sheet, unresolved physical units or no drawable feature is a hard failure before publishing any page. Require explicit opt-in for partial results, warnings in both page and manifest and distinct partial/complete states in all exposed APIs. Verify CLI, library, Wasm and applicable bindings before advertising support. |
| 5. Dimensions and alternate encoding (#366) | Check displayed vs extracted dimensions, units, upper/lower tolerance, leader, rotation, symbols and Japanese reading order against known references. Then add a separate SFC reader into the same feature layer. Compare paired P21/SFC synthetic cases for geometry, text and omissions; do not route SFC through STEP. |

## Resource and evidence budget

Inspection accepts at most 64 MiB, 500,000 instances, 65,536 tokens per statement, nesting 64, 2,048 distinct component names (up to 96 ASCII bytes each), 4,096 sheets. Resolution supports up to 16 units per context. It scans input in memory, retains the current token list plus selected indexes, and does not recursively expand references or load external sources. For rendering, bound graph traversal, total expanded occurrences, paths, glyphs and output bytes independently. Measure peak RSS, wall time and output bytes separately on release builds; exercise multi-view reuse rather than assuming file length bounds expansion.

1. Use [MLIT design-delivery guidance](https://www.mlit.go.jp/gobuild/content/001990176.pdf#page=15) for workflow context, [NILIM's P21/SFC distinction](https://www.nilim.go.jp/lab/bcg/siryou/tnn/tnn0403pdf/ks0403009.pdf#page=2) for the two readers, and [OCF’s specification and test references](https://www.ocf.or.jp/kentei/gaiyou) for the applicable profile/version before adding features. These are not a certification of this software.
2. Locally extract P21 from [MLIT example drawings](https://www.cals-ed.go.jp/cri_ex_drawing/) D0PL001Z, D0SS003Z, D1SW002Z and D2VP001Z. Run inspection twice; independently check the declared sheet, size, context and length links. Check normal conversion rejects each in a fresh directory. Keep originals and derived drawings out of Git and CI.
3. In the initial local check, all four declared one 841 × 594 mm sheet; layer assignments were 15, 16, 13 and 15 respectively. D1SW002Z had only 8 POLYLINE records versus 1,217 TRIMMED_CURVE and 730 TEXT_LITERAL_WITH_EXTENT records. These **source** counts explain why a few rendered lines cannot establish visual coverage. No independent visual match is claimed. Future comparison needs a documented viewer/version, page crop, scale and font setup, per-feature geometric and text checks, and a list of unverified regions.

## Local comparison with the public samples (visual fidelity unverified)

A local CLI comparison for #382 against main at `791482b` found zero views before this change. Afterward all four MLIT examples still give **partial** pages: callouts and fills remain unsupported. An independent check of direct sheet placements used source references, scale, origin and rotation. For direct subfigure polylines and lines trimmed by Cartesian points, the transformed coordinates agreed with SVG path vertices to within 0.0001 pt (2,780 paths, 12,494 vertices). This does not verify arcs, text, visibility, clipping, dimensions, or agreement with an SXF viewer. The counts below are observations, not a coverage percentage or a conformance test.

To repeat the comparison locally, outside Git and CI:

1. Download the archives yourself from the [CALS/EC example drawings page](https://www.cals-ed.go.jp/cri_ex_drawing/) into a folder outside the checkout and extract the `.p21` files. Do not commit them or anything made from them.
2. Run `docsvg inspect-p21 FILE --json` and keep the sheet size, unit and component counts.
3. Run `docsvg FILE --output OUT --json` in a fresh folder. Record whether it fails (and the reason) or succeeds; on success record `source_report.partial`, `drawn`, `unsupported` (types and counts), `unresolved_references`, `limits_reached` and `notes`.
4. Open `OUT/page-0001.svg` beside the drawing in a viewer that supports SXF (write down the viewer and version, page crop, and fonts). Check the sheet size, each view's scale, origin and rotation, a few line endpoints, and the Japanese labels (title block, view names, grid labels). List every region not checked.
5. Report each sample as **unverified** unless every step was done; a partial sheet is not a success. Compare `unsupported` against the inspection counts above (for example D1SW002Z's 730 `TEXT_LITERAL_WITH_EXTENT` and 1,217 `TRIMMED_CURVE` records) to see what was drawn.

| Sample | Inspection (gate 0, local) | Drawing reader |
|---|---|---|
| D0SS003Z | one 841 × 594 mm sheet | partial: 2 placements, 1 nonempty; visual match unverified |
| D0PL001Z | one 841 × 594 mm sheet | partial: 3 placements, 2 nonempty; visual match unverified |
| D1SW002Z | one 841 × 594 mm sheet | partial: 5 placements, 4 nonempty; visual match unverified |
| D2VP001Z | one 841 × 594 mm sheet | partial: 2 placements, 1 nonempty; visual match unverified |
