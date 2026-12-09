# 静态网站中的图表

把 `.drawio` 和 `.bpmn` 文件放在你的 Markdown 旁边，由网站构建过程来绘制它们。Markdown 链接到 `architecture.svg`，构建过程从 `architecture.drawio` 写出该文件，因此发布的图片始终与其源文件一致。同样的方法适用于 document-svg 能读取的任何输入，例如 Mermaid 或 Graphviz 文件。

有两个版本：一个用 Python 编写的 MkDocs 钩子，以及一个在 Docusaurus 或 Hugo 之前运行的 Node.js 脚本。

## MkDocs {#mkdocs}

```bash
python -m pip install document-svg mkdocs
```

```text
mkdocs.yml
hooks/diagrams.py
docs/index.md
docs/diagrams/architecture.drawio      # three diagram pages
docs/diagrams/order-process.bpmn
```

```yaml
# mkdocs.yml
site_name: Handbook
hooks:
  - hooks/diagrams.py
```

```python
# hooks/diagrams.py — draw docs/**/*.drawio and *.bpmn as SVG while MkDocs builds
import logging
from pathlib import Path

from mkdocs.structure.files import File
from document_svg import preview

log = logging.getLogger("mkdocs.hooks.diagrams")
SOURCES = {".drawio", ".bpmn"}


def on_files(files, config):
    for source in [f for f in files if Path(f.src_uri).suffix.lower() in SOURCES]:
        result = preview(source.abs_src_path, include_metadata=False, max_pages=100)
        stem = source.src_uri.rsplit(".", 1)[0]
        for page in result["pages"]:
            # diagrams/architecture.svg for the first page, architecture-2.svg for the next
            name = f"{stem}.svg" if page["number"] == 1 else f"{stem}-{page['number']}.svg"
            files.append(File.generated(config, name, content=page["svg"]))
            for warning in page["warnings"]:
                log.warning("%s page %d: %s", source.src_uri, page["number"], warning)
        files.remove(source)   # publish the drawings, not their sources
    return files
```

把这些图作为普通图像链接：

```markdown
![System architecture](diagrams/architecture.svg)
![Order process](diagrams/order-process.svg)
```

然后 `mkdocs build` 会输出：

```text
INFO    -  Building documentation to directory: site
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.tray' comes from a shape library; …
INFO    -  Documentation built in 0.17 seconds
```

`site/diagrams/` 中包含 `architecture.svg`、`architecture-2.svg`、`architecture-3.svg` 和 `order-process.svg`。警告说明第 3 页使用了某个形状库中的形状，而构建时没有提供该库；用 `stencil_paths=["stencils/gauges.xml"]` 传入该库即可绘制它们。以上已在 MkDocs 1.6 上验证。

工作原理：`on_files` 在 MkDocs 渲染任何页面之前运行。钩子用 `preview()` 在内存中转换每个源文件，把每个页面作为生成的文件加入网站，并移除源文件，因此不会向 `docs/` 写入任何内容，链接检查也能通过。

## Docusaurus 或 Hugo {#node}

两者都会原样提供 `static/` 中的文件。一个脚本在构建之前填充 `static/diagrams/`：

```bash
npm install --save-dev document-svg
```

```javascript
// scripts/diagrams.mjs — run before `docusaurus build` or `hugo`
import { mkdir, readdir, writeFile } from 'node:fs/promises'
import path from 'node:path'
import { preview } from 'document-svg'

const SOURCE = 'docs/diagrams'
const TARGET = process.argv[2] ?? 'static/diagrams'   // Docusaurus and Hugo both serve static/

await mkdir(TARGET, { recursive: true })
let flagged = 0
for (const name of await readdir(SOURCE)) {
  if (!/\.(drawio|bpmn)$/i.test(name)) continue
  const stem = path.parse(name).name
  const result = await preview(path.join(SOURCE, name), { includeMetadata: false, maxPages: 100 })
  for (const page of result.pages) {
    const file = page.number === 1 ? `${stem}.svg` : `${stem}-${page.number}.svg`
    await writeFile(path.join(TARGET, file), page.svg)
    for (const warning of page.warnings) console.warn(`${name} page ${page.number}: ${warning}`)
  }
  if (result.needsReview) flagged++
  console.log(`${name}: ${result.pageCount} page(s)`)
}
if (process.env.CI && flagged) process.exitCode = 1   // fail CI builds that approximate a drawing
```

```json
{
  "scripts": {
    "diagrams": "node scripts/diagrams.mjs",
    "prebuild": "npm run diagrams",
    "build": "docusaurus build"
  }
}
```

npm 会自动在 `build` 之前运行 `prebuild`（pnpm 只有在设置了 `enable-pre-post-scripts` 时才会这样做）。对于 Hugo，请运行 `node scripts/diagrams.mjs && hugo`。在 Docusaurus 中，以 `![System architecture](/diagrams/architecture.svg)` 的形式链接图。

```text
architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; …
architecture.drawio: 3 page(s)
order-process.bpmn: 1 page(s)
```

设置了 `CI` 时，同样的运行会以状态 1 退出，因为有一张图包含近似处理的页面。

## 常见陷阱 {#pitfalls}

- **关闭元数据。** `include_metadata=False`（`includeMetadata: false`）会在 SVG 中省略源文件路径和转换器版本，因此只有图本身改变时页面才会改变。同一个文件的两次构建会得到完全相同的字节，Git diff 和 CDN 缓存也就不会因此变动。
- **`mkdocs build --strict` 会因这些警告而失败。** 钩子把每处近似处理记录为警告，而严格模式会在第一个警告处停止。这在 CI 中是一道有用的关卡；如果近似处理不应导致构建失败，请改用 `log.info`。
- **在 `mkdocs serve` 期间不要向 `docs/` 写入。** MkDocs 会监视该文件夹，在其中写入 SVG 文件的钩子每次都会触发一次新的构建。像上面那样在 `on_files` 中添加生成的文件可以避免这种情况。
- **有多个页面的 draw.io 文件会变成多个 SVG 文件。** 对于后面的页面，请链接 `name-2.svg`、`name-3.svg` 等，或者每个文件只放一张图。
- **如果需要，可以让图保持可编辑。** `embed_drawio_source=True`（`embedDrawioSource: true`）会把图表保留在 SVG 中，因此 draw.io 可以再次把该文件作为可编辑的形状打开。参见[图表](diagrams.md#drawio)。
- **以图像形式显示 SVG。** Markdown 图像语法会生成 `<img>`，这正是你需要的。不要把 SVG 文本粘贴到页面中。
