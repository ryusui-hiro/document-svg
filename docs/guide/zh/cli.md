# 命令行

`docsvg` 命令每次运行把一个文件转换为每页一个 SVG 和一份报告。

本指南介绍日常命令、最常用的选项、转换大量文件、把 SVG 写回 Office 及其他格式，以及整理 SVG。所有选项都列在[参考](https://ryusui-hiro.github.io/document-svg/reference.html#cli)中。

## 开始之前 {#before}

- 已安装 `docsvg`，并且它在你的 `PATH` 中：`docsvg --version` 会打印其版本。参见[安装](installation.md#cli)。
- 每次转换都用一个新的或空的文件夹存放输出。

## 转换文件 {#convert}

```bash
docsvg report.pdf --output preview/report
```

- 格式由文件扩展名决定。当扩展名缺失或过于通用（`.xml`、`.json`、`.txt`）时，docsvg 还会查看文件的开头字节。
- `--output` 必须是新的或空的文件夹。docsvg 从不覆盖或删除文件：如果该文件夹中已有任何内容，命令会在写入之前停止。
- 成功时命令以状态 0 退出。失败时以 1 退出，并把问题输出到标准错误。`Caused by:` 行以错误类型开头：`invalid input`、`unsupported input`、`safety limit exceeded` 或 `I/O error`。

```text
Error: failed to convert report.pdf into preview/report

Caused by:
    invalid input: output directory must be empty
```

在尝试之前检查某种格式是否受支持：

```bash
docsvg formats dxf --details
docsvg formats "visio" --lang ja
```

## 最常用的选项 {#options}

| 选项 | 适用场景 |
|---|---|
| `--jobs 4` | PDF 页数很多。同时转换这么多页；其他格式逐页转换。 |
| `--max-pages 20` | 只需要前几页，例如用于缩略图。 |
| `--precision 2` | 希望文件更小。页面上的位置保留 2 位小数，而不是 5 位。在放大绘制的组内会多保留位数，在缩小绘制的组内会少保留，因此绘制位置同样精确。 |
| `--no-metadata` | 不希望在每个 SVG 中保存源文件名和转换器版本。 |
| `--svgz` | 需要 gzip 压缩的 `page-NNNN.svgz` 文件，大小约为三分之一。 |
| `--json` | 由脚本读取结果。完整报告既输出到标准输出，也写入 `conversion.json`。 |
| `--stencils shapes.xml` | draw.io 图表使用了自定义形状库。没有该库时，这类形状会绘制为带标签的方框。 |
| `--embed-drawio-source` | 希望之后在 draw.io 中把该 SVG 作为可编辑图表再次打开。 |
| `--outline-embedded-pdf-text` | PDF 的嵌入字体必须显示得完全准确，且文字不需要可选中。请确认字体许可允许这样做。 |

安全上限（`--max-input-mib`、`--max-entry-mib`、`--max-xml-events`）用于阻止过大或恶意的文件。处理不受信任的上传文件时请调低它们；不要只为了让某个难处理的文件通过而调高它们。

## 在脚本中读取结果 {#json}

```bash
docsvg slides.pptx --output out/slides --json > report.json
jq '.page_count, [.pages[] | select(.warning_count > 0) | .number]' report.json
```

这会输出页数以及有警告的页面编号。输出文件夹中的 `conversion.json` 内容相同。

## 转换大量文件 {#batch}

docsvg 每次运行只接受一个输入，因此用循环来转换一个文件夹。每个文件都有一个以其名称命名的输出文件夹：

```bash
for f in documents/*.{pdf,docx,xlsx,pptx}; do
  [ -e "$f" ] || continue
  docsvg "$f" --output "preview/$(basename "${f%.*}")" || echo "failed: $f" >&2
done
```

在 PowerShell 中：

```powershell
Get-ChildItem documents -Include *.pdf,*.docx,*.xlsx,*.pptx -Recurse | ForEach-Object {
  docsvg $_.FullName --output "preview/$($_.BaseName)"
}
```

要利用所有核心，可以同时运行多个转换。使用 GNU parallel 或 xargs：

```bash
ls documents/*.pdf | xargs -P 4 -I{} sh -c 'docsvg "$1" --output "preview/$(basename "$1" .pdf)"' _ {}
```

一个文件失败不会让其他文件停止。检查退出状态或 `failed:` 行，找出需要查看的文件。

## 把 SVG 写回其他格式 {#reverse}

`docsvg reverse` 把 SVG 页面打包为另一种文件。输出扩展名决定格式：

```bash
docsvg reverse out/slides --output slides-copy.pptx    # one slide per SVG page
docsvg reverse out/report --output report.pdf
docsvg reverse diagram.svg --output diagram.drawio
docsvg reverse plan.svg --output plan.dxf
docsvg reverse page-0001.svg --output page.png
```

- 对于 PowerPoint、Word、Excel、PDF、draw.io 和 HTML，一个包含页面的文件夹会变成一个多页文件。PNG、WebP、DXF、STL、代码以及大多数其他格式只接受一个 SVG。
- 在 Office 输出中，每个页面是一张矢量图片。原来的幻灯片版式、段落和单元格公式不会重建。你可以在图片上绘制、调整其大小，并在其周围添加文字。
- 用 `--embed-drawio-source` 生成的 SVG，经 `reverse … .drawio` 后会恢复为可编辑的形状；其他 SVG 会变成图表中的一张图片。

## 整理、缩小和压缩 SVG {#transform}

```bash
docsvg transform page-0001.svg --output small.svg --minify --precision 2 --remove-metadata
docsvg transform logo.svg --output logo-dark.svg --monochrome "#e5e7eb"
docsvg transform chart.svg --output chart-fluid.svg --responsive
docsvg transform page-0001.svg --output page-0001.svgz      # gzip it
docsvg transform page-0001.svgz --output page-0001.svg      # and back
cat input.svg | docsvg transform - --output - --minify > out.svg
```

> [!NOTE]
> 除输出名称外不带任何选项时，`transform` 只在 SVG 和 SVGZ 之间转换，SVG 本身逐字节保持不变。

`docsvg` 写出的页面本身已经很紧凑，所以 `--minify` 主要去掉的是缩进。路径数据用绘制相同图形的最短命令写出：相对或绝对坐标取较短者，水平和垂直线写成 `H` 和 `V`，不重复相同的命令字母。`stroke-width="1"`、`fill-opacity="1"` 这类默认值属性以及不起作用的 transform 不会写出。一段文字的字形位置合并为一个 `x` 列表。渲染结果相同，文字仍可选中，id、`data-*` 属性、图层和嵌入的 draw.io 源都会保留。`transform` 不会对其他程序生成的 SVG 采用这种写法：其路径数据只会因 `--precision` 和 `--clean-paths` 而改变。中间没有其他内容时，裁剪直接放在被裁剪的元素上；PDF 路径的上下翻转写进坐标本身，而不是在每条路径上写 `matrix(1 0 0 -1 …)`。同一页上出现不止一次的图片（例如图中重复的图标）只在 `<defs>` 中写一次，每个副本是带有自己 id 和 `data-*` 属性的 `<use>`。页面上大多数文字使用的字体族和字号只在根 `<svg>` 上写一次，`xml:space="preserve"` 只加在不加就会改变空格的文字上。

`--style-classes` 更进一步：每组重复出现的 `fill`、`stroke` 和字体属性合并为一条 `<style>` 规则，元素改用 `class`。

```bash
docsvg transform sheet.svg --output sheet-small.svg --style-classes
```

渲染结果相同。适合在未压缩大小重要的场合使用，例如放进提示词的 SVG 或不经 gzip 提供的文件：工作表和图大约缩小五分之一。gzip 之后只对大而重复的页面有帮助（一万行的工作表或密集的图约 6 %）；小页面上 gzip 本来就能找到重复，样式表反而让文件略大。默认关闭。读取 `fill="…"` 属性而不读取 CSS 的工具（包括 `docsvg reverse` 的普通读取）会丢失这些样式。已经带有 `<style>` 元素、`class` 属性或动画的 SVG 保持不变。

## 在其他工具中使用 {#integrations}

| 工具 | 方法 |
|---|---|
| Makefile | `preview/%: documents/%.pdf ; docsvg $< --output $@` |
| GitHub Actions | `uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main`，参见 [CI 与 GitHub Actions](ci.md) |
| GitHub CLI | 运行 `./scripts/install-gh-extension.sh` 后，使用 `gh docsvg convert report.pdf --output preview/report` |
| AI 助手 | Claude Code 和 Codex 插件会替你调用 `docsvg`，参见[用于 AI 提示词的 SVG](ai.md) |

## 常见错误 {#errors}

| `Caused by:` 行的开头 | 原因与解决方法 |
|---|---|
| `invalid input: output directory must be empty` | 该文件夹中已有文件。使用新文件夹，或清空这个文件夹。 |
| `unsupported input` | 无法识别该格式。检查扩展名，或运行 `docsvg formats <extension>`。 |
| `safety limit exceeded` | 文件超过了某个上限。消息会指出是哪个上限；只有在信任该文件时才调高它。 |
| `I/O error` | 输入不存在，或无法写入该文件夹。 |

## 注意事项 {#pitfalls}

> [!WARNING]
> **输出文件夹必须是新的或空的。** docsvg 从不覆盖或删除文件：如果文件夹中有任何内容，命令会在写入之前停止，并显示 `invalid input: output directory must be empty`。

> [!WARNING]
> **每次运行只有一个输入。** 要转换多个文件，请循环处理，每个文件使用一个输出文件夹，如[转换大量文件](#batch)所示。

> [!WARNING]
> **调高安全上限不是解决办法。** `--max-input-mib`、`--max-entry-mib` 和 `--max-xml-events` 用于拦下超大或恶意的文件。对不可信的上传文件请调低它们，只有对你信任的文件才调高其中某一项。

> [!WARNING]
> **`--outline-embedded-pdf-text` 会把文本变成形状。** 页面看起来与 PDF 完全一致，但其中的文本无法再被选中。请确认字体许可允许这样做。

> [!WARNING]
> **`reverse` 不会重建 Office 文档。** 在 PowerPoint、Word 和 Excel 输出中，每一页都是一张矢量图片；原来的版式、段落和公式不会被重建。参见[把 SVG 写回其他格式](#reverse)。

## 相关页面 {#related}

- [参考：命令行](https://ryusui-hiro.github.io/document-svg/reference.html#cli): 每个选项及其默认值。
- [阅读转换报告](reports.md): `conversion.json` 和 `--json` 包含什么。
- [CI 与 GitHub Actions](ci.md): 在工作流中运行 docsvg，并预览改动的文档。
- [图像转 SVG](images.md): 用于图片和扫描件的描摹选项。
