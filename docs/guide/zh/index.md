# document-svg 文档

document-svg 在你自己的机器上把文档、图表、绘图和图像转换为 SVG，每页一个文件。你可以在终端、Python、Node.js、Rust、浏览器、CI 任务或 AI 助手中调用它。本文档说明如何在上述每种环境中安装它、如何用它完成常见任务，以及它的工作原理，以便你了解一次转换会得到什么结果。

> [!TIP]
> 第一次使用？[功能一览](capabilities.md)用一页说明输入什么、输出什么。然后阅读[安装](installation.md)和[快速入门](quickstart.md)；两者各需大约五分钟。

:::cards
- [功能一览](capabilities.md): 它能读取的所有文件类型、输出什么、如何写回 Office 和 CAD，以及它不做什么。
- [安装](installation.md): 安装命令、Python 包、npm 包或 Rust crate，检查安装结果，并从源码构建。
- [快速入门](quickstart.md): 转换第一个文件，阅读报告，并在网页中显示页面。
- [操作指南](cli.md): 每篇针对一项任务的实用指南：批量转换、Web 应用、notebook、CI、图像、AI 提示词。
- [按文件类型分类的指南](office.md): PDF 与 Office 文件、图表，以及 CAD、PCB 和 3D 文件各自会变成什么，以及哪些选项对它们重要。
- [集成示例](recipes.md): 可直接复制的集成代码：FastAPI、Flask、Next.js 与 Express 路由、Docker、AWS Lambda 与 Cloud Run、任务队列、静态站点构建和缩略图。
- [概念](concepts.md): 转换过程中发生了什么、各种警告的含义，以及 document-svg 不作保证的内容。
- [阅读转换报告](reports.md): `conversion.json` 的每个字段、警告的含义，以及如何在代码中据此处理。
- [常见问题](faq.md): 关于隐私、许可、字体、扫描件、安全性、上限和线程的简短回答。
- [document-svg 内部结构](internals.md): 面向贡献者：处理流程、页面模型、仓库地图，以及如何添加格式。
- [参考](https://ryusui-hiro.github.io/document-svg/reference.html): 命令、Node.js、Python 和 Rust 的所有函数、选项、默认值和错误。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 260 多种输入格式，以及每种格式的绘制还原程度。
:::

## 可以用它做什么 {#what}

| 任务 | 从这里开始 |
|---|---|
| 在终端或 shell 脚本中转换文件 | [命令行](cli.md) |
| 在 Web 应用中显示上传的 PDF、Word、Excel 或 PowerPoint 文件 | [Node.js](node.md)、[在网页中显示页面](web.md) |
| 在 Python 脚本、notebook 或 FastAPI 服务中转换文件 | [Python](python.md) |
| 在 Rust 程序中集成转换功能 | [Rust](rust.md) |
| 预览拉取请求中改动的文档 | [CI 与 GitHub Actions](ci.md) |
| 把图片、扫描件或 AI 生成的图像转换为平滑的轮廓 | [图像转 SVG](images.md) |
| 把文档和图表以 AI 模型可读、可模仿的文本形式提供给它 | [用于 AI 提示词的 SVG](ai.md) |
| 在实际应用中加入上传预览、任务队列或文档构建 | [集成示例](recipes.md) |
| 了解用真实的公开文件试用后，哪些做得到、哪些做不到 | [真实文档的转换结果](real-documents.md) |
| 了解 PDF、Word、Excel 或 PowerPoint 文件转换后的样子 | [PDF 与 Office 文档](office.md) |
| 发布 draw.io、BPMN 或 Mermaid 图表，并保持其可编辑 | [图表](diagrams.md) |
| 无需 CAD 软件即可显示 DXF 图纸、STEP 零件、IFC 建筑或电路板 | [CAD、PCB 与 3D](cad.md) |
| 在代码中判断哪些页面需要人工检查 | [阅读转换报告](reports.md) |
| 修复读取器或添加新格式 | [document-svg 内部结构](internals.md) |

## 我需要哪个包？ {#packages}

所有包都包含同一个用 Rust 编写的转换器，区别只在于从哪里调用它。

| 包 | 安装 | 调用环境 |
|---|---|---|
| `docsvg` 命令 | `cargo install document-svg --locked`，或从 GitHub Releases 下载现成文件 | 终端、shell 脚本、CI、AI 助手 |
| PyPI `document-svg` | `python -m pip install document-svg` | Python 3.10 或更高版本 |
| npm `document-svg` | `npm install document-svg` | Node.js 18 或更高版本、Electron |
| crates.io `document-svg` | `cargo add document-svg` | Rust 程序 |
| 浏览器查看器 | 从仓库构建 | 网页，无需服务器 |

## 在所有环境中都成立的三点 {#promises}

- **文件留在你的机器上。** 不上传任何内容，不需要账号、密钥或网络访问。可以用于机密文件，也可以在没有互联网连接的机器上使用。
- **文件只被读取，不被运行。** 文档中的宏、脚本、外部链接和远程图像不会被执行或获取。
- **无法绘制的内容会被报告。** 每次转换都会写出一份报告。如果有内容被近似处理或被省略，报告会逐页说明。

## 获取帮助 {#help}

- 简单的问题：[常见问题](faq.md)中可能已有答案。
- 显示结果不对：提交一个 [issue](https://github.com/ryusui-hiro/document-svg/issues)，附上该文件（或能重现同一问题的更小文件）和 `conversion.json` 报告。
- 安全问题：请按照 [SECURITY.md](https://github.com/ryusui-hiro/document-svg/blob/main/SECURITY.md) 处理，不要提交公开 issue。
- 每个版本及其改动：[CHANGELOG.md](https://github.com/ryusui-hiro/document-svg/blob/main/CHANGELOG.md)。
