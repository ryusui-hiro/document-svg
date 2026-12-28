# Web ページにページを表示する

document-svg が書き出すページは普通の SVG 画像なので、どのブラウザでも表示できます。

このガイドでは、ページを画面に表示する 3 つの方法、代わりに文書の構造からレスポンシブな Web ページを作る方法、他人から届いた文書を安全に表示する方法を説明します。

## 始める前に {#before}

- 表示するページ、または変換に使うパッケージ（[コマンド](cli.md)、[Python](python.md)、[Node.js](node.md)）。
- ブラウザ向けのビルドを使う場合だけ: [ブラウザ内で WebAssembly を使う](#wasm)のとおり、`wasm32-unknown-unknown` ターゲットと `wasm-bindgen-cli` を入れた Rust。

ファイルを変換する場所を選びます。

| ファイルを変換する場所 | フォーマット | 使う場面 |
|---|---|---|
| 事前に、コマンドやビルドスクリプトで | すべて | 文書があらかじめ決まっているとき。ドキュメントサイト、Wiki、README など。 |
| サーバー上、または Electron のメインプロセスで | すべて | ユーザーがアプリにファイルをアップロードするとき。 |
| ブラウザ内で、WebAssembly を使って | PDF、Word、Excel、PowerPoint | ファイルをユーザーの端末の外に出してはいけないとき、またはサーバーがないとき。 |

## 静的ファイル {#static}

一度変換し、普通の画像と同じようにページへのリンクを張ります。

```bash
docsvg handbook.pdf --output public/handbook
```

```html
<figure>
  <img src="/handbook/page-0001.svg" alt="Handbook, page 1" width="595" height="842" loading="lazy">
  <figcaption>Page 1 of the employee handbook</figcaption>
</figure>
```

`conversion.json` の `width_points` と `height_points` から `width` と `height` を指定すると、ページの読み込み中にレイアウトがずれません。Markdown（GitHub、GitLab、ほとんどの Wiki）では、`![Page 1](handbook/page-0001.svg)` でも表示できます。

## サーバーから {#server}

[Node.js](node.md#express) または [Python](python.md#fastapi) で変換し、SVG のテキストをページに送り、Blob URL で表示します。

```javascript
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

function showPage(container, svgText, label) {
  const img = new Image()
  img.alt = label
  img.src = createSvgPreviewUrl(svgText)   // checks the SVG first
  img.addEventListener('load', () => img.decode?.(), { once: true })
  container.append(img)
  return () => { img.remove(); revokeSvgPreviewUrl(img.src) }
}
```

React では、npm パッケージの例 [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) が、同じ呼び出しをコンポーネントにまとめています。

## ブラウザ内で WebAssembly を使う {#wasm}

ブラウザ版は、PDF、Word、Excel、PowerPoint をユーザーの端末上の Web Worker の中で変換します。アップロードは一切ありません。[ビューアのデモ](https://ryusui-hiro.github.io/document-svg/viewer/)で試せます。

サイトと一緒に配信します。2.4.0 より後の [GitHub Release](https://github.com/ryusui-hiro/document-svg/releases) の `docsvg-browser-<version>.tgz` には、ビルド済みのものが `web/` フォルダに入っています。リポジトリからビルドする場合は次のとおりです。

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cd bindings/wasm
npm run build:wasm          # writes bindings/wasm/web/pkg/
```

`web/`（リポジトリでは `bindings/wasm/web/`）をサイトにコピーし、`<docsvg-viewer>` 要素を使います。

```html
<script type="module" src="/docsvg/docsvg-viewer.js"></script>
<input type="file" id="file" accept=".pdf,.docx,.xlsx,.pptx">
<docsvg-viewer thumbnails></docsvg-viewer>

<script type="module">
  const viewer = document.querySelector('docsvg-viewer')
  viewer.options = { maxPages: 200 }
  document.getElementById('file').addEventListener('change', (event) => {
    viewer.openFile(event.target.files[0])
  })
</script>
```

この要素には、ページのサムネイル、拡大縮小、幅またはページ全体に合わせる表示、回転、全画面表示、キーボード操作（矢印キー、`+`、`-`、`f`、`r`）、表示中のページのダウンロードが備わっています。要素にファイルをドロップして開くこともできます。

- ファイルは HTTP で配信してください。`file://` で開いても動きません。ブラウザがそこではモジュールワーカーと WebAssembly をブロックするためです。
- Content-Security-Policy を使っている場合は、スクリプトに `'wasm-unsafe-eval'`、ワーカーに `'self'` を許可してください。
- ブラウザでの上限はほかの環境より低く、1 ファイルあたり 64 MiB（最大 256 MiB）、1,000 ページです。

## 文書の構造からレスポンシブなページを作る {#responsive}

ここまでのページは文書の絵です。`docsvg web` はそうではなく Web ページを作ります。HTML の見出し、段落、リスト、リンク、図をそのまま使い、スマートフォンでは 1 列、幅が足りるところでは元の列に分かれるスタイルシートを付けます。

```bash
docsvg web launch.pptx --output site/launch --widths 375,1280
docsvg web flyer.pdf --page 1 --behavior behavior.json --output site/flyer
```

フォルダには `index.html`、`styles.css`、`assets/`、`web.json` が入ります。

| 部分 | 中身 |
|---|---|
| `index.html` | `<h1>` は 1 つ、レベルを飛ばさない見出し、文字を持つ `<a href>` のリンク、`<img alt>` の図、`lang` と viewport。スクリプトはありません。 |
| `styles.css` | モバイルファーストのグリッドの行。指定した幅の間の `min-width` メディアクエリから列に分かれます。画像は `max-width: 100%`、文字サイズは `clamp()`。流れの外に置く配置はありません。 |
| `assets/` | 写真、ロゴ、図をページから切り出した SVG。変換、クリップパス、マスク、パターンを保ちます。埋め込まれたラスター画像はそのまま。 |
| `web.json` | シーンマニフェスト（すべての文字、図形、色、画像、リンクと、その範囲と確かさ）、ページの構造、与えた振る舞い、アセットの依存、フォント、元の要素への参照、使った部品、未解決の項目、各幅でのレイアウト、コードの検査結果。スキーマ: [`schemas/web-page-1.0.schema.json`](../../../schemas/web-page-1.0.schema.json)。 |

見た目からはボタンが何をするかは分かりません。そのため文書にリンクのないボタン状の図形は文字のまま `data-behavior="unimplemented"` で残り、`page.unimplemented` に載ります。振る舞いは別のファイルで与えます。

```json
{
  "actions": [
    {"target": "Pre-order now", "type": "form", "action": "https://example.com/preorder",
     "fields": [{"name": "email", "label": "Email address", "type": "email", "required": true}]},
    {"target": "Watch the demo", "type": "link", "href": "https://example.com/demo"}
  ],
  "alt": [{"target": "Logo", "alt": "Aurora"}]
}
```

`target` は部品の文字、元の名前（PowerPoint の図形名など）、`web.json` での ID のどれかです。`type` は `link`、`form`（スクリプトなしで送信するフォーム）、`button`（アプリのコードが結び付ける `<button data-event>`）です。リンクは文書自身のハイパーリンク（PowerPoint の文字と図形のリンク、PDF のリンク注釈）と本文中のアドレスから取ります。リンクになるのは `http`、`https`、`mailto`、`tel` だけで、何も取得も実行もしません。

Rust からは `document_svg::web::generate` が同じことをします。`build` と `render` は任意の `WebAdapter` を受け取り、[MCP サーバー](ai.md)では `web_page` として使えます。

## 他の人やモデルが書いたページを確かめる {#model-comparison}

`docsvg web validate` は、手で書いたものでもモデルが書いたものでも、そのページ用の HTML を `web.json` と照らし合わせます。文字、数値、リンク、図が残っているか、見出しとリンクが名前を持つ HTML の要素か、スクリプトがないか、流れの外に置いていないか、最も狭い幅を超える固定幅がないか、振る舞いのないボタンがないかを調べます。

```bash
docsvg web validate candidate/ --project site/launch/web.json --json
```

スクリーンショットだけを渡すプロンプトと、画像・`web.json`・`assets/` を渡すプロンプトの比較もこれで行います。同じモデル、同じ課題で文書ごとに 1 回ずつ実行し、`validate` をかけ、各幅でブラウザで見ます。比べるのは、失われた要素と文字（`text_coverage`、`missing-*`）、組み直されるか（`absolute-position`、`fixed-width`）、編集しやすさ（HTML の要素か 1 枚の絵か）、1 回あたりの費用です。有料のモデルを呼ぶので CI には入れません。テストは代わりに偽のアダプター（`FakeGenerationAdapter`）を使います。

## 他人から届いたファイルを扱うときの安全対策 {#safety}

SVG にはスクリプトやリンクを含められます。document-svg がそれらを書き込むことはありませんが、途中でページが悪意のあるものに差し替えられても安全でいられるよう、次のルールを守ってください。

1. ページは `<img>`（またはその中の Blob URL）で表示します。画像はスクリプトを実行せず、何も読み込みません。SVG のテキストを `innerHTML`、`dangerouslySetInnerHTML`、`v-html` に入れないでください。
2. 保存したページは、`image/svg+xml` として、`Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'` と `X-Content-Type-Options: nosniff` を付けて配信します。できれば別のドメインから配信してください。
3. アップロードに対しては入力の上限（`maxInputBytes`、`maxPages`、`maxTotalSvgBytes`）を下げ、サイズを固定したワーカープールで変換します。
4. 警告を表示します。`needsReview` が true のときは、プレビューが正確ではないことを読み手に伝えてください。

脅威モデルの詳細: [安全性と上限](https://ryusui-hiro.github.io/document-svg/safety.html)

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **SVG のテキストをページに入れない。** `innerHTML`、`dangerouslySetInnerHTML`、`v-html` は、差し替えられたページに含まれるものを何でも実行してしまいます。[安全対策](#safety)のとおり `<img>` を使ってください。

> [!WARNING]
> **ブラウザ向けのビルドは `file://` では動かない。** ブラウザがそこではモジュールワーカーと WebAssembly をブロックします。ファイルは HTTP で配信してください。

> [!WARNING]
> **Content-Security-Policy で WebAssembly を許可する必要がある。** スクリプトに `'wasm-unsafe-eval'`、ワーカーに `'self'` を許可してください。そうしないとビューアが起動できません。

> [!WARNING]
> **ブラウザでの上限は低い。** 1 ファイルあたり 64 MiB（最大 256 MiB）、1,000 ページです。それより大きなファイルはサーバーで変換してください。

> [!WARNING]
> **生成したページは出発点で、文書そのものではない。** 位置、文字幅、見出しのレベルは推定です。推定、欠落、未実装のものは `web.json` で確かめ、公開する前に各幅でページを見てください。

## 関連ページ {#related}

- [Node.js](node.md#express): Express でのアップロードプレビュー。
- [Python](python.md#fastapi): FastAPI でのアップロードのプレビュー API。
- [安全性と上限](https://ryusui-hiro.github.io/document-svg/safety.html): 脅威モデルと、document-svg が保証できないこと。
- [ビューアのデモ](https://ryusui-hiro.github.io/document-svg/viewer/): このサイトで動いているブラウザ向けのビルド。
- [web.json のスキーマ](../../../schemas/web-page-1.0.schema.json): `docsvg web` のシーンマニフェスト、ページ構造、振る舞いの指定。
