# CAD, PCB and 3D

docsvg draws CAD drawings, 3D models, circuit boards and machining files as SVG, so anyone can look at them without the software that made them.

Drawings and models usually need that software before anyone can look at them; with an SVG view, a reviewer, a customer or a web page can see the part, the floor plan or the board. This guide covers what each kind of file becomes and what is left out.

![The sample DXF floor plan converted to SVG, each layer in its own colour](https://ryusui-hiro.github.io/document-svg/assets/samples/dxf/page-0001.svg)

## Before you begin {#before}

- docsvg or one of the packages installed. See [Installation](installation.md).
- For the examples, a checkout of the repository, which holds the files in `samples/source/`.

## What each kind of file becomes {#mapping}

| Input | Extensions | View | Back from SVG |
|---|---|---|---|
| 2D drawings | `.dxf` (ASCII and binary), `.dwg` | The drawing at its coordinates, one group per layer | `.dxf` (AutoCAD R12) |
| Solid and surface models | `.step`, `.stp`, `.iges`, `.igs` | Isometric wireframe of the edges and curves | `.step`, `.iges` |
| Buildings (BIM) | `.ifc`, `.ifcxml`, `.ifczip` | Shaded isometric view of the building elements | No |
| Meshes and 3D printing | `.stl`, `.obj`, `.ply`, `.3mf`, `.off`, `.gltf` | Shaded isometric view | `.stl`, `.obj`, `.ply`, `.3mf` (extruded) |
| Printed circuit boards | `.gbr` and Gerber layer extensions, `.drl`, `.kicad_pcb` | Copper, pads, drill holes and outlines from above | Gerber, Excellon |
| Machining | `.gcode`, `.nc`, `.plt` (HP-GL) | Tool paths and pen moves | G-code, HP-GL |
| Simulation meshes | `.vtk`, `.msh`, `.su2`, `.inp`, `.bdf` and more | The mesh outline; some formats colour it by a value in the file | `.vtk`, `.msh` |
| Point clouds | `.e57`, `.las`, `.pcd`, `.pts`, `.xyz` | Points in an isometric view | No |

Try them on the samples:

```bash
docsvg samples/source/sample.dxf --output out/plan
docsvg samples/source/sample.step --output out/part
docsvg samples/source/sample.ifc --output out/building
docsvg samples/source/sample.gbr --output out/board
```

## DXF and DWG {#dxf}

DXF drawings are drawn as AutoCAD plots them, as far as [the comparison below](#autocad) says: lines, curves, hatches, text, blocks, dimensions, leaders and tables, in their colours, line types and weights. Frozen and hidden layers, and layers set not to be plotted, are left out.

Each layer becomes its own SVG group, so a web page can show or hide layers with CSS:

```html
<style>
  .plan #layer-FURNITURE { display: none; }
</style>
<div class="plan"><!-- inline the converted SVG here --></div>
```

The group's `id` is `layer-` plus the layer name, and `data-semantic-role` holds `cad:layer:` plus the name.

DWG is read for real geometry only in the Release 11/12 (`AC1009`) format: lines, arcs, circles, polylines, solids, text, blocks and dimensions. Other DWG versions get a preview of the file's header information instead of the drawing. Save as DXF from your CAD tool for a full view.

### How close it is to AutoCAD {#autocad}

The rules for line weights, dashes, text and hatches were measured on 14 drawings that AutoCAD 2020, 2021 and 2026 plotted to PDF. Of the lines and letters in those PDFs, 1.6% on average are missing or out of place in the converted page; before the rules it was 16.6%, with no warning.

| What | In the converted page |
|---|---|
| Line types | The file's own patterns at `LTSCALE` and the object's scale, fitted to each line as AutoCAD does: a dash at both ends, and a line shorter than one pattern drawn solid. Words and AutoCAD's own shapes in the line are drawn |
| Line weights | Millimetres of paper, so they do not grow with the drawing. Wide and tapered polylines have their width |
| Text | Capitals as high as the text height, lines five thirds apart, wrapped at the box, with stacked tolerances, frames and backgrounds |
| Hatches and fills | The pattern lines the file defines, with islands left open; solid fills and gradients |
| Tables, dimensions, leaders | The picture that AutoCAD saved for a table or a dimension; multileaders with their arrow, text, block and frame |
| Blocks | Colours, line types and layers by block and by layer, attributes, grids |
| Sheets | Model space is the first page. Each layout with something of its own on it is a page after that, with its viewports |
| What lies over what | The order of the file, or the order set with DRAWORDER, for filled areas, pictures and wipeouts. A layer that needs it has a second group, `layer-NAME.2` |
| Plot styles | `monochrome.ctb`, `grayscale.ctb` and the `screening` tables are known. Another `.ctb` is used when it lies beside the drawing |
| Pictures and external references | Drawn when their files lie beside the drawing, cut to their outline ([Files beside the drawing](#beside)) |
| 3D | Solids, regions, surfaces and meshes are drawn by their edges, seen from above as in a plot of a 2D wireframe |
| Objects of other programs | Drawn by the picture that AutoCAD or the program saved in the file |

Some things still look different. Each is named in `conversion.json` when a drawing has it, unless the table says otherwise:

| What differs | Why, and what to do |
|---|---|
| Letters of AutoCAD's shape fonts (`txt.shx`, `romans.shx`, `bigfont.shx`) | The font files are not in the drawing, and docsvg does not carry them. Put your copy beside the drawing and the letters are drawn with its strokes. Without it a sans-serif font of the same height and width stands in, so text keeps its place but not its look |
| TrueType fonts that the reader's computer lacks | The browser takes another font, stretched to the width the text should have. No warning, as only the reader's computer can tell. [Fonts in Office files](office.md#fonts) has the ways round it |
| Plot styles of your own (`office.ctb`) | They are files of their own: put them beside the drawing. Without them, colours and weights are those of the drawing. Named plot styles (`.stb`) are not read |
| Line weights on a sheet the file does not name | Taken from a border drawn at the size of an ISO sheet, or else as if plotted on A3; lines look thinner or thicker than on another size. No warning |
| Pictures and external references that are not beside the drawing | Left out and named. A reference is read as DXF: for `site.dwg`, save it as `site.dxf` in the same folder |
| Curved faces of solids | Drawn by their edges, without the extra lines that `ISOLINES` adds. No warning |
| Shapes (`SHAPE`, and those in line types) of a shape file that is not beside the drawing | Left out and counted. AutoCAD's own `ltypeshp.shx` needs no file |
| PDF, DWF and DGN underlays, OLE objects | Not drawn; the warning counts them by type |
| Gradients | Two colours in the nearest SVG gradient |
| Views in a layout that are not seen from straight above | Left out |

For a drawing that has to look exactly as plotted, plot it to PDF and convert the PDF.

### Files beside the drawing {#beside}

A DXF drawing names its pictures, external references, plot styles and shape fonts but does not hold them. Put them in the folder of the drawing, or in a folder below it, and they are used; AutoCAD's eTransmit collects them that way:

```text
plan/
  plan.dxf
  site.dxf          external reference
  photo.jpg         picture
  office.ctb        plot style
  fonts/romans.shx  shape font
```

A file is looked for at the path the drawing gives, then by its name alone; upper and lower case are the same. Pictures can be PNG, JPEG, GIF, WebP, BMP or TIFF. Layers of an external reference are named as in AutoCAD, `site|WALLS`. References of references are followed four levels deep, and one drawing opens at most 256 files and 256 MiB. Nothing outside the folder is opened. From a program, convert the file by its path: bytes alone have no folder.

## STEP and IGES {#step}

Models are drawn as an isometric wireframe: the edges of each face, including circles, ellipses, trimmed and composite curves and NURBS. This shows the shape of a part clearly. It is not a shaded or hidden-line rendering, and colours and materials are not shown.

## SXF (P21) drawings {#sxf}

Part 21 files whose `FILE_SCHEMA` is `ASSOCIATIVE_DRAUGHTING` (AP202, the schema of SXF P21 drawings used for Japanese public-works electronic delivery) are drawings, not models. They are drawn as sheets at their paper size, never as a wireframe, whatever the extension (`.p21`, `.stp`, `.step`). Each view keeps its origin, rotation and scale, each layer becomes a group, and labels written with Part 21 escapes such as `\X2\...\X0\` come out as Japanese text. Subfigures (部分図) are drawn at every place they are put on the sheet, each with its own position, rotation and scale; one that cannot be placed is listed in `conversion.json` with its id, and the page is marked as a partial preview.

What is read has been checked against hand-written test drawings only, not against the SXF specification or the public sample drawings. Dimensions and leaders are drawn only when it is clear which one a label belongs to; then the label is drawn exactly as written, with its dimension or leader lines and arrowheads (drawn at fixed proportions), and `conversion.json` reports the value, unit and tolerances read from the label and whether the value matches the length of the drawn dimension line. `docs/SXF_FIDELITY.md` lists what is exact, approximate or not drawn. Other dimensions, symbols, hatching, ellipses, splines and anything else outside that scope are not drawn: `conversion.json` lists them by type, count and sheet, and the page is marked as a partial preview. A file without a readable sheet size, paper unit or anything to draw is refused and nothing is written. To see a drawing's sheets and entity counts without drawing it, run `docsvg inspect-p21 drawing.p21`. This is not a check of SXF conformance or electronic-delivery rules.

SFC files, the other SXF file format, are read too: a `.sfc` file, or any Part 21 drawing whose data section holds `/*SXF ... SXF*/` feature comments, is drawn through the same path as a P21 file, so the same drawing gives the same sheet, layers, lines, arcs, texts and subfigures either way. Features that are not drawn (ellipses, dimensions, labels, hatching, splines, images, unknown features) are listed in `conversion.json` under `sfc` and the page is marked as a partial preview. A file that does not state SXF Ver.2 or Ver.3 in its header, has a broken feature comment, or has no sheet is refused. Text strings (`\'...\'`, Shift_JIS), the header's file version and the order of blocks follow the SFC appendix of the MLIT SXF Ver.3.1 specification and were compared with the matching P21 files on four public MLIT examples, all of which convert as partial previews. A header such as `SCADEC_API_Ver3.10$$3.0` states file version 3.0; the library version before `$$` is reported separately as `sfc.api_version` and never used as the file version. This is not an SXF conformance check.

## IFC {#ifc}

IFC building models are drawn as a shaded isometric view of their elements: walls, slabs and other products with tessellated or extruded geometry, placed where the model puts them. The report says what is not shown:

```text
IFC materials, object properties, units, georeferencing, and project hierarchy are not displayed; mesh geometry is shaded with a neutral preview style
```

## Meshes {#meshes}

OBJ, PLY, 3MF and other meshes are drawn in an isometric view with simple shading, so a part's form is easy to read. Point-only PLY files keep their colours. STL is drawn as a cross-section through the middle of its height: holes stay open, the label gives the part's size, and outlines that do not close (a mesh with a gap at that height) are drawn dashed and reported as a warning. The whole mesh is checked too: a closed mesh gets its volume in the label, and one that is not closed, or is inside out, is reported, since it may not print as a solid.

`reverse` can go the other way: the closed outlines of one SVG page are extruded into a closed, printable plate (STL, OBJ, PLY or 3MF), which is handy for turning a logo or a sign into a part. It is made the way `docsvg fabricate` makes its mesh: the page is measured in millimetres (by the size the SVG declares, or else at 96 px per inch), y points up as on the page, holes stay open, and concave outlines keep their shape. `--thickness` sets the plate's thickness in millimetres (3 by default); a 3MF declares millimetres so slicers scale it right. Text, images and open lines are left out and counted in a warning:

```bash
docsvg reverse logo.svg --output logo.stl --thickness 2
```

For a part with checked dimensions, through holes and a recorded plan, use [`docsvg fabricate`](fabrication.md).

## Circuit boards and machining {#pcb}

Gerber (RS-274X) layers are drawn with their apertures and flashes, Excellon files as drill holes, and KiCad boards as tracks, pads, outlines and filled zones. G-code shows the tool path, and HP-GL the pen moves. For a 3D printer's G-code, only the moves that push filament are drawn solid and the travels dashed, and a label gives the number of layers, the filament length, the printed size and the nozzle and bed temperatures. When the slicer marks what each move prints (`;TYPE:` in Cura, PrusaSlicer, OrcaSlicer, Bambu Studio and others), the extrusion is coloured as in a slicer preview, outer wall, inner wall, top and bottom, infill, support, and skirt and brim, with a legend, and the slicer's time estimate and filament type join the label. A print of more than one layer gets a page for each layer after the overview, or for the first, the last and an even spread between when it has more than 12, each with the layer below in grey. This makes a quick visual check of a board or a job before it goes to the fabricator or the machine.

## Units and scale {#units}

Drawings are fitted to the page, except SXF sheets, which keep their paper size (see [SXF (P21) drawings](#sxf)). Units declared in the file are not used for scale, so a 1:1 printout needs the scale worked out from the original. The aim is a view to look at, not a measured drawing. To make a part at its real size from a drawing's outlines, use [`docsvg fabricate`](fabrication.md).

## What is never done {#safety}

CAD files can reference other files and carry scripts. Scripts and macros are never run, and nothing is fetched from the network. A DXF drawing opens the [files it names in its own folder](#beside); for every other CAD format, linked models, images and libraries are not opened. Size limits apply to every file and to every part inside an archive such as `.ifczip` or `.3mf`.

## Pitfalls {#pitfalls}

> [!WARNING]
> **A view, not a measured drawing.** Drawings are fitted to the page and declared units are not used for scale. See [Units and scale](#units).

> [!WARNING]
> **Most DWG files show only header information.** Real geometry is read only from Release 11/12 (`AC1009`) DWG. Save as DXF for a full view.

> [!WARNING]
> **STEP and IGES are wireframes.** Edges and curves are drawn; shading, hidden lines, colours and materials are not.
>
> **SXF (P21) drawings are not mechanical STEP.** Part 21 drawings declaring the AP202 schema `ASSOCIATIVE_DRAUGHTING` are drawn as sheets only within the checked scope; check `partial` in `conversion.json` before relying on one. See [SXF (P21) drawings](#sxf).

> [!WARNING]
> **Files outside the folder are not opened.** What a DXF drawing refers to is drawn only when it lies beside the drawing. See [Files beside the drawing](#beside).

## Related pages {#related}

- [Supported formats](https://ryusui-hiro.github.io/document-svg/formats.html): Every CAD, CAM, 3D and simulation format and its rating.
- [Command line](cli.md#reverse): Write SVG back into DXF, STEP, STL or G-code.
- [Fabrication](fabrication.md): Outlines to a plate with holes at real size, checked and read back.
- [How document-svg works](concepts.md): Why every format becomes the same kind of SVG.
- [Safety and limits](https://ryusui-hiro.github.io/document-svg/safety.html): The size limits that apply to every file.
