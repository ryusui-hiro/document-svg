# CI 与 GitHub Actions

document-svg 把拉取请求改动的文档转换为审阅者可以查看的页面，并为任何 CI 任务提供一个可信赖的 `docsvg` 命令。

仓库中的文档很难审阅：修改了 `pricing.pptx` 的拉取请求只显示“二进制文件已更改”。本指南对两者都作介绍。

## 开始之前 {#before}

- 一个启用了 Actions 的 GitHub 仓库，或任何能运行 shell 的 CI 系统。
- 要发布拉取请求评论，工作流需要 `pull-requests: write` 权限。

## 在工作流中安装 docsvg {#setup}

`setup-docsvg` action 会下载发布版构建、校验其校验和，并把 `docsvg` 加入 `PATH`。不需要 Rust 工具链。

```yaml
jobs:
  previews:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
        with:
          version: latest        # or a release such as 2.1.0
      - run: docsvg docs/handbook.pdf --output previews/handbook
      - uses: actions/upload-artifact@v4
        with:
          name: previews
          path: previews
```

| 输入 | 默认值 | 含义 |
|---|---|---|
| `version` | `latest` | 要安装的发布版。当输出不能在不知情的情况下变化时，请固定版本（例如 `2.1.0`）。 |
| `destination` | `$RUNNER_TEMP/docsvg-bin` | 存放可执行文件的文件夹。 |
| `token` | `github.token` | 用于下载发布版的令牌。 |

该 action 的输出是 `docsvg-path` 和 `version`。

> [!TIP]
> 对于你要依赖的工作流，请像对待任何第三方 action 一样，把该 action 固定到某个提交，而不是 `@main`。

## 预览拉取请求改动的文档 {#preview}

可复用的 `document-preview` 工作流会找出拉取请求改动的 PDF、PowerPoint、Excel、Word 和 draw.io 文件，逐个转换，并发布一条摘要评论，页面作为 artifact 附上：

```yaml
# .github/workflows/document-preview.yml in your repository
name: Document preview
on:
  pull_request:
    paths: ['**.pdf', '**.pptx', '**.xlsx', '**.docx', '**.drawio']

jobs:
  preview:
    uses: ryusui-hiro/document-svg/.github/workflows/document-preview.yml@main
    permissions:
      contents: read
      pull-requests: write
    with:
      max-documents: 20
      comment: true
```

| 输入 | 默认值 | 含义 |
|---|---|---|
| `docsvg-version` | `latest` | 要安装的发布版。 |
| `max-documents` | `20` | 一次运行中最多转换的改动文档数。 |
| `comment` | `true` | 把报告作为拉取请求评论发布。 |

如果要自己编写步骤，请在 `setup-docsvg` 之后使用 `document-preview` action。它的输入是 `base`（必需：基准修订版本）、`head`（默认 `HEAD`）、`output`（默认 `document-svg-preview`）、`summary`（默认 `preview-report.md`）和 `max-documents`；输出是 `report` 和 `document-count`。

## 让图表与其源文件保持同步 {#sync}

当仓库以代码形式保存图表（Mermaid、Graphviz DOT、D2、PlantUML、draw.io）时，CI 可以重新绘制 SVG，并在有人忘记更新时失败：

```yaml
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
      - name: Redraw diagrams
        run: |
          for f in docs/diagrams/*.{mmd,dot,d2,drawio}; do
            [ -e "$f" ] || continue
            name=$(basename "${f%.*}")
            rm -rf "/tmp/$name"
            docsvg "$f" --output "/tmp/$name" --no-metadata
            cp "/tmp/$name/page-0001.svg" "docs/diagrams/$name.svg"
          done
      - name: Fail if a diagram is out of date
        run: git diff --exit-code -- docs/diagrams
```

`--no-metadata` 使源路径和转换器版本不写入 SVG，因此只有图形本身变化时输出才会变化。

## 有近似处理时让构建失败 {#gate}

`conversion.json` 会说明哪些内容无法精确绘制。当某个文档需要人工检查时，任务可以停止：

```bash
docsvg release-notes.docx --output out/notes
jq -e '[.warnings[], .pages[].warnings[]] | length == 0' out/notes/conversion.json \
  || { echo "::warning::release-notes.docx has approximated content"; exit 1; }
```

## GitHub Copilot coding agent {#copilot}

Copilot 的 coding agent 通过 `copilot-setup-steps.yml` 工作流准备其环境。在其中加入 setup action，使代理在工作时可以运行 `docsvg`：

```yaml
# .github/workflows/copilot-setup-steps.yml
name: Copilot setup steps
on: workflow_dispatch
jobs:
  copilot-setup-steps:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: ryusui-hiro/document-svg/.github/actions/setup-docsvg@main
```

## 其他 CI 系统 {#other}

在任何能运行 shell 的地方，按[安装](installation.md#cli-release)中的方法，下载适合运行器的发布版，校验 `SHA256SUMS` 并解压。在 Python 或 Node.js 流水线中，`pip install document-svg` 或 `npm install document-svg` 就足够了：两者都包含转换器，运行时不需要网络。

## 注意事项 {#pitfalls}

> [!WARNING]
> **`latest` 会悄悄变化。** 当输出不能在不知情的情况下变化时，把 `version` 固定为 `2.1.0` 这样的发布版，并把该 action 固定到某个提交。

> [!WARNING]
> **提交到仓库的 SVG 需要 `--no-metadata`。** 没有它，源路径和转换器版本会写入每个 SVG，因此即使只有版本变化，图表也会改变。参见[让图表与其源文件保持同步](#sync)。

> [!WARNING]
> **评论需要权限。** `document-preview` 工作流只有在具有 `pull-requests: write` 权限时才会发布其报告。

> [!WARNING]
> **大型拉取请求有上限。** `max-documents`（默认 20）限制一次运行最多转换多少个改动的文档。

## 相关页面 {#related}

- [安装](installation.md#cli-release): 在任何 CI 系统上下载并校验发布版。
- [阅读转换报告](reports.md#acting): 在脚本中判断哪些页面需要人工检查。
- [图表](diagrams.md#docs): 保留图表源文件并发布 SVG。
- [命令行](cli.md): 任务可以运行的所有命令。
