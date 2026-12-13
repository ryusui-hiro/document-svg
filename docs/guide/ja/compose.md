# ビジュアル仕様から図を作る

`docsvg compose` は、JSON で書いた 1 ページの説明図を SVG、PNG、PDF、PowerPoint へ一度に描き、それぞれのファイルで何が編集できるまま残ったかを報告します。

ビジュアル仕様は、アプリや言語モデルが書く図のための形式です。構成図、業務の流れ、インフォグラフィックなどを想定しています。図が伝える内容と配置を分けて持つので、ラベル、テーマ、追加する箱を仕様に一度書き込めば、すべてのファイルが描き直されます。要素どうしの関係と、図の元になったデータは、描画とは別のサイドカー JSON に残ります。パスのデータから意味を読み戻す必要はありません。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- 仕様ファイル。`docsvg compose --schema` で JSON Schema を表示できます。リポジトリの [`schemas/visual-spec-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/visual-spec-1.0.schema.json) と同じものです。
- 図に入れる画像。仕様の隣に置いたファイルか `data:` URI で渡します。ネットワークからは何も取得しません。

## 仕様を描く {#compose}

<!-- tabs -->
### コマンドライン

```bash
docsvg compose diagram.json --output out
docsvg compose diagram.json --output out --format svg,pptx --name overview
```

### Rust

```rust
use document_svg::visual_spec::{compose_files, ComposeOptions, ExportOptions};

let report = compose_files(
    "diagram.json".as_ref(),
    "out".as_ref(),
    &[],
    &ComposeOptions::default(),
    &ExportOptions::default(),
)?;
for output in &report.outputs {
    println!("{:?}: {} text boxes editable", output.format, output.editable.text);
}
```
<!-- /tabs -->

出力フォルダーには次のファイルができます。

| ファイル | 中身 |
|---|---|
| `diagram.svg` | 図そのもの。各要素は、要素の id を `id` に持つ `<g>` です |
| `diagram.png`、`diagram.pdf`、`diagram.pptx` | その SVG から描いた他の形式 |
| `diagram.sidecar.json` | 各要素の id、枠、文字、データ、関係、各コネクターの両端と経路、素材、入力データ |
| `diagram.spec.json` | 描いたとおりの仕様（`--change` を適用した後のもの） |
| `diagram.report.json` | 形式ごとに残ったもの、文字と画像の問題、各段階にかかった時間 |

同じ名前のファイルは置き換えるので、もう一度実行すればすべて作り直されます。

## 仕様に書くもの {#spec}

```json
{
  "version": "1.0",
  "units": "px",
  "canvas": {"width": 640, "height": 240},
  "theme": {"preset": "light"},
  "assets": {"logo": {"src": "assets/logo.png"}},
  "elements": [
    {"id": "web", "type": "shape", "text": "Web アプリ"},
    {"id": "db", "type": "shape", "shape": "rounded_rect", "text": "Database", "data": {"engine": "postgresql"}},
    {"id": "logo", "type": "image", "asset": "logo", "alt": "Company logo"},
    {"id": "c1", "type": "connector", "relation": "r1", "text": "SQL"}
  ],
  "relations": [{"id": "r1", "from": "web", "to": "db", "kind": "reads-writes"}],
  "placement": {
    "web": {"x": 40, "y": 80, "width": 160, "height": 70},
    "db": {"x": 420, "y": 80, "width": 160, "height": 70},
    "logo": {"x": 580, "y": 16, "width": 40, "height": 40}
  },
  "data": {"source": "inventory.csv"}
}
```

| セクション | 持つもの |
|---|---|
| `canvas` | ページの大きさ（全形式の出力サイズ）と背景 |
| `units` | すべての長さの単位。`px`（既定）、`pt`、`mm`、`in` |
| `theme` | プリセット（`light`、`dark`、`print`）、フォント、大きさ、名前付きの色 |
| `elements` | 描く順の内容。`text`、`shape`（`rect`、`rounded_rect`、`ellipse`、`diamond`、`path`）、`image`、`children` を持つ `group`、`connector` |
| `relations` | つながりの意味。結ぶ要素の id で書き、コネクターがそれを描きます |
| `assets` | id ごとの画像。仕様からの相対パスか `data:` URI |
| `placement` | id ごとの位置 |
| `data`、`extensions` | 入力データと他のツール向けの設定。そのまま残します |

id には任意の文字体系の文字、数字、`_`、`-` が使え、要素と関係で共通です。色は `#RRGGBB`、`#RGB`、`none`、またはテーマの色名（`background`、`surface`、`group`、`primary`、`on_primary`、`accent`、`text`、`muted`、`border`、`connector`）です。

## 配置とレイアウト {#placement}

`x` と `y` はキャンバス、または要素が入っているグループからの位置です。大きさは `width` と `height`、なければ中身から決まります。図形はラベルに合わせて広がり、画像は元の縦横比を保ち、グループは子要素を囲みます。

配置に `layout` を持つグループは、`x` と `y` のない子要素を自分で並べます。

```json
"placement": {
  "private": {"x": 300, "y": 60, "layout": {"direction": "column", "gap": 24, "padding": 16}}
}
```

`direction` は `row`、`column`、`grid`（`columns` を指定）です。コネクターには配置が要りません。結ぶ要素の向かい合う辺（または指定した `side`）の間を、`straight` か `elbow`（水平と垂直の線分だけ）で結び、矢印を `end`（既定）、`start`、`both`、`none` に付けます。

文字は空白で、日本語と中国語では文字の間で折り返し、単語の中では単語だけで幅を超えるときにだけ折り返します。それでも収まらない文字は最大 40 % 小さくするか（`overflow: shrink`、既定）、枠で切るか（`clip`）、はみ出させます（`visible`）。どの場合も報告されます。

## 仕様を確認する {#validate}

```bash
docsvg compose diagram.json --check
```

指摘には、コード、場所を示す JSON Pointer、要素、理由、直し方が付きます。エラーがあると描きません。警告では描きます。

| コード | 意味 |
|---|---|
| `schema` | JSON として読めない、またはスキーマに合わない。場所は行と列 |
| `undefined-id`、`undefined-asset` | コネクター、関係、配置、画像が、存在しないものを指している |
| `unresolved-asset` | 画像を読めない。ファイルがない、仕様のフォルダーの外、URL、PNG・JPEG・GIF・WebP・SVG 以外 |
| `invalid-coordinate`、`missing-placement` | 0 以下の大きさ、`x` と `y` の片方だけ、大きすぎる数、位置がない |
| `duplicate-id`、`invalid-id`、`invalid-color`、`invalid-style` | 名前のとおり |
| `text-shrunk`、`text-overflow`、`text-clipped`、`outside-canvas` | フォントを使わずに見積もったレイアウトの警告 |

`--allow-missing-assets` を付けると `unresolved-asset` を警告にし、画像の代わりに印の付いた代替枠を描きます。

## 一度の変更ですべてを作り直す {#changes}

変更ファイルは、仕様に順に適用する編集の JSON 配列です。すべて適用されるか、一つも適用されないかのどちらかです。

```json
[
  {"op": "set_text", "id": "web", "text": "Order API"},
  {"op": "set_theme", "theme": {"preset": "dark"}},
  {"op": "add_element", "parent": "private", "element": {"id": "cache", "type": "shape", "text": "Cache"}},
  {"op": "add_element", "element": {"id": "c2", "type": "connector", "from": "web", "to": "cache"}}
]
```

```bash
docsvg compose diagram.json --output out --change edits.json
```

ほかの編集は `set_style`、`remove_element`、`set_placement`、`set_data`、`set_relation`、`set_asset` です。`out/diagram.spec.json` が変更後の仕様で、そのまま次の入力にできます。

## 形式ごとに残るもの {#formats}

| 形式 | 種類 | 編集できるまま残るもの | 画像になるもの |
|---|---|---|---|
| SVG | ベクター | `<text>` の文字、パスの図形とコネクター。各要素は id 付きのグループ | 素材の画像（そのまま埋め込み） |
| PNG | ラスター、96 dpi | なし | ページ全体 |
| PDF | ラスター、96 dpi | なし。文字は選択できません | ページ全体。現在の PDF 出力は描いたページを画像として埋め込みます |
| PPTX | ベクター | 図形、テキストボックス、画像、グループ、直線のコネクター。名前は仕様の id | 編集できる形に作り直せないもの（理由ごとに数えます） |

PowerPoint では、コネクターは結ぶ図形に接続されていません。矢印は別の三角形、ラベルは図形自身の文字ではなく図形とグループにしたテキストボックス、角丸四角形・楕円・ひし形はフリーフォームです。関係とデータはサイドカーにだけあります。どの形式も他のアプリの元ファイルではありません。表計算の数式や CAD の拘束を復元するものではありません。

## レポートとサイドカー {#report}

`diagram.report.json` には、形式ごとに `fidelity`、`editable` の数（`text`、`shapes`、`connectors`、`images`、`groups`、`pictures`）、`kept_as_pictures`、`connectors`、`unsupported`、出力側の `warnings`、ファイルの大きさとかかった時間があります。全体としては次があります。

- `text.missing_glyphs`：インストールされたどのフォントにもない文字。要素ごとに、コードポイント付きで。
- `text.overflow`：インストールされたフォントで描いたとき、枠からはみ出す行（`overflow`）と枠で切られる行（`clipped`）。両方の箱をポイントで。
- `unresolved_assets` と `placeholders`：読めなかった画像と、代わりに描いた画像要素。
- `timings`（確認、レイアウト、SVG）と `export_ms`。各出力の時間とは分けています。

サイドカーは全要素を深さ優先で並べ、`parent`、仕様の単位での `frame`、`text` と折り返した `lines`、`data`、コネクターには `from`、`to`、`relation`、`points` を持ちます。同じ仕様と同じ設定からは、同じマシンで SVG、サイドカー、PNG、PDF、PPTX がバイト単位で同じになります。

## ブラウザで使う {#browser}

WebAssembly パッケージは、ファイルもネットワークも使わずに、仕様を確認してレイアウトし、SVG とサイドカーを描きます。

```javascript
import initializeWasm, { compose_visual_spec } from './pkg/document_svg_wasm.js'
await initializeWasm()
const result = compose_visual_spec(JSON.stringify(spec), { changes: JSON.stringify(edits) })
if (result.ok) preview.src = URL.createObjectURL(new Blob([result.svg], { type: 'image/svg+xml' }))
else console.table(result.diagnostics)
```

ここでは画像は `data:` URI で渡します。`result.capabilities` には PNG、PDF、PPTX が `available: false`、`runs: "native"` として載ります。これらはファイルを読み書きし、システムのフォントで文字を描くネイティブ側の出力処理が作るためです。

## モデルとエージェント {#models}

docsvg はモデルを呼びません。アプリは自分のモデルを `SpecProvider` トレイトの後ろに置き、`generate` を呼びます。`generate` は答えを毎回検査し、指摘を返して次の試行を促します。`FakeProvider` は用意した答えを順に返すので、テストと CI はキーもダウンロードもなくオフラインで動きます。

```rust
use document_svg::visual_spec::{generate, FakeProvider, GenerateOptions, InlineAssetsOnly};

let mut provider = FakeProvider::new([answer_json]);
let generated = generate(&mut provider, "Draw the order system", &InlineAssetsOnly, &GenerateOptions::default())?;
```

MCP の `compose_visual` は `spec` か `path`、`output`、`formats`、`changes`、`allow_missing_assets`、`check_only` を受け取り、指摘かレポートを返します。書き込むのはサーバーが使ってよいフォルダーの中だけです。

稟議のように数値をデータから取る必要のあるスライドでは、`docsvg compose deck` が同じやり直しの流れをページごとに回し、検査を足し（本文の数字の直書き、重なり、余白、そろい、入っているフォントで描いた文字）、描いたページを PNG で返します。[稟議スライド](approval-decks.md)を参照。

## 注意点 {#pitfalls}

> [!WARNING]
> レイアウトはフォントではなく固定の文字幅で文字を測るので、どこでも同じ結果になります。実際のフォントはそれより広いことがあります。きつい枠を信用する前に、レポートの `text.overflow` か PNG を確認してください。

> [!WARNING]
> PDF は 96 dpi のページの画像です。印刷用や、文字を選択できるものが必要なら SVG か PPTX を使ってください。

> [!WARNING]
> PowerPoint のコネクターは図形に接続されていません。PowerPoint で箱を動かしてもコネクターは元の場所に残ります。仕様を変えて描き直してください。

> [!WARNING]
> 画像が見つからないと、`--allow-missing-assets` を付けない限り仕様は拒否され、付けると赤い代替枠が描かれます。`unresolved_assets` を確認せずに配布しないでください。

## 関連ページ {#related}

- [コマンドライン](cli.md)：ほかの `docsvg` コマンド。
- [AI プロンプト向けの SVG](ai.md)：モデルが書いた SVG の確認と MCP サーバー。
- [Web ページにページを表示する](web.md)：WebAssembly パッケージ。
- [変換レポートの読み方](reports.md)：他の出力に付くレポート。
