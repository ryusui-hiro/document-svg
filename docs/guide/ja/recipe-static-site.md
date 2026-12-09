# 静的サイトのダイアグラム

`.drawio` と `.bpmn` のファイルを Markdown と並べて置き、サイトのビルドで描画させます。Markdown は `architecture.svg` にリンクし、ビルドが `architecture.drawio` からそのファイルを書き出すので、公開される図はいつもソースと一致します。同じやり方は、Mermaid や Graphviz のファイルなど、document-svg が読めるどの入力でも使えます。

2 つの版があります。Python で書いた MkDocs のフックと、Docusaurus や Hugo の前に実行する Node.js のスクリプトです。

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

図は普通の画像としてリンクします。

```markdown
![System architecture](diagrams/architecture.svg)
![Order process](diagrams/order-process.svg)
```

すると `mkdocs build` は次のように出力します。

```text
INFO    -  Building documentation to directory: site
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.tray' comes from a shape library; …
INFO    -  Documentation built in 0.17 seconds
```

`site/diagrams/` には `architecture.svg`、`architecture-2.svg`、`architecture-3.svg`、`order-process.svg` が入ります。警告は、3 ページ目が、ビルドに渡されていないライブラリの図形を使っていることを示しています。それらを描くには、`stencil_paths=["stencils/gauges.xml"]` でそのライブラリを渡してください。これは MkDocs 1.6 で確かめました。

しくみは次のとおりです。`on_files` は、MkDocs がページを描画する前に実行されます。フックは各ソースを `preview()` でメモリ上で変換し、すべてのページを生成されたファイルとしてサイトに加え、ソースを取り除きます。そのため `docs/` には何も書き込まれず、リンクのチェックも通ります。

## Docusaurus または Hugo {#node}

どちらも `static/` のファイルをそのまま配信します。ビルドの前にスクリプトで `static/diagrams/` を埋めます。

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

npm は `build` の前に自動で `prebuild` を実行します（pnpm では `enable-pre-post-scripts` を有効にしたときだけです）。Hugo では `node scripts/diagrams.mjs && hugo` を実行します。Docusaurus では、図を `![System architecture](/diagrams/architecture.svg)` のようにリンクします。

```text
architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; …
architecture.drawio: 3 page(s)
order-process.bpmn: 1 page(s)
```

`CI` が設定されていると、同じ実行がステータス 1 で終了します。1 つの図に近似したページがあるからです。

## 落とし穴 {#pitfalls}

- **メタデータは入れないでください。** `include_metadata=False`（`includeMetadata: false`）にすると、ソースのパスと変換器のバージョンが SVG に入らないので、ページが変わるのは図が変わったときだけになります。同じファイルを 2 回ビルドするとまったく同じバイト列になり、Git の差分や CDN のキャッシュが無駄に動きません。
- **`mkdocs build --strict` は、これらの警告で失敗します。** フックは近似のたびに警告をログに出し、strict モードは最初の警告で止まります。これは CI での関門として役に立ちます。近似でビルドを失敗させたくない場合は、代わりに `log.info` を使ってください。
- **`mkdocs serve` の間は `docs/` に書き込まないでください。** MkDocs はそのフォルダを監視しているので、そこに SVG ファイルを書き込むフックは、そのたびに新しいビルドを始めてしまいます。上のように `on_files` で生成されたファイルを加えれば、それを避けられます。
- **複数ページの draw.io ファイルは、複数の SVG ファイルになります。** 2 ページ目以降には `name-2.svg`、`name-3.svg` などにリンクするか、1 つのファイルに 1 つのダイアグラムだけを置いてください。
- **必要なら図を編集できるままにしておけます。** `embed_drawio_source=True`（`embedDrawioSource: true`）にするとダイアグラムが SVG の中に残るので、draw.io でそのファイルを編集できる図形として再び開けます。[ダイアグラム](diagrams.md#drawio)を参照してください。
- **SVG は画像として表示してください。** Markdown の画像の記法は `<img>` を出力します。それが望ましい形です。SVG のテキストをページに貼り付けないでください。
