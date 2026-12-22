# アンカーと注釈

`docsvg manifest` は、変換した文書の部分を人やモデルが指し示せるように文書を記述します。`docsvg annotate` は、その注釈の確認・位置の特定・描画・次の版への引き継ぎを、モデルを使わずに行います。

図面にレビュー担当者が書き込むとき、モデルが提案したラベルを人が採用・却下するとき、メモを文書の版から版へ引き継ぎたいときに使います。同じ取り決めが Rust（`document_svg::sdk`）、Node.js、WebAssembly、MCP サーバーにあります。

## 始める前に {#before}

- 2.3.0 より新しい `docsvg` が `PATH` に入っていること。[インストール](installation.md#cli)を見てください。
- docsvg が変換できる文書。元文書への参照（セル ID、図形名、シートのセル）は [ID が指すもの](#ids)の形式にだけあります。それ以外の形式はページ上の位置で特定します。

## 文書を記述する {#manifest}

```bash
docsvg manifest drawing.pdf --output anchors/drawing
```

```text
indexed 1 page(s), 6 element(s) of drawing.pdf into anchors/drawing (3 files)
```

```text
anchors/drawing/
  manifest.json              元文書、変換器、全ページ
  page-0001.svg              docsvg が描いたページ
  page-0001.elements.json    ページの全要素（描画順）
```

`manifest.json` に記録されるもの:

- `sourceSha256` と `documentId`: どのバイト列を変換したか。版をまたいで同じ ID を使うには `--document-id` を渡します。
- `converter.version` と `converter.optionsDigest`。この 2 つから `renditionId` が決まり、要素 ID と枠は同じ rendition の中でだけ比べられます。
- 各ページの `width`、`height`、`viewBox` と、[座標系](#spaces)どうしの行列。
- `sourceLocators`: その形式の読み込み処理が記録した元文書への参照と、それを持つ要素の数。

`page-NNNN.elements.json` の各要素には、`elementId`（SVG の `id`）、`parentId`、`paintOrder`、`role`、`sourceId`、ページのポイント単位の `bbox`（回転した文字や画像には `quad` も）、ページ上の `transform`、`visible`、クリップ、文字なら `text` とページ本文中の `textRange` があります。文字の枠は推定値で、`approximate` が付きます。文字要素に `continuesPreviousText: true` が付くのは、原本が直前の文字要素の続きとして描いた場合だけです。同じ PDF の `TJ` 命令の次の文字列で、大きさと向きが同じ、同じベースライン上にあり、直前の文字列の終わり（フォントサイズの0.15手前から0.05先まで）から始まるものです。近い、または同じ行にあるだけの要素には付きません。取り消し線の付いた文字には `struck` が付きます。ページテキストの範囲で、`by` は `line-through`（元の形式が文字に取り消し線を付けている）か `stroke`（PDF のように別の細い線が文字の中ほどを横切っている。[`docsvg prompt`](llm-input.md) と同じ規則による推定）です。[根拠付きの答え](grounded-answers.md#checks) は取り消された数値を今の値として扱いません。

## 注釈を書く {#write}

1 つのサイドカーに 1 文書分の注釈をまとめます。各注釈は 1 ページを対象にし、同じ場所を表す 1 つ以上のセレクターを持ちます:

```json
{
  "schemaVersion": "1.0",
  "documentId": "drawing",
  "revision": 1,
  "annotations": [
    {
      "schemaVersion": "1.0",
      "id": "valve-note",
      "target": {
        "documentId": "drawing",
        "pageId": "page-0001",
        "selectors": [
          { "type": "ElementSelector", "id": "pdf-text-1-6" },
          { "type": "TextQuoteSelector", "exact": "Valve V-101" }
        ]
      },
      "body": { "kind": "label", "label": "valve", "comment": "シールを確認" },
      "origin": { "type": "manual", "author": "k.sato" },
      "review": { "status": "accepted" },
      "revision": 1
    }
  ]
}
```

| セレクター | 指すもの |
|---|---|
| `ElementSelector` `id` | 1 つの要素とその中身。 |
| `SourceSelector` `sourceId` | その元文書 ID が記録された全要素。draw.io のセル、スライドの図形、`Sheet1!B3` など。 |
| `RectSelector`、`PolygonSelector`、`PolylineSelector`、`QuadSelector`、`PointSelector` | 領域・線・点。`space` で座標系を指定します。 |
| `TextQuoteSelector` `exact`、`prefix`、`suffix` | 文字列。前後の文字列で、繰り返し現れる文字列を区別します。 |
| `TextPositionSelector` `start`、`end` | ページ本文の範囲（コードポイント単位）。 |
| `MultiRegionSelector` `selectors` | 合わせて 1 つの対象になる複数の領域。 |
| `TimeRangeSelector`、`LayerSelector` | 実験的機能。[動く SVG](#media) を見てください。 |

`origin.type` は `manual`、`ai`、`imported`、`rule` のいずれかです。モデルの提案は `provider`、`model`、`runId`、`promptVersion` を記し、`confidence` はモデルが出した値のまま保持し、`needs_review` から始まります。JSON Schema は [`schemas/1.0`](https://github.com/ryusui-hiro/document-svg/tree/main/schemas/1.0) にあります。

### 1語が複数の文字要素に分かれるとき {#split-quote}

PDF では1語を分けて描くことがあります。`TextQuoteSelector.exact` が照合するのは画面上の行ではなく、`page-NNNN.elements.json` の最上位の `text` です。文字要素は描画順に改行で区切られます。まずページ上で対象を確かめ、最初と最後の要素の `textRange` から引用範囲を調べます。位置は Unicode コードポイントを0から数え、終端は含めません。

例えば先頭の2要素が `Val` と `ve` で、合わせて `[0, 6)` なら、次の Python 3 コマンドで JSON 文字列を確認できます。

```bash
python3 -c 'import json,sys; p=json.load(open(sys.argv[1],encoding="utf-8")); print(json.dumps(p["text"][int(sys.argv[2]):int(sys.argv[3])],ensure_ascii=False))' anchors/drawing/page-0001.elements.json 0 6
```

出力された改行のエスケープも含めて `exact` に入れます。

```json
{ "type": "TextQuoteSelector", "exact": "Val\nve" }
```

この確認では、上のサイドカーのセレクターをこれ1つにし、2か所の `documentId` と `pageId` は索引の値に合わせます。`Valve` と `Val\nve` はどちらも `validate` を通り得ます。実際に一致するかは次の `resolve` で確認します。この2要素だけなら、前者は `orphaned`、後者は `resolved` です。別のセルや段をまたいで改行を削らず、描画順が引用に合わないときは確認済みの要素 ID やページ上の領域を使います。

## 注釈を確認して位置を特定する {#resolve}

```bash
docsvg annotate validate notes.json --manifest anchors/drawing/manifest.json
docsvg annotate resolve notes.json --manifest anchors/drawing/manifest.json
```

```text
valve-note Resolved on page-0001 at 158.0,284.0 16.2x65.4 pt [pdf-text-1-6]
```

`validate` は最初の 1 件だけでなく、問題のある注釈をすべて報告します。スキーマ違反、存在しないページや要素 ID、本文の末尾を越える範囲、ページ外の領域などです。`resolve` は各注釈に次のどれかを返します:

| 状態 | 意味 |
|---|---|
| `resolved` | 1 か所に見つかった。ページのポイント単位の枠と、覆う要素。 |
| `orphaned` | 見つからない。 |
| `ambiguous` | 複数の場所に見つかった（候補を列挙）、またはセレクターどうしが別の場所を指している。 |
| `stale` | 別の版や rendition で作られた。先に[引き継ぎ](#reanchor)が必要。 |
| `invalid`、`unsupported` | 形式が不正、またはこの版が読まないセレクター。 |

`docsvg annotate hit-test --manifest … --page page-0001 --x 120 --y 80` は、点の下にある要素を手前から順に一覧します。特定できない注釈があると終了コードは 1 になるので、スクリプトはそこで止められます。

## 座標系 {#spaces}

| `space` | 単位と原点 |
|---|---|
| `page-pt`（既定） | ポイント。ページの左上が原点で、y は下向き。 |
| `normalized` | ページの幅と高さに対する 0..1。 |
| `svg-user` | ページ SVG のユーザー単位。 |
| `pixel` | 描画したページのピクセル。取得したときの CSS の `width`、`height`、`devicePixelRatio` を `viewport` に渡すので、拡大率や高解像度画面で位置がずれません。 |
| `source` | 元文書そのものの座標。PDF のユーザー空間（`/Rotate` と CropBox の適用前）、入力 SVG の `viewBox` の単位、DXF の図面単位。 |

マニフェストの `sourceSpace` は、ページごとにこの座標系を表します。ページのポイントへの変換は `toPage` の行列がすべてです。`/UserUnit` のある PDF ページ（ユーザー空間の 1 単位が 1 pt ではないページ）でも、`visibleBox` はファイルに書かれたままの座標で、`unit` は `"pt"` のままです。`unit` は座標系の名目上の単位を示すラベルで、換算係数ではありません。8.5 × 11 単位で `/UserUnit 72` のページは、`visibleBox: [0, 0, 8.5, 11]`、`toPage: [72, 0, 0, -72, 0, 792]` で、大きさは 612 × 792 pt です。ポイントでの長さは `visibleBox` と `unit` だけから読まず、`toPage` を通すか、ページの `width` と `height` を使ってください。

```json
{ "type": "PointSelector", "space": "pixel",
  "viewport": { "width": 1440, "height": 1080, "devicePixelRatio": 2 }, "x": 664, "y": 1264 }
```

どの座標系を往復しても、テスト用の文書では 0.5 pt 以内で戻ります。テスト用の文書には、CropBox 付きで回転した PDF ページ、`viewBox` が 0,0 から始まらない SVG、入れ子の変換が含まれます。

## 描画と書き出し {#overlay}

```bash
docsvg annotate overlay notes.json --manifest anchors/drawing/manifest.json \
  --page page-0001 --output overlay.svg --compose
docsvg annotate export notes.json --manifest anchors/drawing/manifest.json \
  --format w3c --output notes.w3c.json
```

オーバーレイは別の SVG です。手作業の注釈は青、モデルの提案は琥珀色、未判断のものは破線で描きます。ラベルはエスケープした文字列です。`--compose` を付けるとページをそのまま下に埋め込むので、`docsvg-annotations` グループを取り除けば元の描画に戻ります。

書き出し形式は `jsonl`、`w3c`（Web Annotation）、`coco`、`yolo`（フォルダ）です。それぞれ、その形式で保持できないものを表示します。COCO と YOLO は枠とラベルだけを保持し、W3C には要素 ID や元文書 ID のセレクターがないため `docsvg:` 拡張として書き出します。

## 注釈を新しい版へ引き継ぐ {#reanchor}

```bash
docsvg manifest drawing-v2.pdf --output anchors/v2 --document-id drawing
docsvg annotate reanchor notes.json --from anchors/drawing/manifest.json \
  --to anchors/v2/manifest.json --output notes-v2.json
```

```text
valve-note Resolved by text
pump-note Orphaned by none
  what lies in the annotated region changed, so its geometry is not carried over
total-note Ambiguous by text
  text matches 2 places
  candidate on page-0001: pdf-text-1-7
  candidate on page-0001: pdf-text-1-8
```

各注釈は、確かな手がかりから順に探します。1 つの対象を指す元文書 ID、元文書由来で文字列や大きさが同じ要素 ID、文字列、最後に領域内が何も変わっていない場合の位置です。見つかった注釈は新しい版向けに書き換えて `reanchored` を記録します。`orphaned` と `ambiguous` の注釈は、人が置き直せるように元のまま残します。 デッキを[改訂](approval-decks.md#revise-annotations)したあとは、`--revised DIR` を付けると、反映済みの注釈を除いて移せます。

`docsvg annotate merge notes.json --candidates run-2.json --output merged.json` は、人が作った注釈や判断を上書きせずにモデルの再実行結果を加えます。内容が異なる提案は `conflictsWith` を付けて隣に追加します。

## ID が指すもの {#ids}

| 形式 | 元文書への参照 |
|---|---|
| PDF | ページと、描画に使ったフォント・画像・シェーディング。対象そのものではなく資源を指すので、引き継ぎには使いません。 |
| PowerPoint | 図形名と表のセル。 |
| Excel | セル（`Sheet1!B3`）、範囲、オブジェクト名。 |
| Word | 表のセルのみ。 |
| draw.io、Visio | セルと図形の ID。 |
| DXF | レイヤー。 |
| SVG 入力 | なし。位置で特定します。 |

## コードとエージェントから使う {#api}

```js
const { indexDocument, resolveAnnotations, hitTest } = require('document-svg')
const document = await indexDocument('drawing.pdf', { documentId: 'drawing' })
const resolutions = resolveAnnotations(notes, document)
const { hits } = hitTest(document, 'page-0001', 0.5, 0.5, { space: 'normalized' })
```

- **Rust:** `document_svg::sdk::index_path`、`resolve_all`、`hit_test`、`reanchor_all`、`render_overlay`、`export`。
- **Node.js:** `indexDocument`、`validateAnnotations`、`resolveAnnotations`、`hitTest`、`mapPoint`、`renderAnnotationOverlay`、`reanchorAnnotations`、`exportAnnotations`、`mergeAnnotationCandidates`。
- **WebAssembly:** 同じ関数をスネークケースで（`index_document` は PDF と Office のバイト列を読みます）。
- **MCP:** `index_document`、`validate_annotations`、`resolve_annotations`、`hit_test`、`draw_annotations`、`reanchor_annotations`。サーバーの `--root` のフォルダ内だけで動きます。

## 動く SVG {#media}

```bash
docsvg annotate media scene.svg --start 1 --end 3 --id kite
```

実験的機能です。動きと音をコードとして持つ SVG（Qwen-SVG 形式）では、`TimeRangeSelector` と `LayerSelector` で秒数と、画像・言語・動き・音のレイヤーを指せます。結果には、その範囲で表示される字幕、指定した要素の開始時と終了時の位置、静止画のプレビューで失われるものが入ります。2 つの時点のあいだの動きは調べず、スクリプトも実行しません。モデルが見たコマについての時刻付きの指摘は、`docsvg motion findings` で `TimeRangeSelector` の注釈として受け取れます。[SVG のモーションを動画としてモデルに見せる](video-read.md#findings)を見てください。

## 計測する {#bench}

```bash
python3 scripts/benchmark-annotations.py
```

`tests/fixtures/sdk` に対して `docsvg annotate bench` を実行し、明示 ID の解決精度、座標の誤差、引き継ぎの結果、範囲を限った修正で意図しない変更が起きた割合を報告します。ネットワークもモデルも使いません。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **ID は 1 つの rendition のものです。** docsvg の版や設定が変わると `renditionId` も変わり、古い rendition で作った注釈は、元文書が同じでも引き継ぐまで `stale` になります。

> [!WARNING]
> **`@` で始まる ID は位置です。** SVG の ID がない要素には、木の中の位置を表す `@0.2.1` が付きます。編集すると変わるので、文字列か領域で指してください。

> [!WARNING]
> **文字の枠は推定値です。** 字形ではなく文字サイズから求めたもので、`approximate` が付きます。1〜2 ポイントの余裕を見てください。

> [!WARNING]
> **`ambiguous` は人に聞くという意味です。** SDK は同じくらい有力な複数の場所から 1 つを選びません。呼び出す側のコードも選ばないでください。

## 関連ページ {#related}

- [コマンドライン](cli.md)：`docsvg` のすべてのサブコマンド。
- [AI プロンプト向けの SVG](ai.md)：`check` と、モデルが変えてよい編集範囲。
- [Node.js](node.md)：これらの関数が入っている Node.js パッケージ。
- [変換結果を保存して参照する](library.md)：エージェントのツールが使うライブラリ。
- [注釈セッション](sessions.md)：アプリや MCP ホストがビューアのまわりで持つ選択・判断・未保存の変更。
- [点検レシピ](inspection-recipes.md)：実演した点検を同じ種類の文書で繰り返す。
- [根拠つき回答の検証](grounded-answers.md)：モデルの答えを、引用したページ・文言・要素と主張ごとに照合する。
- [モデル間の注釈の突き合わせ](model-comparison.md)：複数のモデルの注釈を位置でそろえ、食い違いだけを人に見せる。
- [会議録画の指摘を注釈にする](meeting-remarks.md)：録画からモデルが拾った指摘を、ページはフレームで、位置は引用で決めて注釈にする。
