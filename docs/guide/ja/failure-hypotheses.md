# 失敗の仮説を試す

`docsvg failure` は、記録されたロボットの走行がなぜ失敗したかについてのモデルの仮説を受け取り、一つずつシミュレーションで試し、失敗を再現したものを同じ秒の記録と並べます。

失敗した走行を見たモデルは、何が起きたかを推測できます。棚が近かった、エンコーダーが応答しなくなった、床が濡れていた、などです。ここでは、推測ごとに[反例仕様](counterexample.md)の変数を一つ挙げさせ、その変数を変えて実行します。仕様に変数がない条件は `inexpressible`（表せない）として残します。レポートが示すのは失敗を再現した条件で、原因ではありません。docsvg はモデルを呼ばず、何も送信せず、ロボットに指令も出しません。

## 始める前に {#before}

- 場面の[反例仕様](counterexample.md)。条件を変えない場面が、記録で満たされなかった期待に合格する必要があります。
- モデルが見たフレーム。[`docsvg robotlog read`](robotlog.md) が書き出したフォルダーを使います。

```bash
docsvg robotlog read run.mcap --camera /camera/image_raw/compressed --pose /amcl_pose \
  --start 9 --end 13 --fps 4 --output reads/1
```

通常の動画なら、別のツールでフレームを取り出し、同じフォルダーに `frames.json` を置きます。

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 11.0, "file": "f44.png"}]}
```

## モデルに挙げてよい変数を伝える {#context}

```bash
docsvg failure context aisle.json --read reads/1 --output context.json
```

`context.json` には、指示、変数とその単位・基準値・範囲、期待、シミュレーションが扱わないもの、フレームの秒、`answer_schema` が入ります。このスキーマは、この仕様にある変数と期待しか受け付けません。同じ図面の[ファームウェアトレース](firmware-trace.md)があれば、`--trace index.json` で操作の一覧も加えられます。モデルには、フレーム、図面、このファイルを渡します。

回答の仮説は、一つにつき一つの条件です。

```json
{"id": "dropout", "text": "The encoder stopped answering.",
 "variable": "x-dropout", "value": 5,
 "evidence": [{"frame_seconds": 11.0, "trace_id": null, "text": "It stands still."}],
 "confidence": null}
```

条件に当たる変数がなければ、`variable` と `value` を null にします。値だけ分からなければ `value` を null にします。その場合は仕様にある値を試します。

## 仮説を試す {#test}

```bash
docsvg failure test aisle.json --hypotheses answer.json --read reads/1 \
  --start 9.4 --map maps/aisle --output report
```

```text
reproduced dropout (failure_reproduced): at x-dropout = 5 samples the run fails reaches-goal and never-stops
  reaches-goal fails at 3 samples and holds at 2
  never-stops fails at 3 samples and holds at 2
  14 pair(s) of frames: report/hypotheses/dropout/comparison/side-by-side.svg
inexpressible slip (no_variable): no variable of the specification stands for this condition
not_reproduced gap (failure_absent): none of the 5 value(s) of aisle-gap tried makes the run fail reaches-goal and never-stops
1 reproduced, 1 not, 1 inexpressible, 0 untested. A reproduction is not the cause; a person decides.
```

| 結果 | 意味 |
|---|---|
| `reproduced` | この変数だけを変えた実行が、記録で満たされなかった期待のすべてに失敗した |
| `not_reproduced` | 判定できた実行はあるが、どれも再現しなかった。一部の期待だけに失敗したときは `failure_partly` |
| `inexpressible` | `no_variable`、`unknown_variable`、`outside_range`、`not_integer`、`base_value` のいずれか。実行はせず、値を範囲内に動かすこともしない |
| `untested` | 判定できたケースがない。すべてのケースが配置の制約に反した場合など |

値は、その前後の最大 2 つずつと合わせて試します。間隔は範囲の 20 分の 1 で、基準値は越えません。レポートには、期待がどの値とどの値の間で失敗し始めるかも載ります。満たされなかった期待を自分で決めるときは `--expectation ID` を使います。モデルの読み取りの代わりになります。

別の仕様や記録についての回答、契約にない期待を挙げた回答、条件を変えなくても失敗する場面は、実行前に終了コード 3 で拒否します。

## 記録と比べる {#compare}

再現した仮説には `comparison` フォルダーができます。`side-by-side.svg` では、左に記録のフレーム、右に同じ秒のシミュレーションが並びます。失敗に近いものから最大 24 組です。`scene.svg` と `motion.json` は、シミュレーションの走行を[モーションの動画](video-read.md)にしたものです。

| オプション | 加わるもの |
|---|---|
| `--start 秒` | 走行が始まった、記録の中の秒。記録の失敗がどれだけ遅いか早いかがレポートに載る。指定しなければ、二つの失敗の時点を重ねる |
| `--map DIR` | この図面から [`docsvg spatial map`](spatial.md) が作ったフォルダー。各組に、記録とシミュレーションの位置の距離が付く |

並べた組をモデルに見せ、何が違うかを尋ねることもできます。回答は、測った距離とともに人のレビュー待ちとして記録します。

```bash
docsvg failure schema --differences > differences.schema.json
docsvg failure differences report --differences differences.json --output gaps.json
```

存在しない組についての差は理由を付けて除き、終了コードは 1 になります。

## レポートを読む {#report}

| ファイル | 内容 |
|---|---|
| `report.json`、`report.md` | 仮説ごとの結果、根拠、ケース、比較 |
| `overlay.svg` | シミュレーションの経路と、`--map` があれば記録の経路を図面に重ねたもの |
| `annotations.json` | 仮説ごとの、レビュー待ちの[注釈](annotations.md)。複数のモデルの仮説は [`docsvg annotate compare`](model-comparison.md) で比べられる |
| `hypotheses/ID/dataset/` | 仮説から作った仕様とその実行。`docsvg counterexample replay` で再確認できる |
| `frames/` | 根拠や比較に使った記録のフレーム |

根拠は引き直して確かめます。`not_shown` は返したフレームにその秒がないこと、`not_in_trace` は索引にその項目がないことを示します。その場合も仮説は試します。スキーマは `schemas/failure-*-1.0.schema.json` です。

## Rust から使う {#api}

```rust
use document_svg::failure::{Outcome, Recording, Setting, test};

let recording = Recording::open(&["reads/1"], None)?;
let examination = test(&Setting { spec: &spec, recording: &recording, /* … */ }, &answer)?;
for one in &examination.report.hypotheses {
    println!("{}: {}", one.id, one.outcome.name());
}
```

`Setting` には別の `SimAdapter` も渡せます。MCP のツールはありません。

## 確認できていないこと {#unverified}

合成した失敗と作り物の回答で確かめました。実際の記録、ロボット、モデルは使っていません。

- モデルが記録から正しい変数を挙げられるか。
- カメラの映像と図面では見た目が大きく違うなかで、フレームを並べることが役に立つか。
- 組み込みの運動学アダプター以外での動作。このアダプターは接触、摩擦、荷重を扱いません。

## 注意点 {#pitfalls}

> [!WARNING]
> **再現しても、それが原因とは限りません。** センサーの欠落でも車輪の引っ掛かりでも、ロボットは同じ場所で止まりえます。何かを変える前に、両者を見分ける手がかりを探してください。

> [!WARNING]
> **再現しなくても、否定されたわけではありません。** 多くを省いたモデルで、いくつかの値を試しただけです。

> [!WARNING]
> **失敗の時点を重ねると、時間のずれは見えません。** 走行の始まりが分かるなら `--start` を指定してください。

> [!WARNING]
> **`inexpressible` は仕様の不足を示します。** 同じ条件が何度も挙がるなら、その変数を加えるか、その条件を扱えるシミュレーターを使ってください。

## 関連ページ {#related}

- [図面からの反例生成](counterexample.md): 変数と実行。
- [ロボットの記録を平面図に置く](robotlog.md): フレームと位置。
- [モデル間の注釈の突き合わせ](model-comparison.md): 複数のモデルの仮説を並べる。
- [コマンドライン](cli.md): `docsvg` のすべてのコマンド。
