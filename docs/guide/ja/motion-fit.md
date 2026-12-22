# 参考動画に SVG の動きを合わせる

`docsvg motion fit` は、手元の SVG の[モーション](motion.md)を参考動画に近づけます。モデルがキーフレームを提案し、docsvg が動画のフレームと同じ秒の SVG を描いて差を測り、差の大きい秒をモデルに返します。

「この動画のように動かしたい」と思っても、これまではキーフレームを手で書くしかありませんでした。変えるのは動きだけで、図はそのまま使います。動画から図形を組み立て直すことも、動画のデコードも、モデルの呼び出しもしません。

## 始める前に {#before}

- 動かしたい部分に `id` が付いた、静止した SVG。
- 参考動画から取り出した PNG のフレームと、それぞれの秒を書いた `frames.json` を入れたフォルダー。取り出しには ffmpeg などを使います。

```bash
mkdir reference
ffmpeg -i walk.mp4 -vf fps=10 reference/f%03d.png
```

```json
{"schema": "document-svg/failure-frames", "schema_version": "1.0",
 "recording_sha256": "…64 hex digits…",
 "frames": [{"timestamp_seconds": 0.0, "file": "f001.png"},
            {"timestamp_seconds": 0.1, "file": "f002.png"}]}
```

`recording_sha256` は動画ファイルのハッシュです。まとめて読むのは 512 フレームまでです。

## 最初の回 {#start}

```bash
docsvg motion fit round logo.svg --reference reference --output r0
docsvg motion fit context logo.svg r0/motion.json --reference reference \
  --previous r0 --output context.json
```

モーションを渡さなければ、参考動画と同じ長さ（または `--duration`）で静止したモーションから始めます。あれば SVG の次に書きます。モデルには `context.json` と参考動画のフレームを渡します。`answer_schema` は、SVG にある要素しか受け付けません。

```json
{"schema": "document-svg/motion-fit-answer", "schema_version": "1.0",
 "motion_sha256": "…", "revision": "…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "tracks": [{"target": "mark", "property": "translate", "keyframes": [
   {"time": 0, "value": [0, 0], "easing": "ease-in-out"},
   {"time": 1, "value": [80, 0], "easing": "linear"}]}],
 "observations": [{"element_id": "mark", "seconds": 0.5, "center": [0.375, 0.5]}]}
```

トラックは、同じ要素の同じ属性のものと置き換わります。空ならそのトラックを消し、書かなかったものは残します。

## 差を測る {#round}

```bash
docsvg motion fit round logo.svg r0/motion.json --reference reference \
  --previous r0 --answer answer.json --output r1
```

```text
0.5 s: error 0.143, structure 0.857
0.6 s: error 0.121, structure 0.879
round 1: error 0.064 over 11 frame(s), best is round 1
```

| ファイル | 内容 |
|---|---|
| `motion.json` | この回のモーション |
| `fit.json` | フレームごとの差、差の大きい秒、これまでの経過、いちばん良かった回 |
| `drawn-0.500s.png` | 差の大きい秒の SVG。参考動画のフレームと並べてモデルに見せる |
| `annotations.json` | 差の大きい秒の[注釈](annotations.md)。人の確認待ち |

参考動画のフレームは複製しません。記録に残るのは秒とハッシュだけです。

新しいフォルダーを `--previous` に渡して、`context` と `round` を繰り返します。やめどきは記録の `stop` で分かります。差の平均が `--within`（0.02）以下になれば `within`、`--max-rounds`（8）回に達すれば `max_rounds`、最良の回より良くならないまま 3 回続けば `no_improvement` です。最後の回が最良とは限らないので、最良の回の `motion.json` を使ってください。終了コードが 0 になるのは `within` のときだけです。

## 動画と見た目が違うとき {#position}

`--by picture` は二つの絵の構造を比べます。色、背景、画風が違うと、この値は当てになりません。その場合は `--by position` を使います。モデルが見た各要素の中心（`observations`）と、docsvg が描いた中心との距離を、SVG の対角線に対する割合で表します。

```bash
docsvg motion fit round logo.svg --reference reference --by position \
  --start 2.4 --crop 0.25,0.25,0.5,0.5 --answer answer.json --output r1
```

`--start` は動画の中で動きが始まる秒、`--crop` は図が写っている範囲で、フレームの幅と高さに対する割合で書きます。見た位置は次の回にも引き継ぎます。

## Rust から使う {#api}

```rust
use document_svg::motion::fit::{Setting, fit};

let made = fit(&Setting { motion: &motion, reference: &recording, /* … */ }, Some(&answer), &cancel)?;
println!("{} {:?}", made.record.error, made.record.stop);
```

MCP のツールはありません。スキーマは `schemas/motion-fit-answer-1.0.schema.json` と `schemas/motion-fit-1.0.schema.json` です。

## 確認できていないこと {#unverified}

キーフレームが分かっている合成の参考動画と、作り物の回答で確かめました。実際の動画とモデルは使っていません。

- モデルが、動画の中の位置と秒をどれだけ正確に読めるか。
- 実際の動画で何回かかり、費用がいくらになるか。

## 注意点 {#pitfalls}

> [!WARNING]
> **差が小さくても、同じ動きとは限りません。** 小さな部分が動いても絵はあまり変わらず、フレームとフレームの間は測っていません。速く動くところはフレームを増やし、できたものを目で確かめてください。

> [!WARNING]
> **位置で比べるときは、モデルの読み取りをそのまま使います。** 動画の中の位置は、モデルが見たものです。比べるのは中心だけで、回転と拡大は比べません。

> [!WARNING]
> **参考動画は他の人のものかもしれません。** 使ってよいか、モデルに送ってよいかを、始める前に確かめてください。

## 関連ページ {#related}

- [SVG 素材のモーション](motion.md): モーションの形式と書き出し。
- [SVG の動きを動画としてモデルに見せる](video-read.md): 結果の好きな秒をモデルに見せる。
- [アンカーと注釈](annotations.md): 差の大きい秒を確認する。
