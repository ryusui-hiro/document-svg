# 阅读转换报告

每次转换都会返回一份报告，告诉你的程序共有多少页、每页有多大，以及哪些内容无法精确再现。

本页介绍报告的字段，并说明如何根据它们采取行动。

## 开始之前 {#before}

- 一次可供查看的转换，来自任意一篇[指南](cli.md)。示例使用仓库检出目录中的示例工作簿。

## 示例 {#example}

这条命令转换示例工作簿，它含 3 个工作表、打印为 5 页：

```bash
docsvg samples/source/sample.xlsx --output out/workbook
```

`out/workbook/conversion.json` 中的报告与下面这份类似。下面这份是 `scripts/make_samples.py` 写入 `samples/svg/xlsx/` 的报告，已删减：

```json
{
  "converter": "document-svg",
  "version": "2.1.0",
  "source": "samples/source/sample.xlsx",
  "source_format": "xlsx",
  "output_directory": "samples/svg/xlsx",
  "elapsed_ms": 41,
  "input_bytes": 14426,
  "page_count": 5,
  "largest_page_ir_bytes": 801924,
  "pages": [
    {
      "number": 1,
      "svg": "page-0001.svg",
      "width_points": 841.89,
      "height_points": 595.28,
      "node_count": 1,
      "warning_count": 0,
      "warnings": [],
      "estimated_ir_bytes": 154739
    }
  ],
  "warnings": []
}
```

## 报告从哪里来 {#where}

| 接口 | 报告 |
|---|---|
| 命令行 | 输出文件夹中的 `conversion.json`，或使用 `--json` 时的标准输出 |
| Python | `convert()` 和 `preview()` 返回的 `dict` |
| Node.js | `convert()` 和 `preview()` 解析得到的对象 |
| Rust | `convert_path` 返回的 `ConversionReport`，`convert_bytes` 返回的 `ByteConversionReport` |

各处的字段都相同。Python 直接使用下面的名称；Node.js 使用驼峰命名（`pageCount`、`widthPoints`）。

## 文档字段 {#document}

| 字段 | 含义 |
|---|---|
| `converter`、`version` | 前者总是 `document-svg`，后者是写出报告的版本。把它与缓存的页面一起保存，就知道何时需要重新转换。 |
| `source` | 传入的输入路径。 |
| `source_format` | 检测到的格式，例如 `pdf`、`xlsx`、`bpmn`。检测时既看文件名也看文件内容，因此改过名的文件仍能被正确读取。 |
| `output_directory` | 页面写入的位置（`preview()` 中没有）。 |
| `elapsed_ms` | 转换所用的时间。可用于超时设置和仪表板。 |
| `input_bytes` | 输入的大小。 |
| `page_count` | 写出的页数。 |
| `largest_page_ir_bytes` | 最大的页面在绘制时估计占用的内存。可据此确定 worker 的规格。 |
| `warnings` | 适用于整个文档的说明。 |
| `needs_review` | 仅限 Python 和 Node.js 的 `preview()`：文档或任一页面有警告时为 `true`。 |

## 页面字段 {#pages}

| 字段 | 含义 |
|---|---|
| `number` | 页码，从 1 开始。 |
| `svg` | 页面的文件名（`page-0001.svg`，使用 `--svgz` 时为 `.svgz`）。`preview()` 则在 `svg` 中直接返回 SVG 标记。 |
| `width_points`、`height_points` | 以点（1/72 英寸）为单位的页面尺寸。纵向 A4 为 595.28 × 841.89。可在 SVG 加载之前用它们排布缩略图。 |
| `node_count` | 顶层绘图元素的数量。 |
| `warning_count`、`warnings` | 本页中哪些内容被近似处理、简化或跳过。 |
| `estimated_ir_bytes` | 本页估计占用的内存。 |

## 警告的含义 {#warnings}

警告是一句普通的话，说明转换器无法精确再现的某一处内容。以下是来自示例的几条：

- `ESRI ASCII Grid values use a deterministic continuous color ramp; data classification breaks and color tables are not read`
- `8 NODATA_VALUE cells were rendered transparent`
- `SVG pages are embedded as vector images; original document semantics are not reconstructed`（来自 `reverse`）
- `3 element(s) stayed pictures and are not editable: element with a filter (2), text along a path (1)`（来自 `reverse --editable`，其报告中还有包含这些数量的 `editable` 项）
- `nothing stayed a picture: everything drawn on the rebuilt pages is an editable PPTX object`（来自 `reverse --editable`，所有元素都已重建时）

警告是写给人看的。措辞可能随版本变化，因此不要按文本匹配。用数量来决定怎么处理，再把这些句子展示给审阅结果的人。

无法生成可用页面的转换会以错误失败，而不是返回警告。参见 [Python](python.md#errors)、[Node.js](node.md#errors) 和[命令行](cli.md#errors)指南中的错误表。

## 根据报告采取行动 {#acting}

除了各页的警告，还要检查文档顶层的 `warnings`。例如，转换器可能跳过没有纸张尺寸的 SXF 图纸，只在文档级别发出警告。下面的 Python 示例**仅列出页面警告**。

```python
from document_svg import preview

result = preview("contract.pdf", max_pages=200)

flagged = [p["number"] for p in result["pages"] if p["warning_count"]]
if flagged:
    print("Ask someone to check pages", flagged)
    for page in result["pages"]:
        for warning in page["warnings"]:
            print(f'  page {page["number"]}: {warning}')
```

在 CI 中，转换失败就立即停止。然后用 `jq -es` 检查报告是否只有一份、是否至少有一页、页数是否与页面列表一致，以及文档和各页是否都没有警告。`-s` 把所有输入值收集到一个数组中，避免后面一份没有警告的报告掩盖前一份的问题。

```bash
docsvg contract.pdf --output out --json > report.json || exit 1
jq -es '
  length == 1 and (.[0] |
    .converter == "document-svg" and .warnings == [] and
    (.pages | type == "array" and length > 0) and
    .page_count == (.pages | length) and
    all(.pages[]; .warning_count == 0 and .warnings == [])
  )
' report.json >/dev/null || {
  echo "Check report.json for warnings or invalid data" >&2
  exit 1
}
```

如果只需提醒人工检查，可以用 `|| echo "Check the report"` 显示消息。`echo` 成功时返回 0，所以 CI 中要保留显式的 `exit 1`。

## 保存报告 {#keeping}

- 把 `conversion.json` 保存在页面旁边。它很小，能告诉以后的读者是哪个版本生成了这些页面，以及缺少了什么。
- 复用缓存之前先比较 `version`。新版本可能把页面画得更好，也可能对新的问题发出警告。
- `elapsed_ms` 每次运行都会变化。如果你把报告提交到 Git 并希望差异稳定，请去掉这个字段。

## 注意事项 {#pitfalls}

> [!WARNING]
> **不要根据警告文本进行匹配。** 措辞可能在不同版本之间变化。请用计数来判断，把句子展示给人看。

> [!WARNING]
> **错误不是警告。** 无法生成可用页面的转换会以错误失败，并且不写出报告。参见[警告的含义](#warnings)。

> [!WARNING]
> **`needs_review` 只存在于 `preview()` 中。** 在 `conversion.json` 和 `convert()` 的结果中，请改为统计 `warning_count` 和 `warnings`。

> [!WARNING]
> **`elapsed_ms` 每次运行都会变化。** 在你提交的报告中去掉它，否则每次转换都会显示为一次改动。

## 相关页面 {#related}

- [document-svg 的工作原理](concepts.md#warnings): 警告从何而来。
- [命令行](cli.md#json): 在 shell 脚本中读取报告。
- [Python](python.md#errors): 转换失败时抛出的异常。
- [CI 与 GitHub Actions](ci.md#gate): 有近似处理时让构建失败。
