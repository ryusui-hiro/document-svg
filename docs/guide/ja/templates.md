# データから制作物を作るテンプレート

`docsvg template render` は、CSV か JSON の各行を 1 つのデザインに流し込み、そのデザインが持つすべてのサイズで描きます。A4 チラシ、Web バナー、SNS 用の正方形カード、16:9 のスライドなどです。レコードとサイズごとにファイルを書き、何を入力にしたか、どの出力で何が欠けたか・切られたか・描けなかったかをマニフェストに残します。

テンプレートは、`{{field}}` の差し込みを持つ[ビジュアル仕様](compose.md)に、レコードが持つ項目の型、表示を決める宣言的なルール、チャネルごとのサイズを加えたものです。価格、型番、日付は必ずデータから取り、テンプレートが決めた規則（小数桁、通貨、日付の書式、ロケール）で書きます。テンプレートの中に実行されるコードはありません。レコードが変わったときは、そのレコードの出力だけを描き直します。

## はじめる前に {#before}

- 2.3.0 より新しい docsvg、またはリポジトリのチェックアウト。[インストール](installation.md)を参照してください。
- テンプレートファイル。`docsvg template schema` で JSON Schema を表示できます。リポジトリの [`schemas/template-1.0.schema.json`](https://github.com/ryusui-hiro/document-svg/blob/main/schemas/template-1.0.schema.json) と同じものです。中の `spec` については[ビジュアル仕様のガイド](compose.md)を読んでください。
- データ。見出し行のある `.csv` か、レコードを並べた `.json` の配列です。データが指す画像はデータの隣に置いたファイルか `data:` URI で、ネットワークからは何も取得しません。

## テンプレートを描く {#render}

<!-- tabs -->
### コマンドライン

```bash
docsvg template render card.json --data products.csv --output out
docsvg template render card.json --data products.csv --output out --channel square,banner --record A-100
docsvg template render card.json --data products.csv --output out --changed
```

### Rust

```rust
use document_svg::templates::{render_files, NoCopy, RenderOptions};

let manifest = render_files(
    "card.json".as_ref(),
    "products.csv".as_ref(),
    "out".as_ref(),
    &RenderOptions::default(),
    &NoCopy,
)?;
for output in &manifest.outputs {
    println!("{} {}: {:?}, missing {:?}", output.record_id, output.channel, output.status, output.missing_fields);
}
```
<!-- /tabs -->

出力フォルダーには、レコード ID を名前にしたフォルダーがレコードごとにできます。

| ファイル | 内容 |
|---|---|
| `A-100/square.svg`、`.png`、`.pdf`、`.pptx` | チャネル `square` で描いたレコード。形式はチャネルの指定どおり |
| `A-100/square.sidecar.json` | 各要素の ID・枠・文字と、レコードの値とその出どころ |
| `A-100/square.spec.json` | テンプレートがこのレコードとチャネルのために作ったビジュアル仕様 |
| `A-100/square.report.json` | その[作図レポート](compose.md#report)（時間の記録は除く） |
| `manifest.json` | 入力のハッシュ、テンプレートの版、フォント、ロケール、各形式で残るもの、レコードとチャネルごとの記録 |

## テンプレートの中身 {#template}

```json
{
  "template_version": "1.0",
  "id": "product-card",
  "revision": "2026.12-1",
  "locale": "ja-JP",
  "record_id": "sku",
  "fields": {
    "sku": {"required": true},
    "name": {"required": true, "max_chars": 40},
    "price": {"type": "money", "required": true, "currency_field": "currency"},
    "currency": {"default": "JPY"},
    "release": {"type": "date", "format": "YYYY年M月D日"},
    "image": {"type": "image"},
    "features": {"type": "list"}
  },
  "spec": {
    "version": "1.0",
    "assets": {"photo": {"src": "{{image}}"}},
    "elements": [
      {"id": "photo", "type": "image", "asset": "photo", "alt": "{{name}}"},
      {"id": "name", "type": "text", "text": "{{name}}"},
      {"id": "price", "type": "text", "text": "{{price}}"},
      {"id": "features", "type": "group", "children": [
        {"id": "feature", "type": "text", "text": "• {{item}}"}
      ]}
    ]
  },
  "rules": {"feature": {"repeat": {"field": "features", "max": 3}}},
  "channels": {
    "a4": {"units": "mm", "canvas": {"width": 210, "height": 297}, "placement": {"...": {}}},
    "banner": {"canvas": {"width": 1200, "height": 400}, "hide": ["features"], "rules": {"name": {"max_chars": 28}}},
    "square": {"canvas": {"width": 1080, "height": 1080}, "placement": {"...": {}}}
  }
}
```

| セクション | 持つもの |
|---|---|
| `fields` | 各項目の `type` と書き方。`required` の項目がないレコードは描きません |
| `spec` | 要素の `text` と `alt`、素材の `src`、`meta` のタイトルに `{{field}}` を書けるビジュアル仕様 |
| `rules` | 要素 ID ごとの `visible_when`、`repeat`、`max_chars` |
| `channels` | チャネル ID ごとの `canvas`、`units`、`theme`、`placement`、`styles`、`rules`、`hide`、`formats`（既定は `svg`、`png`、`pdf`） |
| `brand` | すべてのチャネルの出発点になるテーマ。`status` は `confirmed`（確定）か `candidate`（候補） |
| `fonts` | デザインに必要なフォント。入っていないものは報告します |
| `example` | データなしでテンプレートを検査するときのレコード |

レコード ID は出力フォルダーの名前になるので、文字、数字、`_`、`-`、`.` だけにします。同じ ID のレコードが 2 つある場合（ファイルシステムが区別しないことがあるので大文字小文字の違いも同じとみなします）、片方が他方を上書きするのではなく、両方とも描きません。

## 項目の型と書式 {#fields}

| 型 | 読むもの | 書き方 |
|---|---|---|
| `text` | 任意の文字。`single_line` でない限り改行を残す | そのまま。`max_chars` を超えると報告 |
| `number` | `12.5`、`-3`、`1e3`。`1,980` は読まない | `decimals`、`grouping`、`prefix`、`suffix`、ロケール |
| `money` | 金額と、`currency` または `currency_field` | 通貨の補助単位（`JPY` は 0 桁、`USD` は 2 桁）、記号か `display: code`、ロケール。`{amount}円` のような `pattern` も可 |
| `date` | `YYYY-MM-DD`。暦にない日付は拒否 | `YYYY`、`MM`、`M`、`DD`、`D`、`MMM`、`MMMM` を使う `format`。`[...]` の中はそのまま |
| `boolean` | `true`/`false`、`yes`/`no`、`1`/`0` | 真と偽の `labels` |
| `image` | データファイルからの相対パスか `data:` URI | 素材が表示する画像 |
| `list` | JSON の配列か、`separator`（既定は縦棒）で区切った文字 | `join` でつないだ文字、または `repeat` で項目ごとに 1 要素 |

丸めは 10 進数で行い、0 から遠い側へ丸めます。`2.675` は 2 進の浮動小数点とは違い `2.68` になります。英語、日本語、中国語、韓国語では `1,234.50`、ドイツ語、スペイン語、イタリア語、オランダ語、ポルトガル語では `1.234,50 €`、フランス語と北欧の言語では 3 桁区切りに空白を使います。表にないロケールは英語の書き方になり、そのことを報告します。

型どおりに読めない値（`1,980` という価格、`2026-02-30` という日付）は、必須項目がないときと同じくレコードを止めます。文字の中の制御文字は取り除き、報告します。

## ルール：表示、繰り返し、文字数 {#rules}

```json
"rules": {
  "sale": {"visible_when": {"field": "on_sale", "equals": true}},
  "name_en": {"visible_when": {"field": "name_en", "present": true}},
  "feature": {"repeat": {"field": "features", "max": 3}},
  "name": {"max_chars": 40}
}
```

条件は、`field` に `present`、`equals`、`not_equals`、`in`、`greater_than`、`less_than` のどれか 1 つを付けたものか、ほかの条件を `all`、`any`、`not` で囲んだものです。繰り返す要素はリストの項目ごとに `feature-1`、`feature-2`…として複製され、`layout` を持つグループがその位置を決めます。`{{item}}`、`{{item.KEY}}`、`{{index}}` で項目を参照できます。`max` を超えた項目は描かず、一覧に残します。`max_chars` は文字をその文字数で切って `…` で終え、一覧に残します。指定がなければ、収まらない文字はビジュアル仕様の `overflow` に従って縮小・切り取り・はみ出しのいずれかになり、報告されます。

隠した要素につながるコネクターと関係も描かず、一覧に残します。

## マニフェスト {#manifest}

`manifest.json` には入力を記録します。テンプレートのパス、`revision`、SHA-256、データのパス・種類・SHA-256・列、ロケール、ブランド設定の状態、必要なフォントと見つからないフォント、各チャネルのサイズと形式、そして編集できる形式（`keeps: "editable"`：SVG と PPTX）と見た目だけを残す形式（`keeps: "appearance"`：PNG と PDF、1 ページ 1 枚の画像）を分けた能力表です。

`outputs` の各項目が、1 つのレコードを 1 つのチャネルで描いた結果です。

| 項目 | 内容 |
|---|---|
| `status` | `written`（描いた）、`unchanged`（`--changed` で変化なし）、`skipped`（今回は対象外。`up_to_date` 付き）、`failed`（描けなかった） |
| `input_sha256`、`key` | 読んだレコードのハッシュと、出力を決めるもの全体のハッシュ |
| `files` | すべてのファイルのパス、大きさ、SHA-256 |
| `missing_fields`、`defaulted_fields`、`generated_fields` | 空で描いた項目、既定値で埋めた項目、文案の候補で埋めた項目 |
| `dropped` | 描かなかった要素と `kind`：チャネルで `hidden`、`condition`、`empty-list`、`beyond-max`、`joins-dropped` |
| `truncated`、`shrunk`、`overflow` | `max_chars` で切った文字、縮小した文字、入っているフォントで描くと枠からはみ出す行 |
| `missing_glyphs` | どのフォントにもない文字 |
| `unresolved_assets`、`assets` | 読めなかった画像（印の付いた代替枠を描く）と、すべての画像の元の項目と SHA-256 |
| `formats` | 形式ごとの `keeps`、編集できる部品の数、画像になったもの |

`stale` には、前回のマニフェストにあり今回のデータかチャネルにない項目を挙げます。そのファイルは消さずに残します。`--strict` を付けると、欠けた項目、切った文字、落としたリスト項目、はみ出した文字、フォントにない文字、読めない画像のどれかがある出力が 1 つでもあれば失敗します。

## 1 件変えたら 1 件だけ描き直す {#changes}

`--changed` を付けると、流し込んだ仕様、画像、形式、docsvg の版がマニフェストの記録と同じで、ファイルも変わっていない出力は描き直しません。1 行を変えて同じコマンドを実行すると、そのレコードの出力だけが書かれ、ほかは `unchanged` になります。行の順番は関係ありません。画像が変われば、その画像を使うレコードが描き直されます。`--record` と `--channel` は指定したものだけを描き、ほかの記録は `skipped` として残します。

同じテンプレート、データ、設定、フォントからは、マニフェストも含めてバイト単位で同じファイルができます。

## 文案の生成とモデル {#copy}

docsvg はモデルを呼びません。`"source": "generated"` を付けた `text` 項目は、データに値がないときに文案の候補を使います。候補は、アプリがモデルをつなぐ `CopyProvider` か、次のようなファイルから受け取ります。

```json
{"provider": "copywriter v3", "records": {"A-100": {"tagline": "朝の一杯に、すっきりした香り。"}}}
```

```bash
docsvg template render card.json --data products.csv --output out --copy copy.json
```

生成できるのは文字だけです。価格、数値、日付を `generated` にしたテンプレートは拒否します。データ自身の値は常に候補より優先され、どの項目をどの提供元が生成したかはサイドカーとマニフェストに残ります。テストは上のような固定のファイルで動くので、ネットワークも鍵も要りません。

## 図から切り出した画像 {#extract}

ロゴやバッジは、ブランドシートのような大きな SVG の一部としてしかないことがよくあります。`docsvg template extract` は、それをテンプレートが表示できる画像として切り出します。

```bash
docsvg template extract brand-sheet.svg --id badge --output assets/badge.svg
```

新しい SVG には、要素が入っていたグループ（その `transform`、`clip-path`、`opacity` と継承されるスタイル）、図の `<style>`、要素が参照するグラデーション、クリップパス、マスク、パターン、フィルター、マーカー、シンボル、画像と、それらがさらに参照するものが残ります（別のグラデーションから色の段階を受け継ぐグラデーションなら両方）。`viewBox` は要素が描く範囲なので、単独でも図の中と同じに見えます。レポートには、残した定義、変換、ファイルや URL への参照（参照のまま残し、取得しない）、存在しない ID を挙げます。`<defs>` の中や入れ子の `<svg>` の中の要素は拒否します。

## 描かずに検査する {#check}

```bash
docsvg template check card.json
docsvg template check card.json --data products.csv
```

存在しない項目への差し込み、型の合わない項目へのルール、チャネルに書いた未知の要素 ID、`example` レコードから各チャネルが作るビジュアル仕様を検査します。`--data` を付けると、描くときと同じように全レコードを読んで各チャネルに流し込みますが、ファイルは書きません。MCP では `render_template` ツールが同じ `template`、`data`、`output`、`channels`、`records`、`formats`、`changed`、`copy`、`check_only` を受け取ります。

## 注意点 {#pitfalls}

> [!WARNING]
> レイアウトはフォントではなく固定の文字幅で文字を測ります。長い商品名が見積もりでは収まっても、描くと枠からはみ出すことがあります。印刷する前にマニフェストの `overflow` か PNG を確認してください。

> [!WARNING]
> PNG と PDF は 96 dpi のページの画像です。カラーマネジメント、塗り足し、入稿チェックはないので、そのまま入稿できるものではありません。人が手を入れるなら SVG か PPTX を使ってください。

> [!WARNING]
> 画像が見つからなくてもレコードは止まりません。印の付いた代替枠を描き、出力の `unresolved_assets` に挙げます。CI では `--strict` を付け、そうした出力で失敗させてください。

> [!WARNING]
> データの数値は 3 桁区切りを付けず、小数点は `.` で書いてください。`1,980` は千九百八十とも 1.98 とも読まずに拒否します。

## 関連ページ {#related}

- [ビジュアル仕様から図を作る](compose.md)：テンプレートの中の `spec` と作図レポート。
- [コマンドライン](cli.md)：ほかの `docsvg` コマンド。
- [AI プロンプト向けの SVG](ai.md)：MCP サーバーとそのツール。
- [変換レポートの読み方](reports.md)：他の出力に付くレポート。
