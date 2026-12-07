# Next.js and Express routes

Two server routes that take an upload and return its pages as SVG: a Next.js App Router route handler and an Express route. Both use the Node.js binding's `preview()`, which returns a promise and converts on a libuv worker thread, so the server keeps answering other requests meanwhile.

## Install {#install}

```bash
npm install document-svg            # plus next react react-dom, or express
```

The package ships native builds for Linux (glibc and musl), macOS and Windows on x64 and Arm64, and npm picks the right one when it installs. Node.js 18 or newer is needed.

## Shared rules {#rules}

Both routes turn a document-svg error into an HTTP status from the start of its message:

| Message starts with | Status |
|---|---|
| `safety limit exceeded` | 413: too large, too many pages, too much SVG |
| `unsupported input` | 415 |
| `I/O error` | 500: a problem on the server, so the message is not shown |
| anything else (`invalid input`, `PDF error`, `ZIP error`, …) | 422: the file is damaged or not what it claims |

## Next.js route handler {#nextjs}

Keep the native module out of the bundle:

```javascript
// next.config.mjs
/** @type {import('next').NextConfig} */
const nextConfig = {
  // Leave the native module to Node.js instead of bundling it.
  serverExternalPackages: ['document-svg'],
}
export default nextConfig
```

The route reads a form upload from a field named `file`:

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

For a two-page US Letter PDF the answer is:

```json
{"needsReview": false, "pages": [
  {"number": 1, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"},
  {"number": 2, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"}]}
```

A damaged PDF gives 422 `{"error": "PDF error: couldn't parse input: invalid file header"}`, a 25 MB file 413 and `notes.txt` 415. This was checked with Next.js 16.5.

## Express route {#express}

Express takes the file as the raw request body, with its name in the URL, so no upload library is needed:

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

For a two-slide deck: `{"version": "2.1.0", "needsReview": false, "pages": [{"number": 1, "widthPoints": 720, "heightPoints": 405, …}, …]}`. A body over 20 MB gives 413 `{"error": "request entity too large"}`. This was checked with Express 5.

## Show the pages {#show}

In the browser, `createSvgPreviewUrl()` from `document-svg/preview-ui` turns each `svg` into a Blob URL for an `<img>`; the [Node.js guide](node.md#express) and [Showing pages in a web page](web.md#server) have the code, and the package's example [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) wraps it in a React component. Do not put the SVG text into `innerHTML` or `dangerouslySetInnerHTML`.

## Pitfalls {#pitfalls}

- **The libuv pool is shared.** Conversions run on the same four libuv threads that `fs`, `dns.lookup`, `zlib` and `crypto` use. Four long conversions at once delay every file read in the process, including the `writeFile` of the next upload. Start Node with a larger pool, for example `UV_THREADPOOL_SIZE=8 node server.mjs`, and keep the number of conversions at once below it.
- **`serverExternalPackages` is needed in Next.js.** Without it the bundler tries to bundle the platform's `.node` file. In esbuild or webpack builds of an Express server, mark `document-svg` as external in the same way.
- **The Edge runtime and middleware cannot convert.** They have no native modules. Keep `runtime = 'nodejs'` on the route.
- **`request.formData()` holds the whole upload in memory.** The `content-length` check rejects large requests before it is read. Hosted platforms add their own limits on request and response size, which can be lower than yours.
- **Install on the platform that runs the code.** `npm ci` installs the native build for the machine it runs on. Copying `node_modules` from a Mac into a Linux image leaves it with the wrong one; see the [Docker recipe](recipe-docker.md).
- **The Node.js report is camelCase, `conversion.json` is not.** `pageCount` and `widthPoints` in the returned object are `page_count` and `width_points` in the file `convert()` writes.
