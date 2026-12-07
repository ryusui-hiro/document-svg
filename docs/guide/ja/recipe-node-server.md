# Next.js と Express のルート

アップロードを受け取り、そのページを SVG として返す 2 つのサーバールートです。Next.js App Router のルートハンドラーと、Express のルートです。どちらも Node.js バインディングの `preview()` を使います。これは Promise を返し、libuv のワーカースレッドで変換するので、その間もサーバーはほかのリクエストに応答し続けます。

## インストール {#install}

```bash
npm install document-svg            # plus next react react-dom, or express
```

パッケージには Linux（glibc と musl）、macOS、Windows の x64 と Arm64 向けのネイティブビルドが含まれていて、npm がインストール時に合うものを選びます。Node.js 18 以降が必要です。

## 共通のルール {#rules}

どちらのルートも、document-svg のエラーをメッセージの先頭から HTTP ステータスに変えます。

| メッセージの先頭 | ステータス |
|---|---|
| `safety limit exceeded` | 413: 大きすぎる、ページが多すぎる、SVG が多すぎる |
| `unsupported input` | 415 |
| `I/O error` | 500: サーバー側の問題なので、メッセージは見せません |
| それ以外（`invalid input`、`PDF error`、`ZIP error` など） | 422: ファイルが壊れているか、名乗っている種類と違います |

## Next.js のルートハンドラー {#nextjs}

ネイティブモジュールはバンドルに含めないでください。

```javascript
// next.config.mjs
/** @type {import('next').NextConfig} */
const nextConfig = {
  // Leave the native module to Node.js instead of bundling it.
  serverExternalPackages: ['document-svg'],
}
export default nextConfig
```

ルートは、`file` という名前のフィールドからフォームのアップロードを読みます。

```typescript
// app/api/preview/route.ts
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { preview } from 'document-svg'

export const runtime = 'nodejs'       // the native module cannot run on the Edge runtime
export const dynamic = 'force-dynamic'

const MAX_UPLOAD = 20 * 1024 * 1024
const ALLOWED = new Set(['.pdf', '.docx', '.xlsx', '.pptx', '.drawio', '.bpmn'])

function statusFor(message: string): number {
  if (message.startsWith('safety limit exceeded')) return 413
  if (message.startsWith('unsupported input')) return 415
  if (message.startsWith('I/O error')) return 500
  return 422
}

export async function POST(request: Request) {
  const length = Number(request.headers.get('content-length') ?? 0)
  if (length > MAX_UPLOAD + 64 * 1024) {
    return Response.json({ error: 'upload is too large' }, { status: 413 })
  }
  const form = await request.formData()
  const file = form.get('file')
  if (!(file instanceof File)) return Response.json({ error: 'send the file in a "file" field' }, { status: 400 })
  const ext = path.extname(file.name).toLowerCase()
  if (!ALLOWED.has(ext)) return Response.json({ error: 'unsupported file type' }, { status: 415 })
  if (file.size > MAX_UPLOAD) return Response.json({ error: 'upload is too large' }, { status: 413 })

  const dir = await mkdtemp(path.join(tmpdir(), 'docsvg-'))
  try {
    const input = path.join(dir, 'upload' + ext)
    await writeFile(input, Buffer.from(await file.arrayBuffer()))
    const result = await preview(input, { maxInputBytes: MAX_UPLOAD, maxPages: 50, maxTotalSvgBytes: 64 * 1024 * 1024 })
    return Response.json({
      needsReview: result.needsReview,
      pages: result.pages.map(({ number, widthPoints, heightPoints, warnings, svg }) =>
        ({ number, widthPoints, heightPoints, warnings, svg })),
    })
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    const status = statusFor(message)
    return Response.json({ error: status === 500 ? 'conversion failed' : message }, { status })
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
}
```

```bash
npx next build && npx next start
curl -F file=@report.pdf http://localhost:3000/api/preview
```

2 ページの US Letter の PDF では、次の答えが返ります。

```json
{"needsReview": false, "pages": [
  {"number": 1, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"},
  {"number": 2, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"}]}
```

壊れた PDF では 422 と `{"error": "PDF error: couldn't parse input: invalid file header"}`、25 MB のファイルでは 413、`notes.txt` では 415 が返ります。これは Next.js 16.5 で確かめました。

## Express のルート {#express}

Express ではファイルをリクエストの生のボディとして受け取り、名前は URL に入れるので、アップロード用のライブラリは要りません。

```javascript
// server.mjs
import express from 'express'
import { mkdtemp, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { preview } from 'document-svg'

const MAX_UPLOAD = 20 * 1024 * 1024
const ALLOWED = new Set(['.pdf', '.docx', '.xlsx', '.pptx', '.drawio', '.bpmn'])

// Turn a document-svg error into an HTTP status. The message prefix is the stable part.
function statusFor(error) {
  const message = String(error?.message ?? '')
  if (message.startsWith('safety limit exceeded')) return 413
  if (message.startsWith('unsupported input')) return 415
  if (message.startsWith('I/O error')) return 500
  return 422 // invalid input, or a damaged PDF, ZIP or XML structure
}

const app = express()

app.post('/api/preview/:name', express.raw({ type: '*/*', limit: MAX_UPLOAD }), async (req, res) => {
  const ext = path.extname(req.params.name).toLowerCase()
  if (!ALLOWED.has(ext)) return res.status(415).json({ error: `expected one of ${[...ALLOWED].join(', ')}` })

  const dir = await mkdtemp(path.join(tmpdir(), 'docsvg-'))
  try {
    const file = path.join(dir, 'upload' + ext)
    await writeFile(file, req.body)
    const result = await preview(file, {
      maxInputBytes: MAX_UPLOAD,
      maxPages: 50,
      maxTotalSvgBytes: 64 * 1024 * 1024,
    })
    res.json({
      version: result.version,
      needsReview: result.needsReview,
      pages: result.pages.map(({ number, widthPoints, heightPoints, warnings, svg }) =>
        ({ number, widthPoints, heightPoints, warnings, svg })),
    })
  } catch (error) {
    const status = statusFor(error)
    res.status(status).json({ error: status === 500 ? 'conversion failed' : error.message })
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

// express.raw() answers 413 itself when the body is over the limit.
app.use((error, req, res, next) => {
  res.status(error.status ?? 500).json({ error: error.message })
})

app.listen(3000, () => console.log('listening on http://localhost:3000'))
```

```bash
npm install express document-svg
node server.mjs
curl --data-binary @slides.pptx http://localhost:3000/api/preview/slides.pptx
```

2 枚のスライドのデッキでは `{"version": "2.1.0", "needsReview": false, "pages": [{"number": 1, "widthPoints": 720, "heightPoints": 405, …}, …]}` が返ります。20 MB を超えるボディでは 413 と `{"error": "request entity too large"}` が返ります。これは Express 5 で確かめました。

## ページを表示する {#show}

ブラウザでは、`document-svg/preview-ui` の `createSvgPreviewUrl()` で各 `svg` を `<img>` 用の Blob URL に変えます。コードは [Node.js のガイド](node.md#express)と [Web ページにページを表示する](web.md#server)にあり、パッケージの例 [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) はそれを React コンポーネントにまとめています。SVG のテキストを `innerHTML` や `dangerouslySetInnerHTML` に入れないでください。

## 落とし穴 {#pitfalls}

- **libuv のプールは共有されています。** 変換は、`fs`、`dns.lookup`、`zlib`、`crypto` が使うのと同じ 4 つの libuv スレッドで動きます。時間のかかる変換が 4 つ同時に動くと、次のアップロードの `writeFile` を含め、プロセス内のすべてのファイル読み込みが遅れます。`UV_THREADPOOL_SIZE=8 node server.mjs` のようにプールを大きくして Node を起動し、同時に実行する変換の数はそれより少なくしてください。
- **Next.js では `serverExternalPackages` が必要です。** これがないと、バンドラーはプラットフォームの `.node` ファイルをバンドルしようとします。Express のサーバーを esbuild や webpack でビルドする場合も、同じように `document-svg` を external に指定してください。
- **Edge ランタイムとミドルウェアでは変換できません。** ネイティブモジュールを使えないからです。ルートには `runtime = 'nodejs'` を残してください。
- **`request.formData()` はアップロード全体をメモリに保持します。** `content-length` のチェックで、読み込む前に大きなリクエストを断ります。ホスティングのプラットフォームにはリクエストとレスポンスのサイズに独自の上限があり、こちらの上限より低いこともあります。
- **コードを動かすプラットフォームでインストールしてください。** `npm ci` は、実行したマシン向けのネイティブビルドをインストールします。Mac の `node_modules` を Linux のイメージにコピーすると、合わないビルドが入ったままになります。[Docker のレシピ](recipe-docker.md)を参照してください。
- **Node.js のレポートは camelCase ですが、`conversion.json` は違います。** 返されるオブジェクトの `pageCount` と `widthPoints` は、`convert()` が書き出すファイルでは `page_count` と `width_points` です。
