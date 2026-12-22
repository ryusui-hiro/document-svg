# Diagrams

Diagram files convert well: shapes keep their geometry, labels stay text, and several formats can go back to an editable diagram.

Diagrams are text or XML underneath. This guide covers draw.io, BPMN and the text-based diagram languages.

![The sample draw.io flowchart converted to SVG](https://ryusui-hiro.github.io/document-svg/assets/samples/drawio/page-0001.svg)

## Before you begin {#before}

- docsvg or one of the packages installed. See [Installation](installation.md).
- For draw.io shapes from a library, the library's stencil XML, from a library you are licensed to use.
- For the examples, a checkout of the repository, which holds the files in `samples/source/`.

## Quick example {#quick}

```bash
docsvg samples/source/sample.drawio --output out/flow
docsvg samples/source/sample.bpmn --output out/process
```

Each page of the diagram becomes `page-NNNN.svg` in the output folder, with `conversion.json` beside it.

## Supported diagram formats {#formats}

| Format | Extensions | What is drawn | Back from SVG |
|---|---|---|---|
| draw.io / diagrams.net | `.drawio`, `.dio`, `.xml` | Every page of the file, shapes, connectors, labels, shape libraries | `.drawio`, editable when the source is embedded |
| BPMN 2.0 | `.bpmn` | Events, activities, gateways, lanes, data, annotations and every flow at their diagram coordinates | No |
| CMMN, DMN | `.cmmn`, `.dmn` | Case plans; decision tables as tables | No |
| Graphviz | `.dot`, `.gv` | Graphs laid out hierarchically | `.dot` |
| Mermaid | `.mmd` | Flowcharts, sequence, class, state and ER diagrams, pie charts | `.mmd` |
| PlantUML | `.puml` | Sequence and class diagrams | No |
| D2, Excalidraw | `.d2`, `.excalidraw` | Shapes and connections | No |
| Visio | `.vsdx`, `.vdx` | Shapes from masters, groups, curves, routed connectors with arrowheads, text | No |
| Visio binary | `.vsd` | The file's header information only | No |
| Graph files | `.graphml`, `.gexf`, `.gml` | Nodes and edges | No |

## draw.io {#drawio}

A `.drawio` file with several pages becomes one SVG per page (`page-0001.svg`, `page-0002.svg`, …). Each page's name is kept in the SVG's `<title>`.

```bash
docsvg architecture.drawio --output out/architecture
```

### Shape libraries {#stencils}

Shapes from a library (AWS, Azure, network icons, your company's own) are defined outside the diagram. Pass the library's stencil XML and those shapes are drawn; without it each one becomes a labelled placeholder rectangle, and the report names the library it came from:

```text
drawio shape 'mxgraph.docsvg.gauge' comes from a shape library; pass that library's stencil file to draw it, or a placeholder rectangle with its label is used instead
```

```bash
docsvg samples/source/sample.drawio --output out/flow --stencils samples/source/sample-stencils.xml
```

`--stencils` takes a file or a folder and can be repeated. The repository does not ship vendor icon libraries; use the ones you are licensed to use.

### Round trip back to draw.io {#roundtrip}

With `--embed-drawio-source`, each SVG carries a copy of its page's diagram. The SVG still shows like any image, and draw.io (or `docsvg reverse`) can open it as editable shapes again:

```bash
docsvg samples/source/sample.drawio --output out/flow --embed-drawio-source
docsvg reverse out/flow --output flow-again.drawio
```

`reverse` reports what it did, for example `3 page(s) were restored from the diagram source the SVG carries; they are editable shapes again`. An SVG without the embedded source becomes a picture inside the diagram instead, and the report says that too. Add `--editable` to rebuild such a page as draw.io shapes, labels and connectors read from the drawing; the original shape types and styles are not known, so expect to tidy it ([details](cli.md#reverse-editable)).

This is useful when diagrams live in a Git repository or a wiki as SVG: everyone sees the image, and whoever needs to change it opens the same file in draw.io.

## BPMN {#bpmn}

BPMN files are drawn from their diagram interchange (BPMN DI) section: every shape and waypoint is placed where the modelling tool put it. A file without DI coordinates is rejected, because there is no layout to draw.

```bash
docsvg samples/source/sample.bpmn --output out/process
```

Sequence flows, message flows between pools, data objects, annotations and the icon that says what an event waits for are all drawn. An element the file gives no shape is left out with a warning. Task-type icons and loop markers are not drawn, and the process is never executed.

Converted BPMN diagrams also make good examples for a generative AI model. See the [few-shot example](ai.md#few-shot).

## Graphviz, Mermaid and PlantUML {#text-diagrams}

These are laid out by docsvg itself, because the files describe structure rather than positions:

```bash
docsvg samples/source/sample.dot --output out/graph
docsvg samples/source/sample.mmd --output out/flowchart
docsvg samples/source/sample.puml --output out/sequence
```

The layout is docsvg's own: a Mermaid flowchart or Graphviz graph shows the same nodes and edges as the official tools, but not necessarily in the same places. Mermaid flowcharts, sequence diagrams and pie charts are drawn as such. Class, state and ER diagrams are drawn as boxes and arrows: class members and entity attributes are left out, and every relationship is a plain arrow with its label or cardinality written on it, each with a warning in the report. YAML front matter (`---` … `---`) is read, and its `title` names the page. Other Mermaid types, such as `gantt`, `mindmap` or `gitGraph`, fail with an error that names the type rather than producing a wrong picture.

`reverse` can write `.dot` and `.mmd` from SVG. An SVG that docsvg wrote from a `.dot` or `.mmd` file is restored from its metadata exactly. Other SVGs are read heuristically, by looking for boxes, labels and lines.

## Visio {#visio}

`.vsdx` drawings are read page by page from the ShapeSheet:

- **Masters and styles.** A shape placed from a stencil takes the cells, geometry and text it does not set itself from its master, as Visio does. Line, fill and text settings still unset come from the shape's style sheets. A shape whose master is missing from the file is drawn from its own cells only, and the report names it.
- **Groups.** Members are drawn inside their group, moved and rotated with it.
- **Scaled drawings.** A page with a drawing scale, such as a floor plan at 1/4 in = 1 ft, is drawn at its paper size, with line weights, arrowheads and text at their sizes on paper.
- **Curves.** Arcs, elliptical arcs and ellipses keep their exact shape. NURBS curves, splines and polylines are drawn through densely sampled points.
- **Connectors.** A routed connector follows its route, with its arrowheads at either end. Visio's arrowhead styles are drawn by family: open and filled triangles in their three proportions, hollow ones filled white, circles, rings, squares, diamonds, ticks and the ER notation's bars, crow's feet and rings. The few styles Visio defines only as duplicates (7, 8 and 19) become a filled triangle, with a warning.

- **Lines and text.** Dashed and dotted line patterns, line caps, rounded corners and the transparency of lines and fills are drawn. Text keeps its font, size, color, bold and italic, word by word where the text changes format, and each paragraph is aligned left, centred or right as set, with its indents, line spacing, space before and after, and bullet. Vertical text (East Asian `TextDirection`) reads down in columns from right to left, with CJK characters upright, punctuation in its vertical form and Latin runs turned; Japanese and Chinese lines break between characters but not before closing punctuation or after opening brackets. The text sits at the top, middle or bottom of its text block, turned by the text block's own angle, over the text background color when one is set. A connector's label is placed at its text position, or halfway along it when the file gives none.
- **Layers.** Shapes whose layers are all hidden are left out, as in Visio; a shape on at least one visible layer, or on none, is drawn. The print setting of a layer is not used.
- **Background pages.** A page's background page, and that page's own background, are drawn behind it, the farthest one first. Background pages are not output as pages of their own.
- **Gradients and shadows.** Linear and radial gradient fills are drawn with their color stops, turning with the shape or staying fixed on the page as set. Rectangular and path gradients are drawn as radial ones from the same point. Drop shadows are drawn under the shape in their color and transparency, at the page's or the shape's own offset; a shadow with a blur is blurred, and a glow is drawn around the shape. Oblique and patterned shadows are drawn as plain offset ones. The fill patterns of older drawings are drawn too: patterns 2–24 as line hatches and 25–40 as gradients between the background and foreground colors, as LibreOffice draws them.
- **Pictures.** PNG, JPEG, GIF, BMP and WebP pictures are drawn where the shape places them. EMF and WMF pictures are converted to SVG and drawn there too, as in PowerPoint files. An embedded object such as an Excel sheet is drawn as the preview picture it keeps, which is what Visio shows until the object is opened; the object itself is never read or run. Objects without a preview, and metafiles that cannot be converted, are not drawn, and the report names each shape that has one.

Not drawn: theme effects such as bevels, reflections and soft edges. They are left out without a warning. Hatch patterns are drawn with even lines, so they look close to, but not exactly like, Visio's pixel patterns. Visio 2003–2010 XML drawings (`.vdx`) are read the same way, masters, style sheets and the document's color table included. Binary `.vsd` files get a preview of their header information only; save them as `.vsdx` for a full view. Macros are never run.

## Diagrams in documentation {#docs}

Some ways diagrams and docsvg fit together:

- **Keep the source, publish the SVG.** Convert `.drawio` or `.bpmn` files in CI and commit or deploy the SVGs; the [CI guide](ci.md#sync) has a workflow that keeps them in step.
- **Make them small.** `docsvg transform page-0001.svg --output diagram.svg --minify --precision 1 --remove-metadata` takes the BPMN sample from 7 KB to 4 KB. Converting with `--no-metadata` first saves a little more.
- **Make them themeable.** `--monochrome currentColor` and `--responsive` give an icon-like SVG that follows the page's text colour and width.

## Pitfalls {#pitfalls}

> [!WARNING]
> **Library shapes need their library.** Without `--stencils`, a draw.io shape from a library is drawn as a labelled placeholder rectangle. See [Shape libraries](#stencils).

> [!WARNING]
> **BPMN needs diagram coordinates.** A BPMN file without a BPMN DI section is rejected, because there is no layout to draw.

> [!WARNING]
> **Some Mermaid diagrams are not drawn as such.** Only flowcharts and sequence diagrams are. Other types, such as `pie`, get no warning, so check those results by eye.

> [!WARNING]
> **Text diagrams use docsvg's own layout.** Graphviz, Mermaid and PlantUML show the same nodes and edges as the official tools, not necessarily in the same places.

> [!WARNING]
> **Only an SVG with its source becomes editable again.** `reverse … .drawio` restores shapes only from an SVG made with `--embed-drawio-source`; any other SVG becomes a picture.

## Related pages {#related}

- [CI and GitHub Actions](ci.md#sync): Redraw diagrams in CI and fail when one is out of date.
- [SVG for AI prompts](ai.md#few-shot): Converted BPMN diagrams as few-shot examples.
- [Command line](cli.md#reverse): Write SVG back into draw.io, Graphviz and other formats.
- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): Every diagram format and its rating.
