# 図面からのシミュレーションテスト

`docsvg simtest` は、SVG に描いた領域・進入禁止域・目標・経路を仮想マイコンと物理モデルのためのテスト契約にし、シミュレーターに合わない契約を実行前に拒否し、実行結果を pass・fail・unknown で判定して、図面の要素に戻れる根拠を付けます。

契約は、各条件の出どころ（SVG 要素の id と図面の revision）、長さの座標枠、シナリオ（モデル、firmware、初期状態、センサーチャンネル、イベント）、期待すること、どのシミュレーターがどの seed・時間刻み・上限で実行してよいかを分けて持ちます。実行そのものは仮想時間で起きたことのトレースで、結果は人・ビューアー・CI が読める別の記録です。このリポジトリが提供するのは契約、検査、判定器、内蔵の疑似アダプターで、仮想マイコンや物理エンジンは含みません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照。
- 条件を、それぞれ固有の `id` を持つ図形で描いた SVG。領域と進入禁止域は閉じた図形、目標は円か閉じた図形、経路は線です。ルートに `mm`・`cm`・`in` で寸法が宣言されているか、縮尺を指定します。
- `docsvg simtest schema` が JSON Schema を出力します。リポジトリの [`schemas/simtest-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/simtest-1.0.schema.json) と同じもので、契約、トレースの 1 行、結果、アダプターの能力宣言を記述します。

## 結び付け、検査し、実行する {#quick}

<!-- tabs -->
### コマンドライン

```bash
# 各条件の形を名前の付いた要素から読み、図面の revision を記録する
docsvg simtest bind draft.json --svg cell.svg --output contract.json

# 実行前に拒否する: 単位、座標枠、calibration、変わった図面、未対応の入力
docsvg simtest check contract.json --svg cell.svg

# 内蔵の運動学アダプターで実行して判定する: trace.jsonl、result.json、overlay.svg
docsvg simtest run contract.json --svg cell.svg --output out

# 別のランナーが記録したトレースを判定する
docsvg simtest evaluate contract.json runner/trace.jsonl --svg cell.svg --output judged
```

### Rust

```rust
use document_svg::simtest::{bind, parse_contract, simulate, BindOptions, KinematicAdapter};

let svg = std::fs::read("cell.svg")?;
let draft = parse_contract(&std::fs::read_to_string("draft.json")?).map_err(|r| r.to_string())?;
let contract = bind(&draft, &svg, &BindOptions::default()).map_err(|r| format!("{r:?}"))?;
let (trace, result) = simulate(&contract, &KinematicAdapter::new(), Some(&svg));
println!("{} pass, {} fail, {} unknown", result.summary.pass, result.summary.fail, result.summary.unknown);
```
<!-- /tabs -->

欠測のフィクスチャで `run` を実行すると、期待ごとに 1 行と件数を出力します。

```text
Run run-a03f029c6a2f9a56: complete at 6 s virtual time (300 steps), drawing checked
pass    stops-after-dropout: the controller was in state stopped 0 s after drop (virtual time)
pass    stops-in-gap: entered sensor-gap at 1.36 s
pass    clear-of-keep-out: kept clear of keep-out for the whole run
pass    inside-cell: stayed within cell at every boundary
pass    never-arrives: the controller was never in state arrived
5 pass, 0 fail, 0 unknown
```

終了コードは、実行が完走してすべての期待が pass なら 0、fail か unknown があるか実行が partial なら 1、契約が実行前に拒否されたら 3 です。リポジトリのフィクスチャは `tests/fixtures/simtest/` にあります。`cell.svg` と 3 つの下書き、`normal.json`、`dropout.json`（センサー欠落域で位置の読みが 1 回欠け、その後 firmware が停止しなければならない）、`delayed.json`（位置の読みが 0.1 秒遅れ、厳しい `follow` がそれを捉える）です。

## 契約 {#contract}

| 部分 | 中身 |
|---|---|
| `source` | 図面のファイル名、document revision（SVG バイト列の `sha256`）、display revision（`rendition`。このコンバーターの版と既定のオプションで描いた図面の SDK rendition id）。`bind` が書きます |
| `frame` | `id`、`unit`（`mm`・`cm`・`m`・`in`）、`y_axis`（SVG と同じ `down`、または反転した `up`）、`scale`（SVG のユーザー単位あたりの座標枠単位）と `scale_status`（図面が `declared`、または `specified`）、条件が前提とする `calibration`（`id`、`version`） |
| `conditions` | `region`、`keep_out`、`target`、`path`。それぞれ `source.element_id`、座標枠単位の `geometry`、図面の source 空間での同じ形を表す SDK `selector`、任意の `tolerance` |
| `channels` | センサー（と宣言だけのアクチュエーター）チャンネル。`quantity`（`position_x`、`position_y`、`heading`）、`unit`、`range`、`interface`（`encoder0` など）、`direction`、seed 付きの `noise` |
| `scenario` | `model`（`point` か `differential_drive`、その版と上限）、`controller`（種類、firmware の名前と build、たどる経路、速度、読むセンサー、watchdog）、`initial` の状態、`events` |
| `expectations` | `reach`、`avoid`、`stay_within`、`enter`、`follow`、`state`。それぞれ `id` を持つ |
| `simulator` | 実行してよいアダプターとその版。疑似アダプターに注入する `faults` |
| `run` | `seed`、仮想の `clock`（`step`、`max_lag`）、`limits`（`duration`、`max_steps`）、既定の `tolerance` |

`bind` は[製作](fabrication.md)と同じ SVG リーダーで、すべての変換を適用して図形を読みます。領域と進入禁止域の要素は閉じていなければならず、目標は円の中心か閉じた図形の重心で、各要素は 1 本のサブパスでなければなりません。id が無い、閉じた図形が必要なのに開いている、サブパスが複数ある場合は、推測せずに拒否します。SDK selector は図面の manifest（`docsvg manifest cell.svg`）の上で解決でき、そのページは SVG のユーザー空間を source 空間として記録しているので、[注釈ツール](annotations.md)が同じ場所を示せます。

## イベント、トリガー、読み値 {#events}

イベントは 1 つのトリガーと 1 つ以上のアクションの組です。トリガーは仮想時間の同期境界（`run.clock.step` 秒ごと）でだけ調べます。

| トリガー | 発火する境界 |
|---|---|
| `at` | `time` 以降の最初の境界 |
| `enter`、`exit` | 外にいた後でモデルが領域の内側（縁を含む）にいる最初の境界、またはその逆 |
| `after` | 別のイベントから `delay` 秒以上たった最初の境界 |

同じ境界で発火するイベントは `priority` の小さい順、次に契約に並んだ順に適用し、同じ境界で別のイベントによって発火する `after` はその後に適用します。ホストが何かを受け取った順序は使いません。アクションは `set_sensor`（`samples` 回の境界のあいだ読み値を置き換える）、`delay_response`（センサーの読み値を `delay` 秒遅れて届ける）、`observe`（ラベル付きの時点を記録する）です。読み値は `{"value": 12.5, "unit": "mm"}` か `{"missing": true}` で、0 が欠測の代わりになることはありません。チャンネルと違う単位の値、範囲外の値は拒否します。

## 実行前の拒否 {#refusals}

`docsvg simtest check`、`run` と `preflight` 関数は、次の場合に契約を拒否し、何も実行しません。

| コード | 意味 |
|---|---|
| `unbound`、`invalid_contract` | 形の無い条件、重複した id、存在しない条件・チャンネル・イベントへの参照、範囲外の数値 |
| `unit_mismatch` | 座標枠・チャンネル・読み値の単位をアダプターが受け付けない、または位置チャンネルが座標枠の単位でない。長さは換算しません |
| `frame_mismatch`、`calibration_mismatch` | +y の向き、座標枠 id、calibration の版がアダプター（判定時はトレース）と違う |
| `stale_document`、`stale_display`、`stale_geometry` | `--svg` を与えたとき、図面が別の revision である、このビルドでは表示が変わる、要素の読み取り結果が変わった。結び付け直して条件を見直します |
| `unsupported_adapter`、`unsupported_model`、`unsupported_controller`、`unsupported_channel`、`unsupported_trigger`、`unsupported_action`、`unsupported_clock`、`unsupported_capability` | アダプターが宣言していない。インターフェース `can0`、アクチュエーター、ホスト時計、故障注入など |
| `out_of_range` | チャンネルの範囲外の読み値、アダプターが受け付けるより短い刻みや長い上限 |

`docsvg simtest adapters` は内蔵アダプターの宣言を出力します。モデル、コントローラー、単位、軸、チャンネルとその単位・インターフェース、トリガー、アクション、時計、刻み、上限、決定的かどうかです。

## 実行とトレース {#run}

1 つのコーディネーターが仮想時間を進めます。各境界で、発火するイベントを適用し、プラントのセンサーを読み（seed 付きのノイズ、遅延、置き換えの順に適用）、コントローラー（仮想マイコン側）に読み値を処理させて次の境界まで進め、続いてプラント（物理側）に指令を適用させて進めます。両方が境界を確定してから次の境界に進みます。停止、タイムアウト、`max_lag` を超える時計の遅れを報告した参加者があると、それを名指しした故障記録を残して実行は `partial` で終わります。片側だけが進んだ実行を完走とは報告しません。シナリオの長さより先に `max_steps` に達した場合も partial です。

トレースは JSON Lines です。1 行目はヘッダー（`run_id`、契約の id と SHA-256、seed、時計、calibration を含む座標枠、アダプターとその参加者）で、残りの行は `sample`（真の姿勢、コントローラーが見た読み値、その状態と指令）、`event`、`fault`、`end` です。各行は `run_id`、`stream`、`epoch`、`sequence`、`step`、`t` を持ちます。トレースを判定するときは、行の順ではなく `epoch` と `sequence` の順に並べ、最後の epoch だけを使い（それより前は再起動前の実行）、まったく同じ重複は捨てて数えます。同じ sequence で中身が違う記録、スキーマに無いフィールド（ホスト時刻など）、その step の仮想時刻でない `t` は拒否します。

## 結果とオーバーレイ {#result}

`result.json` は期待ごとに判定を付けます。

- `pass` か `fail`。時点（step、時刻、sequence、位置）、測った距離か遅れとその単位、関わったイベント、`sources`（条件、SVG の `element_id`、SDK selector）を伴います。
- トレースから決まらないときは `unknown`。典型的には実行が partial の場合で、故障の前に進入禁止域へ入らなかったことは pass ではありません。

結果には、実行の状態と理由、seed、アダプター、トレースの SHA-256、発火したイベントとその位置、故障、トレースの並べ直し、`measurement`（時計は仮想、`host_time` と `hardware` は false）も記録します。仮想時間で測った遅れは実機の最悪実行時間ではありません。`reproducibility` は再実行に必要なもの（同じ契約、seed、アダプターの版、docsvg のビルド）と限界を示します。point モデルは正確に丸められる演算だけを使い、differential_drive モデルはプラットフォームの `sin`・`cos`・`atan2` を使います。

`--svg` を与えると、`overlay.svg` は図面をそのまま埋め込み、その上の `docsvg-simtest` レイヤーに、各条件を最も悪い判定の色の輪郭で、モデルがたどった経路、各イベントの発火位置、各判定の根拠の点を描きます。それぞれ `data-condition`、`data-element-id`、`data-assertion`、`data-event` を持ちます。

## アダプター {#adapters}

`SimAdapter` は `Capabilities` を宣言し、契約ごとに 2 つの参加者を用意します。`Controller`（firmware。読み値を受け取り、指令を返し、仮想時刻まで進む）と `Plant`（指令を受け取り、進み、姿勢を返す）です。内蔵の `KinematicAdapter` は疑似のものです。`watchdog_samples` 回読み値が欠けると停止する経路追従コントローラーと、point または differential-drive の運動学モデルで、完走しない実行の記録を試すために `stop`、`timeout`、`lag` の故障を注入できます。

Renode のような仮想マイコンのアダプターは、External Control API を通じて `Controller` を実装します（各チャンネルの読み値を `interface` が示す周辺機器に書き、マシンを境界まで進め、アクチュエーターを読み戻す）。物理エンジンのアダプターは `Plant` を実装します。どちらもここには含まれず、検証もしていません。このリポジトリが試しているのは、契約、コーディネーターの順序、検査です。AI エージェントは `docsvg mcp` の読み取り専用ツール `simtest` で `check`、`run`、`evaluate` を使えます。

## 注意点 {#pitfalls}

> [!WARNING]
> 内蔵の運動学アダプターは、あなたの機械のシミュレーションではありません。pass が示すのは契約・条件・判定がかみ合っていることで、firmware のタイミングや物理については何も言いません。

> [!WARNING]
> `px`・`pt`・単位なしの図面には物理的な寸法がありません。`bind` に `--scale` を与えてください。寸法は推測せず、図面が変わると結び付け直すまで契約は古いものとして扱われます。

> [!WARNING]
> 仮想時間はホストの時間でも実機の時間でもありません。実機での計測は別の結果として持ってください。ホスト時刻を含むトレースは拒否します。

> [!WARNING]
> 要素にはそれぞれ固有の `id` とサブパス 1 本が必要です。グループ化や結合したパスは、推測で分けずに拒否します。

## 関連ページ {#related}

- [製作](fabrication.md): 同じ SVG リーダー、単位と縮尺の規則。
- [アンカーと注釈](annotations.md): 変換した図面の manifest、selector、座標空間。
- [AI プロンプト向けの SVG](ai.md): MCP サーバーとほかのツール。
- [機能の一覧](capabilities.md): 実行環境ごとにできること。
