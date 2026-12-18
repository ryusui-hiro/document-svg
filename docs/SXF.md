# SXF / AP202: inventory and checked drawing import

[Native P21 import #365](https://github.com/ryusui-hiro/document-svg/issues/365) ·
[Dimensions, annotations and SFC #366](https://github.com/ryusui-hiro/document-svg/issues/366) ·
[Fidelity sheet](SXF_FIDELITY.md) ·
[Why conversion must not fall back to mechanical STEP #361](https://github.com/ryusui-hiro/document-svg/pull/361)

**検査と、確認済み範囲の図面変換ができます。** `docsvg inspect-p21` は描かずに用紙・単位・要素数を調べます。通常の変換（`docsvg drawing.p21 --output out`）は、用紙寸法・用紙単位・描ける要素を解決できた SXF (P21) 図面だけを用紙寸法の SVG にし、範囲外の要素を `conversion.json` に種類・件数・用紙ごとに記録します。`inspect-p21 --polyline-preview` は用紙直下のポリラインだけを警告付きで描く限定的な検査用出力で、通常の変換とは別物です。部分図は2次元の配置と正の均一縮尺に対応します。国交省の公開例4件で用紙・配置・一部の線の座標を照合しましたが、4件とも部分変換（`partial: true`）です。寸法・引出線は、文字の持ち主が一つに決まるものだけ書かれた文字のまま描き、値・単位・公差を読み取って寸法線の長さと照合します（[比較表](SXF_FIDELITY.md)）。元のCAD表示との一致は未確認です。SFC ファイル（`.sfc`）も同じ描画経路で変換しますが、国交省の公開例4件はいずれも部分変換です。線の配置を照合しましたが、寸法・引出線・ハッチングなどは未対応です（[SFC 入力](#sfc-input--sfc-入力-366)）。SXF 準拠・OCF 認証・電子納品の適合を示すものではありません。以下のコマンドはリポジトリのルートで実行してください。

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
- Scope: ASCII / UTF-8, one `ASSOCIATIVE_DRAUGHTING` schema, one plain `DATA` section, simple and complex assignments. Not a general EXPRESS validator: it checks framing, balanced groups and duplicate IDs, not arbitrary parameter types, all references or authoring correctness. Unknown units and context remain unresolved. Inspection does not read SFC feature comments (an SFC file inspects as an empty DATA section; convert it instead, below). No P2Z/SFZ, SAF, raster links, write-back or electronic-delivery certification.

## Compressed SXF / 圧縮された図面（P2Z・SFZ）

**P2Z・SFZ は直接変換できません。** [国土交通省の CAD 製図基準 §1-5-5](https://www.cals-ed.go.jp/mg/wp-content/uploads/cad8.pdf#page=16) は P21 の圧縮納品について定めています。[付属資料 5](https://www.cals-ed.go.jp/mg/wp-content/uploads/cad8.pdf#page=225) の対応は P2Z → P21、SFZ → SFC です。SFZ も同じ条件で納品できるという意味ではありません。

プレビューだけが必要な場合は、信頼できる原本のコピーを別のフォルダーに ZIP として展開し、SAF・ラスタ画像も一緒に保管してください。拡張子の変更だけでは展開されません。中の図面 1 件を次のように指定します。SAF 属性・ラスタ画像は反映されず、電子納品の適合確認には使えません。

**Direct P2Z / SFZ conversion is unsupported.** For a partial preview only, unzip a trusted copy locally into a fresh folder. Keep the original archive and all companion files. Pass the single extracted drawing to `docsvg`, replacing the example name below. The preview omits SAF attributes and raster images; it cannot validate a delivery.

无法直接转换 P2Z 或 SFZ。请在本地将可信副本解压到新目录，保留原始压缩包及所有附件。仅预览解压后的 P21 或 SFC 图纸，不包含 SAF 属性和栅格图像，不能据此判断交付是否合规。

```sh
docsvg pair.p21 --output p21-preview --json  # P2Z
docsvg pair.sfc --output sfc-preview --json  # SFZ
```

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
- `TEXT_LITERAL` and its `_WITH_EXTENT`/`_WITH_DELINEATION`/… subtypes, `COMPOSITE_TEXT`: placement direction × view rotation, `BOX_HEIGHT` (or the extent's height) × view scale, alignment (`baseline`/`bottom`, `centre`, `top` × `left`, `centre`, `right`), colour from `TEXT_STYLE_FOR_DEFINED_FONT`. A `TEXT_LITERAL_WITH_EXTENT`'s `PLANAR_EXTENT` width is reported as `source_report.texts[].width_mm` (× view scale) and is not applied: the string keeps the substitute font's own width, and a note says so. `bottom`, `centre` and `top` alignments are drawn on a stand-in baseline (reported, see [text base points](#sfc-input--sfc-入力-366)). Fonts are substitutes (reported); slant, box rotation and paths other than `.RIGHT.` are reported.
- Layers from `PRESENTATION_LAYER_ASSIGNMENT` become groups (`data-semantic-role="cad:layer:NAME"`) in sheet and view groups (`sxf:sheet`, `sxf:view`, with the view's scale, rotation and origin in `aria-label`); `INVISIBILITY` of a layer or item hides it and is counted.

**Report.** Each page entry in `conversion.json` has `source_report` (`kind: "sxf-sheet"`): `verified_scope`, `partial`, `sheet` (id, name, revision, drawing and sheet number, paper unit, size in mm), `views` (scale, `scale_ratio`, `paper_per_model`, rotation, `origin_mm`, model unit, mirrored), `layers`, `drawn` counts, `hidden_elements`, `texts` (paper mm, rotation, height, owning `callout`; first 1,000), `callouts` (below), `unsupported` (`entity`, `count`, `sheet`), `unresolved_references`, `limits_reached`, `notes`. Anything unsupported, unresolved or cut off by a limit makes the sheet partial: the report, a page warning and the SVG `<title>` say so. Dimension and leader callouts are drawn only when their text has one owner (below); other callouts, symbols, fill areas, ellipses, splines, 3D points, camera images and everything else are counted, never guessed. [SXF_FIDELITY.md](SXF_FIDELITY.md) lists every feature as exact, approximate or unsupported with its fixture and test.

**External attributes.** `ATRF_ATTRIBUTE_REFERENCE` counts visible subfigure **placements**, not unique files or images. The reader recognises the literal definition names `$$SXF_G_$$ATRF$$1` and `$$ATRF$$1` (positive ASCII figure IDs up to 20 digits). The sheet is partial: the frame or other supported geometry can still be drawn, but SAF attributes and any images they refer to are not read. The marker alone does not prove a picture exists. A report with no such marker does not rule out other external content.

`ATRF_ATTRIBUTE_REFERENCE` は該当する部分図の表示対象の配置回数です。ファイル数・画像数ではありません。枠が表示されても SAF 属性や参照先画像は読み込まれません。

`ATRF_ATTRIBUTE_REFERENCE` 统计相关子图的可见放置次数，不是文件数或图片数。即使绘制了边框，也不会读取 SAF 属性或其引用的图片。

**Failure.** Malformed Part 21, no sheet with a size, no resolvable paper unit, or no drawable item on any sheet is an error naming the reason; nothing is written. A sheet that cannot be drawn beside one that can is skipped with a document warning.

**Bounds.** 128 MiB input, 500,000 instances, 8,000,000 parameters, list nesting 32, 1 MiB per string, reference depth 16, 200,000 drawn elements, 2,000,000 points, 100,000 mapped-item placements. Header routing reads at most 256 KiB.

## Dimensions and leaders / 寸法・引出線 (#366)

**文字の持ち主が一つに決まる寸法・引出線だけを描きます。** 寸法・引出線の文字を、どの線の値か分からないまま描くと誤解を招きます。そこで、文字の出現がその寸法だけに属し、同じ文字を他の出現が使わず、用紙やビューに直接も置かれていない場合に限り、寸法線・引出線・補助線・端末記号と一緒に、書かれた文字のまま描きます。それ以外は描かず、理由と ID だけを記録し、値・単位・公差や表示位置を推測しません。SXF が同じ寸法を「実寸法」と「構造化寸法」の2レコードで書き、明示的な `primary` 関係で結んでいる場合は、同じ1つの寸法として配置ごとに1回だけ描きます（下の Structured dimension values）。文字の ID が共通というだけでは統合しません。

```sh
cargo run --bin docsvg -- tests/fixtures/sxf/dimensions.p21 --output out-dimensions --json
cargo test --test cli_sxf_fidelity
```

A [draughting callout](https://ap238.org/SMRL_v8_final/data/resource_docs/draughting/sys/5_schema.htm) lists annotation occurrences: text, dimension, leader and projection curves, and terminators. One text occurrence can be listed by two callouts, and one literal can be shown by two occurrences; then nobody can say which callout a label belongs to.

**Drawn.** A callout is drawn when it has at least one text and every text occurrence (1) is listed by this callout only, (2) shows a literal or composite text no other occurrence shows, and (3) is not also an item of a sheet, view or subfigure. Its members are then drawn in the callout's placement, so a callout in a subfigure is drawn at every placement with that placement's scale and turn:

- texts as written, with their own style, position, rotation and height (`data-semantic-role` `sxf:dimension-text`, `sxf:leader-text` or `sxf:callout-text`; `texts[].callout` names the owner);
- `DIMENSION_CURVE`, `LEADER_CURVE`, `PROJECTION_CURVE` and plain curve occurrences with their own styles (`sxf:dimension-curve`, `sxf:leader-curve`, `sxf:projection-curve`); a member that is also an item of the representation, or drawn by another callout in the same placement, is drawn once;
- terminators whose item is a `DEFINED_SYMBOL` of a pre-defined filled, unfilled, blanked or open arrow, dot or slash, at fixed proportions (arrow length the symbol target's size, width a third; dot diameter half the size) at the target, pointing out along the end of the annotated curve nearest to it (**approximate**, `sxf:terminator`, counted in `drawn.terminators`). The size is a paper size ([#400](https://github.com/ryusui-hiro/document-svg/issues/400)): the SXF Ver.3.1 AP202 subset §3-2-23(B) says a pre-defined terminator's size is not affected by the subfigure scale, so a subfigure's position, turn and mirror move the tip and direction but its scale does not shrink the symbol; a size 3 arrow is 3 mm long on paper at 1:50 and at 1:200 alike (`terminators.p21`). A view's (`MAPPED_ITEM`) scale still applies, as before; whether that matches SXF viewers is not checked. Line widths and curves are unchanged. Other terminators are counted as unsupported; the rest of the callout is drawn.
- in a file that declares itself SXF (`SCADEC level2 AP202_mode`, exchange version `$$3.0` or `$$3.1`), the target's size of a dimension's pre-defined open arrow or filled dot is not a length but the symbol's own **factor** ([#409](https://github.com/ryusui-hiro/document-svg/issues/409)): it scales the SXF Ver.3.1 reference shape in paper millimetres, an open arrow 7.5 mm along its axis and 2.5 mm wide, a filled dot 2.5 mm across. Factor 0.2 gives a 1.5 by 0.5 mm arrow, factor 0.24 a 0.6 mm dot; read as lengths they were 0.2 mm and 0.12 mm, thinner than a 0.25 mm line. The factor is applied only where the file proves the symbol is such a dimension end: a `DIMENSION_CURVE_TERMINATOR` owned by one linear, arc length, angular, radius or diameter dimension, on that dimension's only dimension curve, with the SXF end name matching its end (`$$SXF_arw_1` at `ORIGIN`, `$$SXF_arw_2` at `TARGET`; a single space at the origin of a radius), in millimetre paper space with no view scale. Tip or centre, direction, solid stroke and line width are unchanged, and subfigure scales still do not enter. Leaders, other symbol names, user-defined symbols, unnamed ends, files without the SXF header and terminators under a scaled view keep the approximation above; the sheet `notes` say which reading was used. See [SXF_FIDELITY.md](SXF_FIDELITY.md#dimension-terminators).

**Structured dimension values ([#397](https://github.com/ryusui-hiro/document-svg/issues/397)).** SXF writes one dimension as two callouts that list the same text occurrence: the graphical dimension and a `STRUCTURED_DIMENSION_CALLOUT` holding its value, joined by `DIMENSION_CALLOUT_RELATIONSHIP('primary', …, dimension, structured)` (AP202 `dimension_callout_relationship`; SXF Ver.3.1 AP202 subset §3-2-23). That pair is one dimension, so rule (1) above treats the two as a single owner and the text, dimension line, projection lines and terminators are drawn once per placement. The pair is accepted only when the file proves it:

- exactly one `primary` relationship names the two callouts, in that direction, and neither is named by any other relationship;
- the graphical side is one of the five SXF dimension kinds, `LINEAR_DIMENSION`, `CURVE_DIMENSION` (arc length), `ANGULAR_DIMENSION`, `RADIUS_DIMENSION` or `DIAMETER_DIMENSION`, and the other side is a `STRUCTURED_DIMENSION_CALLOUT` that lists that one text occurrence, named `dimension value`, and nothing else;
- the dimension lists the text, one positioned `DIMENSION_CURVE`, at most two `PROJECTION_CURVE`s (none for a radius or a diameter) and at most two `DIMENSION_CURVE_TERMINATOR`s on that curve, each owned by it alone; the text has a resolvable position and no third owner;
- both callouts are placed once, visibly, in the same sheet, view or subfigure definition and on the same layer.

`callouts.items[]` then has one row per placement for the graphical dimension, with `primary.relationship` and `primary.structured_callout` naming the source records; `callout_text_references` still lists both references. Sharing a text id is not evidence: two dimensions that list the same text, a structured value without its relationship, a `secondary`, reversed, duplicated or dangling relationship, an `ORDINATE_DIMENSION`, a text or dimension line whose position cannot be resolved, and two halves in different placements all stay undrawn, with `reason` either `text occurrence … belongs to 2 callouts` or `no unambiguous primary dimension and structured value in this placement`. A paired angle or radius keeps its label without a `value` or a length check; an arc length is not compared with its line either. The same text string under another id, and another placement of the same subfigure, are separate dimensions and are drawn separately.

Datum and geometric tolerance callouts are not drawn. Anything not drawn keeps the page partial.

**Report.** `source_report.callouts.items[]` has one row per callout and placement: `id`, `entity`, `kind` (`dimension`, `leader`, `annotation`), `placement`, `drawn`, and either `reason` or `texts` (the strings drawn), `curves`, `terminators` (`drawn_approximate`, `not_drawn`), `not_drawn` members. For dimensions also `value` (what the text says: `prefix`, `number`, `decimals`, `unit` only when written, `upper_tolerance`, `lower_tolerance`, `suffix`), `dimension_line` (`length_mm`, `space`) and `check`: `agrees`, `differs`, or `not compared: …`. A dimension inside a view or subfigure is compared with the straight length of its `POLYLINE` dimension curve in that representation's millimetres, to the displayed precision; `differs` is also a page warning, and the text is still drawn as written. On sheet paper the drawing scale of the dimensioned object is unknown, so the value is not compared; nor are angles, ordinates, curve lengths or non-length units. At most 1,000 rows and 50 warnings per sheet (`truncated`).

**Source links.** For callouts that are not drawn, the ids remain in `callout_text_references` as before:

1. Convert normally and inspect the optional `pages[].source_report.callout_text_references` in `conversion.json`. Its `references` rows are grouped by **placement and text occurrence**, not by literal, label value or definition. `placement` lists enclosing occurrence/mapped-item IDs from outer to inner (`[]` on paper); `callouts` preserves source references and their entity types. A structured dimension and a linear dimension referencing the same occurrence produce one row with two owners (also when the pair is drawn as one dimension). Reusing the same subfigure produces another row.
2. Only if the source text is needed, run `docsvg inspect-p21 FILE --text --json` on **the same file** and match each row's `literal` to `literals[].id`. Treat `null` or a missing ID as unresolved; never recover a measurement from geometry or assume that a label is visible. Keep the text listing private.
3. A link is not a rendered value or a guarantee that an occurrence is absent from other drawing paths.

Scope: direct `DRAUGHTING_CALLOUT` contents (including complex instances and styled wrappers), through `ANNOTATION_TEXT_OCCURRENCE` to `TEXT_LITERAL` or `TEXT_LITERAL_WITH_EXTENT`. Known invisible links, missing targets, indirect contents and unsupported forms are skipped. A missing section does not prove the absence of dimensions. Per file, inspect at most 50,000 member slots and retain at most 1,000 links; affected sections have `truncated: true`. The diagnostic does not consume the geometry budget. Run `cargo test --test cli_sxf sxf_callout` and `cargo test --test cli_sxf_fidelity` for the hand-written controls.

## SFC input / SFC 入力 (#366)

```sh
cargo run --bin docsvg -- tests/fixtures/sxf/pair.sfc --output out-sfc --json
cargo test --test cli_sfc
```

SFC is the other SXF physical file: a Part 21 exchange structure whose DATA section holds the SXF features as comments, `/*SXF #10 = line_feature('1','1','1','4','0.0','0.0','10.0','0.0') SXF*/`. A Part 21 parser sees only an empty DATA section, so SFC is not routed through STEP or the P21 reader. A file is SFC when its extension is `.sfc`, or when a draughting Part 21 file (any extension) has `/*SXF` after `DATA;` in its first 256 KiB.

`cad::sxf::sfc` reads the Part 21 frame and header with the P21 parser, splits each feature comment into `#id = name(arguments)` (quoted strings with `''`, bare numbers, `$`, nested lists, statements across lines), and maps the features onto the AP202 entities the P21 reader draws. The page then goes through the same `drawing::draw`, `ir::Page`/`Node` and SVG renderer as SXF P21: there is no second drawing engine. Drawn occurrences, layers, the sheet and subfigure definitions keep their SFC feature ids (`data-source-id`, report ids); helper instances are numbered above the highest feature id. The hand-written pair `tests/fixtures/sxf/pair.sfc` / `pair.p21` describes one A3 drawing in both files and must give the same SVG, texts, layers, views, counts and warnings once instance ids are left out.

| SFC feature | Drawn as |
|---|---|
| `drawing_sheet_feature(name, type, orientation, x, y)` | sheet: type 0–4 = A0–A4 (orientation 0 portrait, 1 landscape), 9 = free size `x` × `y` mm |
| `layer_feature(name, flag)` | `PRESENTATION_LAYER_ASSIGNMENT`; flag 0 adds `INVISIBILITY` |
| `pre_defined_colour_feature`, `user_defined_colour_feature(r, g, b)` | 1–16: fixed SXF colours, regardless of declaration order, repeats or omissions; 17–256: user colours in registration order (channels 0–255) |
| `pre_defined_font_feature`, `user_defined_font_feature(name, segments, pitches)` | 1–16: declared line types in order, or the default table when none are declared; 17 on: user line types; user pitches become `CURVE_STYLE_FONT` patterns |
| line width code | 1–9 = 0.13, 0.18, 0.25, 0.35, 0.5, 0.7, 1.0, 1.4, 2.0 mm; 10 on: `width_feature(width)` in order |
| `text_font_feature(name)` | text font codes from 1, drawn with a substitute font (reported) |
| `line_feature`, `polyline_feature(…, n, xs, ys)`, `circle_feature`, `arc_feature(…, cx, cy, r, direction, start, end)` | `POLYLINE`, `CIRCLE`, `TRIMMED_CURVE` by `PARAMETER_VALUE` in degrees (direction 0 counter-clockwise, 1 clockwise) |
| `text_string_feature(layer, colour, font, text, x, y, height, width, spacing, angle, slant, base point, direction)` | `TEXT_LITERAL_WITH_EXTENT` with box height and a `PLANAR_EXTENT` of the feature's width and height, which are those of the whole string's range (a width of 0 gives a plain `TEXT_LITERAL`); base point 1–9 = bottom/centre/top × left/centre/right; direction 2 (vertical) is reported and drawn horizontally; spacing and the range width are reported, not applied |
| `sfig_org_feature(name, type)` … `sfig_locate_feature(layer, name, x, y, angle, x ratio, y ratio)` | `DRAUGHTING_SUBFIGURE_REPRESENTATION` placed through `SYMBOL_REPRESENTATION_MAP` and `SYMBOL_TARGET`; the definition **ends** the block of members (legacy `pair.sfc` uses the opposite order); type 2 (survey coordinates) is not placed |
| `ellipse_feature` | `ELLIPSE`, counted as unsupported like in P21 |

Ellipse arcs, point markers, splines, clothoids, dimensions, labels, balloons, hatching and fill, externally defined symbols, images and any unknown feature are placed as entities of their own name, so `unsupported` lists them and the page is partial. Features whose name ends in `attribute_feature` are counted in `source_report.sfc.not_read` and a document warning.

**Source colour vs preview paint.** [SXF Ver.3.1](https://www.cals-ed.go.jp/sxf_ver3-1_specification_draft/), SFC §§1-2-6 and 1-2-7 (tables 6–7) assign fixed codes, e.g. 2 = red, 5 = yellow, 8 = white. The RGB values in the common pre-defined elements §1-3 are reference values. As in P21, named white is drawn black for contrast on white paper, with a note in `source_report.notes`. Explicit user RGB (255, 255, 255) stays white. An undeclared user colour instead falls back to black with a problem in `source_report.sfc.problems`.

**Report.** The page's `source_report` is the P21 sheet report plus `sfc`: `version` (the SXF file version stated in the header), `api_version` (the writing library's version from the same field, e.g. `3.10` in `SCADEC_API_Ver3.10$$3.0`; present only when the field has both parts, kept as written and never used to choose the feature table), `features`, `by_feature`, `not_drawn`, `not_read`, `problems` (first 50, `problem_count` counts all) and `notes`. A problem (an undeclared layer, colour, line type, width or text font; a malformed number or point list; an unknown base point or direction; an undefined or survey-coordinate subfigure; a string that is neither Shift_JIS nor UTF-8; Part 21 instances outside feature comments) is also a document warning and makes the page partial. Backslash-quoted SFC strings are decoded as Shift_JIS. Only legacy plain-quoted strings try UTF-8 first.

**Failure.** Nothing is written, and the error names the reason, when the Part 21 frame is malformed, FILE_SCHEMA is not `ASSOCIATIVE_DRAUGHTING`, the FILE_NAME preprocessor field does not state an SXF version (`Ver3.0`, `Ver.2.0`, `Version 3.1` …), the stated major version is not 2 or 3, the opening and closing feature markers differ or a feature is malformed or repeats an id, there are no feature comments, no `drawing_sheet_feature` or two of them, the sheet type or orientation is unknown, or nothing on the sheet can be drawn. Output and warnings are deterministic (`sfc_conversion_is_deterministic`). Bounds: the P21 bounds above, plus 500,000 features, 8,000,000 feature arguments, 2,000,000 polyline points, 1 MiB per string and argument nesting 8.

**What was checked ([#396](https://github.com/ryusui-hiro/document-svg/issues/396)).** The [MLIT SXF 3.1 SFC appendix, second edition](https://www.cals-ed.go.jp/sxf_ver3-1_specification_draft/), §§1-1-1–2, 1-2-2 and 1-3-1–6, and the [OCF library specification §8-3](https://ocf.or.jp/pdf/file/SFClib_kinou_siyou1505.pdf#page=50) give the following rules. No OCF library is linked.

- Read the **file** version after `$$` in the fifth `FILE_NAME` field: `SCADEC_API_Ver3.10$$3.0` states file version **3.0**. A plain version such as `SXF_Ver3.0` remains supported for legacy fixtures.
- Match the `SXF`, `SXF3` or `SXF3.1` marker at both ends. Text uses `\'` delimiters and `\\` for a literal backslash. A Shift_JIS trail byte of 0x5c is part of the character, not an escape. Plain quotes still work for numeric values and legacy strings.
- A subfigure or the sheet owns the preceding block. Composite-curve boundaries and their members are **not** drawn as loose sheet geometry; omitted items are counted in `sfc.not_drawn` with problems. The legacy synthetic pair keeps its prefix layout.

**Public examples (local verification only).** Run `docsvg drawing.sfc --output sfc-out --json` and the corresponding P21 in a different output directory. On the [four MLIT examples](https://www.cals-ed.go.jp/cri_ex_drawing/) listed below, all eight outputs were single 841 × 594 mm partial previews. Compare basic SVG roles separately from leaders and dimensions, which contribute additional paths and texts to the P21 totals. Counts and transforms alone do **not** establish CAD fidelity.

| Sample | Views (including empty) | Lines + polylines | Circles | Arcs | Ordinary texts |
|---|---:|---:|---:|---:|---:|
| D0PL001Z | 3 | 1,107 | 121 | 0 | 106 |
| D0SS003Z | 2 | 145 | 0 | 16 | 49 |
| D1SW002Z | 5 | 929 | 35 | 27 | 639 |
| D2VP001Z | 2 | 672 | 14 | 27 | 177 |

All 12 view transforms (origin, scale, rotation) agreed. Counting duplicate SVG elements separately, the 3,093 basic paths matched by role and `d`, and the 971 ordinary text contents matched. After resolving fixed colour codes, **3,093** basic paths matched by role, `d` and `stroke` (previously 730); only **738** ordinary texts matched by content and SVG `transform`. These are differences between two conversions, not a judgement about which file is visually correct. SFC omits leaders and dimensions; do not use the preview for measurements or colour checks.

**Text base points ([#398](https://github.com/ryusui-hiro/document-svg/issues/398)).** An SFC `text_string_feature` gives one of nine base points; a P21 `TEXT_LITERAL` gives a point on an alignment line. The renderer needs a baseline and does not read font metrics, so it moves a centre point down by half the text height and a top point by the whole height, along the text's up direction, and draws bottom and baseline points as given. `source_report.texts[].x_mm`/`y_mm` are that drawing point, not the point written in the file. All three stand-ins are approximations and are reported in `source_report.notes` (and as sheet warnings) when a drawing uses them: one note when a centre or top point was moved, another when a bottom point was taken as the baseline (the bottom of a string's range need not be its baseline; how far apart they are belongs to the font, which is not read). Only a point given on a `baseline` alignment is drawn without such a note. The width of the string's range (`text_string_feature` width, `PLANAR_EXTENT` in P21) is reported per text as `width_mm` but not applied, with a note: the substitute font decides where the string ends and, for centred and right-aligned text, where it starts. `cargo test --test cli_sfc` pins this for all nine base points at 0° and 90°, on the sheet and in a subfigure placed with a 90° turn at half scale, checking the report numbers and the SVG `transform`/`text-anchor` separately, and compares two hand-written P21 controls: one that states the baseline points (all 18 texts agree with SFC) and one that repeats the SFC base points on baseline alignments (only the 6 bottom-row texts agree; the rest differ by exactly the half or full height). A third control gives bottom-row points half a text height above the SFC points, on the sheet and in the subfigure: the 12 other texts agree and the 6 bottom ones differ by exactly the input difference (2 mm on the sheet, 1 mm in the half-scale subfigure, turned with the text and the placement), in the report and in the SVG. The 233 text differences on the public examples are of this kind: the two source files give different points for bottom-anchored texts (P21 is half a text height above SFC). No source for a general rule was found, so no shift is applied to either side, and the difference remains; the bottom-line note above marks those texts' positions as approximate. These are checks of the numbers and of the SVG `transform`; where the ink falls also depends on the substitute font, and none of this was compared with an SXF application's display.

**Remaining limits.** Not a full grammar validator. The reader accepts hand-written compatibility forms; feature availability is not gated by minor version. Colour fidelity in CAD, dash/width tables, text metrics and font substitution, nested groups, unsupported callouts and hatches still need separate checks. Not an SXF conformance check, OCF certification or electronic-delivery check; P2Z/SFZ, SAF attributes, raster images, writing SFC and the library `convert_bytes` path are not supported.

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
| 5. Dimensions and alternate encoding (#366; implemented for the hand-written fixtures: callouts with one text owner, the fidelity sheet, and the SFC reader with selected grammar and placement checks) | Displayed vs extracted dimensions, units, upper/lower tolerance, leaders, rotation, symbols and Japanese text are checked against hand-written references (`dimensions.p21`, [SXF_FIDELITY.md](SXF_FIDELITY.md)); real SXF applications' callout structure and visual agreement are not checked. The SFC reader maps features into the same drawing path and the paired P21/SFC synthetic case is compared for geometry, text and omissions; SFC is not routed through STEP. See the public SFC/P21 comparison above for the subset checked. |

## Resource and evidence budget

Inspection accepts at most 64 MiB, 500,000 instances, 65,536 tokens per statement, nesting 64, 2,048 distinct component names (up to 96 ASCII bytes each), 4,096 sheets. Resolution supports up to 16 units per context. It scans input in memory, retains the current token list plus selected indexes, and does not recursively expand references or load external sources. For rendering, bound graph traversal, total expanded occurrences, paths, glyphs and output bytes independently. Measure peak RSS, wall time and output bytes separately on release builds; exercise multi-view reuse rather than assuming file length bounds expansion.

1. Use [MLIT design-delivery guidance](https://www.mlit.go.jp/gobuild/content/001990176.pdf#page=15) for workflow context, [NILIM's P21/SFC distinction](https://www.nilim.go.jp/lab/bcg/siryou/tnn/tnn0403pdf/ks0403009.pdf#page=2) for the two readers, and [OCF’s specification and test references](https://www.ocf.or.jp/kentei/gaiyou) for the applicable profile/version before adding features. These are not a certification of this software.
2. Locally extract P21 from [MLIT example drawings](https://www.cals-ed.go.jp/cri_ex_drawing/) D0PL001Z, D0SS003Z, D1SW002Z and D2VP001Z. Run inspection twice; independently check the declared sheet, size, context and length links. Check normal conversion rejects each in a fresh directory. Keep originals and derived drawings out of Git and CI.
3. In the initial local check, all four declared one 841 × 594 mm sheet; layer assignments were 15, 16, 13 and 15 respectively. D1SW002Z had only 8 POLYLINE records versus 1,217 TRIMMED_CURVE and 730 TEXT_LITERAL_WITH_EXTENT records. These **source** counts explain why a few rendered lines cannot establish visual coverage. No independent visual match is claimed. Future comparison needs a documented viewer/version, page crop, scale and font setup, per-feature geometric and text checks, and a list of unverified regions.

## Local comparison with the public samples (visual fidelity unverified)

A local CLI comparison for #382 against main at `791482b` found zero views before this change. Afterward all four MLIT examples still give **partial** pages: callouts and fills remain unsupported. (That comparison predates the callout drawing of #366; it has not been repeated.) An independent check of direct sheet placements used source references, scale, origin and rotation. For direct subfigure polylines and lines trimmed by Cartesian points, the transformed coordinates agreed with SVG path vertices to within 0.0001 pt (2,780 paths, 12,494 vertices). This does not verify arcs, text, visibility, clipping, dimensions, or agreement with an SXF viewer. The counts below are observations, not a coverage percentage or a conformance test.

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
