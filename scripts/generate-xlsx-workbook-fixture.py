#!/usr/bin/env python3
"""Write tests/fixtures/xlsx_workbook_fidelity.xlsx: one workbook per XLSX drawing case.

Everything in the package is generated here with the standard library: the
pictures are drawn pixel by pixel (PNG, a DC-only baseline JPEG, an
uncompressed GIF), the metafiles are assembled record by record, and the XML
follows what Excel itself writes, including the `<xdr:style>` block Excel puts
on every default shape. The output is byte-for-byte reproducible, which
`tests/test_xlsx_fixture_generation.py` checks.

Sheets, in workbook order:

1. Summary     landscape A4; formulas that read other sheets, with cached
               values; a text box, a default-styled shape, a grouped
               shape that was resized, a flipped arrow connector, an Excel
               2016 chart (chartex) with its fallback; a header picture; a
               background picture.
2. Pictures    portrait Letter; PNG (one-cell), JPEG (two-cell), GIF
               (absolute), a cropped PNG, a rotated and a flipped PNG, EMF,
               WMF, an SVG picture with its PNG fallback, and a chart.
3. Revenue     a chart sheet (xl/chartsheets).
4. Hidden      state="hidden".
5. Archive     state="veryHidden".
6. Gallery     Excel 365 pictures placed in cells (xl/richData) and an
               IMAGE() web picture.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import struct
import sys
import zipfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "tests/fixtures/xlsx_workbook_fidelity.xlsx"
MANIFEST = ROOT / "tests/fixtures/xlsx_workbook.provenance.json"

R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG = "http://schemas.openxmlformats.org/package/2006/relationships"
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
XDR = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
C = "http://schemas.openxmlformats.org/drawingml/2006/chart"
XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

RED, GREEN, BLUE, YELLOW = (220, 40, 40), (40, 170, 70), (40, 80, 220), (240, 200, 30)


# --------------------------------------------------------------------------
# Pictures
# --------------------------------------------------------------------------


def quadrant(x: int, y: int, width: int, height: int) -> tuple[int, int, int]:
    """Red top-left, green top-right, blue bottom-left, yellow bottom-right."""
    left, top = x < width // 2, y < height // 2
    return {(True, True): RED, (False, True): GREEN, (True, False): BLUE, (False, False): YELLOW}[
        (left, top)
    ]


def png_bytes(width: int, height: int, pixel) -> bytes:
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw.extend(pixel(x, y))

    def chunk(kind: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + kind
            + payload
            + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def quadrant_png(width: int = 80, height: int = 60) -> bytes:
    return png_bytes(width, height, lambda x, y: quadrant(x, y, width, height))


def solid_png(color: tuple[int, int, int], width: int = 16, height: int = 16) -> bytes:
    return png_bytes(width, height, lambda x, y: color)


# Standard DC Huffman tables (ITU T.81 Annex K.3).
DC_LUMA_BITS = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]
DC_CHROMA_BITS = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0]
DC_VALUES = list(range(12))


def huffman_codes(bits: list[int], values: list[int]) -> dict[int, tuple[int, int]]:
    codes, code, index = {}, 0, 0
    for length, count in enumerate(bits, start=1):
        for _ in range(count):
            codes[values[index]] = (code, length)
            code += 1
            index += 1
        code <<= 1
    return codes


def jpeg_bytes(blocks: list[list[tuple[int, int, int]]]) -> bytes:
    """A baseline JPEG whose 8x8 blocks are each one flat colour.

    With every AC coefficient zero, each block is a DC difference and an
    end-of-block code, so this is a complete encoder for flat-colour tiles.
    """

    rows, columns = len(blocks), len(blocks[0])
    luma_codes = huffman_codes(DC_LUMA_BITS, DC_VALUES)
    chroma_codes = huffman_codes(DC_CHROMA_BITS, DC_VALUES)
    # Each AC table holds only end-of-block (symbol 0x00): code 0 for
    # luminance, code 00 for chrominance.
    eob = [(0b0, 1), (0b00, 2), (0b00, 2)]
    bits_out: list[int] = []

    def emit(code: int, length: int) -> None:
        for shift in range(length - 1, -1, -1):
            bits_out.append((code >> shift) & 1)

    previous = [0, 0, 0]
    for row in blocks:
        for red, green, blue in row:
            y = 0.299 * red + 0.587 * green + 0.114 * blue
            cb = -0.168736 * red - 0.331264 * green + 0.5 * blue + 128
            cr = 0.5 * red - 0.418688 * green - 0.081312 * blue + 128
            for component, value in enumerate((y, cb, cr)):
                dc = round(8 * (value - 128) / 8)  # quantiser 8 keeps categories small
                diff = dc - previous[component]
                previous[component] = dc
                magnitude = abs(diff)
                category = magnitude.bit_length()
                code, length = (luma_codes if component == 0 else chroma_codes)[category]
                emit(code, length)
                if category:
                    emit(diff if diff > 0 else diff + (1 << category) - 1, category)
                emit(*eob[component])
    while len(bits_out) % 8:
        bits_out.append(1)
    scan = bytearray()
    for index in range(0, len(bits_out), 8):
        byte = int("".join(map(str, bits_out[index : index + 8])), 2)
        scan.append(byte)
        if byte == 0xFF:
            scan.append(0x00)

    def segment(marker: int, payload: bytes) -> bytes:
        return struct.pack(">BBH", 0xFF, marker, len(payload) + 2) + payload

    quant = bytes([8] * 64)
    dht = b""
    for table_class, table_id, bits, values in (
        (0, 0, DC_LUMA_BITS, DC_VALUES),
        (0, 1, DC_CHROMA_BITS, DC_VALUES),
        (1, 0, [1] + [0] * 15, [0x00]),
        (1, 1, [0, 1] + [0] * 14, [0x00]),
    ):
        dht += bytes([(table_class << 4) | table_id]) + bytes(bits) + bytes(values)
    return (
        b"\xff\xd8"
        + segment(0xDB, b"\x00" + quant + b"\x01" + quant)
        + segment(
            0xC0,
            struct.pack(">BHHB", 8, rows * 8, columns * 8, 3)
            + bytes([1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]),
        )
        + segment(0xC4, dht)
        + segment(0xDA, bytes([3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]))
        + bytes(scan)
        + b"\xff\xd9"
    )


def gif_bytes(width: int, height: int, pixel, palette: list[tuple[int, int, int]]) -> bytes:
    """An uncompressed GIF: a clear code before every pixel keeps codes 3 bits wide."""

    clear, end = 4, 5
    codes: list[int] = []
    for y in range(height):
        for x in range(width):
            codes.extend((clear, pixel(x, y)))
    codes.append(end)
    packed, accumulator, count = bytearray(), 0, 0
    for code in codes:
        accumulator |= code << count
        count += 3
        while count >= 8:
            packed.append(accumulator & 0xFF)
            accumulator >>= 8
            count -= 8
    if count:
        packed.append(accumulator & 0xFF)
    blocks = b"".join(
        bytes([len(packed[index : index + 255])]) + bytes(packed[index : index + 255])
        for index in range(0, len(packed), 255)
    )
    table = b"".join(bytes(color) for color in palette[:4])
    return (
        b"GIF89a"
        + struct.pack("<HHBBB", width, height, 0xF1, 0, 0)
        + table
        + b"\x2c"
        + struct.pack("<HHHHB", 0, 0, width, height, 0)
        + b"\x02"
        + blocks
        + b"\x00\x3b"
    )


def colorref(color: tuple[int, int, int]) -> int:
    red, green, blue = color
    return red | (green << 8) | (blue << 16)


def emf_bytes() -> bytes:
    """An EMF with two filled rectangles: blue on the left, red on the right."""

    records = []

    def record(kind: int, payload: bytes) -> None:
        records.append(struct.pack("<II", kind, 8 + len(payload)) + payload)

    for handle, color in ((1, BLUE), (2, RED)):
        record(39, struct.pack("<IIII", handle, 0, colorref(color), 0))  # CREATEBRUSHINDIRECT
    record(37, struct.pack("<I", 1))  # SELECTOBJECT
    record(43, struct.pack("<iiii", 0, 0, 99, 99))  # RECTANGLE
    record(37, struct.pack("<I", 2))
    record(43, struct.pack("<iiii", 100, 0, 199, 99))
    record(14, struct.pack("<III", 0, 16, 20))  # EOF
    body = b"".join(records)
    header_size = 88
    total = header_size + len(body)
    header = struct.pack(
        "<II iiii iiii I I I I HH I I I ii ii",
        1,
        header_size,
        0, 0, 199, 99,
        0, 0, 5292, 2646,
        0x464D4520,
        0x10000,
        total,
        len(records) + 1,
        3, 0,
        0, 0, 0,
        1024, 768,
        271, 203,
    )
    return header + body


def wmf_bytes() -> bytes:
    """A placeable WMF with one green rectangle."""

    records = []

    def record(function: int, words: list[int]) -> None:
        payload = struct.pack(f"<{len(words)}H", *words)
        records.append(struct.pack("<IH", 3 + len(words), function) + payload)

    ref = colorref(GREEN)
    record(0x02FC, [0, ref & 0xFFFF, ref >> 16, 0])  # CREATEBRUSHINDIRECT
    record(0x012D, [0])  # SELECTOBJECT
    record(0x041B, [100, 200, 0, 0])  # RECTANGLE bottom, right, top, left
    record(0x0000, [])  # EOF
    body = b"".join(records)
    size_words = (18 + len(body)) // 2
    largest = max(len(item) for item in records) // 2
    header = struct.pack("<HHHIHIH", 1, 9, 0x0300, size_words, 1, largest, 0)
    placeable = struct.pack("<IHhhhhHI", 0x9AC6CDD7, 0, 0, 0, 200, 100, 1440, 0)
    checksum = 0
    for (word,) in struct.iter_unpack("<H", placeable):
        checksum ^= word
    return placeable + struct.pack("<H", checksum) + header + body


SVG_PICTURE = (
    '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60" viewBox="0 0 120 60">'
    '<rect width="120" height="60" rx="10" fill="#7a3db8"/>'
    '<circle cx="30" cy="30" r="18" fill="#ffffff"/></svg>'
).encode()


# --------------------------------------------------------------------------
# Packaging
# --------------------------------------------------------------------------


def relationships(*items: tuple[str, str, str] | tuple[str, str, str, str]) -> bytes:
    body = ""
    for item in items:
        identifier, kind, target = item[:3]
        mode = f' TargetMode="{item[3]}"' if len(item) > 3 else ""
        body += f'<Relationship Id="{identifier}" Type="{kind}" Target="{target}"{mode}/>'
    return (XML_HEAD + f'<Relationships xmlns="{PKG}">{body}</Relationships>').encode()


def emu(points: float) -> int:
    return round(points * 12700)


def marker(tag: str, column: int, row: int, column_offset: float = 0, row_offset: float = 0) -> str:
    return (
        f"<xdr:{tag}><xdr:col>{column}</xdr:col><xdr:colOff>{emu(column_offset)}</xdr:colOff>"
        f"<xdr:row>{row}</xdr:row><xdr:rowOff>{emu(row_offset)}</xdr:rowOff></xdr:{tag}>"
    )


def picture(
    identifier: int,
    name: str,
    relationship: str,
    x: float,
    y: float,
    width: float,
    height: float,
    *,
    crop: str = "",
    xfrm_attributes: str = "",
    blip_extension: str = "",
    description: str = "",
) -> str:
    descr = f' descr="{description}"' if description else ""
    return (
        f'<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{identifier}" name="{name}"{descr}/>'
        '<xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr>'
        f'<xdr:blipFill><a:blip r:embed="{relationship}">{blip_extension}</a:blip>{crop}'
        "<a:stretch><a:fillRect/></a:stretch></xdr:blipFill>"
        f"<xdr:spPr><a:xfrm{xfrm_attributes}><a:off x=\"{emu(x)}\" y=\"{emu(y)}\"/>"
        f'<a:ext cx="{emu(width)}" cy="{emu(height)}"/></a:xfrm>'
        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>'
    )


# The block Excel attaches to a shape inserted with its default style.
EXCEL_SHAPE_STYLE = (
    '<xdr:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr>'
    '</a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef>'
    '<a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef>'
    '<a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></xdr:style>'
)


def shape(
    identifier: int,
    name: str,
    x: float,
    y: float,
    width: float,
    height: float,
    *,
    preset: str = "rect",
    fill: str = "",
    line: str = "",
    text: str = "",
    text_box: bool = False,
    styled: bool = False,
) -> str:
    non_visual = '<xdr:cNvSpPr txBox="1"/>' if text_box else "<xdr:cNvSpPr/>"
    body = ""
    if text:
        body = (
            '<xdr:txBody><a:bodyPr vertOverflow="clip" horzOverflow="clip" wrap="square" '
            'rtlCol="0" anchor="t"/><a:lstStyle/>'
            + "".join(
                f'<a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>{line_text}</a:t></a:r></a:p>'
                for line_text in text.split("\n")
            )
            + "</xdr:txBody>"
        )
    return (
        f'<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{identifier}" name="{name}"/>'
        f"{non_visual}</xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x=\"{emu(x)}\" y=\"{emu(y)}\"/>"
        f'<a:ext cx="{emu(width)}" cy="{emu(height)}"/></a:xfrm>'
        f'<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{fill}{line}</xdr:spPr>'
        f"{EXCEL_SHAPE_STYLE if styled else ''}{body}</xdr:sp>"
    )


def solid(color: str) -> str:
    return f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>'


def two_cell(start: tuple[int, int], end: tuple[int, int], content: str) -> str:
    return (
        '<xdr:twoCellAnchor editAs="oneCell">'
        + marker("from", *start)
        + marker("to", *end)
        + content
        + "<xdr:clientData/></xdr:twoCellAnchor>"
    )


def one_cell(start: tuple[int, int], width: float, height: float, content: str) -> str:
    return (
        "<xdr:oneCellAnchor>"
        + marker("from", *start)
        + f'<xdr:ext cx="{emu(width)}" cy="{emu(height)}"/>'
        + content
        + "<xdr:clientData/></xdr:oneCellAnchor>"
    )


def absolute(x: float, y: float, width: float, height: float, content: str) -> str:
    return (
        f'<xdr:absoluteAnchor><xdr:pos x="{emu(x)}" y="{emu(y)}"/>'
        f'<xdr:ext cx="{emu(width)}" cy="{emu(height)}"/>'
        + content
        + "<xdr:clientData/></xdr:absoluteAnchor>"
    )


def chart_frame(identifier: int, name: str, relationship: str) -> str:
    return (
        f'<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{identifier}" '
        f'name="{name}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>'
        '<xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm>'
        f'<a:graphic><a:graphicData uri="{C}"><c:chart xmlns:c="{C}" r:id="{relationship}"/>'
        "</a:graphicData></a:graphic></xdr:graphicFrame>"
    )


def drawing(anchors: list[str]) -> bytes:
    return (
        XML_HEAD
        + f'<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:r="{R}">'
        + "".join(anchors)
        + "</xdr:wsDr>"
    ).encode()


def bar_chart(title: str, categories: list[str], values: list[float], sheet: str) -> bytes:
    points = "".join(
        f'<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>' for index, value in enumerate(categories)
    )
    numbers = "".join(
        f'<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>' for index, value in enumerate(values)
    )
    last = len(values) + 1
    return (
        XML_HEAD
        + f'<c:chartSpace xmlns:c="{C}" xmlns:a="{A}" xmlns:r="{R}"><c:chart>'
        f"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{title}</a:t></a:r></a:p></c:rich>"
        '</c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/><c:plotArea>'
        '<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>'
        '<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:v>Revenue</c:v></c:tx>'
        '<c:spPr><a:solidFill><a:srgbClr val="2F6DB5"/></a:solidFill></c:spPr>'
        f"<c:cat><c:strRef><c:f>{sheet}!$A$2:$A${last}</c:f><c:strCache>"
        f'<c:ptCount val="{len(categories)}"/>{points}</c:strCache></c:strRef></c:cat>'
        f"<c:val><c:numRef><c:f>{sheet}!$B$2:$B${last}</c:f><c:numCache><c:formatCode>General"
        f'</c:formatCode><c:ptCount val="{len(values)}"/>{numbers}</c:numCache></c:numRef></c:val>'
        '</c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart>'
        '<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling>'
        '<c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>'
        '<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling>'
        '<c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>'
        '</c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>'
    ).encode()


class Strings:
    def __init__(self) -> None:
        self.items: list[str] = []

    def cell(self, reference: str, value: str, style: int = 0) -> str:
        if value not in self.items:
            self.items.append(value)
        style_attribute = f' s="{style}"' if style else ""
        return f'<c r="{reference}"{style_attribute} t="s"><v>{self.items.index(value)}</v></c>'

    def xml(self) -> bytes:
        body = "".join(f"<si><t>{item}</t></si>" for item in self.items)
        return (
            XML_HEAD
            + f'<sst xmlns="{MAIN}" count="{len(self.items)}" uniqueCount="{len(self.items)}">'
            + body
            + "</sst>"
        ).encode()


def number(reference: str, value: float, formula: str = "", style: int = 0) -> str:
    formula_xml = f"<f>{formula}</f>" if formula else ""
    style_attribute = f' s="{style}"' if style else ""
    return f'<c r="{reference}"{style_attribute}>{formula_xml}<v>{value}</v></c>'


def worksheet(
    rows: list[str],
    *,
    columns: str = "",
    page_setup: str,
    extra: str = "",
    header_footer: str = "",
) -> bytes:
    cols = f"<cols>{columns}</cols>" if columns else ""
    body = "".join(rows)
    return (
        XML_HEAD
        + f'<worksheet xmlns="{MAIN}" xmlns:r="{R}"><sheetViews><sheetView workbookViewId="0"/>'
        f"</sheetViews><sheetFormatPr defaultRowHeight=\"15\"/>{cols}<sheetData>{body}</sheetData>"
        '<pageMargins left="0.5" right="0.5" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>'
        f"{page_setup}{header_footer}{extra}</worksheet>"
    ).encode()


def row(number_: int, *cells: str, height: float | None = None) -> str:
    height_xml = f' ht="{height}" customHeight="1"' if height else ""
    return f'<row r="{number_}"{height_xml}>{"".join(cells)}</row>'


def build() -> dict[str, bytes]:
    strings = Strings()
    s = strings.cell
    entries: dict[str, bytes] = {}

    # ---- Hidden and very hidden data -------------------------------------
    entries["xl/worksheets/sheet4.xml"] = worksheet(
        [row(1, s("A1", "Hidden rate"), number("B1", 0.25))],
        page_setup='<pageSetup orientation="portrait"/>',
    )
    entries["xl/worksheets/sheet5.xml"] = worksheet(
        [row(1, s("A1", "Archived total"), number("B1", 1200))],
        page_setup='<pageSetup orientation="portrait"/>',
    )

    # ---- Pictures --------------------------------------------------------
    pictures = [
        row(1, s("A1", "Pictures", 1), height=20),
        row(2, s("A2", "PNG one-cell")),
        row(9, s("A9", "JPEG two-cell")),
        row(16, s("A16", "Cropped PNG")),
        row(23, s("A23", "Rotated and flipped")),
        row(30, s("A30", "EMF, WMF and SVG")),
        row(37, s("A37", "Region"), s("B37", "Revenue")),
        row(38, s("A38", "North"), number("B38", 120)),
        row(39, s("A39", "South"), number("B39", 80)),
        row(40, s("A40", "West"), number("B40", 150)),
    ]
    entries["xl/worksheets/sheet2.xml"] = worksheet(
        pictures,
        columns='<col min="1" max="1" width="20" customWidth="1"/>',
        page_setup='<pageSetup paperSize="1" orientation="portrait"/>',
        extra='<drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet2.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing2.xml")
    )
    svg_extension = (
        '<a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}">'
        '<asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" '
        'r:embed="rId8"/></a:ext></a:extLst>'
    )
    # Positions below are in points from the sheet origin. Column A is
    # 20 characters (145 pt), the others 48 pt; every row is 15 pt.
    entries["xl/drawings/drawing2.xml"] = drawing(
        [
            one_cell((1, 1), 80, 60, picture(2, "PNG picture", "rId1", 145, 15, 80, 60,
                                            description="Quadrant PNG")),
            two_cell((1, 8), (3, 13), picture(3, "JPEG picture", "rId2", 145, 120, 96, 75)),
            absolute(400, 30, 60, 60, picture(4, "GIF picture", "rId3", 400, 30, 60, 60)),
            two_cell(
                (1, 15),
                (2, 19),
                picture(5, "Cropped picture", "rId1", 145, 225, 48, 60,
                        crop='<a:srcRect l="25000" r="25000"/>'),
            ),
            one_cell((1, 22), 80, 60, picture(6, "Rotated picture", "rId1", 145, 330, 80, 60,
                                             xfrm_attributes=' rot="5400000"')),
            one_cell((4, 22), 80, 60, picture(7, "Flipped picture", "rId1", 289, 330, 80, 60,
                                             xfrm_attributes=' flipH="1"')),
            one_cell((1, 29), 100, 50, picture(8, "EMF picture", "rId4", 145, 435, 100, 50)),
            one_cell((4, 29), 100, 50, picture(9, "WMF picture", "rId5", 289, 435, 100, 50)),
            one_cell((7, 29), 120, 60, picture(10, "SVG picture", "rId6", 433, 435, 120, 60,
                                              blip_extension=svg_extension)),
            two_cell((3, 36), (9, 50), chart_frame(11, "Revenue chart", "rId7")),
        ]
    )
    entries["xl/drawings/_rels/drawing2.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image1.png"),
        ("rId2", f"{R}/image", "../media/image2.jpeg"),
        ("rId3", f"{R}/image", "../media/image3.gif"),
        ("rId4", f"{R}/image", "../media/image4.emf"),
        ("rId5", f"{R}/image", "../media/image5.wmf"),
        ("rId6", f"{R}/image", "../media/image6.png"),
        ("rId7", f"{R}/chart", "../charts/chart1.xml"),
        ("rId8", f"{R}/image", "../media/image7.svg"),
    )
    entries["xl/charts/chart1.xml"] = bar_chart(
        "Revenue by region", ["North", "South", "West"], [120, 80, 150], "Pictures"
    )

    # ---- Summary ---------------------------------------------------------
    summary = [
        row(1, s("A1", "Summary", 1), height=20),
        row(3, s("A3", "Pictures total"), number("B3", 350, "SUM(Pictures!B38:B40)")),
        row(4, s("A4", "Hidden rate"), number("B4", 0.25, "Hidden!B1")),
        row(5, s("A5", "Archived total"), number("B5", 1200, "Archive!B1")),
        row(6, s("A6", "Rate times total"), number("B6", 87.5, "B3*'Hidden'!B1")),
    ]
    header_footer = (
        "<headerFooter><oddHeader>&amp;L&amp;G&amp;CQuarterly summary&amp;RPage &amp;P</oddHeader>"
        "</headerFooter>"
    )
    entries["xl/worksheets/sheet1.xml"] = worksheet(
        summary,
        columns='<col min="1" max="1" width="22" customWidth="1"/>',
        page_setup='<pageSetup paperSize="9" orientation="landscape"/>',
        header_footer=header_footer,
        extra='<drawing r:id="rId1"/><legacyDrawingHF r:id="rId2"/><picture r:id="rId3"/>',
    )
    entries["xl/worksheets/_rels/sheet1.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing1.xml"),
        ("rId2", f"{R}/vmlDrawing", "../drawings/vmlDrawing1.vml"),
        ("rId3", f"{R}/image", "../media/image8.png"),
    )
    group = (
        '<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="20" name="Group 1"/><xdr:cNvGrpSpPr/>'
        "</xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm>"
        f'<a:off x="{emu(300)}" y="{emu(15)}"/><a:ext cx="{emu(100)}" cy="{emu(50)}"/>'
        f'<a:chOff x="{emu(300)}" y="{emu(15)}"/><a:chExt cx="{emu(200)}" cy="{emu(100)}"/>'
        "</a:xfrm></xdr:grpSpPr>"
        + shape(21, "Group ellipse", 300, 15, 100, 100, preset="ellipse", fill=solid("2E8B57"))
        + shape(22, "Group square", 400, 15, 100, 100, fill=solid("D2691E"))
        + "</xdr:grpSp>"
    )
    entries["xl/drawings/drawing1.xml"] = drawing(
        [
            two_cell(
                (0, 7),
                (2, 11),
                shape(2, "TextBox 1", 0, 105, 200, 60, text_box=True, fill=solid("FFFFFF"),
                      line=f'<a:ln w="9525">{solid("404040")}</a:ln>',
                      text="Figures in USD thousands.\nHidden sheets feed B4:B6."),
            ),
            two_cell((3, 7), (5, 11), shape(3, "Default shape", 230, 105, 96, 60, styled=True,
                                            text="Default")),
            two_cell((6, 1), (9, 5), group),
            two_cell(
                (6, 7),
                (9, 10),
                '<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="30" name="Arrow connector"/>'
                "<xdr:cNvCxnSpPr/></xdr:nvCxnSpPr><xdr:spPr><a:xfrm flipV=\"1\">"
                f'<a:off x="{emu(300)}" y="{emu(105)}"/><a:ext cx="{emu(144)}" cy="{emu(45)}"/>'
                '</a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>'
                f'<a:ln w="19050">{solid("C00000")}<a:tailEnd type="triangle"/></a:ln></xdr:spPr>'
                "</xdr:cxnSp>",
            ),
            # An Excel 2016 chart type: the Choice needs chartex, the Fallback
            # is the text box Excel shows in older versions.
            '<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">'
            '<mc:Choice xmlns:cx1="http://schemas.microsoft.com/office/drawing/2015/9/8/chartex" '
            'Requires="cx1">'
            + two_cell(
                (0, 12),
                (4, 18),
                '<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="31" '
                'name="Waterfall chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>'
                '<xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic>'
                '<a:graphicData uri="http://schemas.microsoft.com/office/drawing/2014/chartex">'
                '<cx:chart xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" '
                'r:id="rId9"/></a:graphicData></a:graphic></xdr:graphicFrame>',
            )
            + "</mc:Choice><mc:Fallback>"
            + two_cell(
                (0, 12),
                (4, 18),
                shape(32, "Waterfall chart", 0, 180, 300, 90, fill=solid("FFFFFF"),
                      line=f'<a:ln w="9525">{solid("808080")}</a:ln>',
                      text="This chart isn't available in your version of Excel."),
            )
            + "</mc:Fallback></mc:AlternateContent>",
        ]
    )
    entries["xl/drawings/vmlDrawing1.vml"] = (
        '<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" '
        'xmlns:x="urn:schemas-microsoft-com:office:excel">'
        '<v:shape id="LH" o:spid="_x0000_s1025" type="#_x0000_t75" '
        'style="position:absolute;margin-left:0;margin-top:0;width:48pt;height:24pt;z-index:1">'
        '<v:imagedata o:relid="rId1" o:title="logo"/><o:lock v:ext="edit" rotation="t"/></v:shape>'
        "</xml>"
    ).encode()
    entries["xl/drawings/_rels/vmlDrawing1.vml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image9.png")
    )

    # ---- Chart sheet -----------------------------------------------------
    entries["xl/chartsheets/sheet1.xml"] = (
        XML_HEAD
        + f'<chartsheet xmlns="{MAIN}" xmlns:r="{R}"><sheetPr/><sheetViews>'
        '<sheetView zoomToFit="1" workbookViewId="0"/></sheetViews>'
        '<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>'
        '<pageSetup orientation="landscape"/><drawing r:id="rId1"/></chartsheet>'
    ).encode()
    entries["xl/chartsheets/_rels/sheet1.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing3.xml")
    )
    entries["xl/drawings/drawing3.xml"] = drawing(
        [absolute(0, 0, 682.75, 495.5, chart_frame(2, "Chart 1", "rId1"))]
    )
    entries["xl/drawings/_rels/drawing3.xml.rels"] = relationships(
        ("rId1", f"{R}/chart", "../charts/chart2.xml")
    )
    entries["xl/charts/chart2.xml"] = bar_chart(
        "Quarterly revenue", ["Q1", "Q2", "Q3", "Q4"], [410, 432, 468, 515], "Summary"
    )

    # ---- Pictures in cells (Excel 365) -----------------------------------
    gallery = [
        row(1, s("A1", "Pictures in cells", 1), height=20),
        row(2, s("A2", "Placed in cell"), '<c r="B2" t="e" vm="1"><v>#VALUE!</v></c>', height=60),
        row(3, s("A3", "Second picture"), '<c r="B3" t="e" vm="2"><v>#VALUE!</v></c>', height=40),
        row(4, s("A4", "IMAGE() web picture"),
            '<c r="B4" t="e" vm="3"><f>_xlfn.IMAGE("https://example.com/logo.png")</f>'
            "<v>#VALUE!</v></c>", height=40),
    ]
    entries["xl/worksheets/sheet6.xml"] = worksheet(
        gallery,
        columns='<col min="1" max="1" width="22" customWidth="1"/>'
        '<col min="2" max="2" width="16" customWidth="1"/>',
        page_setup='<pageSetup paperSize="9" orientation="portrait" scale="90"/>',
    )
    entries["xl/metadata.xml"] = (
        XML_HEAD
        + f'<metadata xmlns="{MAIN}" '
        'xmlns:xlrd="http://schemas.microsoft.com/office/spreadsheetml/2017/richdata">'
        '<metadataTypes count="1"><metadataType name="XLRICHVALUE" minSupportedVersion="120000" '
        'copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1" rowColShift="1" '
        'clearFormats="1" clearComments="1" assign="1" coerce="1"/></metadataTypes>'
        '<futureMetadata name="XLRICHVALUE" count="3">'
        + "".join(
            '<bk><extLst><ext uri="{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}">'
            f'<xlrd:rvb i="{index}"/></ext></extLst></bk>'
            for index in range(3)
        )
        + '</futureMetadata><valueMetadata count="3">'
        + "".join(f'<bk><rc t="1" v="{index}"/></bk>' for index in range(3))
        + "</valueMetadata></metadata>"
    ).encode()
    rich = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata"
    entries["xl/richData/rdrichvalue.xml"] = (
        XML_HEAD
        + f'<rvData xmlns="{rich}" count="3">'
        '<rv s="0"><v>0</v><v>5</v><v>Placed quadrant picture</v></rv>'
        '<rv s="1"><v>1</v><v>5</v></rv>'
        '<rv s="2"><v>0</v><v>1</v><v>https://example.com/logo.png</v></rv>'
        "</rvData>"
    ).encode()
    entries["xl/richData/rdrichvaluestructure.xml"] = (
        XML_HEAD
        + f'<rvStructures xmlns="{rich}" count="3">'
        '<s t="_localImage"><k n="_rvRel:LocalImageIdentifier" t="i"/><k n="CalcOrigin" t="i"/>'
        '<k n="Text" t="s"/></s>'
        '<s t="_localImage"><k n="_rvRel:LocalImageIdentifier" t="i"/><k n="CalcOrigin" t="i"/></s>'
        '<s t="_webimage"><k n="WebImageIdentifier" t="i"/><k n="CalcOrigin" t="i"/>'
        '<k n="Address" t="s"/></s>'
        "</rvStructures>"
    ).encode()
    entries["xl/richData/richValueRel.xml"] = (
        XML_HEAD
        + '<richValueRels xmlns="http://schemas.microsoft.com/office/spreadsheetml/2022/richvaluerel" '
        f'xmlns:r="{R}"><rel r:id="rId1"/><rel r:id="rId2"/></richValueRels>'
    ).encode()
    entries["xl/richData/_rels/richValueRel.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image1.png"),
        ("rId2", f"{R}/image", "../media/image10.png"),
    )
    entries["xl/richData/rdRichValueWebImage.xml"] = (
        XML_HEAD
        + '<webImagesSrd xmlns="http://schemas.microsoft.com/office/spreadsheetml/2020/richdatawebimage" '
        f'xmlns:r="{R}"><webImageSrd><address r:id="rId1"/></webImageSrd></webImagesSrd>'
    ).encode()
    entries["xl/richData/_rels/rdRichValueWebImage.xml.rels"] = relationships(
        ("rId1", f"{R}/hyperlink", "https://example.com/logo.png", "External")
    )

    # ---- Workbook --------------------------------------------------------
    entries["xl/workbook.xml"] = (
        XML_HEAD
        + f'<workbook xmlns="{MAIN}" xmlns:r="{R}"><workbookPr/><bookViews>'
        '<workbookView activeTab="0"/></bookViews><sheets>'
        '<sheet name="Summary" sheetId="1" r:id="rId1"/>'
        '<sheet name="Pictures" sheetId="2" r:id="rId2"/>'
        '<sheet name="Revenue" sheetId="3" r:id="rId3"/>'
        '<sheet name="Hidden" sheetId="4" state="hidden" r:id="rId4"/>'
        '<sheet name="Archive" sheetId="5" state="veryHidden" r:id="rId5"/>'
        '<sheet name="Gallery" sheetId="6" r:id="rId6"/>'
        "</sheets></workbook>"
    ).encode()
    entries["xl/_rels/workbook.xml.rels"] = relationships(
        ("rId1", f"{R}/worksheet", "worksheets/sheet1.xml"),
        ("rId2", f"{R}/worksheet", "worksheets/sheet2.xml"),
        ("rId3", f"{R}/chartsheet", "chartsheets/sheet1.xml"),
        ("rId4", f"{R}/worksheet", "worksheets/sheet4.xml"),
        ("rId5", f"{R}/worksheet", "worksheets/sheet5.xml"),
        ("rId6", f"{R}/worksheet", "worksheets/sheet6.xml"),
        ("rId7", f"{R}/styles", "styles.xml"),
        ("rId8", f"{R}/sharedStrings", "sharedStrings.xml"),
        ("rId9", f"{R}/sheetMetadata", "metadata.xml"),
        ("rId10", "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValue",
         "richData/rdrichvalue.xml"),
        ("rId11", "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueStructure",
         "richData/rdrichvaluestructure.xml"),
        ("rId12", "http://schemas.microsoft.com/office/2022/10/relationships/richValueRel",
         "richData/richValueRel.xml"),
        ("rId13", "http://schemas.microsoft.com/office/2020/07/relationships/rdRichValueWebImage",
         "richData/rdRichValueWebImage.xml"),
    )
    entries["xl/styles.xml"] = (
        XML_HEAD
        + f'<styleSheet xmlns="{MAIN}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/>'
        '</font><font><b/><sz val="14"/><name val="Calibri"/></font></fonts>'
        '<fills count="2"><fill><patternFill patternType="none"/></fill>'
        '<fill><patternFill patternType="gray125"/></fill></fills>'
        "<borders count=\"1\"><border/></borders>"
        '<cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>'
        '<xf numFmtId="0" fontId="1" fillId="0" borderId="0" applyFont="1"/></cellXfs>'
        "</styleSheet>"
    ).encode()
    entries["xl/sharedStrings.xml"] = strings.xml()

    # ---- Media -----------------------------------------------------------
    entries["xl/media/image1.png"] = quadrant_png()
    entries["xl/media/image2.jpeg"] = jpeg_bytes(
        [[RED, GREEN, BLUE, YELLOW], [YELLOW, BLUE, GREEN, RED], [RED, RED, BLUE, BLUE]]
    )
    entries["xl/media/image3.gif"] = gif_bytes(
        12, 12, lambda x, y: (x // 6) + 2 * (y // 6), [RED, GREEN, BLUE, YELLOW]
    )
    entries["xl/media/image4.emf"] = emf_bytes()
    entries["xl/media/image5.wmf"] = wmf_bytes()
    entries["xl/media/image6.png"] = solid_png((122, 61, 184), 120, 60)
    entries["xl/media/image7.svg"] = SVG_PICTURE
    entries["xl/media/image8.png"] = png_bytes(
        16, 16, lambda x, y: (235, 240, 250) if (x // 8 + y // 8) % 2 else (250, 250, 255)
    )
    entries["xl/media/image9.png"] = solid_png((200, 30, 120), 32, 16)
    entries["xl/media/image10.png"] = solid_png(GREEN, 30, 30)

    overrides = {
        "/xl/workbook.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        "/xl/styles.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
        "/xl/sharedStrings.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml",
        "/xl/metadata.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml",
        "/xl/chartsheets/sheet1.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml",
        "/xl/charts/chart1.xml": "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
        "/xl/charts/chart2.xml": "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
    }
    for index in (1, 2, 4, 5, 6):
        overrides[f"/xl/worksheets/sheet{index}.xml"] = (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
        )
    for index in (1, 2, 3):
        overrides[f"/xl/drawings/drawing{index}.xml"] = (
            "application/vnd.openxmlformats-officedocument.drawing+xml"
        )
    defaults = {
        "rels": "application/vnd.openxmlformats-package.relationships+xml",
        "xml": "application/xml",
        "png": "image/png",
        "jpeg": "image/jpeg",
        "gif": "image/gif",
        "emf": "image/x-emf",
        "wmf": "image/x-wmf",
        "svg": "image/svg+xml",
        "vml": "application/vnd.openxmlformats-officedocument.vmlDrawing",
    }
    types = (
        XML_HEAD
        + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        + "".join(f'<Default Extension="{key}" ContentType="{value}"/>' for key, value in defaults.items())
        + "".join(f'<Override PartName="{key}" ContentType="{value}"/>' for key, value in overrides.items())
        + "</Types>"
    ).encode()
    package = {"[Content_Types].xml": types}
    package["_rels/.rels"] = relationships(
        ("rId1", f"{R}/officeDocument", "xl/workbook.xml")
    )
    package.update(sorted(entries.items()))
    return package


def write(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, payload in build().items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o600 << 16
            archive.writestr(info, payload)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", type=Path, default=OUTPUT)
    args = parser.parse_args()
    write(args.output)
    if args.output.resolve() == OUTPUT:
        manifest = {
            "generator": "scripts/generate-xlsx-workbook-fixture.py",
            "description": "Synthetic six-sheet workbook: pictures in every anchor and format, "
            "groups, connectors, charts, a chart sheet, hidden sheets, headers, a background "
            "and pictures in cells. Every byte is generated by the script.",
            "license": "MIT OR Apache-2.0",
            "sha256": {
                "tests/fixtures/xlsx_workbook_fidelity.xlsx": hashlib.sha256(
                    OUTPUT.read_bytes()
                ).hexdigest()
            },
        }
        MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n")
    print(args.output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
