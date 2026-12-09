# Diagrams in a static site

Keep `.drawio` and `.bpmn` files next to your Markdown and let the site build draw them. The Markdown links to `architecture.svg`, and the build writes that file from `architecture.drawio`, so the published picture always matches its source. The same approach works with any input document-svg reads, such as Mermaid or Graphviz files.

There are two versions: an MkDocs hook in Python, and a Node.js script that runs before Docusaurus or Hugo.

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

Link the drawings as ordinary images:

```markdown
![System architecture](diagrams/architecture.svg)
![Order process](diagrams/order-process.svg)
```

`mkdocs build` then writes:

```text
INFO    -  Building documentation to directory: site
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
WARNING -  diagrams/architecture.drawio page 3: drawio shape 'mxgraph.docsvg.tray' comes from a shape library; …
INFO    -  Documentation built in 0.17 seconds
```

and `site/diagrams/` holds `architecture.svg`, `architecture-2.svg`, `architecture-3.svg` and `order-process.svg`. The warning says page 3 uses shapes from a library the build was not given; pass that library with `stencil_paths=["stencils/gauges.xml"]` to draw them. This was checked with MkDocs 1.6.

How it works: `on_files` runs before MkDocs renders any page. The hook converts each source in memory with `preview()`, adds every page to the site as a generated file, and removes the source, so nothing is written into `docs/` and the links check out.

## Docusaurus or Hugo {#node}

Both serve files from `static/` as they are. A script fills `static/diagrams/` before the build:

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

npm runs `prebuild` before `build` on its own (pnpm does so only with `enable-pre-post-scripts`). For Hugo, run `node scripts/diagrams.mjs && hugo`. In Docusaurus, link a drawing as `![System architecture](/diagrams/architecture.svg)`.

```text
architecture.drawio page 3: drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; …
architecture.drawio: 3 page(s)
order-process.bpmn: 1 page(s)
```

With `CI` set, the same run exits with status 1, because one drawing has an approximated page.

## Pitfalls {#pitfalls}

- **Turn off the metadata.** `include_metadata=False` (`includeMetadata: false`) leaves the source path and converter version out of the SVG, so a page only changes when the drawing does. Two builds of the same file then give identical bytes, which keeps Git diffs and CDN caches quiet.
- **`mkdocs build --strict` fails on these warnings.** The hook logs each approximation as a warning, and strict mode stops at the first. That is a useful gate in CI; use `log.info` instead if approximations should not fail the build.
- **Do not write into `docs/` during `mkdocs serve`.** MkDocs watches that folder, and a hook that writes SVG files there starts a new build each time. Adding generated files in `on_files`, as above, avoids that.
- **Draw.io files with several pages become several SVG files.** Link `name-2.svg`, `name-3.svg` and so on for the later pages, or keep one diagram per file.
- **Keep the drawings editable if you like.** `embed_drawio_source=True` (`embedDrawioSource: true`) keeps the diagram inside the SVG, so draw.io can open the file as editable shapes again. See [Diagrams](diagrams.md#drawio).
- **Show the SVG as an image.** Markdown image syntax produces an `<img>`, which is what you want. Do not paste the SVG text into the page.
