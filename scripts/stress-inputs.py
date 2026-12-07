#!/usr/bin/env python3
"""Generate very large and very deep inputs and measure docsvg on them.

`malformed-inputs.py` looks for crashes; this measures cost. Each case is a
family of inputs that differ only in one size (element count, nesting depth,
declared image size), so a run shows how time and peak memory grow with it:
linear growth is fine, anything steeper is a finding.

    stress-inputs.py generate OUT [--only docx pptx ...] [--scale 1.0]
    stress-inputs.py run OUT --bin target/release/docsvg [--timeout 180] [--report r.tsv]

Write OUT outside the repository (a scratch directory): the large inputs are
tens of megabytes each. Peak RSS comes from the child's rusage (wait4), not
from sampling, so short spikes are counted.
"""

from __future__ import annotations

import argparse
import base64
import io
import json
import os
import signal
import struct
import subprocess
import sys
import threading
import time
import zipfile
import zlib
from pathlib import Path

# --- builders -----------------------------------------------------------------


def zip_bytes(entries: list[tuple[str, bytes | str]]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, data in entries:
            archive.writestr(name, data.encode("utf-8") if isinstance(data, str) else data)
    return buffer.getvalue()


def png_chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def png(width: int, height: int) -> bytes:
    """A PNG that declares `width` x `height` but carries one row of data."""
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(b"\x00" + b"\x80" * min(width * 3, 1 << 16))
    return b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"IDAT", idat) + png_chunk(b"IEND", b"")


SMALL_PNG = png(4, 4)

RELS_NS = "http://schemas.openxmlformats.org/package/2006/relationships"
OFFICE_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
W_NS = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
A_NS = "http://schemas.openxmlformats.org/drawingml/2006/main"
P_NS = "http://schemas.openxmlformats.org/presentationml/2006/main"
S_NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
XDR_NS = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
WP_NS = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
PIC_NS = "http://schemas.openxmlformats.org/drawingml/2006/picture"


def content_types(overrides: list[tuple[str, str]]) -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'
        + "".join(f'<Override PartName="{part}" ContentType="{kind}"/>' for part, kind in overrides)
        + "</Types>"
    )


def rels(items: list[tuple[str, str, str]]) -> str:
    return f'<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}">' + "".join(
        f'<Relationship Id="{rid}" Type="{OFFICE_REL}/{kind}" Target="{target}"/>' for rid, kind, target in items
    ) + "</Relationships>"


# DOCX ---------------------------------------------------------------------------


def docx(body: str, media: list[tuple[str, bytes]] | None = None) -> bytes:
    media = media or []
    entries: list[tuple[str, bytes | str]] = [
        ("[Content_Types].xml", content_types([("/word/document.xml",
          "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml")])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "word/document.xml")])),
        ("word/document.xml", f'<?xml version="1.0"?><w:document xmlns:w="{W_NS}" xmlns:r="{OFFICE_REL}" '
         f'xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}"><w:body>{body}</w:body></w:document>'),
        ("word/_rels/document.xml.rels", rels([(f"rIdImg{i}", "image", f"media/{name}")
                                                for i, (name, _) in enumerate(media)])),
    ]
    entries += [(f"word/media/{name}", data) for name, data in media]
    return zip_bytes(entries)


def docx_picture(rid: str, cx: int, cy: int) -> str:
    return (
        f'<w:r><w:drawing><wp:inline><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="1" name="p"/>'
        f'<a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p"/><pic:cNvPicPr/></pic:nvPicPr>'
        f'<pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/>'
        f'<a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic>'
        "</wp:inline></w:drawing></w:r>"
    )


def docx_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (10_000, 100_000, 300_000):
        body = "".join(f"<w:p><w:r><w:t>Paragraph {i} with a few words of text</w:t></w:r></w:p>" for i in range(n))
        cases.append(("docx-paragraphs", n, "docx", docx(body)))
    for n in (1_000, 10_000, 100_000):
        runs = "".join(f'<w:r><w:rPr><w:b w:val="{i % 2}"/></w:rPr><w:t xml:space="preserve">word{i} </w:t></w:r>' for i in range(n))
        cases.append(("docx-runs-in-one-paragraph", n, "docx", docx(f"<w:p>{runs}</w:p>")))
    for n in (10_000, 100_000, 1_000_000):
        # One run of text in a one-twip-wide table column.
        body = (f'<w:tbl><w:tblGrid><w:gridCol w:w="1"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="1" w:type="dxa"/></w:tcPr>'
                f'<w:p><w:r><w:t>{"x" * n}</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>')
        cases.append(("docx-long-text-in-a-narrow-cell", n, "docx", docx(body)))
    for n in (10_000, 100_000, 1_000_000):
        cases.append(("docx-long-word", n, "docx", docx(f'<w:p><w:r><w:t>{"x" * n}</w:t></w:r></w:p>')))
    for n in (2_000, 20_000, 60_000):
        rows = "".join("<w:tr>" + "".join(f"<w:tc><w:p><w:r><w:t>r{i}c{j}</w:t></w:r></w:p></w:tc>" for j in range(4)) + "</w:tr>"
                       for i in range(n))
        cases.append(("docx-table-rows", n, "docx", docx(f"<w:tbl><w:tblGrid/>{rows}</w:tbl><w:p/>")))
    for n in (10, 30, 60):
        nested = "".join("<w:tbl><w:tr><w:tc>" for _ in range(n)) + "<w:p><w:r><w:t>deep</w:t></w:r></w:p>" + "".join(
            "</w:tc></w:tr></w:tbl><w:p/>" for _ in range(n))
        cases.append(("docx-nested-tables", n, "docx", docx(nested)))
    for n in (100, 1_000, 10_000):
        body = "".join(f"<w:p>{docx_picture('rIdImg0', 914400, 914400)}</w:p>" for _ in range(n))
        cases.append(("docx-pictures", n, "docx", docx(body, [("a.png", SMALL_PNG)])))
    for side in (20_000, 100_000, 2_000_000_000):
        body = f"<w:p>{docx_picture('rIdImg0', 914400 * 4, 914400 * 4)}</w:p>"
        cases.append(("docx-picture-declared-pixels", side, "docx", docx(body, [("a.png", png(side, side))])))
    for emu in (10**10, 10**13, 2**62):
        body = f"<w:p>{docx_picture('rIdImg0', emu, emu)}</w:p>"
        cases.append(("docx-picture-extent-emu", emu, "docx", docx(body, [("a.png", SMALL_PNG)])))
    return cases


# PPTX ---------------------------------------------------------------------------


def pptx(slides: list[str], media: list[tuple[str, bytes]] | None = None, width: int = 12192000, height: int = 6858000) -> bytes:
    media = media or []
    entries: list[tuple[str, bytes | str]] = [
        ("[Content_Types].xml", content_types(
            [("/ppt/presentation.xml", "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml")]
            + [(f"/ppt/slides/slide{i + 1}.xml", "application/vnd.openxmlformats-officedocument.presentationml.slide+xml")
               for i in range(len(slides))])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "ppt/presentation.xml")])),
        ("ppt/presentation.xml", f'<p:presentation xmlns:p="{P_NS}" xmlns:r="{OFFICE_REL}"><p:sldIdLst>'
         + "".join(f'<p:sldId id="{256 + i}" r:id="rId{i + 1}"/>' for i in range(len(slides)))
         + f'</p:sldIdLst><p:sldSz cx="{width}" cy="{height}"/></p:presentation>'),
        ("ppt/_rels/presentation.xml.rels", rels([(f"rId{i + 1}", "slide", f"slides/slide{i + 1}.xml") for i in range(len(slides))])),
    ]
    slide_rels = rels([(f"rIdImg{i}", "image", f"../media/{name}") for i, (name, _) in enumerate(media)])
    for i, tree in enumerate(slides):
        entries.append((f"ppt/slides/slide{i + 1}.xml",
                        f'<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{OFFICE_REL}"><p:cSld><p:spTree>{tree}</p:spTree></p:cSld></p:sld>'))
        entries.append((f"ppt/slides/_rels/slide{i + 1}.xml.rels", slide_rels))
    entries += [(f"ppt/media/{name}", data) for name, data in media]
    return zip_bytes(entries)


def pptx_shape(i: int, text: str = "") -> str:
    x, y = (i * 9525) % 11_000_000, (i * 4762) % 6_000_000
    body = f'<p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody>' if text else ""
    return (f'<p:sp><p:nvSpPr><p:cNvPr id="{i + 2}" name="s{i}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm>'
            f'<a:off x="{x}" y="{y}"/><a:ext cx="95250" cy="95250"/></a:xfrm><a:prstGeom prst="rect"/>'
            f'<a:solidFill><a:srgbClr val="336699"/></a:solidFill></p:spPr>{body}</p:sp>')


def pptx_picture(rid: str, cx: int, cy: int) -> str:
    return (f'<p:pic><p:nvPicPr><p:cNvPr id="2" name="p"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{rid}"/>'
            f'<a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/>'
            '</a:xfrm><a:prstGeom prst="rect"/></p:spPr></p:pic>')


def pptx_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (10_000, 100_000, 300_000):
        cases.append(("pptx-shapes-on-one-slide", n, "pptx", pptx(["".join(pptx_shape(i) for i in range(n))])))
    for n in (1_000, 10_000, 50_000):
        cases.append(("pptx-text-shapes", n, "pptx", pptx(["".join(pptx_shape(i, f"label {i}") for i in range(n))])))
    for n in (10_000, 100_000, 1_000_000):
        # One run of text in a box narrower than a character: every character
        # wraps onto its own line.
        tree = (f'<p:sp><p:nvSpPr><p:cNvPr id="2" name="t"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/>'
                f'<a:ext cx="9525" cy="9525"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{"x" * n}</a:t></a:r></a:p></p:txBody></p:sp>')
        cases.append(("pptx-long-text-in-a-narrow-box", n, "pptx", pptx([tree])))
    for n in (100, 1_000, 5_000):
        cases.append(("pptx-slides", n, "pptx", pptx([pptx_shape(i, f"slide {i}") for i in range(n)])))
    for n in (1_000, 10_000, 100_000):
        paragraphs = "".join(f"<a:p><a:r><a:t>line {i}</a:t></a:r></a:p>" for i in range(n))
        tree = (f'<p:sp><p:nvSpPr><p:cNvPr id="2" name="t"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/>'
                f'<a:ext cx="9000000" cy="5000000"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/>{paragraphs}</p:txBody></p:sp>')
        cases.append(("pptx-paragraphs-in-one-shape", n, "pptx", pptx([tree])))
    for n in (10, 40, 120):
        group = ('<p:grpSp><p:nvGrpSpPr><p:cNvPr id="9" name="g"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm>'
                 '<a:off x="10" y="10"/><a:ext cx="9000000" cy="5000000"/><a:chOff x="0" y="0"/><a:chExt cx="9000000" cy="5000000"/>'
                 '</a:xfrm></p:grpSpPr>')
        tree = group * n + pptx_shape(0, "deep") + "</p:grpSp>" * n
        cases.append(("pptx-nested-groups", n, "pptx", pptx([tree])))
    for n in (100, 2_000, 20_000):
        rows = "".join("<a:tr h=\"100000\">" + "".join(f"<a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>{i}.{j}</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>"
                                                    for j in range(4)) + "</a:tr>" for i in range(n))
        tree = (f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="2" name="t"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>'
                f'<p:xfrm><a:off x="0" y="0"/><a:ext cx="9000000" cy="5000000"/></p:xfrm><a:graphic><a:graphicData '
                f'uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblGrid>'
                + '<a:gridCol w="2000000"/>' * 4 + f"</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>")
        cases.append(("pptx-table-rows", n, "pptx", pptx([tree])))
    for side in (20_000, 100_000, 2_000_000_000):
        cases.append(("pptx-picture-declared-pixels", side, "pptx",
                      pptx([pptx_picture("rIdImg0", 4_000_000, 4_000_000)], [("a.png", png(side, side))])))
    for emu in (10**10, 10**13, 2**62):
        cases.append(("pptx-picture-extent-emu", emu, "pptx", pptx([pptx_picture("rIdImg0", emu, emu)], [("a.png", SMALL_PNG)])))
    for emu in (10**10, 10**13, 2**62):
        cases.append(("pptx-slide-size-emu", emu, "pptx", pptx([pptx_shape(0, "x")], width=emu, height=emu)))
    return cases


# XLSX ---------------------------------------------------------------------------


def column(index: int) -> str:
    name = ""
    index += 1
    while index:
        index, rest = divmod(index - 1, 26)
        name = chr(65 + rest) + name
    return name


def xlsx(sheet: str, shared: list[str] | None = None, drawing: str | None = None, media: list[tuple[str, bytes]] | None = None) -> bytes:
    entries: list[tuple[str, bytes | str]] = [
        ("[Content_Types].xml", content_types([
            ("/xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"),
            ("/xl/worksheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml")])),
        ("_rels/.rels", rels([("rId1", "officeDocument", "xl/workbook.xml")])),
        ("xl/workbook.xml", f'<workbook xmlns="{S_NS}" xmlns:r="{OFFICE_REL}"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>'),
        ("xl/_rels/workbook.xml.rels", rels([("rId1", "worksheet", "worksheets/sheet1.xml")]
                                            + ([("rId2", "sharedStrings", "sharedStrings.xml")] if shared is not None else []))),
        ("xl/worksheets/sheet1.xml", sheet),
    ]
    if shared is not None:
        entries.append(("xl/sharedStrings.xml", f'<sst xmlns="{S_NS}" count="{len(shared)}" uniqueCount="{len(shared)}">'
                        + "".join(f"<si><t>{text}</t></si>" for text in shared) + "</sst>"))
    if drawing is not None:
        entries.append(("xl/worksheets/_rels/sheet1.xml.rels", rels([("rIdD", "drawing", "../drawings/drawing1.xml")])))
        entries.append(("xl/drawings/drawing1.xml", drawing))
        entries.append(("xl/drawings/_rels/drawing1.xml.rels",
                        rels([(f"rIdImg{i}", "image", f"../media/{name}") for i, (name, _) in enumerate(media or [])])))
        entries += [(f"xl/media/{name}", data) for name, data in media or []]
    return zip_bytes(entries)


def sheet(rows: str, extra: str = "", before: str = "") -> str:
    return f'<worksheet xmlns="{S_NS}" xmlns:r="{OFFICE_REL}">{before}<sheetData>{rows}</sheetData>{extra}</worksheet>'


def xlsx_picture(rid: str, cx: int, cy: int) -> str:
    return (f'<xdr:wsDr xmlns:xdr="{XDR_NS}" xmlns:a="{A_NS}" xmlns:r="{OFFICE_REL}"><xdr:absoluteAnchor><xdr:pos x="0" y="0"/>'
            f'<xdr:ext cx="{cx}" cy="{cy}"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="p"/><xdr:cNvPicPr/></xdr:nvPicPr>'
            f'<xdr:blipFill><a:blip r:embed="{rid}"/></xdr:blipFill><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/>'
            '</a:xfrm><a:prstGeom prst="rect"/></xdr:spPr></xdr:pic><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>')


def xlsx_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (10_000, 100_000, 1_000_000):
        rows_n, cols = n // 10, 10
        rows = "".join(f'<row r="{r + 1}">' + "".join(f'<c r="{column(c)}{r + 1}"><v>{r * cols + c}</v></c>' for c in range(cols)) + "</row>"
                       for r in range(rows_n))
        cases.append(("xlsx-numeric-cells", n, "xlsx", xlsx(sheet(rows))))
    for n in (10_000, 100_000, 500_000):
        rows = "".join(f'<row r="{r + 1}"><c r="A{r + 1}" t="s"><v>{r}</v></c></row>' for r in range(n))
        cases.append(("xlsx-shared-strings", n, "xlsx", xlsx(sheet(rows), [f"text number {i}" for i in range(n)])))
    for n in (1_000, 16_384):
        rows = '<row r="1">' + "".join(f'<c r="{column(c)}1"><v>{c}</v></c>' for c in range(n)) + "</row>"
        cases.append(("xlsx-one-wide-row", n, "xlsx", xlsx(sheet(rows))))
    for n in (1_000, 10_000, 100_000):
        merges = "".join(f'<mergeCell ref="A{2 * i + 1}:C{2 * i + 2}"/>' for i in range(n))
        rows = "".join(f'<row r="{2 * i + 1}"><c r="A{2 * i + 1}"><v>{i}</v></c></row>' for i in range(n))
        cases.append(("xlsx-merged-ranges", n, "xlsx", xlsx(sheet(rows, f'<mergeCells count="{n}">{merges}</mergeCells>'))))
    for n in (1_000, 10_000, 50_000):
        # Text that runs on into empty cells, beside a merged range on every row.
        merges = "".join(f'<mergeCell ref="E{r + 1}:F{r + 1}"/>' for r in range(n))
        rows = "".join(f'<row r="{r + 1}"><c r="A{r + 1}" t="inlineStr"><is><t>{"long text " * 8}</t></is></c>'
                       f'<c r="E{r + 1}"><v>{r}</v></c></row>' for r in range(n))
        cases.append(("xlsx-text-beside-merged-ranges", n, "xlsx", xlsx(sheet(rows, f'<mergeCells count="{n}">{merges}</mergeCells>'))))
    for n in (1_000, 10_000, 100_000):
        rows = "".join(f'<row r="{r + 1}"><c r="A{r + 1}" t="inlineStr"><is><t>{"long text " * 20}</t></is></c></row>' for r in range(n))
        cases.append(("xlsx-overflowing-text", n, "xlsx", xlsx(sheet(rows))))
    for n in (100, 5_000, 50_000):
        anchors = "".join(
            f'<xdr:absoluteAnchor><xdr:pos x="{(i % 100) * 95250}" y="{(i // 100) * 95250}"/><xdr:ext cx="90000" cy="90000"/>'
            f'<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="{i + 2}" name="s"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"/>'
            '<a:solidFill><a:srgbClr val="336699"/></a:solidFill></xdr:spPr></xdr:sp><xdr:clientData/></xdr:absoluteAnchor>'
            for i in range(n))
        drawing = f'<xdr:wsDr xmlns:xdr="{XDR_NS}" xmlns:a="{A_NS}" xmlns:r="{OFFICE_REL}">{anchors}</xdr:wsDr>'
        cases.append(("xlsx-drawing-shapes", n, "xlsx",
                      xlsx(sheet('<row r="1"><c r="A1"><v>1</v></c></row>', '<drawing r:id="rIdD"/>'), drawing=drawing)))
    for side in (20_000, 100_000, 2_000_000_000):
        cases.append(("xlsx-picture-declared-pixels", side, "xlsx",
                      xlsx(sheet('<row r="1"><c r="A1"><v>1</v></c></row>', '<drawing r:id="rIdD"/>'),
                           drawing=xlsx_picture("rIdImg0", 4_000_000, 4_000_000), media=[("a.png", png(side, side))])))
    for emu in (10**10, 10**13, 2**62):
        cases.append(("xlsx-picture-extent-emu", emu, "xlsx",
                      xlsx(sheet('<row r="1"><c r="A1"><v>1</v></c></row>', '<drawing r:id="rIdD"/>'),
                           drawing=xlsx_picture("rIdImg0", emu, emu), media=[("a.png", SMALL_PNG)])))
    for width in (1_000, 1_000_000, 10**300):
        cols = f'<cols><col min="1" max="3" width="{width}" customWidth="1"/></cols>'
        rows = '<row r="1" ht="409"><c r="A1"><v>1</v></c><c r="C1"><v>3</v></c></row>'
        cases.append(("xlsx-column-width", min(width, 10**18), "xlsx", xlsx(sheet(rows, before=cols))))
    return cases


# DXF ----------------------------------------------------------------------------


def dxf(entities: list[str], blocks: list[str] | None = None) -> bytes:
    parts = ["0\nSECTION\n2\nHEADER\n0\nENDSEC\n"]
    if blocks:
        parts.append("0\nSECTION\n2\nBLOCKS\n" + "".join(blocks) + "0\nENDSEC\n")
    parts.append("0\nSECTION\n2\nENTITIES\n" + "".join(entities) + "0\nENDSEC\n0\nEOF\n")
    return "".join(parts).encode()


def dxf_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (50_000, 200_000, 500_000):
        lines = [f"0\nLINE\n8\n0\n10\n{i % 1000}\n20\n{i // 1000}\n11\n{i % 1000 + 0.5}\n21\n{i // 1000 + 0.5}\n" for i in range(n)]
        cases.append(("dxf-lines", n, "dxf", dxf(lines)))
    for n in (10_000, 100_000, 1_000_000):
        vertices = "".join(f"10\n{i % 1000}\n20\n{i / 1000}\n" for i in range(n))
        cases.append(("dxf-polyline-vertices", n, "dxf", dxf([f"0\nLWPOLYLINE\n8\n0\n90\n{n}\n70\n0\n{vertices}"])))
    for n in (10_000, 100_000, 400_000):
        texts = [f"0\nTEXT\n8\n0\n10\n{i % 500}\n20\n{i // 500}\n40\n0.5\n1\nlabel {i}\n" for i in range(n)]
        cases.append(("dxf-texts", n, "dxf", dxf(texts)))
    for n in (16, 1_000, 100_000):
        blocks = [f"0\nBLOCK\n8\n0\n2\nB{i}\n70\n0\n10\n0\n20\n0\n"
                  + (f"0\nINSERT\n8\n0\n2\nB{i + 1}\n10\n1\n20\n0\n" if i + 1 < n else "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n")
                  + "0\nENDBLK\n" for i in range(n)]
        cases.append(("dxf-block-chain-depth", n, "dxf", dxf(["0\nINSERT\n8\n0\n2\nB0\n10\n0\n20\n0\n"], blocks)))
    for n in (1_000, 50_000, 200_000):
        # One block inserted many times, each a 100-line block.
        block = "0\nBLOCK\n8\n0\n2\nB\n70\n0\n10\n0\n20\n0\n" + "".join(
            f"0\nLINE\n8\n0\n10\n{i}\n20\n0\n11\n{i}\n21\n1\n" for i in range(100)) + "0\nENDBLK\n"
        inserts = [f"0\nINSERT\n8\n0\n2\nB\n10\n{i % 300 * 2}\n20\n{i // 300 * 2}\n" for i in range(n)]
        cases.append(("dxf-inserts-of-a-100-line-block", n, "dxf", dxf(inserts, [block])))
    for n in (1_000, 100_000, 1_000_000):
        loop = "".join(f"10\n{i % 1000}\n20\n{(i // 1000) % 1000}\n" for i in range(n))
        hatch = f"0\nHATCH\n8\n0\n2\nSOLID\n70\n1\n91\n1\n92\n2\n72\n1\n73\n1\n93\n{n}\n{loop}97\n0\n75\n0\n76\n1\n98\n0\n"
        cases.append(("dxf-hatch-vertices", n, "dxf", dxf([hatch])))
    return cases


# GraphML ------------------------------------------------------------------------


def graphml(body: str) -> bytes:
    return (f'<?xml version="1.0"?><graphml xmlns="http://graphml.graphdrawing.org/xmlns">'
            f'<key id="l" for="node" attr.name="label" attr.type="string"/><graph id="G" edgedefault="directed">{body}</graph></graphml>').encode()


def graphml_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (1_000, 10_000, 100_000):
        nodes = "".join(f'<node id="n{i}"><data key="l">node {i}</data></node>' for i in range(n))
        edges = "".join(f'<edge source="n{i}" target="n{i + 1}"/>' for i in range(n - 1))
        cases.append(("graphml-chain", n, "graphml", graphml(nodes + edges)))
    for n in (10_000, 100_000, 200_000):
        nodes = "".join(f'<node id="n{i}"/>' for i in range(200))
        edges = "".join(f'<edge source="n{i % 200}" target="n{(i * 7 + 3) % 200}"/>' for i in range(n))
        cases.append(("graphml-dense-edges-200-nodes", n, "graphml", graphml(nodes + edges)))
    for n in (1_000, 10_000, 100_000):
        nodes = "".join(f'<node id="n{i}"/>' for i in range(n))
        edges = "".join(f'<edge source="n0" target="n{i}"/>' for i in range(1, n))
        cases.append(("graphml-star", n, "graphml", graphml(nodes + edges)))
    for n in (16, 60, 120):
        nested = "".join(f'<node id="d{i}"><graph id="g{i}">' for i in range(n)) + '<node id="leaf"/>' + "</graph></node>" * n
        cases.append(("graphml-nested-graphs", n, "graphml", graphml(nested)))
    return cases


# Excalidraw ---------------------------------------------------------------------


def excalidraw(elements: list[dict], files: dict | None = None) -> bytes:
    return json.dumps({"type": "excalidraw", "version": 2, "source": "stress", "elements": elements,
                       "appState": {"viewBackgroundColor": "#ffffff"}, "files": files or {}}).encode()


def element(i: int, kind: str = "rectangle", **extra) -> dict:
    base = {"id": f"e{i}", "type": kind, "x": (i % 300) * 20, "y": (i // 300) * 20, "width": 15, "height": 15, "angle": 0,
            "strokeColor": "#1e1e1e", "backgroundColor": "#a5d8ff", "fillStyle": "solid", "strokeWidth": 1, "strokeStyle": "solid",
            "roughness": 1, "opacity": 100, "groupIds": [], "seed": i + 1, "version": 1, "isDeleted": False}
    base.update(extra)
    return base


def excalidraw_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (10_000, 100_000, 300_000):
        cases.append(("excalidraw-rectangles", n, "excalidraw", excalidraw([element(i) for i in range(n)])))
    for n in (10_000, 1_000_000, 10_000_000):
        cases.append(("excalidraw-one-long-text", n, "excalidraw",
                      excalidraw([element(0, "text", text="x" * n, fontSize=12, fontFamily=1, width=5, height=5)])))
    for n in (1_000, 20_000, 100_000):
        cases.append(("excalidraw-texts", n, "excalidraw",
                      excalidraw([element(i, "text", text=f"label {i}", fontSize=12, fontFamily=1) for i in range(n)])))
    for n in (10_000, 300_000, 2_000_000):
        points = [[i % 1000, (i // 1000) % 1000] for i in range(n)]
        cases.append(("excalidraw-freedraw-points", n, "excalidraw", excalidraw([element(0, "freedraw", points=points, width=1000, height=1000)])))
    for n in (100, 10_000, 100_000):
        cases.append(("excalidraw-group-ids-per-element", n, "excalidraw",
                      excalidraw([element(i, groupIds=[f"g{j}" for j in range(n)]) for i in range(10)])))
    for n in (100, 1_000, 5_000):
        cases.append(("excalidraw-elements-x-group-depth", n, "excalidraw",
                      excalidraw([element(i, groupIds=[f"g{j}" for j in range(i % 50)]) for i in range(n)])))
    for side in (20_000, 100_000, 2_000_000_000):
        url = "data:image/png;base64," + base64.b64encode(png(side, side)).decode()
        cases.append(("excalidraw-image-declared-pixels", side, "excalidraw",
                      excalidraw([element(0, "image", fileId="f", width=400, height=400)],
                                 {"f": {"id": "f", "mimeType": "image/png", "dataURL": url, "created": 1}})))
    for size in (10**6, 10**9, 10**300):
        cases.append(("excalidraw-element-size", min(size, 10**18), "excalidraw",
                      excalidraw([element(0, width=size, height=size), element(1)])))
    return cases


# SVG ----------------------------------------------------------------------------


def svg_cases() -> list[tuple[str, int, str, bytes]]:
    cases = []
    for n in (10_000, 100_000, 500_000):
        shapes = "".join(f'<rect x="{i % 1000}" y="{i // 1000}" width="1" height="1" fill="#369"/>' for i in range(n))
        cases.append(("svg-rects", n, "svg", f'<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000">{shapes}</svg>'.encode()))
    for n in (100, 1_000, 10_000):
        groups = '<g transform="translate(0.01 0.01)">' * n + '<rect width="10" height="10"/>' + "</g>" * n
        cases.append(("svg-nested-groups", n, "svg", f'<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{groups}</svg>'.encode()))
    for n in (10_000, 1_000_000, 5_000_000):
        d = "M0 0" + "".join(f" L{i % 1000} {(i // 1000) % 1000}" for i in range(n))
        cases.append(("svg-path-segments", n, "svg", f'<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000"><path d="{d}"/></svg>'.encode()))
    for side in (20_000, 100_000, 2_000_000_000):
        url = "data:image/png;base64," + base64.b64encode(png(side, side)).decode()
        cases.append(("svg-image-declared-pixels", side, "svg",
                      f'<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="{url}" width="100" height="100"/></svg>'.encode()))
    return cases


FAMILIES = {
    "docx": docx_cases,
    "pptx": pptx_cases,
    "xlsx": xlsx_cases,
    "dxf": dxf_cases,
    "graphml": graphml_cases,
    "excalidraw": excalidraw_cases,
    "svg": svg_cases,
}


def generate(out: Path, only: list[str]) -> None:
    out.mkdir(parents=True, exist_ok=True)
    total = 0
    for family in only:
        for name, size, ext, data in FAMILIES[family]():
            path = out / family / f"{name}--{size}.{ext}"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            total += len(data)
            print(f"{path.relative_to(out)}\t{len(data)}", flush=True)
    print(f"wrote {total / 2**20:.1f} MiB", file=sys.stderr)


# --- runner ---------------------------------------------------------------------


def rss_mib(pid: int) -> float:
    try:
        output = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
        return int(output) / 1024 if output else 0.0
    except (OSError, ValueError):
        return 0.0


def run_one(binary: Path, path: Path, work: Path, timeout: float, max_rss_mib: float) -> dict:
    outdir = work / path.stem
    subprocess.run(["rm", "-rf", str(outdir)])
    outdir.mkdir(parents=True)
    start = time.monotonic()
    proc = subprocess.Popen([str(binary), str(path), "--output", str(outdir)], stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, start_new_session=True)
    stderr_chunks: list[bytes] = []
    reader = threading.Thread(target=lambda: stderr_chunks.append(proc.stderr.read()), daemon=True)
    reader.start()
    killed = {"reason": ""}
    done = threading.Event()

    def watchdog() -> None:
        while not done.wait(0.2):
            if time.monotonic() - start > timeout:
                killed["reason"] = "timeout"
            elif rss_mib(proc.pid) > max_rss_mib:
                killed["reason"] = "rss-cap"
            if killed["reason"]:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                return

    guard = threading.Thread(target=watchdog, daemon=True)
    guard.start()
    _, status, usage = os.wait4(proc.pid, 0)
    proc.returncode = os.waitstatus_to_exitcode(status)
    done.set()
    elapsed = time.monotonic() - start
    reader.join(timeout=5)
    stderr = b"".join(stderr_chunks).decode("utf-8", "replace").strip()
    # ru_maxrss is bytes on macOS and KiB on Linux.
    peak = usage.ru_maxrss / (2**20 if sys.platform == "darwin" else 2**10)
    pages, warnings, out_bytes = 0, [], 0
    report = outdir / "conversion.json"
    if report.exists():
        data = json.loads(report.read_text())
        pages = data.get("page_count", 0)
        warnings = list(dict.fromkeys(data.get("warnings", []) + [w for page in data.get("pages", []) for w in page.get("warnings", [])]))
    for file in outdir.iterdir():
        out_bytes += file.stat().st_size
    subprocess.run(["rm", "-rf", str(outdir)])
    if killed["reason"]:
        outcome = killed["reason"]
    elif proc.returncode < 0 or proc.returncode > 128 or "panicked" in stderr:
        outcome = "crash"
    elif proc.returncode != 0:
        outcome = "error"
    else:
        outcome = "warning" if warnings else "ok"
    message = warnings[0] if outcome == "warning" else (stderr.splitlines()[-1] if stderr and outcome != "ok" else "")
    return {"input": str(path), "bytes": path.stat().st_size, "outcome": outcome, "seconds": round(elapsed, 2),
            "peak_rss_mib": round(peak, 1), "pages": pages, "output_mib": round(out_bytes / 2**20, 2), "message": message[:240]}


def run(directory: Path, binary: Path, timeout: float, max_rss_mib: float, report: Path | None, filter_text: str) -> None:
    inputs = sorted(path for path in directory.rglob("*") if path.is_file() and filter_text in str(path))
    work = directory.parent / (directory.name + "-out")
    work.mkdir(exist_ok=True)
    rows = []
    for path in inputs:
        row = run_one(binary, path, work, timeout, max_rss_mib)
        rows.append(row)
        print("\t".join(str(row[key]) for key in ("input", "outcome", "seconds", "peak_rss_mib", "pages", "output_mib", "message")), flush=True)
    subprocess.run(["rm", "-rf", str(work)])
    if report:
        with report.open("w") as handle:
            keys = list(rows[0]) if rows else []
            handle.write("\t".join(keys) + "\n")
            for row in rows:
                handle.write("\t".join(str(row[key]).replace("\t", " ").replace("\n", " ") for key in keys) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    gen = sub.add_parser("generate")
    gen.add_argument("out", type=Path)
    gen.add_argument("--only", nargs="*", choices=sorted(FAMILIES), default=sorted(FAMILIES))
    runner = sub.add_parser("run")
    runner.add_argument("dir", type=Path)
    runner.add_argument("--bin", type=Path, required=True)
    runner.add_argument("--timeout", type=float, default=180)
    runner.add_argument("--max-rss-mib", type=float, default=6144)
    runner.add_argument("--report", type=Path)
    runner.add_argument("--filter", default="")
    args = parser.parse_args()
    if args.command == "generate":
        generate(args.out, args.only)
    else:
        run(args.dir, args.bin, args.timeout, args.max_rss_mib, args.report, args.filter)


if __name__ == "__main__":
    main()
