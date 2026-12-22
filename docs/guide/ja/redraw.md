# 描き損じた線だけを描き直す

`docsvg redraw` は、絵、ペンプロッタ、完成写真をつなぎます。層に分けた絵から線を取り出し、描き上がりの写真を計画に重ね、モデルが「描けていない」と言った線を写真の画素で確かめます。裏付けがあった線だけを描き直す[作業の記録](work-plans.md)を作ります。

線が一本抜けると、これまでは全部を描き直すか、描き直す操作を手で選ぶしかありませんでした。docsvg はモデルを呼び出さず、機械も動かしません。

## 始める前に {#before}

- 校正済みのペンプロッタと、そのプロファイル。[作業計画](work-plans.md)を参照してください。
- カメラと、作業面の上で位置が分かっている印が四つ以上。五つあれば、測り間違いに気づけます。

## 線を取り出す {#lines}

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg redraw lines poster/layers.json --output lines.svg
```

残るのはベクターの層だけです。写真のような絵には線がなく、文字は先にアウトラインにする必要があり、切り抜きやマスクのある層は縁の外まで描いてしまいます。外した層は理由と一緒に表示します。塗った図形は輪郭を描きます。もともと線だけの SVG なら、`redraw lines` は要りません。

続いて作業を計画し、描きます。

```bash
docsvg work plan lines.svg --job job.json --profile plotter.json --output plan.json
docsvg work gcode plan.json --profile plotter.json --svg lines.svg --run run.json --output plan.nc
```

描き終えたら、`docsvg work reconcile` で機械の記録から結果を確定します。ジョブに `capture` を書くと、最後に撮影します。

## 写真を計画に重ねる {#photo}

```json
{"schema": "document-svg/redraw-photo", "schema_version": "1.0", "file": "sheet.jpg",
 "marks": [{"surface": [10, 10], "pixel": [212, 188]},
           {"surface": [410, 10], "pixel": [3810, 240]},
           {"surface": [410, 287], "pixel": [3702, 2760]},
           {"surface": [10, 287], "pixel": [190, 2690]},
           {"surface": [210, 150], "pixel": [2004, 1462]}],
 "max_residual": 4, "tolerance": 1}
```

```bash
docsvg redraw context plan.json --photo photo.json --output look
```

`surface` には印の位置をジョブの作業面と同じ単位と軸で、`pixel` には写真の中の位置を書きます。カメラは斜めでも構いません。`max_residual` ピクセルより大きくずれた印があれば受け付けません。`tolerance` は、線が計画からどれだけずれてよいかを作業面の単位で表します。

フォルダーには、真上から見た形に直した `photo.png`、同じ大きさと位置の `plan.png`、`context.json` が入ります。三つともモデルに渡してください。モデルは、抜けた線とかすれた線を `element_id` で答え、余計な線も挙げます。

## 判定して描き直す {#judge}

```bash
docsvg redraw judge plan.json --photo photo.json --answer answer.json \
  --run run.json --output again
docsvg work gcode plan.json --profile plotter.json --svg lines.svg \
  --run again/run.json --output again.nc
```

```text
svg-poly-3: to be drawn again
svg-poly-2: not taken: the photograph shows it
1 line(s) to draw again
```

docsvg は、モデルが挙げた線に沿って写真を調べ、色を周りの紙と比べます。ほかの線が通るところは除きます。

| 判定 | 意味 |
|---|---|
| `supported` | インクがあるのは線の半分未満、またはほかの線よりずっと薄い。描き直す |
| `refuted` | 写真に線が写っている |
| `cannot_tell` | 線が写真に十分写っていないか、ほかの線に近すぎる |

数値は `redraw.json` に入ります。写真では抜けているのにモデルが挙げなかった線は `not_claimed` に載せるだけで、描き直しません。自分の目で確かめてください。余計な線も判定しますが、ペンでは消せません。`--trace` に[ファームウェアの記録](firmware-trace.md)の索引を渡すと、描き直す線ごとに、そのときの記録を添えます。描き直す線がなければ終了コードは 1 です。

## Rust から使う {#api}

```rust
use document_svg::redraw::{judge, rectify};

let sheet = rectify(&plan, &photo, &photograph)?;
let (report, run) = judge(&plan, &sheet, &answer, Some(&previous))?;
```

MCP のツールはありません。JSON Schema は `docsvg redraw schema answer|photo|report` で表示できます。

## 確認できていないこと {#unverified}

斜めから、むらのある光で撮ったように作った合成写真と、作り物の回答で確かめました。実際の機械、カメラ、モデルは使っていません。

- 実際の光、紙、ペンで、どこまで見分けられるか。
- モデルがどれだけ正しく描き損じを見つけられるか。

## 注意点 {#pitfalls}

> [!WARNING]
> **描き直すまで紙を動かさないでください。** 紙が機械に対して動いても docsvg には分かりません。線は元の線の隣に描かれます。

> [!WARNING]
> **薄いペンの線は、抜けたと判定されることがあります。** インクが紙と見分けられる必要があります。影のない均一な光で撮り、描き直す前に数値を確かめてください。

> [!WARNING]
> **G-code は動かす前に確かめてください。** 機械の範囲はプロファイルと照らし合わせますが、台の上に何があるかは分かりません。

## 関連ページ {#related}

- [作業計画](work-plans.md): 計画、シミュレーション、途中からの再開。
- [画像から作るレイヤー素材](layered.md): 一枚の絵を層に分ける。
- [図面の要素とファームウェアのトレース](firmware-trace.md): 線を描いたときの機械の動作。
