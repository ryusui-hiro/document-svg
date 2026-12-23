# SVG のモーションを動画としてモデルに見せる

`docsvg motion read` は、動画を読むモデルの要求（区間・fps・サイズ・切り出し）に、動く SVG から答えます。フレームはそれぞれの時刻ちょうどで描き、区間の音も返します。動画へのエンコードはしません。

アプリ側で動画を読むモデル（GPT-6.3 Astra の `video_read` を `"execution": "client"` で使う場合など）は、どの秒をどこまで細かく見るかを自分で選び、おかしいと思った区間を高い fps で見直します。docsvg はどの秒でもブラウザーと同じように描けるので、SVG そのものをその動画にできます。[モーション文書](motion.md)付きの静止 SVG でも、アニメーションと音をコードで持つ SVG（SMIL、CSS アニメーション、`<cosine>`・`<band>` を持つ `<audio>`）でもかまいません。モデルが時刻付きで返した指摘は、人が確かめる[注釈](annotations.md)として受け取ります。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を見てください。
- 動く SVG。モーション文書付きの静止 SVG か、アニメーションやコードの音を自分で持つ SVG です。
- モデルとやりとりするには、Responses API を呼ぶ自分のアプリと[関数ツールの橋渡し](responses-api.md)。docsvg はモデルを呼ばず、キーも持ちません。

## ロゴを動画として読む {#quick}

リポジトリーのフィクスチャーに、ロゴとそのモーションがあります（`tests/fixtures/motion/`）。

```bash
docsvg motion read logo.svg logo.motion.json --metadata
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.5 --fps 4 --output read-1
docsvg motion read logo.svg logo.motion.json --start 0.5 --end 1.0 --fps 10 \
  --crop 80,40,160,80 --size 640x320 --output read-2
```

```text
logo.svg: video docsvg-03163198115f025f3abd6092 of 2 s, 240 × 120 source pixels, 10 fps (frames), no sound
logo.svg: 4 frame(s) of [0.5, 1.5) s into read-1
```

`read-1` には `frame-0001-0.500s.png` から `frame-0004-1.250s.png` と、返したものの記録 `read.json` が入ります。同じ要求は `video_read_call` が運ぶ形の JSON でも渡せます。`--request request.json` に `start_seconds`・`end_seconds`・`frames`（`fps`・`size`・`crop`）・`audio`・`video_id` を書きます。

## メタデータ {#metadata}

`--metadata`（JSON なら `--json`）は、読み手が最初に求める情報です。

| 項目 | 意味 |
|---|---|
| `video_id` | `docsvg-` と `revision` の先頭 24 桁。これをモデルに渡します。SVG・モーション・状態が変われば別の id です |
| `revision` | 素材の SHA-256、モーションの SHA-256、状態をまとめた SHA-256 |
| `duration_seconds` | モーションの状態なら `duration`。SVG なら、終わりのあるアニメーション・テロップ・音のうち最後のものが終わるまで |
| `width`・`height` | ソースの画素。`docsvg motion frames` を `--width` なしで描いたときの寸法です |
| `source_fps` | モーションの `fps`。SVG は時間軸が `continuous`（どの秒でも描ける）なので 30 |
| `loop`・`loops_forever` | ループする状態は 1 周期分です。いつまでも繰り返すアニメーションは 1 周分を数え、動画はその範囲です |
| `has_audio`・`audio` | SVG が音をコードで持つか、そのサンプリング周波数と長さ |
| `coordinates` | `source pixel`・`top-left`、ルートの `viewBox`、ユーザー単位からソース画素への対応 `user_to_source` |
| `limits` | 1 回の読み取りの上限 |

## 区間・フレーム・切り出し・サイズ {#read}

- **時刻。** 区間は、状態または文書の時間軸の始まりからの秒で `[start, end)` です。終端は描きません。フレームは `start + i / fps`（マイクロ秒に丸める）で、`end` より前のものだけです。最初のフレームは必ず `start` で、`timestamp_seconds` は狭義単調に増えます。
- **`motion frames` と同じ画素。** ソースの寸法、またはソースと同じ縦横比の幅で描いた全体のフレームは、同じ秒の `docsvg motion frames --at` とバイト単位で同じです。同じアニメーション SVG、同じ時間軸の評価、同じレンダラーを使います。
- **切り出し。** `frames.crop` はソース画素の矩形で、左上が原点です。`{x, y, width, height}` か `[x, y, width, height]` で書きます。ソースの内側でなければ断ります。勝手に詰めません。
- **サイズ。** `frames.size` は PNG の寸法です。`{width, height}`（片方を省くと、もう片方は切り出しの縦横比から決まる）、`[width, height]`、`"768x432"` のどれでも書けます。切り出しと縦横比が違うときは、引き伸ばさずに内側へ収め、余りは透明のままにします。記録の `render.content_box` が収めた位置、`render.scale` がソース 1 画素あたりのフレーム画素数です。
- **長さ。** `duration_seconds` を超える読み取りは断ります。折り返しはしません。ループする状態では `t = duration` が `t = 0` と同じ絵になるので、終端を含めません。

## 音 {#sound}

SVG が音をコードで持つとき、区間の音を `audio.wav`（モノラル 16 ビット、SVG のサンプリング周波数）で返します。ファイルのスクリプトは実行せず、`docsvg media --wav` と同じようにデコードします。最初のサンプルは `start_seconds` に最も近いサンプルで、長さは `end - start` です。音が終わった後は無音で埋めます（`silent_padding_samples`）。12.5 ms 未満の区間は音なしで返し、注記を付けます。`--no-audio`（または `"audio": false`）で音を外せます。

## 上限 {#limits}

| 1 回の読み取りあたり | 上限 |
|---|---|
| フレーム数 | 64 |
| fps | 60 |
| フレームの一辺 | 4,096 画素 |
| 1 フレーム | 8,294,400 画素（3840 × 2160） |
| 全フレームの合計 | 33,177,600 画素 |
| 音 | 60 秒 |

上限を超える読み取りは理由を添えて断り、何も書きません。勝手に縮小・短縮・間引きはしません。モーションの上限（素材とモーションの大きさ、1 フレームのメモリー）もかかります。モーション素材のスクリプトとイベントハンドラーは外し、SVG の `<script>` は実行しません。レンダラーが断る SVG（イベント属性、外部参照）は、取得も実行もせずに断ります。

## 記録と版 {#record}

`read.json` は 1 回の読み取りで返したものの記録です。時刻（日時）は持たないので、同じ素材と同じ要求からは同じバイトになります。

- `video_id`・`revision`・`source`（`asset_sha256`・`motion_sha256`・`state`）: 読んだバイトそのもの
- `request`: 求められた区間・`fps`・`size`・`crop`・`audio`
- `render`: ソースの寸法、フレームの寸法、切り出し、`content_box`、`scale`、透明な背景、docsvg の版を含むレンダラー
- `frames`: 各 PNG の `sequence`・`timestamp_seconds`・SHA-256
- `audio`: `start_seconds`・`end_seconds`・`rate`・`samples`・`silent_padding_samples`・WAV の SHA-256
- `notes`: 再現しなかったものや外したもの

`video_id` が素材の今の id と違う要求は断ります。その id を渡した後に SVG・モーション・状態が変わっています。

## 時刻付きの指摘を注釈にする {#findings}

モデルには `schemas/motion-video-findings-1.0.schema.json` の形で見たことを返させます（すべての項目が必須で、省くものは `null`。strict モードの構造化出力にそのまま使えます）。それを保存します。

```bash
docsvg motion findings logo.svg logo.motion.json --findings findings.json \
  --read read-1 --read read-2 --output annotations.json
```

```json
{"schema": "document-svg/motion-video-findings", "schema_version": "1.0",
 "video_id": "docsvg-03163198115f025f3abd6092", "revision": "0316…",
 "origin": {"provider": "openai", "model": "gpt-6.3-astra", "run_id": "run-1", "prompt_version": null},
 "findings": [{"id": "fade", "start_seconds": 0.6, "end_seconds": 0.8,
   "text": "マークが大きくなる前に文字の棒が出ている。",
   "label": "timing", "element_id": "word", "confidence": null}]}
```

- 残った指摘はそれぞれ注釈になります。セレクターはモデル自身の秒の `TimeRangeSelector` 一つ、`origin.type` は `ai`、レビュー状態は `needs_review` です。根拠には `[start, end)` に入る返したフレームと音を SHA-256 付きで並べます。
- 返したフレームも音も入らない指摘は `not_shown`、終わりより後は `outside_video`、空や逆向きは `invalid` として落とします。時刻を最寄りのフレームに動かすことはしません。
- `video_id` や `revision` が素材の今のものと違う指摘は `stale` です。何も書かず、終了コードは 1 です。`--into SIDECAR` は、同じ版のサイドカーにだけ注釈を加えます。

## Responses API から {#bridge}

[関数ツールの橋渡し](responses-api.md)が `video_read_call` 項目に答えます。

```python
video = ask({"op": "video", "path": "logo.svg", "motion_path": "logo.motion.json"})["video"]
# video["video_id"] とメタデータをモデルに渡し、応答ごとに:
answer = ask({"op": "call", "items": output})
conversation += answer["input"]          # video_read_call_output と video_metadata_call_output の項目
records += answer.get("video_records", [])
```

フレームを送るには `docsvg mcp --transport responses --send-images`、音声を送るには `--send-audio` で起動します。付けなければ、ほかのツールと同じく手元に残り、その旨を書いた 1 行を返します。

答えは OpenAI のガイドの形です。`output.frames` に `timestamp_seconds` と `image_url`（PNG のデータ URL）、`output.audio` に `start_seconds` と `audio_url`（WAV のデータ URL）が入ります。どちらを返すかは、呼び出しの `modalities` で決まります。読めないときも `completed` とし、理由を文字列で返します。`video_metadata_call` には、長さ・大きさ・fps・音声の有無を返します。橋渡しが登録していない `video_id` の `video_read_call` は `ignored` に入れ、アプリに任せます。`--call-log` があれば、タイムアウト後に送り直された呼び出しはログから答え、描き直しません。`video_records` には各読み取りの記録が入り、`docsvg motion findings` に渡せます。

## Rust と MCP から {#api}

```rust
use document_svg::motion::{Cancel, Limits};
use document_svg::motion::video::{ReadRequest, VideoLimits, VideoSource};

let source = VideoSource::open(&svg_bytes, Some(&motion_bytes), None, &Limits::default())?;
let metadata = source.metadata(&VideoLimits::default());
let (request, _ignored) = ReadRequest::from_value(&serde_json::json!({
    "start_seconds": 0.5, "end_seconds": 1.5, "frames": {"fps": 4, "size": "768x432"}
}))?;
let read = source.read(&request, &VideoLimits::default(), &Cancel::new())?;
```

`annotate_findings` と `merge_into` が `docsvg motion findings` と同じことをします。MCP では読み取り専用のツール `read_motion_video` が、`path` か `svg`、`motion` か `motion_path`、`state` と、`action` に `metadata`・`read`（要求の項目）・`findings`（`findings` と `reads` または `read_paths`）を受け取ります。何も書きません。機能表では `video_read` です。

## 確かめていないこと {#unverified}

`video_read` の公開説明から作り、その形で書いたフェイクの呼び出しで確かめました。API キーもネットワークも使っていません。自分のキーで実 API を試すキットがリポジトリにあります（[実行方法](https://github.com/ryusui-hiro/document-svg/blob/main/docs/LIVE_CONFORMANCE.md)）。キーを使った実行の記録はまだありません。

- API がガイドのとおりの項目を送り、受け取るか。ガイドには `frames.crop` の例（docsvg は `{x, y, width, height}` と `[x, y, width, height]` を読みます）と、`video_metadata_call` の例（docsvg は `call_id` と `video_id` を読みます）がありません。
- 1 回の出力に入れられるフレーム数。
- 読み手が求める最大 fps と最小区間、フレーム間隔が一定でない返し方を受け付けるか。
- 実体の動画ファイルがなく、メタデータだけで表す `video_id` を受け付けるか。
- 指摘に付く時刻がフレーム時刻とどれだけ合うか。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **フレームを描くのは docsvg の時間軸で、ブラウザーではありません。**[時間軸](ai.md#code-media)が扱わないもの（イベントによる開始、パスに沿った `animateMotion`、スクリプト）は注記に書かれ、フレームには出ません。そうした部分への指摘を信じる前に注記を読んでください。

> [!WARNING]
> **指摘は提案です。**根拠のフレームとともにレビュー待ちで保存するだけで、SVG やモーションには適用しません。何かを変える前にフレームと照らしてください。

> [!WARNING]
> **背景ノイズはファイル自身のものではありません。**`<band>` のノイズは各帯域の大きさに従いますが、ファイルのスクリプトが使う未公開の乱数列とは違うので、ブラウザーの音とはサンプル単位で異なります。

> [!WARNING]
> **アプリが送ったものは手元を離れます。**フレームと音がモデルに届くのは、アプリがリクエストに入れたときだけです。先に橋渡しの `report` で大きさを確かめてください。

## 関連ページ {#related}

- [参考動画に SVG の動きを合わせる](motion-fit.md): モデルが提案したキーフレームを動画と比べて直す。
- [SVG 素材のモーション](motion.md): モーション文書、状態、`docsvg motion frames`。
- [AI プロンプト向けの SVG](ai.md#code-media): 動きと音をコードで持つ SVG と `play_media`。
- [OpenAI Responses API から docsvg のツールを使う](responses-api.md): 橋渡し、手元を離れるもの、呼び出しログ。
- [アンカーと注釈](annotations.md): 注釈の契約、`TimeRangeSelector`、レビュー。
- [ロボットの記録を平面図に置く](robotlog.md): 同じ要求に、ロボットのカメラの記録から答える。
