# Node.js

`document-svg` npm 包可以在 Node.js、Electron 和服务端 TypeScript 中转换文件，而不会阻塞事件循环。

转换在 libuv 工作线程上运行，因此在转换文档期间，你的事件循环仍可继续处理请求。本指南先介绍 API，然后给出 Express 上传预览、Electron 应用和构建脚本的完整示例。

## 开始之前 {#before}

- Windows、macOS 或 Linux（x64 或 Arm64）上的 Node.js 18 或更高版本。
- 安装该包时启用可选依赖，使 npm 同时安装适合你系统的原生包。参见[安装](installation.md#node)。

```bash
npm install document-svg
```

## 快速示例 {#quick}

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

| 函数 | 返回值 | 作用 |
|---|---|---|
| `preview(file, options?)` | `Promise<PreviewReport>` | 在内存中以 SVG 文本返回所有页面。不向磁盘写入任何内容。 |
| `convert(file, folder, options?)` | `Promise<ConversionReport>` | 把 `page-NNNN.svg` 和 `conversion.json` 写入一个新的或空的文件夹。 |
| `reverse(svgOrFolder, file, options?)` | `Promise<ReverseReport>` | 把 SVG 页面打包为 PPTX、DOCX、XLSX、PDF、draw.io、DXF、PNG 等格式。 |
| `transform(svg, options?)` | `string` | 整理一个 SVG 字符串。同步执行。 |

已安装的版本可以用 `require('document-svg/package.json').version` 读取。

第二个入口 `document-svg/preview-ui` 提供用于显示页面的浏览器辅助函数。它不含原生代码，因此打包工具可以把它放进前端代码：

| 函数 | 作用 |
|---|---|
| `createSvgPreviewUrl(svg)` | 检查 SVG，并返回一个供 `<img>` 使用的 Blob URL。 |
| `revokeSvgPreviewUrl(url)` | 在图像移除时释放该 URL。 |
| `createSvgPreviewDataUrl(svg)` | 一个 `data:` URL，用于把页面交给另一个窗口或进程。 |
| `copySvgToClipboard(svg)` | 复制图像（在无法复制图像的环境中复制其源码）。请在点击事件中调用。 |
| `copySvgSourceToClipboard(svg)` | 以文本形式复制 SVG 源码。 |

报告使用 camelCase：`pageCount`、`sourceFormat`、`needsReview`、`pages[].widthPoints`。TypeScript 类型（`PreviewReport`、`ConvertOptions` 等）随包提供。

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

## 选项 {#options}

`preview()` 和 `convert()` 接受相同的选项；`preview()` 另外有两个针对返回 SVG 的内存上限。

| 选项 | 默认值 | 作用 |
|---|---|---|
| `jobs` | `1` | 同时转换的 PDF 页数。 |
| `maxPages` | `10000` | 最多的页面、幻灯片或工作表数。 |
| `maxInputBytes` | 512 MiB | 最大输入文件大小。处理上传文件时请调低。 |
| `maxZipEntryBytes` | 128 MiB | PDF 或基于 ZIP 的文件中单个部件解压后的最大大小。 |
| `maxXmlEvents` | `5000000` | 每个部件最多的 XML 解析步数。 |
| `precision` | `5` | 坐标的小数位数。 |
| `includeMetadata` | `true` | `false` 会省略来源元数据。 |
| `outlineEmbeddedPdfText` | `false` | 把 PDF 嵌入字体绘制为轮廓。 |
| `embedDrawioSource` | `false` | 在每个 SVG 中保留 draw.io 源数据。 |
| `rasterTones` | `8` | 描摹图像时的灰度级数，1–16。 |
| `rasterFidelity` | `'standard'` | `'high'` 更贴近地描摹图像。 |
| `stencilPaths` | 无 | draw.io 形状库。 |
| `svgz` | `false` | 仅限 `convert()`：gzip 压缩的页面。 |
| `maxSvgBytes` | 64 MiB | 仅限 `preview()`：单个页面 SVG 的最大大小。 |
| `maxTotalSvgBytes` | 256 MiB | 仅限 `preview()`：所有页面合计的最大大小。 |

## 示例：用 Express 实现上传预览 {#express}

服务器转换上传的文件，并以 JSON 返回页面。浏览器通过 `<img>` 显示每个页面。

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

`<img>` 元素会绘制 SVG，但从不运行其中的任何内容；Blob URL 让页面内容不进入你的 HTML。因此这些示例从不把 SVG 文本写入 `innerHTML`。

## 示例：Electron {#electron}

在主进程中转换，并通过 IPC 把 SVG 文本发送给渲染进程：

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
> 在渲染进程中，按 Express 示例的方法用 `createSvgPreviewUrl()` 显示每个 SVG。保持 `contextIsolation` 开启、`nodeIntegration` 关闭；渲染进程从不需要原生模块。

## 示例：构建脚本 {#build}

把 `docs/` 中的每个文档转换为静态网站使用的 SVG，如果有页面需要检查，则让构建失败：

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

## 错误 {#errors}

每个函数都会以 `Error` 拒绝（对于 `transform()` 则是抛出）。其 `message` 以问题类型开头：

| 消息开头 | 何时出现 |
|---|---|
| `invalid input` | 文件或参数无效，例如输出文件夹非空。 |
| `unsupported input` | 无法识别该格式，或不支持某项功能。 |
| `safety limit exceeded` | 达到了 `maxInputBytes` 或 `maxPages` 等上限。 |
| `I/O error` | 无法读取或写入某个文件。 |

```javascript
try {
  await preview(file, { maxInputBytes: 20 * 1024 * 1024 })
} catch (error) {
  if (error.message.startsWith('safety limit exceeded')) return tooLarge()
  if (error.message.startsWith('unsupported input')) return notSupported()
  throw error
}
```

## 平台与打包工具 {#platforms}

- 预构建的原生模块覆盖 macOS（x64、Arm64）、Windows（x64、Arm64）和 Linux（x64、Arm64，glibc 和 musl），因此 Alpine 镜像也可以使用。最低版本以及其他系统上的办法见[有预构建包的系统](installation.md#platforms)。
- 原生模块无法加载时，`require('document-svg')` 会抛出错误，并用 `code` 说明原因（2.4.0 之后的发布版）：`DOCSVG_NATIVE_PACKAGE_MISSING`（安装时被省略，或 `node_modules` 来自另一个系统）、`DOCSVG_NATIVE_LOAD_FAILED`（已安装，但系统无法加载）或 `DOCSVG_UNSUPPORTED_PLATFORM`（没有适合该系统的构建）。错误信息会写出包名和处理方法。
- 在服务端打包中把 `document-svg` 标记为外部依赖（esbuild 中为 `external: ['document-svg']`，Next.js 中为 `serverExternalPackages`），使打包工具不处理原生模块。
- `document-svg/preview-ui` 是纯 JavaScript，可以为浏览器打包。

## 注意事项 {#pitfalls}

> [!WARNING]
> **保留可选依赖。** 使用 `--no-optional` 或 `--omit=optional` 安装，或者从另一个系统复制 `node_modules`，都会缺少原生包：`Cannot find module 'document-svg-…'`。

> [!WARNING]
> **在主进程中转换。** 在 Electron 中，请在主进程或 utility 进程中调用 document-svg，绝不要在渲染进程中调用，并把原生包从 `asar` 中解包出来。参见 [Electron](#electron)。

> [!WARNING]
> **不要把该包打进服务端打包产物。** 把 `document-svg` 标记为外部依赖，使打包工具不处理原生模块。参见[平台与打包工具](#platforms)。

> [!WARNING]
> **绝不要把 SVG 文本插入 HTML。** 用 `createSvgPreviewUrl()` 通过 `<img>` 显示每一页。参见[在网页中显示页面](web.md#safety)。

> [!WARNING]
> **输出文件夹必须是新的或空的。** 对于已有文件的文件夹，`convert()` 会在写入任何内容之前以 `invalid input` 拒绝。

## 相关页面 {#related}

- [参考：Node.js](https://ryusui-hiro.github.io/document-svg/reference.html#node): 所有函数、选项和类型。
- [在网页中显示页面](web.md): Blob URL、React 和浏览器查看器。
- [阅读转换报告](reports.md): `pageCount`、`needsReview` 和警告的含义。
- [Python](python.md): Python 中的同一套 API。
