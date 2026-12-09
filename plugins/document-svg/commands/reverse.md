---
description: Package SVG pages into PPTX, DOCX, XLSX, PDF, draw.io, CAD/CAM/3D, HTML viewer, PNG, WebP or UI code. Office output embeds the pages as pictures; it does not rebuild the original document.
argument-hint: <svg-file-or-directory> <output.pptx|docx|xlsx|pdf|drawio|dxf|stl|html|png|webp|...>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Bash("${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/*), Read, Glob
---

Package SVG pages into another format.

Arguments: `$ARGUMENTS`

The first argument is one `.svg`/`.svgz` file or a directory of SVG pages; the
second is the output file, whose extension selects the format. Anything after
that is passed to `docsvg reverse`. If either is missing, ask for it.

1. Directory pages are packaged in file-name order, so `page-NNNN.svg` names
   give the intended order. The wrapper names any other `.svg` file it finds;
   if one is there by mistake, stop and ask.
2. The output must not already exist. Supported extensions include `.pptx`,
   `.docx`, `.xlsx`, `.pdf`, `.drawio`, `.dxf`, `.gcode`, `.gbr`, `.plt`,
   `.stl`, `.3mf`, `.obj`, `.step`, `.iges`, `.msh`, `.vtk`, `.dot`, `.mmd`,
   `.md`, `.csv`, `.tex`, `.html`, `.png`, `.webp`, `.jsx`, `.tsx`, `.vue`,
   `.svelte` and `.datauri`.
3. Run:

   ```bash
   ${CLAUDE_PLUGIN_ROOT}/skills/document-svg/scripts/reverse-document.sh <input> <output> [options]
   ```

   When the user wants to edit the result rather than annotate it, and the
   output is `.pptx`, `.docx`, `.xlsx` or `.drawio`, append `--editable --json`.

4. Report the output format, the page count and the warning lines printed.

Always disclose what the output keeps:

- Without `--editable`, PPTX, DOCX and XLSX embed each page as an SVG picture
  with a PNG fallback.
  Paragraphs, tables, spreadsheet cells and formulas, charts, comments and
  masters are not reconstructed. Never describe this as a lossless
  restoration of an original Office document.
- PDF output draws each page as a raster image; its text cannot be selected.
- `.drawio` gives editable shapes only for SVG that still carries its diagram
  source (converted with `--embed-drawio-source`, or exported from draw.io with
  "Include a copy of my diagram"). The warning says how many pages were
  restored that way; report that number. The rest are pictures in a diagram.
- With `--editable`, pages are rebuilt as shapes, text boxes, paragraphs,
  cells and connectors where possible. Report the `editable` counts from the
  JSON and name every element or page that stayed a picture, with the reason
  given. Positions, fonts and line breaks are approximate, and the original
  document's structure is still not recovered.
