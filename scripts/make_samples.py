#!/usr/bin/env python3
"""Write the sample documents in `samples/` and convert them with docsvg.

Every produced document is synthetic and authored in this repository (some
are reused from test fixtures), so the samples carry the repository's own
license instead of a third party's. Run it after changing a renderer to
refresh what `samples/svg/` shows.

`EXTERNAL_SOURCES` are the exception: inputs this script cannot rebuild, such
as an image made with an image generator. They are converted like the rest
and pinned by hash in `samples/provenance.json`, with where they came from.

    python3 scripts/make_samples.py

Python 3.10+, standard library only.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import shutil
import struct
import subprocess
import sys
import urllib.parse
import zlib
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent
SAMPLES = REPOSITORY / "samples"
SOURCE = SAMPLES / "source"
RENDERED = SAMPLES / "svg"

EMU_PER_POINT = 12700


# --------------------------------------------------------------------------
# PNG
# --------------------------------------------------------------------------


def png_bytes(width: int, height: int, pixel: "callable[[int, int], tuple[int, int, int]]") -> bytes:
    """Encode an RGB image without depending on an imaging library."""

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # no per-scanline filter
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


def gradient_badge(width: int = 240, height: int = 160) -> bytes:
    """A small image with a visible gradient and a darker border."""

    def pixel(x: int, y: int) -> tuple[int, int, int]:
        if x < 4 or y < 4 or x >= width - 4 or y >= height - 4:
            return (48, 79, 254)
        across = x / max(width - 1, 1)
        down = y / max(height - 1, 1)
        return (
            int(48 + 180 * across),
            int(79 + 120 * down),
            int(254 - 60 * across),
        )

    return png_bytes(width, height, pixel)


# --------------------------------------------------------------------------
# PDF
# --------------------------------------------------------------------------


def build_pdf(path: Path) -> None:
    """Write a two-page PDF with text, vector art and an embedded image."""

    image = gradient_badge()
    image_stream = zlib.compress(_png_rgb_samples(image), 9)

    def text(x: float, y: float, size: float, font: str, value: str) -> str:
        escaped = value.replace("\\", r"\\").replace("(", r"\(").replace(")", r"\)")
        return f"BT /{font} {size} Tf {x} {y} Td ({escaped}) Tj ET\n"

    page_one = (
        "0.19 0.31 1.00 rg 0 742 612 50 re f\n"
        "1 1 1 rg " + text(48, 758, 22, "F2", "document-svg sample")
        + "0 0 0 rg "
        + text(48, 700, 14, "F2", "A PDF that exercises the converter")
        + text(48, 672, 11, "F1", "Text, vector paths and an embedded raster image on one page.")
        + text(48, 654, 11, "F1", "Page 2 shows a table drawn with stroked paths.")
        # vector art: filled circle-ish shape via bezier, plus a stroked path
        + "0.13 0.59 0.95 rg\n"
        "120 480 m 120 535 165 580 220 580 c 275 580 320 535 320 480 c "
        "320 425 275 380 220 380 c 165 380 120 425 120 480 c f\n"
        "0.98 0.55 0.09 RG 4 w 1 J 1 j\n"
        "360 400 m 420 560 l 480 420 l 540 540 l S\n"
        + "0 0 0 rg "
        + text(48, 330, 10, "F1", "Above: a filled bezier path and a stroked polyline.")
        + text(48, 300, 10, "F1", "Below: a 240x160 RGB image embedded as a Flate stream.")
        + "q 240 0 0 160 48 120 cm /Im1 Do Q\n"
    )

    rows = [
        ("Format", "Input", "Output"),
        ("PDF", "page tree", "page-NNNN.svg"),
        ("PPTX", "slide", "page-NNNN.svg"),
        ("XLSX", "print page", "page-NNNN.svg"),
        ("DOCX", "laid-out page", "page-NNNN.svg"),
    ]
    table = ["0 0 0 rg " + text(48, 720, 18, "F2", "Page 2 - a stroked table")]
    top = 660.0
    row_height = 28.0
    column_x = [48.0, 220.0, 380.0, 560.0]
    for index, row in enumerate(rows):
        y = top - index * row_height
        font = "F2" if index == 0 else "F1"
        for column, value in enumerate(row):
            table.append(text(column_x[column] + 8, y - 19, 11, font, value))
    table.append("0.4 0.4 0.4 RG 1 w\n")
    for index in range(len(rows) + 1):
        y = top - index * row_height
        table.append(f"{column_x[0]} {y} m {column_x[-1]} {y} l S\n")
    for x in column_x:
        table.append(f"{x} {top} m {x} {top - len(rows) * row_height} l S\n")
    page_two = "".join(table)

    objects: dict[int, bytes] = {}
    objects[1] = b"<< /Type /Catalog /Pages 2 0 R >>"
    objects[2] = b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"
    objects[3] = (
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 7 0 R /F2 8 0 R >> /XObject << /Im1 9 0 R >> >> "
        b"/Contents 5 0 R >>"
    )
    objects[4] = (
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 7 0 R /F2 8 0 R >> >> /Contents 6 0 R >>"
    )
    objects[5] = _stream(page_one.encode("latin-1"))
    objects[6] = _stream(page_two.encode("latin-1"))
    objects[7] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
    objects[8] = (
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
    )
    objects[9] = (
        b"<< /Type /XObject /Subtype /Image /Width 240 /Height 160 /ColorSpace /DeviceRGB "
        b"/BitsPerComponent 8 /Filter /FlateDecode /Length "
        + str(len(image_stream)).encode()
        + b" >>\nstream\n"
        + image_stream
        + b"\nendstream"
    )

    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets: dict[int, int] = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += f"{number} 0 obj\n".encode()
        out += objects[number]
        out += b"\nendobj\n"
    xref_start = len(out)
    highest = max(objects)
    out += f"xref\n0 {highest + 1}\n".encode()
    out += b"0000000000 65535 f \n"
    for number in range(1, highest + 1):
        out += f"{offsets[number]:010} 00000 n \n".encode()
    out += (
        f"trailer\n<< /Size {highest + 1} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n".encode()
    )
    path.write_bytes(bytes(out))


def _stream(payload: bytes) -> bytes:
    compressed = zlib.compress(payload, 9)
    return (
        b"<< /Length "
        + str(len(compressed)).encode()
        + b" /Filter /FlateDecode >>\nstream\n"
        + compressed
        + b"\nendstream"
    )


def _png_rgb_samples(png: bytes) -> bytes:
    """Recover raw RGB samples from the PNG this module wrote."""

    position = 8
    idat = bytearray()
    width = height = 0
    while position < len(png):
        (length,) = struct.unpack(">I", png[position : position + 4])
        kind = png[position + 4 : position + 8]
        payload = png[position + 8 : position + 8 + length]
        if kind == b"IHDR":
            width, height = struct.unpack(">II", payload[:8])
        elif kind == b"IDAT":
            idat.extend(payload)
        position += 12 + length
    raw = zlib.decompress(bytes(idat))
    stride = width * 3
    samples = bytearray()
    for y in range(height):
        start = y * (stride + 1) + 1  # skip the filter byte
        samples.extend(raw[start : start + stride])
    return bytes(samples)


# --------------------------------------------------------------------------
# Open XML packaging
# --------------------------------------------------------------------------


def write_package(path: Path, entries: dict[str, bytes]) -> None:
    import zipfile

    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, payload in entries.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o600 << 16
            archive.writestr(info, payload)


def relationships(*items: tuple[str, str, str]) -> bytes:
    body = "".join(
        f'<Relationship Id="{identifier}" Type="{kind}" Target="{target}"/>'
        for identifier, kind, target in items
    )
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f"{body}</Relationships>"
    ).encode()


def content_types(defaults: dict[str, str], overrides: dict[str, str]) -> bytes:
    body = "".join(
        f'<Default Extension="{extension}" ContentType="{kind}"/>'
        for extension, kind in defaults.items()
    )
    body += "".join(
        f'<Override PartName="{part}" ContentType="{kind}"/>' for part, kind in overrides.items()
    )
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        f"{body}</Types>"
    ).encode()


R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG = "http://schemas.openxmlformats.org/package/2006/relationships"


# --------------------------------------------------------------------------
# DOCX
# --------------------------------------------------------------------------


def build_docx(path: Path) -> None:
    """Write a two-page statement of work between two fictional companies."""

    navy, teal, muted = "0B2545", "13807A", "5B6B7B"

    def run(text: str, bold: bool = False, color: str | None = None, size: float | None = None,
            italic: bool = False) -> str:
        properties = ("<w:b/>" if bold else "") + ("<w:i/>" if italic else "")
        properties += f'<w:color w:val="{color}"/>' if color else ""
        properties += f'<w:sz w:val="{int(size * 2)}"/>' if size else ""
        run_properties = f"<w:rPr>{properties}</w:rPr>" if properties else ""
        return f"<w:r>{run_properties}<w:t xml:space='preserve'>{text}</w:t></w:r>"

    def paragraph(*runs: str, style: str | None = None, align: str | None = None,
                  after: int | None = None, bullet: bool = False) -> str:
        properties = f'<w:pStyle w:val="{style}"/>' if style else ""
        properties += '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>' if bullet else ""
        properties += f'<w:spacing w:after="{after}"/>' if after is not None else ""
        properties += f'<w:jc w:val="{align}"/>' if align else ""
        return f"<w:p><w:pPr>{properties}</w:pPr>{''.join(runs)}</w:p>"

    def text(value: str, **options: object) -> str:
        return paragraph(run(value), **options)  # type: ignore[arg-type]

    def cell(content: str, width: int, fill: str | None = None, span: int = 1) -> str:
        shading = f'<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>' if fill else ""
        spanning = f'<w:gridSpan w:val="{span}"/>' if span > 1 else ""
        return (
            f'<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{spanning}{shading}</w:tcPr>'
            f"{content}</w:tc>"
        )

    def table(widths: list[int], rows: list[str]) -> str:
        grid = "".join(f'<w:gridCol w:w="{width}"/>' for width in widths)
        side = 'w:val="single" w:sz="4" w:color="9DB4CC"'
        return (
            "<w:tbl><w:tblPr><w:tblBorders>"
            + "".join(f"<w:{edge} {side}/>" for edge in
                      ("top", "left", "bottom", "right", "insideH", "insideV"))
            + f"</w:tblBorders></w:tblPr><w:tblGrid>{grid}</w:tblGrid>"
            + "".join(f"<w:tr>{row}</w:tr>" for row in rows)
            + "</w:tbl>"
        )

    def cell_text(value: str, bold: bool = False, color: str | None = None,
                  align: str | None = None) -> str:
        return paragraph(run(value, bold=bold, color=color), after=0, align=align)

    # Key facts, as a two-column table with a shaded label column.
    facts = [
        ("SOW reference", "NWA-SOW-2026-118 under Master Services Agreement MSA-2024-031"),
        ("Client", "Harbor &amp; Pine Logistics, Inc."),
        ("Supplier", "Northwind Analytics Ltd."),
        ("Term", "2 November 2026 to 26 February 2027 (17 weeks)"),
        ("Engagement lead", "Maya Okafor, VP Revenue Operations"),
    ]
    fact_table = table([2600, 7038], [
        cell(cell_text(label, bold=True, color=navy), 2600, "F2F5F8") + cell(cell_text(value), 7038)
        for label, value in facts
    ])

    scope = [
        "Connect the warehouse management system and carrier feeds to a governed data pipeline.",
        "Build weekly demand forecasts for 1,850 SKUs across the six distribution centres.",
        "Configure Forecast Studio dashboards for planners, with exception alerts by lane.",
        "Run two planner training sessions and hand over operating runbooks.",
        "Provide hypercare support for four weeks after go-live.",
    ]
    milestones = [
        ("M1", "Data pipeline live", "Week 4", "Daily feeds reconciled to source"),
        ("M2", "Forecast model signed off", "Week 9", "MAPE at or below 18% on holdout"),
        ("M3", "Dashboards in production", "Week 13", "Planner acceptance sign-off"),
        ("M4", "Hypercare closed", "Week 17", "No open severity-1 issues"),
    ]
    milestone_widths = [900, 3100, 1400, 4238]
    milestone_table = table(milestone_widths, [
        "".join(cell(cell_text(value, bold=True, color="FFFFFF"), width, navy)
                for value, width in zip(("ID", "Milestone", "Due", "Acceptance criterion"),
                                        milestone_widths))
    ] + [
        "".join(cell(cell_text(value), width) for value, width in zip(row, milestone_widths))
        for row in milestones
    ])

    fees = [
        ("Discovery and data audit", "Fixed fee", "1", "$18,500", "$18,500"),
        ("Data pipeline engineering", "Days", "24", "$1,450", "$34,800"),
        ("Forecast model build", "Days", "30", "$1,600", "$48,000"),
        ("Dashboard configuration", "Days", "12", "$1,350", "$16,200"),
        ("Training and handover", "Fixed fee", "1", "$6,800", "$6,800"),
        ("Hypercare (4 weeks)", "Weeks", "4", "$2,250", "$9,000"),
    ]
    fee_widths = [3400, 1500, 900, 1700, 2138]
    # Quantities and money are right-aligned, as in any priced schedule.
    fee_align = [None, None, "right", "right", "right"]
    fee_rows = [
        "".join(cell(cell_text(value, bold=True, color="FFFFFF", align=align), width, navy)
                for value, width, align in zip(("Item", "Basis", "Qty", "Rate", "Amount"),
                                               fee_widths, fee_align))
    ] + [
        "".join(cell(cell_text(value, align=align), width)
                for value, width, align in zip(row, fee_widths, fee_align))
        for row in fees
    ] + [
        cell(cell_text("Subtotal", bold=True), sum(fee_widths[:4]), "F2F5F8", span=4)
        + cell(cell_text("$133,300", bold=True, align="right"), fee_widths[4], "F2F5F8"),
        cell(cell_text("Expenses cap (travel, at cost)"), sum(fee_widths[:4]), span=4)
        + cell(cell_text("$6,000", align="right"), fee_widths[4]),
        cell(cell_text("Total not to exceed", bold=True, color="FFFFFF"), sum(fee_widths[:4]),
             teal, span=4)
        + cell(cell_text("$139,300", bold=True, color="FFFFFF", align="right"), fee_widths[4],
               teal),
    ]
    fee_table = table(fee_widths, fee_rows)

    signature_widths = [4819, 4819]
    signatures = table(signature_widths, [
        cell(cell_text("For Northwind Analytics Ltd.", bold=True, color=navy), 4819, "F2F5F8")
        + cell(cell_text("For Harbor &amp; Pine Logistics, Inc.", bold=True, color=navy), 4819, "F2F5F8"),
        cell(paragraph(run("Signature", color=muted, size=8), after=0) + paragraph(after=0)
             + paragraph(after=0), 4819)
        + cell(paragraph(run("Signature", color=muted, size=8), after=0) + paragraph(after=0)
               + paragraph(after=0), 4819),
        cell(cell_text("Name: Maya Okafor"), 4819) + cell(cell_text("Name: Daniel Reyes"), 4819),
        cell(cell_text("Title: VP, Revenue Operations"), 4819)
        + cell(cell_text("Title: Director of Supply Chain Planning"), 4819),
        cell(cell_text("Date:"), 4819) + cell(cell_text("Date:"), 4819),
    ])

    body = (
        paragraph(run("NORTHWIND ANALYTICS", bold=True, color=teal, size=16), after=0)
        + paragraph(run("Forecasting and data engineering  |  410 Meridian Way, Suite 1200, "
                        "Portland, OR 97204  |  northwind-analytics.example", color=muted, size=8),
                    after=360)
        + text("Statement of Work", style="Title")
        + paragraph(run("Demand forecasting rollout for Harbor &amp; Pine Logistics",
                        color=muted, size=13), after=240)
        + fact_table
        + text("1. Background", style="Heading1")
        + text("Harbor &amp; Pine Logistics plans inventory for six distribution centres from "
               "spreadsheet forecasts that are refreshed monthly. Stock-outs on fast-moving lanes "
               "and excess safety stock on slow ones cost an estimated $2.4M in 2025. This "
               "statement of work sets out how Northwind Analytics will replace the monthly "
               "process with weekly, SKU-level forecasts that planners can act on.")
        + text("2. Scope of services", style="Heading1")
        + "".join(text(item, bullet=True, after=60) for item in scope)
        + paragraph(run("Out of scope: ", bold=True), run(
            "changes to the warehouse management system itself, procurement automation, and "
            "forecasts for the retail channel, which will be quoted separately if required."),
            after=120)
        + text("3. Milestones", style="Heading1")
        + milestone_table
        + '<w:p><w:r><w:br w:type="page"/></w:r></w:p>'
        + text("4. Fees", style="Heading1")
        + text("Fees are in US dollars, exclude sales tax, and are invoiced monthly in arrears "
               "against time recorded or, for fixed fees, on acceptance of the milestone.",
               after=160)
        + fee_table
        + text("5. Payment terms", style="Heading1")
        + text("Invoices are payable within 30 days of receipt. Each milestone is accepted when "
               "the client confirms its acceptance criterion in writing, or 10 business days "
               "after delivery if no defect has been reported. Changes to scope follow the "
               "change-request procedure in section 9 of the Master Services Agreement.")
        + text("6. Assumptions", style="Heading1")
        + text("Client provides read access to the warehouse and carrier systems by week 1.",
               bullet=True, after=60)
        + text("A named product owner is available for at least four hours each week.",
               bullet=True, after=60)
        + text("Historical shipment data covers at least 36 months.", bullet=True, after=120)
        + text("7. Acceptance", style="Heading1")
        + text("Signed by the authorised representatives of both parties.", after=160)
        + signatures
        + '<w:sectPr><w:headerReference w:type="default" r:id="rId4"/>'
        '<w:footerReference w:type="default" r:id="rId5"/>'
        '<w:pgSz w:w="11906" w:h="16838"/>'
        '<w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134" '
        'w:header="567" w:footer="567"/></w:sectPr>'
    )

    namespaces = (
        'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
    )
    document = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {namespaces}><w:body>{body}</w:body></w:document>'

    styles = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f"<w:styles {namespaces}>"
        '<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/>'
        '<w:color w:val="1F2933"/><w:sz w:val="20"/></w:rPr></w:rPrDefault>'
        '<w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="264" w:lineRule="auto"/></w:pPr>'
        "</w:pPrDefault></w:docDefaults>"
        '<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/>'
        '<w:pPr><w:spacing w:after="60"/></w:pPr>'
        f'<w:rPr><w:b/><w:sz w:val="48"/><w:color w:val="{navy}"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/>'
        '<w:pPr><w:spacing w:before="300" w:after="100"/></w:pPr>'
        f'<w:rPr><w:b/><w:sz w:val="26"/><w:color w:val="{navy}"/></w:rPr></w:style>'
        "</w:styles>"
    )
    numbering = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f"<w:numbering {namespaces}>"
        '<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/>'
        '<w:numFmt w:val="bullet"/><w:lvlText w:val="&#8226;"/><w:lvlJc w:val="left"/>'
        '<w:pPr><w:ind w:left="567" w:hanging="283"/></w:pPr></w:lvl></w:abstractNum>'
        '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>'
        "</w:numbering>"
    )
    header = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f"<w:hdr {namespaces}>"
        + paragraph(run("Northwind Analytics  |  Statement of Work NWA-SOW-2026-118  |  Confidential",
                        color=muted, size=8), align="right")
        + "</w:hdr>"
    )
    small = '<w:rPr><w:color w:val="5B6B7B"/><w:sz w:val="16"/></w:rPr>'
    footer = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<w:ftr {namespaces}><w:p><w:pPr><w:jc w:val="right"/></w:pPr>'
        '<w:r><w:rPr><w:color w:val="5B6B7B"/><w:sz w:val="16"/></w:rPr>'
        "<w:t xml:space='preserve'>Page </w:t></w:r>"
        # The page number takes the formatting of the field's cached result.
        '<w:r><w:fldChar w:fldCharType="begin"/></w:r>'
        "<w:r><w:instrText xml:space='preserve'> PAGE </w:instrText></w:r>"
        '<w:r><w:fldChar w:fldCharType="separate"/></w:r>'
        f'<w:r>{small}<w:t>1</w:t></w:r>'
        '<w:r><w:fldChar w:fldCharType="end"/></w:r>'
        f'<w:r>{small}'
        "<w:t xml:space='preserve'> of 2</w:t></w:r></w:p></w:ftr>"
    )

    write_package(
        path,
        {
            "[Content_Types].xml": content_types(
                {"rels": "application/vnd.openxmlformats-package.relationships+xml"},
                {
                    "/word/document.xml": "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
                    "/word/styles.xml": "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
                    "/word/numbering.xml": "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml",
                    "/word/header1.xml": "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml",
                    "/word/footer1.xml": "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml",
                },
            ),
            "_rels/.rels": relationships(
                ("rId1", f"{R}/officeDocument", "word/document.xml")
            ),
            "word/document.xml": document.encode(),
            "word/_rels/document.xml.rels": relationships(
                ("rId2", f"{R}/styles", "styles.xml"),
                ("rId3", f"{R}/numbering", "numbering.xml"),
                ("rId4", f"{R}/header", "header1.xml"),
                ("rId5", f"{R}/footer", "footer1.xml"),
            ),
            "word/styles.xml": styles.encode(),
            "word/numbering.xml": numbering.encode(),
            "word/header1.xml": header.encode(),
            "word/footer1.xml": footer.encode(),
        },
    )


# --------------------------------------------------------------------------
# PPTX
# --------------------------------------------------------------------------


def build_pptx(path: Path) -> None:
    """Write a two-slide quarterly business review for a fictional company."""

    a = "http://schemas.openxmlformats.org/drawingml/2006/main"
    p = "http://schemas.openxmlformats.org/presentationml/2006/main"

    navy, teal, mist, ink, muted = "0B2545", "13807A", "F2F5F8", "1F2933", "5B6B7B"
    font = '<a:latin typeface="Arial"/>'

    def pt(value: float) -> int:
        return int(round(value * EMU_PER_POINT))

    counter = iter(range(2, 1000))

    def shape(
        name: str,
        x: float,
        y: float,
        width: float,
        height: float,
        fill: str | None = None,
        body: str = "",
        anchor: str = "t",
        geometry: str = "rect",
        inset: float = 0,
        outline: str | None = None,
    ) -> str:
        """A shape positioned in points, so the layout below reads as a grid."""

        fill_xml = f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>' if fill else "<a:noFill/>"
        line_xml = (
            f'<a:ln w="9525"><a:solidFill><a:srgbClr val="{outline}"/></a:solidFill></a:ln>'
            if outline
            else "<a:ln><a:noFill/></a:ln>"
        )
        margin = pt(inset)
        text = body or "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>"
        return (
            f'<p:sp><p:nvSpPr><p:cNvPr id="{next(counter)}" name="{name}"/>'
            "<p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>"
            f'<a:xfrm><a:off x="{pt(x)}" y="{pt(y)}"/><a:ext cx="{pt(width)}" cy="{pt(height)}"/></a:xfrm>'
            f'<a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom>'
            f"{fill_xml}{line_xml}</p:spPr>"
            f'<p:txBody><a:bodyPr wrap="square" anchor="{anchor}" lIns="{margin}" '
            f'rIns="{margin}" tIns="{margin}" bIns="{margin}"/><a:lstStyle/>{text}</p:txBody></p:sp>'
        )

    def run(text: str, size: float, color: str, bold: bool = False) -> str:
        return (
            f'<a:r><a:rPr lang="en-US" sz="{int(size * 100)}" b="{1 if bold else 0}">'
            f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>{font}</a:rPr>'
            f"<a:t>{text}</a:t></a:r>"
        )

    def spacing(before: float, after: float) -> str:
        """`<a:spcBef>`/`<a:spcAft>` in points, for the start of an `<a:pPr>`."""
        return (
            (f'<a:spcBef><a:spcPts val="{int(before * 100)}"/></a:spcBef>' if before else "")
            + (f'<a:spcAft><a:spcPts val="{int(after * 100)}"/></a:spcAft>' if after else "")
        )

    def para(text: str, size: float, color: str, bold: bool = False, align: str = "l",
             before: float = 0) -> str:
        return (
            f'<a:p><a:pPr algn="{align}">{spacing(before, 0)}<a:buNone/></a:pPr>'
            f"{run(text, size, color, bold)}</a:p>"
        )

    def bullet(text: str, size: float = 12, after: float = 0) -> str:
        return (
            f'<a:p><a:pPr marL="228600" indent="-228600">{spacing(0, after)}'
            f'<a:buClr><a:srgbClr val="{teal}"/></a:buClr><a:buFont typeface="Arial"/>'
            '<a:buChar char="&#8226;"/></a:pPr>'
            f"{run(text, size, ink)}</a:p>"
        )

    def slide(shapes: str) -> bytes:
        return (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            f'<p:sld xmlns:a="{a}" xmlns:p="{p}" xmlns:r="{R}"><p:cSld><p:spTree>'
            "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"
            "<p:grpSpPr/>"
            f"{shapes}</p:spTree></p:cSld></p:sld>"
        ).encode()

    slide_width, slide_height = 9144000, 5143500  # 16:9, 720 x 405 pt

    # Slide 1: title slide.
    title_slide = (
        shape("Background", 0, 0, 720, 405, navy)
        + shape("Accent strip", 0, 0, 14, 405, teal)
        + shape("Band 1", 556, 0, 164, 405, "123A63")
        + shape("Band 2", 620, 0, 100, 405, "1A4C7C")
        + shape("Band 3", 676, 0, 44, 405, teal)
        + shape("Company", 56, 64, 460, 24, None,
                para("NORTHWIND ANALYTICS", 13, "7FD1C7", bold=True))
        + shape("Title", 56, 118, 480, 100, None,
                para("Q3 FY2026 Quarterly", 34, "FFFFFF", bold=True)
                + para("Business Review", 34, "FFFFFF", bold=True))
        + shape("Subtitle", 56, 222, 480, 26, None,
                para("Revenue, retention and the plan for Q4", 16, "C9D6E3"))
        + shape("Rule", 56, 270, 64, 3, teal)
        + shape("Presenter", 56, 288, 460, 44, None,
                para("Maya Okafor", 14, "FFFFFF", bold=True)
                + para("VP, Revenue Operations", 12, "C9D6E3"))
        + shape("Footer", 56, 362, 480, 18, None,
                para("Board session  |  14 October 2026  |  Confidential", 10, "8FA6BE"))
    )

    # Slide 2: KPI cards, a revenue chart drawn with shapes, takeaways.
    def kpi(index: int, label: str, value: str, delta: str) -> str:
        x = 36 + index * 165
        return (
            shape(f"KPI {label}", x, 78, 153, 84, mist)
            + shape(f"KPI {label} accent", x, 78, 153, 4, teal)
            + shape(f"KPI {label} text", x + 12, 92, 133, 66, None,
                    para(label.upper(), 9, muted, bold=True)
                    + para(value, 24, navy, bold=True, before=4)
                    + para(delta, 10, teal, bold=True, before=10))
        )

    quarters = [("Q3 FY25", 36.4), ("Q4 FY25", 39.1), ("Q1 FY26", 41.8),
                ("Q2 FY26", 43.0), ("Q3 FY26", 48.2)]
    chart_left, chart_base, chart_height, bar_width, bar_step = 52, 352, 120, 38, 64
    chart = (
        shape("Chart title", 36, 184, 340, 20, None,
              para("Quarterly revenue, $M", 12, ink, bold=True))
        + shape("Chart baseline", chart_left - 8, chart_base, 316, 1, "B8C4D0")
    )
    for index, (quarter, revenue) in enumerate(quarters):
        height = chart_height * revenue / 50
        x = chart_left + index * bar_step
        latest = index == len(quarters) - 1
        chart += (
            shape(f"Bar {quarter}", x, chart_base - height, bar_width, height,
                  teal if latest else "9DB4CC")
            + shape(f"Value {quarter}", x - 12, chart_base - height - 18, bar_width + 24, 16, None,
                    para(f"{revenue:.1f}", 10, navy if latest else muted, bold=latest, align="ctr"))
            + shape(f"Label {quarter}", x - 14, chart_base + 4, bar_width + 28, 16, None,
                    para(quarter, 9, muted, align="ctr"))
        )

    summary_slide = (
        shape("Kicker", 36, 20, 400, 16, None,
              para("NORTHWIND ANALYTICS  |  Q3 FY2026", 9, teal, bold=True))
        + shape("Heading", 36, 36, 560, 30, None,
                para("Q3 at a glance: record quarter, margin up", 22, navy, bold=True))
        + kpi(0, "Revenue", "$48.2M", "+12.1% vs Q2")
        + kpi(1, "YoY growth", "+32.4%", "Target was +25%")
        + kpi(2, "Gross margin", "71.4%", "+2.1 pts vs Q2")
        + kpi(3, "NPS", "52", "+6 vs Q2")
        + chart
        + shape("Takeaways panel", 400, 184, 284, 192, None, outline="D5DDE5", inset=0)
        + shape("Takeaways title", 414, 194, 260, 20, None,
                para("Key takeaways", 12, ink, bold=True))
        + shape("Takeaways", 414, 224, 262, 140, None, "".join(
            bullet(text, after=14)
            for text in [
                "Enterprise renewals drove 64% of new ARR; net revenue retention reached 118%.",
                "Gross margin rose 2.1 pts after moving batch jobs to reserved compute.",
                "Q4 focus: close the EMEA pipeline gap and launch Forecast Studio.",
            ]
        ))
        + shape("Footer", 36, 384, 400, 14, None,
                para("Northwind Analytics  |  Confidential  |  Figures unaudited", 8, muted))
        + shape("Page number", 640, 384, 44, 14, None, para("2", 8, muted, align="r"))
    )
    slide1 = slide(title_slide)
    slide2 = slide(summary_slide)

    master = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<p:sldMaster xmlns:a="{a}" xmlns:p="{p}" xmlns:r="{R}"><p:cSld><p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        "</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" "
        'accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" '
        'accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'
        '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>'
        "</p:sldMaster>"
    ).encode()

    layout = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<p:sldLayout xmlns:a="{a}" xmlns:p="{p}" xmlns:r="{R}" type="blank"><p:cSld><p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        "</p:spTree></p:cSld></p:sldLayout>"
    ).encode()

    def theme_color(tag: str, value: str) -> str:
        return f'<a:{tag}><a:srgbClr val="{value}"/></a:{tag}>'

    theme = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<a:theme xmlns:a="{a}" name="Northwind"><a:themeElements><a:clrScheme name="sample">'
        + theme_color("dk1", "000000")
        + theme_color("lt1", "FFFFFF")
        + theme_color("dk2", "0B2545")
        + theme_color("lt2", "F2F5F8")
        + theme_color("accent1", "0B2545")
        + theme_color("accent2", "13807A")
        + theme_color("accent3", "9DB4CC")
        + theme_color("accent4", "1A4C7C")
        + theme_color("accent5", "7FD1C7")
        + theme_color("accent6", "5B6B7B")
        + theme_color("hlink", "13807A")
        + theme_color("folHlink", "1A4C7C")
        + "</a:clrScheme>"
        '<a:fontScheme name="sample"><a:majorFont><a:latin typeface="Arial"/>'
        "<a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont>"
        '<a:minorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>'
        "</a:minorFont></a:fontScheme>"
        "<a:fmtScheme name=\"sample\"><a:fillStyleLst>"
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>'
        '<a:lnStyleLst><a:ln><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
        '<a:ln><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
        '<a:ln><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>'
        "<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle>"
        "<a:effectStyle><a:effectLst/></a:effectStyle>"
        "<a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>"
        '<a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst>'
        "</a:fmtScheme></a:themeElements></a:theme>"
    ).encode()

    presentation = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<p:presentation xmlns:a="{a}" xmlns:p="{p}" xmlns:r="{R}">'
        '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
        '<p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/></p:sldIdLst>'
        f'<p:sldSz cx="{slide_width}" cy="{slide_height}"/>'
        f'<p:notesSz cx="{slide_height}" cy="{slide_width}"/>'
        "</p:presentation>"
    ).encode()

    presentation_kinds = "application/vnd.openxmlformats-officedocument.presentationml"
    write_package(
        path,
        {
            "[Content_Types].xml": content_types(
                {"rels": "application/vnd.openxmlformats-package.relationships+xml"},
                {
                    "/ppt/presentation.xml": f"{presentation_kinds}.presentation.main+xml",
                    "/ppt/slides/slide1.xml": f"{presentation_kinds}.slide+xml",
                    "/ppt/slides/slide2.xml": f"{presentation_kinds}.slide+xml",
                    "/ppt/slideMasters/slideMaster1.xml": f"{presentation_kinds}.slideMaster+xml",
                    "/ppt/slideLayouts/slideLayout1.xml": f"{presentation_kinds}.slideLayout+xml",
                    "/ppt/theme/theme1.xml": "application/vnd.openxmlformats-officedocument.theme+xml",
                },
            ),
            "_rels/.rels": relationships(("rId1", f"{R}/officeDocument", "ppt/presentation.xml")),
            "ppt/presentation.xml": presentation,
            "ppt/_rels/presentation.xml.rels": relationships(
                ("rId1", f"{R}/slideMaster", "slideMasters/slideMaster1.xml"),
                ("rId2", f"{R}/slide", "slides/slide1.xml"),
                ("rId3", f"{R}/slide", "slides/slide2.xml"),
            ),
            "ppt/slides/slide1.xml": slide1,
            "ppt/slides/slide2.xml": slide2,
            "ppt/slides/_rels/slide1.xml.rels": relationships(
                ("rId1", f"{R}/slideLayout", "../slideLayouts/slideLayout1.xml")
            ),
            "ppt/slides/_rels/slide2.xml.rels": relationships(
                ("rId1", f"{R}/slideLayout", "../slideLayouts/slideLayout1.xml")
            ),
            "ppt/slideMasters/slideMaster1.xml": master,
            "ppt/slideMasters/_rels/slideMaster1.xml.rels": relationships(
                ("rId1", f"{R}/slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", f"{R}/theme", "../theme/theme1.xml"),
            ),
            "ppt/slideLayouts/slideLayout1.xml": layout,
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels": relationships(
                ("rId1", f"{R}/slideMaster", "../slideMasters/slideMaster1.xml")
            ),
            "ppt/theme/theme1.xml": theme,
        },
    )


# --------------------------------------------------------------------------
# XLSX
# --------------------------------------------------------------------------


def northwind_logo(width: int = 192, height: int = 56) -> bytes:
    """The fictional company's mark: three rising teal bars on navy."""

    navy, teal, mist = (11, 37, 69), (19, 128, 122), (242, 245, 248)
    bars = [(14, 34, 0.45), (40, 60, 0.7), (66, 86, 0.95)]

    def pixel(x: int, y: int) -> tuple[int, int, int]:
        for left, right, share in bars:
            if left <= x < right and y >= height - 8 - int((height - 16) * share) and y < height - 8:
                return teal
        if 100 <= x < width - 12 and 20 <= y < 26:
            return mist
        if 100 <= x < width - 40 and 32 <= y < 37:
            return mist
        return navy

    return png_bytes(width, height, pixel)


def build_xlsx(path: Path) -> None:
    """Write a fictional company's FY2026 workbook: an income statement, Q3 sales
    and a Q3 summary.

    The income statement fits on one page; the sales sheet runs to several,
    with its header row repeated through `_xlnm.Print_Titles`. The summary
    sheet reads its figures from the sales sheet, carries the company logo as
    an embedded picture and a bar chart, and prints a footer.
    """

    strings: list[str] = []
    index_of: dict[str, int] = {}

    def shared(value: str) -> int:
        if value not in index_of:
            index_of[value] = len(strings)
            strings.append(value)
        return index_of[value]

    def column(index: int) -> str:
        return chr(ord("A") + index)

    def text_cell(reference: str, value: str, style: int) -> str:
        return f'<c r="{reference}" s="{style}" t="s"><v>{shared(value)}</v></c>'

    def number_cell(reference: str, value: float, style: int, formula: str | None = None) -> str:
        formula_xml = f"<f>{formula}</f>" if formula else ""
        return f'<c r="{reference}" s="{style}">{formula_xml}<v>{round(value, 6)}</v></c>'

    # Cell style indices, matching cellXfs below.
    TITLE, SUBTITLE, HEAD, HEAD_RIGHT, TEXT, MONEY, PERCENT = 1, 2, 3, 4, 5, 6, 7
    TOTAL_TEXT, TOTAL_MONEY, TOTAL_PERCENT, SECTION, MONTH, COUNT = 8, 9, 10, 11, 12, 13
    TOTAL_COUNT, GRAND_TEXT, GRAND_MONEY, GRAND_PERCENT, GRAND_COUNT, PRICE = 14, 15, 16, 17, 18, 19
    NOTE, TEXT_INDENT, NOTE_INDENT = 20, 21, 22

    # ---- Sheet 2: Q3 sales by region, product and month ------------------
    regions = [
        ("North America", [("United States", 1.00), ("Canada", 0.34)]),
        ("EMEA", [("United Kingdom", 0.52), ("Germany", 0.47), ("Netherlands", 0.21)]),
        ("APAC", [("Australia", 0.30), ("Japan", 0.38), ("Singapore", 0.17)]),
        ("Latin America", [("Brazil", 0.22), ("Mexico", 0.16)]),
    ]
    products = [
        ("Forecast Studio", 1840.0, 0.78),
        ("Signal Hub", 960.0, 0.74),
        ("Data Pipeline", 2450.0, 0.66),
        ("Insight Seats", 115.0, 0.82),
    ]
    product_weight = [0.34, 0.24, 0.27, 0.15]
    months = [(46204, 0.31), (46235, 0.32), (46266, 0.37)]  # Jul, Aug, Sep 2026 serials
    target_revenue = 42_400_000  # subscription revenue; services are booked separately

    raw: list[tuple[str, str, str, int, float, float, float]] = []
    for region, countries in regions:
        for country, country_weight in countries:
            for product_index, (product, price, margin) in enumerate(products):
                for month_index, (serial, month_weight) in enumerate(months):
                    wobble = 1 + ((len(country) * 7 + product_index * 5 + month_index * 3) % 11 - 5) / 40
                    weight = country_weight * product_weight[product_index] * month_weight * wobble
                    raw.append((region, country, product, serial, price, margin, weight))
    scale = target_revenue / sum(item[6] for item in raw)

    sales_header = ["Region", "Country", "Product", "Month", "Units", "Unit price",
                    "Revenue", "Margin"]
    sales_rows = [
        f'<row r="1" ht="24" customHeight="1">'
        + text_cell("A1", "Q3 FY2026 sales by region, country and product", TITLE) + "</row>",
        '<row r="2">' + text_cell("A2", "Northwind Analytics  |  USD  |  "
                                  "Subscription revenue, July to September 2026", SUBTITLE) + "</row>",
        '<row r="4" ht="20" customHeight="1">' + "".join(
            text_cell(f"{column(index)}4", name, HEAD if index < 4 else HEAD_RIGHT)
            for index, name in enumerate(sales_header)) + "</row>",
    ]
    row_number = 5
    subtotal_rows: list[int] = []
    region_totals: dict[str, tuple[float, float, int]] = {}
    for region, _ in regions:
        first = row_number
        region_units = 0
        region_revenue = 0.0
        region_profit = 0.0
        for item in (entry for entry in raw if entry[0] == region):
            _, country, product, serial, price, margin, weight = item
            units = max(1, round(weight * scale / price))
            revenue = units * price
            row_margin = margin + ((units % 7) - 3) / 200
            region_units += units
            region_revenue += revenue
            region_profit += revenue * row_margin
            r = row_number
            sales_rows.append(
                f'<row r="{r}">'
                + text_cell(f"A{r}", region, TEXT)
                + text_cell(f"B{r}", country, TEXT)
                + text_cell(f"C{r}", product, TEXT)
                + number_cell(f"D{r}", serial, MONTH)
                + number_cell(f"E{r}", units, COUNT)
                + number_cell(f"F{r}", price, PRICE)
                + number_cell(f"G{r}", revenue, MONEY, f"E{r}*F{r}")
                + number_cell(f"H{r}", row_margin, PERCENT)
                + "</row>"
            )
            row_number += 1
        last = row_number - 1
        r = row_number
        region_totals[region] = (region_revenue, region_profit, region_units)
        sales_rows.append(
            f'<row r="{r}">'
            + text_cell(f"A{r}", f"{region} total", TOTAL_TEXT)
            + "".join(f'<c r="{column(index)}{r}" s="{TOTAL_TEXT}"/>' for index in (1, 2, 3))
            + number_cell(f"E{r}", region_units, TOTAL_COUNT, f"SUBTOTAL(9,E{first}:E{last})")
            + f'<c r="F{r}" s="{TOTAL_TEXT}"/>'
            + number_cell(f"G{r}", region_revenue, TOTAL_MONEY, f"SUBTOTAL(9,G{first}:G{last})")
            + number_cell(f"H{r}", region_profit / region_revenue, TOTAL_PERCENT)
            + "</row>"
        )
        subtotal_rows.append(r)
        row_number += 2
    total_units = sum(value[2] for value in region_totals.values())
    total_revenue = sum(value[0] for value in region_totals.values())
    total_profit = sum(value[1] for value in region_totals.values())
    r = row_number
    sales_rows.append(
        f'<row r="{r}" ht="20" customHeight="1">'
        + text_cell(f"A{r}", "Grand total", GRAND_TEXT)
        + "".join(f'<c r="{column(index)}{r}" s="{GRAND_TEXT}"/>' for index in (1, 2, 3))
        + number_cell(f"E{r}", total_units, GRAND_COUNT, f"SUBTOTAL(9,E5:E{r - 1})")
        + f'<c r="F{r}" s="{GRAND_TEXT}"/>'
        + number_cell(f"G{r}", total_revenue, GRAND_MONEY, f"SUBTOTAL(9,G5:G{r - 1})")
        + number_cell(f"H{r}", total_profit / total_revenue, GRAND_PERCENT)
        + "</row>"
    )
    sales_last_row = r

    # ---- Sheet 1: income statement, USD thousands -------------------------
    q3_subscription = round(total_revenue / 1000)
    subscription = [36_310, 37_220, q3_subscription, 44_900]
    services = [5_490, 5_780, 48_200 - q3_subscription, 6_600]
    revenue = [s + v for s, v in zip(subscription, services)]
    cost = [round(value * share) for value, share in zip(revenue, [0.307, 0.302, 0.286, 0.284])]
    sales_marketing = [12_420, 12_960, 13_480, 14_100]
    research = [8_910, 9_150, 9_620, 10_050]
    admin = [3_870, 3_910, 4_020, 4_150]
    prior_year = {"revenue": 141_600, "gross": 96_900, "opex": 92_300}

    pl_header = ["USD thousands", "Q1 FY26", "Q2 FY26", "Q3 FY26", "Q4 FY26 (fcst)", "FY2026", "FY2025"]
    pl_rows = [
        '<row r="1" ht="24" customHeight="1">'
        + text_cell("A1", "Northwind Analytics  |  FY2026 income statement", TITLE) + "</row>",
        '<row r="2">' + text_cell("A2", "Management accounts, unaudited. Q4 is the October forecast.",
                                  SUBTITLE) + "</row>",
        '<row r="4" ht="20" customHeight="1">' + "".join(
            text_cell(f"{column(index)}4", name, HEAD if index == 0 else HEAD_RIGHT)
            for index, name in enumerate(pl_header)) + "</row>",
    ]
    current = 5

    def pl_line(label: str, values: list[float], prior: float, kind: str = "line",
                formula: str | None = None, full_year: float | None = None,
                indent: bool = False) -> int:
        """One statement row; ratio rows pass their full-year value explicitly."""
        nonlocal current
        r = current
        label_style, value_style = {
            "line": (TEXT_INDENT if indent else TEXT, MONEY),
            "total": (TOTAL_TEXT, TOTAL_MONEY),
            "grand": (GRAND_TEXT, GRAND_MONEY),
            "ratio": (NOTE_INDENT if indent else NOTE, PERCENT),
        }[kind]
        cells = text_cell(f"A{r}", label, label_style)
        for index, value in enumerate(values):
            letter = column(index + 1)
            cells += number_cell(f"{letter}{r}", value, value_style,
                                 formula.format(c=letter) if formula else None)
        if full_year is None:
            cells += number_cell(f"F{r}", sum(values), value_style, f"SUM(B{r}:E{r})")
        else:
            cells += number_cell(f"F{r}", full_year, value_style)
        cells += number_cell(f"G{r}", prior, value_style)
        pl_rows.append(f'<row r="{r}">{cells}</row>')
        current += 1
        return r

    def section(label: str) -> None:
        nonlocal current
        pl_rows.append(f'<row r="{current}">' + text_cell(f"A{current}", label, SECTION) + "</row>")
        current += 1

    section("Revenue")
    first = pl_line("Subscription", subscription, 124_100, indent=True)
    pl_line("Professional services", services, 17_500, indent=True)
    revenue_row = pl_line("Total revenue", revenue, prior_year["revenue"], "total",
                          f"SUM({{c}}{first}:{{c}}{first + 1})")
    current += 1
    cost_row = pl_line("Cost of revenue", cost, prior_year["revenue"] - prior_year["gross"])
    gross = [v - c for v, c in zip(revenue, cost)]
    gross_row = pl_line("Gross profit", gross, prior_year["gross"], "total",
                        f"{{c}}{revenue_row}-{{c}}{cost_row}")
    pl_line("Gross margin", [g / v for g, v in zip(gross, revenue)],
            prior_year["gross"] / prior_year["revenue"], "ratio",
            full_year=sum(gross) / sum(revenue), indent=True)
    current += 1
    section("Operating expenses")
    opex_first = pl_line("Sales and marketing", sales_marketing, 46_800, indent=True)
    pl_line("Research and development", research, 33_600, indent=True)
    pl_line("General and administrative", admin, 11_900, indent=True)
    opex = [a + b + c for a, b, c in zip(sales_marketing, research, admin)]
    opex_row = pl_line("Total operating expenses", opex, prior_year["opex"], "total",
                       f"SUM({{c}}{opex_first}:{{c}}{opex_first + 2})")
    current += 1
    operating = [g - o for g, o in zip(gross, opex)]
    pl_line("Operating income", operating, prior_year["gross"] - prior_year["opex"], "grand",
            f"{{c}}{gross_row}-{{c}}{opex_row}")
    pl_line("Operating margin", [o / v for o, v in zip(operating, revenue)],
            (prior_year["gross"] - prior_year["opex"]) / prior_year["revenue"], "ratio",
            full_year=sum(operating) / sum(revenue), indent=True)
    current += 1
    pl_rows.append(
        f'<row r="{current}">'
        + text_cell(f"A{current}", "Q3 subscription revenue ties to the Q3 sales sheet. "
                    "FY2025 figures are audited.", NOTE)
        + "</row>"
    )
    pl_last_row = current

    # Titles, notes and total labels are not merged: like Excel, docsvg lets
    # text run on into the empty cells beside it.
    def worksheet(dimension: str, columns: str, rows: list[str],
                  orientation: str, centred: bool = False, extra: str = "") -> bytes:
        print_options = '<printOptions horizontalCentered="1"/>' if centred else ""
        return (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
            f'xmlns:r="{R}">'
            f'<dimension ref="{dimension}"/>'
            '<sheetViews><sheetView workbookViewId="0" showGridLines="0"/></sheetViews>'
            f"<cols>{columns}</cols>"
            f"<sheetData>{''.join(rows)}</sheetData>"
            f"{print_options}"
            '<pageMargins left="0.5" right="0.5" top="0.7" bottom="0.7" header="0.3" footer="0.3"/>'
            f'<pageSetup orientation="{orientation}" paperSize="9"/>'
            f"{extra}</worksheet>"
        ).encode()

    def widths(*values: float) -> str:
        return "".join(
            f'<col min="{index + 1}" max="{index + 1}" width="{value}" customWidth="1"/>'
            for index, value in enumerate(values)
        )

    pl_sheet = worksheet(f"A1:G{pl_last_row}", widths(32, 12, 12, 12, 15, 13, 13), pl_rows,
                         "landscape", centred=True)
    sales_sheet = worksheet(f"A1:H{sales_last_row}", widths(14, 14.5, 15, 9, 7, 10, 12, 8),
                            sales_rows, "portrait")

    # ---- Sheet 3: Q3 summary, read from the sales sheet --------------------
    summary_rows = [
        '<row r="1" ht="30" customHeight="1">'
        + text_cell("A1", "Q3 FY2026 summary", TITLE) + "</row>",
        '<row r="2">' + text_cell("A2", "Subscription revenue by region, from the Q3 sales sheet. USD.",
                                  SUBTITLE) + "</row>",
        '<row r="4" ht="20" customHeight="1">'
        + text_cell("A4", "Region", HEAD) + text_cell("B4", "Revenue", HEAD_RIGHT)
        + text_cell("C4", "Share", HEAD_RIGHT) + "</row>",
    ]
    first_region_row = 5
    total_row = first_region_row + len(regions)
    for offset, ((region, _), subtotal) in enumerate(zip(regions, subtotal_rows)):
        r = first_region_row + offset
        region_revenue = region_totals[region][0]
        summary_rows.append(
            f'<row r="{r}">'
            + text_cell(f"A{r}", region, TEXT)
            + number_cell(f"B{r}", region_revenue, MONEY, f"'Q3 sales'!G{subtotal}")
            + number_cell(f"C{r}", region_revenue / total_revenue, PERCENT, f"B{r}/B${total_row}")
            + "</row>"
        )
    summary_rows.append(
        f'<row r="{total_row}">'
        + text_cell(f"A{total_row}", "Total", TOTAL_TEXT)
        + number_cell(f"B{total_row}", total_revenue, TOTAL_MONEY,
                      f"SUM(B{first_region_row}:B{total_row - 1})")
        + number_cell(f"C{total_row}", 1, TOTAL_PERCENT, f"SUM(C{first_region_row}:C{total_row - 1})")
        + "</row>"
    )
    note_row = total_row + 2
    summary_rows.append(
        f'<row r="{note_row}">'
        + text_cell(f"A{note_row}", "The chart and the table share the same cells; the logo is an "
                    "embedded picture.", NOTE)
        + "</row>"
    )
    footer = ("<headerFooter><oddFooter>&amp;L&amp;8Northwind Analytics  |  Management accounts"
              "&amp;R&amp;8Page &amp;P of &amp;N</oddFooter></headerFooter>")
    summary_sheet = worksheet(f"A1:E{note_row}", widths(24, 16, 10, 14, 14), summary_rows,
                              "portrait", extra=footer + '<drawing r:id="rId1"/>')

    def emu(points: float) -> int:
        return round(points * 12700)

    def anchor_marker(tag: str, column_index: int, row_index: int) -> str:
        return (f"<xdr:{tag}><xdr:col>{column_index}</xdr:col><xdr:colOff>0</xdr:colOff>"
                f"<xdr:row>{row_index}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:{tag}>")

    drawing_ns = "http://schemas.openxmlformats.org/drawingml/2006"
    summary_drawing = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<xdr:wsDr xmlns:xdr="{drawing_ns}/spreadsheetDrawing" xmlns:a="{drawing_ns}/main" '
        f'xmlns:r="{R}">'
        # The logo: 144 x 42 pt from the top of column D.
        '<xdr:oneCellAnchor>' + anchor_marker("from", 3, 0)
        + f'<xdr:ext cx="{emu(144)}" cy="{emu(42)}"/>'
        '<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Northwind logo" descr="Northwind Analytics logo"/>'
        '<xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr>'
        '<xdr:blipFill><a:blip r:embed="rId1"/><a:stretch><a:fillRect/></a:stretch></xdr:blipFill>'
        '<xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr></xdr:pic>'
        "<xdr:clientData/></xdr:oneCellAnchor>"
        # The chart under the table, A13:E33.
        '<xdr:twoCellAnchor>' + anchor_marker("from", 0, note_row + 1)
        + anchor_marker("to", 5, note_row + 21)
        + '<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="3" name="Revenue by region"/>'
        '<xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>'
        '<xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic>'
        f'<a:graphicData uri="{drawing_ns}/chart"><c:chart xmlns:c="{drawing_ns}/chart" r:id="rId2"/>'
        "</a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:twoCellAnchor>"
        "</xdr:wsDr>"
    ).encode()
    region_names = "".join(f'<c:pt idx="{index}"><c:v>{name}</c:v></c:pt>'
                           for index, (name, _) in enumerate(regions))
    region_values = "".join(f'<c:pt idx="{index}"><c:v>{round(region_totals[name][0])}</c:v></c:pt>'
                            for index, (name, _) in enumerate(regions))
    last_region_row = total_row - 1
    summary_chart = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<c:chartSpace xmlns:c="{drawing_ns}/chart" xmlns:a="{drawing_ns}/main" xmlns:r="{R}">'
        "<c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>Q3 revenue by region (USD)</a:t>"
        '</a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/>'
        '<c:plotArea><c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/>'
        '<c:varyColors val="0"/><c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:v>Revenue</c:v></c:tx>'
        f"<c:cat><c:strRef><c:f>'Q3 summary'!$A${first_region_row}:$A${last_region_row}</c:f>"
        f'<c:strCache><c:ptCount val="{len(regions)}"/>{region_names}</c:strCache></c:strRef></c:cat>'
        f"<c:val><c:numRef><c:f>'Q3 summary'!$B${first_region_row}:$B${last_region_row}</c:f>"
        f'<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{len(regions)}"/>'
        f"{region_values}</c:numCache></c:numRef></c:val></c:ser>"
        '<c:axId val="1"/><c:axId val="2"/></c:barChart>'
        '<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="maxMin"/></c:scaling>'
        '<c:delete val="0"/><c:axPos val="l"/><c:crossAx val="2"/></c:catAx>'
        '<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling>'
        '<c:delete val="0"/><c:axPos val="b"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>'
        '</c:plotArea><c:plotVisOnly val="1"/></c:chart></c:chartSpace>'
    ).encode()

    shared_strings = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        f'count="{len(strings)}" uniqueCount="{len(strings)}">'
        + "".join(f'<si><t xml:space="preserve">{value}</t></si>' for value in strings)
        + "</sst>"
    ).encode()

    navy, teal, mist, rule = "FF0B2545", "FF13807A", "FFF2F5F8", "FF9DB4CC"
    styles = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
        '<numFmts count="4">'
        '<numFmt numFmtId="164" formatCode="&quot;$&quot;#,##0"/>'
        '<numFmt numFmtId="165" formatCode="0.0%"/>'
        '<numFmt numFmtId="166" formatCode="mmm yyyy"/>'
        '<numFmt numFmtId="167" formatCode="&quot;$&quot;#,##0.00"/>'
        "</numFmts>"
        '<fonts count="6">'
        '<font><sz val="10"/><color rgb="FF1F2933"/><name val="Arial"/></font>'
        f'<font><b/><sz val="15"/><color rgb="{navy}"/><name val="Arial"/></font>'
        '<font><i/><sz val="9"/><color rgb="FF5B6B7B"/><name val="Arial"/></font>'
        '<font><b/><sz val="10"/><color rgb="FFFFFFFF"/><name val="Arial"/></font>'
        f'<font><b/><sz val="10"/><color rgb="{navy}"/><name val="Arial"/></font>'
        '<font><sz val="9"/><color rgb="FF5B6B7B"/><name val="Arial"/></font>'
        "</fonts>"
        '<fills count="5"><fill><patternFill patternType="none"/></fill>'
        '<fill><patternFill patternType="gray125"/></fill>'
        f'<fill><patternFill patternType="solid"><fgColor rgb="{navy}"/><bgColor indexed="64"/></patternFill></fill>'
        f'<fill><patternFill patternType="solid"><fgColor rgb="{mist}"/><bgColor indexed="64"/></patternFill></fill>'
        f'<fill><patternFill patternType="solid"><fgColor rgb="{teal}"/><bgColor indexed="64"/></patternFill></fill>'
        "</fills>"
        '<borders count="3"><border><left/><right/><top/><bottom/><diagonal/></border>'
        f'<border><left/><right/><top style="thin"><color rgb="{rule}"/></top>'
        f'<bottom style="thin"><color rgb="{rule}"/></bottom><diagonal/></border>'
        '<border><left/><right/><top/><bottom style="hair"><color rgb="FFD5DDE5"/></bottom><diagonal/></border>'
        "</borders>"
        '<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
        '<cellXfs count="23">'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>'
        '<xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
        '<xf numFmtId="0" fontId="2" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
        '<xf numFmtId="0" fontId="3" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>'
        '<xf numFmtId="0" fontId="3" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1" '
        'applyAlignment="1"><alignment horizontal="right"/></xf>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="2" xfId="0" applyBorder="1"/>'
        '<xf numFmtId="164" fontId="0" fillId="0" borderId="2" xfId="0" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="165" fontId="0" fillId="0" borderId="2" xfId="0" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="4" fillId="3" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="164" fontId="4" fillId="3" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" '
        'applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="165" fontId="4" fillId="3" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" '
        'applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="4" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
        '<xf numFmtId="166" fontId="0" fillId="0" borderId="2" xfId="0" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="3" fontId="0" fillId="0" borderId="2" xfId="0" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="3" fontId="4" fillId="3" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" '
        'applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="3" fillId="4" borderId="0" xfId="0" applyFont="1" applyFill="1"/>'
        '<xf numFmtId="164" fontId="3" fillId="4" borderId="0" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1"/>'
        '<xf numFmtId="165" fontId="3" fillId="4" borderId="0" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1"/>'
        '<xf numFmtId="3" fontId="3" fillId="4" borderId="0" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1"/>'
        '<xf numFmtId="167" fontId="0" fillId="0" borderId="2" xfId="0" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="5" fillId="0" borderId="0" xfId="0" applyFont="1"/>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="2" xfId="0" applyBorder="1" '
        'applyAlignment="1"><alignment indent="1"/></xf>'
        '<xf numFmtId="0" fontId="5" fillId="0" borderId="2" xfId="0" applyFont="1" '
        'applyBorder="1" applyAlignment="1"><alignment indent="1"/></xf>'
        "</cellXfs></styleSheet>"
    ).encode()

    workbook = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
        f'xmlns:r="{R}"><sheets>'
        '<sheet name="Income statement" sheetId="1" r:id="rId1"/>'
        '<sheet name="Q3 sales" sheetId="2" r:id="rId4"/>'
        '<sheet name="Q3 summary" sheetId="3" r:id="rId5"/></sheets>'
        '<definedNames><definedName name="_xlnm.Print_Titles" localSheetId="1">'
        "'Q3 sales'!$4:$4</definedName></definedNames></workbook>"
    ).encode()

    sheet_kinds = "application/vnd.openxmlformats-officedocument.spreadsheetml"
    write_package(
        path,
        {
            "[Content_Types].xml": content_types(
                {"rels": "application/vnd.openxmlformats-package.relationships+xml",
                 "png": "image/png"},
                {
                    "/xl/workbook.xml": f"{sheet_kinds}.sheet.main+xml",
                    "/xl/worksheets/sheet1.xml": f"{sheet_kinds}.worksheet+xml",
                    "/xl/worksheets/sheet2.xml": f"{sheet_kinds}.worksheet+xml",
                    "/xl/worksheets/sheet3.xml": f"{sheet_kinds}.worksheet+xml",
                    "/xl/drawings/drawing1.xml":
                        "application/vnd.openxmlformats-officedocument.drawing+xml",
                    "/xl/charts/chart1.xml":
                        "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
                    "/xl/sharedStrings.xml": f"{sheet_kinds}.sharedStrings+xml",
                    "/xl/styles.xml": f"{sheet_kinds}.styles+xml",
                },
            ),
            "_rels/.rels": relationships(("rId1", f"{R}/officeDocument", "xl/workbook.xml")),
            "xl/workbook.xml": workbook,
            "xl/_rels/workbook.xml.rels": relationships(
                ("rId1", f"{R}/worksheet", "worksheets/sheet1.xml"),
                ("rId2", f"{R}/sharedStrings", "sharedStrings.xml"),
                ("rId3", f"{R}/styles", "styles.xml"),
                ("rId4", f"{R}/worksheet", "worksheets/sheet2.xml"),
                ("rId5", f"{R}/worksheet", "worksheets/sheet3.xml"),
            ),
            "xl/worksheets/sheet1.xml": pl_sheet,
            "xl/worksheets/sheet2.xml": sales_sheet,
            "xl/worksheets/sheet3.xml": summary_sheet,
            "xl/worksheets/_rels/sheet3.xml.rels": relationships(
                ("rId1", f"{R}/drawing", "../drawings/drawing1.xml")),
            "xl/drawings/drawing1.xml": summary_drawing,
            "xl/drawings/_rels/drawing1.xml.rels": relationships(
                ("rId1", f"{R}/image", "../media/image1.png"),
                ("rId2", f"{R}/chart", "../charts/chart1.xml")),
            "xl/charts/chart1.xml": summary_chart,
            "xl/media/image1.png": northwind_logo(),
            "xl/sharedStrings.xml": shared_strings,
            "xl/styles.xml": styles,
        },
    )


# --------------------------------------------------------------------------
# drawio
# --------------------------------------------------------------------------


def build_drawio(path: Path) -> None:
    """Write a two-page draw.io file with its diagram bodies left readable.

    The editor compresses each `<diagram>` by default and docsvg reads that
    form too, but a sample is more useful as XML anyone can open and diff.
    """

    def attribute(text: str) -> str:
        # A label is HTML, so `<br>` and the like must be escaped to sit in an
        # XML attribute; draw.io's own parser stops at a bare `<` there.
        return (text.replace("&", "&amp;").replace("<", "&lt;")
                .replace(">", "&gt;").replace('"', "&quot;"))

    def cell(identity: str, label: str, style: str, x: int, y: int,
             width: int, height: int, parent: str = "1") -> str:
        return (
            f'        <mxCell id="{identity}" value="{attribute(label)}" style="{style}" '
            f'vertex="1" parent="{parent}">\n'
            f'          <mxGeometry x="{x}" y="{y}" width="{width}" '
            f'height="{height}" as="geometry"/>\n'
            "        </mxCell>"
        )

    def edge(identity: str, label: str, style: str, source: str, target: str) -> str:
        return (
            f'        <mxCell id="{identity}" value="{attribute(label)}" style="{style}" '
            f'edge="1" parent="1" source="{source}" target="{target}">\n'
            '          <mxGeometry relative="1" as="geometry"/>\n'
            "        </mxCell>"
        )

    rounded = "rounded=1;whiteSpace=wrap;html=1;"
    orthogonal = "edgeStyle=orthogonalEdgeStyle;rounded=1;html=1;"
    flow = "\n".join([
        cell("intake", "Upload document", "ellipse;whiteSpace=wrap;html=1;"
             "fillColor=#D5E8D4;strokeColor=#82B366;", 40, 40, 160, 60),
        cell("check", "Supported<br>format?", "rhombus;whiteSpace=wrap;html=1;"
             "fillColor=#FFF2CC;strokeColor=#D6B656;", 60, 150, 120, 90),
        cell("convert", "Convert to SVG pages", rounded + "shadow=1;", 260, 165, 180, 60),
        cell("reject", "Report unsupported input", rounded
             + "fillColor=#F8CECC;strokeColor=#B85450;", 20, 300, 200, 60),
        cell("store", "conversion.json", "shape=cylinder3;whiteSpace=wrap;html=1;"
             "size=12;fillColor=#DAE8FC;strokeColor=#6C8EBF;", 290, 300, 120, 70),
        edge("yes", "yes", orthogonal, "check", "convert"),
        edge("no", "no", orthogonal + "dashed=1;", "check", "reject"),
        edge("start", "", orthogonal, "intake", "check"),
        edge("record", "warnings", "html=1;curved=1;endArrow=open;", "convert", "store"),
    ])
    lanes = "\n".join([
        cell("lane", "Reader", "swimlane;html=1;startSize=26;"
             "fillColor=#E1D5E7;strokeColor=#9673A6;", 40, 40, 380, 130),
        cell("parse", "Parse", rounded, 30, 50, 120, 50, parent="lane"),
        cell("layout", "Build page IR", rounded, 210, 50, 130, 50, parent="lane"),
        cell("writer", "SVG writer", "shape=process;whiteSpace=wrap;html=1;", 130, 220, 180, 60),
        edge("step", "", orthogonal, "parse", "layout"),
        edge("emit", "one page", orthogonal, "layout", "writer"),
    ])
    body = "\n".join([
        '<mxfile host="document-svg" version="1.0">',
        '  <diagram id="flow" name="Conversion flow">',
        '    <mxGraphModel dx="900" dy="700" grid="1" gridSize="10" '
        'pageWidth="850" pageHeight="1100" background="#FFFFFF">',
        "      <root>",
        '        <mxCell id="0"/>',
        '        <mxCell id="1" parent="0"/>',
        flow,
        "      </root>",
        "    </mxGraphModel>",
        "  </diagram>",
        '  <diagram id="lanes" name="Reader stages">',
        '    <mxGraphModel dx="900" dy="700" grid="1" gridSize="10" '
        'pageWidth="850" pageHeight="1100">',
        "      <root>",
        '        <mxCell id="0"/>',
        '        <mxCell id="1" parent="0"/>',
        lanes,
        "      </root>",
        "    </mxGraphModel>",
        "  </diagram>",
        '  <diagram id="shapes" name="Shape libraries">',
        '    <mxGraphModel dx="900" dy="700" grid="1" gridSize="10" '
        'pageWidth="850" pageHeight="1100">',
        "      <root>",
        '        <mxCell id="0"/>',
        '        <mxCell id="1" parent="0"/>',
        library_page(),
        "      </root>",
        "    </mxGraphModel>",
        "  </diagram>",
        "</mxfile>",
        "",
    ])
    path.write_text(body, encoding="utf-8")


def build_stencils(path: Path) -> None:
    """Write a small shape library, in the mxStencil form draw.io uses.

    draw.io's own libraries are not redistributed here, so the sample carries
    one written for it. `docsvg --stencils` reads this file the same way it
    reads the editor's.
    """

    path.write_text("""<shapes name="mxgraph.docsvg">
  <shape name="Gauge" w="100" h="100" aspect="fixed" strokewidth="inherit">
    <connections/>
    <background><ellipse x="0" y="0" w="100" h="100"/></background>
    <foreground>
      <fillstroke/>
      <path>
        <move x="50" y="50"/><line x="82" y="30"/>
        <move x="12" y="50"/><line x="20" y="50"/>
        <move x="88" y="50"/><line x="80" y="50"/>
        <move x="50" y="12"/><line x="50" y="20"/>
      </path>
      <stroke/>
      <fillcolor color="#2D6195"/>
      <ellipse x="44" y="44" w="12" h="12"/>
      <fill/>
    </foreground>
  </shape>
  <shape name="Tray" w="120" h="60" aspect="variable" strokewidth="inherit">
    <connections/>
    <background>
      <path>
        <move x="0" y="12"/><line x="12" y="0"/><line x="120" y="0"/>
        <line x="120" y="48"/><line x="108" y="60"/><line x="0" y="60"/>
        <close/>
      </path>
    </background>
    <foreground>
      <fillstroke/>
      <path><move x="0" y="12"/><line x="108" y="12"/><line x="120" y="0"/></path>
      <path><move x="108" y="12"/><line x="108" y="60"/></path>
      <stroke/>
    </foreground>
  </shape>
</shapes>
""", encoding="utf-8")


def library_page() -> str:
    """Cells for the page that draws shapes from a library and from itself."""

    inline = (
        '<shape h="10" w="10" aspect="variable" strokewidth="inherit"><connections/>'
        '<background><path><move x="0" y="10"/><line x="5" y="0"/><line x="10" y="10"/>'
        '<close/></path></background><foreground><fillstroke/></foreground></shape>'
    )
    quoted = urllib.parse.quote(inline, safe="!~*'()")
    compressor = zlib.compressobj(9, zlib.DEFLATED, -15)
    packed = base64.b64encode(compressor.compress(quoted.encode()) + compressor.flush()).decode()
    cells = [
        '        <mxCell id="gauge" value="From a library" '
        'style="shape=mxgraph.docsvg.gauge;html=1;verticalLabelPosition=bottom;verticalAlign=top;'
        'fillColor=#DAE8FC;strokeColor=#6C8EBF;" vertex="1" parent="1">\n'
        '          <mxGeometry x="40" y="40" width="100" height="100" as="geometry"/>\n'
        "        </mxCell>",
        '        <mxCell id="tray" value="Also from a library" '
        'style="shape=mxgraph.docsvg.tray;html=1;verticalLabelPosition=bottom;verticalAlign=top;'
        'fillColor=#D5E8D4;strokeColor=#82B366;" vertex="1" parent="1">\n'
        '          <mxGeometry x="200" y="60" width="160" height="80" as="geometry"/>\n'
        "        </mxCell>",
        f'        <mxCell id="inline" value="Carried by this file" '
        f'style="shape=stencil({packed});html=1;verticalLabelPosition=bottom;verticalAlign=top;'
        f'fillColor=#FFF2CC;strokeColor=#D6B656;" vertex="1" parent="1">\n'
        '          <mxGeometry x="420" y="60" width="100" height="80" as="geometry"/>\n'
        "        </mxCell>",
        '        <mxCell id="note" value="The first two need --stencils; the third needs nothing." '
        'style="text;html=1;align=left;verticalAlign=middle;whiteSpace=wrap;" vertex="1" parent="1">\n'
        '          <mxGeometry x="40" y="180" width="480" height="30" as="geometry"/>\n'
        "        </mxCell>",
    ]
    return "\n".join(cells)


# --------------------------------------------------------------------------
# CAD (DXF, Gerber, HP-GL)
# --------------------------------------------------------------------------


def build_dxf(path: Path) -> None:
    """Write an architectural floor plan sample in standard ASCII DXF format."""
    content = """0
SECTION
2
HEADER
9
$ACADVER
1
AC1009
0
ENDSEC
0
SECTION
2
TABLES
0
TABLE
2
LAYER
70
4
0
LAYER
2
WALLS
70
0
62
7
6
CONTINUOUS
0
LAYER
2
DOORS
70
0
62
1
6
CONTINUOUS
0
LAYER
2
FURNITURE
70
0
62
3
6
CONTINUOUS
0
LAYER
2
TEXT
70
0
62
4
6
CONTINUOUS
0
ENDTAB
0
ENDSEC
0
SECTION
2
ENTITIES
0
LINE
8
WALLS
10
0.0
20
0.0
11
400.0
21
0.0
0
LINE
8
WALLS
10
400.0
20
0.0
11
400.0
21
300.0
0
LINE
8
WALLS
10
400.0
20
300.0
11
0.0
21
300.0
0
LINE
8
WALLS
10
0.0
20
300.0
11
0.0
21
0.0
0
LINE
8
WALLS
10
150.0
20
0.0
11
150.0
21
300.0
0
LINE
8
DOORS
10
150.0
20
80.0
11
190.0
21
120.0
0
ARC
8
DOORS
10
150.0
20
80.0
40
40.0
50
0.0
51
90.0
0
CIRCLE
8
FURNITURE
10
280.0
20
150.0
40
45.0
0
TEXT
8
TEXT
10
50.0
20
160.0
40
14.0
1
CONFERENCE ROOM
0
TEXT
8
TEXT
10
230.0
20
250.0
40
14.0
1
OFFICE 101
0
ENDSEC
0
EOF
"""
    path.write_text(content, encoding="utf-8")


def build_gerber(path: Path) -> None:
    """Write a printed circuit board (PCB) sample in Gerber RS-274X format."""
    content = """%FSLAX25Y25*%
%MOMM*%
%LPD*%
%ADD10C,0.3000*%
%ADD11C,0.8000*%
%ADD12R,1.6000X1.6000*%
%ADD13O,2.0000X1.2000*%
D10*
X0500000Y0500000D02*
X4500000Y0500000D01*
X4500000Y3500000D01*
X0500000Y3500000D01*
X0500000Y0500000D01*
D12*
X1500000Y1500000D03*
X1500000Y2500000D03*
D13*
X3500000Y1500000D03*
X3500000Y2500000D03*
D11*
X2500000Y2000000D03*
D10*
X1500000Y1500000D02*
X2500000Y2000000D01*
X3500000Y2500000D01*
G36*
X2000000Y0800000D02*
X3000000Y0800000D01*
X3000000Y1200000D01*
X2000000Y1200000D01*
X2000000Y0800000D01*
G37*
M02*
"""
    path.write_text(content, encoding="utf-8")


def build_hpgl(path: Path) -> None:
    """Write an engineering plot in HP-GL / HP-GL/2 format."""
    content = (
        "IN;DF;IP0,0,10000,7500;SC0,1000,0,750;"
        "SP1;PW0.35;"
        "PA100,100;PD900,100,900,650,100,650,100,100;PU;"
        "SP2;PW0.5;"
        "PA500,375;CI200;"
        "SP3;PW0.25;"
        "PA300,375;PD700,375;PU;"
        "PA500,175;PD500,575;PU;"
        "SP4;PW0.35;"
        "PA500,375;AA500,375,90;"
        "SP0;\n"
    )
    path.write_text(content, encoding="utf-8")


def build_gcode(path: Path) -> None:
    """Write sample CNC milling G-code toolpath."""
    content = (
        "; Sample CNC milling toolpath\n"
        "G21 ; metric\n"
        "G90 ; absolute positioning\n"
        "G00 Z5.000 ; rapid lift\n"
        "G00 X10.000 Y10.000 ; rapid to start\n"
        "M03 S12000 ; spindle on\n"
        "G01 Z-1.500 F300 ; plunge\n"
        "G01 X90.000 Y10.000 F800 ; linear cut\n"
        "G02 X100.000 Y20.000 I0.0 J10.0 ; clockwise arc corner\n"
        "G01 X100.000 Y80.000 ; linear cut\n"
        "G02 X90.000 Y90.000 I-10.0 J0.0 ; clockwise arc corner\n"
        "G01 X10.000 Y90.000 ; linear cut\n"
        "G02 X0.000 Y80.000 I0.0 J-10.0 ; clockwise arc corner\n"
        "G01 X0.000 Y20.000 ; linear cut\n"
        "G02 X10.000 Y10.000 I10.0 J0.0 ; clockwise arc corner\n"
        "G00 Z5.000 ; rapid retract\n"
        "M05 ; spindle off\n"
        "M02 ; end of program\n"
    )
    path.write_text(content, encoding="utf-8")


def build_excellon(path: Path) -> None:
    """Write sample Excellon PCB drill file."""
    content = (
        "; Sample Excellon drill file\n"
        "M48\n"
        "METRIC,TZ\n"
        "T01C0.8\n"
        "T02C1.5\n"
        "T03C3.2\n"
        "%\n"
        "T01\n"
        "X10.000Y10.000\n"
        "X10.000Y20.000\n"
        "X20.000Y10.000\n"
        "X20.000Y20.000\n"
        "T02\n"
        "X50.000Y50.000\n"
        "X60.000Y50.000\n"
        "T03\n"
        "X5.000Y5.000\n"
        "X95.000Y5.000\n"
        "X95.000Y95.000\n"
        "X5.000Y95.000\n"
        "M30\n"
    )
    path.write_text(content, encoding="utf-8")


def build_stl(path: Path) -> None:
    """Write sample ASCII STL 3D geometry: a closed tetrahedron, wound
    counter-clockwise seen from outside as its facet normals say."""
    content = (
        "solid tetrahedron\n"
        "  facet normal 0 0 -1\n"
        "    outer loop\n"
        "      vertex 0 0 0\n"
        "      vertex 25 43.3 0\n"
        "      vertex 50 0 0\n"
        "    endloop\n"
        "  endfacet\n"
        "  facet normal 0 -0.816 0.577\n"
        "    outer loop\n"
        "      vertex 0 0 0\n"
        "      vertex 50 0 0\n"
        "      vertex 25 14.4 40\n"
        "    endloop\n"
        "  endfacet\n"
        "  facet normal 0.707 0.408 0.577\n"
        "    outer loop\n"
        "      vertex 50 0 0\n"
        "      vertex 25 43.3 0\n"
        "      vertex 25 14.4 40\n"
        "    endloop\n"
        "  endfacet\n"
        "  facet normal -0.707 0.408 0.577\n"
        "    outer loop\n"
        "      vertex 25 43.3 0\n"
        "      vertex 0 0 0\n"
        "      vertex 25 14.4 40\n"
        "    endloop\n"
        "  endfacet\n"
        "endsolid tetrahedron\n"
    )
    path.write_text(content, encoding="utf-8")


def build_vtk(path: Path) -> None:
    """Write sample VTK Legacy ASCII scalar simulation field."""
    content = (
        "# vtk DataFile Version 3.0\n"
        "Thermal stress 2D quad mesh\n"
        "ASCII\n"
        "DATASET UNSTRUCTURED_GRID\n"
        "POINTS 6 float\n"
        "0.0 0.0 0.0\n"
        "50.0 0.0 0.0\n"
        "100.0 0.0 0.0\n"
        "0.0 50.0 0.0\n"
        "50.0 50.0 0.0\n"
        "100.0 50.0 0.0\n"
        "CELLS 2 10\n"
        "4 0 1 4 3\n"
        "4 1 2 5 4\n"
        "CELL_TYPES 2\n"
        "9\n"
        "9\n"
        "CELL_DATA 2\n"
        "SCALARS temperature float 1\n"
        "LOOKUP_TABLE default\n"
        "25.5\n"
        "180.2\n"
    )
    path.write_text(content, encoding="utf-8")


def build_msh(path: Path) -> None:
    """Write sample Gmsh 2.2 FEA triangular/quad mesh."""
    content = (
        "$MeshFormat\n"
        "2.2 0 8\n"
        "$EndMeshFormat\n"
        "$Nodes\n"
        "4\n"
        "1 0.0 0.0 0.0\n"
        "2 100.0 0.0 0.0\n"
        "3 100.0 80.0 0.0\n"
        "4 0.0 80.0 0.0\n"
        "$EndNodes\n"
        "$Elements\n"
        "2\n"
        "1 2 2 1 1 1 2 3\n"
        "2 2 2 1 1 1 3 4\n"
        "$EndElements\n"
    )
    path.write_text(content, encoding="utf-8")


def build_su2(path: Path) -> None:
    """Write a small 2D SU2 mesh with four named boundary markers."""
    content = """NDIME= 2
NELEM= 4
5 0 1 4 0
5 1 2 4 1
5 2 3 4 2
5 3 0 4 3
NPOIN= 5
0.0 0.0 0
1.0 0.0 1
1.0 1.0 2
0.0 1.0 3
0.5 0.5 4
NMARK= 4
MARKER_TAG= lower
MARKER_ELEMS= 1
3 0 1
MARKER_TAG= right
MARKER_ELEMS= 1
3 1 2
MARKER_TAG= upper
MARKER_ELEMS= 1
3 2 3
MARKER_TAG= left
MARKER_ELEMS= 1
3 3 0
"""
    path.write_text(content, encoding="ascii")


def build_step(path: Path) -> None:
    """Write sample STEP ISO 10303-21 CAD assembly wireframe."""
    content = (
        "ISO-10303-21;\n"
        "HEADER;\n"
        "FILE_DESCRIPTION(('STEP AP203 Mechanical sample'),'2;1');\n"
        "FILE_NAME('sample.step','2026-09-10',('Engineer'),('Testing'),'','','');\n"
        "FILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));\n"
        "ENDSEC;\n"
        "DATA;\n"
        "#10 = CARTESIAN_POINT('', (0.0, 0.0, 0.0));\n"
        "#11 = CARTESIAN_POINT('', (60.0, 0.0, 0.0));\n"
        "#12 = CARTESIAN_POINT('', (60.0, 40.0, 0.0));\n"
        "#13 = CARTESIAN_POINT('', (0.0, 40.0, 0.0));\n"
        "#14 = CARTESIAN_POINT('', (0.0, 0.0, 30.0));\n"
        "#15 = CARTESIAN_POINT('', (60.0, 0.0, 30.0));\n"
        "#16 = CARTESIAN_POINT('', (60.0, 40.0, 30.0));\n"
        "#17 = CARTESIAN_POINT('', (0.0, 40.0, 30.0));\n"
        "#20 = VERTEX_POINT('', #10);\n"
        "#21 = VERTEX_POINT('', #11);\n"
        "#22 = VERTEX_POINT('', #12);\n"
        "#23 = VERTEX_POINT('', #13);\n"
        "#24 = VERTEX_POINT('', #14);\n"
        "#25 = VERTEX_POINT('', #15);\n"
        "#26 = VERTEX_POINT('', #16);\n"
        "#27 = VERTEX_POINT('', #17);\n"
        "#30 = EDGE_CURVE('', #20, #21, #0, .T.);\n"
        "#31 = EDGE_CURVE('', #21, #22, #0, .T.);\n"
        "#32 = EDGE_CURVE('', #22, #23, #0, .T.);\n"
        "#33 = EDGE_CURVE('', #23, #20, #0, .T.);\n"
        "#34 = EDGE_CURVE('', #24, #25, #0, .T.);\n"
        "#35 = EDGE_CURVE('', #25, #26, #0, .T.);\n"
        "#36 = EDGE_CURVE('', #26, #27, #0, .T.);\n"
        "#37 = EDGE_CURVE('', #27, #24, #0, .T.);\n"
        "#38 = EDGE_CURVE('', #20, #24, #0, .T.);\n"
        "#39 = EDGE_CURVE('', #21, #25, #0, .T.);\n"
        "#40 = EDGE_CURVE('', #22, #26, #0, .T.);\n"
        "#41 = EDGE_CURVE('', #23, #27, #0, .T.);\n"
        "ENDSEC;\n"
        "END-ISO-10303-21;\n"
    )
    path.write_text(content, encoding="utf-8")


def build_ifc(path: Path) -> None:
    """Write a small IFC4 tessellation with two placed building proxies."""
    content = """ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Synthetic IFC4 tessellation sample'),'2;1');
FILE_NAME('sample.ifc','2026-09-14T00:00:00',(''),'','document-svg','','');
FILE_SCHEMA(('IFC4'));
ENDSEC;
DATA;
#1=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(2000.,0.,0.),(2000.,1000.,0.),(0.,1000.,0.),(0.,0.,1000.),(2000.,0.,1000.),(2000.,1000.,1000.),(0.,1000.,1000.)),$);
#2=IFCTRIANGULATEDFACESET(#1,$,.T.,((1,4,3),(1,3,2),(5,6,7),(5,7,8),(1,2,6),(1,6,5),(2,3,7),(2,7,6),(3,4,8),(3,8,7),(4,1,5),(4,5,8)),$);
#3=IFCSHAPEREPRESENTATION($,'Body','Tessellation',(#2));
#4=IFCPRODUCTDEFINITIONSHAPE($,$,(#3));
#5=IFCCARTESIANPOINT((10000.,5000.,0.));
#6=IFCDIRECTION((0.,0.,1.));
#7=IFCDIRECTION((0.,1.,0.));
#8=IFCAXIS2PLACEMENT3D(#5,#6,#7);
#9=IFCLOCALPLACEMENT(#25,#8);
#10=IFCBUILDINGELEMENTPROXY('2L$!ProxyA',$,'Preview column',$,$,#9,#4,$,$);
#11=IFCCARTESIANPOINT((16000.,5000.,0.));
#12=IFCAXIS2PLACEMENT3D(#11,#6,#7);
#13=IFCLOCALPLACEMENT(#25,#12);
#14=IFCBUILDINGELEMENTPROXY('2L$!ProxyB',$,'Preview wall',$,$,#13,#4,$,$);
#15=IFCCARTESIANPOINT((0.,0.,0.));
#16=IFCAXIS2PLACEMENT3D(#15,$,$);
#17=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-5,#16,$);
#18=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#19=IFCUNITASSIGNMENT((#18));
#20=IFCPROJECT('2L$!Project',$,'Sample IFC model',$,$,$,$,(#17),#19);
#21=IFCLOCALPLACEMENT($,#16);
#22=IFCSITE('2L$!Site',$,'Site',$,$,#21,$,'Site',.ELEMENT.,$,$,$,$,$);
#23=IFCLOCALPLACEMENT(#21,#16);
#24=IFCBUILDING('2L$!Building',$,'Building',$,$,#23,$,'Building',.ELEMENT.,$,$);
#25=IFCLOCALPLACEMENT(#23,#16);
#26=IFCBUILDINGSTOREY('2L$!Storey',$,'Ground floor',$,$,#25,$,'Ground floor',.ELEMENT.,0.);
#27=IFCRELAGGREGATES('2L$!ProjectSite',$,$,$,#20,(#22));
#28=IFCRELAGGREGATES('2L$!SiteBuilding',$,$,$,#22,(#24));
#29=IFCRELAGGREGATES('2L$!BuildingStorey',$,$,$,#24,(#26));
#30=IFCRELCONTAINEDINSPATIALSTRUCTURE('2L$!Contains',$,$,$,(#10,#14),#26);
ENDSEC;
END-ISO-10303-21;
"""
    path.write_text(content, encoding="utf-8")


def build_ifczip(path: Path) -> None:
    """Package the generated root IFC SPF sample in the IFCZIP convention."""
    import zipfile

    info = zipfile.ZipInfo("sample.ifc", date_time=(1980, 1, 1, 0, 0, 0))
    info.create_system = 3
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = 0o600 << 16
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr(info, (SOURCE / "sample.ifc").read_bytes())


def build_obj(path: Path) -> None:
    """Write sample Wavefront OBJ 3D model."""
    content = (
        "# Sample 3D Pyramid OBJ\n"
        "v 0.0 0.0 0.0\n"
        "v 60.0 0.0 0.0\n"
        "v 60.0 60.0 0.0\n"
        "v 0.0 60.0 0.0\n"
        "v 30.0 30.0 50.0\n"
        "f 1 2 3 4\n"
        "f 1 2 5\n"
        "f 2 3 5\n"
        "f 3 4 5\n"
        "f 4 1 5\n"
    )
    path.write_text(content, encoding="utf-8")


def build_dot(path: Path) -> None:
    """Write sample Graphviz DOT architecture diagram."""
    content = (
        "digraph CloudMicroservices {\n"
        "  rankdir=LR;\n"
        "  node [shape=box, style=filled, fillcolor=\"#f8fafc\", color=\"#64748b\", fontname=\"sans-serif\"];\n"
        "  edge [color=\"#475569\", fontname=\"sans-serif\", fontsize=10];\n\n"
        "  Client [label=\"Client (Web/Mobile)\", shape=ellipse, fillcolor=\"#e0e7ff\", color=\"#4338ca\"];\n"
        "  CDN [label=\"Cloud CDN & WAF\", fillcolor=\"#e0f2fe\", color=\"#0284c7\"];\n"
        "  Gateway [label=\"API Gateway\", fillcolor=\"#dbeafe\", color=\"#2563eb\"];\n\n"
        "  AuthService [label=\"Auth Service (OAuth2/JWT)\", fillcolor=\"#fef3c7\", color=\"#d97706\"];\n"
        "  UserService [label=\"User Service\", fillcolor=\"#f1f5f9\", color=\"#475569\"];\n"
        "  OrderService [label=\"Order & Checkout Service\", fillcolor=\"#f1f5f9\", color=\"#475569\"];\n"
        "  PaymentService [label=\"Payment Gateway Service\", fillcolor=\"#fee2e2\", color=\"#dc2626\"];\n\n"
        "  UserDB [label=\"User DB (PostgreSQL)\", shape=cylinder, fillcolor=\"#ecfdf5\", color=\"#059669\"];\n"
        "  OrderDB [label=\"Order DB (PostgreSQL)\", shape=cylinder, fillcolor=\"#ecfdf5\", color=\"#059669\"];\n"
        "  RedisCache [label=\"Redis Cache Cluster\", shape=box, fillcolor=\"#fef2f2\", color=\"#ef4444\"];\n"
        "  MsgQueue [label=\"Kafka Message Queue\", shape=cds, fillcolor=\"#fefce8\", color=\"#ca8a04\"];\n"
        "  AnalyticsWorker [label=\"Analytics & Event Consumer\", fillcolor=\"#f3e8ff\", color=\"#7e22ce\"];\n\n"
        "  Client -> CDN [label=\"HTTPS / TLS 1.3\"];\n"
        "  CDN -> Gateway [label=\"Reverse Proxy\"];\n"
        "  Gateway -> AuthService [label=\"Validate Token\"];\n"
        "  Gateway -> UserService [label=\"REST /users\"];\n"
        "  Gateway -> OrderService [label=\"REST /orders\"];\n"
        "  OrderService -> PaymentService [label=\"gRPC /charge\"];\n\n"
        "  UserService -> UserDB [label=\"Read / Write\"];\n"
        "  UserService -> RedisCache [label=\"Query Cache\"];\n"
        "  OrderService -> OrderDB [label=\"ACID Transactions\"];\n"
        "  OrderService -> MsgQueue [label=\"Emit OrderCreated\"];\n"
        "  MsgQueue -> AnalyticsWorker [label=\"Consume Events\"];\n"
        "}\n"
    )
    path.write_text(content, encoding="utf-8")


def build_mermaid(path: Path) -> None:
    """Write sample Mermaid sequence diagram."""
    content = (
        "sequenceDiagram\n"
        "  autonumber\n"
        "  actor User as End User\n"
        "  participant Browser as Web Browser (SPA)\n"
        "  participant AuthServer as OAuth 2.0 Auth Server\n"
        "  participant Gateway as API Gateway\n"
        "  participant ResourceAPI as Protected Resource API\n\n"
        "  User->>Browser: Navigate to Login Page\n"
        "  Browser->>AuthServer: GET /oauth/authorize?client_id=web&scope=openid\n"
        "  AuthServer-->>Browser: 302 Redirect with Auth Code\n"
        "  Browser->>Gateway: POST /api/auth/callback (code, state)\n"
        "  Gateway->>AuthServer: POST /oauth/token (code, client_secret)\n"
        "  AuthServer-->>Gateway: 200 OK (access_token, id_token, refresh_token)\n"
        "  Gateway-->>Browser: Set-Cookie: session_jwt (HttpOnly, Secure)\n"
        "  Browser->>Gateway: GET /api/v1/user/profile (Cookie: session_jwt)\n"
        "  Gateway->>ResourceAPI: Forward Request (X-User-Id: 42)\n"
        "  ResourceAPI-->>Gateway: 200 OK { id: 42, name: \"Alice\", role: \"admin\" }\n"
        "  Gateway-->>Browser: JSON User Profile Response\n"
    )
    path.write_text(content, encoding="utf-8")


def build_tex(path: Path) -> None:
    """Write sample LaTeX mathematical formula."""
    content = r"\frac{1}{\sqrt{2\pi \sigma^2}} \sum (x_i - \mu)^2 + \lambda \sqrt{w^2 + \epsilon}" + "\n"
    path.write_text(content, encoding="utf-8")


def build_chart(path: Path) -> None:
    """Write sample Chart specification JSON."""
    spec = {
        "type": "bar",
        "title": "2026 Fiscal Performance (USD Millions)",
        "labels": ["Q1", "Q2", "Q3", "Q4"],
        "series": [
            {
                "name": "Gross Revenue",
                "data": [145.2, 182.6, 210.4, 268.9],
                "color": "#3b82f6",
            },
            {
                "name": "Operating Cost",
                "data": [95.0, 110.5, 128.0, 142.3],
                "color": "#ef4444",
            },
            {
                "name": "Net Income",
                "data": [50.2, 72.1, 82.4, 126.6],
                "color": "#10b981",
            },
        ],
    }
    path.write_text(json.dumps(spec, indent=2) + "\n", encoding="utf-8")


def build_markdown(path: Path) -> None:
    """Write sample GFM Markdown table."""
    content = (
        "# Cloud Compute Instance Offerings\n\n"
        "| Instance Family | vCPU | Memory (GiB) | Storage | Network Bandwidth | Hourly Rate | Status |\n"
        "| :--- | :---: | :---: | :--- | :---: | ---: | :---: |\n"
        "| c7g.large | 2 | 4.0 | EBS-Only | Up to 12.5 Gbps | $0.0725 | Active |\n"
        "| c7g.xlarge | 4 | 8.0 | EBS-Only | Up to 12.5 Gbps | $0.1450 | Active |\n"
        "| m7g.xlarge | 4 | 16.0 | EBS-Only | Up to 12.5 Gbps | $0.1632 | Active |\n"
        "| r7g.2xlarge | 8 | 64.0 | 1x 474 NVMe | 15 Gbps | $0.4352 | Active |\n"
        "| g5g.4xlarge | 16 | 64.0 | 1x 950 NVMe | 25 Gbps | $1.1760 | Beta |\n"
        "| p5.48xlarge | 192 | 2048.0 | 8x 3.84TB NVMe | 3200 Gbps | $98.3200 | Dedicated |\n"
    )
    path.write_text(content, encoding="utf-8")


def build_qr(path: Path) -> None:
    """Write sample QR payload URL."""
    path.write_text("https://github.com/ryusui-hiro/document-svg\n", encoding="utf-8")


def build_raster(path: Path) -> None:
    """Write sample monochrome raster signature/stamp PNG image."""
    import math

    width, height = 120, 60

    def pixel(x: int, y: int) -> tuple[int, int, int]:
        dx1 = x - 35
        dy1 = y - 30
        in_loop = 180 <= (dx1 * dx1 * 1.5 + dy1 * dy1 * 3.0) <= 320
        in_swoosh = abs(y - (30 + int(12 * math.sin(x / 14.0)))) <= 2 and 15 <= x <= 105
        in_underline = (y == 48 or y == 49) and 25 <= x <= 95
        if in_loop or in_swoosh or in_underline:
            return (20, 20, 30)
        return (255, 255, 255)

    path.write_bytes(png_bytes(width, height, pixel))


def build_ascii_grid(path: Path) -> None:
    """Write a small elevation grid with a transparent NoData coastline."""
    rows = [
        [-9999, -9999, 12, 13, 15, 17, 19, 20, 19, 17, 15, 13, 12, -9999],
        [-9999, 12, 14, 16, 18, 21, 23, 24, 23, 21, 18, 16, 14, 12],
        [12, 14, 17, 20, 24, 28, 31, 32, 31, 28, 24, 20, 17, 14],
        [13, 16, 20, 25, 30, 34, 37, 38, 37, 34, 30, 25, 20, 16],
        [14, 18, 23, 29, 34, 39, 42, 43, 42, 39, 34, 29, 23, 18],
        [13, 16, 20, 25, 30, 34, 37, 38, 37, 34, 30, 25, 20, 16],
        [-9999, 14, 17, 20, 24, 28, 31, 32, 31, 28, 24, 20, 17, 14],
        [-9999, -9999, 12, 13, 15, 17, 19, 20, 19, 17, 15, 13, 12, -9999],
    ]
    text = [
        "ncols 14",
        f"nrows {len(rows)}",
        "xllcorner 134.50",
        "yllcorner 34.50",
        "cellsize 0.01",
        "NODATA_VALUE -9999",
        *(" ".join(map(str, row)) for row in rows),
    ]
    path.write_text("\n".join(text) + "\n", encoding="ascii")


def build_dbase(path: Path) -> None:
    """Write a dBASE III parcel table with varied values and one deleted row."""
    import struct

    fields = [
        ("PARCEL_ID", b"N", 5, 0),
        ("OWNER", b"C", 24, 0),
        ("AREA_HA", b"F", 10, 2),
        ("INSPECT", b"L", 1, 0),
        ("BUILT", b"D", 8, 0),
    ]
    records = [
        ("01001", "Café Moreno", "12.75", "Y", "20080922", False),
        ("01002", "Willow Farm", "8.50", "N", "19960510", True),
        ("01003", "Riverside Co-op", "24.10", "Y", "20141103", False),
        ("01004", "North Orchard", "5.25", "?", "00000000", False),
        ("01005", "Juniper Estate", "31.80", "Y", "20220719", False),
        ("01006", "West Meadow", "16.40", "N", "19840301", False),
        ("01007", "Hillview Garden", "3.05", "Y", "20180730", False),
    ]
    header_length = 32 + len(fields) * 32 + 1
    record_length = 1 + sum(width for _, _, width, _ in fields)
    header = bytearray(header_length)
    header[0:4] = bytes((0x03, 125, 5, 28))
    struct.pack_into("<IHH", header, 4, len(records), header_length, record_length)
    header[29] = 0x57  # Windows-1252 language driver
    for index, (name, kind, width, decimals) in enumerate(fields):
        offset = 32 + index * 32
        header[offset:offset + len(name)] = name.encode("ascii")
        header[offset + 11] = kind[0]
        header[offset + 16] = width
        header[offset + 17] = decimals
    header[-1] = 0x0D
    payload = bytearray(header)
    for parcel_id, owner, area, inspected, built, deleted in records:
        payload.append(ord("*") if deleted else ord(" "))
        payload.extend(parcel_id.rjust(5).encode("ascii"))
        payload.extend(owner.encode("cp1252").ljust(24, b" "))
        payload.extend(area.rjust(10).encode("ascii"))
        payload.extend(inspected.encode("ascii"))
        payload.extend(built.encode("ascii"))
    payload.append(0x1A)
    path.write_bytes(payload)


def build_geopackage(path: Path) -> None:
    """Write a GeoPackage with a vector polygon layer and a raster tile layer."""
    import math
    import sqlite3

    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        path.unlink()
    connection = sqlite3.connect(path)
    connection.executescript(
        """
        PRAGMA application_id = 1196444487;
        PRAGMA user_version = 10400;
        CREATE TABLE gpkg_spatial_ref_sys (
            srs_name TEXT NOT NULL, srs_id INTEGER PRIMARY KEY,
            organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL,
            definition TEXT NOT NULL, description TEXT
        );
        CREATE TABLE gpkg_contents (
            table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL,
            identifier TEXT UNIQUE, description TEXT DEFAULT '',
            last_change DATETIME NOT NULL,
            min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE, srs_id INTEGER
        );
        CREATE TABLE gpkg_geometry_columns (
            table_name TEXT NOT NULL, column_name TEXT NOT NULL,
            geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL,
            z TINYINT NOT NULL, m TINYINT NOT NULL,
            PRIMARY KEY (table_name, column_name)
        );
        CREATE TABLE gpkg_tile_matrix_set (
            table_name TEXT NOT NULL PRIMARY KEY, srs_id INTEGER NOT NULL,
            min_x DOUBLE NOT NULL, min_y DOUBLE NOT NULL,
            max_x DOUBLE NOT NULL, max_y DOUBLE NOT NULL
        );
        CREATE TABLE gpkg_tile_matrix (
            table_name TEXT NOT NULL, zoom_level INTEGER NOT NULL,
            matrix_width INTEGER NOT NULL, matrix_height INTEGER NOT NULL,
            tile_width INTEGER NOT NULL, tile_height INTEGER NOT NULL,
            pixel_x_size DOUBLE NOT NULL, pixel_y_size DOUBLE NOT NULL,
            PRIMARY KEY (table_name, zoom_level)
        );
        """
    )
    connection.executemany(
        "INSERT INTO gpkg_spatial_ref_sys VALUES (?,?,?,?,?,?)",
        [
            ("Undefined Cartesian", -1, "NONE", -1, "undefined", ""),
            ("Undefined Geographic", 0, "NONE", 0, "undefined", ""),
            (
                "WGS 84",
                4326,
                "EPSG",
                4326,
                'GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]',
                "",
            ),
            (
                "WGS 84 / Pseudo-Mercator",
                3857,
                "EPSG",
                3857,
                'PROJCS["WGS 84 / Pseudo-Mercator",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]],PROJECTION["Mercator_1SP"],PARAMETER["central_meridian",0],PARAMETER["scale_factor",1],PARAMETER["false_easting",0],PARAMETER["false_northing",0],UNIT["metre",1]]',
                "",
            ),
        ],
    )

    def polygon_blob(rings: list[list[tuple[float, float]]]) -> bytes:
        wkb = bytearray(b"\x01" + struct.pack("<II", 3, len(rings)))
        for ring in rings:
            wkb.extend(struct.pack("<I", len(ring)))
            for coordinate in ring:
                wkb.extend(struct.pack("<2d", *coordinate))
        xs = [point[0] for ring in rings for point in ring]
        ys = [point[1] for ring in rings for point in ring]
        envelope = (min(xs), max(xs), min(ys), max(ys))
        return b"GP\x00\x03" + struct.pack("<i4d", 4326, *envelope) + bytes(wkb)

    outer = [(139.0, 35.0), (141.0, 35.0), (141.0, 37.0), (139.0, 37.0), (139.0, 35.0)]
    hole = [(139.7, 35.7), (139.7, 36.3), (140.3, 36.3), (140.3, 35.7), (139.7, 35.7)]
    harbor = [(141.2, 35.3), (141.8, 35.3), (141.8, 35.9), (141.2, 35.9), (141.2, 35.3)]
    connection.execute("CREATE TABLE districts (id INTEGER PRIMARY KEY, geom POLYGON, name TEXT)")
    connection.executemany(
        "INSERT INTO districts VALUES (?,?,?)",
        [
            (1, polygon_blob([outer, hole]), "Central district"),
            (2, polygon_blob([harbor]), "Harbor district"),
        ],
    )
    connection.execute(
        "INSERT INTO gpkg_contents(table_name,data_type,identifier,description,last_change,srs_id) "
        "VALUES('districts','features','Districts','Example polygon layer','2026-09-14T00:00:00.000Z',4326)"
    )
    connection.execute("INSERT INTO gpkg_geometry_columns VALUES('districts','geom','POLYGON',4326,0,0)")

    tile_width, tile_height = 256, 320
    radius = 6_378_137.0
    min_x = radius * math.radians(139.0)
    max_x = radius * math.radians(141.0)
    min_y = radius * math.log(math.tan(math.pi / 4 + math.radians(35.0) / 2))
    max_y = radius * math.log(math.tan(math.pi / 4 + math.radians(37.0) / 2))

    def map_pixel(x: int, y: int) -> tuple[int, int, int]:
        color = (242, 239, 226)
        if (18 <= x <= 86 and 30 <= y <= 100) or (160 <= x <= 232 and 190 <= y <= 276):
            color = (214, 231, 199)
        river_distance = abs(y - (228 - 0.47 * x))
        if river_distance < 11:
            color = (150, 204, 222)
        road_one = abs(y - (58 + 0.42 * x))
        road_two = abs(x - (196 - 0.22 * y))
        if road_one < 7 or road_two < 6:
            color = (201, 197, 187)
        if road_one < 4 or road_two < 3:
            color = (255, 252, 241)
        if river_distance < 11:
            color = (150, 204, 222)
        return color

    tile_png = png_bytes(tile_width, tile_height, map_pixel)
    connection.execute(
        "CREATE TABLE basemap (id INTEGER PRIMARY KEY, zoom_level INTEGER NOT NULL, "
        "tile_column INTEGER NOT NULL, tile_row INTEGER NOT NULL, tile_data BLOB NOT NULL, "
        "UNIQUE(zoom_level,tile_column,tile_row))"
    )
    connection.execute(
        "INSERT INTO gpkg_contents(table_name,data_type,identifier,description,last_change,srs_id) "
        "VALUES('basemap','tiles','Basemap','Self-authored illustrative map tile','2026-09-14T00:00:00.000Z',3857)"
    )
    connection.execute(
        "INSERT INTO gpkg_tile_matrix_set VALUES('basemap',3857,?,?,?,?)",
        (min_x, min_y, max_x, max_y),
    )
    connection.execute(
        "INSERT INTO gpkg_tile_matrix VALUES('basemap',10,1,1,?,?,?,?)",
        (tile_width, tile_height, (max_x - min_x) / tile_width, (max_y - min_y) / tile_height),
    )
    connection.execute("INSERT INTO basemap VALUES(1,10,0,0,?)", (tile_png,))

    connection.commit()
    connection.close()


def build_geojson_sequence(path: Path) -> None:
    """Write a heterogeneous RFC 8142 GeoJSON Text Sequence."""
    records = [
        {
            "type": "Feature",
            "id": "private-sample-point-id",
            "properties": {"name": "Private feature attribute"},
            "geometry": {"type": "Point", "coordinates": [139.7, 35.6]},
        },
        {
            "type": "LineString",
            "coordinates": [[139.0, 35.0], [139.7, 35.6], [140.3, 36.2]],
        },
        {
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "properties": {"category": "omitted"},
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[[139.3, 35.2], [140.0, 35.2], [140.0, 35.8], [139.3, 35.8], [139.3, 35.2]]],
                    },
                }
            ],
        },
    ]
    path.write_bytes(
        b"".join(
            b"\x1e" + json.dumps(record, separators=(",", ":"), ensure_ascii=False).encode("utf-8") + b"\n"
            for record in records
        )
    )


def build_topojson(path: Path) -> None:
    """Write a quantized TopoJSON topology with a shared polygon boundary."""
    topology = {
        "type": "Topology",
        "transform": {"scale": [0.01, 0.01], "translate": [139.0, 35.0]},
        "objects": {
            "districts": {
                "type": "GeometryCollection",
                "geometries": [
                    {"type": "Polygon", "arcs": [[0, 1, 2, 3]], "properties": {"name": "private west"}},
                    {"type": "Polygon", "arcs": [[4, 5, 6, -2]], "properties": {"name": "private east"}},
                ],
            },
            "stations": {
                "type": "Point",
                "coordinates": [150, 50],
                "properties": {"name": "private station"},
            },
        },
        # Arc 1 is shared by both district polygons; -2 uses it in reverse.
        # Every arc is delta-encoded according to the topology transform.
        "arcs": [
            [[0, 0], [100, 0]],
            [[100, 0], [0, 100]],
            [[100, 100], [-100, 0]],
            [[0, 100], [0, -100]],
            [[100, 0], [100, 0]],
            [[200, 0], [0, 100]],
            [[200, 100], [-100, 0]],
        ],
    }
    path.write_text(json.dumps(topology, indent=2) + "\n", encoding="utf-8")


def build_json_text_sequence(path: Path) -> None:
    """Write a heterogeneous RFC 7464 JSON Text Sequence."""
    records = [
        {"event": "ingest", "source": "field report", "features": 14},
        {"rows": [{"id": "A-1", "value": 12.5}, {"id": "B-2", "value": 8.75}]},
        ["validated", "rendered", "exported"],
        42,
    ]
    path.write_bytes(
        b"".join(
            b"\x1e" + json.dumps(record, separators=(",", ":"), ensure_ascii=False).encode("utf-8") + b"\n"
            for record in records
        )
    )


def build_toml(path: Path) -> None:
    """Write a nested inert TOML deployment configuration sample."""
    path.write_text(
        '''title = "Catalog deployment"
enabled = true
created_at = 2026-08-03T17:20:00Z
retry_delays = [1, 5, 30]
description = """Deploy the catalog API.
Configuration is shown as data and never executed."""

[service]
name = "catalog-api"
listen = "127.0.0.1:8080"
public = false

[service.limits]
requests_per_minute = 1200
burst = 50
error_rate = 0.25

[[targets]]
name = "staging"
regions = ["us-west-2", "eu-central-1"]

[[targets]]
name = "production"
regions = ["us-east-1", "ap-northeast-1"]
''',
        encoding="utf-8",
    )



def build_yaml(path: Path) -> None:
    """Write a YAML 1.2 config with sequences, an alias and a passive tag."""
    lines = [
        "---",
        "title: Catalog deployment",
        "enabled: true",
        "created_at: 2026-08-03T17:20:00Z",
        "retry_delays: [1, 5, 30]",
        "description: |",
        "  Deploy the catalog API.",
        "  Configuration is displayed as data.",
        "",
        "service:",
        "  name: catalog-api",
        "  listen: 127.0.0.1:8080",
        "  public: false",
        "  limits:",
        "    requests_per_minute: 1200",
        "    burst: 50",
        "    error_rate: 0.25",
        "",
        "targets:",
        "  - name: staging",
        "    regions: [us-west-2, eu-central-1]",
        "  - name: production",
        "    regions: [us-east-1, ap-northeast-1]",
        "",
        "defaults: &defaults",
        "  retries: 3",
        "use_defaults: *defaults",
        "literal_include: !include ./secrets.yml",
        "---",
        "kind: review",
        "request_id: 42",
        "...",
    ]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def build_generic_xml(path: Path) -> None:
    """Write a generic application configuration without a DTD or includes."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<application xmlns="urn:example:application" version="2" environment="production">
  <!-- Values are previewed as data; no setting is executed. -->
  <service id="catalog-api">
    <endpoint>https://api.example.invalid/v1</endpoint>
    <listen host="127.0.0.1" port="8080" />
    <limits requests-per-minute="1200" burst="50" />
  </service>
  <feature name="search" enabled="true">full-text &amp; faceted</feature>
  <feature name="exports" enabled="false" />
</application>
''',
        encoding="utf-8",
    )


def build_properties(path: Path) -> None:
    """Write a Java Properties file with continuations, escapes and overrides."""
    path.write_text(
        r'''# Catalog service settings
app.name=Catalog API
app.region=eu-west-1
app.url=https\://api.example.invalid/v1
app.timeout.ms=1500
feature.search.enabled=true
welcome=Hello,\u0020Caf\u00E9!
workflow.steps=compile\
    test\
    package
literal.placeholder=${HOME} is displayed as text
maintenance.message=
release.channel=old
release.channel=stable
emoji=\uD83D\uDE80
''',
        encoding="ascii",
    )


def build_bpmn(path: Path) -> None:
    """Write a BPMN 2.0 order workflow with explicit BPMN DI geometry."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
 xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
 xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
 xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
 id="Definitions_Order" targetNamespace="https://example.invalid/process">
 <bpmn:process id="Process_Order" name="Order fulfillment" isExecutable="false">
  <bpmn:startEvent id="Start_Order" name="Order received" />
  <bpmn:userTask id="Validate_Order" name="Validate order" />
  <bpmn:exclusiveGateway id="Stock_Check" name="In stock?" />
  <bpmn:serviceTask id="Ship_Order" name="Ship order" />
  <bpmn:userTask id="Notify_Customer" name="Notify customer" />
  <bpmn:endEvent id="End_Order" name="Complete" />
  <bpmn:sequenceFlow id="Flow_Start_Validate" sourceRef="Start_Order" targetRef="Validate_Order" />
  <bpmn:sequenceFlow id="Flow_Validate_Stock" sourceRef="Validate_Order" targetRef="Stock_Check" />
  <bpmn:sequenceFlow id="Flow_In_Stock" name="yes" sourceRef="Stock_Check" targetRef="Ship_Order" />
  <bpmn:sequenceFlow id="Flow_Out_Stock" name="no" sourceRef="Stock_Check" targetRef="Notify_Customer" />
  <bpmn:sequenceFlow id="Flow_Ship_Complete" sourceRef="Ship_Order" targetRef="End_Order" />
  <bpmn:sequenceFlow id="Flow_Notify_Complete" sourceRef="Notify_Customer" targetRef="End_Order" />
 </bpmn:process>
 <bpmndi:BPMNDiagram id="Diagram_Order" name="Order fulfillment">
  <bpmndi:BPMNPlane bpmnElement="Process_Order">
   <bpmndi:BPMNShape id="Shape_Start" bpmnElement="Start_Order"><dc:Bounds x="40" y="180" width="36" height="36" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Validate" bpmnElement="Validate_Order"><dc:Bounds x="140" y="160" width="120" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Stock" bpmnElement="Stock_Check"><dc:Bounds x="320" y="173" width="52" height="52" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Ship" bpmnElement="Ship_Order"><dc:Bounds x="470" y="70" width="130" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Notify" bpmnElement="Notify_Customer"><dc:Bounds x="470" y="280" width="130" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_End" bpmnElement="End_Order"><dc:Bounds x="690" y="190" width="36" height="36" /></bpmndi:BPMNShape>
   <bpmndi:BPMNEdge id="Edge_Start_Validate" bpmnElement="Flow_Start_Validate"><di:waypoint x="76" y="198" /><di:waypoint x="140" y="198" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Validate_Stock" bpmnElement="Flow_Validate_Stock"><di:waypoint x="260" y="198" /><di:waypoint x="320" y="199" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_In_Stock" bpmnElement="Flow_In_Stock"><di:waypoint x="360" y="173" /><di:waypoint x="410" y="108" /><di:waypoint x="470" y="108" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Out_Stock" bpmnElement="Flow_Out_Stock"><di:waypoint x="360" y="225" /><di:waypoint x="410" y="318" /><di:waypoint x="470" y="318" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Ship_Complete" bpmnElement="Flow_Ship_Complete"><di:waypoint x="600" y="108" /><di:waypoint x="650" y="108" /><di:waypoint x="708" y="190" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Notify_Complete" bpmnElement="Flow_Notify_Complete"><di:waypoint x="600" y="318" /><di:waypoint x="650" y="318" /><di:waypoint x="708" y="226" /></bpmndi:BPMNEdge>
  </bpmndi:BPMNPlane>
 </bpmndi:BPMNDiagram>
</bpmn:definitions>
''',
        encoding="utf-8",
    )


def build_dmn(path: Path) -> None:
    """Write a DMN 1.5 decision table with local input requirements."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="https://www.omg.org/spec/DMN/20230324/MODEL/"
 id="Definitions_Loan" name="Loan review" namespace="https://example.invalid/loan">
  <inputData id="ApplicantAge" name="Applicant age">
    <variable id="ApplicantAgeVariable" name="Applicant age" typeRef="number" />
  </inputData>
  <inputData id="CreditScore" name="Credit score">
    <variable id="CreditScoreVariable" name="Credit score" typeRef="number" />
  </inputData>
  <decision id="LoanDecision" name="Loan approval">
    <informationRequirement><requiredInput href="#ApplicantAge" /></informationRequirement>
    <informationRequirement><requiredInput href="#CreditScore" /></informationRequirement>
    <decisionTable id="LoanRules" hitPolicy="FIRST">
      <input id="AgeInput" label="Age">
        <inputExpression id="AgeExpression" typeRef="number"><text>Applicant age</text></inputExpression>
      </input>
      <input id="ScoreInput" label="Score">
        <inputExpression id="ScoreExpression" typeRef="number"><text>Credit score</text></inputExpression>
      </input>
      <output id="ApprovalOutput" name="Approval" label="Approval" typeRef="string" />
      <output id="ReasonOutput" name="Reason" label="Reason" typeRef="string" />
      <rule id="Rule_Minor">
        <inputEntry><text>&lt; 18</text></inputEntry>
        <inputEntry><text>-</text></inputEntry>
        <outputEntry><text>\"declined\"</text></outputEntry>
        <outputEntry><text>\"Applicant is a minor\"</text></outputEntry>
      </rule>
      <rule id="Rule_Approve">
        <inputEntry><text>&gt;= 18</text></inputEntry>
        <inputEntry><text>&gt;= 700</text></inputEntry>
        <outputEntry><text>\"approved\"</text></outputEntry>
        <outputEntry><text>\"Score meets threshold\"</text></outputEntry>
      </rule>
      <rule id="Rule_Review">
        <inputEntry><text>&gt;= 18</text></inputEntry>
        <inputEntry><text>&lt; 700</text></inputEntry>
        <outputEntry><text>\"manual review\"</text></outputEntry>
        <outputEntry><text>\"Additional review required\"</text></outputEntry>
      </rule>
    </decisionTable>
  </decision>
</definitions>
''',
        encoding="utf-8",
    )


def build_cmmn(path: Path) -> None:
    """Write a CMMN 1.1 claim case with explicit CMMNDI geometry."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="http://www.omg.org/spec/CMMN/20151109/MODEL"
 xmlns:cmmndi="http://www.omg.org/spec/CMMN/20151109/CMMNDI"
 xmlns:dc="http://www.omg.org/spec/CMMN/20151109/DC"
 xmlns:di="http://www.omg.org/spec/CMMN/20151109/DI"
 targetNamespace="https://example.invalid/claims">
  <case id="ClaimCase" name="Claim review">
    <casePlanModel id="ClaimPlan" name="Claims file">
      <planItem id="ReviewPlan" name="Review documents" definitionRef="ReviewTask" />
      <planItem id="DecisionPlan" name="Decide eligibility" definitionRef="DecisionTask">
        <entryCriterion id="DecisionEntry" sentryRef="ReviewComplete" />
      </planItem>
      <planItem id="NotifyPlan" name="Notify case owner" definitionRef="NotifyTask" />
      <sentry id="ReviewComplete" name="Review complete">
        <planItemOnPart id="ReviewOnPart" sourceRef="ReviewPlan">
          <standardEvent>complete</standardEvent>
        </planItemOnPart>
      </sentry>
      <sentry id="DecisionComplete" name="Decision complete">
        <planItemOnPart id="DecisionOnPart" sourceRef="DecisionPlan">
          <standardEvent>complete</standardEvent>
        </planItemOnPart>
      </sentry>
      <humanTask id="ReviewTask" name="Human review" />
      <decisionTask id="DecisionTask" name="Eligibility decision" />
      <humanTask id="NotifyTask" name="Send notification" />
      <milestone id="ClaimClosed" name="Claim closed" />
    </casePlanModel>
  </case>
  <cmmndi:CMMNDI>
    <cmmndi:CMMNDiagram id="ClaimDiagram" name="Claim review" cmmnElementRef="ClaimPlan">
      <cmmndi:CMMNShape id="Shape_Case" cmmnElementRef="ClaimPlan"><dc:Bounds x="30" y="30" width="620" height="280" /></cmmndi:CMMNShape>
      <cmmndi:CMMNShape id="Shape_Review" cmmnElementRef="ReviewPlan"><dc:Bounds x="80" y="120" width="140" height="70" /></cmmndi:CMMNShape>
      <cmmndi:CMMNShape id="Shape_Decision" cmmnElementRef="DecisionPlan"><dc:Bounds x="275" y="120" width="150" height="70" /></cmmndi:CMMNShape>
      <cmmndi:CMMNShape id="Shape_Notify" cmmnElementRef="NotifyPlan"><dc:Bounds x="490" y="120" width="130" height="70" /></cmmndi:CMMNShape>
      <cmmndi:CMMNEdge id="Edge_Review_Decision" cmmnElementRef="ReviewOnPart" sourceCMMNElementRef="ReviewPlan" targetCMMNElementRef="DecisionPlan">
        <di:waypoint x="220" y="155" /><di:waypoint x="275" y="155" />
      </cmmndi:CMMNEdge>
      <cmmndi:CMMNEdge id="Edge_Decision_Notify" cmmnElementRef="DecisionOnPart" sourceCMMNElementRef="DecisionPlan" targetCMMNElementRef="NotifyPlan">
        <di:waypoint x="425" y="155" /><di:waypoint x="490" y="155" />
      </cmmndi:CMMNEdge>
    </cmmndi:CMMNDiagram>
  </cmmndi:CMMNDI>
</definitions>
''',
        encoding="utf-8",
    )


def build_reqif(path: Path) -> None:
    """Write a ReqIF 1.0.1 systems-engineering requirements exchange."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<REQ-IF xmlns="http://www.omg.org/spec/ReqIF/20110401/reqif.xsd" xml:lang="en">
  <THE-HEADER>
    <REQ-IF-HEADER IDENTIFIER="HEADER-VEHICLE">
      <TITLE>Vehicle braking requirements</TITLE>
      <CREATION-TIME>2026-09-15T09:00:00Z</CREATION-TIME>
      <REQ-IF-VERSION>1.0.1</REQ-IF-VERSION>
      <REQ-IF-TOOL-ID>document-svg sample generator</REQ-IF-TOOL-ID>
    </REQ-IF-HEADER>
  </THE-HEADER>
  <CORE-CONTENT>
    <REQ-IF-CONTENT>
      <SPEC-TYPES>
        <SPEC-OBJECT-TYPE IDENTIFIER="TYPE-FUNCTIONAL" LONG-NAME="Functional requirement" DESC="A requirement describing system behavior.">
          <SPEC-ATTRIBUTES>
            <ATTRIBUTE-DEFINITION-STRING IDENTIFIER="ATTR-TEXT" LONG-NAME="Requirement text" />
            <ATTRIBUTE-DEFINITION-ENUMERATION IDENTIFIER="ATTR-STATUS" LONG-NAME="Status" />
          </SPEC-ATTRIBUTES>
        </SPEC-OBJECT-TYPE>
        <SPEC-RELATION-TYPE IDENTIFIER="TYPE-DERIVE" LONG-NAME="Derives" />
      </SPEC-TYPES>
      <SPEC-OBJECTS>
        <SPEC-OBJECT IDENTIFIER="REQ-BRAKE-001" LONG-NAME="Stopping distance" DESC="The service brake shall stop the vehicle within the target distance.">
          <TYPE><SPEC-OBJECT-TYPE-REF>TYPE-FUNCTIONAL</SPEC-OBJECT-TYPE-REF></TYPE>
          <VALUES>
            <ATTRIBUTE-VALUE-STRING THE-VALUE="Stop within 40 m at 100 km/h"><DEFINITION><ATTRIBUTE-DEFINITION-STRING-REF>ATTR-TEXT</ATTRIBUTE-DEFINITION-STRING-REF></DEFINITION></ATTRIBUTE-VALUE-STRING>
            <ATTRIBUTE-VALUE-ENUMERATION><DEFINITION><ATTRIBUTE-DEFINITION-ENUMERATION-REF>ATTR-STATUS</ATTRIBUTE-DEFINITION-ENUMERATION-REF></DEFINITION><VALUES><ENUM-VALUE-REF>Approved</ENUM-VALUE-REF></VALUES></ATTRIBUTE-VALUE-ENUMERATION>
          </VALUES>
        </SPEC-OBJECT>
        <SPEC-OBJECT IDENTIFIER="REQ-BRAKE-002" LONG-NAME="Wear warning" DESC="The system shall warn the driver before the brake pad wear limit.">
          <TYPE><SPEC-OBJECT-TYPE-REF>TYPE-FUNCTIONAL</SPEC-OBJECT-TYPE-REF></TYPE>
          <VALUES><ATTRIBUTE-VALUE-STRING THE-VALUE="Warn before pad wear limit"><DEFINITION><ATTRIBUTE-DEFINITION-STRING-REF>ATTR-TEXT</ATTRIBUTE-DEFINITION-STRING-REF></DEFINITION></ATTRIBUTE-VALUE-STRING></VALUES>
        </SPEC-OBJECT>
        <SPEC-OBJECT IDENTIFIER="REQ-BRAKE-003" LONG-NAME="Brake diagnostics" DESC="Diagnostic information shall be available to service tools.">
          <TYPE><SPEC-OBJECT-TYPE-REF>TYPE-FUNCTIONAL</SPEC-OBJECT-TYPE-REF></TYPE>
          <VALUES><ATTRIBUTE-VALUE-XHTML><DEFINITION><ATTRIBUTE-DEFINITION-STRING-REF>ATTR-TEXT</ATTRIBUTE-DEFINITION-STRING-REF></DEFINITION><THE-VALUE><xhtml:div xmlns:xhtml="http://www.w3.org/1999/xhtml">Provide <xhtml:b>diagnostic</xhtml:b> status.</xhtml:div></THE-VALUE></ATTRIBUTE-VALUE-XHTML></VALUES>
        </SPEC-OBJECT>
      </SPEC-OBJECTS>
      <SPEC-RELATIONS>
        <SPEC-RELATION IDENTIFIER="REL-BRAKE-001"><SOURCE><SPEC-OBJECT-REF>REQ-BRAKE-001</SPEC-OBJECT-REF></SOURCE><TARGET><SPEC-OBJECT-REF>REQ-BRAKE-002</SPEC-OBJECT-REF></TARGET><TYPE><SPEC-RELATION-TYPE-REF>TYPE-DERIVE</SPEC-RELATION-TYPE-REF></TYPE></SPEC-RELATION>
      </SPEC-RELATIONS>
      <SPECIFICATIONS>
        <SPECIFICATION IDENTIFIER="SPEC-BRAKE" LONG-NAME="Brake system requirements" DESC="Requirements for the vehicle braking system.">
          <CHILDREN>
            <SPEC-HIERARCHY IDENTIFIER="H-BRAKE-001"><OBJECT><SPEC-OBJECT-REF>REQ-BRAKE-001</SPEC-OBJECT-REF></OBJECT><CHILDREN><SPEC-HIERARCHY IDENTIFIER="H-BRAKE-002"><OBJECT><SPEC-OBJECT-REF>REQ-BRAKE-002</SPEC-OBJECT-REF></OBJECT></SPEC-HIERARCHY><SPEC-HIERARCHY IDENTIFIER="H-BRAKE-003"><OBJECT><SPEC-OBJECT-REF>REQ-BRAKE-003</SPEC-OBJECT-REF></OBJECT></SPEC-HIERARCHY></CHILDREN></SPEC-HIERARCHY>
          </CHILDREN>
          <TYPE><SPECIFICATION-TYPE-REF>TYPE-FUNCTIONAL</SPECIFICATION-TYPE-REF></TYPE>
        </SPECIFICATION>
      </SPECIFICATIONS>
    </REQ-IF-CONTENT>
  </CORE-CONTENT>
</REQ-IF>
''',
        encoding="utf-8",
    )


def build_xmi(path: Path) -> None:
    """Write a small UML XMI model with classes, attributes and an association."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<xmi:XMI xmi:version="2.1"
 xmlns:xmi="http://schema.omg.org/spec/XMI/2.1"
 xmlns:uml="http://www.eclipse.org/uml2/5.0.0/UML">
  <uml:Model xmi:type="uml:Model" xmi:id="model-vehicle" name="Vehicle control">
    <packagedElement xmi:type="uml:Package" xmi:id="pkg-brakes" name="Braking">
      <packagedElement xmi:type="uml:Class" xmi:id="class-controller" name="BrakeController" visibility="public">
        <ownedAttribute xmi:type="uml:Property" xmi:id="attr-pressure" name="pressure" type="double" visibility="private" />
        <ownedOperation xmi:type="uml:Operation" xmi:id="op-apply" name="applyBrake" />
      </packagedElement>
      <packagedElement xmi:type="uml:Class" xmi:id="class-sensor" name="WheelSensor">
        <ownedAttribute xmi:type="uml:Property" xmi:id="attr-speed" name="wheelSpeed" type="double" />
      </packagedElement>
      <packagedElement xmi:type="uml:Association" xmi:id="assoc-measures" name="measures" memberEnd="attr-pressure attr-speed" />
    </packagedElement>
  </uml:Model>
</xmi:XMI>
''',
        encoding="utf-8",
    )


def build_project_xml(path: Path) -> None:
    """Reuse the synthetic bounded Microsoft Project schedule fixture."""

    path.write_bytes((REPOSITORY / "tests/fixtures/sample.project.xml").read_bytes())


# --------------------------------------------------------------------------
# Driver
# --------------------------------------------------------------------------

BUILDERS = {
    "sample.pdf": build_pdf,
    "sample.docx": build_docx,
    "sample.pptx": build_pptx,
    "sample.xlsx": build_xlsx,
    "sample.drawio": build_drawio,
    "sample.dxf": build_dxf,
    "sample.gbr": build_gerber,
    "sample.plt": build_hpgl,
    "sample.nc": build_gcode,
    "sample.drl": build_excellon,
    "sample.stl": build_stl,
    "sample.vtk": build_vtk,
    "sample.msh": build_msh,
    "sample.su2": build_su2,
    "sample.step": build_step,
    "sample.ifc": build_ifc,
    "sample.ifczip": build_ifczip,
    "sample.obj": build_obj,
    "sample.dot": build_dot,
    "sample.mmd": build_mermaid,
    "sample.tex": build_tex,
    "sample.chart": build_chart,
    "sample.md": build_markdown,
    "sample.qr": build_qr,
    "sample.png": build_raster,
    "sample-elevation.asc": build_ascii_grid,
    "sample-parcels.dbf": build_dbase,
    "sample.gpkg": build_geopackage,
    "sample.geojsons": build_geojson_sequence,
    "sample.topojson": build_topojson,
    "sample.jsons": build_json_text_sequence,
    "sample.toml": build_toml,
    "sample.yaml": build_yaml,
    "sample-config.xml": build_generic_xml,
    "sample.properties": build_properties,
    "sample.bpmn": build_bpmn,
    "sample.dmn": build_dmn,
    "sample.cmmn": build_cmmn,
    "sample.reqif": build_reqif,
    "sample.xmi": build_xmi,
    "sample.project.xml": build_project_xml,
    "sample-stencils.xml": build_stencils,
}


# Inputs made outside this script. Each is converted into the folders listed
# with the docsvg arguments given; `origin` is recorded in provenance.json.
EXTERNAL_SOURCES = {
    "codex-lighthouse.png": {
        "origin": (
            "Generated with the Codex CLI image generation tool (codex-cli 0.149.1, "
            "built-in image_gen) from the prompt in samples/README.md as a 1024x1024 "
            "PNG, converted to 8-bit grayscale and downscaled to 512x512 (Lanczos) to "
            "stay under the 2 MiB publication limit, then traced by docsvg. Not "
            "hand-drawn and not traced from any existing artwork."
        ),
        "outputs": {
            "raster-tones": [],
            "raster-tones-svgz": ["--svgz"],
        },
    },
}


# --------------------------------------------------------------------------
# few-shot prompt: SVG from docsvg as examples for a generative model
# --------------------------------------------------------------------------
#
# samples/few-shot/ shows docsvg output used as in-context examples. Two
# process diagrams are converted and shrunk with `docsvg transform`, put into
# a prompt as examples of a house style, and a model is asked to draw a third
# process in that style. The model's answer is an external input like the
# Codex image: it is pinned by hash with where it came from, and checked here
# by parsing and rendering it with docsvg.

FEW_SHOT = SAMPLES / "few-shot"
FEW_SHOT_TRANSFORM = ["--minify", "--precision", "1", "--remove-metadata"]


def build_invoice_bpmn(path: Path) -> None:
    """Write a second BPMN process in the same notation as sample.bpmn."""
    path.write_text(
        '''<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
 xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
 xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
 xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
 id="Definitions_Invoice" targetNamespace="https://example.invalid/process">
 <bpmn:process id="Process_Invoice" name="Invoice approval" isExecutable="false">
  <bpmn:startEvent id="Start_Invoice" name="Invoice received" />
  <bpmn:userTask id="Check_Invoice" name="Check invoice" />
  <bpmn:exclusiveGateway id="Amount_Check" name="Over 5,000?" />
  <bpmn:userTask id="Manager_Approval" name="Manager approval" />
  <bpmn:serviceTask id="Pay_Invoice" name="Pay invoice" />
  <bpmn:endEvent id="End_Invoice" name="Paid" />
  <bpmn:sequenceFlow id="Flow_Start_Check" sourceRef="Start_Invoice" targetRef="Check_Invoice" />
  <bpmn:sequenceFlow id="Flow_Check_Amount" sourceRef="Check_Invoice" targetRef="Amount_Check" />
  <bpmn:sequenceFlow id="Flow_Large" name="yes" sourceRef="Amount_Check" targetRef="Manager_Approval" />
  <bpmn:sequenceFlow id="Flow_Small" name="no" sourceRef="Amount_Check" targetRef="Pay_Invoice" />
  <bpmn:sequenceFlow id="Flow_Approved" sourceRef="Manager_Approval" targetRef="Pay_Invoice" />
  <bpmn:sequenceFlow id="Flow_Paid" sourceRef="Pay_Invoice" targetRef="End_Invoice" />
 </bpmn:process>
 <bpmndi:BPMNDiagram id="Diagram_Invoice" name="Invoice approval">
  <bpmndi:BPMNPlane bpmnElement="Process_Invoice">
   <bpmndi:BPMNShape id="Shape_Start_Invoice" bpmnElement="Start_Invoice"><dc:Bounds x="40" y="180" width="36" height="36" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Check" bpmnElement="Check_Invoice"><dc:Bounds x="140" y="160" width="120" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Amount" bpmnElement="Amount_Check"><dc:Bounds x="320" y="173" width="52" height="52" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Manager" bpmnElement="Manager_Approval"><dc:Bounds x="430" y="280" width="130" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_Pay" bpmnElement="Pay_Invoice"><dc:Bounds x="560" y="160" width="120" height="76" /></bpmndi:BPMNShape>
   <bpmndi:BPMNShape id="Shape_End_Invoice" bpmnElement="End_Invoice"><dc:Bounds x="740" y="180" width="36" height="36" /></bpmndi:BPMNShape>
   <bpmndi:BPMNEdge id="Edge_Start_Check" bpmnElement="Flow_Start_Check"><di:waypoint x="76" y="198" /><di:waypoint x="140" y="198" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Check_Amount" bpmnElement="Flow_Check_Amount"><di:waypoint x="260" y="198" /><di:waypoint x="320" y="199" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Large" bpmnElement="Flow_Large"><di:waypoint x="346" y="225" /><di:waypoint x="346" y="318" /><di:waypoint x="430" y="318" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Small" bpmnElement="Flow_Small"><di:waypoint x="372" y="199" /><di:waypoint x="466" y="199" /><di:waypoint x="560" y="198" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Approved" bpmnElement="Flow_Approved"><di:waypoint x="560" y="318" /><di:waypoint x="620" y="318" /><di:waypoint x="620" y="236" /></bpmndi:BPMNEdge>
   <bpmndi:BPMNEdge id="Edge_Paid" bpmnElement="Flow_Paid"><di:waypoint x="680" y="198" /><di:waypoint x="740" y="198" /></bpmndi:BPMNEdge>
  </bpmndi:BPMNPlane>
 </bpmndi:BPMNDiagram>
</bpmn:definitions>
''',
        encoding="utf-8",
    )


FEW_SHOT_EXAMPLES = [
    (
        "order-fulfillment",
        SOURCE / "sample.bpmn",
        "Draw the order fulfillment process. An order is received and validated. "
        "A gateway asks \"In stock?\": yes ships the order, no notifies the customer. "
        "Both end at \"Complete\".",
    ),
    (
        "invoice-approval",
        FEW_SHOT / "source" / "invoice-approval.bpmn",
        "Draw the invoice approval process. An invoice is received and checked. "
        "A gateway asks \"Over 5,000?\": yes goes to manager approval first, no goes "
        "straight to paying the invoice. Both lead to \"Pay invoice\", which ends at \"Paid\".",
    ),
]
FEW_SHOT_REQUEST = (
    "Draw the return handling process. A return is requested, then the item is "
    "received and inspected. A gateway asks \"Item OK?\": yes refunds the customer, "
    "no sends the item back. Both end at \"Closed\"."
)
FEW_SHOT_RESPONSE = "response/return-handling.svg"
FEW_SHOT_ORIGIN = (
    "Written by Claude (Anthropic) in a Claude Code session, answering "
    "samples/few-shot/prompt.md. Claude chose the layout and wrote the markup with a "
    "short helper script that repeats the element patterns of the two examples, then "
    "rendered it with `docsvg reverse` to look at it. Not converted from any BPMN file."
)


def few_shot_prompt(examples: list[tuple[str, str]]) -> str:
    lines = [
        "# Few-shot prompt: process diagrams as SVG",
        "",
        "<!-- Generated by scripts/make_samples.py from docsvg output. -->",
        "",
        "## System",
        "",
        "You draw business process diagrams as SVG in our house style. Use the same "
        "page size, shapes, colours, stroke widths, fonts and arrowheads as the "
        "examples. Answer with one complete SVG document and nothing else.",
        "",
    ]
    for number, (request, svg) in enumerate(examples, start=1):
        lines += [f"## Example {number}", "", f"**User:** {request}", "", "**Assistant:**", "",
                  "```svg", svg, "```", ""]
    lines += ["## Request", "", f"**User:** {FEW_SHOT_REQUEST}", ""]
    return "\n".join(lines)


def build_few_shot(binary: str) -> bool:
    """Convert the examples, write the prompt and check the model's answer."""
    import tempfile

    (FEW_SHOT / "examples").mkdir(parents=True, exist_ok=True)
    examples = []
    with tempfile.TemporaryDirectory() as scratch:
        for name, source, request in FEW_SHOT_EXAMPLES:
            pages = Path(scratch) / name
            target = FEW_SHOT / "examples" / f"{name}.svg"
            for arguments in (
                [binary, str(source), "--output", str(pages), "--no-metadata"],
                [binary, "transform", str(pages / "page-0001.svg"), "--output", str(target),
                 *FEW_SHOT_TRANSFORM],
            ):
                result = subprocess.run(arguments, capture_output=True, text=True)
                if result.returncode != 0:
                    print(f"FAILED few-shot {name}: {result.stderr.strip()}", file=sys.stderr)
                    return False
            examples.append((request, target.read_text(encoding="utf-8")))
            print(f"wrote samples/few-shot/examples/{name}.svg ({target.stat().st_size} bytes)")
        (FEW_SHOT / "prompt.md").write_text(few_shot_prompt(examples), encoding="utf-8")
        print("wrote samples/few-shot/prompt.md")
        # The answer must parse and render as SVG before it is shown anywhere.
        result = subprocess.run(
            [binary, "reverse", str(FEW_SHOT / FEW_SHOT_RESPONSE), "--output", str(Path(scratch) / "check.png")],
            capture_output=True,
            text=True,
        )
        if result.returncode != 0:
            print(f"FAILED few-shot response: {result.stderr.strip()}", file=sys.stderr)
            return False
    print(f"checked samples/few-shot/{FEW_SHOT_RESPONSE}")
    return True


# --------------------------------------------------------------------------
# real documents: published files other people made
# --------------------------------------------------------------------------
#
# samples/real/ holds unchanged copies of two published files; its README says
# where they are from and under which licence. They are not written here, only
# checked and converted.

REAL = SAMPLES / "real"
REAL_SOURCES = {
    "estimate-model.mmd": "4baa6adf0d0776c4282cf8ca0b37d3c349de272f963973ac2676bea77c9628a7",
    "invoice-receipt.bpmn": "b05ff7b0734a7926a1bc49348ff332c05fea773ce2c2bd31e6a857eb732f252b",
}


def build_real(binary: str) -> bool:
    """Convert the published files after checking that they are unchanged."""
    import tempfile

    (REAL / "svg").mkdir(parents=True, exist_ok=True)
    for name, digest in REAL_SOURCES.items():
        source = REAL / "source" / name
        if hashlib.sha256(source.read_bytes()).hexdigest() != digest:
            print(f"FAILED samples/real/source/{name}: not the published file", file=sys.stderr)
            return False
        with tempfile.TemporaryDirectory() as scratch:
            pages = Path(scratch) / "pages"
            result = subprocess.run(
                [binary, str(source), "--output", str(pages), "--no-metadata"],
                capture_output=True, text=True)
            if result.returncode != 0:
                print(f"FAILED samples/real/source/{name}: {result.stderr.strip()}", file=sys.stderr)
                return False
            target = REAL / "svg" / f"{Path(name).stem}.svg"
            shutil.copyfile(pages / "page-0001.svg", target)
        print(f"converted {name} -> samples/real/svg/{target.name}")
    return True


def find_docsvg(explicit: str | None) -> str:
    if explicit:
        return explicit
    for candidate in (
        REPOSITORY / "target" / "release" / "docsvg",
        REPOSITORY / "target" / "debug" / "docsvg",
    ):
        if candidate.is_file():
            return str(candidate)
    found = shutil.which("docsvg")
    if found:
        return found
    raise SystemExit(
        "docsvg was not found. Build it with `cargo build --release` or pass --docsvg PATH."
    )


def relativize_report(report: Path) -> None:
    """Rewrite the machine-specific parts of the report docsvg records.

    A committed report should not carry whoever regenerated it home directory,
    nor how fast their machine was: `elapsed_ms` otherwise makes every sample
    regeneration show up as a change to every report.
    """

    if not report.is_file():
        return
    import json

    data = json.loads(report.read_text())
    for key in ("source", "output_directory"):
        value = data.get(key)
        if not isinstance(value, str):
            continue
        try:
            data[key] = str(Path(value).resolve().relative_to(REPOSITORY))
        except ValueError:
            pass
    if "elapsed_ms" in data:
        data["elapsed_ms"] = 0
    report.write_text(json.dumps(data, indent=2) + "\n")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--docsvg", help="path to the docsvg binary")
    parser.add_argument(
        "--sources-only",
        action="store_true",
        help="write samples/source but do not convert them",
    )
    arguments = parser.parse_args()

    SOURCE.mkdir(parents=True, exist_ok=True)
    for name, builder in BUILDERS.items():
        builder(SOURCE / name)
        print(f"wrote samples/source/{name}")

    (FEW_SHOT / "source").mkdir(parents=True, exist_ok=True)
    build_invoice_bpmn(FEW_SHOT / "source" / "invoice-approval.bpmn")
    print("wrote samples/few-shot/source/invoice-approval.bpmn")

    provenance = {
        "generator": "scripts/make_samples.py",
        "license": "MIT OR Apache-2.0",
        "sha256": {f"source/{name}": hashlib.sha256((SOURCE / name).read_bytes()).hexdigest()
                   for name in BUILDERS},
        "external": {
            f"source/{name}": {
                "sha256": hashlib.sha256((SOURCE / name).read_bytes()).hexdigest(),
                "origin": entry["origin"],
            }
            for name, entry in EXTERNAL_SOURCES.items()
        },
        "few-shot": {
            "source/invoice-approval.bpmn": hashlib.sha256(
                (FEW_SHOT / "source" / "invoice-approval.bpmn").read_bytes()).hexdigest(),
            FEW_SHOT_RESPONSE: {
                "sha256": hashlib.sha256((FEW_SHOT / FEW_SHOT_RESPONSE).read_bytes()).hexdigest(),
                "origin": FEW_SHOT_ORIGIN,
            },
        },
    }
    (SAMPLES / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8")

    if arguments.sources_only:
        return 0

    binary = find_docsvg(arguments.docsvg)
    if RENDERED.exists():
        shutil.rmtree(RENDERED)
    RENDERED.mkdir(parents=True)

    failed = False
    for name in BUILDERS:
        # The shape library is an input to a conversion, not a document.
        if name == "sample-stencils.xml":
            continue
        suffix = Path(name).suffix.lstrip(".")
        sample_key = "generic-xml" if name == "sample-config.xml" else suffix
        destination = RENDERED / sample_key
        arguments = [binary, str(SOURCE / name), "--output", str(destination)]
        if name == "sample.drawio":
            arguments += ["--stencils", str(SOURCE / "sample-stencils.xml")]
        result = subprocess.run(arguments, capture_output=True, text=True)
        if result.returncode != 0:
            failed = True
            print(f"FAILED {name}: {result.stderr.strip()}", file=sys.stderr)
            continue
        relativize_report(destination / "conversion.json")
        pages = sorted(destination.glob("page-*.svg"))
        print(f"converted {name} -> samples/svg/{sample_key}/ ({len(pages)} page(s))")

    for name, entry in EXTERNAL_SOURCES.items():
        for sample_key, extra in entry["outputs"].items():
            destination = RENDERED / sample_key
            result = subprocess.run(
                [binary, str(SOURCE / name), "--output", str(destination), *extra],
                capture_output=True,
                text=True,
            )
            if result.returncode != 0:
                failed = True
                print(f"FAILED {name}: {result.stderr.strip()}", file=sys.stderr)
                continue
            relativize_report(destination / "conversion.json")
            print(f"converted {name} -> samples/svg/{sample_key}/")

    if not build_few_shot(binary):
        failed = True
    if not build_real(binary):
        failed = True

    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
