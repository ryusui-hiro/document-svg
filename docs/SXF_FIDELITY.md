# SXF reproduction fidelity / SXF 再現性の比較表 (#366)

[Issue #366](https://github.com/ryusui-hiro/document-svg/issues/366) · [SXF.md](SXF.md) · machine-readable: [`sxf-fidelity.json`](sxf-fidelity.json)

**この表は、SXF の図面のどの要素をどこまで再現するかを、入力形式・版・フィーチャごとに「正確／近似／未対応」で示します。** 各行に理由と、それを再現する自作 fixture とテストを付けています。「正確」は、ファイルに書かれた値がそのまま SVG と `conversion.json` に入ることをテストで確かめたという意味で、SXF ビューアや CAD の表示と見比べた結果ではありません。第三者の表示結果がないため、視覚的な一致は未確認です。SXF 準拠・OCF 認証・電子納品の適合確認ではありません。

This sheet states, per input format, SXF version and feature, whether document-svg reproduces it **exactly** (the value written in the file reaches the SVG and `conversion.json` unchanged, as the named test checks), **approximately** (drawn, with a stated substitution, and a note in the report), or not at all (**unsupported**: counted in the report, the page marked partial, never silently dropped). No row is a visual comparison: no third-party rendering of these fixtures or of the public samples was available, so visual agreement with an SXF viewer or CAD application is **unverified**.

Reproduce every row from a checkout:

```sh
cargo test --test cli_sxf_fidelity --test cli_sxf --test cli_sfc
cargo run --bin docsvg -- tests/fixtures/sxf/dimensions.p21 --output out-dimensions --json
```

`the_fidelity_sheet_points_at_fixtures_and_tests_that_exist` fails if a row names a fixture or test that does not exist, or if a row of `sxf-fidelity.json` is missing here.

## Versions

- **SXF P21** (Part 21 in AP202 `ASSOCIATIVE_DRAUGHTING`) is not gated by SXF version: the reader draws AP202 entities, whichever SXF version wrote them. Only the reference-shape interpretation below requires an explicit exchange version.
- **SXF SFC** files must state Ver.2 or Ver.3 in the header; anything else is refused. SFC features are mapped onto the P21 path, so the P21 rows apply to what SFC draws; the text grammar and block ownership were checked against the SFC appendix and four public examples (see [SXF.md](SXF.md#sfc-input--sfc-入力-366)).

## Dimension terminators

The [SXF 3.1 specification](https://www.cals-ed.go.jp/sxf_ver3-1_specification_draft/) distinguishes a symbol’s own scale from the placement of its subfigure (AP202 subset §§2-1-23, 3-2-23; feature specification pp. 44–45). For example, an open arrow with factor 0.2 is 1.5 mm long and 0.5 mm wide; a filled dot with factor 0.24 has diameter 0.6 mm. These are path dimensions, excluding stroke.

The reader requires the level-2 `SCADEC level2 AP202_mode` description and `$$3.0` or `$$3.1` in the file preprocessor field (§3-1-2), not a particular vendor. In unscaled millimetre paper space, a pre-defined dimension terminator must refer to the callout’s sole dimension curve and have the matching end name (`$$SXF_arw_1` at the origin and `$$SXF_arw_2` at the target of a linear, arc length, angular or diameter dimension, a single space for the radius origin). The end names of diameter and arc length dimensions were not re-read in the specification for this row: they are accepted only when the file itself carries those SXF names, and are otherwise left as before. Other cases, including leaders and the unmarked hand-written `terminators.p21`, retain the earlier approximation. The sheet notes report which interpretation was used.

## Drawn values and text extractable from the SVG

A dimension or leader is drawn only when its text has one owner: the text occurrence belongs to one callout, its literal is used by no other text occurrence, and it is not also placed directly on a sheet or view (the #388 links decide this). A graphical dimension and the structured dimension value joined to it by an explicit `primary` relationship count as that one owner ([SXF.md](SXF.md#dimensions-and-leaders--寸法引出線-366), row `p21-dimension-structured-pair`). Otherwise nothing of it is drawn, `callouts[].reason` says why, `callout_text_references` lists the ids, and no value enters the report.

For a drawn callout, `source_report.callouts[]` keeps three things apart:

- `texts`: the strings drawn, exactly as written in the file. The SVG carries the same strings in `<text data-semantic-role="sxf:dimension-text|sxf:leader-text|sxf:callout-text">`, and `the_text_drawn_in_the_svg_is_the_text_the_report_says_was_drawn` extracts them back from the SVG alone and compares the two lists.
- `value`: what is read out of those strings (prefix such as `R`, `φ`, `2-φ`; number and decimals; a unit only when written; `±` or `+`/`-` deviations, also as stacked parts; suffix). Nothing is taken from geometry, and the drawn text is never rewritten.
- `dimension_line` and `check`: inside a view or subfigure, the straight length of a `POLYLINE` dimension curve in that representation's millimetres, compared with the value to the displayed precision. `differs` is also a page warning; the text is still drawn as written. On sheet paper the value is not compared, because the scale of the dimensioned object is not known there; nor are angles, ordinates, curve lengths or non-length units.

## Comparison sheet

| id | Input | Feature | Status | Reason | Fixtures |
|---|---|---|---|---|---|
| `p21-sheet` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Sheet size and paper unit (PRESENTATION_SIZE / PLANAR_BOX) | **exact** | Width, height and unit are read as stated; the page is that size in points. | `sheet_views.p21` |
| `p21-views` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Views (MAPPED_ITEM with AXIS2_PLACEMENT_2D or CARTESIAN_TRANSFORMATION_OPERATOR_2D) | **exact** | Origin, rotation, uniform scale and the view's own length unit are applied once; checked by end points on paper. | `sheet_views.p21` |
| `p21-subfigures` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Subfigures (ANNOTATION_SUBFIGURE_OCCURRENCE, SYMBOL_TARGET with equal positive scales), reused at different scales and turns | **exact** | Each placement composes its target once; texts inside are scaled and turned with it. | `subfigure.p21`, `dimensions.p21` |
| `p21-subfigure-nonuniform` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Subfigures with unequal, negative or non-SYMBOL_TARGET scales | **unsupported** | Not drawn; listed in subfigure_issues with occurrence and definition ids, and the sheet is partial. | `subfigure.p21` |
| `p21-layers` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Layers (PRESENTATION_LAYER_ASSIGNMENT) and INVISIBILITY | **exact** | One SVG group per layer; invisible layers and items are not drawn and are counted as hidden. | `sheet_views.p21`, `dimensions.p21` |
| `p21-curves` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | POLYLINE, LINE and CIRCLE trimmed by points or parameters, CIRCLE, COMPOSITE_CURVE | **exact** | Paths are written from the stated points, centres, radii and sense. | `sheet_views.p21` |
| `p21-other-curves` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | ELLIPSE, B-spline, offset, clothoid and other curves | **unsupported** | Counted by entity in unsupported; the sheet is partial. | `partial.p21` |
| `p21-line-width` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Line width (CURVE_STYLE width, POSITIVE_LENGTH_MEASURE or a measure with unit) | **exact** | Drawn at the stated paper width; 0.25 mm when no width is given, with a note. | `dimensions.p21` |
| `p21-colour` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Colour (COLOUR_RGB and the eight AP202 pre-defined colours) | **exact** | RGB as stated; pre-defined names by their AP202 values. | `sheet_views.p21` |
| `p21-colour-white` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Pre-defined colour white | **approximate** | Drawn black on the white page, with a note. | `dimensions.p21` |
| `p21-line-type-predefined` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Pre-defined line types (AP202 names and the SXF names such as long dashed dotted) | **approximate** | Dash lengths are fixed (long dash 6, dash 3, dot 0.5, gap 1 mm), not the producer's or JIS proportions to line width; a note says so. | `dimensions.p21` |
| `p21-line-type-user` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | User line types (CURVE_STYLE_FONT patterns) | **exact** | Visible and invisible lengths are drawn as stated in the paper unit. | `dimensions.p21` |
| `p21-text-geometry` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Text position, rotation, height and alignment (TEXT_LITERAL, COMPOSITE_TEXT, box height) | **exact** | Reported in paper millimetres and drawn at the same place; texts in subfigures turn and scale with them. | `sheet_views.p21`, `dimensions.p21` |
| `p21-text-font` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Text fonts (pre-defined and external) | **approximate** | Drawn with a substitute font; glyph shapes and widths differ, and a note names the font. | `dimensions.p21` |
| `p21-japanese` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Japanese text in Part 21 escapes (\X2\ ... \X0\, \X4\, \S\) | **exact** | Decoded to the same characters in the SVG text and the report. | `sheet_views.p21`, `dimensions.p21` |
| `p21-symbols` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Annotation symbols written as characters (±, ∠, °, □, φ) | **exact** | Kept as the characters written; drawing symbols defined as geometry are a separate row. | `dimensions.p21` |
| `p21-raw-shift-jis` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Raw Shift_JIS bytes in strings (not Part 21 encoding) | **approximate** | Decoded as Shift_JIS and reported as such; not valid Part 21. | `partial.p21` |
| `p21-vertical-text` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Text path other than RIGHT (vertical writing) | **unsupported** | Drawn left to right and counted as unsupported; the sheet is partial. | `partial.p21` |
| `p21-text-slant` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Box slant and rotate angles, character width | **unsupported** | Characters are upright at the font's own width; a note says so. | `dimensions.p21` |
| `p21-dimension-text` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Dimension and leader text owned by one callout | **exact** | The string, position, rotation and height are drawn as written; the report lists the same strings, and the test extracts them back from the SVG. | `dimensions.p21` |
| `p21-dimension-value` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Dimension value, unit and upper/lower tolerance | **exact** | Read out of the displayed text without changing it (prefix, number, decimals, unit only when written, ± or +/- deviations, stacked parts); never taken from geometry. | `dimensions.p21` |
| `p21-dimension-check` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Displayed value against the drawn dimension line | **exact** | Inside a view or subfigure, compared with the straight length of a POLYLINE dimension curve in that representation's millimetres, to the displayed precision; a difference is a warning and the text is still drawn as written. Not compared on sheet paper (drawing scale unknown), for angles, ordinates, curve lengths or non-length units. | `dimensions.p21` |
| `p21-dimension-curves` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Dimension, leader and projection curves of a drawn callout | **exact** | Drawn with their own styles and semantic roles (sxf:dimension-curve, sxf:leader-curve, sxf:projection-curve); a curve also listed directly in the representation is drawn once. | `dimensions.p21` |
| `p21-terminators` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Pre-defined terminators (filled, unfilled, blanked and open arrows, dots, slash) | **approximate** | In marked SXF 3.0/3.1 linear, arc length, angular, radius and diameter dimensions, target factors scale the reference open arrow (7.5 × 2.5 mm) or filled dot (diameter 2.5 mm). Otherwise the target size approximates arrow length (width a third) or twice the dot diameter. Subfigure scales do not change paper size; tip and direction follow placement. General view scaling is retained. | `dimensions.p21`, `terminators.p21` |
| `p21-terminators-other` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Terminators made of user symbols or other pre-defined names | **unsupported** | Counted by entity; the rest of the callout is drawn. | `dimensions.p21` |
| `p21-callout-ambiguous` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Callout text shared by several callouts or text occurrences, or also placed directly | **unsupported** | Not drawn: which callout it belongs to is not decidable. callouts[].reason gives the reason and callout_text_references the ids; no value enters the report. | `dimensions.p21` |
| `p21-dimension-structured-pair` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | A dimension written as a graphical dimension and a structured dimension value that share one text | **exact** | Drawn once per placement when one DIMENSION_CALLOUT_RELATIONSHIP('primary') joins a linear, arc length, angular, radius or diameter dimension to a STRUCTURED_DIMENSION_CALLOUT listing only that 'dimension value' text, with one positioned dimension curve and both halves in the same placement and layer. A shared text id alone, a broken, reversed, duplicated or secondary relationship, or another kind stays undrawn with a reason. Paired angles and radii keep the label without a value or length check. | `dimensions.p21` |
| `p21-callout-no-text` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Callouts without a text | **unsupported** | Counted as unsupported; their curves are not drawn on their own. | `partial.p21` |
| `p21-datum-tolerance-callouts` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Datum and geometric tolerance callouts (frames, datum symbols) | **unsupported** | Not drawn; callouts[].reason says why and the callout is counted as unsupported. | `dimensions.p21` |
| `p21-dimension-associativity` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Associative dimension semantics (links to the dimensioned shape, semantic dimension values) | **unsupported** | Not read; only the displayed text and drawn lines are used. | `dimensions.p21` |
| `p21-fill` | SXF P21 (AP202 ASSOCIATIVE_DRAUGHTING) | Fill areas and hatching | **unsupported** | Counted by entity; the sheet is partial. | `partial.p21` |
| `sfc-common` | SXF SFC | Sheet, layers, colours, line types and widths, lines, polylines, circles, arcs, texts and subfigures | **approximate** | The legacy pair matches. Public SFC/P21 examples are partial: basic geometry and placements were checked separately; style substitution and unsupported groups remain. | `pair.sfc`, `pair.p21` |
| `sfc-not-drawn` | SXF SFC | Ellipses, dimensions, labels, balloons, hatching, splines, clothoids, point markers, images, unknown features | **unsupported** | Listed in source_report.sfc.not_drawn and unsupported; the page is partial. | `pair.sfc` |
| `sfc-attributes` | SXF SFC | Attribute features | **unsupported** | Counted in source_report.sfc.not_read with a warning. | — |
| `sfc-version` | SXF SFC | Files whose header does not state SXF Ver.2 or Ver.3 | **unsupported** | Refused; nothing is written. | — |

Out of scope here, as in the issue: raster images, SAF attributes, P2Z/SFZ, writing SXF back, electronic-delivery conformance checks and OCF certification.

## Public samples (local only)

The public CALS/EC sample drawings may be compared locally by the maintainer: convert them with `docsvg FILE --output DIR --json` and read `source_report.callouts`, `unsupported` and the warnings against the sample's own documentation. Never commit the samples, their SVG output or derived numbers. Without a third-party rendering of the same sample, mark any visual agreement as unverified. No such comparison is recorded for the callout drawing added here.

## Not checked

- Visual agreement with any SXF viewer or CAD application, for every row.
- How SXF-producing applications actually structure dimension callouts in P21 (which members, simple or complex instances, whether dimension texts are shared or also listed directly). The rules above follow ISO 10303 AP202 entity definitions as understood, tested with hand-written files only.
- Terminator glyph shapes and sizes, and the dash lengths of pre-defined line types, against the SXF or JIS definitions.
- Whether a displayed value without a unit is in millimetres; the check treats it so and says so.
