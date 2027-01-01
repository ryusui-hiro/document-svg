# document-svg

**没有原来的软件，也能让人和 AI 智能体看到 PDF、Word、Excel、PowerPoint、图表和 CAD 图纸的每一页：既是 SVG，也是带精确位置的文本。转换在你自己的机器上完成。**

[English](README.md) · [日本語](README.ja.md) ·
[项目网站](https://ryusui-hiro.github.io/document-svg/zh/) ·
[在浏览器中试用 PDF 和 Office 查看器（英文）](https://ryusui-hiro.github.io/document-svg/viewer/) ·
[示例](https://ryusui-hiro.github.io/document-svg/zh/samples.html) ·
[发布版本](https://github.com/ryusui-hiro/document-svg/releases)

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#许可证)

| 在哪里用 | 软件包页面 | 安装 |
|---|---|---|
| Python 3.10+ | [![PyPI](https://img.shields.io/pypi/v/document-svg?label=PyPI&logo=pypi&logoColor=white)](https://pypi.org/project/document-svg/) | `python -m pip install document-svg` |
| Node.js 18+ | [![npm](https://img.shields.io/npm/v/document-svg?label=npm&logo=npm)](https://www.npmjs.com/package/document-svg) | `npm install document-svg` |
| Rust | [![crates.io](https://img.shields.io/crates/v/document-svg?label=crates.io&logo=rust)](https://crates.io/crates/document-svg) [![docs.rs](https://img.shields.io/docsrs/document-svg?label=docs.rs)](https://docs.rs/document-svg) | `cargo add document-svg` |
| 仅命令行（无需 Rust） | [![Release](https://img.shields.io/github/v/release/ryusui-hiro/document-svg?label=release&logo=github)](https://github.com/ryusui-hiro/document-svg/releases/latest) | [从 Releases 下载](https://github.com/ryusui-hiro/document-svg/releases/latest) |

**[完整安装指南](https://ryusui-hiro.github.io/document-svg/zh/installation.html)** · [文档](https://ryusui-hiro.github.io/document-svg/zh/docs.html) · [实践示例](https://ryusui-hiro.github.io/document-svg/zh/examples.html)

**今后的方向：** [目标与路线图（英文、日文）](https://github.com/ryusui-hiro/document-svg/discussions/794) · [看板（英文）](https://github.com/users/ryusui-hiro/projects/3)

> **[了解 document-svg 的实际用法](https://document-svg-guide.genialzebra5.chatgpt.site/zh/)** — 查看真实转换效果，了解适合你的应用场景，并按步骤开始使用。
>
> 提供[简体中文](https://document-svg-guide.genialzebra5.chatgpt.site/zh/)、[English](https://document-svg-guide.genialzebra5.chatgpt.site/en/)和[日本語](https://document-svg-guide.genialzebra5.chatgpt.site/)版本。

document-svg 把文档、图表和技术图纸转换成普通的 SVG 图片，一页一张。
SVG 在任何浏览器里都能显示，放大不会模糊，也能像其他图片一样直接放进网页。
和页面一起，它还会生成一份简短的报告，如实写明哪些内容没能原样还原。

它不是一个单独打开使用的应用，而是嵌进其他东西里的转换组件：网站、内部工具、审查流程，或者 AI 助手。
它以 Node.js 包、Python 包、Rust 库和命令行工具（`docsvg`）的形式提供。

| PowerPoint | Excel | draw.io | CAD 图纸（DXF） |
|---|---|---|---|
| <img src="https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0001.svg" alt="转换成 SVG 的 PowerPoint 幻灯片" width="200"> | <img src="https://ryusui-hiro.github.io/document-svg/assets/samples/xlsx/page-0001.svg" alt="转换成 SVG 的 Excel 工作表" width="200"> | <img src="https://ryusui-hiro.github.io/document-svg/assets/samples/drawio/page-0001.svg" alt="转换成 SVG 的 draw.io 图" width="200"> | <img src="https://ryusui-hiro.github.io/document-svg/assets/samples/dxf/page-0001.svg" alt="转换成 SVG 的 DXF 图纸" width="200"> |

上面每张图都是本仓库示例文件的原样转换结果，没有任何修饰。

## 给用 LLM 和智能体做东西的人

语言模型擅长读写文本。可 `.pptx` 是一个装着 XML 的 ZIP，截图会把每个数字变成像素，导出成 Markdown 又会丢掉每样东西在页面上的位置。document-svg 把每一页按人看到的样子交给模型：带位置的文本，以及 SVG。模型用 SVG 回答的内容，还能变回可编辑的 PowerPoint。

**拿同一张幻灯片对比。** 样例幻灯片第 2 页有一张季度营收柱状图：

<img src="https://ryusui-hiro.github.io/document-svg/assets/samples/pptx/page-0002.svg" alt="一张幻灯片：四个指标、Q3 FY25 到 Q3 FY26 的季度营收柱状图和三条要点" width="560">

导出成 Markdown（[MarkItDown](https://github.com/microsoft/markitdown) 0.1.10，`markitdown sample.pptx`）时，柱子的数值和季度名称成了两份分开的列表，而且顺序相反：

```text
48.2
…
43.0
41.8

39.1
36.4

Q3 FY25
Q4 FY25
Q1 FY26
…
```

按顺序配对，Q3 FY25 就成了 4,820 万美元，实际是 3,640 万美元。`docsvg prompt` 保留每段文字的位置，模型可以按位置把数值和它下面的名称对上：

```text
$ docsvg prompt sample.pptx --mode text --pages 2
(124.6, 250.2) 39.1
(188.6, 243.7) 41.8
…
(117.9, 365) Q4 FY25
(181.9, 365) Q1 FY26
```

这样整张幻灯片约 360 个 token。表格也一样：单元格按显示的样子给出 `71.4%`，而不是 `0.714004`。

| | 做什么 | 命令 |
|---|---|---|
| **读** | 每一页都给出带位置的文本，逐页给出，不超过 token 上限；需要看图的页面再附上 SVG。 | `docsvg prompt deck.pptx --mode text --max-tokens 20000` |
| **检查** | 在模型写的 SVG 里找出超出框的文字、叠在一起的文字和跑到页面外的图形，并画成 PNG 给模型看。 | `docsvg check answer.svg --png answer.png` |
| **核实** | 不调用别的模型，在文档里查找模型引用的每一页和每段原话，只保留证据确实存在的结论。 | `docsvg annotate verify-answer answer.json --input report.pdf` |
| **写回** | 把模型写的 SVG 变成 PowerPoint 或 draw.io，图形、连接线和文本框都还能拖动。 | `docsvg reverse answer.svg --output answer.pptx --editable` |
| **交给智能体** | 同样的工具通过 MCP 提供给 Claude Code、Codex、GitHub Copilot 和基于 OpenAI Responses API 的应用。 | `claude mcp add docsvg -- docsvg mcp` |

全部在本地运行：不上传，不需要账号、API 密钥或 GPU。模型只会看到你发给它的内容。

**适用场景。** 如果你要从长篇文字文档中为检索（RAG）生成干净的 Markdown，MarkItDown、[Docling](https://github.com/docling-project/docling)、[Marker](https://github.com/datalab-to/marker) 这类专门的转换工具更合适；document-svg 也不会对扫描页做 OCR。当版面本身承载含义（幻灯片、图表、表格、流程图、图纸），需要模型指出依据在哪里，或者需要把模型的回答变回人能打开的文件时，选 document-svg。

详见 [用于 AI 提示词的 SVG](https://ryusui-hiro.github.io/document-svg/zh/guide-ai.html)、[有据回答的核验](https://ryusui-hiro.github.io/document-svg/zh/guide-grounded-answers.html)和[审批幻灯片](https://ryusui-hiro.github.io/document-svg/zh/guide-approval-decks.html)（模型只负责排版，每个数字都来自你的数据）。

## 在本地将 PDF 和 DXF 转换为 SVG

安装 CLI 后，在仓库根目录运行以下命令，使用新的输出目录：

```bash
docsvg samples/source/sample.pdf --output out/pdf --json
docsvg samples/source/sample.dxf --output out/dxf --json
```

- **PDF：** 将 [原始 PDF](https://github.com/ryusui-hiro/document-svg/blob/main/samples/source/sample.pdf) 与转换后的 [第 1 页](https://github.com/ryusui-hiro/document-svg/blob/main/samples/svg/pdf/page-0001.svg) 和 [第 2 页](https://github.com/ryusui-hiro/document-svg/blob/main/samples/svg/pdf/page-0002.svg) 对照。[转换报告](https://github.com/ryusui-hiro/document-svg/blob/main/samples/svg/pdf/conversion.json) 显示两页均为 612 × 792 pt，没有警告，但这不保证视觉上完全一致。纯图片扫描件不会自动进行 OCR。
- **DXF：** 查看 [平面图](https://github.com/ryusui-hiro/document-svg/blob/main/samples/source/sample.dxf) 和 [生成的 SVG](https://github.com/ryusui-hiro/document-svg/blob/main/samples/svg/dxf/page-0001.svg)。在 SVG 源码中查找 `id="layer-WALLS"` 即可定位墙体组。可在 [DXF 转换报告](https://github.com/ryusui-hiro/document-svg/blob/main/samples/svg/dxf/conversion.json) 中查看页面警告。

## 为什么用它

- **文件不离开你手里。** 转换在你的电脑或你自己的服务器上完成。不上传、不注册账号、不收集使用数据，所以不能外发的合同和设计图也能生成预览。
- **谁都能打开。** 看图的人不需要 Office、AutoCAD 或专用查看器，有浏览器就够了。
- **没做到的，会告诉你。** 没有哪个转换工具能百分之百还原。document-svg 不会悄悄丢掉图表或字体，而是按页记录被省略或近似处理的地方，你看完再决定能不能拿去分享。
- **打开文件，不等于运行文件。** 宏、脚本、表单提交和外部链接只会被显示或跳过，绝不执行。超出大小和页数上限的文件会被拒绝。但这不是内存上限，不可信的文件请在限制了内存的进程里转换。
- **一个工具顶很多个。** Office 文档、PDF、图表、CAD 和三维模型、科研数据和业务数据，都用同样的方式转换，输出形式也一样。
- **也能转回去。** SVG 页面可以重新打包成 PowerPoint、Word、Excel、draw.io 或 CAD 文件。

## 大家用它做什么

- **在代码审查中看到文档改动。** GitHub Action 会转换拉取请求中改动的幻灯片、表格和 PDF，审查者不再只看到“二进制文件已更改”。
- **在自己的应用里预览上传的文件，** 不用在服务器上装 Office，也不用购买查看器 SDK。
- **让图和代码一起保持最新：** 每次构建文档时，把 draw.io、Mermaid、PlantUML、D2 或 Graphviz 文件渲染成图片。
- **没有 CAD 也能检查图纸和三维模型：** 在网页上查看平面图、电路板、加工路径和模型。
- **让 AI 助手读懂文档：** 用一个可靠的步骤代替截图；AI 画的幻灯片和流程图，也能变成别人可以编辑的 PowerPoint 和 draw.io 文件。

每个例子在[项目网站](https://ryusui-hiro.github.io/document-svg/zh/use-cases.html)上都有更详细的说明。[真实文档的转换结果](https://ryusui-hiro.github.io/document-svg/zh/guide-real-documents.html)记录了用政府资料、论文、业务流程图等 20 个公开文件试用后，哪些做得到、哪些做不到。

## 安装

按你想从哪里调用，选一种即可，不需要全部安装。

| 你想要… | 安装 |
|---|---|
| 在 Node.js 或 Electron 应用中转换（Node.js 18 或更高） | `npm install document-svg` |
| 在 Python 中转换（Python 3.10 或更高） | `python -m pip install document-svg` |
| 使用 `docsvg` 命令或 Rust 库 | `cargo install document-svg --locked` / `cargo add document-svg` |

npm 和 pip 的软件包已经为 Windows、macOS 和 Linux 预编译好，不需要 Rust。
如果只想用命令行又不想安装 Rust，可以从[发布页面](https://github.com/ryusui-hiro/document-svg/releases)下载适合你系统的文件，把 `docsvg` 放到 `PATH` 中。

### 获取位置与安装位置

| 软件包 | 页面 | 安装到哪里 |
|---|---|---|
| npm 的 `document-svg` | [npmjs.com/package/document-svg](https://www.npmjs.com/package/document-svg) | 项目的 `node_modules/document-svg`，另外还会装上一个适合你系统的预编译包，例如 `node_modules/document-svg-darwin-arm64` |
| PyPI 的 `document-svg` | [pypi.org/project/document-svg](https://pypi.org/project/document-svg/) | 当前环境的 `site-packages/document_svg` |
| crates.io 的 `document-svg` | [crates.io/crates/document-svg](https://crates.io/crates/document-svg) | `cargo install` 会把 `docsvg` 放到 `~/.cargo/bin`（Windows 为 `%USERPROFILE%\.cargo\bin`）；`cargo add` 会把库加入你的项目 |
| GitHub 发布页面 | [发布版本](https://github.com/ryusui-hiro/document-svg/releases) | 解压到的位置；把 `docsvg` 放到 `PATH` 中 |

可以用 `npm ls document-svg`、`python -m pip show document-svg` 或 `docsvg --version` 确认是否已安装以及安装位置。
Rust API 文档在 [docs.rs](https://docs.rs/document-svg)。四种用法的全部函数、选项和默认值汇总在[开发者参考](docs/API.zh-CN.md)（[网站版](https://ryusui-hiro.github.io/document-svg/zh/reference.html)）中。GitHub Packages 上需要认证的 npm 镜像见 [docs/PUBLISHING.md](docs/PUBLISHING.md#installing-the-github-packages-mirror)。

## 试一试

```sh
docsvg slides.pptx --output out/slides
```

输出位置必须是新的或空的文件夹。你会得到每页一个 SVG，以及一份转换记录：

```text
out/slides/
├── page-0001.svg
├── page-0002.svg
└── conversion.json
```

页面在任何浏览器里都能打开。记录里会列出**警告（warnings）**，也就是近似处理或省略的内容，比如替换了字体、跳过了不支持的填充。
没有报错不代表完美：有警告时，请在分享之前由人检查一下页面。

“一页”就是每种文件最自然的单位：PDF 的一页、一张幻灯片、Word 排版后的一页、工作表打印时的一页，或者 draw.io 图的一页。

### 在 Node.js / TypeScript 中

```js
const { convert, preview } = require('document-svg')

async function main() {
  // 把 SVG 文件写到文件夹
  const report = await convert('slides.pptx', 'out/slides')
  console.log(report.pageCount, report.warnings)

  // 或者不写文件，直接在内存中拿到页面（例如发送给浏览器）
  const result = await preview('slides.pptx')
  const firstPageSvg = result.pages[0].svg
  console.log('需要检查:', result.needsReview)
}

main().catch(console.error)
```

转换在 Node.js（服务器或 Electron 主进程）中运行，不会阻塞主线程。
在浏览器端，用不加载原生代码的小工具 `document-svg/preview-ui` 把每一页当作图片显示。
详见 [Node.js 指南](bindings/node/README.md)和[预览指南](bindings/node/docs/preview.zh-CN.md)。

### 在 Python 中

```python
from document_svg import convert, preview

report = convert("report.docx", "out/report")
print(report["page_count"], report["warnings"])

result = preview("report.docx")          # 不写文件，直接在内存中拿到页面
first_page_svg = result["pages"][0]["svg"]
```

详见 [Python 指南](bindings/python/README.md)。

### 在 Rust 中

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> Result<(), document_svg::Error> {
    let report = convert_path("report.pdf", "out/report", &ConvertOptions::default())?;
    println!("{} pages, {} warnings", report.page_count, report.warnings.len());
    Ok(())
}
```

API 文档在 [docs.rs](https://docs.rs/document-svg)。

### 只在浏览器里运行

对于 PDF、Word、Excel 和 PowerPoint，有一个完全在浏览器里完成转换的 WebAssembly 版本，不需要服务器，也不会上传文件。
它没有作为软件包发布，需要你从 [`bindings/wasm`](bindings/wasm/README.md) 自己构建。构建之前可以先[在浏览器中试用](https://ryusui-hiro.github.io/document-svg/viewer/)。

## 在应用中显示页面

请把每一页当作图片显示（例如用 `<img>` 元素）。不要把 SVG 的内容直接贴进页面的 HTML：附带的显示辅助工具会做基本检查，但并不能让任意 SVG 都变得无害。
以图片形式显示的文字无法选中或搜索。

文字会使用显示 SVG 的环境中已有的字体，在别的电脑上可能看起来略有不同。
对于 PDF，如果外观比可选中的文字更重要，可以把嵌入字体的文字转换成轮廓。

## 把 SVG 转回 Office 或 CAD 文件

```sh
docsvg reverse out/slides --output slides.pptx
docsvg reverse out/report --output report.docx
docsvg reverse out/drawing --output drawing.dxf
```

输出文件的扩展名决定格式：PowerPoint、Word、Excel、PDF、draw.io、DXF、G-code、STL 等。
转回去的是页面的外观，段落、单元格、公式和图表不会重建。

draw.io 图是例外：转换时加上 `--embed-drawio-source`，之后 `reverse` 就能还原出原来可编辑的图。

## 支持的格式

| 领域 | 例子 |
|---|---|
| 办公与文档 | PDF、Word、Excel、PowerPoint（新旧格式都支持）、OpenDocument、RTF、电子邮件、日历、电子书、Markdown、HTML |
| 图表 | draw.io、Visio、Mermaid、PlantUML、D2、Graphviz、BPMN |
| CAD、CAM 与三维 | DXF、Gerber、G-code、HP-GL、STL、OBJ、STEP、IGES、glTF、IFC |
| 仿真 | Gmsh、VTK、OpenFOAM、Abaqus、Nastran 等网格 |
| 数据与地图 | CSV、JSON、YAML、图表、LaTeX 公式、GeoJSON、KML、GeoPackage |
| 图像 | PNG、JPEG、TIFF、WebP、DICOM、SVG |

有的格式能完整绘制；另一些格式（例如 DWG 或 Access 数据库）显示的是内容概要，而不是图形本身。
每种格式都有评级：A（直接按文件内容绘制）、B（从像素描出轮廓）、C（从图形推断表格等结构）。

- [可搜索的格式列表](https://ryusui-hiro.github.io/document-svg/zh/formats.html) —— 查查你的文件能不能用
- [技术格式矩阵](docs/FORMATS.md)（英文）—— 每个扩展名的保真度说明
- [支持的功能与限制](docs/SUPPORT.md)

## 从 AI 助手和 GitHub 中使用

| 在哪里 | 怎么做 |
|---|---|
| Claude Code | `/plugin marketplace add ryusui-hiro/document-svg`，然后 `/plugin install document-svg@document-svg` |
| Codex | 在本地仓库中运行 `./scripts/install-codex-plugin.sh`，然后开始一个新任务 |
| GitHub Copilot | 在 Copilot 的准备步骤中加上下面的安装 action |
| GitHub CLI | 运行 `./scripts/install-gh-extension.sh`，然后 `gh docsvg convert report.pdf --output preview/report` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main` |

如果没有安装 Rust，安装脚本会使用经过校验和验证的发布版本。
要预览拉取请求中改动的文档，把下面的工作流加到你的仓库：

```yaml
name: Document preview
on:
  pull_request:
    paths: ['**.pdf', '**.pptx', '**.xlsx', '**.docx']
jobs:
  preview:
    uses: ryusui-hiro/document-svg/.github/workflows/document-preview.yml@main
    permissions:
      contents: read
      pull-requests: write
```

每个改动的文档都会转换成页面，可以从运行结果中下载；每个文档有几页、出现了几条警告，会以评论形式告诉你。
更多内容见 [GitHub 与智能体集成指南](docs/GITHUB_INTEGRATION.md)和[面向 AI 智能体的指南](docs/AI_USAGE_GUIDE.md)（英文）。

## 安全与局限

- 文件不会上传到任何地方，宏、脚本和外部链接也不会被执行或获取。
- 需要密码才能打开的 PDF，除非用 `--password` 提供密码，否则会被拒绝；不会去破解密码。只设置了权限密码（例如“禁止打印”）的 PDF 会像在其他查看器中一样被打开，这些限制不会被强制执行。
- 输入大小、压缩包内容和页数都有上限。不要只是为了让难处理的文件通过而调高。
- 已有的文件绝不会被覆盖。
- 如果陌生人也能向你的服务上传文件，请在单独的、限制了内存和时间的进程里运行转换。
- 警告是“请检查”的信号，不是准确性或安全性的证明。医学影像和报告不会做匿名化处理。

在用于公开服务之前，请阅读[安全与局限](https://ryusui-hiro.github.io/document-svg/zh/safety.html)和[安全策略](SECURITY.md)。

### 平台支持与故障排查

| 平台（x64 和 ARM64） | npm 包 | Python 包 | 命令行 |
|---|---|---|---|
| Windows | 预编译 | 预编译 | 预编译 |
| macOS | 预编译 | 预编译 | 预编译 |
| Linux（Ubuntu、Debian 等 glibc 系统） | 预编译 | 预编译 | 预编译 |
| Linux（Alpine 等 musl 系统） | 预编译 | 2.4.0 之后预编译 | 预编译 |

Windows、macOS、glibc 和 musl 的最低版本、如何检查你的系统，以及其他系统（32 位、FreeBSD、Android、RISC-V）上的办法，见[安装指南](https://ryusui-hiro.github.io/document-svg/zh/installation.html#platforms)。

- 如果 pip 开始从源码构建，说明没有适合你的 Python 和系统的预编译包，请先升级 pip。构建需要 Rust 和 C 链接器。
- 如果 npm 安装后无法加载，请确认可选依赖已安装，并且 Node.js 与机器的 CPU 类型一致。把 `node_modules` 复制到别的系统上是不能用的。
- SVG 页面可以在较新的浏览器、resvg、librsvg 2.46 及以上版本中显示。

## 绘制云架构图

除了转换之外，仓库里还有一个用 Azure、AWS 和 Google Cloud 官方图标绘制架构图的工具。
见[云架构指南](docs/CLOUD_ARCHITECTURE.md)和[业务架构图模板](docs/BUSINESS_ARCHITECTURE.md)。

## 参与开发

```sh
cargo test --workspace --locked
```

完整的检查步骤见 [CONTRIBUTING.md](CONTRIBUTING.md)，转换器的结构见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。
发布步骤见 [docs/PUBLISHING.md](docs/PUBLISHING.md)，变更记录见 [CHANGELOG.md](CHANGELOG.md)。

## 许可证

**MIT OR Apache-2.0**，任选其一。再分发时，请保留你所选许可证要求的版权声明和许可证文本。
见 [LICENSE](LICENSE)、[LICENSE-MIT](LICENSE-MIT)、[LICENSE-APACHE](LICENSE-APACHE) 以及附带的[第三方许可证](THIRD_PARTY_LICENSES.txt)。
