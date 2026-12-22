# 作業計画：SVG から描画と撮影へ

`docsvg work` は、SVG の線、図形、曲線を、校正済みの 2 軸の機械（ペンプロッタ、描画ロボット、点ごとに写真を撮るカメラステージ）の作業計画に変えます。何かを書き出す前に、いまの機械の状態と照らし合わせて計画を検査します。そのうえで計画をシミュレーションし、G-code に書き出し、同じことを二度せずに実行を再開できます。

計画（MotionRecipe）の操作は 3 種類です。`tracePath`（ペンを下ろして経路をなぞる）、`moveWithoutDrawing`（ペンを上げて移動する）、`captureAtPoint`（撮影する）。どの操作にも、元になった SVG の要素とセグメント、工具の状態、速度の上限、事前条件と事後条件、入力のダイジェストが記録されます。計画は[点検レシピ](inspection-recipes.md)の物理作業のペイロードであり、別のワークフローではありません。ジョブには、レシピとその版、その実行を書けます。

## 始める前に {#before}

- docsvg をインストールしておく。[インストール](installation.md)を参照してください。
- 線、矩形、円、楕円、折れ線、多角形、パスでできた SVG。テキストと画像は拒否されます（指定すればスキップとして一覧に残ります）。テキストは先にパスに変換してください。
- 機械プロファイル（JSON）：機械の単位、軸の範囲、速度と加速度、工具、そして機械上で測った作業面の校正。
- ジョブ（JSON）：作業面、その上での図面の位置、ペン、平坦化の許容差、順序。
- 機械は要りません。シミュレーションのアダプタが代わりを務めます。

## 計画、検査、シミュレーション、G-code {#quick}

```bash
docsvg work validate --job job.json --profile plotter.json
docsvg work plan drawing.svg --job job.json --profile plotter.json --output plan.json
docsvg work check plan.json --profile plotter.json --svg drawing.svg --adapter gcode
docsvg work simulate plan.json --profile plotter.json --svg drawing.svg \
  --run run.json --journal machine.json --trace trace.json --overlay overlay.svg
docsvg work gcode plan.json --profile plotter.json --svg drawing.svg --output plan.nc
```

`plan` は状態、件数、長さ、平坦化の最大誤差、計画から外したものをすべて表示します。

```text
plan-9a80534512e4 planned
  17 operation(s): 7 trace(s) (4 closed), 9 move(s), 1 capture(s); 160 point(s)
  drawing 845.231338 mm, travel 558.056751 mm (662.510262 mm in drawing order); largest flattening deviation 0.047259 mm
  skipped svg-circle-9#0 (capture_marker): marks a capture point; photographed, not traced
  skipped svg-line-8#0 (duplicate): traces the same line as svg-line-1#0 within 0.05 mm
```

終了ステータスは、valid、planned、ready、completed、written のとき 0、invalid、blocked、refused、uncertain、未完了のとき 1、ファイルを読めないとき 2 です。`validate` と `plan` は `--json` で JSON を表示します。ほかのコマンドは、指定したファイルに記録を書きます。

機械プロファイルとジョブは次のような形です（完全な例は `tests/fixtures/work/` にあります）。

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/machine-profile",
  "machineId": "plotter-a3", "revision": 3, "kinematics": "cartesian-2axis", "unit": "mm",
  "axes": {"x": {"min": 0, "max": 430, "maxSpeed": 200, "maxAcceleration": 1500},
           "y": {"min": 0, "max": 310, "maxSpeed": 150, "maxAcceleration": 1000}},
  "tools": [{"toolId": "pen-black", "kind": "pen", "drawSpeed": 40, "travelSpeed": 120, "settleMs": 150,
             "gcode": {"down": ["M3 S30", "G4 P0.15"], "up": ["M3 S90", "G4 P0.15"]}}],
  "calibration": {"revision": "cal-2026-12-01", "surfaceId": "desk-a3", "unit": "mm", "maxResidual": 0.2,
                  "points": [{"surface": [0, 0], "machine": [5, 302]},
                             {"surface": [400, 0], "machine": [405, 302]},
                             {"surface": [0, 280], "machine": [5, 22]}]}
}
```

```json
{
  "schemaVersion": "1.0", "kind": "document-svg/work-job",
  "confirmation": {"status": "confirmed"},
  "surface": {"surfaceId": "desk-a3", "unit": "mm", "width": 420, "height": 297},
  "placement": {"method": "declared", "origin": [20, 20]},
  "toolId": "pen-black",
  "flattening": {"tolerance": 0.05, "maxPointsPerOperation": 5000, "maxPoints": 100000},
  "order": "nearest",
  "expect": {"calibrationRevision": "cal-2026-12-01"}
}
```

AI エージェントは `docsvg mcp` の `plan_work` ツールで計画できます。このツールは読み取り専用で、計画と検査だけを行い、送信も書き込みもしません。Rust のプログラムからは `document_svg::work_ir` を使います。

```rust
use std::path::Path;
use document_svg::work_ir::{self, ExecuteOptions, SimulationAdapter, WorkDocument};

let document = WorkDocument::open(Path::new("drawing.svg"), None)?;
let plan = work_ir::plan(&document, &job, &profile);
let mut machine = SimulationAdapter::new(&profile, &plan, None);
let report = work_ir::execute(&plan, &profile, None, &mut machine, &ExecuteOptions::default())?;
let trace = machine.trace(&report.run_id, &plan);
```

## SVG から機械まで {#frames}

座標は 3 つの座標系を通ります。計画はそれぞれの行列を `frames` に保存します。

1. **SVG のユーザー単位**（y は下向き）。すべての `transform` とルートの `viewBox` を適用した後の座標です。
2. **作業面**（原点は左上の角、y は下向き、単位はジョブの `surface.unit`）。図面をどう置くかはジョブの `placement` で決めます。
   - `declared` は、SVG のルートが `mm`、`cm`、`in` で宣言した寸法を使います。
   - `scale` は `unitsPerUserUnit`、`origin`、度単位の `rotation` を指定します。
   - `points` は測った点の組を指定します。2 点なら相似変換、3 点以上ならアフィン変換を当てはめます。残差が `maxResidual` を超える当てはめは拒否されます。
3. **機械**。プロファイルの `calibration`（作業面の点と機械の点の組）で、同じ当てはめと残差の検査を行います。2 点のときは、`machineYAxis`（既定は `up`）で機械の y の向きを指定します。

作業面の単位、校正の単位、プロファイルの単位は、同じ物理単位（`mm`、`cm`、`m`、`in`）でなければなりません。物理的な寸法を持たない SVG（`px`、`pt`、単位なし）をミリメートルとして読むことはありません。`declared` は `unit_not_physical` で拒否されるので、代わりに `scale` か測った `points` を指定してください。

## 計画に含まれるもの {#plan}

- **平坦化**。曲線は機械の単位で平坦化するので、`tolerance` は物理的な距離です。分割数は曲線の 2 階微分の上界から決めます。曲線と線分の最大距離を実際に測り、操作ごとと要約に記録します。`maxPointsPerOperation` を超える点が要る曲線や、`maxPoints` を超える計画は拒否されます（`too_many_points`）。点を間引いて収めることはしません。
- **閉じた輪郭、重複、移動**。閉じた図形や始点で終わるパスは、`closed: true` のなぞりになり、`closure` は `explicit` か `coincident` です。ほかのなぞりと（向きを問わず）同じなぞりは、`skipped` に `duplicate` と `duplicateOf` 付きで残ります。もう一度描くには `"duplicates": "keep"` を指定します。なぞりと撮影の前には、必ず `moveWithoutDrawing` が入ります。
- **描画順と作業順**。`ordering.drawOrder` は、なぞりと撮影を文書の順に並べたものです。操作は作業順に実行します。`"order": "nearest"` では、作業順は最も近い次の始点へ進み、開いたパスを逆向きにすることがあります（`reversed: true`）。計画には両方の順序の移動距離が記録されます。
- **ID**。`operationId` は要素とセグメントから導くので、計画から実行、ジャーナル、トレース、G-code のコメントまで同じです。`source.elementId` は、`docsvg manifest` と[注釈](annotations.md)のツールが使う ID（`svg-line-1`、`svg-poly-3`）です。要素インデックスに対応する要素がないとき（楕円や、インデックスが別の分け方をするパス）は省かれますが、`svgId`、`tag`、`ordinal` で要素を特定できます。`inputDigest` は工具、速度、経路、条件を対象にします。
- **撮影**。ジョブの `capture.elements`（要素 ID、または `#` と SVG の id）は、各要素の外接矩形の中心での `captureAtPoint` になり、カメラの工具を使います。目印の図形は描かず、`capture_marker` として一覧に残します。

計画から外したものは、すべて理由付きで `skipped` に残ります。理由は `duplicate`、`unsupported_element`、`not_rendered`（`defs`、`clipPath`、`mask`、`symbol`、`marker`、`pattern` の中）、`hidden`、`degenerate` です。

## 書き出す前に拒否するもの {#checks}

検査に通らない計画は、状態が `blocked`（ジョブやプロファイルの形が誤っているときは `invalid`）になり、操作は空で、問題ごとに理由が付きます。

| コード | 意味 |
|---|---|
| `unit_not_physical`、`unit_mismatch` | 寸法が px や pt、または作業面、校正、プロファイルの単位が違う |
| `untransformable`、`calibration_residual` | 点から変換を求められない、または残差が `maxResidual` を超える |
| `calibration_missing`、`calibration_mismatch`、`stale_calibration` | 校正がない、別の作業面の校正、またはジョブが期待する版ではない |
| `stale_display`、`stale_source`、`machine_mismatch` | 表示中の図面、元のファイル、または機械がジョブの期待と違う |
| `unsupported_tool`、`unsupported_kinematics`、`unsupported_element` | プロファイルやアダプタにない工具、2 軸の直交座標でない機械、またはテキスト、画像、`use` |
| `out_of_range`、`capture_target_missing`、`too_many_points` | 作業面や軸の範囲を外れた目標、要素のない撮影、または点が多すぎる |

`check`、`simulate`、`gcode` は、渡されたプロファイルでもう一度検査します。機械、校正、プロファイルの版、単位が変わったとき、`--display-revision` で渡した表示の版と違うとき、アダプタが扱えない工具があるとき、目標が範囲外のときは、何も書かずに止まります。`draft` のジョブは、`--allow-draft` を付けない限りシミュレーションでしか実行しません。`deprecated` のジョブは実行しません。

## 実行、再開、不確かな操作 {#runs}

実行は `runId` で識別し、既定では計画とアダプタから導きます。実行の中の各操作は `pending`、`sent`、`completed`、`uncertain`、`failed` のどれかです。送信は、実行 ID、操作 ID、入力ダイジェストの組で識別します。

- 完了した操作は二度と送りません。同じコマンドをもう一度実行すると、残りだけを送ります（`--max-operations` は意図して途中で止めます）。
- 同じ実行と操作 ID で、ダイジェストが違うものは衝突（`run_conflict`）です。実行の記録から、記録がなければ機械のジャーナルから見つけます。
- 結果が失われた操作は `uncertain` になります。実行は止まり、`docsvg work reconcile` が機械のジャーナル（`--journal`）か観察（`--evidence`）で確定させるまで、`simulate` と `gcode` は拒否します（`uncertain_operations`）。不確かな操作を勝手に送り直したり、完了とみなしたりはしません。
- G-code のプログラムは結果を返せないので、書き出したものはすべて `sent` になります。残りを書く前に、コントローラが実行したと報告したものを突き合わせてください。

## シミュレーションとオーバーレイ {#simulate}

シミュレーションのアダプタは、軸ごとの速度と加速度の上限を持ち、台形の速度で動く 2 軸の機械です。コントローラと同じようにジャーナル（`--journal`）を残します。`--lose-result OP` と `--drop OP` で、応答の喪失と送信の喪失を再現できます。

トレースは各操作を、時刻付きの機械座標と、ページの pt で記録し、要素 ID とセグメントを添えます。`compare` は、なぞった経路が SVG の正確な形からどれだけ離れているかを測ります（トレースの `comparisons`）。オーバーレイはページの上に、なぞりを青、移動を灰色の破線、撮影をオレンジ、不確かな操作を赤で描きます。それぞれの印には `data-operation-id`、`data-element-id`、`data-segment` が付きます。再開した実行は、同じ実行のトレースに追記されます。

## プロファイルからの G-code {#gcode}

`docsvg work gcode` は、機械プロファイルに合わせたプログラムを書きます。

- 単位は、プロファイルに合わせて `G21` か `G20` にします。
- 送り速度 `F` は操作の速度から決めます。
- ペンの上げ下げには工具の `down` と `up` の行を使い、カメラには `capture` の行を使います。
- プログラムはプロファイルの `start` の行で始まり、`end` の行で終わります。
- 各操作の前に、ID、元の要素、ダイジェストを書いた `(op …)` のコメントが入ります。

必要な行を持たない工具は、行をでっち上げずに拒否します。

`docsvg reverse --format gcode` は、以前からある固定の書き出しです。SVG のユーザー単位を常にミリメートルとして書き、送り速度と `M03 S1000`/`M05` は固定で、校正、工具、実行を知りません。これは変わっておらず、G-code の読み込みとそのフィクスチャも変わっていません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **シミュレーションしただけで、機械では確かめていません。** 計画はプロファイルとシミュレーションで検査しますが、実際のコントローラは加速度を自分で計画するので、結果が違うことがあります。まず作業面の上でペンを下ろさずに試してください。

> [!WARNING]
> **校正は測定です。** 作業面や機械が動いたら測り直し、校正に新しい `revision` を付けてください。古い版のための計画は、そうあるべきとおり拒否されます。

> [!WARNING]
> **塗りではなく線です。** 各要素の中心線をなぞります。線幅、塗り、破線、マーカー、テキストは描きません。

> [!WARNING]
> **楕円と一部のパスには要素 ID がありません。** 要素インデックスには楕円の要素がなく、別の分け方をするパスの要素もありません。そうした操作は、代わりに SVG の id、タグ、位置で要素を示します。

## 関連ページ {#related}

- [描き損じた線だけを描き直す](redraw.md): 描き上がりの写真を計画と比べる。
- [点検レシピ](inspection-recipes.md): この計画を物理作業のペイロードとして持つレシピの約束事。
- [アンカーと注釈](annotations.md): 計画が参照する要素 ID とオーバーレイ。
- [製作](fabrication.md): SVG の輪郭から実寸で作る、貫通穴のある板。
- [AI プロンプト向けの SVG](ai.md#assistants): `plan_work` を含む `docsvg mcp` のツール。
- [機能の一覧](capabilities.md): 機能表の `work_plan`。
