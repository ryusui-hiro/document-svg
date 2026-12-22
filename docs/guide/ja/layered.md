# 画像から作るレイヤー素材

docsvg は、モデルが生成したポスターやアイコンのような 1 枚の画像を、編集できるレイヤー素材にします。文字はテキストとして、商品や装飾は透過画像かベクターの部品として、背景は独立したレイヤーとして扱います。部品ごとに移動・非表示・再配色・文字の差し替えができ、1 つの部品だけを取り出し、SVG・PNG・Office に書き出せます。

レイヤーは JSON のレイヤー文書に記録します。元画像はハッシュで参照し、変更しません。各レイヤーには由来を記録します。元文書のグループから取ったものか、モデルや規則が推定したものか、補完して描いたものか、トレースしたものかです。どの書き出しも、画像のまま残るレイヤーを報告します。SVG に PNG を埋め込んだだけのものを「ベクター化済み」とは呼びません。

## 始める前に {#before}

- docsvg がインストールされていること。[インストール](installation.md)を参照。
- 元にするもの: 自前のグループを持つ SVG や文書、または PNG・JPEG の画像。
- フラットな画像を文字・背景・装飾のレイヤーに分けるには、アダプターが必要です。docsvg の外で動くモデル・マッティング・背景補完のパイプラインで、レイヤー文書を書き出します。組み込みの `fake` アダプターは、色でオフラインに分割します。流れの確認とテスト用です。
- レイヤー文書を書くときや検査するときのスキーマ。`docsvg layered schema` で `schemas/layer-asset-1.0.schema.json` を出力できます。

## 販促画像を直す {#quick}

リポジトリのフィクスチャー（`tests/fixtures/layered/`）には、フラットなアイコンと文字の少ない販促画像があり、それぞれアダプターの出力の代わりに手で書いたレイヤー文書が付いています。

```bash
docsvg layered validate promo.layers.json
docsvg layered preview promo.layers.json --output preview
docsvg layered edit promo.layers.json --output sale/sale.layers.json --text price="¥2,480" --recolor title=#ffd166
docsvg layered extract promo.layers.json --id badge --fit --output badge.svg --png badge.png
docsvg layered export promo.layers.json --output promo.pptx --json
```

`preview` は `preview.png` を書きます。左が元画像、右が合成したレイヤーで、透明部分が分かるように市松模様の上に描き、どれだけ似ているかも出します。

```text
wrote preview/preview.png (source | layers, 688 × 224)
promo.layers.json: looks like the source: pixels 1.000, structure 1.000, edges 1.000
promo.layers.json: stays a picture (not vectorized): background, product
promo.layers.json: note: 2 layer(s) stay pictures and are not vectorized: background, product
promo.layers.json: note: the layer structure was inferred by an adapter; it is not the designer's own layers
```

## レイヤー文書 {#format}

```json
{
  "layerAsset": "1.0",
  "canvas": {"width": 320, "height": 180},
  "source": {"href": "promo.png", "sha256": "…", "width": 320, "height": 180, "mediaType": "image/png", "kind": "flat-image"},
  "run": {"adapter": "my-pipeline", "model": "…", "modelVersion": "…", "date": "2026-12-12", "settings": {"seed": 7}},
  "structure": "inferred",
  "assets": {
    "background": {"kind": "raster", "href": "background.png", "role": "inpainted",
                   "generatedRegions": [{"x": 176, "y": 12, "width": 136, "height": 150}]},
    "product": {"kind": "raster", "href": "product.png", "role": "matte"},
    "badge": {"kind": "svg", "href": "badge.svg", "role": "generated"}
  },
  "layers": [
    {"id": "background", "kind": "image", "asset": "background"},
    {"id": "price", "kind": "text", "text": {"content": "¥1,980", "x": 20, "y": 84,
      "font": {"family": "Noto Sans JP, sans-serif", "size": 24}, "fill": "#ffd166",
      "recognition": {"confidence": 0.62, "alternatives": ["¥1.980"]}}},
    {"id": "product", "kind": "image", "asset": "product", "x": 210, "y": 30},
    {"id": "badge", "kind": "svg", "asset": "badge", "transform": [0.978, -0.208, 0.208, 0.978, 190.8, 20.4]},
    {"id": "cta", "kind": "group", "transform": [1, 0, 0, 1, 20, 118], "opacity": 0.95, "children": [
      {"id": "button", "kind": "path", "paths": [{"d": "M8 0H112…Z", "fill": "#ef476f"}]}
    ]}
  ],
  "inference": {"splits": [{"layers": ["product", "background"], "confidence": 0.7, "reason": "matted out, background painted in"}]}
}
```

| 部分 | 内容 |
|---|---|
| `canvas` | キャンバス単位の大きさ。ラスター画像が元なら 1 単位が元画像の 1 ピクセル。 |
| `source` | レイヤーの元になった画像。ハッシュ、大きさ、種類、フラットな画像か自前の構造を持つかを記録します。読むだけで、書き込みません。 |
| `run` | アダプター、モデル、モデルの版、日付、設定。結果を再現し比べるためのものです。 |
| `structure` | `source-derived`、`inferred`、`authored`、`flat` のいずれか。 |
| `assets` | RGBA 画像（`raster`、PNG か JPEG）と SVG 断片（`svg`）を ID で持ち、それぞれに役割を付けます: `source`、`matte`、`inpainted`、`generated`、`authored`、`derived`。補完した背景は別の素材にし、補完した領域を列挙します。 |
| `layers` | 描画順。先頭がいちばん下です。各レイヤーは ID と `kind`（`image`、`text`、`path`、`svg`、`group`）を持ち、必要に応じて `transform`（SVG の行列）、`opacity`、`visible`、`clip`（レイヤー単位のパスデータ）、`mask`（アルファか輝度でレイヤーの見え方を決めるラスター）、`provenance` を持ちます。 |
| `inference` | アダプターが行った分割とその確からしさ、メモ。 |

合成した SVG では、各レイヤーがレイヤー ID を持つ `<g>` になるので、あとから動きやスクリプトで見つけられます。SVG 断片の中の ID にはレイヤー ID を前置します（`badge--glow`）。同じ ID を使う 2 つの断片が、互いのグラデーションを描いてしまうことはありません。

## 構造の由来 {#structure}

次の 3 つの機能を分けて扱い、表示も分けます。

| 機能 | コマンド | 構造 | 意味 |
|---|---|---|---|
| 元文書のグループを取り出す | `docsvg layered import logo.svg` や `deck.pptx` | `source-derived` | SVG の要素がそれぞれレイヤーになります。中身を配置するだけの `<g>`（id、transform、opacity）はレイヤーのグループに、中身にスタイルを与える `<g>` は 1 つの部品のままにします。文書はまず変換器が描くので、そのグループは変換器が描いた図形のまとまりで、編集アプリ自身のレイヤーではありません。 |
| フラットな画像の部品を推定する | アダプター、または `import poster.png --adapter fake` | `inferred` | 推定です。デザイナーのレイヤーとして示しません。 |
| ピクセルを輪郭にトレースする | `edit --trace ID` | レイヤーの由来が `traced` になる | このクレートのラスタートレーサーがマットのアルファをなぞります。近似です。柔らかい縁は硬い輪郭に、色は 1 つの平均色になります。 |

アダプターを使わないと、PNG や JPEG は画像 1 枚のレイヤー（`flat`）として取り込まれます。フラットな画像の構造を source-derived と称するアダプターの出力は拒否します。

## 検査 {#checks}

`docsvg layered validate` は、見つけた問題ごとにコード、JSON Pointer、理由を出し、エラーがあれば終了コード 1 で終わります。SVG 断片は docsvg が読むほかの SVG と同じ検査を通るので、何かが実行されたり取得されたりすることはありません。

| コード | 条件 |
|---|---|
| `malformed-xml` | 断片が整形式の XML ではない。 |
| `external-reference` | 素材のパスが URL、絶対パス、または文書のフォルダーの外を指す。あるいは断片が自分の外を参照する。何も取得しません。 |
| `svg-refused` | 断片にスクリプト、外部の内容、イベントハンドラー、アニメーション、実体宣言がある。 |
| `undefined-asset` | レイヤーやマスクが、`assets` にない素材を指す。 |
| `undefined-reference` | 断片が自分で定義していない `url(#id)` や `href="#id"` を使う。部品は自分のグラデーションやクリップを持っている必要があります。 |
| `fragment-style` | 断片に `<style>` があり、合成するとほかのレイヤーのスタイルまで変えてしまう。 |
| `source-modified`、`source-hash` | 元画像そのものの素材に別の役割が付いている、または元画像がレイヤーを作った画像ではない。 |
| `asset-hash`、`asset-kind`、`asset-unreadable` | 素材が記録されたハッシュと違う、種類が違う、読めない。 |
| `duplicate-id`、`invalid-id`、`kind-fields`、`invalid-number`、`invalid-color`、`invalid-path`、`undefined-layer`、`limit` | 文書そのものの問題。 |

エラーのある文書からは、合成・プレビュー・書き出しを行いません。

## 編集する {#edit}

編集は写しに対して、順に、すべて適用するか何も適用しないかのどちらかで行います。

```bash
docsvg layered edit promo.layers.json --output sale/sale.layers.json \
  --text price="¥2,480" --recolor badge=#ef476f=#118ab2 --move product=-10,0 --hide cta
```

- `--move ID=DX,DY` は親の単位でレイヤーを動かします。
- `--hide ID` と `--show ID`。
- `--recolor ID=TO` または `ID=FROM=TO` は、テキスト・パス・SVG 断片の塗りを変えます。画像ではその色のピクセルを変え、アルファは保ちます。変更した画像や断片は新しい素材（`badge.edited`、`derivedFrom: badge`）になり、元の素材はほかのレイヤーのために残ります。
- `--text ID=TEXT` はテキストレイヤーの文字を差し替え、編集済みと記録します。
- `--trace ID` は画像レイヤーのマットをパスのレイヤーにトレースします。
- `--edits FILE.json` は同じ内容を JSON で読みます: `[{"op": "replaceText", "id": "price", "text": "¥2,480"}]`。

`edit` は新しい文書を書き、必要な素材をすべてその横にコピーします。別の内容の既存ファイルは上書きしません。同じ編集は `preview`、`extract`、`export` でもその場限りで使えます。

## 部品を 1 つ取り出す {#extract}

`docsvg layered extract DOC --id ID --output part.svg` は、1 つのレイヤーを単独で描ける SVG として書き出します。レイヤーとその子を、親のグループの座標変換・不透明度・クリップ・マスクの中に置き、使う画像はすべて埋め込み、グラデーションとクリップも一緒に入れます。元の場所で描いたときとまったく同じに描けます。`--fit` で部品の範囲に切り詰め、`--png` で PNG も描きます。

## 書き出す {#export}

`docsvg layered export DOC --output FILE` は拡張子から形式を選び、既存のファイルを上書きせず、画像のまま残るものを報告します。

| 形式 | 文字 | ベクターの部品 | 画像（RGBA、補完した背景） |
|---|---|---|---|
| SVG | テキストのまま | パスと断片 | 埋め込んだ PNG・JPEG。`picture_layers` に挙げ、ベクター化済みとはしない |
| PNG | ピクセル | ピクセル | ピクセル。ファイル全体が画像 |
| PPTX、DOCX、XLSX、draw.io | `reverse --editable` を通したテキストボックス | 描画が許す範囲で図形 | 画像オブジェクト |
| PDF | テキスト | ベクター | 画像 |

`--json` は、レイヤーごとの報告（`drawn_as`: `text`、`vector`、`picture`、`vector-with-pictures`）、`fully_vectorized`、`picture_layers`、Office でのテキストボックス・図形・画像の集計、下のレビューを返します。Office への出力は合成した SVG から作り直したもので、元のアプリのようにレイヤーを持つわけではありません。

## レビュー {#review}

`docsvg layered review DOC` は、レイヤーを信用する前にアプリが人に見せるべきものを返します。

- `low_confidence_text`: しきい値（`--threshold`、既定 0.8）より低い確からしさで認識した文字と、その候補。
- `unresolved_fonts`: 最初のフォントファミリーがインストールされていない文字と、代わりに描くファミリー。
- `inferred_layers` と `inferred_splits`: アダプターが分けた部品と確からしさ。
- `generated`: モデルが補完して描いた素材とその領域。

同じレビューは `validate --json`、`preview`、すべての書き出しの報告にも入ります。

## アダプター {#adapters}

文字認識、マッティング、背景補完、候補の選択は docsvg の外で、`LayerAdapter` インターフェースの向こうで行います。コアはどの出力も検査します。`adapter::propose` は文書を読み、ファイルをメモリから読み、ほかの文書と同じく検証し、渡した元画像をハッシュで記録しているかを確かめ、フラットな画像の構造を source-derived と称するものを拒否します。`RecordedAdapter` は、比較のために保存したライブモデルの出力などを再生します。

`FakeAdapter` はモデルなしで動きます。画像を色ごとに RGBA のマットに分け、その下の背景を行ごとに補完し（補完した領域として記録）、各部品を確からしさ付きの推定として記録します。文字は読みません。

```bash
docsvg layered import poster.png --output poster --adapter fake
docsvg layered preview poster/layers.json --output poster/preview
```

## モデルを測る {#evaluate}

`docsvg layered evaluate` は 4 つの指標を分けて扱い、1 つにまとめることはしません。

| 指標 | 測り方 | 必要なもの |
|---|---|---|
| 見た目の一致 | 合成したレイヤーと元画像の、ピクセル・構造・エッジの類似度 | 元画像 |
| レイヤー分離 | 基準の分解の各レイヤーについて、候補のレイヤーのうち不透明ピクセルの IoU が最も高いもの | `--reference` |
| 文字の正確さ | 基準の各テキストレイヤーについて、1 から編集距離を期待する長さで割ったものを引いた値 | `--reference` |
| 編集時間 | 人が結果を直すのにかかった秒数。ホストが測る | `--editing-seconds` |

テストと CI はフィクスチャーと fake アダプターで動き、有料 API、ネットワーク、モデルのダウンロードを使いません。ライブモデルの比較は任意で、CI の外で行います。

1. 同じ画像で各モデルを docsvg の外で動かし、それぞれの出力を、`run` にアダプター、`model`、`modelVersion`、`date`、`settings` を書いたレイヤー文書として保存します。
2. 各画像の基準となる分解を手で書きます。
3. 各出力を `docsvg layered validate` し、失敗はコードと一緒に残します。失敗も結果です。
4. 人がアプリで直して時間を測ったあと、`docsvg layered evaluate answer/layers.json --reference reference.layers.json --editing-seconds 95 --output record.json` を実行します。
5. 記録は画像と一緒に保管します。指標はそれぞれ別に報告し、測る前にモデルの達成値を仮定しないでください。

## 上限 {#limits}

文書は 4 MiB まで、レイヤーは 1,000 個まで、入れ子は 16 段まで、素材は 1 つ 32 MiB まで・合計 128 MiB まで、キャンバスは一辺 16,384 単位まで、描画は 4,000 万ピクセルまで、文字は 10,000 文字までです。fake アダプターは 400 万ピクセルまで読みます。Rust では `Limits` で設定します。

## Rust と MCP から使う {#api}

```rust
use document_svg::layered::{self, Edit, LayeredAsset, Limits};

let limits = Limits::default();
let asset = LayeredAsset::open(std::path::Path::new("promo.layers.json"), &limits)?;
assert!(asset.validate(&limits).ok());
let (edited, notes) = layered::apply(&asset, &[Edit::ReplaceText { id: "price".into(), text: "¥2,480".into() }], &limits)?;
let composition = layered::compose(&edited, &limits)?;          // .svg, .picture_layers, .fully_vectorized
let part = layered::extract(&edited, "badge", true, &limits)?;  // 単独で描ける SVG
let report = layered::export(&edited, std::path::Path::new("promo.pptx"), None, 1.0, &limits)?;
let review = layered::review(&edited, layered::DEFAULT_REVIEW_THRESHOLD);
```

MCP では `layered_asset` ツールが `action`（`validate`、`review`、`preview`、`extract`、`export`）、文書を `path` か `document`、そして `edits` を受け取ります。プレビューは画像で、取り出した部品と SVG はテキストで返し、Office や PDF などのファイルは、サーバーのフォルダー内の新しい `output` にだけ書きます。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **推定はデザイナーのものではありません。** モデルのレイヤーは、フラットな画像の部品の推定です。`review` を人に見せ、推定した構造を元ファイルのレイヤーとして示さないでください。

> [!WARNING]
> **SVG の中の画像は画像のままです。** SVG や PPTX に置いた RGBA のマットや補完した背景はピクセルのままです。`picture_layers` を確認し、近似の輪郭で足りるときだけトレースしてください。

> [!WARNING]
> **フォントは描く場所のものです。** 文字は描く環境にインストールされたフォントで描きます。`unresolved_fonts` を確認し、画像を比べる前にフォント（日本語なら Noto Sans CJK など）を入れてください。

> [!WARNING]
> **補完したピクセルは作り物です。** 補完した背景は、部品の後ろにあったはずのものをモデルが推測したものです。その場所は `generatedRegions` に書かれています。

## 関連ページ {#related}

- [描き損じた線だけを描き直す](redraw.md): 描き上がりの写真を計画と比べる。
- [SVG 素材のモーション](motion.md): レイヤー ID を使って部品を動かす。
- [画像を SVG に](images.md): ラスタートレーサーで画像を SVG にする。
- [PDF と Office 文書](office.md): `reverse --editable` が PPTX・DOCX・XLSX で作り直すもの。
- [AI プロンプト向けの SVG](ai.md): モデルが書いた SVG の検査と描画。
