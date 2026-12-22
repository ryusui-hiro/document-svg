# 図面からロボット用の正解ラベル付き画像を作る

`docsvg labelled` は、トレイや棚、作業セルの図面から、正解ラベル付きの学習用画像を作ります。配置を一つずつ変えた場面を作り、場面ごとにマスクを描きます。画像は手元の画像生成モデルで作り、モデルか人が検品し、合格したものだけをデータセットに入れます。

写真へのラベル付けには手間がかかり、部品の置き間違いのようなまれな場面はほとんど集まりません。生成した画像は指示どおりとは限らず、違っていればラベルも間違いになります。docsvg はモデルを呼び出さず、学習もしません。

## 始める前に {#before}

- ラベルを付けたい物すべてに `id` が付いた、静止した SVG。ほかの形式の図面は先に[変換](cli.md)し、要素に id を付けます。
- マスクか輪郭を条件として受け取れる、手元の画像生成モデル。[空間条件](conditions.md)を参照してください。

## 場面を作る {#scenes}

```json
{"schema": "document-svg/labelled-plan", "schema_version": "1.0",
 "drawing": {"path": "tray.svg", "revision": "B"}, "width": 1024, "height": 768,
 "regions": [{"id": "bracket", "name": "鋼のブラケット"},
             {"id": "spacer", "name": "青い丸スペーサー"}],
 "protect": ["label"],
 "vary": {"swap": ["bracket", "spacer"], "remove": ["spacer"]},
 "scenes": [{"id": "blocked", "changes": [
   {"do": "add", "id": "box", "name": "段ボール箱", "rect": [100, 85, 30, 20]}]}]}
```

```bash
docsvg labelled scenes plan.json --output scenes
```

| キー | 作られる場面 |
|---|---|
| `vary.swap` | 挙げた物から二つずつ選び、場所を入れ替えた場面 |
| `vary.remove` | 挙げた物を一つずつ取り除いた場面 |
| `scenes` | `move`、`swap`、`remove`、`add` を組み合わせた自分の場面 |

元の図面は `base` という場面になります。場面ごとのフォルダーに `layout.svg`、`outline.png`、`mask.png`、`id-mask.png`、`manifest.json` が入ります。マスクの値は、どの場面でも同じ物を指します。長さは図面の単位で書きます。

## 画像を用意する {#prepare}

場面をもとに手元のモデルで画像を作り、どの画像がどの場面かを書きます。

```json
{"schema": "document-svg/labelled-images", "schema_version": "1.0",
 "images": [{"id": "0001", "file": "0001.png", "scene": "swap-bracket-spacer",
   "generator": {"provider": "…", "model": "…", "seed": "7", "terms": "…"}}]}
```

```bash
docsvg labelled prepare scenes --images images.json --output pictures
```

`protect` に挙げた要素は画像に重ね直すので、文字やラベルは正確になります。マスクは画像の大きさに合わせます。場面と縦横比が違う画像や、二度使われた画像は `unusable` に入ります。`contexts/0001.json` には、どこに何が写っているはずかを検品役に伝える内容が入ります。

## 検品する {#inspect}

画像と context をモデルに渡し、`answer_schema` を構造化出力に指定します。モデルは領域ごとに `match`、`wrong`、`missing`、`unclear` のどれかを答え、頼んでいない物があれば `extras` に挙げます。人も同じ形式で答え、`"inspector": "person"` と書きます。

```bash
docsvg labelled collect pictures --answers answers/*.json --output dataset
```

データセットに入るのは、すべての検品で全領域が `match` になり、`extras` が空だった画像だけです。誰も検品していない画像は入りません。`dataset.json` には、画像ごとに、図面とその版、変えたところ、条件画像のハッシュ、生成モデルと seed と規約、検品した人やモデルが残ります。不合格の画像は理由と一緒に載ります。

## 検品役を測る {#agreement}

一部の画像を人も検品します。モデルの判定にかかわらず選んでください。

```bash
docsvg labelled agreement pictures --answers answers/*.json people/*.json
```

```json
{"model": "gpt-6.3-astra", "regions": {"compared": 600, "agreed": 571,
 "passed_wrongly": 9, "refused_wrongly": 20, "rate": 0.9517}}
```

注目するのは `passed_wrongly` です。人が不合格にし、モデルが通した数で、これがデータセットに混ざる間違ったラベルです。

## Rust から使う {#api}

```rust
use document_svg::labelled::{collect, scenes};

let set = scenes(&plan, &plan_sha256, &drawing, |made| save(made))?;
let dataset = collect(&pictures, &pictures_sha256, &answers)?;
```

MCP のツールはありません。JSON Schema は `docsvg labelled schema 名前` で表示できます。

## 確認できていないこと {#unverified}

作り物のトレイ、テストで描いた画像、作り物の検品結果で確かめました。画像生成モデルも検品するモデルも使っていません。

- 画像生成モデルが、マスクの配置をどこまで守るか。
- モデルがどれだけ正しく検品できるか。頼る前に `agreement` で測ってください。
- こうした画像で、ロボットの認識が良くなるか。

## 注意点 {#pitfalls}

> [!WARNING]
> **マスクが示すのは図面の内容で、画像に写ったものではありません。** 数ピクセルずれていても検品は通ります。輪郭の正確さが必要な用途では、マスクを確かめてから使ってください。

> [!WARNING]
> **画像生成モデルの規約を確かめてください。** 生成した画像を学習に使うことを禁じているものがあります。`terms` のない画像は `without_terms` に載ります。

> [!WARNING]
> **変えた配置が現実にありうるかは確かめません。** 部品が重なったり、宙に浮いたりすることがあります。物を見分けるための場面で、動作の計画には使えません。

## 関連ページ {#related}

- [空間条件](conditions.md): 輪郭、マスク、保護する前景。
- [反例シナリオ](counterexample.md): 場面を変えて、制御が失敗するところを探す。
- [モデルの比較](model-comparison.md): 同じ文書について複数のモデルが言ったことを比べる。
