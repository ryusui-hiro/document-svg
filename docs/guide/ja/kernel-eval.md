# kernel の品質とコスト

`docsvg kernel-eval` は、曲線の分割、単純化、パスデータの圧縮、描画といった小さな図形処理 kernel を SVG のケースに対してパラメーターを振りながら実行し、それぞれの出力を独立した基準と比べ、実行ごとのコストを数え、その兼ね合いを表と Pareto front にまとめます。候補 kernel は同じケースで基準 kernel と比較し、品質を先に判定します。出力が悪くなったぶん安くなっただけの候補は不合格です。

docsvg が数えるコストは決定的な値です。入出力の点・線分の数、バイト数、ピクセル数、計装した kernel では抽象命令数と割り当て回数です。どの CPU のサイクルや時間でもありません。実機、エミュレーター、または llvm-mca のような静的解析器の数値は、利用者が書いたトレースから取り込み、種類ごとに分けて保存します。docsvg がそれらを測ったり確かめたりすることはありません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- ルート要素で大きさを `mm`、`cm`、`in` で宣言した SVG のケース。宣言のないケースには計画でスケールを指定します。大きさを推測することはありません。
- `docsvg kernel-eval schema` で JSON Schema を表示できます。リポジトリの [`schemas/kernel-eval-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/kernel-eval-1.0.schema.json) と同じもので、計画、レポート、比較、計測トレースの 2 種類の行を記述しています。

## 計画を実行する {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 組み込みの kernel とそのパラメーター
docsvg kernel-eval kernels

# すべての kernel をすべてのパラメーター点・ケースで実行: report.json と pareto.svg
docsvg kernel-eval run plan.json --output out

# 外部で測った数値 (JSON Lines) を取り込む。別の build や revision は拒否する
docsvg kernel-eval import out/report.json trace.jsonl --output out/measured.json

# 候補と基準を品質優先で比べる (不合格なら終了ステータス 1)
docsvg kernel-eval compare out/report.json --base-kernel flatten.uniform@1 --candidate-kernel flatten.adaptive@1
```

### Rust

```rust
use document_svg::kernel_eval::{chart, compare, evaluate, to_json};

let plan = std::fs::read_to_string("plan.json")?;
let report = evaluate(&plan, std::path::Path::new(".")).map_err(|r| format!("{r:?}"))?;
std::fs::write("report.json", to_json(&report))?;
std::fs::write("pareto.svg", chart(&report))?;
let verdict = compare(&report, &report, Some("flatten.uniform@1"), Some("flatten.adaptive@1"))
    .map_err(|r| format!("{r:?}"))?;
println!("{}: {}", verdict.status, verdict.reasons.join("; "));
```
<!-- /tabs -->

リポジトリの fixture の計画で `run` を実行すると、行ごとに 1 行と front が表示されます。密な曲線のケースでは次のようになります。

```text
row                                          status  accept  hausdorff_mm  area_err  iou       topo  points  ops    ...
flatten.adaptive@1/dense/tolerance=0.02      ok      pass    0.016324      0.000284  0.999094  0     576     18088
flatten.adaptive@1/dense/tolerance=0.05      ok      pass    0.039532      0.000713  0.997803  0     368     11848
flatten.adaptive@1/dense/tolerance=0.2       ok      fail    0.183673      0.002191  0.992165  0     188     6448
flatten.uniform@1/dense/steps=8              ok      fail    0.063195      0.000544  0.995082  0     228     8992
flatten.uniform@1/dense/steps=16             ok      pass    0.024902      0.000130  0.998615  0     452     17952
front flatten / dense: flatten.uniform@1/dense/steps=2, …, flatten.adaptive@1/dense/tolerance=0.005
  recommended: flatten.adaptive@1/dense/tolerance=0.05
```

終了ステータスは成功で 0、`compare` が候補を不合格にしたとき 1、計画・トレース・比較が拒否されたとき 3 です。拒否されたときは何も実行・取り込み・順位付けしません。fixture は `tests/fixtures/kernel-eval/` にあります。小さな円、境界付近のケース (浅い曲線、粗い設定より細い sliver、退化した曲線)、細かい波の密なケース、座標が非有限値にあふれるケース、取り込みを試すための架空の数値のトレース 2 本です。

## 計画 {#plan}

| 部分 | 内容 |
|---|---|
| `unit` | `mm`、`cm`、`m`、`in`。計画とレポートの長さはすべてこの単位です。別の単位の長さは変換せず拒否します |
| `reference` | 基準形状の精度 `flatten_tolerance` と、基準ラスターの 1 ピクセルの辺 `raster_pitch` |
| `cases` | `id`、`purpose`、SVG (計画と同じ場所のファイル `svg` か `svg_inline`)、その `sha256` (文書 revision)、評価する `elements` (省略時はすべての path。id のない path は `#N`)、物理的な大きさを宣言しない図面の `scale` |
| `kernels` | `id`、`version`、省略可能な `expected_build`、各パラメーター (`tolerance`、`steps`、`epsilon`、`precision`、`pitch`) の値と単位の `sweep` |
| `acceptance` | `max_hausdorff`、`max_area_error_ratio`、`max_length_error_ratio`、`min_raster_iou`、`max_topology_changes` |
| `objectives` | 既定が合わないときの、family ごとの front の品質指標とコスト指標 |
| `measurement` | 取り込んだ行に必要な `min_samples` と、中央値からどれだけ離れた標本を外れ値として列挙するかの `outlier_mad` |

## kernel {#kernels}

組み込みの kernel は、docsvg がすでに実行しているコードを呼びます。

| kernel | コード | パラメーター | カウンター |
|---|---|---|---|
| `flatten.adaptive` | fabrication の読み取りの分割 (`src/fabrication/extract.rs`) | `tolerance` | 計装した twin |
| `flatten.uniform` | SVG 読み取りの固定ステップの Bézier 標本化 (`src/svg/geometry.rs`) | `steps` | 計装した twin |
| `flatten.work_ir` | 作業 IR の物理許容差での分割 (`src/work_ir/geometry.rs`) | `tolerance` | 入出力のみ |
| `simplify.rdp` | ラスタートレースの Douglas-Peucker 単純化 (`src/vectorize/contour.rs`)。閉じた subpath の基準折れ線に適用 | `epsilon` | 計装した twin |
| `compact.path_data` | SVG 書き出しのパスデータ圧縮 (`src/svg/compact.rs`)。読み戻して分割してから判定 | `precision` | 入出力のみ |
| `raster.resvg` | レンダラー。ピクセルピッチで描画し、基準ピッチでの自身の描画と比べる | `pitch` | 入出力のみ |

同じ family の kernel は同じ処理を行い、同じ front を共有します。ほかの kernel は Rust の `Kernel` trait で追加でき (`evaluate_with` が一覧を受け取ります)、同じケースと同じ基準で評価されます。

## 品質 {#quality}

基準はどの kernel でもありません。各 Bézier を、制御点が弦から `reference.flatten_tolerance` 以内に収まるまで半分に分けるので、曲線は基準の折れ線からその距離以内にあります。各行は要素ごとと全体で次を記録します。

- `hausdorff`: 出力と基準の双方向の最大距離 (計画の単位) と、それが起きた要素。`max_deviation` は出力の頂点からの距離だけです。
- 閉じた subpath の `area_error_ratio` と `length_error_ratio`。
- `topology_changes` とその内容: 輪がつぶれた、向きが反転した、基準にない自己交差がある、subpath が失われた・増えた。
- `raster_iou`: 閉じた出力と基準を `raster_pitch` の格子で塗った (nonzero) ときの IoU。`raster.resvg` では基準描画との IoU。
- 非有限の座標数 `non_finite` と、基準が分解できる最小距離 `resolution`。

測っていない値は 0 ではなく `null` です。各行は `acceptance` に対して `pass`、`fail`、`unknown` となり、満たさなかった制限を列挙します。すべての要素が満たしたときだけ合格なので、悪い要素 1 つが平均で埋もれることはありません。

## コスト {#cost}

| カウンター | 意味 |
|---|---|
| `points_in`、`segments_in`、`points_out`、`segments_out`、`bytes_in`、`bytes_out`、`pixels` | 入出力の量 |
| `ops` | 種類別の抽象命令数 (add、mul、div、sqrt、trig、cmp、conv、store)。どれも 1 と数えます (`docsvg-abstract-ops-1`) |
| `allocations`、`allocated_bytes` | twin での Vec の拡張 |

計装した twin は、kernel の演算を式ごとに写し、数えながら計算するものです。各行で kernel と並べて実行し、出力をビット単位で比べます。`twin_verified` は一致したかどうかで、一致したときだけ数を報告します。`io_only` の kernel は入出力だけを数えます。コストは要素ごとに数えます (`per_element`、`attribution: exact`)。レンダラーは図面全体を処理します (`whole_document`)。

## front {#fronts}

family とケースごとに、品質とコストの両方で他の行に負けない行が front です (既定は Hausdorff 対抽象命令数。圧縮はバイト数、描画は IoU の損失対ピクセル数)。全ケースの front は、パラメーター点ごとにコストを合計し、最も悪い品質を採ります。`recommended` は合格する行のうち最も安い行です。`pareto.svg` は front ごとに、合否で色分けした点 (`data-row` で行を指す) と front の線を描きます。

同じ計画と同じ build からは、同じ `report.json` と `pareto.svg` がバイト単位で得られます。`digest` は digest を空にして書いたレポートの SHA-256 で、書いた後に変更されたレポートは読み込み時に拒否します。

## 外部の計測 {#external}

トレースは JSON Lines です。1 行目がヘッダー、残りの各行がレポートの 1 行に対する 1 標本です。

```json
{"record":"header","format":"document-svg/kernel-trace","version":"1.0","kind":"measured","kernel":"flatten.adaptive","kernel_version":"1","build_id":"fw-2f9c","target":{"cpu":"cortex-m4","isa":"thumbv7em","compiler":"rustc 1.90","flags":"-C opt-level=3"},"clock":{"id":"dwt-cyccnt","hz":168000000},"instrument":"DWT CYCCNT","code_size_bytes":1184,"metrics":[{"name":"cycles","unit":"cycles"}]}
{"record":"sample","case":"dense","case_sha256":"90c5…","parameters":{"tolerance":0.02},"iteration":1,"warmup":false,"status":"ok","values":{"cycles":41120}}
```

`kind` は `measured` (実機)、`virtual` (エミュレーターや仮想 MCU)、`static_estimate` (静的解析) のいずれかで、別々の集合として保存し、1 つの数値に混ぜることはありません。静的推定は `tool`、版、`cpu_model`、`model_supported` を記します。対応モデルのない CPU は理由付きで `unsupported` と記録し、別の CPU のモデルで代用しません。指標の単位は `cycles`、`instructions`、`ns`、`us`、`ms`、`bytes` で、そのまま保存します。

各行は成功した標本をすべて反復順に保持し、最小・中央値・p90・最大・中央絶対偏差を求め、外れ値を位置で列挙し、warm-up、失敗、timeout を数えます。標本が `min_samples` より少ない行は `insufficient`、1 つもない行は `failed` です。要素ごとにコストを数えた行では、測った呼び出し全体を各要素の作業量の比率で分けた推定値を、測定の最小・最大による `low` と `high`、配分していないものについての注記とともに返します。

ハーネスの作り方の例: 対象向けに kernel を build し、レポートの各行のケースとパラメーターをサイクルカウンター (DWT CYCCNT など) や `perf stat` で測りながら実行し、反復ごとに 1 標本を書きます。あるいは対象の `-mcpu` で kernel のループに `llvm-mca` をかけ、その推定を書きます。ここではどれも実行・検証していません。fixture のトレースは取り込みのテスト用の架空の数値です。

## kernel の比較 {#compare}

`compare` は基準のレポートと候補のレポート (同じファイルでもかまいません) と、それぞれの kernel を受け取ります。パラメーターが同じ kernel は行ごとに組にします。同じ family の別の kernel は品質を揃えて比べます。基準の各行に対し、品質指標が同等以上でトポロジー変化が多くない候補の行のうち最も安いものを選びます。各組の判定は次のとおりです。

| 判定 | 意味 |
|---|---|
| `improved` | 品質を落とさずに安い |
| `unchanged`、`costlier` | 品質は同じで、コストが同じか高い |
| `lower_quality`、`faster_but_lower_quality` | 何を節約していても、どこかの品質が悪い |
| `fails_acceptance` | 基準が満たす制限を満たさない |
| `no_candidate_at_this_quality`、`unpaired` | 基準と比べる候補の行がない |

品質を落とす判定もコストが上がる判定もないときだけ `accepted`、すべて変わらないときは `no_change`、それ以外は `rejected` です。組の外部数値は、種類・対象・クロック・ツール・計測器が同じで両方 `ok` のときだけ順位付けします。そうでなければ `comparable` を false として理由を示し、コードサイズは並べて表示します。

## 拒否 {#refusals}

| コード | 意味 |
|---|---|
| `invalid_plan`、`invalid_trace`、`invalid_report` | この形式の文書でない、id の重複、範囲外の値、書いた後に変更されたレポート |
| `stale_case` | SVG が計画の `sha256` と別の revision |
| `unit_mismatch`、`unit_undeclared`、`unsupported_unit` | 別の単位の長さや指標、宣言された大きさと計画のスケールの食い違い、大きさがまったくない |
| `unknown_kernel`、`kernel_version_mismatch`、`build_mismatch` | この docsvg (またはレポート) にない kernel・版・build。別の build のトレースはレポートに混ぜません |
| `unknown_parameter`、`missing_parameter`、`unknown_element`、`unknown_case`、`parameters_mismatch` | kernel、図面、レポートの行と合わない名前 |
| `case_revision_mismatch`、`plan_mismatch`、`reference_mismatch`、`counter_model_mismatch`、`family_mismatch`、`no_common_case` | 同じ入力・基準・カウンターモデルで実行されていない 2 つ |
| `conflicting_duplicate` | 同じ反復が別の内容で 2 回ある |

AI エージェントは `docsvg mcp` の読み取り専用ツール `kernel_eval` で `run`、`compare`、`import` を使えます。結果を返すだけで何も書き込みません。

## 注意点 {#pitfalls}

> [!WARNING]
> 抽象命令数はサイクル数ではありません。同じ数の 2 つの kernel が実際の CPU では大きく違う速さで動くことがあります。確かめるには計測を取り込み、同じ対象でだけ比べてください。

> [!WARNING]
> 基準が分解できるずれは `reference.flatten_tolerance` までです。それより細かく設定した kernel は完璧に見えます。基準は振る範囲より 1 桁細かくしてください。

> [!WARNING]
> `raster.resvg` は線を含めて図面全体を描画しますが、ほかの kernel は選んだ要素の塗りで判定します。ラスターのケースは塗りの図形にしてください。

> [!WARNING]
> トレースは書かれたとおりに受け取ります。docsvg はレポートと合うか (kernel、版、build、ケースの revision、パラメーター、単位) を確かめますが、数値が正しいかはわかりません。

## 関連ページ {#related}

- [加工](fabrication.md): `flatten.adaptive` の元になる SVG 読み取りと分割。
- [作業計画](work-plans.md): `flatten.work_ir` の元になる作業 IR。
- [シミュレーションテスト](simtest.md): 図面からの仮想時間の実行とトレース。
- [対応状況](capabilities.md): 各ランタイムでできること。
