# Rust

`document-svg` crate 就是转换器本身，用于在 Rust 程序内部进行转换，而不启动子进程。

命令、Python 包和 npm 包都是它之上的一层薄封装。完整的 API 文档位于 [docs.rs](https://docs.rs/document-svg)。

## 开始之前 {#before}

- Rust 1.89 或更高版本（stable）。
- 在 `Cargo.toml` 中加入该 crate：

```bash
cargo add document-svg
```

> [!IMPORTANT]
> 公开 API 包括 crate 根（下面的函数、它们的选项和报告类型，以及 `Error`），以及 `ir`、`svg`、`svgz` 和 `vectorize` 模块。其他模块包含各格式的读取器，可能在不同版本之间变化。

## 把文件转换到文件夹 {#convert-path}

```rust
use document_svg::{convert_path, ConvertOptions};

fn main() -> document_svg::Result<()> {
    let options = ConvertOptions {
        jobs: 4,
        max_pages: 200,
        ..ConvertOptions::default()
    };
    let report = convert_path("report.pdf", "out/report", &options)?;

    println!("{}: {} pages", report.source_format, report.page_count);
    for page in &report.pages {
        if !page.warnings.is_empty() {
            println!("page {}: {:?}", page.number, page.warnings);
        }
    }
    Ok(())
}
```

`convert_path` 把 `page-NNNN.svg` 和 `conversion.json` 写入一个新的或空的文件夹，并以 `ConversionReport` 返回同样的报告，该类型实现了 `serde::Serialize`。

## 从内存转换 {#convert-bytes}

`convert_bytes` 读取已在内存中的文档，每绘制完一页就交给你。整个过程不接触磁盘，适合服务器和 WebAssembly：

```rust
use document_svg::{convert_bytes, ByteConvertLimits, ConvertOptions};

fn pages_of(name: &str, bytes: &[u8]) -> document_svg::Result<Vec<String>> {
    let options = ConvertOptions {
        max_input_bytes: 20 * 1024 * 1024,
        max_pages: 50,
        ..ConvertOptions::default()
    };
    let mut pages = Vec::new();
    let report = convert_bytes(name, bytes, &options, ByteConvertLimits::default(), |page| {
        pages.push(page.svg);
        Ok(())
    })?;
    eprintln!("{} pages, {} warnings", report.page_count, report.warnings.len());
    Ok(pages)
}
```

- `name` 只用于根据扩展名选择格式，与使用路径时相同。
- 回调接收一个 `SvgPage`，包含 `number`、`svg`、`width_points`、`height_points` 和 `warnings`。在回调中返回错误即可提前停止转换。
- `ByteConvertLimits` 限制保存在内存中的 SVG：`max_page_svg_bytes`（64 MiB）、`max_total_svg_bytes`（256 MiB），以及为搜索提取的文本。

## ConvertOptions {#options}

| 字段 | 默认值 | 作用 |
|---|---|---|
| `jobs` | `1` | 同时转换的 PDF 页数。 |
| `max_input_bytes` | 512 MiB | 最大输入大小。 |
| `max_zip_entry_bytes` | 128 MiB | PDF 或基于 ZIP 的文件中单个部件解压后的最大大小。 |
| `max_pages` | `10_000` | 最多的页面、幻灯片或工作表数。 |
| `max_xml_events` | `5_000_000` | 每个部件最多的 XML 解析步数。 |
| `include_metadata` | `true` | 在每个 SVG 中写入来源元数据。 |
| `precision` | `5` | 坐标的小数位数。 |
| `outline_embedded_pdf_text` | `false` | 把 PDF 和 Word 文件的嵌入字体绘制为轮廓。 |
| `embed_drawio_source` | `false` | 在每个 SVG 中保留 draw.io 源数据。 |
| `raster_tones` | `8` | 描摹图像时的灰度级数。 |
| `raster_fidelity` | `RasterFidelity::Standard` | `RasterFidelity::High` 描摹得更贴近。 |
| `svgz` | `false` | 仅限 `convert_path`：gzip 压缩的页面。 |
| `stencil_paths` | 空 | draw.io 形状库。 |

> [!TIP]
> 请始终以 `..` 从 `ConvertOptions::default()` 开始，这样以后版本中新增的字段会保持其默认值。

## 把 SVG 写回其他格式 {#reverse}

```rust
use document_svg::{svg_to_document, ReverseOptions};

let report = svg_to_document("out/report", "report-review.pptx", &ReverseOptions::default())?;
println!("{} pages as {}", report.page_count, report.output_format);
```

与 `docsvg reverse` 一样，输出扩展名决定格式。设置 `editable` 可把 PPTX、DOCX、XLSX 或 draw.io 输出重建为可编辑对象（[涵盖范围](cli.md#reverse-editable)）：

```rust
use document_svg::{svg_to_document, ReverseOptions};

let options = ReverseOptions { editable: true, ..ReverseOptions::default() };
let report = svg_to_document("out/report", "report-editable.docx", &options)?;
if let Some(summary) = &report.editable {
    println!("{} paragraphs, {} kept as pictures", summary.paragraphs, summary.element_pictures);
}
```

与 `ConvertOptions` 一样，用 `..ReverseOptions::default()` 构造 `ReverseOptions`，以后新增的字段就会保持默认值。

## 整理 SVG {#transform}

```rust
use document_svg::{transform_svg, TransformOptions};

let svg = std::fs::read("out/report/page-0001.svg")?;
let options = TransformOptions { minify: true, precision: Some(2), ..TransformOptions::default() };
let small: Vec<u8> = transform_svg(&svg, &options)?;
```

## SVGZ {#svgz}

```rust
use document_svg::svgz;

let packed = svgz::compress(&svg)?;                         // gzip, deterministic output
let unpacked = svgz::decompress(&packed, 64 * 1024 * 1024)?; // bounded expansion
assert_eq!(unpacked, svg);
```

## 描摹已有的灰度像素 {#vectorize}

如果你的程序已经持有一张图像（来自相机、渲染器或模型），可以直接描摹，无需先写出 PNG：

```rust
use document_svg::svg::{write_page, SvgOptions};
use document_svg::vectorize::{vectorize_tones_with_options, ToneTraceOptions};

fn trace(width: usize, height: usize, gray: &[u8]) -> document_svg::Result<String> {
    let mut options = ToneTraceOptions::new(4);   // four gray levels
    options.measure_accuracy = true;
    let trace = vectorize_tones_with_options(width, height, gray, &options)?;
    if let Some(accuracy) = &trace.accuracy {
        eprintln!("pixels in the wrong band: {:.2}%", accuracy.mismatch * 100.0);
    }
    let mut svg = Vec::new();
    write_page(&trace.page, &mut svg, SvgOptions::default())?;
    Ok(String::from_utf8(svg).expect("SVG is UTF-8"))
}
```

`gray` 中每个像素占一个字节，按行排列（0 为黑色）。[图像转 SVG](images.md#tiles) 说明了阈值和分块。

## 错误 {#errors}

每个函数都返回 `document_svg::Result<T>`。`Error` 的各个变体告诉你下一步该做什么：

| 变体 | 含义 |
|---|---|
| `InvalidInput` | 输入或参数无效，例如输出文件夹非空。 |
| `Unsupported` | 无法识别该格式，或不支持某项功能。 |
| `LimitExceeded` | 达到了某个安全上限。 |
| `Io`、`Pdf`、`Xml`、`Zip`、`Json` | 在对应层读取或解析失败。 |

```rust
match convert_path(input, output, &options) {
    Ok(report) => println!("{} pages", report.page_count),
    Err(document_svg::Error::LimitExceeded(why)) => eprintln!("too large: {why}"),
    Err(document_svg::Error::Unsupported(why)) => eprintln!("not supported: {why}"),
    Err(error) => return Err(error.into()),
}
```

## 为 WebAssembly 构建 {#wasm}

`convert_bytes` 可以编译到 `wasm32-unknown-unknown`；仓库中位于 `bindings/wasm` 的浏览器查看器就是这样构建的。在该环境下，PDF 页面并行（`jobs`）不起作用。

## 注意事项 {#pitfalls}

> [!WARNING]
> **只使用公开 API。** 除 crate 根、`ir`、`svg`、`svgz` 和 `vectorize` 之外的模块，可能在任何版本中变化。

> [!WARNING]
> **`cargo add` 不会安装命令。** `docsvg` 程序由 `cargo install document-svg --locked` 构建；添加 crate 只会添加库。

> [!WARNING]
> **输出文件夹必须是新的或空的。** 对于已有文件的文件夹，`convert_path` 会在写入任何内容之前返回 `Error::InvalidInput`。

> [!WARNING]
> **`jobs` 在 WebAssembly 中不起作用。** PDF 页面并行在 `wasm32-unknown-unknown` 上没有效果。参见[为 WebAssembly 构建](#wasm)。

## 相关页面 {#related}

- [docs.rs](https://docs.rs/document-svg): 完整的 API 文档。
- [参考：Rust](https://ryusui-hiro.github.io/document-svg/reference.html#rust): 在一页中列出函数、选项和错误。
- [图像转 SVG](images.md): 描摹器的阈值、分块和准确度测量。
- [document-svg 内部结构](internals.md): 页面模型，以及如何编写读取器。
