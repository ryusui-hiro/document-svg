# 架构

两张图说明一个文件在转为 SVG 再转回去的过程中经过哪些步骤，以及每一步由仓库的哪个部分处理。

## 开始之前 {#before}

- 先阅读 [document-svg 内部结构](internals.md)，了解仓库地图和各项检查；本页是与之配套的图。
- 仓库的克隆和 Rust，用于通过 `cargo run --bin docsvg --` 运行下面的命令。
- 只有在重新绘制这些图时才需要发布构建（`cargo build --release`）。

## 一个文件，从头到尾 {#trace}

下面四条命令让示例 `.properties` 文件经过本页的每一个方框。请在仓库根目录运行：

```bash
cargo run --bin docsvg -- samples/source/sample.properties --output out/properties
cargo run --bin docsvg -- transform out/properties/page-0001.svg --output out/small.svg --minify --precision 2
cargo run --bin docsvg -- reverse out/properties --output out/properties.pptx
cargo run --bin docsvg -- samples/source/sample.drawio --output out/drawio --embed-drawio-source
```

第一条写出 `page-0001.svg` 和 `conversion.json`，并给出一条关于重复键的警告。第二条把页面变小一些。第三条把它作为图片放进一张幻灯片。第四条在每个页面中保留图表自身的源数据，因此 `reverse out/drawio --output out/sample.drawio` 会还原出可编辑的形状。

> [!NOTE]
> docsvg 不会写入已有文件的文件夹。再次运行这些命令前，请先删除 `out/`。

## 从文件到 SVG 页面 {#forward}

![正向处理流程：识别输入文件的格式，由一个读取器在明确的上限下读入页面 IR，然后写出为 SVG 文件，或在内存中交给调用方](../../../site/assets/diagrams/pipeline.zh.svg)

| 步骤 | 位置 | 保证什么 |
|---|---|---|
| 识别格式 | `src/convert.rs` 中的 `SourceFormat::detect` | 先由文件名决定。共用的扩展名（`.xml`、`.dat`、`.sch`）根据开头字节区分。 |
| 读取器 | `src/<family>/<format>.rs` | 每种格式一个读取器。它在上限下读取，从不运行或获取任何内容，并把无法绘制的内容变成一条警告。 |
| 页面 IR | `src/ir.rs` | 以点为单位的 `Page` 和 `Node` 值。所有读取器都生成同一模型，因此写出器不需要了解任何格式。 |
| 接收端 | `src/convert.rs` 中的 `PageConsumer` | `PageSink` 在每页到达时写出它；`BytePageSink` 把它交给你的回调。页面写出后即被释放。 |
| 写出器 | `src/svg.rs` 中的 `svg::write_page` | 唯一生成 SVG 文本的地方。相同的页面和选项得到相同的字节。 |

> [!IMPORTANT]
> 读取器**一次交出一页**。内存占用取决于最大的页面，而不是整个文档，因此 `conversion.json` 会报告 `largest_page_ir_bytes`。

## 逐步走读代码 {#steps}

下面按顺序说明 `src/convert.rs` 中的 `convert_path` 如何处理一个文件。命令行以及 Python 和 Node.js 的 `convert` 函数最终都会到达这里。

1. **检查输出文件夹。** 它必须尚不存在或为空；否则调用会在读取任何内容之前以 `invalid input: output directory must be empty` 失败。
2. **打开暂存文件夹。** 页面写入输出位置旁边一个隐藏的 `.docsvg-…` 文件夹，因此转换失败时不会留下写了一半的页面。
3. **检查输入。** 它必须是不超过 `max_input_bytes` 的普通文件，并且 `jobs` 至少为 1。
4. **识别格式**，使用 `SourceFormat::detect`：先看文件名，共用的扩展名再看开头字节。
5. **运行读取器。** `convert_path_into` 中的 `match format` 调用某个读取器的 `convert(input, options, &mut sink)`，它一次交出一页，并返回文档的警告。
6. **写出每一页**，在它到达时写出。`PageSink::consume` 检查 `max_pages`，用 `write_page` 写出 `page-NNNN.svg`（或 `.svgz`），把该页记入报告，然后释放它。
7. **写出报告。** `conversion.json` 记录格式、耗时、每一页以及警告。
8. **发布。** 暂存文件夹通过一次重命名成为输出文件夹。如果输出文件夹已存在且为空，则先移入页面，最后移入 `conversion.json`，因此它出现就表示转换已完成。

> [!TIP]
> 如果有其他进程监视输出文件夹，请等待 `conversion.json`，而不是第一页：它是最后写出的。

## 整理 SVG 与写回 {#after}

![转换之后：transform 让 SVG 变小或重新着色；reverse 读取 SVG 页面，写出 Office 和 PDF 文件（每页作为一张图片）、draw.io（嵌入了源数据时为可编辑的形状），或 CAD、3D、图像和代码文件](../../../site/assets/diagrams/after.zh.svg)

- **`transform`**（`transform_svg`，`src/transform/`）读取 SVG，写出 SVG 或 SVGZ。它从不接触原始文件。
- **`reverse`**（`svg_to_document`，`src/reverse.rs`）读取 SVG 页面，并把它们打包为另一种格式。Office 文件和 PDF 中每页都是一张矢量图片，因此幻灯片或文档不会恢复原来的文本框和表格。
- **draw.io** 是唯一能往返转换的格式。使用 `--embed-drawio-source` 时，每个页面都带有它来源的图表，`reverse` 会把它恢复为形状。不使用时，页面会成为图表中的一张图片。
- **CAD、3D、图像和代码** 根据目标格式，得到页面的几何图形、像素，或一个绘制它的组件。

> [!NOTE]
> `reverse` 会在警告中说明发生的是哪一种情况，例如 "original document semantics are not reconstructed"。请如实转告，不要暗示得到的是可编辑的文档。

## 这些图是如何绘制的 {#diagrams}

这些图是由 docsvg 自己转换的 draw.io 文件。`scripts/make-diagrams.py` 保存布局以及英文、日文和中文的标签，写出 `docs/diagrams/*.drawio`，并把每个文件转换到 `site/assets/diagrams/` 中：

```bash
cargo build --release
python3 scripts/make-diagrams.py
python3 scripts/make-diagrams.py --check
```

`site/assets/diagrams/manifest.json` 记录 docsvg 的版本，以及每个源文件和 SVG 的 SHA-256。`--check` 不需要 docsvg；当某个源文件与脚本不再一致，或某个 SVG 与其源文件不再一致时，它就会失败。`tests/test_site.py` 会运行它。网站构建只链接这些 SVG，因此在每台机器上结果都相同。

## 注意事项 {#pitfalls}

> [!WARNING]
> **不要手动编辑图的 SVG。** 请在 `scripts/make-diagrams.py` 中修改布局并重新运行；SVG 与其源文件不一致时，`--check` 会失败。

> [!WARNING]
> **读取器构建的是页面，而不是 SVG。** 在读取器中直接写 SVG 文本，会绕过写出器的转义、数字格式化和确定性输出。

> [!WARNING]
> **往返转换需要 SVG 中带有源数据。** 如果转换时没有使用 `--embed-drawio-source`，`reverse` 只能把每页作为一张图片放入。

## 相关页面 {#related}

- [document-svg 内部结构](internals.md): 仓库地图、页面模型以及 CI 运行的检查。
- [模块地图](modules.md): 这些方框背后 `src/` 的每一个条目。
- [添加一种格式](contributing-format.md): 逐步讲解一个真实的读取器，以及每个读取器都要执行的上限。
- [document-svg 的工作原理](concepts.md): 从用户角度看同样的处理流程。
- [阅读转换报告](reports.md): `conversion.json` 中的内容，逐个字段说明。
