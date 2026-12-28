# 添加一种格式

本页跟随一个真实的读取器，即 Java `.properties` 文件的读取器，从它读取的第一个字节一直讲到保证它持续可用的测试；添加新格式时可以照着它的结构写。

## 开始之前 {#before}

- 先阅读 [document-svg 内部结构](internals.md)和[架构](architecture.md)，了解仓库地图以及读取器所处的位置。
- 一个你自己编写的、新格式的小文件。它会成为示例和测试数据，因此不能是别人的文件。
- 开始之前，`cargo test --workspace --locked` 在你的克隆上能够通过。

## 入口函数 {#entry}

每个读取器都有一个具有如下签名的函数。下面是 `.properties` 读取器的完整入口函数：

```rust src/document/properties.rs
pub(crate) fn convert(
    path: &Path,
    options: &ConvertOptions,
    sink: &mut dyn PageConsumer,
) -> Result<Vec<String>> {
    let bytes = read_limited_file(
        path,
        options.max_input_bytes.min(MAX_PROPERTIES_BYTES),
        "Java properties input",
    )?;
    let (rows, warnings) = parse_properties(&bytes)?;
    if options.max_pages == 0 {
        return Err(Error::LimitExceeded(
            "Java properties conversion requires at least one page; max_pages is zero".into(),
        ));
    }
    let blocks = rows_to_blocks(&rows)?;
    let mut page_sink = PropertiesPageSink {
        inner: sink,
        warnings: &warnings,
    };
    render_blocks_to_pages(&blocks, &mut page_sink, options)?;
    Ok(warnings)
}
```

从上往下读；大多数读取器都有同样的四个步骤：

1. **在上限下读取。** 上限取调用方的 `max_input_bytes` 和该格式自己的上限中较小的一个。
2. **解析为普通数据。** `parse_properties` 返回行和警告，从不接触 SVG。
3. **检查页数预算**，然后才开始绘制。
4. **把页面交给接收端。** 这个读取器复用了共用的表格渲染器 `render_blocks_to_pages`。绘图类格式则自己构建 `Page` 值，并对每页调用 `sink.consume(page)`。

## 需要改动的五处 {#checklist}

1. **读取器**，即 `src/<family>/<name>.rs`，其中包含上面的 `convert` 函数。在所属类别的 `mod.rs` 中声明它，就像 `src/document/mod.rs` 中的 `pub mod properties;` 那样。
2. **检测与分发。** 添加一个 `SourceFormat` 变体，再在 `src/convert.rs` 中所属类别的表里加一条 `FormatSpec`。这一条写明格式名、选中它的扩展名和要调用的转换函数，`SourceFormat::detect` 和分发都从这里找到它：

   ```rust src/convert.rs
   const SETTINGS_AND_TABLE_FORMATS: &[FormatSpec] = &[
   // …
   FormatSpec {
       format: SourceFormat::Properties,
       name: "JAVA PROPERTIES",
   // …
       extensions: &["properties"],
       convert: crate::document::properties::convert,
   },
   ```

3. **格式列表。** 在 `site/assets/data/formats.json` 中添加一个条目，写明扩展名、评级（`A`、`B`、`C` 或 `D`）、`reverse`，以及用英文、日文和中文说明上限的注释。`docsvg formats` 和[格式页面](https://ryusui-hiro.github.io/document-svg/formats.html)都由它生成。
4. **示例。** 在 `scripts/make_samples.py` 中添加一个写出小型合成文件的 `build_<name>` 函数，并登记到其中的表里：

   ```python scripts/make_samples.py
   "sample.properties": build_properties,
   ```

5. **测试**，放在 `tests/` 中，见[测试它](#test)。

## 每个读取器都要执行的上限 {#limits}

每个上限都以 `Error::LimitExceeded` 结束，而不是崩溃、死循环或巨大的内存分配。下面这些是读取器不能省略的。

### 输入大小 {#input-size}

`read_limited_file` 最多只比上限多读一个字节，因此即使文件很大，开销也不会超过上限：

```rust src/convert.rs
pub(crate) fn read_limited_file(path: &Path, max_bytes: u64, context: &str) -> Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    Read::take(&mut file, max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::LimitExceeded(format!(
            "{context} exceeds maximum bytes ({max_bytes})"
        )));
    }
    Ok(bytes)
}
```

> [!IMPORTANT]
> 绝不要对输入调用 `std::fs::read`。请使用 `read_limited_file`，或 `ZipPackage` 之类有上限的读取器，上限取调用方选项和该格式上限中较小的一个。

### 文件内部的数量 {#counts}

一个很小的文件仍然可能描述一百万行。在读取器开头为每一种数量定义一个具名的上限：

```rust src/document/properties.rs
const MAX_PROPERTIES_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PROPERTIES_LINES: usize = 100_000;
const MAX_PROPERTIES_LINE_BYTES: usize = 1024 * 1024;
const MAX_PROPERTIES_LOGICAL_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_ROWS: usize = 200_000;
const MAX_PROPERTIES_SCALAR_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROPERTIES_PATH_BYTES: usize = 4 * 1024;
const MAX_PROPERTIES_RENDERED_BYTES: usize = 32 * 1024 * 1024;
```

并在循环中、在它所限制的工作之前检查它：

```rust src/document/properties.rs
physical_lines = physical_lines.saturating_add(1);
if physical_lines > MAX_PROPERTIES_LINES {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_LINES} physical lines"
    )));
}
```

### XML {#xml}

XML 格式通过 `parse_xml_tree` 解析，并对事件数、节点数、深度和文本设置明确的上限：

```rust src/document/opml.rs
let root = parse_xml_tree(
    &bytes,
    &XmlLimits {
        max_events: options.max_xml_events.min(MAX_OPML_XML_EVENTS),
        max_nodes: MAX_OPML_XML_NODES,
        max_depth: MAX_OPML_XML_DEPTH,
        max_text_bytes: MAX_OPML_TEXT_BYTES,
    },
    "OPML",
)?;
```

它直接拒绝文档类型声明，因此任何实体都不会被展开或获取：

```rust src/geospatial/xml_tree.rs
Event::DocType(_) => {
    return Err(Error::InvalidInput(format!(
        "{context} document type declarations are not supported"
    )));
}
```

> [!IMPORTANT]
> 防止深度嵌套的文件导致栈溢出的是 `max_depth`。如果读取器自己递归遍历树，它也需要自己的深度上限。

### ZIP 包 {#zip}

用调用方的单个条目上限打开包，并逐个读取部件；绝不要解压到磁盘：

```rust src/document/epub.rs
let mut archive = ZipPackage::open(path, options.max_zip_entry_bytes)
    .map_err(|error| Error::InvalidInput(format!("failed to open EPUB archive: {error}")))?;
```

### 汇总 {#limit-table}

| 上限 | 来源 | 达到时 |
|---|---|---|
| 输入字节数 | `options.max_input_bytes`，并受格式上限约束 | 解析之前返回 `Error::LimitExceeded` |
| 每个 ZIP 条目的字节数 | `options.max_zip_entry_bytes` | 该部件返回 `Error::LimitExceeded` |
| XML 事件数 | `options.max_xml_events`，并受格式上限约束 | 解析过程中返回 `Error::LimitExceeded` |
| 页数 | `options.max_pages` | 文档需要更多页时返回 `Error::LimitExceeded` |
| 行数、文本行数、深度、文本长度 | 读取器中的 `MAX_*` 常量 | 返回指明该上限的 `Error::LimitExceeded` |

## 错误与警告 {#errors}

根据出错的原因选择错误类型，因为消息前缀会告诉调用方该怎么做：

| 变体 | 消息开头 | 使用场合 |
|---|---|---|
| `Error::InvalidInput` | `invalid input:` | 文件不是该格式，或已损坏。 |
| `Error::Unsupported` | `unsupported input:` | 文件有效，但使用了读取器不支持的版本或功能。 |
| `Error::LimitExceeded` | `safety limit exceeded:` | 达到了上面的某个上限。 |

```rust src/document/opml.rs
if root.name != "opml" {
    return Err(Error::InvalidInput("OPML XML root must be opml".into()));
}
let version = root.attribute("version").unwrap_or_default();
if version != "1.0" && version != "2.0" {
    return Err(Error::Unsupported(format!(
        "OPML version '{version}' is unsupported; expected 1.0 or 2.0"
    )));
}
```

读取器读到但没有绘制的内容都是警告，而不是错误。`.properties` 读取器包装了接收端，使每一页都带上文档的警告和格式名称：

```rust src/document/properties.rs
impl PageConsumer for PropertiesPageSink<'_> {
    fn consume(&mut self, mut page: crate::ir::Page) -> Result<()> {
        page.source_format = "properties".into();
        if page.title.is_empty() {
            page.title = "Java properties".into();
        }
        for warning in self.warnings {
            page.warn(warning.clone());
        }
        self.inner.consume(page)
    }
}
```

`page.warn` 会去掉重复项，因此即使每一行都发出同一条警告，它在 `conversion.json` 中也只出现一次。

## 确定的输出 {#determinism}

相同的输入必须得到相同的字节。用 `HashMap` 查找没有问题，但输出的顺序必须来自文件。这个读取器用一个 `HashMap` 保存位置，用一个 `Vec` 保存行：

```rust src/document/properties.rs
if rows.len() >= MAX_PROPERTIES_ROWS {
    return Err(Error::LimitExceeded(format!(
        "Java properties input exceeds {MAX_PROPERTIES_ROWS} distinct keys"
    )));
}
key_positions.insert(key.clone(), rows.len());
rows.push(PropertyRow { key, value });
```

> [!TIP]
> 把示例转换两次，分别输出到两个文件夹，然后对它们运行 `diff -r`。任何差异都是缺陷。

## 测试它 {#test}

至少添加两个测试：一个转换示例并检查输出，另一个输入损坏或超大的文件并预期得到正确的错误。`.properties` 的测试检查报告、文本，以及页面上确实画出了内容：

```rust tests/visual_verification.rs
let report = convert_path(&input, &output, &ConvertOptions::default())?;
assert_eq!(report.source_format, SourceFormat::Properties);
assert_eq!(report.page_count, 1);
assert!(
    report
        .warnings
        .iter()
        .any(|warning| warning.contains("duplicate"))
);
let svg = fs::read(output.join("page-0001.svg"))?;
let text = std::str::from_utf8(&svg)?;
assert!(text.contains("Café"));
```

开发时先运行这一个测试，然后运行 CI 运行的全部检查：

```bash
cargo test --locked --test visual_verification java_properties
./scripts/check-local.sh
```

## 放在仓库之外的格式 {#external}

不能放进本仓库的读取器（公司内部的格式，或许可证不合适的格式）可以从另一个 crate 注册。这是 cargo feature `format-plugins`。它是**不稳定的**：不在默认 feature 中，在稳定之前也不受 semver 约束，次版本发布可能会改动它。

```toml
[dependencies]
document-svg = { version = "2", features = ["format-plugins"] }
```

```rust
use document_svg::ir::Page;
use document_svg::plugin::{BoundedInput, Converter, ExternalFormat, PageOutput};
use document_svg::{ConvertOptions, Result};

fn read_plan(
    input: &mut BoundedInput<'_>,
    _options: &ConvertOptions,
    pages: &mut dyn PageOutput,
) -> Result<Vec<String>> {
    let bytes = input.read_all()?; // Error::LimitExceeded past max_input_bytes
    let mut page = Page::new(1, 320.0, 180.0, "ACME PLAN");
    page.title = format!("{} bytes", bytes.len());
    pages.push_page(page)?; // Error::LimitExceeded past max_pages
    Ok(Vec::new()) // warnings about the document as a whole
}

fn main() -> Result<()> {
    let converter = Converter::builder()
        .format(ExternalFormat::new("acme-plan", "ACME PLAN", ["aplan"], read_plan)?)?
        .build();
    let report = converter.convert_path("site.aplan", "out", &ConvertOptions::default())?;
    println!("{}", report.source_format); // acme-plan
    Ok(())
}
```

`Converter::convert_path` 就是带有你所注册格式的 `convert_path`：它写出同样的页面和同样的 `conversion.json`，其中 `source_format` 是你的格式的 ID。没有注册任何格式的 `Converter` 与 `convert_path` 的行为完全相同。`examples/external_format.rs` 是一个可以照抄的完整读取器。

与仓库内的读取器不同的地方：

- **拿到的是字节，不是路径。** `BoundedInput::read_all` 和 `BoundedInput::reader` 会以 `Error::LimitExceeded` 拒绝超过 `max_input_bytes` 的文件。
- **页面交给 `PageOutput`。** 它按到达顺序编号，并以 `Error::LimitExceeded` 拒绝超过 `max_pages` 的页面。
- **[每个读取器都要执行的上限](#limits)中的其余部分由你自己执行。** 本 crate 无法限制你的读取器内部的循环和内存分配。
- **读取器中的 panic 会变成错误**，而不会让调用方崩溃（`panic = "abort"` 的构建除外）。

识别不能被抢占。先运行内置的文件名、结尾和扩展名检查；只有它们都没有决定时，才查找已注册的扩展名；之后才是内置的内容识别。注册内置格式使用的扩展名（描述符、文件名结尾、按内容决定的规则，或 `.xml`、`.json` 这样的手写检查）是错误，两个外部格式注册同一个扩展名也是错误。对于没有扩展名的文件，或扩展名属于内置格式的文件，请直接指定格式：`converter.convert_as("acme-plan", input, output, &options)`。

想让 `docsvg` 的用户不写 Rust 也能添加格式，可以把它打包成带清单和命令的文件夹：参见[格式插件](format-plugins.md)。

外部格式只按扩展名选择，不列入 `formats.json`，在浏览器构建和 `convert_bytes` 中不可用。

## 注意事项 {#pitfalls}

> [!WARNING]
> **没有上限的读取。** `std::fs::read`、不带 `take` 的 `read_to_end`，或随文件自身声明的数量增长的 `Vec`，都会让一个小文件占用无限的内存。参见[每个读取器都要执行的上限](#limits)。

> [!WARNING]
> **做完工作才计数。** 在加入一行或进入子节点之前检查上限。计数器使用 `saturating_add`，这样溢出也不会绕过检查。

> [!WARNING]
> **跟随文件指向的内容。** 绝不要解析外部实体、打开链接的文件或获取 URL。把链接显示为文本，并在警告中说明哪些内容没有加载。

> [!WARNING]
> **输出顺序来自哈希表。** 遍历 `HashMap` 或 `HashSet` 会让 SVG 每次运行都不同。按文件顺序保存在 `Vec` 中，如[确定的输出](#determinism)所示。

> [!WARNING]
> **格式不在 `formats.json` 中。** `docsvg formats` 在编译时读入它，网站和 `tests/test_site.py` 也读取它；不在其中的读取器，没有人能找到。

## 相关页面 {#related}

- [document-svg 内部结构](internals.md): 页面模型、读取器的规则以及 CI 运行的检查。
- [架构](architecture.md): 读取器位于格式识别和 SVG 写出器之间的什么位置。
- [模块地图](modules.md): 新读取器应放在哪个文件夹中。
- [支持的格式](https://ryusui-hiro.github.io/document-svg/formats.html): 每种格式及其评级、上限，以及能否用 reverse 写回。
- [架构说明](../../../docs/ARCHITECTURE.md): 按格式逐一说明每个读取器的上限以及它省略的内容。
