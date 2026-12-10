# 保存并查找转换结果

`docsvg library` 把每个转换过的文件保存在单独的文件夹里，记住它来自哪个文件，并能按标题、标签或原文件的内容再次找到它。

当同一批文档需要反复转换、页面要在笔记或网页中引用，或者希望 AI 助手复用以前的转换结果而不是重新转换时，请使用它。只转换一次的话，`docsvg report.pdf --output preview/report` 仍然更简单。

![用 library add 添加文件：根据内容、选项和 docsvg 版本生成 ID，只转换一次到 entries/<id>/，下次直接复用该文件夹；list、find、show 用来查找，path 给出页面路径以便引用，export 和 reverse 用来导出或写回 Office；AI 助手会先查资料库](../../../site/assets/diagrams/library.zh.svg)

## 开始之前 {#before}

- `PATH` 中有 `docsvg` 2.1.0 或更高版本。参见[安装](installation.md#cli)。
- 无需其他准备：第一次添加文件时会创建资料库文件夹。

## 添加文件 {#add}

```bash
docsvg library add report.pdf --tag finance
```

```text
added 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
~/.local/share/document-svg/library/entries/61f0eae33ad95c45
```

第一行是条目：ID、转换时间、格式、页数、标题和标签。第二行是存放页面的文件夹。

再次运行同一命令时，不会重新转换：

```text
already in the library: 61f0eae33ad95c45  2026-12-10T04:06:14Z  pdf 2 page(s)  report.pdf  [finance]
```

以下三项都相同时，会复用已有条目：

- **文件的字节内容。** 改名或移动后的副本是同一条目；哪怕只改动一个字节，也是新条目。
- **影响绘制的选项：** `--precision`、`--no-metadata`、`--outline-embedded-pdf-text`、`--embed-drawio-source`、`--raster-tones`、`--raster-fidelity`、`--svgz` 和 `--stencils`。修改模具（stencil）文件也算。`--jobs` 和 `--max-*` 上限不算，因为它们只决定转换能否成功，不影响绘制内容。
- **docsvg 的版本。** 升级后，同一文件会得到由新版本绘制的新条目。旧条目会一直保留，直到你删除它。

| 选项 | 适用场景 |
|---|---|
| `--title "第三季度报告"` | 不想在列表中显示文件名时。默认标题是文件名。 |
| `--tag finance` | 以后想按主题查找时。可重复使用以添加多个标签。 |
| `--keep-source` | 原文件可能被移动或删除时。会在条目的 `source/` 中保存一份副本。 |
| `--refresh` | 无论如何都要重新转换时，例如手动修好模具之后。条目会被替换，标题和标签保留。 |
| `--json` | 由脚本读取结果时：输出条目、文件夹、是否复用以及转换报告。 |

`docsvg` 的所有转换选项都可用于 `library add`，例如 `--stencils aws.xml` 或 `--raster-tones 1`。

## 资料库的位置 {#location}

| | 文件夹 |
|---|---|
| Linux 和 macOS | `$XDG_DATA_HOME/document-svg/library`，默认为 `~/.local/share/document-svg/library` |
| Windows | `%LOCALAPPDATA%\document-svg\library` |
| 任何系统 | 环境变量 `DOCSVG_LIBRARY`，或在单条命令中使用 `--library DIR` |

```text
library/
  entries/
    61f0eae33ad95c45/
      entry.json          它是什么、来自哪里
      conversion.json     转换报告
      page-0001.svg
      page-0002.svg
      source/report.pdf   仅在使用 --keep-source 时
```

- 每个条目文件夹都是普通的 docsvg 输出文件夹，因此能读取输出文件夹的工具（包括 `docsvg reverse`）都能直接读取它。
- `entry.json` 记录标题、标签、原文件的名称、路径、大小和 SHA-256、选项、docsvg 版本、转换时间、页数、警告数和页面文件名。
- 没有索引文件。列表每次都会读取所有 `entry.json`，因此把条目文件夹复制到另一个资料库或手动删除，都不需要修复步骤。
- 在 Linux 和 macOS 上，资料库和 `entries/` 创建时只有你本人可读（权限 700），因为转换的文档可能是私密的。

## 查找已转换的内容 {#find}

```bash
docsvg library list                 # 全部，最新的在前
docsvg library list finance         # 标题、文件名、格式或标签包含 "finance"
docsvg library find report.pdf      # 是否有从内容完全相同的文件转换来的条目
docsvg library show 61f0            # 单个条目及每一页的路径
```

- 只要只有一个条目以它开头，ID 可以缩写为前 4 个或更多字符。
- 文件不在资料库中时，`find` 以状态 1 退出，便于脚本判断：`docsvg library find report.pdf >/dev/null || docsvg library add report.pdf`。`library add` 本身就会做同样的检查，所以只有在想知道结果而不转换时才需要它。
- 除 `path`、`edit`、`export` 和 `remove` 外，其他命令都支持 `--json`。

## 引用页面 {#reference}

`library path` 输出条目文件夹或某一页的绝对路径：

```bash
docsvg library path 61f0             # 文件夹
docsvg library path 61f0 --page 2    # .../entries/61f0eae33ad95c45/page-0002.svg
```

用它把页面放进笔记中：

```bash
page=$(docsvg library path 61f0 --page 1)
echo "![第三季度报告 第 1 页]($page)" >> notes.md
```

资料库中的路径适合个人笔记和工具。要发布或共享时，请先把页面复制出来，这样链接就不依赖资料库的位置：

```bash
docsvg library export 61f0 --output site/report
```

`site/` 中的页面随后可以这样引用：

```html
<img src="report/page-0001.svg" alt="第三季度报告 第 1 页">
```

`export` 会把页面和 `conversion.json` 复制到新的或空的文件夹。要把页面做成幻灯片或其他格式，把条目文件夹交给 `docsvg reverse`：

```bash
docsvg reverse "$(docsvg library path 61f0)" --output report.pptx
```

## 在脚本中使用 {#json}

```bash
docsvg library add report.pdf --json | jq -r '.directory'
docsvg library list --json | jq -r '.[] | select(.warning_count > 0) | .id'
```

条目对象的字段与 `entry.json` 相同。在 Rust 中，同样的操作位于 `document_svg::library::Library`。

## 改名、打标签和删除 {#edit}

```bash
docsvg library edit 61f0 --title "第三季度报告" --tag board --untag draft
docsvg library remove 61f0
```

`remove` 会删除条目文件夹及其中的页面，不会动原文件或你导出的内容。

## 注意事项 {#pitfalls}

- **警告随条目保存。** 报告中有警告的条目会在 `list` 中显示 `N warning(s)`，表示页面不能保证完全还原外观。使用前请查看条目中的 `conversion.json`。
- **原文件路径只是记录，不是链接。** `entry.json` 保存的是添加时的路径。文件移动后，`find` 仍能按内容识别它。
- **升级会增加条目。** 更新 docsvg 后，同一文件可能出现两个条目。不再需要旧条目时请删除它。
- **资料库供一个人使用。** 同时对同一文件运行两次 `add` 是安全的，其中一个会保留为条目。团队使用时，请像[后台任务队列示例](recipe-queue.md)那样转换到共享存储中。
- **导出的内容不是私密的。** 用 `export` 或 `reverse` 生成的副本，采用你所选文件夹的普通权限。

## 相关页面 {#related}

- [命令行](cli.md)：不使用资料库的转换、所有选项、`reverse` 和 `transform`。
- [阅读转换报告](reports.md)：`conversion.json` 的内容。
- [AI 助手](installation.md#assistants)：安装 Claude Code 和 Codex 插件，转换前会先查资料库。
