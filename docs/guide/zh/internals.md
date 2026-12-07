# document-svg 内部结构

本页面向参与开发 document-svg 本身的人：修复读取器、添加格式或修改 SVG 写出器。

它说明一个文件如何变成 SVG、各个部分位于仓库的哪里，以及如何像 CI 那样检查一次改动。

## 开始之前 {#before}

- 仓库的克隆、Rust 1.89 或更高版本（stable），以及用于网站和示例脚本的 Python 3。
- 先阅读 [document-svg 的工作原理](concepts.md)了解基本思路；本页讲的是代码。
- 仅对于 `./scripts/check-local.sh --all`：还需要 `wasm32-unknown-unknown` 目标、Node.js，以及 maturin 和 pytest。

## 一个文件的处理路径 {#pipeline}

```text
input file
  │  SourceFormat::detect           file name first, then the contents
  ▼
reader (src/<family>/<format>.rs)   bounded parse, nothing executed or fetched
  │  sink.consume(Page)             one page at a time
  ▼
PageConsumer
  ├─ PageSink        writes page-NNNN.svg and collects a PageReport   (convert_path)
  └─ BytePageSink    hands each SvgPage to your callback              (convert_bytes, WASM)
  │  svg::write_page(&Page, writer, SvgOptions)
  ▼
page-0001.svg … + conversion.json
```

[架构](architecture.md)用图画出了同样的路径，还包括经由 `transform` 和 `reverse` 的回程。

有三个特性在各处都成立，值得保持：

- **流式处理。** 读取器每绘制好一页就立即交出。写出器把它序列化后随即释放，因此内存占用取决于最大的页面，而不是整个文档。
- **有上限。** 每次读取都有大小上限（`max_input_bytes`、`max_zip_entry_bytes`、`max_xml_events`、`max_pages` 以及各格式自己的上限）。超出上限会得到 `Error::LimitExceeded`，而不会崩溃或进行巨大的内存分配。
- **惰性。** 读取器从不运行宏或脚本、跟随链接、加载外部实体或获取 URL。无法绘制的内容会成为页面上的一条警告。

## 仓库地图 {#map}

| 路径 | 内容 |
|---|---|
| `src/convert.rs` | `ConvertOptions`、`SourceFormat::detect`、从格式到读取器的分发、`PageSink`、`convert_path`、`convert_bytes`、`read_limited_file` |
| `src/ir.rs` | 所有读取器生成的页面模型：`Page`、`Node`、`Paint`、`Stroke`、`ClipPath`、`MaskDefinition` |
| `src/svg.rs`、`src/svg/` | `write_page` 和 `SvgOptions`：把 IR 转为 SVG 文本；以及 `reverse` 使用的 SVG 读取器 |
| `src/pdf.rs`、`src/pdf/` | PDF 读取器（内容流、字体、图像、注释） |
| `src/ooxml/` | PPTX、XLSX、DOCX 以及旧版二进制 Office 读取器 |
| `src/document/` | 约 200 种较小的文档和数据格式（BPMN、TOML、Jupyter、基因组学等） |
| `src/diagram/`、`src/drawio/` | 图布局和 draw.io |
| `src/cad/` | DXF、DWG、STEP、IGES、IFC、Gerber、G-code、网格和仿真格式 |
| `src/geospatial/`、`src/chart/`、`src/table/`、`src/math/` | GIS、图表、共用的分页表格渲染器、数学 |
| `src/vectorize/` | 栅格描摹（`vectorize_tones_with_options`） |
| `src/reverse.rs` | `svg_to_document`：把 SVG 页面转为 Office、CAD、图像和代码 |
| `src/transform/` | `transform_svg`：压缩、舍入、重新着色 |
| `src/main.rs` | `docsvg` 命令行 |
| `bindings/python`、`bindings/node`、`bindings/wasm` | 很薄的绑定层。它们转换选项、报告和错误，并调用同样的 Rust 函数。 |
| `site/assets/data/formats.json` | 格式列表。`docsvg formats` 在构建时读取它，网站也用它渲染页面，因此格式有变化时请编辑它。 |
| `scripts/make_samples.py` | 生成 `samples/` 中的每个文件并转换它们 |
| `scripts/build-site.py` | 根据 `content.json`、`formats.json` 和 `docs/guide/` 构建网站 |
| `tests/` | Rust 集成测试（`*.rs`），以及针对脚本、网站和发布的 Python 检查（`test_*.py`） |

[docs/ARCHITECTURE.md](../../../docs/ARCHITECTURE.md) 按格式逐一说明每个读取器的上限以及它省略的内容。

## 页面模型 {#ir}

读取器唯一的工作就是构建 `Page` 值：

```rust
pub struct Page {
    pub number: usize,
    pub width: f64,                 // points
    pub height: f64,                // points
    pub source_format: String,
    pub title: String,
    pub description: String,
    pub embedded_source: Option<String>,  // kept for an editable round trip (draw.io)
    pub nodes: Vec<Node>,
    pub clips: Vec<ClipPath>,
    pub masks: Vec<MaskDefinition>,
    // … patterns, warnings
}

pub enum Node {
    Path  { id, d, fill_rule, fill: Paint, stroke: Stroke, transform, clip_id, meta },
    Text  { id, x, y, runs: Vec<TextRun>, anchor, transform, opacity, stroke, clip_id, meta },
    Image { id, href, x, y, width, height, transform, opacity, clip_id, meta },
    Group { id, nodes: Vec<Node>, transform, opacity, clip_id, meta },
}
```

- 坐标单位是点（1/72 英寸）。`transform` 是与 SVG 相同的六个数的仿射矩阵。
- `d` 是页面坐标系下的 SVG 路径数据。
- `Text` 在 `TextRun` 中保存真实文本，以及字体、字号、字重和颜色。PDF 文本还可以带上每个字形的 x 位置，使选中区域对齐。
- `Image.href` 是一个 data URI。读取器在嵌入图像之前会检查其大小和像素数。
- `page.warn("…")` 在页面上记录一条警告，它最终会出现在报告中。

## 添加格式 {#new-format}

大多数新格式都很小。Java `.properties` 读取器 `src/document/properties.rs` 是一个适合照着写的例子。[添加一种格式](contributing-format.md)逐行讲解了它。

1. **编写读取器。** 添加 `src/<family>/<name>.rs`，入口函数类似这样：

   ```rust
   pub(crate) fn convert(
       path: &Path,
       options: &ConvertOptions,
       sink: &mut dyn PageConsumer,
   ) -> Result<Vec<String>> {
       let bytes = read_limited_file(path, options.max_input_bytes.min(MAX_BYTES), "Example input")?;
       // parse with explicit limits, build Page values, call sink.consume(page) for each
       Ok(warnings)
   }
   ```

   文档级警告作为返回值返回；页面级警告用 `page.warn` 添加。文件不是该格式时返回 `Error::InvalidInput`，达到上限时返回 `Error::LimitExceeded`。
2. **检测它。** 添加一个 `SourceFormat` 变体，并让 `SourceFormat::detect` 识别该扩展名。如果该扩展名与其他格式共用（`.dat`、`.xml`、`.sch`），请改为检查文件内容。
3. **分发它。** 在 `convert_path` 的 `match format` 中添加分支（如果它应在浏览器中可用，也要添加到字节路径中）。
4. **登记它。** 在 `site/assets/data/formats.json` 中添加一个条目，写明扩展名、评级以及英文、日文和中文说明，并在 `docs/FORMATS.md` 中添加一行。
5. **提供示例。** 在 `scripts/make_samples.py` 中添加一个 `build_<name>` 函数，写出一个小的合成文件，让网站可以展示它。不要把别人的文件作为示例提交。
6. **测试它。** 在 `tests/` 中添加一个测试，转换一个很小的输入，并检查页数、SVG 的一部分以及警告。再添加一个测试，输入损坏或超大的文件并预期得到错误。

## 读取器的规则 {#reader-rules}

- 通过 `read_limited_file` 或有上限的读取器读取；不要对输入使用 `std::fs::read`。
- 解析 XML 时禁用 DTD；不要解析外部实体。
- 用 `max_zip_entry_bytes` 逐个打开 ZIP 部件；不要解压到磁盘。
- 限制递归深度、条目数和输出大小，并在警告中说明截掉了什么。
- 保持输出确定：SVG 中不能有哈希表的迭代顺序、时间戳或随机 ID。
- 宁可给出警告和不完整的页面，也不要让整个文档失败。只有在没有任何有用内容可绘制时才失败。

## 检查改动 {#checks}

CI 中运行同样的检查（`.github/workflows/publication-check.yml`）。推送之前请先运行它们：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`./scripts/check-local.sh` 运行上述检查以及网站、示例和发布检查。`./scripts/check-local.sh --all` 还会构建并测试 WebAssembly 以及 Node.js 和 Python 绑定。它需要 `wasm32-unknown-unknown`、在 `bindings/node` 中执行过 `npm ci`，以及装有 maturin 和 pytest 的 `bindings/python/.venv`。

开发时想快速查看某个读取器的输出：

```bash
cargo run --bin docsvg -- samples/source/sample.bpmn --output /tmp/out
cargo run --bin docsvg -- reverse /tmp/out/page-0001.svg --output /tmp/page.png
```

如果你改变了某个示例的外观，请重新生成示例和网站，然后两者都看一遍：

```bash
cargo build --release
python3 scripts/make_samples.py
python3 scripts/build-site.py
python3 -m http.server 4173 --directory site
```

## 绑定 {#bindings}

绑定中不包含任何解析逻辑。修改选项或报告通常需要改四处：Rust 中的 `ConvertOptions`；`bindings/python/src/lib.rs` 和 `bindings/node/src/lib.rs` 中的选项映射；`bindings/node/index.d.ts` 中的 Node.js 类型定义和 `bindings/python/python/document_svg/__init__.py` 中的 Python 封装；以及[开发者参考](https://ryusui-hiro.github.io/document-svg/reference.html)，它由 `scripts/build-site.py` 根据 `content.json` 生成。

在本地构建并测试它们：

```bash
cd bindings/node && npm ci && npm run build && npm test
cd bindings/python && python3 -m venv .venv && VIRTUAL_ENV=$PWD/.venv .venv/bin/maturin develop && .venv/bin/python -m pytest tests
```

## 发布 {#releases}

发布版本由 `.github/workflows/build-release.yml` 为八个目标平台构建，并由 `publish-*.yml` 工作流发布到 GitHub Releases、npm、PyPI 和 crates.io。[docs/PUBLISHING.md](../../../docs/PUBLISHING.md) 列出了具体步骤以及在各个注册表上需要检查的内容。每次发布都会在 `CHANGELOG.md` 中添加一条记录，说明对用户而言有哪些变化；凡是测量过的改动，都附上数字。

## 注意事项 {#pitfalls}

> [!WARNING]
> **`cargo package` 会留下过时的构建。** 执行它之后，在下一次 `cargo test` 之前请删除 `target/package` 并运行 `cargo clean -p document-svg`，否则测试会针对过时的构建运行。

> [!WARNING]
> **Python 测试需要先构建模块。** 在 pytest 之前运行 `maturin develop`。`No module named 'document_svg'` 表示模块尚未构建，而不是绑定有问题。

> [!WARNING]
> **读取输入时一定要有上限。** 使用 `read_limited_file` 或有上限的读取器，绝不要使用 `std::fs::read`。参见[读取器的规则](#reader-rules)。

> [!WARNING]
> **保持输出确定。** SVG 中不能有哈希表的迭代顺序、时间戳或随机 ID，否则页面就难以进行差异比较。

> [!WARNING]
> **不要把别人的文件作为示例提交。** 请改为在 `scripts/make_samples.py` 中写出一个小的合成文件。

## 相关页面 {#related}

- [架构](architecture.md): 用图展示处理流程和回程。
- [添加一种格式](contributing-format.md): 一步步讲解一个真实的读取器，以及它执行的上限。
- [document-svg 的工作原理](concepts.md): 处理流程背后的思路。
- [参考](https://ryusui-hiro.github.io/document-svg/reference.html): 绑定所公开的公共 API。
- [架构说明](../../../docs/ARCHITECTURE.md): 更深入地介绍仓库的设计。
- [发布](../../../docs/PUBLISHING.md): 一个版本如何发布到每个注册表。
