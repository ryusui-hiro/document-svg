# クイックスタート

ファイルを 1 つ変換し、出力を確認し、ページを Web ページに表示するまでを、5 分ほどで試します。

PDF、Word、Excel、PowerPoint のどのファイルでも使えます。例では `slides.pptx` というスライドを使います。

## 始める前に {#before}

- いずれかのパッケージを[インストール](installation.md)済みであること。コマンド、Python、Node.js、Rust のどれでもかまいません。
- 試す文書。たとえば `slides.pptx`。

## ファイルを変換する {#convert}

インストールしたもののタブを選んでください。どの例も同じことをします。`slides.pptx` を変換し、ページを `out/slides` フォルダに書き出します。

<!-- tabs -->
### コマンドライン

```bash
docsvg slides.pptx --output out/slides
```

```text
converted PPTX 2 page(s) to out/slides in 5 ms
```

### Python

```python
from document_svg import convert

report = convert("slides.pptx", "out/slides")
print(report["page_count"], "pages")
```

### Node.js

```javascript
const { convert } = require('document-svg')

convert('slides.pptx', 'out/slides').then((report) => {
  console.log(report.pageCount, 'pages')
})
```

### Rust

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let report = convert_path("slides.pptx", "out/slides", &ConvertOptions::default())?;
    println!("{} pages", report.page_count);
    Ok(())
}
```
<!-- /tabs -->

## 結果を確認する {#result}

出力フォルダには、ページごとの SVG とレポートが入っています。

```text
out/slides/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

`page-NNNN.svg` ファイルをブラウザで開くと、スライドと同じ見た目で表示されます。どれも普通の SVG 画像です。`<img>` タグ、README、Wiki のページ、チャットのメッセージに貼れて、どれだけ拡大してもぼやけません。

`conversion.json` には変換全体の内容が記録されています。

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source_format": "pptx",
  "page_count": 2,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 720.0,
      "height_points": 405.0,
      "warning_count": 0,
      "warnings": []
    }
  ],
  "warnings": []
}
```

特に重要なフィールドは次のとおりです。

| フィールド | 意味 |
|---|---|
| `page_count` | 書き出したページ数です。 |
| `pages[].width_points`、`height_points` | ページの大きさをポイント（1/72 インチ）で表したものです。720 × 405 は 16:9 のスライドです。 |
| `pages[].warnings` | そのページで正確に描画できなかったものです。簡略化した効果や、見つからなかったフォントなどが入ります。 |
| `warnings` | 同じ内容を、文書全体について記録したものです。 |

`warnings` が空なら、document-svg が把握している範囲では近似したものはありません。ピクセル単位で同じになることを保証するものではありません。[コンセプト](concepts.md#warnings)を参照してください。

## ファイルを書き出さずに変換する {#preview}

アプリでは、ファイルではなく SVG のテキストが欲しいことがほとんどです。`preview()` はすべてのページをメモリ上で返し、ディスクには何も残しません。

<!-- tabs -->
### Python

```python
from document_svg import preview

result = preview("slides.pptx")
first_page = result["pages"][0]["svg"]   # the complete SVG as a string
if result["needs_review"]:
    print("Some content was approximated:", result["warnings"])
```

### Node.js

```javascript
const { preview } = require('document-svg')

const result = await preview('slides.pptx')
const firstPage = result.pages[0].svg
if (result.needsReview) console.warn('Some content was approximated', result.warnings)
```
<!-- /tabs -->

`needs_review`（Node.js では `needsReview`）は、文書またはいずれかのページに警告があると true になります。アプリはこれを見て、人が確認すべきページに印を付けられます。

## ページを Web ページに表示する {#show}

SVG のページは画像です。いちばん安全な表示方法は `<img>` 要素です。図は表示しますが、中身を実行することはありません。

```html
<img src="out/slides/page-0001.svg" alt="Slide 1" width="720" height="405">
```

SVG をテキストで持っている場合（`preview()` の結果など）は、先に Blob URL に変換します。npm パッケージにはそのためのヘルパーがあり、SVG の検査も行います。

```javascript
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

const url = createSvgPreviewUrl(svgText)
img.src = url
// later, when the image is removed:
revokeSvgPreviewUrl(url)
```

サーバー、Electron、ブラウザ内での変換については[Web ページにページを表示する](web.md)で説明しています。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** ファイルが入っているフォルダに変換しようとすると、何も書き込まれる前に失敗します。

> [!WARNING]
> **警告がなくても、ピクセル単位で同じとは限らない。** `warnings` が空なのは、document-svg が把握している範囲では近似したものがないという意味です。[コンセプト](concepts.md#warnings)を参照してください。

> [!WARNING]
> **SVG のテキストは `<img>` を通して表示する。** HTML に直接挿入してはいけません。[ページを Web ページに表示する](#show)のとおり、Blob URL に変換してください。

## 関連ページ {#related}

- [コマンドライン](cli.md): フォルダ内のファイルをまとめて変換し、オプションを使い、SVG を整理・圧縮します。
- [Python](python.md): 一括処理、ノートブック、Web サービス、エラー処理を扱います。
- [Node.js](node.md): Express と Electron でのアップロードプレビューを TypeScript とあわせて扱います。
- [コンセプト](concepts.md): 変換で何が保たれ、何が近似されるのか、その理由を説明します。
