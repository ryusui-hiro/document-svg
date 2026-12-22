# 実演から作業カードの下書きを作る

`docsvg demonstration` は、人が作業をやって見せた録画からモデルが読み取った手順を受け取り、一つずつ文書と平面図に照らして確かめ、[作業カード](work-cards.md)と[行動スケッチ](action-sketches.md)の下書きにします。

カードを書くより、やって見せるほうが早いことはよくあります。モデルは、手順がいつ始まり終わるか、何をどこへ動かすかを答えられます。しかし、その手順が許されるかは決められません。そこで、物、場所、上限は先に人が書き、モデルが挙げた引用はすべて文書で引き直し、確かめられなかったものは安全保留で止めます。docsvg はモデルを呼ばず、何も送信せず、ロボットに指令も出しません。人の動きから学習することもありません。

## 始める前に {#before}

- 作業の文書。竣工図や作業標準など、docsvg が変換できる形式のもの。
- モデルが見たフレーム。別のツールで動画から取り出し、同じフォルダーに `frames.json` を置きます。[`docsvg robotlog read`](robotlog.md) が書き出したフォルダーも使えます。
- 立入禁止の領域を確かめるなら、[セルの地図](spatial.md)と、カメラの平面キャリブレーション（`docsvg sketch resolve --planar` が読むファイル）。二つは同じ座標系である必要があります。

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 1.5, "file": "f03.png"}]}
```

## 挙げてよいものを決める {#setup}

```json
{"schema": "document-svg/demonstration-setup", "schema_version": "1.0",
 "card_id": "tray-demo", "title": "Kit parts into tray T-1", "camera_id": "top-camera",
 "documents": [{"role": "drawing", "document_id": "DWG-T1"},
               {"role": "procedure", "document_id": "WS-12"}],
 "objects": [{"id": "P-101", "label": "Bracket", "kind": "part",
   "properties": {"mass": {"value": 120, "unit": "g",
     "source": {"document": "drawing", "quote": "P-101 mass 120 g"}}}}],
 "locations": [{"id": "T-1/A", "label": "Slot A",
   "source": {"document": "drawing", "quote": "Slot A"}}],
 "limits": [{"id": "max-payload", "parameter": "mass", "op": "at_most",
   "value": 0.5, "unit": "kg", "actions": ["pick", "place", "move"],
   "source": {"document": "procedure", "quote": "Max payload 0.5 kg"}}]}
```

物、場所、上限には、文書のどこに書かれているかを付けられます。引用は文書で引き直し、数値も引用の中にある必要があります。どちらかがなければ終了コード 3 で止まります。文書が複数ページなら `page` も書きます。上限は、物の属性、手順が挙げたパラメーター、または `duration`（録画の中でその手順にかかった秒数）と比べます。上限を決めるのはこのファイルだけで、モデルの読み取りは使いません。

```bash
docsvg demonstration context tray.setup.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf --output context.json
```

`context.json` には、指示、挙げてよいもの、フレームの秒、それ以外を受け付けない `answer_schema` が入ります。モデルには、このファイル、フレーム、文書を渡します。回答の手順は次の形です。

```json
{"id": "place-1", "text": "Puts the bracket into slot A.",
 "start_seconds": 2.0, "end_seconds": 3.0,
 "action": "place", "object": "P-101", "destination": "T-1/A", "parameters": [],
 "grounds": [{"text": "The robot may lift this much.", "document": "procedure",
   "quote": "Max payload 0.5 kg", "page": 1, "values": [{"value": 0.5, "unit": "kg"}]}],
 "sketch": {"frame_seconds": 2.5, "object_box": [0.1, 0.4, 0.2, 0.5],
   "destination_box": [0.4, 0.4, 0.5, 0.5], "arrow": {"from": [0.15, 0.45], "to": [0.45, 0.45]}},
 "confidence": null}
```

座標は、フレームの幅と高さに対する割合です。人の動作が作業カードのどの動作にも当たらなければ、`action` を null にして言葉で残します。

## 下書きを作る {#draft}

```bash
docsvg demonstration draft tray.setup.json --steps answer.json --read frames \
  --doc drawing=tray.svg --doc procedure=ws12.pdf \
  --planar plane.json --map maps/cell --clearance 0.05 --output draft
```

```text
drafted pick-1 (1-2 s, pick)
unconfirmed place-1 (2-3 s, place)
  number_mismatch: …
rejected place-2 (4-5 s, place)
  keepout: its sketch reaches the keepout area press
draft card: draft/card.json
1 drafted, 1 unconfirmed, 0 unmapped, 1 rejected. Nobody has reviewed this; the card does not run until a person approves it.
```

| 状態 | 意味 |
|---|---|
| `drafted` | 引用と数値が見つかり、上限を超えず、スケッチが立入禁止の領域にかからない。それでも提案のまま |
| `unconfirmed` | 確かめられないことがある。引用がない、数値が違う、その秒のフレームがない、スケッチがキャリブレーションの範囲外、など。保留 `confirm-手順` を付けてカードに載せる |
| `unmapped` | 作業カードの動作に当たらない、または一覧にない物や場所を挙げている。カードには載せず、人に任せる |
| `rejected` | 上限を超えている、またはスケッチが立入禁止の領域にかかる。理由を付けて外し、スケッチも rejected にする |

外した手順より後の手順は、すべて `gap-手順` で止まります。抜けた手順がないと意味をなさないことがあるためです。`--planar` と `--map` がなければ場所を確かめられないので、つかむ・置く・動かす手順はすべて `keepout-not-checked` で止まります。

終了コードは、すべての手順が下書きになれば 0、ならない手順があれば 1、別の設定や録画についての回答などで拒否したときは 3 です。

## 人が確かめる {#review}

| ファイル | 内容 |
|---|---|
| `card.json`、`card.spec.json` | 下書きのカードと、下のサイドカーから同じカードを作り直せる仕様 |
| `sketches/手順.json`、`.svg`、`.png` | モデルの提案としてのスケッチ、それをフレームに重ねた図、そのフレーム |
| `annotations/役割.json` | 文書ごとの、見つかった引用と各手順の場所。録画の秒が付き、[レビュー](annotations.md)待ちの状態 |
| `report.json`、`report.md` | 手順ごとの結果と理由 |

人がこの内容を承認するまで、`docsvg workcard run` はカードを拒否します。保留の付いた手順は、保留を解除するまで実行されません。

```bash
docsvg workcard review draft/card.json submit --by alice
docsvg workcard review draft/card.json approve --by bob --doc drawing=tray.svg --doc procedure=ws12.pdf
docsvg workcard sign-off draft/card.json --role operator --by carol --hold confirm-place-1
```

モデルが間違えたところは、カードを直接直してください。スケッチは [`docsvg sketch import`](action-sketches.md) で直せます。

## Rust から使う {#api}

```rust
use document_svg::demonstration::{Ground, Setting, draft};

let ground = Ground::open(calibration, map_folder, 0.05)?;
let made = draft(&Setting { setup: &setup, recording: &recording, ground: Some(&ground), /* … */ }, &answer)?;
for step in &made.report.steps {
    println!("{}: {}", step.id, step.status.name());
}
```

MCP のツールはありません。スキーマは `schemas/demonstration-*-1.0.schema.json` です。

## 確認できていないこと {#unverified}

合成した実演と作り物の回答で確かめました。実際の録画、モデル、カメラ、ロボットは使っていません。

- モデルが分ける手順の細かさが、作業カードの手順と合うか。
- 人の動作が六つの動作に当てはまるか。当てはまらないものは人に任せます。
- モデルが描く枠が、物の位置とどれだけ合うか。

## 注意点 {#pitfalls}

> [!WARNING]
> **drafted は正しいという意味ではありません。** 引用が文書にあり、挙げた上限を超えていないという意味です。人が実際にした動作か、させてよい動作かは、確かめる人が判断します。

> [!WARNING]
> **スケッチは、キャリブレーションした平面の上にあるものとして扱います。** 平面より高いものは、実際よりカメラから遠くに見えます。`--clearance` で余裕を取ってください。`clear` は衝突の確認ではありません。

> [!WARNING]
> **確かめるのは、挙げた上限だけです。** 作業標準にあっても設定に書かなかった上限は、見落とします。

> [!WARNING]
> **録画には人が写っています。** フレームと `sketches/` には顔や職場が残ります。モデルに送る前、下書きを共有する前に、送ってよいかを決めてください。

## 関連ページ {#related}

- [ロボット作業カード](work-cards.md): カードの承認、署名、実行。
- [行動スケッチ](action-sketches.md): スケッチとキャリブレーション。
- [根拠付き回答の検証](grounded-answers.md): 引用と数値の引き直し方。
- [失敗の仮説を試す](failure-hypotheses.md): そのあとロボットの走行が失敗したとき。
