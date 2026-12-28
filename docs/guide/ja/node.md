# Node.js

npm の `document-svg` パッケージは、Node.js、Electron、サーバーサイドの TypeScript から、イベントループを止めずにファイルを変換します。

変換は libuv のワーカースレッドで動くので、文書の変換中もイベントループはリクエストを処理し続けます。このガイドでは API を紹介し、続けて Express でのアップロードプレビュー、Electron アプリ、ビルドスクリプトの完全な例を示します。

## 始める前に {#before}

- Windows、macOS、Linux（x64 または Arm64）上の Node.js 18 以降。
- optional dependencies を有効にしてパッケージをインストールしていること。そうすると npm は、使っているシステム向けのネイティブパッケージもインストールします。[インストール](installation.md#node)を見てください。

```bash
npm install document-svg
```

## 簡単な例 {#quick}

```javascript
const { preview } = require('document-svg')

preview('report.pdf').then((result) => {
  console.log(result.pageCount, 'pages')
  const svgText = result.pages[0].svg   // the first page, as SVG text
})
```

## API {#api}

```javascript
const { convert, preview, reverse, transform } = require('document-svg')
// or, in an ES module or TypeScript:
import { convert, preview, reverse, transform } from 'document-svg'
```

| 関数 | 戻り値 | 何をするか |
|---|---|---|
| `preview(file, options?)` | `Promise<PreviewReport>` | すべてのページを SVG のテキストとしてメモリ上に返します。ディスクには何も書き込みません。 |
| `convert(file, folder, options?)` | `Promise<ConversionReport>` | 新しいフォルダか空のフォルダに `page-NNNN.svg` と `conversion.json` を書き出します。 |
| `reverse(svgOrFolder, file, options?)` | `Promise<ReverseReport>` | SVG のページを PPTX、DOCX、XLSX、PDF、draw.io、DXF、PNG などにまとめます。 |
| `transform(svg, options?)` | `string` | SVG の文字列を整理します。同期関数です。 |

インストールされているバージョンは `require('document-svg/package.json').version` で読めます。

2 つ目のエントリポイント `document-svg/preview-ui` には、ページを表示するためのブラウザ用ヘルパーがあります。ネイティブコードを含まないので、バンドラーでフロントエンドのコードに含められます。

| 関数 | 何をするか |
|---|---|
| `createSvgPreviewUrl(svg)` | SVG を検査し、`<img>` 用の Blob URL を返します。 |
| `revokeSvgPreviewUrl(url)` | 画像がなくなったときに、その URL を解放します。 |
| `createSvgPreviewDataUrl(svg)` | `data:` URL を返します。ページを別のウィンドウやプロセスに渡すときに使います。 |
| `copySvgToClipboard(svg)` | 画像をコピーします（画像をコピーできない環境ではソースをコピーします）。クリックのハンドラーから呼び出してください。 |
| `copySvgSourceToClipboard(svg)` | SVG のソースをテキストとしてコピーします。 |

レポートは camelCase です。`pageCount`、`sourceFormat`、`needsReview`、`pages[].widthPoints` のようになります。TypeScript の型（`PreviewReport`、`ConvertOptions` など）はパッケージに含まれています。

## preview() {#preview}

```javascript
const { preview } = require('document-svg')

async function main() {
  const result = await preview('proposal.docx', { maxPages: 30 })
  console.log(`${result.sourceFormat}: ${result.pageCount} pages`)

  for (const page of result.pages) {
    console.log(page.number, `${page.widthPoints}×${page.heightPoints} pt`, page.warnings)
  }
  if (result.needsReview) {
    console.warn('Approximated:', result.warnings)
  }
}

main().catch((error) => {
  console.error(error.message)
  process.exitCode = 1
})
```

## オプション {#options}

`preview()` と `convert()` は同じオプションを受け取ります。`preview()` には、返す SVG のメモリ上限が 2 つ加わります。

| オプション | デフォルト | 何をするか |
|---|---|---|
| `jobs` | `1` | 同時に変換する PDF のページ数です。 |
| `maxPages` | `10000` | ページ、スライド、シートの最大数です。 |
| `maxInputBytes` | 512 MiB | 入力ファイルの最大サイズです。アップロードでは下げてください。 |
| `maxZipEntryBytes` | 128 MiB | PDF や ZIP ベースのファイルの中で、展開後の 1 パートの最大サイズです。 |
| `maxXmlEvents` | `5000000` | 1 パートあたりの XML パーサーの最大ステップ数です。 |
| `precision` | `5` | 座標の小数点以下の桁数です。 |
| `includeMetadata` | `true` | `false` にすると、来歴のメタデータを入れません。 |
| `outlineEmbeddedPdfText` | `false` | PDF の埋め込みフォントをアウトラインとして描画します。 |
| `embedDrawioSource` | `false` | 各 SVG に draw.io のソースを残します。 |
| `rasterTones` | `8` | 画像をトレースするときの階調数です。1〜16。 |
| `rasterFidelity` | `'standard'` | `'high'` にすると、画像をより忠実にトレースします。 |
| `stencilPaths` | なし | draw.io の図形ライブラリです。 |
| `svgz` | `false` | `convert()` のみ。gzip で圧縮したページを書き出します。 |
| `maxSvgBytes` | 64 MiB | `preview()` のみ。1 ページの SVG の最大サイズです。 |
| `maxTotalSvgBytes` | 256 MiB | `preview()` のみ。全ページ合計の最大サイズです。 |

## 例: Express でアップロードをプレビューする {#express}

サーバーはアップロードを変換し、ページを JSON で返します。ブラウザは各ページを `<img>` で表示します。

```javascript
// server.js
const express = require('express')
const { mkdtemp, writeFile, rm } = require('node:fs/promises')
const { tmpdir } = require('node:os')
const path = require('node:path')
const { preview } = require('document-svg')

const app = express()
const ALLOWED = new Set(['.pdf', '.docx', '.xlsx', '.pptx'])

app.post('/preview/:name', express.raw({ type: '*/*', limit: '20mb' }), async (req, res) => {
  const ext = path.extname(req.params.name).toLowerCase()
  if (!ALLOWED.has(ext)) return res.status(415).json({ error: 'Upload a PDF, Word, Excel or PowerPoint file.' })

  const dir = await mkdtemp(path.join(tmpdir(), 'preview-'))
  try {
    const file = path.join(dir, 'upload' + ext)
    await writeFile(file, req.body)
    const result = await preview(file, {
      maxInputBytes: 20 * 1024 * 1024,
      maxPages: 50,
      maxTotalSvgBytes: 64 * 1024 * 1024,
    })
    res.json({
      needsReview: result.needsReview,
      pages: result.pages.map(({ number, svg, warnings }) => ({ number, svg, warnings })),
    })
  } catch (error) {
    res.status(422).json({ error: error.message })
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

app.use(express.static('public'))
app.listen(3000)
```

```javascript
// public/app.js (bundled, so the import resolves)
import { createSvgPreviewUrl, revokeSvgPreviewUrl } from 'document-svg/preview-ui'

const urls = []
async function show(file) {
  urls.splice(0).forEach(revokeSvgPreviewUrl)
  const res = await fetch('/preview/' + encodeURIComponent(file.name), { method: 'POST', body: file })
  const data = await res.json()
  if (!res.ok) throw new Error(data.error)
  pages.replaceChildren(...data.pages.map((page) => {
    const img = new Image()
    img.alt = `Page ${page.number}`
    img.src = createSvgPreviewUrl(page.svg)
    urls.push(img.src)
    return img
  }))
}
```

`<img>` 要素は SVG を描画しますが、中身を実行することはありません。また、Blob URL を使うとページが HTML に入り込みません。そのため、この例では SVG のテキストを `innerHTML` に書き込んでいません。

## 例: Electron {#electron}

メインプロセスで変換し、SVG のテキストを IPC でレンダラーに送ります。

```javascript
// main.js
const { app, BrowserWindow, dialog, ipcMain } = require('electron')
const { preview } = require('document-svg')

ipcMain.handle('open-document', async () => {
  const { canceled, filePaths } = await dialog.showOpenDialog({
    filters: [{ name: 'Documents', extensions: ['pdf', 'docx', 'xlsx', 'pptx', 'drawio', 'dxf'] }],
  })
  if (canceled) return null
  const result = await preview(filePaths[0], { maxPages: 200 })
  return { pages: result.pages.map((p) => p.svg), needsReview: result.needsReview }
})
```

```javascript
// preload.js
const { contextBridge, ipcRenderer } = require('electron')
contextBridge.exposeInMainWorld('docs', { open: () => ipcRenderer.invoke('open-document') })
```

> [!WARNING]
> レンダラーでは、Express の例と同じように `createSvgPreviewUrl()` で各 SVG を表示します。`contextIsolation` は有効、`nodeIntegration` は無効のままにしてください。レンダラーがネイティブモジュールを必要とすることはありません。

## 例: ビルドスクリプト {#build}

`docs/` 内のすべての文書を静的サイト用の SVG に変換し、確認が必要なページがあればビルドを失敗させます。

```javascript
// scripts/docs-to-svg.mjs
import { readdir } from 'node:fs/promises'
import path from 'node:path'
import { convert } from 'document-svg'

const files = (await readdir('docs')).filter((f) => /\.(pdf|docx|pptx|xlsx|drawio)$/i.test(f))
let flagged = 0
for (const name of files) {
  const out = path.join('public/previews', path.parse(name).name)
  const report = await convert(path.join('docs', name), out, { precision: 3, includeMetadata: false })
  const pages = report.pages.filter((p) => p.warningCount > 0).map((p) => p.number)
  if (pages.length) {
    flagged++
    console.warn(`${name}: check pages ${pages.join(', ')}`)
  }
}
process.exitCode = flagged ? 1 : 0
```

## エラー {#errors}

どの関数も `Error` で reject します（`transform()` の場合は throw します）。`message` は問題の種類で始まります。

| メッセージの始まり | 発生するとき |
|---|---|
| `invalid input` | ファイルまたは引数が不正なとき。出力フォルダが空でない場合など。 |
| `unsupported input` | フォーマットを判別できなかったとき、または機能に対応していないとき。 |
| `safety limit exceeded` | `maxInputBytes` や `maxPages` などの上限に達したとき。 |
| `I/O error` | ファイルを読み書きできなかったとき。 |

```javascript
try {
  await preview(file, { maxInputBytes: 20 * 1024 * 1024 })
} catch (error) {
  if (error.message.startsWith('safety limit exceeded')) return tooLarge()
  if (error.message.startsWith('unsupported input')) return notSupported()
  throw error
}
```

## プラットフォームとバンドラー {#platforms}

- ビルド済みのネイティブモジュールは、macOS（x64、Arm64）、Windows（x64、Arm64）、Linux（x64、Arm64、glibc と musl）向けに配布しています。そのため Alpine のイメージでも動きます。対応する版の下限と、ほかの環境での方法は[ビルド済みで使える環境](installation.md#platforms)にあります。
- ネイティブモジュールを読み込めないとき、`require('document-svg')` は理由を `code` に入れたエラーを投げます（2.4.0 より後のリリース）。`DOCSVG_NATIVE_PACKAGE_MISSING`（インストールで省かれたか、`node_modules` が別の環境のもの）、`DOCSVG_NATIVE_LOAD_FAILED`（入っているが、システムが読み込めなかった）、`DOCSVG_UNSUPPORTED_PLATFORM`（対応していない環境）の 3 つです。メッセージにはパッケージ名と対処が書かれています。
- サーバー用のバンドルでは、`document-svg` を external に指定してください（esbuild では `external: ['document-svg']`、Next.js では `serverExternalPackages`）。こうするとバンドラーがネイティブモジュールに手を加えません。
- `document-svg/preview-ui` は素の JavaScript なので、ブラウザ向けにバンドルできます。

## つまずきやすい点 {#pitfalls}

> [!WARNING]
> **optional dependencies を省かない。** `--no-optional` や `--omit=optional` を付けてインストールしたり、`node_modules` を別のシステムからコピーしたりすると、ネイティブパッケージが入らず `Cannot find module 'document-svg-…'` になります。

> [!WARNING]
> **変換はメインプロセスで行う。** Electron では、document-svg をメインプロセスかユーティリティプロセスから呼び出し、レンダラーからは呼び出さないでください。また、ネイティブパッケージを `asar` から展開してください。[例: Electron](#electron)を見てください。

> [!WARNING]
> **サーバー用のバンドルにパッケージを含めない。** `document-svg` を external に指定して、バンドラーがネイティブモジュールに手を加えないようにしてください。[プラットフォームとバンドラー](#platforms)を見てください。

> [!WARNING]
> **SVG のテキストを HTML に直接挿入しない。** 各ページは `createSvgPreviewUrl()` を使って `<img>` で表示してください。[Web ページにページを表示する](web.md#safety)を見てください。

> [!WARNING]
> **出力フォルダは新しいものか空のものにする。** ファイルが入っているフォルダに対しては、`convert()` は何も書き込む前に `invalid input` で reject します。

## 関連ページ {#related}

- [リファレンス: Node.js](https://ryusui-hiro.github.io/document-svg/reference.html#node): すべての関数、オプション、型。
- [Web ページにページを表示する](web.md): Blob URL、React、ブラウザのビューア。
- [変換レポートの読み方](reports.md): `pageCount`、`needsReview`、警告の意味。
- [Python](python.md): Python から使う同じ API。
