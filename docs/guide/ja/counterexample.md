# 図面からの反例生成

`docsvg counterexample` は、SVG に描いた場面の条件を一つずつ変え（棚の間隔、物体の位置、開始姿勢、センサーの欠落・ノイズ・遅延、速度）、各ケースを[シミュレーションテスト契約](simtest.md)で実行し、どの変更がどの期待を失敗させるかを示す再現可能なデータセットを書き出します。各ケースは図面の上に描き戻されます。

仕様は、基準の場面（図面、そこから作った simtest 契約、数値の座標枠）、変種の空間（少数の宣言的なパラメーター。スクリプトは埋め込まない）、生成した場面が満たすべき制約、モデルや人が提案したケース、失敗を縮小する探索を分けて持ちます。データセットは、作れなかった場面（`invalid`）、意図して除外した場面（`excluded`）、途中で止まった実行（`incomplete`）、成功・失敗した実行を分けて記録します。ここで実行するのは `docsvg simtest` の疑似運動学アダプターだけで、物理エンジン、ロボットの policy、ロボットは接続しません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- 図面と、そこから作った `docsvg simtest` の契約（下書きは途中で結び付け、結び付け済みのものは図面と照合します）。[図面からのシミュレーションテスト](simtest.md)を参照。
- `docsvg counterexample schema` が JSON Schema を出力します。リポジトリの [`schemas/counterexample-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/counterexample-1.0.schema.json) と同じもので、仕様、ケース、manifest、replay の報告を記述します。

## 検査、生成、replay {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 生成前に拒否する: 単位・座標枠・校正、古い図面や契約、欠けた asset
docsvg counterexample check aisle.json

# すべてのケースを生成・実行・判定し、失敗を縮小してデータセットを書く
docsvg counterexample generate aisle.json --output dataset

# 読み戻す: すべてのハッシュを照合し、各契約を作り直し、記録したトレースを判定し直す
docsvg counterexample replay dataset --svg warehouse.svg

# 別の実行系が書いたトレース（ケースごとに CASE-ID.jsonl）を判定する
docsvg counterexample replay dataset --traces runner-traces
```

### Rust

```rust
use document_svg::counterexample::{generate, parse_spec, Inputs};
use document_svg::simtest::KinematicAdapter;

let spec = parse_spec(&std::fs::read_to_string("aisle.json")?).map_err(|r| r.to_string())?;
let inputs = Inputs {
    drawing: std::fs::read("warehouse.svg")?,
    contract: std::fs::read("warehouse.json")?,
    assets: Default::default(),
};
let dataset = generate(&spec, &inputs, &KinematicAdapter::new()).map_err(|r| format!("{r:?}"))?;
println!("{} cases, {} fail", dataset.manifest.summary.total, dataset.manifest.summary.fail);
```
<!-- /tabs -->

リポジトリの fixture（`tests/fixtures/counterexample/`: 2 つの棚に挟まれパレットが置かれた倉庫の通路と `aisle.json`）で `generate` を実行すると、件数と、失敗した期待ごとの縮小済みケースとその境界を出力します。

```text
20 cases: 9 pass, 9 fail, 2 invalid, 0 excluded, 0 incomplete (18 ran); 3 shrunk
falsified reaches-goal: 3 case(s) varying x-dropout, speed; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
falsified clear-of-shelf-b: 4 case(s) varying aisle-gap, pallet-y; minimal case-0021: aisle-gap fails at 20 mm (holds at 20.5)
falsified clear-of-pallet: 2 case(s) varying pallet-y; minimal case-0022: pallet-y fails at 2 mm (holds at 1.75)
falsified never-stops: 2 case(s) varying x-dropout; minimal case-0020: x-dropout fails at 3 samples (holds at 2)
```

`generate` の終了ステータスは、データセットを書いたとき 0（失敗するケースを見つけるのが目的です）、仕様を拒否したとき 3 です。`replay` は、すべて一致したとき 0、結果や判定が異なるとき 1、ファイルや図面が変わっていたとき 3 です。

## 仕様 {#spec}

| 部分 | 内容 |
|---|---|
| `scene` | `drawing` と基準の `contract` のパス（仕様からの相対）と任意の `sha256` 固定、数値の座標枠 `frame`（`id`・`unit`・`y_axis`・`calibration`）、物理寸法のない図面のための `scale`、ほかの `assets`（ロボットのプロファイルなど）の id・パス・ハッシュ |
| `generator` | `strategy`（`one_at_a_time`・`grid`・`random`）、`seed`、random の `count`、`max_cases` |
| `parameters` | 変えるもの。それぞれ `id`・`kind`・`range`、`levels` か `steps`、任意の `resolution`、値の `unit` |
| `constraints` | `inside`（条件が領域の内側にある）と `clear`（条件がほかの条件から `min` 以上離れる）。違反した場面は `invalid`、`"on_violation": "exclude"` なら `excluded` |
| `proposals` | モデル（`ai`）や人（`person`）が提案したケースと提案者。提案された値は採用された値と分けて保ちます |
| `physics` | 求める物性。simtest のアダプターはどれもモデル化しないので、`required` のものは仕様を拒否し、任意のものは省略として記録します |
| `search` | 失敗を縮小するか、`max_trials`、`max_steps`、対象の期待 |

| 種類 | 変えるもの | 単位 |
|---|---|---|
| `translate` | 領域・進入禁止域・目標を `axis` に沿って | 座標枠の単位 |
| `gap` | `from` と `condition` の `axis` 方向の間隔（`condition` を動かす。棚の間隔） | 座標枠の単位 |
| `initial_offset` | 開始位置を `axis` に沿って | 座標枠の単位 |
| `sensor_dropout` | `channel` の読み値を `at` からその標本数だけ欠落させる | `samples` |
| `sensor_noise` | `channel` のノイズの標準偏差 | チャンネルの単位 |
| `sensor_delay` | `channel` の読み値を `at` からその秒数だけ遅らせる | `s` |
| `controller_speed` | コントローラーの巡航速度 | 座標枠の単位毎秒 |
| `run_seed` | 実行の seed | `1` |

どのケースも、すべてのパラメーターが基準値で契約が基準の契約とバイト単位で同じ基準ケースから始まります。基準値のパラメーターは何も変えません。見た目だけを変える種類はありません。各パラメーターは geometry・sensing・timing・seed のいずれかで、ケースにはどれかを記録します。

## 生成前の拒否 {#refusals}

| コード | 意味 |
|---|---|
| `unit_mismatch`、`frame_mismatch`、`calibration_mismatch` | 仕様の座標枠やパラメーターの単位が基準の契約と違う。数値は換算しません |
| `stale_document`、`stale_display`、`stale_geometry`、`stale_contract`、`stale_asset` | 図面、基準の契約、asset が、固定した revision や結び付けた revision ではない |
| `missing_asset` | 仕様が名指しした asset がない。既定値では置き換えません |
| `unsupported_parameter`、`unsupported_property` | 生成器が変えない種類（`friction` など）、場面のように動かした経路、アダプターがモデル化しない必須の物性 |
| `missing_condition`、`missing_channel`、`invalid_spec`、`too_many_cases` | 合わない参照・範囲・水準・id、`max_cases` を超えるケース数 |

基準の契約はアダプターの事前検査にも通る必要があるので、[`docsvg simtest check`](simtest.md#refusals) の拒否もすべて当てはまります。

## ケースと結果 {#cases}

ケースを実行する前に場面を検査します。制約、進入禁止域の内側にある開始位置や `reach` の目標（作りからしてタスクが不可能なので、コントローラーの失敗ではなく `invalid` な場面です）、範囲外や整数でない提案値（`proposed` として残し、採用せず、範囲に丸めません）、アダプターの事前検査です。`cases.jsonl` の各行には次を記録します。

- `values`: パラメーターごとの `base`・`adopted`・`proposed` の値、単位と効果、`varied`（変えたか）。`fixed` は基準値のままのパラメーターです。
- `changes`: 基準の契約との差分をすべて JSON Pointer と `from`・`to` で。`provenance`: 各パラメーターが作用する条件・チャンネル・項目と、SVG の `element_id` と SDK selector。
- `expected`（`pass`: 基準の契約の期待はすべて成り立つはず）と `status`: `pass`・`fail`・`invalid`・`excluded`・`incomplete`（途中で停止、または期待が unknown のまま）と `violations`。
- `run`: `origin` は `run`、実行 id、モデルが止まった位置とコントローラーの状態、トレースと結果のハッシュ。`assertions` の判定と指す要素。`falsified`: 失敗しうると示した期待。

`manifest.json` は生成・提案したケースを 1 回ずつ数え（`pass + fail + invalid + excluded + incomplete = total`）、期待ごとにも数えて、実行しなかったケースは `not_run` にします。分母から落ちるものはありません。縮小したケースは `cases.jsonl` に載りますが別に数えます。manifest には生成器（名前、版、ビルド、戦略、seed）、場面のハッシュ、環境（アダプターと参加者、試験対象の policy、物理モデルがモデル化するものと省略するもの、初期姿勢、時計、出力形式、asset、判定方法: トレースに対する契約の期待で判定し `visual_similarity` は false）、解決済みのパラメーター、反証、すべてのファイルの SHA-256 も記録します。

## 探索 {#search}

掃引の後、失敗した期待ごとに最初の失敗ケースを基準の場面に向けて縮小します。変えた各パラメーターをまず基準値に戻し、それで失敗が消えるなら、基準値と失敗した値のあいだを格子の上で二分探索します。縮小したケースには、期待がまだ失敗する値（`failing`）と失敗しなかった最も近い値（`passing`）、戻せたパラメーター、要した実行回数を記録します。二分探索は、期待が 2 つの値のあいだで 1 回だけ変わることを前提にしています。境界は格子の上で見つけたもので、唯一とは証明していません。同じ場面に縮小した 2 つの期待は 1 つのケースを共有します。

## オーバーレイ {#overlays}

`cases/CASE/overlay.svg` は、ケースの契約と実行の [simtest オーバーレイ](simtest.md#result)（変更しない図面、ケースが置いた位置で判定の色をした条件、通った経路、各期待を判定した位置）に、`docsvg-counterexample` のレイヤーを重ねたものです。動かした条件の基準の輪郭と移動先への矢印（`data-base-of`・`data-element-id`・`data-parameter`）、動かした開始位置、停止位置（`data-stop`・`data-final-state`）、ケースの状態・値・違反の見出しを描きます。invalid なケースも違反とともに描きます。`overlay.svg` は基準ケースに、すべての実行の停止位置を状態の色で、件数と境界を文字で重ねたものです。

## replay と新しい実行 {#replay}

`replay` は何も実行しません。すべてのファイルを manifest と照合し（`missing_file`、`stale_file`）、図面を記録した revision と照合し（`stale_document`）、`base.contract.json` と採用値から各ケースの契約を作り直してハッシュと差分を比べ、記録したトレースを判定し直します（`origin` は `replay`、結果のバイトを比較）。`--traces` を付けると、別の実行系がそのケースのために書いたトレースを判定します（`origin` は `external`、判定を比較）。policy やアダプターを変えた新しい実行は、独自の manifest を持つ新しいデータセットです。運動学アダプターは決定的ですが、物理ソルバーや GPU を使うアダプターはビット単位で同じトレースにならないことがあり、それは検証していません。

## 注意点 {#pitfalls}

> [!WARNING]
> ここでの pass や境界は、衝突も滑りも質量もない疑似運動学アダプターについてのものです。期待がどの描かれた条件に敏感かを示すだけで、ロボットが成功する根拠にはなりません。

> [!WARNING]
> 仕様の数値は基準の契約の座標枠で書きます。ほかの単位・座標枠・校正の仕様は拒否します。換算するなら自分で行い、そのことを明記してください。

> [!WARNING]
> モデルの提案は提案にすぎません。範囲外の値は提案値として残り、ケースは invalid になります。有効な場面へ丸めることはありません。

> [!WARNING]
> 件数には invalid・excluded・incomplete のケースも含まれます。実行できたケースの成功率だけでなく、要約全体を引用してください。

## 関連ページ {#related}

- [図面からロボット用の正解ラベル付き画像を作る](labelled-images.md): 学習用の場面、マスク、検品済みの画像。
- [失敗の仮説を試す](failure-hypotheses.md): 記録された失敗についてのモデルの仮説を、この変数で試す。
- [図面からのシミュレーションテスト](simtest.md): 各ケースを判定する契約、アダプター、期待。
- [平面図からロボットの地図へ](spatial.md): 校正した図面、座標枠、単位。
- [AI プロンプト向けの SVG](ai.md): MCP サーバーの読み取り専用の `counterexample` ツール。
- [機能の一覧](capabilities.md): 実行環境ごとにできること。
