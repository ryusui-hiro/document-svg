# 常见问题

对大家最先会问的问题的简短回答。

每个回答都链接到详细说明它的指南。

## 它需要联网或上传我的文件吗？ {#offline}

不需要。docsvg 在你的机器上运行，WebAssembly 版本则在用户的浏览器中运行。没有账号、没有 API 密钥、没有遥测，也不检查更新，因此可以用于机密文件，也可以在没有网络的机器上使用。参见[离线使用](installation.md#offline)。

## 可以在商业产品中使用吗？ {#license}

可以。docsvg 采用 MIT 或 Apache-2.0 双重许可，由你任选其一。两者都允许商业使用、修改和再分发。分发副本时请保留许可声明。

## 需要 Microsoft Office、LibreOffice 或 CAD 程序吗？ {#no-office}

不需要。每种格式都由 docsvg 自己的代码读取。不会安装或启动任何其他程序，在 Linux、macOS 和 Windows 上得到的结果都相同。

## 为什么文本看起来与原文件略有不同？ {#fonts}

SVG 记录文档使用的字体名称，查看器用它拥有的字体绘制文本。如果缺少某种字体，就会使用相似的字体，因此字形会不同，有些行也可能稍宽或稍窄。位置来自文档，所以布局保持不变。关于何时应把文本改为轮廓，请参见[字体](office.md#fonts)。

## 能读取扫描文档吗？ {#scans}

能显示，但不能识别。扫描的 PDF 输出为其中包含的页面图像，PNG、JPEG 或 TIFF 扫描件则被描摹为灰色的矢量形状。没有 OCR，因此扫描件中的文字无法搜索。参见[图像转 SVG](images.md)。

## 在我的网站上显示这些 SVG 安全吗？ {#safe-to-show}

用 `<img src="page-0001.svg">` 或 CSS 背景来显示。以这些方式显示时，浏览器不会运行 SVG 中的任何脚本，也不会从中获取任何内容。docsvg 不会在输出中写入脚本或外部链接，但最好仍然避免内联来自他人上传文件的 SVG。参见[文件来自他人时的安全](web.md#safety)。

## 可以编辑 SVG 再把它转回原来的格式吗？ {#edit-back}

部分可以。`docsvg reverse` 把 SVG 页面打包为 PowerPoint、Word、Excel、PDF 及其他格式。默认情况下 Office 页面会作为图片转回，而不是可编辑的文本和单元格；加上 `--editable` 后，会根据所画内容重建为形状、文本框、段落和单元格，外观接近原页面，但不是原文件：样式、版式和公式不会恢复。用 `--embed-drawio-source` 生成的 draw.io 图表会恢复为可编辑的形状，CAD、加工和 3D 格式则会接收 SVG 的几何图形。参见[用 reverse 写回](concepts.md#reverse)。

## 转换结果有多忠实？ {#fidelity}

每种格式都有一个评级。A 级格式根据其自身的矢量内容绘制。B 级格式（例如栅格图像和科学网格数据）经过描摹或渲染。C 级格式根据文件描述的内容重建，例如旧 `.doc` 文件的文本。D 级格式只给出概要：显示名称和数量，不显示内容本身。[格式列表](https://ryusui-hiro.github.io/document-svg/formats.html)显示每种格式的评级，[结果有多忠实？](concepts.md#tiers)解释了这些评级。

## 为什么有些页面被标记为需要审阅？ {#warnings}

当页面上有内容被近似处理、简化或省略时，该页面就会有警告。报告以普通句子的形式列出这些警告。请把页面和这些句子交给人来查看；不要匹配其中的措辞，因为措辞可能会变。参见[阅读转换报告](reports.md)。

## 能处理多大的文件？ {#limits}

默认情况下，输入最大 512 MiB，归档中的每个部分最大 128 MiB，一个文档最多 10,000 页。更大的输入会以错误结束，而不会占满内存或磁盘。可以用 `--max-input-mib`、`--max-entry-mib` 和 `--max-pages`，或绑定中对应的选项修改这些上限。报告中的 `largest_page_ir_bytes` 有助于你确定工作进程的规格。

## 可以并行转换文件吗？ {#threads}

可以。在 Python 中，`convert()` 和 `preview()` 在工作时会释放 GIL，因此多个线程可以同时进行转换。在 Node.js 中，这些函数返回 promise，并在 libuv 线程池中运行。在命令行中，`-j 4` 最多同时绘制四页 PDF，不同的文件可以作为不同的进程运行。参见[转换大量文件](cli.md#batch)。

## 浏览器版本支持哪些格式？ {#browser}

WebAssembly 版本可以转换 PDF、Word、Excel 和 PowerPoint。其他格式需要使用命令行、Python、Node.js 或 Rust。参见[在浏览器中使用 WebAssembly](web.md#wasm)。

## 如何知道我使用的是哪个版本？ {#version}

运行 `docsvg --version`。在 Python 中，`document_svg.__version__` 是已安装的版本；在 Node.js 中，用 `require('document-svg/package.json').version` 读取。每份报告也有 `version` 字段，即写出该报告的版本，与缓存的页面一起保存的应是这个值。[CHANGELOG](../../../CHANGELOG.md) 列出了每个版本的改动。

## 在哪里报告问题？ {#report}

在 [GitHub](https://github.com/ryusui-hiro/document-svg/issues) 上提交 issue。如果可以分享，请附上文件；如果不能，请附上 `conversion.json` 报告和问题描述。安全问题请按照[安全策略](../../../SECURITY.md)的说明私下报告。

## 相关页面 {#related}

- [安装](installation.md#troubleshooting): 安装失败时怎么办。
- [document-svg 的工作原理](concepts.md): 忠实度、警告和安全模型。
- [安全与上限](https://ryusui-hiro.github.io/document-svg/safety.html): 威胁模型和默认上限。
- [支持](../../../docs/SUPPORT.md): 在哪里提问，以及如何报告问题。
