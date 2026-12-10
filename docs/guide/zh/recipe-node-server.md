# Next.js 与 Express 路由

两个接收上传并以 SVG 返回其页面的服务器路由：一个 Next.js App Router 路由处理程序和一个 Express 路由。两者都使用 Node.js 绑定的 `preview()`，它返回一个 promise，并在 libuv 工作线程上转换，因此服务器在此期间仍可继续响应其他请求。

## 安装 {#install}

```bash
npm install document-svg            # plus next react react-dom, or express
```

该包为 Linux（glibc 和 musl）、macOS 和 Windows 的 x64 与 Arm64 提供原生构建，npm 在安装时会选择正确的那个。需要 Node.js 18 或更高版本。

## 共同规则 {#rules}

两个路由都根据 document-svg 错误消息的开头把它转换为 HTTP 状态：

| 消息开头 | 状态 |
|---|---|
| `safety limit exceeded` | 413：文件太大、页数太多或 SVG 太大 |
| `unsupported input` | 415 |
| `I/O error` | 500：服务器端的问题，因此不显示消息 |
| 其他任何情况（`invalid input`、`PDF error`、`ZIP error` 等） | 422：文件已损坏，或与其声称的类型不符 |

## Next.js 路由处理程序 {#nextjs}

不要把原生模块打包进 bundle：

```javascript
// next.config.mjs
/** @type {import('next').NextConfig} */
const nextConfig = {
  // Leave the native module to Node.js instead of bundling it.
  serverExternalPackages: ['document-svg'],
}
export default nextConfig
```

该路由从名为 `file` 的字段读取表单上传：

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

对于一个两页的 US Letter 尺寸 PDF，返回结果是：

```json
{"needsReview": false, "pages": [
  {"number": 1, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"},
  {"number": 2, "widthPoints": 612, "heightPoints": 792, "warnings": [], "svg": "<?xml …"}]}
```

损坏的 PDF 会得到 422 `{"error": "PDF error: couldn't parse input: invalid file header"}`，25 MB 的文件得到 413，`notes.txt` 得到 415。以上已在 Next.js 16.5 上验证。

## Express 路由 {#express}

Express 把文件作为原始请求体接收，文件名放在 URL 中，因此不需要上传库：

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

对于一个两张幻灯片的演示文稿：`{"version": "2.1.0", "needsReview": false, "pages": [{"number": 1, "widthPoints": 720, "heightPoints": 405, …}, …]}`。超过 20 MB 的请求体会得到 413 `{"error": "request entity too large"}`。以上已在 Express 5 上验证。

## 显示页面 {#show}

在浏览器中，`document-svg/preview-ui` 提供的 `createSvgPreviewUrl()` 会把每个 `svg` 转换为供 `<img>` 使用的 Blob URL；代码见 [Node.js 指南](node.md#express)和[在网页中显示页面](web.md#server)，该包的示例 [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) 则把它封装为一个 React 组件。不要把 SVG 文本放进 `innerHTML` 或 `dangerouslySetInnerHTML`。

## 常见陷阱 {#pitfalls}

- **libuv 线程池是共享的。** 转换运行在 `fs`、`dns.lookup`、`zlib` 和 `crypto` 所用的同样四个 libuv 线程上。同时进行四个耗时的转换，会拖慢进程中所有的文件读取，包括下一个上传的 `writeFile`。请用更大的线程池启动 Node，例如 `UV_THREADPOOL_SIZE=8 node server.mjs`，并让同时进行的转换数低于这个数字。
- **Next.js 中需要 `serverExternalPackages`。** 没有它，打包工具会尝试把平台的 `.node` 文件打包进去。在用 esbuild 或 webpack 构建的 Express 服务器中，也要以同样方式把 `document-svg` 标记为 external。
- **Edge 运行时和中间件无法转换。** 它们不支持原生模块。请在路由上保留 `runtime = 'nodejs'`。
- **`request.formData()` 会把整个上传内容保存在内存中。** `content-length` 检查会在读取之前拒绝大请求。托管平台会对请求和响应大小另加限制，可能比你设置的更低。
- **在运行代码的平台上安装。** `npm ci` 会安装适用于其运行机器的原生构建。把 Mac 上的 `node_modules` 复制到 Linux 镜像中，会得到错误的构建；参见 [Docker 示例](recipe-docker.md)。
- **Node.js 报告使用 camelCase，`conversion.json` 不使用。** 返回对象中的 `pageCount` 和 `widthPoints`，在 `convert()` 写出的文件中是 `page_count` 和 `width_points`。
