# 用公开文件寻找转换缺陷

`docsvg scout` 依次转换公开文件，记录看起来不对的地方。模型据此写出 Issue 草稿，其中只有用一个编造的小文件重现出相同症状的才会保留。

大多数转换缺陷，都是在有人转换自己的文档时才被发现的。这里先去寻找它们：你列出公开文件，docsvg 在你设定的上限内用一夜逐个尝试，再由你运行的模型判断哪些像是缺陷。公开文件不会离开你的缓存。docsvg 不下载，不调用模型，也不提交 Issue。

## 开始之前 {#before}

- 你自己写的清单（语料库）。只写 URL、SHA-256 和许可证，不包含文件本身。
- 放在任何仓库之外的缓存文件夹。文件名为 `SHA256.格式`。仓库中的 `scripts/fetch-scout-corpus.py` 通过 https 取得文件，只保留哈希与清单一致的；用其他工具放入也可以。
- 一台可以打开互联网文件的计算机。

```json
{"schema": "document-svg/scout-corpus", "schema_version": "1.0",
 "files": [
   {"id": "r-17", "url": "https://example.org/data/budget.xlsx",
    "sha256": "…64 hex digits…", "license": "CC-BY-4.0", "format": "xlsx",
    "expects": ["text", "ink"]}
 ]}
```

许可证不明的文件会被拒绝。`expects` 写明你知道文件里有什么：`text` 表示有文字，`ink` 表示每页都画有内容。不写就无法发现文字缺失或空白页。

## 转换文件 {#run}

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout \
  --max-files 200 --max-seconds 28800 --output record.json
```

```text
many_warnings r-17.1 x24: drawio shape '…' comes from a shape library; …
blank_page r-31.1 x2
200 files in 912.4 s, 2 suspicious, 41 untried; stopped: max_files
```

每个文件都在单独的进程中转换。崩溃或停住也只是一个信号，随后继续下一个文件。

| 信号 | 看到的情况 |
|---|---|
| `crashed` | 进程没有给出结果就结束了；若是 panic，会记下源文件名 |
| `timed_out` | 超过 `--file-seconds`（60）而被终止 |
| `convert_failed` | docsvg 拒绝了该文件 |
| `many_warnings` | 同一种警告达到 `--many-warnings`（10）条 |
| `no_text` | 本应有文字，却一个也没有 |
| `blank_page` | 前 10 页中有一页只有一种颜色 |
| `unlike_reference` | 与其他程序画出的图不像，低于 `--min-structure`（0.6） |

消息中的名称、路径和数字都会遮盖。因此记录中没有文件里的文字，相同的症状在不同文件中也写成同样的句子。

要使用最后一个信号，请先用 LibreOffice 和 poppler 画出 Office 文件。没有它们时只省略这项检查。

```bash
python3 scripts/fetch-scout-corpus.py corpus.json --cache ~/.cache/docsvg-scout --render references
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --references references --output record.json
```

比较的是编号相同的页面。不同程序对电子表格的分页位置可能不同，出现该信号时请先查看两边的页面。

## 起草 Issue {#draft}

```bash
docsvg scout context corpus.json record.json --output context.json
# Give context.json to your model; it answers in answer_schema
docsvg scout draft corpus.json record.json --answer answer.json \
  --cache ~/.cache/docsvg-scout --output drafts
```

```text
reproduced one-shape: its made-up file shows the same symptom
  drafts/issues/one-shape.md
not_reproduced no-shape: its made-up file does not show the symptom
open r-31.1: called a defect, but no draft shows it
1 of 2 drafts kept. Nothing was filed; read each one first.
```

模型只能列举记录中的信号和文件。docsvg 交给它的是信号和 URL，从不包含文件内容。如果它需要页面图片，请自行提供。

编造的文件会以同样方式转换，只有出现相同症状的草稿才保留；同一症状有多份草稿时只留最小的。以下内容会被丢弃：

- 超过 64 KiB 的文件，或与公开文件格式不同的文件；
- 与公开文件有连续 256 字节以上相同的文件；
- 对于文字缺失和空白页，没有写明应显示哪些文字的文件，因为空文件也会有同样的症状；
- 针对 `unlike_reference` 的草稿，因为编造的文件没有其他程序的图可比。该信号会列为未解决。

`drafts/issues/ID.md` 包含症状、期望结果、重现文件，以及公开文件的 URL 和许可证。模型文字中的标记已被转义，其中的 `@名字` 不会通知任何人。

## 上限与继续 {#limits}

```bash
docsvg scout run corpus.json --cache ~/.cache/docsvg-scout --resume record.json \
  --next r-203 --next r-88 --tokens 182000 --max-tokens 2000000 \
  --max-files 400 --output record-2.json
```

| 选项 | 何时停止 |
|---|---|
| `--max-files`（100） | 试过的文件达到该数量 |
| `--max-seconds`（3600） | 经过这么多秒。被它中断的文件不算有问题，仍列为未试 |
| `--max-tokens` | 你用 `--tokens` 报告的令牌总数达到该值。docsvg 不计数，也不知道价格 |

继续时，之前记录的合计也计入上限。其他版本的 docsvg 或其他清单的记录会被拒绝。`stopped` 和 `untried` 说明进行到了哪里。全部试过时退出码为 0，有剩余时为 1，输入被拒绝时为 3。

让模型连续工作数小时的模式可能没有自己的预算上限。请在这里设定上限，并确保也能从提供方一侧停止。

## 在 Rust 中使用 {#api}

```rust
use document_svg::scout::{Exploration, explore, parse_corpus};

let corpus = parse_corpus(&bytes)?;
let record = explore(&Exploration { corpus: &corpus, program: &docsvg, limits: &limits, /* … */ })?;
println!("{}: {} files", record.stopped.name(), record.totals.files);
```

没有 MCP 工具。模式文件是 `schemas/scout-*-1.0.schema.json`。要评判修复结果，请使用[改进目标](improvement-goals.md)。

## 尚未验证 {#unverified}

以上用编造的文件（其中一些故意损坏）和编造的回答测试过。没有调用模型，也没有进行长时间运行。

- 模型区分缺陷与损坏文件的能力如何。
- 一夜会消耗多少令牌。
- 10 条警告和 0.6 这两个界限是否适合真实文件。

## 注意事项 {#pitfalls}

> [!WARNING]
> **信号不等于缺陷，没有信号也不等于正确。** 有文字、有图形、也没有警告的错误页面，只有借助参考图才能发现。

> [!WARNING]
> **症状相同并不证明原因相同。** 请阅读草稿，查看是否已有相同的 Issue，并确认编造的文件是该格式的有效文件。

> [!WARNING]
> **这里会打开来自互联网的文件。** docsvg 限制大小和时间，但不限制进程的内存，也不是沙箱。来源不可信时，请在容器或虚拟机中运行。

> [!WARNING]
> **公开文件也可能含有个人信息。** 不要把缓存放进仓库或他人可读的备份。

## 相关页面 {#related}

- [改进目标与记分卡](improvement-goals.md)：评判对所发现缺陷的修复。
- [阅读转换报告](reports.md)：警告的含义。
- [用于 AI 提示词的 SVG](ai.md)：把一页与图片比较（`docsvg check`）。
