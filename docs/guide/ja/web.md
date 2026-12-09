# Web ページにページを表示する

document-svg が書き出すページは普通の SVG 画像なので、どのブラウザでも表示できます。

このガイドでは、ページを画面に表示する 3 つの方法と、他人から届いた文書を安全に表示する方法を説明します。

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

リポジトリからビルドし、サイトと一緒に配信します。

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.128 --locked
cd bindings/wasm
npm run build:wasm          # writes bindings/wasm/web/pkg/
```

`bindings/wasm/web/` をサイトにコピーし、`<docsvg-viewer>` 要素を使います。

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

## 関連ページ {#related}

- [Node.js](node.md#express): Express でのアップロードプレビュー。
- [Python](python.md#fastapi): FastAPI でのアップロードのプレビュー API。
- [安全性と上限](https://ryusui-hiro.github.io/document-svg/safety.html): 脅威モデルと、document-svg が保証できないこと。
- [ビューアのデモ](https://ryusui-hiro.github.io/document-svg/viewer/): このサイトで動いているブラウザ向けのビルド。
