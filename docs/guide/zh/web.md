# 在网页中显示页面

document-svg 写出的页面是普通的 SVG 图像，所有浏览器都能显示。

本指南介绍把它们显示到屏幕上的三种方式，以及在文档来自他人时如何安全地做到这一点。

## 开始之前 {#before}

- 要显示的页面，或用来转换的包：[命令](cli.md)、[Python](python.md) 或 [Node.js](node.md)。
- 仅对于浏览器版本：带有 `wasm32-unknown-unknown` 目标和 `wasm-bindgen-cli` 的 Rust，参见[在浏览器中使用 WebAssembly](#wasm)。

选择在哪里转换文件：

| 文件在哪里转换 | 格式 | 适用场景 |
|---|---|---|
| 预先由命令或构建脚本转换 | 全部 | 文档事先已知：文档网站、wiki、README。 |
| 在你的服务器上或 Electron 主进程中 | 全部 | 用户向你的应用上传文件。 |
| 在浏览器中，使用 WebAssembly | PDF、Word、Excel、PowerPoint | 文件不得离开用户的设备，或你没有服务器。 |

## 静态文件 {#static}

转换一次，然后像链接任何图像一样链接这些页面：

```bash
docsvg handbook.pdf --output public/handbook
```

```html
<figure>
  <img src="/handbook/page-0001.svg" alt="Handbook, page 1" width="595" height="842" loading="lazy">
  <figcaption>Page 1 of the employee handbook</figcaption>
</figure>
```

根据 `conversion.json` 中的 `width_points` 和 `height_points` 设置 `width` 和 `height`，可以避免页面加载时布局跳动。在 Markdown（GitHub、GitLab、大多数 wiki）中，`![Page 1](handbook/page-0001.svg)` 也可以使用。

## 从你的服务器 {#server}

用 [Node.js](node.md#express) 或 [Python](python.md#fastapi) 转换，把 SVG 文本发送到页面，再用 Blob URL 显示：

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

在 React 中，npm 包的示例 [`SvgPreview.tsx`](../../../bindings/node/examples/SvgPreview.tsx) 把同样的调用封装成了一个组件。

## 在浏览器中使用 WebAssembly {#wasm}

浏览器版本在用户的设备上、在 Web Worker 内转换 PDF、Word、Excel 和 PowerPoint。不上传任何内容。可以试用：[查看器演示](https://ryusui-hiro.github.io/document-svg/viewer/)。

它从仓库构建，并随你的网站一起提供：

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cd bindings/wasm
npm run build:wasm          # writes bindings/wasm/web/pkg/
```

把 `bindings/wasm/web/` 复制到你的网站，然后使用 `<docsvg-viewer>` 元素：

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

该元素提供页面缩略图、缩放、适合宽度或适合页面、旋转、全屏、键盘导航（方向键、`+`、`-`、`f`、`r`）以及下载当前页面。它也接受拖放到其上的文件。

- 请通过 HTTP 提供这些文件。用 `file://` 打开无法工作，因为浏览器会在该环境下阻止模块 worker 和 WebAssembly。
- 如果使用 Content-Security-Policy，请为脚本允许 `'wasm-unsafe-eval'`，为 worker 允许 `'self'`。
- 浏览器中的上限比其他环境低：每个文件 64 MiB（最多 256 MiB），1,000 页。

## 文件来自他人时的安全 {#safety}

SVG 可以包含脚本和链接。document-svg 从不写入它们，但即使页面在传输途中被替换为恶意页面，下面的规则也能保证你的安全：

1. 用 `<img>`（或在其中使用 Blob URL）显示页面。图像从不运行脚本，也不加载任何内容。绝不要把 SVG 文本放进 `innerHTML`、`dangerouslySetInnerHTML` 或 `v-html`。
2. 以 `image/svg+xml` 提供已存储的页面，并带上 `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'` 和 `X-Content-Type-Options: nosniff`，最好使用单独的域名。
3. 为上传文件调低输入上限（`maxInputBytes`、`maxPages`、`maxTotalSvgBytes`），并在固定大小的 worker 池中转换。
4. 显示警告。当 `needsReview` 为 true 时，告诉读者该预览并不精确。

关于威胁模型的更多内容：[安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html)。

## 注意事项 {#pitfalls}

> [!WARNING]
> **绝不要把 SVG 文本放进页面。** `innerHTML`、`dangerouslySetInnerHTML` 和 `v-html` 会运行被替换的页面中包含的任何内容。请使用 `<img>`，参见[文件来自他人时的安全](#safety)。

> [!WARNING]
> **浏览器版本无法通过 `file://` 使用。** 浏览器会在该环境下阻止模块 worker 和 WebAssembly；请通过 HTTP 提供这些文件。

> [!WARNING]
> **Content-Security-Policy 必须允许 WebAssembly。** 为脚本允许 `'wasm-unsafe-eval'`，为 worker 允许 `'self'`，否则查看器无法启动。

> [!WARNING]
> **浏览器中的上限更低。** 每个文件 64 MiB（最多 256 MiB），1,000 页。更大的文件请在服务器上转换。

## 相关页面 {#related}

- [Node.js](node.md#express): 用 Express 实现上传预览。
- [Python](python.md#fastapi): 用 FastAPI 实现上传预览 API。
- [安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html): 威胁模型，以及 document-svg 无法保证的内容。
- [查看器演示](https://ryusui-hiro.github.io/document-svg/viewer/): 在本站运行的浏览器版本。
