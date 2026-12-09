#!/usr/bin/env python3
"""Generate hostile inputs for docsvg and run the CLI against them.

Every input is synthesised here: no real document is read except, with
``--seeds``, files already in this repository, which are mutated in memory
(truncated and byte-flipped) and never written back into the tree.

    python3 scripts/malformed-inputs.py generate OUT_DIR [--seeds DIR ...]
    python3 scripts/malformed-inputs.py run OUT_DIR --bin target/release/docsvg \
        [--timeout 20] [--max-rss-mib 2048] [--jobs 8] [--report report.tsv]

``run`` classifies every input as ok, warning, error, panic, hang or oom.
A run that writes neither SVG nor a clean error is reported too. macOS does
not enforce ``ulimit -v``, so the memory cap polls the child's resident set
and kills it past the cap.
"""

from __future__ import annotations

import argparse
import base64
import gzip
import io
import json
import os
import random
import re
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time
import zipfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

# ---------------------------------------------------------------------------
# helpers


def write(out: Path, name: str, data: bytes | str) -> None:
    path = out / name
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, str):
        data = data.encode("utf-8")
    path.write_bytes(data)


def zip_bytes(entries: list[tuple[str, bytes | str]], compression=zipfile.ZIP_DEFLATED) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", compression) as archive:
        for name, data in entries:
            if isinstance(data, str):
                data = data.encode("utf-8")
            info = zipfile.ZipInfo(name)
            info.compress_type = compression
            # Duplicate names are intended in some inputs.
            import warnings

            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                archive.writestr(info, data)
    return buffer.getvalue()


CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8"?>'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    "</Types>"
)
ROOT_RELS = (
    '<?xml version="1.0" encoding="UTF-8"?>'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{target}"/>'
    "</Relationships>"
)
W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'


def docx(document_xml: str | bytes, extra: list[tuple[str, bytes | str]] | None = None,
         target: str = "word/document.xml") -> bytes:
    entries: list[tuple[str, bytes | str]] = [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target=target)),
        ("word/document.xml", document_xml),
    ]
    entries += extra or []
    return zip_bytes(entries)


def simple_docx_body(body: str) -> str:
    return f'<?xml version="1.0"?><w:document {W_NS}><w:body>{body}</w:body></w:document>'


BILLION_LAUGHS_DTD = (
    '<!DOCTYPE lolz [<!ENTITY lol "lol">'
    + "".join(
        f'<!ENTITY lol{i} "{("&lol" + (str(i - 1) if i > 1 else "") + ";") * 10}">'
        for i in range(1, 10)
    )
    + "]>"
)
XXE_DTD = '<!DOCTYPE r [<!ENTITY xxe SYSTEM "file:///etc/passwd"><!ENTITY % p SYSTEM "http://127.0.0.1:9/x.dtd">%p;]>'


def png_chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def png(width: int, height: int, idat: bytes | None = None, color_type: int = 2) -> bytes:
    ihdr = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    if idat is None:
        idat = zlib.compress(b"\x00" * 64)
    return b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"IDAT", idat) + png_chunk(b"IEND", b"")


def jpeg_sof(width: int, height: int) -> bytes:
    sof = struct.pack(">BHHB", 8, height, width, 3) + b"\x01\x11\x00\x02\x11\x00\x03\x11\x00"
    dqt = b"\x00" + bytes([1] * 64)
    return (
        b"\xff\xd8"
        + b"\xff\xdb" + struct.pack(">H", len(dqt) + 2) + dqt
        + b"\xff\xc0" + struct.pack(">H", len(sof) + 2) + sof
        + b"\xff\xd9"
    )


def tiff(width: int, height: int) -> bytes:
    entries = [
        (256, 4, 1, width),  # ImageWidth LONG
        (257, 4, 1, height),
        (258, 3, 1, 8),
        (259, 3, 1, 1),
        (262, 3, 1, 1),
        (273, 4, 1, 8),  # StripOffsets
        (277, 3, 1, 1),
        (278, 4, 1, height),
        (279, 4, 1, 16),
    ]
    ifd = struct.pack("<H", len(entries))
    for tag, kind, count, value in entries:
        if kind == 3:
            ifd += struct.pack("<HHIHH", tag, kind, count, value, 0)
        else:
            ifd += struct.pack("<HHII", tag, kind, count, value)
    ifd += struct.pack("<I", 0)
    header = b"II*\x00" + struct.pack("<I", 8 + 16)
    return header + b"\x00" * 16 + ifd


def bmp(width: int, height: int) -> bytes:
    info = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, 0, 0, 2835, 2835, 0, 0)
    pixels = b"\x00" * 64
    size = 14 + len(info) + len(pixels)
    return b"BM" + struct.pack("<IHHI", size, 0, 0, 14 + len(info)) + info + pixels


def gif(width: int, height: int) -> bytes:
    return (
        b"GIF89a" + struct.pack("<HHBBB", width, height, 0, 0, 0)
        + b"\x2c" + struct.pack("<HHHHB", 0, 0, width, height, 0)
        + b"\x02\x02\x44\x01\x00\x3b"
    )


def jp2_codestream(width: int, height: int) -> bytes:
    siz = struct.pack(">HIIIIIIIIH", 0, width, height, 0, 0, width, height, 0, 0, 1) + b"\x07\x01\x01"
    cod = b"\x00\x00\x00\x01\x00\x05\x04\x04\x00\x00"
    qcd = b"\x00" + b"\x40" * 4
    return (
        b"\xff\x4f"
        + b"\xff\x51" + struct.pack(">H", len(siz) + 2) + siz
        + b"\xff\x52" + struct.pack(">H", len(cod) + 2) + cod
        + b"\xff\x5c" + struct.pack(">H", len(qcd) + 2) + qcd
        + b"\xff\x90" + struct.pack(">HHIBB", 10, 0, 14, 0, 1)
        + b"\xff\x93" + b"\x00" * 4
        + b"\xff\xd9"
    )


def dicom(elements: bytes, explicit: bool = True) -> bytes:
    ts = b"1.2.840.10008.1.2.1\x00" if explicit else b"1.2.840.10008.1.2\x00"
    def el(group, elem, vr, value):
        if vr in (b"OB", b"OW", b"SQ", b"UN", b"UT"):
            return struct.pack("<HH", group, elem) + vr + b"\x00\x00" + struct.pack("<I", len(value)) + value
        return struct.pack("<HH", group, elem) + vr + struct.pack("<H", len(value)) + value
    meta_body = (
        el(0x0002, 0x0001, b"OB", b"\x00\x01")
        + el(0x0002, 0x0002, b"UI", b"1.2.840.10008.5.1.4.1.1.7\x00")
        + el(0x0002, 0x0003, b"UI", b"1.2.3.4\x00")
        + el(0x0002, 0x0010, b"UI", ts)
    )
    meta = el(0x0002, 0x0000, b"UL", struct.pack("<I", len(meta_body))) + meta_body
    return b"\x00" * 128 + b"DICM" + meta + elements


def dcm_el(group, elem, vr, value: bytes, length: int | None = None) -> bytes:
    n = len(value) if length is None else length
    if vr in (b"OB", b"OW", b"SQ", b"UN", b"UT"):
        return struct.pack("<HH", group, elem) + vr + b"\x00\x00" + struct.pack("<I", n) + value
    return struct.pack("<HH", group, elem) + vr + struct.pack("<H", n & 0xFFFF) + value


def cfb_with_fat_cycle(stream_name: str = "WordDocument") -> bytes:
    """A Compound File whose directory sector chain points back to itself."""
    sector = 512
    header = bytearray(512)
    header[0:8] = bytes.fromhex("D0CF11E0A1B11AE1")
    struct.pack_into("<HHHHH", header, 24, 0x3E, 3, 0xFFFE, 9, 6)
    struct.pack_into("<I", header, 44, 1)  # number of FAT sectors
    struct.pack_into("<I", header, 48, 1)  # first directory sector
    struct.pack_into("<I", header, 56, 4096)  # mini stream cutoff
    struct.pack_into("<I", header, 60, 0xFFFFFFFE)
    struct.pack_into("<I", header, 68, 0xFFFFFFFE)
    struct.pack_into("<I", header, 76, 0)  # DIFAT[0] = sector 0 is FAT
    for i in range(1, 109):
        struct.pack_into("<I", header, 76 + 4 * i, 0xFFFFFFFF)
    fat = bytearray(b"\xff" * sector)
    struct.pack_into("<I", fat, 0, 0xFFFFFFFD)  # FAT sector
    struct.pack_into("<I", fat, 4, 1)  # directory chain: 1 -> 1 -> 1 ...
    struct.pack_into("<I", fat, 8, 2)  # stream chain: 2 -> 2
    directory = bytearray(sector)
    def entry(index, name, kind, start, size, child=0xFFFFFFFF):
        raw = name.encode("utf-16-le") + b"\x00\x00"
        base = index * 128
        directory[base:base + len(raw)] = raw
        struct.pack_into("<H", directory, base + 64, len(raw))
        directory[base + 66] = kind
        directory[base + 67] = 1
        struct.pack_into("<III", directory, base + 68, 0xFFFFFFFF, 0xFFFFFFFF, child)
        struct.pack_into("<I", directory, base + 116, start)
        struct.pack_into("<Q", directory, base + 120, size)
    entry(0, "Root Entry", 5, 0xFFFFFFFE, 0, child=1)
    entry(1, stream_name, 2, 2, 100_000)
    stream = bytearray(sector)
    return bytes(header) + bytes(fat) + bytes(directory) + bytes(stream)


# ---------------------------------------------------------------------------
# targeted inputs


def targeted(out: Path) -> None:
    # --- zip packages -----------------------------------------------------
    bomb = b"\x00" * (200 * 1024 * 1024)
    bomb_zip = zip_bytes([("word/document.xml", bomb)])
    for ext in ("docx", "xlsx", "pptx", "odt", "ods", "odp", "epub", "kmz", "3mf", "cbz", "ifczip",
                "xmind", "vsdx", "xps", "idml", "hwpx", "aasx", "bcfzip", "wacz", "pages", "numbers",
                "key", "sxw", "xlsb", "dwfx", "oxps", "fodt", "sldx"):
        write(out, f"zip/bomb-200mib.{ext}", bomb_zip)
    del bomb, bomb_zip
    # Many entries with a large declared size each (cumulative budget).
    many = [("[Content_Types].xml", CONTENT_TYPES), ("_rels/.rels", ROOT_RELS.format(target="word/document.xml")),
            ("word/document.xml", simple_docx_body("<w:p><w:r><w:t>x</w:t></w:r></w:p>"))]
    chunk = b"\x00" * (100 * 1024 * 1024)
    many += [(f"word/media/image{i}.png", chunk) for i in range(4)]
    write(out, "zip/many-100mib-entries.docx", zip_bytes(many))
    del chunk, many
    # Nested zip: a zip in a zip in a zip, each one a docx.
    inner = docx(simple_docx_body("<w:p/>"))
    for depth in range(6):
        inner = docx(simple_docx_body("<w:p/>"), [("word/embeddings/oleObject1.docx", inner)])
    write(out, "zip/nested.docx", inner)
    nested_kmz = zip_bytes([("doc.kml", "<kml/>")])
    for _ in range(8):
        nested_kmz = zip_bytes([("doc.kmz", nested_kmz), ("doc.kml", '<kml xmlns="http://www.opengis.net/kml/2.2"><Document/></kml>')])
    write(out, "zip/nested.kmz", nested_kmz)
    # Path traversal.
    traversal = [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="../../../../etc/passwd")),
        ("../../../../tmp/docsvg-evil.xml", "<x/>"),
        ("/etc/docsvg-evil.xml", "<x/>"),
        ("C:\\Windows\\evil.xml", "<x/>"),
        ("word/document.xml", simple_docx_body("<w:p/>")),
    ]
    write(out, "zip/traversal.docx", zip_bytes(traversal))
    rel_traversal = [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="word/document.xml")),
        ("word/document.xml", simple_docx_body(
            '<w:p><w:r><w:drawing><a:blip xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:embed="rId9"/></w:drawing></w:r></w:p>')),
        ("word/_rels/document.xml.rels",
         '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         '<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../../../../../etc/passwd"/>'
         '<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="file:///etc/passwd" TargetMode="External"/>'
         "</Relationships>"),
    ]
    write(out, "zip/rel-traversal.docx", zip_bytes(rel_traversal))
    write(out, "zip/traversal.epub", zip_bytes([
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
         '<rootfile full-path="../../../etc/passwd" media-type="application/oebps-package+xml"/></rootfiles></container>'),
    ]))
    write(out, "zip/traversal.kmz", zip_bytes([("../../doc.kml", '<kml xmlns="http://www.opengis.net/kml/2.2"/>')]))
    # Duplicate entries.
    write(out, "zip/duplicate.docx", zip_bytes([
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="word/document.xml")),
        ("word/document.xml", simple_docx_body("<w:p><w:r><w:t>first</w:t></w:r></w:p>")),
        ("word/document.xml", simple_docx_body("<w:p><w:r><w:t>second</w:t></w:r></w:p>")),
    ]))
    write(out, "zip/duplicate.xlsx", zip_bytes([
        ("[Content_Types].xml", CONTENT_TYPES),
        ("xl/workbook.xml", "<workbook/>"), ("xl/workbook.xml", "<workbook/>"),
    ]))
    # Empty and directory-only zips; zip with a stored entry whose header lies.
    write(out, "zip/empty-archive.docx", zip_bytes([]))
    for ext in ("docx", "xlsx", "pptx", "odt", "epub", "kmz", "3mf", "vsdx", "xps"):
        write(out, f"zip/only-dirs.{ext}", zip_bytes([("word/", b""), ("xl/", b"")]))
    lying = bytearray(zip_bytes([("word/document.xml", b"A" * 4096)], zipfile.ZIP_STORED))
    # Patch the central directory's uncompressed size to 0xFFFFFFFE.
    cd = lying.rfind(b"PK\x01\x02")
    struct.pack_into("<I", lying, cd + 24, 0xFFFFFFFE)
    write(out, "zip/lying-size.docx", bytes(lying))
    # Self-referencing OOXML relationships and huge numbers in parts.
    write(out, "zip/self-rel.pptx", zip_bytes([
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="ppt/presentation.xml")),
        ("ppt/presentation.xml", '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
         'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
         '<p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="-9223372036854775808" cy="99999999999999999999"/></p:presentation>'),
        ("ppt/_rels/presentation.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>'),
        ("ppt/slides/slide1.xml", '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
         'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree>'
         '<p:sp><p:spPr><a:xfrm rot="2147483647" flipH="1"><a:off x="9223372036854775807" y="-9223372036854775808"/>'
         '<a:ext cx="NaN" cy="-1"/></a:xfrm></p:spPr></p:sp>'
         '<p:grpSp><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1" cy="1"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr></p:grpSp>'
         "</p:spTree></p:cSld></p:sld>"),
        ("ppt/slides/_rels/slide1.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="slide1.xml"/></Relationships>'),
    ]))
    deep_group = "".join('<p:grpSp><p:grpSpPr/>' for _ in range(20000)) + "".join("</p:grpSp>" for _ in range(20000))
    write(out, "zip/deep-groups.pptx", zip_bytes([
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="ppt/presentation.xml")),
        ("ppt/presentation.xml", '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
         'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>'),
        ("ppt/_rels/presentation.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>'),
        ("ppt/slides/slide1.xml", '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree>'
         + deep_group + "</p:spTree></p:cSld></p:sld>"),
    ]))
    deep_tbl = "".join("<w:tbl><w:tr><w:tc>" for _ in range(20000)) + "".join("</w:tc></w:tr></w:tbl>" for _ in range(20000))
    write(out, "zip/deep-tables.docx", docx(simple_docx_body(deep_tbl)))
    write(out, "zip/xlsx-huge-ref.xlsx", zip_bytes([
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", ROOT_RELS.format(target="xl/workbook.xml")),
        ("xl/workbook.xml", '<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" '
         'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="a" sheetId="1" r:id="rId1"/></sheets></workbook>'),
        ("xl/_rels/workbook.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>'),
        ("xl/worksheets/sheet1.xml", '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
         '<dimension ref="A1:XFD1048576"/><cols><col min="1" max="16384" width="1e308"/></cols><sheetData>'
         '<row r="1048576" ht="-1"><c r="XFD1048576"><v>1</v></c><c r="ZZZZZZ99999999999"><v>2</v></c></row>'
         '<row r="0"><c r="A0"><v>NaN</v></c></row></sheetData>'
         '<mergeCells><mergeCell ref="A1:XFD1048576"/></mergeCells></worksheet>'),
    ]))

    # --- XML entity tricks -------------------------------------------------
    xml_targets = {
        "drawio": '<mxfile><diagram><mxGraphModel><root><mxCell id="0"/><mxCell id="1" value="&lol9;" vertex="1"><mxGeometry width="10" height="10" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>',
        "bpmn": '<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL"><process id="p"><task id="t" name="&lol9;"/></process></definitions>',
        "svg": '<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>&lol9;</text></svg>',
        "xml": "<r>&lol9;</r>",
        "graphml": '<graphml xmlns="http://graphml.graphdrawing.org/xmlns"><graph><node id="&lol9;"/></graph></graphml>',
        "kml": '<kml xmlns="http://www.opengis.net/kml/2.2"><Placemark><name>&lol9;</name></Placemark></kml>',
        "gpx": '<gpx><wpt lat="0" lon="0"><name>&lol9;</name></wpt></gpx>',
        "x3d": "<X3D><Scene>&lol9;</Scene></X3D>",
        "dae": '<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema">&lol9;</COLLADA>',
        "vdx": '<VisioDocument xmlns="http://schemas.microsoft.com/visio/2003/core">&lol9;</VisioDocument>',
        "xhtml": '<html xmlns="http://www.w3.org/1999/xhtml"><body>&lol9;</body></html>',
        "html": "<html><body>&lol9;</body></html>",
        "fodt": '<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0">&lol9;</office:document>',
        "dmn": '<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/">&lol9;</definitions>',
        "xmi": '<xmi:XMI xmlns:xmi="http://www.omg.org/spec/XMI/20131001">&lol9;</xmi:XMI>',
        "ifcxml": "<ifcXML>&lol9;</ifcXML>",
        "landxml": '<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2">&lol9;</LandXML>',
        "gml": '<gml:FeatureCollection xmlns:gml="http://www.opengis.net/gml">&lol9;</gml:FeatureCollection>',
        "xodr": "<OpenDRIVE>&lol9;</OpenDRIVE>",
        "mathml": '<math xmlns="http://www.w3.org/1998/Math/MathML"><mi>&lol9;</mi></math>',
        "rss": '<rss version="2.0"><channel><title>&lol9;</title></channel></rss>',
        "plist": '<plist version="1.0"><string>&lol9;</string></plist>',
    }
    for ext, body in xml_targets.items():
        write(out, f"xml/billion-laughs.{ext}", '<?xml version="1.0"?>' + BILLION_LAUGHS_DTD + body)
        write(out, f"xml/xxe.{ext}", '<?xml version="1.0"?>' + XXE_DTD + body.replace("&lol9;", "&xxe;"))
        root = body.split(">", 1)[0] + ">"
        tag = root[1:].split()[0].rstrip(">")
        deep = root + "<g>" * 200_000 + "</g>" * 200_000 + f"</{tag}>"
        write(out, f"xml/deep.{ext}", '<?xml version="1.0"?>' + deep)
        write(out, f"xml/bad-utf8.{ext}", b'<?xml version="1.0" encoding="UTF-8"?>' + body.replace("&lol9;", "x").encode() .replace(b"x", b"\xff\xfe\xc3\x28\xed\xa0\x80", 1))
        write(out, f"xml/utf16-odd.{ext}", b"\xff\xfe" + ('<?xml version="1.0" encoding="UTF-16"?>' + body.replace("&lol9;", "x")).encode("utf-16-le")[:-1])
        write(out, f"xml/unclosed.{ext}", body.replace("&lol9;", "x")[: len(body) // 2])
    write(out, "xml/billion-laughs-docx.docx", docx(
        '<?xml version="1.0"?>' + BILLION_LAUGHS_DTD + simple_docx_body("<w:p><w:r><w:t>&lol9;</w:t></w:r></w:p>")))
    write(out, "xml/xxe-docx.docx", docx(
        '<?xml version="1.0"?>' + XXE_DTD + simple_docx_body("<w:p><w:r><w:t>&xxe;</w:t></w:r></w:p>")))
    write(out, "xml/deep-docx.docx", docx(simple_docx_body("<w:p>" + "<w:r>" * 300_000 + "</w:r>" * 300_000 + "</w:p>")))

    # --- JSON ----------------------------------------------------------------
    for ext in ("json", "geojson", "gltf", "ipynb", "topojson", "har", "jsonld", "excalidraw", "chart", "cityjson",
                "iiif", "jsonl", "jsons", "geojsons", "yaml", "toml", "csl.json", "openapi"):
        write(out, f"json/deep-array.{ext}", "[" * 500_000 + "]" * 500_000)
        write(out, f"json/deep-object.{ext}", '{"a":' * 200_000 + "1" + "}" * 200_000)
        write(out, f"json/unterminated.{ext}", '{"a": [1, 2, {"b": "' + "x" * 100)
        write(out, f"json/huge-numbers.{ext}", '{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[1e400,-1e400]}}],'
              '"width":1e308,"height":-1e308,"x":NaN,"y":Infinity,"n":123456789012345678901234567890}')
        write(out, f"json/bad-utf8.{ext}", b'{"a":"\xff\xfe\xc3\x28"}')
    write(out, "json/gltf-huge-accessor.gltf", json.dumps({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": 4294967295, "uri": "data:application/octet-stream;base64,AAAA"}],
        "bufferViews": [{"buffer": 0, "byteLength": 4294967295, "byteOffset": 18446744073709551615}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 4294967295, "type": "VEC3"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 0}]}],
        "nodes": [{"mesh": 0, "children": [0]}, {"children": [1, 0]}],
        "scenes": [{"nodes": [0, 1]}],
    }))
    write(out, "json/gltf-node-cycle.gltf", json.dumps({
        "asset": {"version": "2.0"},
        "nodes": [{"children": [1]}, {"children": [0]}],
        "scenes": [{"nodes": [0]}],
    }))
    write(out, "json/excalidraw-nan.excalidraw", json.dumps({
        "type": "excalidraw", "elements": [
            {"id": "a", "type": "rectangle", "x": 1e308, "y": -1e308, "width": 1e308, "height": 1e308, "angle": 1e308},
            {"id": "b", "type": "line", "x": 0, "y": 0, "points": [[0, 0]] * 2 + [[1e308, 1e308]]},
            {"id": "c", "type": "arrow", "x": 0, "y": 0, "points": [], "startBinding": {"elementId": "c"}},
            {"id": "d", "type": "text", "x": 0, "y": 0, "text": "x", "fontSize": 1e308, "containerId": "d"},
            {"id": "e", "type": "frame", "x": 0, "y": 0, "width": 10, "height": 10, "frameId": "e"},
        ]}).replace("1e+308", "1e999"))
    write(out, "json/chart-huge.chart.json", json.dumps({
        "type": "bar", "width": 1e12, "height": 1e12, "data": {"labels": ["a"] * 10, "datasets": [{"data": [1e308, -1e308, 0]}]}}))

    # --- diagrams --------------------------------------------------------
    write(out, "diagram/drawio-parent-cycle.drawio",
          '<mxfile><diagram id="d"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>'
          '<mxCell id="a" parent="b" vertex="1" style="group"><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>'
          '<mxCell id="b" parent="a" vertex="1" style="group"><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>'
          '<mxCell id="c" parent="c" vertex="1" value="self"><mxGeometry x="1" y="1" width="10" height="10" as="geometry"/></mxCell>'
          '<mxCell id="e" parent="1" edge="1" source="e" target="e"><mxGeometry relative="1" as="geometry"/></mxCell>'
          '<mxCell id="f" parent="1" edge="1" source="g" target="f"><mxGeometry relative="1" as="geometry"/></mxCell>'
          '<mxCell id="g" parent="1" edge="1" source="f" target="g"><mxGeometry relative="1" as="geometry"/></mxCell>'
          "</root></mxGraphModel></diagram></mxfile>")
    write(out, "diagram/drawio-nan.drawio",
          '<mxfile><diagram id="d"><mxGraphModel dx="NaN" pageWidth="1e309" pageHeight="-5"><root><mxCell id="0"/><mxCell id="1" parent="0"/>'
          '<mxCell id="a" parent="1" vertex="1" value="nan" style="rotation=1e308;fontSize=1e308;strokeWidth=NaN;arcSize=-1e308;rounded=1">'
          '<mxGeometry x="NaN" y="inf" width="1e309" height="-1e308" as="geometry"/></mxCell>'
          '<mxCell id="b" parent="1" vertex="1" style="shape=mxgraph.basic.star;perimeter=1e308"><mxGeometry x="-1e308" y="1e308" width="1e308" height="1e308" as="geometry"/></mxCell>'
          '<mxCell id="e" parent="1" edge="1" source="a" target="b" style="edgeStyle=orthogonalEdgeStyle;curved=1">'
          '<mxGeometry relative="1" as="geometry"><Array as="points">' + '<mxPoint x="1e308" y="-1e308"/>' * 1000 + "</Array></mxGeometry></mxCell>"
          "</root></mxGraphModel></diagram></mxfile>")
    write(out, "diagram/drawio-huge-compressed.drawio",
          '<mxfile><diagram id="d">' + __import__("base64").b64encode(zlib.compress(b"<" * (300 * 1024 * 1024))[2:-4]).decode() + "</diagram></mxfile>")
    write(out, "diagram/drawio-bad-compressed.drawio", '<mxfile><diagram id="d">!!!notbase64%%%</diagram></mxfile>')
    write(out, "diagram/drawio-stencil-bomb.drawio",
          '<mxfile><diagram id="d"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>'
          '<mxCell id="a" parent="1" vertex="1" style="shape=stencil(' + __import__("base64").b64encode(zlib.compress(b"<shape>" + b"<path>" * 1_000_000)[2:-4]).decode() + ')">'
          '<mxGeometry width="10" height="10" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>')
    many_pages = "".join(f'<diagram id="d{i}"><mxGraphModel><root><mxCell id="0"/></root></mxGraphModel></diagram>' for i in range(20000))
    write(out, "diagram/drawio-20000-pages.drawio", f"<mxfile>{many_pages}</mxfile>")
    write(out, "diagram/bpmn-di-cycle.bpmn",
          '<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" '
          'xmlns:dc="http://www.omg.org/spec/DD/20100524/DC" xmlns:di="http://www.omg.org/spec/DD/20100524/DI">'
          '<process id="p"><subProcess id="s"><subProcess id="s2"/></subProcess><task id="t"/>'
          '<sequenceFlow id="f" sourceRef="f" targetRef="f"/><sequenceFlow id="g" sourceRef="t" targetRef="t"/>'
          '<laneSet id="ls"><lane id="l"><childLaneSet id="ls"/><flowNodeRef>l</flowNodeRef></lane></laneSet></process>'
          '<collaboration id="c"><participant id="pp" processRef="p"/><messageFlow id="m" sourceRef="m" targetRef="pp"/></collaboration>'
          '<bpmndi:BPMNDiagram id="d"><bpmndi:BPMNPlane id="pl" bpmnElement="pl">'
          '<bpmndi:BPMNShape id="sh" bpmnElement="sh"><dc:Bounds x="NaN" y="1e309" width="-1" height="1e308"/></bpmndi:BPMNShape>'
          '<bpmndi:BPMNShape id="sh2" bpmnElement="s"><dc:Bounds x="0" y="0" width="1e308" height="1e308"/></bpmndi:BPMNShape>'
          '<bpmndi:BPMNEdge id="e" bpmnElement="f">' + '<di:waypoint x="1e308" y="-1e308"/>' * 5000 + "</bpmndi:BPMNEdge>"
          '<bpmndi:BPMNEdge id="e2" bpmnElement="e2"/>'
          "</bpmndi:BPMNPlane></bpmndi:BPMNDiagram>"
          '<bpmndi:BPMNDiagram id="d2"><bpmndi:BPMNPlane id="pl2" bpmnElement="s"/></bpmndi:BPMNDiagram></definitions>')
    write(out, "diagram/dot-deep.dot", "digraph G {" + "subgraph cluster_x {" * 50_000 + "a;" + "}" * 50_000 + "}")
    write(out, "diagram/dot-many-edges.dot", "digraph G {" + "".join(f"n{i} -> n{(i * 7919) % 3000};" for i in range(30_000)) + "}")
    write(out, "diagram/dot-dense.dot", "digraph G {" + "".join(f"n{i} -> n{j};" for i in range(150) for j in range(150)) + "}")
    write(out, "diagram/dot-nan.dot", 'digraph G { graph [size="1e308,NaN" ranksep=1e308 nodesep=-1e308 dpi=1e308]; a [width=1e308 height=NaN pos="1e308,1e308!" fontsize=1e308]; a -> a [penwidth=1e308 weight=-1e308 minlen=2147483647]; }')
    write(out, "diagram/dot-unterminated.dot", 'digraph G { a -> b [label="' + "x" * 1000)
    write(out, "diagram/mermaid-deep.mmd", "flowchart TD\n" + "".join(f"subgraph s{i}\n" for i in range(50_000)) + "a-->b\n" + "end\n" * 50_000)
    write(out, "diagram/mermaid-many.mmd", "flowchart TD\n" + "".join(f"n{i}-->n{(i * 7919) % 3000}\n" for i in range(30_000)))
    write(out, "diagram/mermaid-dense.mmd", "flowchart LR\n" + "".join(f"n{i}-->n{j}\n" for i in range(150) for j in range(150)))
    write(out, "diagram/mermaid-self.mmd", "flowchart TD\na-->a\na-->a\nclass a a\nclick a callback\nstyle a fill:#f00,stroke-width:1e308px\n")
    write(out, "diagram/mermaid-gantt.mmd", "gantt\ndateFormat YYYY-MM-DD\nsection s\nt1 :a1, 0001-01-01, 999999999d\nt2 :after a2, 1d\nt3 :a2, after a1, -5d\n")
    write(out, "diagram/mermaid-pie.mmd", "pie\n\"a\" : 1e308\n\"b\" : -1e308\n\"c\" : NaN\n\"d\" : 0\n")
    write(out, "diagram/mermaid-seq.mmd", "sequenceDiagram\n" + "loop x\n" * 20_000 + "a->>b: hi\n" + "end\n" * 20_000)
    write(out, "diagram/mermaid-unicode.mmd", b"flowchart TD\n\xff\xfe-->\xc3\x28\n")
    write(out, "diagram/plantuml-deep.puml", "@startuml\n" + "package p {\n" * 50_000 + "class A\n" + "}\n" * 50_000 + "@enduml\n")
    write(out, "diagram/plantuml-unterminated.puml", "@startuml\nclass A {\n" + "x\n" * 100)
    write(out, "diagram/plantuml-include.puml", "@startuml\n!include /etc/passwd\n!includeurl http://127.0.0.1:9/x\n!define A(x) A(x)A(x)\nA(1)\n@enduml\n")
    write(out, "diagram/plantuml-many.puml", "@startuml\n" + "".join(f"n{i} --> n{(i * 7919) % 3000}\n" for i in range(30_000)) + "@enduml\n")
    write(out, "diagram/plantuml-seq-deep.puml", "@startuml\n" + "group g\n" * 30_000 + "a -> b\n" + "end\n" * 30_000 + "@enduml\n")
    write(out, "diagram/d2-deep.d2", "a: {\n" * 50_000 + "b\n" + "}\n" * 50_000)
    write(out, "diagram/d2-self.d2", "a -> a\na.b -> a\na: {near: a}\n")
    write(out, "diagram/graphml-cycle.graphml", '<graphml xmlns="http://graphml.graphdrawing.org/xmlns"><graph edgedefault="directed">'
          + '<node id="a"><graph id="a:"><node id="a"/></graph></node>' + "".join(f'<edge source="a" target="a"/>' for _ in range(5)) + "</graph></graphml>")
    write(out, "diagram/vsdx-garbage.vsdx", zip_bytes([("[Content_Types].xml", CONTENT_TYPES), ("visio/document.xml", "<VisioDocument/>"),
                                                       ("visio/pages/pages.xml", '<Pages><Page ID="0" NameU="a"><PageSheet><Cell N="PageWidth" V="NaN"/><Cell N="PageHeight" V="1e309"/></PageSheet><Rel r:id="rId1" xmlns:r="x"/></Page></Pages>'),
                                                       ("visio/pages/page1.xml", '<PageContents><Shapes>' + '<Shape ID="1" Master="1"><Shapes>' * 5000 + "</Shapes></Shape>" * 5000 + "</Shapes></PageContents>")]))
    write(out, "diagram/vsd-fat-cycle.vsd", cfb_with_fat_cycle("VisioDocument"))

    # --- CAD -------------------------------------------------------------
    def dxf(pairs: list[tuple[int, str]]) -> str:
        return "".join(f"{code}\n{value}\n" for code, value in pairs)
    block = lambda name, inner: [(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0"), (30, "0"), (3, name)] + inner + [(0, "ENDBLK")]
    insert = lambda name, extra=(): [(0, "INSERT"), (8, "0"), (2, name), (10, "1"), (20, "1"), (30, "0")] + list(extra)
    line = [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "1")]
    write(out, "cad/dxf-self-insert.dxf", dxf([(0, "SECTION"), (2, "BLOCKS")] + block("A", line + insert("A")) + [(0, "ENDSEC"),
          (0, "SECTION"), (2, "ENTITIES")] + insert("A") + [(0, "ENDSEC"), (0, "EOF")]))
    write(out, "cad/dxf-mutual-insert.dxf", dxf([(0, "SECTION"), (2, "BLOCKS")] + block("A", line + insert("B")) + block("B", line + insert("A"))
          + [(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")] + insert("A") + [(0, "ENDSEC"), (0, "EOF")]))
    # Fan-out: each block inserts the next ten times; 10^8 leaves.
    fan = []
    for level in range(8):
        inner = line + sum((insert(f"L{level + 1}") for _ in range(10)), []) if level < 7 else line
        fan += block(f"L{level}", inner)
    write(out, "cad/dxf-fanout.dxf", dxf([(0, "SECTION"), (2, "BLOCKS")] + fan + [(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")] + insert("L0") + [(0, "ENDSEC"), (0, "EOF")]))
    write(out, "cad/dxf-array-insert.dxf", dxf([(0, "SECTION"), (2, "BLOCKS")] + block("A", line) + [(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]
          + insert("A", [(70, "32767"), (71, "32767"), (44, "1"), (45, "1")]) + [(0, "ENDSEC"), (0, "EOF")]))
    write(out, "cad/dxf-nan.dxf", dxf([(0, "SECTION"), (2, "HEADER"), (9, "$EXTMIN"), (10, "-1e308"), (20, "NaN"), (9, "$EXTMAX"), (10, "1e309"), (20, "inf"), (0, "ENDSEC"),
          (0, "SECTION"), (2, "ENTITIES"),
          (0, "LINE"), (8, "0"), (10, "NaN"), (20, "inf"), (11, "1e308"), (21, "-1e308"),
          (0, "CIRCLE"), (8, "0"), (10, "0"), (20, "0"), (40, "1e308"),
          (0, "CIRCLE"), (8, "0"), (10, "0"), (20, "0"), (40, "-5"),
          (0, "ARC"), (8, "0"), (10, "0"), (20, "0"), (40, "1"), (50, "0"), (51, "1e308"),
          (0, "ELLIPSE"), (8, "0"), (10, "0"), (20, "0"), (11, "1e-320"), (21, "0"), (40, "1e308"), (41, "0"), (42, "1e308"),
          (0, "TEXT"), (8, "0"), (10, "0"), (20, "0"), (40, "1e308"), (1, "x"), (50, "NaN"),
          (0, "LWPOLYLINE"), (8, "0"), (90, "2147483647"), (10, "0"), (20, "0"), (42, "1e308"), (10, "1"), (20, "1"),
          (0, "SPLINE"), (8, "0"), (71, "2147483647"), (72, "3"), (73, "2"), (40, "0"), (40, "0"), (40, "0"), (10, "0"), (20, "0"), (10, "1"), (20, "1"),
          (0, "SPLINE"), (8, "0"), (71, "3"), (72, "0"), (73, "1000000"),
          (0, "HATCH"), (8, "0"), (91, "2147483647"), (92, "2"), (93, "2147483647"),
          (0, "MTEXT"), (8, "0"), (10, "0"), (20, "0"), (40, "0"), (41, "-1e308"), (1, "\\P" * 10000 + "{\\H1e308x;" * 5000),
          (0, "DIMENSION"), (8, "0"), (2, "*D0"), (70, "0"),
          (0, "ENDSEC"), (0, "EOF")]))
    write(out, "cad/dxf-truncated-group.dxf", "0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n")
    write(out, "cad/dxf-bad-code.dxf", "999999999999999999999\nx\n-5\ny\n0\nEOF\n")
    write(out, "cad/dxf-binary-trunc.dxf", b"AutoCAD Binary DXF\r\n\x1a\x00" + b"\x00\x00SECTION\x00\x02\x00ENTITIES\x00\x00\x00LINE\x00\x0a\x00")
    write(out, "cad/dwg-trunc.dwg", b"AC1032" + b"\x00" * 10)
    write(out, "cad/dwg-r2000-huge.dwg", b"AC1015" + b"\x00" * 15 + struct.pack("<I", 0xFFFFFFFF) * 40)
    write(out, "cad/dwg-r2018-huge.dwg", b"AC1032" + b"\x00" * 122 + b"\xff" * 512)

    step_head = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n"
    write(out, "cad/step-cycle.step", step_head
          + "#1=CARTESIAN_POINT('',(0.,0.,0.));\n#2=DIRECTION('',(0.,0.,1.));\n"
          "#3=AXIS2_PLACEMENT_3D('',#3,#3,#3);\n"
          "#10=SHAPE_REPRESENTATION('',(#11),#12);\n#11=MAPPED_ITEM('',#13,#3);\n#13=REPRESENTATION_MAP(#3,#10);\n"
          "#12=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#12)) REPRESENTATION_CONTEXT('',''));\n"
          "#20=LINE('',#20,#21);\n#21=VECTOR('',#21,1.);\n"
          "#30=EDGE_CURVE('',#31,#31,#30,.T.);\n#31=VERTEX_POINT('',#31);\n"
          "#40=ADVANCED_FACE('',(#41),#40,.T.);\n#41=FACE_OUTER_BOUND('',#42,.T.);\n#42=EDGE_LOOP('',(#43));\n#43=ORIENTED_EDGE('',*,*,#43,.T.);\n"
          "#50=NEXT_ASSEMBLY_USAGE_OCCURRENCE('','','',#51,#51,$);\n#51=PRODUCT_DEFINITION('','',#51,#51);\n"
          "#60=B_SPLINE_CURVE_WITH_KNOTS('',2147483647,(#1,#1),.UNSPECIFIED.,.F.,.F.,(99999999,99999999),(0.,1.),.UNSPECIFIED.);\n"
          "#61=CIRCLE('',#3,1.E308);\n#62=CARTESIAN_POINT('',(1.E400,-1.E400,NaN));\n"
          "#63=TRIMMED_CURVE('',#61,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.E308)),.T.,.PARAMETER.);\n"
          "#70=CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#71,#72);\n#71=(REPRESENTATION_RELATIONSHIP('','',#10,#10) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#73) SHAPE_REPRESENTATION_RELATIONSHIP());\n"
          "#73=ITEM_DEFINED_TRANSFORMATION('','',#3,#3);\n#72=PRODUCT_DEFINITION_SHAPE('','',#50);\n"
          "ENDSEC;\nEND-ISO-10303-21;\n")
    write(out, "cad/step-deep-list.step", step_head + "#1=CARTESIAN_POINT(''," + "(" * 100_000 + "0." + ")" * 100_000 + ");\nENDSEC;\nEND-ISO-10303-21;\n")
    write(out, "cad/step-unterminated.step", step_head + "#1=CARTESIAN_POINT('" + "x" * 1000)
    write(out, "cad/step-huge-id.step", step_head + "#99999999999999999999999=CARTESIAN_POINT('',(0.,0.,0.));\n#-1=X(#99999999999999999999999);\nENDSEC;\nEND-ISO-10303-21;\n")
    ifc_head = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\nFILE_SCHEMA(('IFC4'));\nENDSEC;\nDATA;\n"
    write(out, "cad/ifc-placement-cycle.ifc", ifc_head
          + "#1=IFCCARTESIANPOINT((0.,0.,0.));\n#2=IFCAXIS2PLACEMENT3D(#1,$,$);\n"
          "#3=IFCLOCALPLACEMENT(#4,#2);\n#4=IFCLOCALPLACEMENT(#3,#2);\n#5=IFCLOCALPLACEMENT(#5,#2);\n"
          "#10=IFCWALL('0',$,'w',$,$,#3,#11,$,$);\n#12=IFCWALL('1',$,'w2',$,$,#5,#11,$,$);\n"
          "#11=IFCPRODUCTDEFINITIONSHAPE($,$,(#13));\n#13=IFCSHAPEREPRESENTATION(#14,'Body','MappedRepresentation',(#15));\n"
          "#14=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#2,$);\n"
          "#15=IFCMAPPEDITEM(#16,#17);\n#16=IFCREPRESENTATIONMAP(#2,#13);\n#17=IFCCARTESIANTRANSFORMATIONOPERATOR3D($,$,#1,1.E308,$);\n"
          "#20=IFCRELAGGREGATES('2',$,$,$,#21,(#21));\n#21=IFCBUILDING('3',$,'b',$,$,#3,$,$,$,$,$,$);\n"
          "#22=IFCRELCONTAINEDINSPATIALSTRUCTURE('4',$,$,$,(#10,#12),#21);\n"
          "#30=IFCEXTRUDEDAREASOLID(#31,#2,#32,1.E308);\n#31=IFCRECTANGLEPROFILEDEF(.AREA.,$,$,1.E308,NaN);\n#32=IFCDIRECTION((0.,0.,0.));\n"
          "#33=IFCBOOLEANRESULT(.DIFFERENCE.,#33,#33);\n"
          "ENDSEC;\nEND-ISO-10303-21;\n")
    write(out, "cad/ifc-unterminated.ifc", ifc_head + "#1=IFCWALL('" + "x" * 100)
    iges_line = lambda text, section, n: f"{text:<72}{section}{n:>7}\n"
    iges = iges_line("cycle", "S", 1)
    iges += iges_line("1H,,1H;,,,,,32,38,6,308,15,,1.,2,2HMM,1,0.01,13H000101.000000,1.E-08,1.E308,,,11,0;", "G", 1)
    # Directory: entity 124 (transformation) pointing to itself (field 7).
    iges += iges_line(f"{124:>8}{1:>8}{0:>8}{0:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'00000000':>8}", "D", 1)
    iges += iges_line(f"{124:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'':>8}{'':>8}{'':>8}{0:>8}", "D", 2)
    iges += iges_line(f"{110:>8}{2:>8}{0:>8}{0:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'00000000':>8}", "D", 3)
    iges += iges_line(f"{110:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'':>8}{'':>8}{'':>8}{0:>8}", "D", 4)
    iges += iges_line(f"{308:>8}{3:>8}{0:>8}{0:>8}{0:>8}{0:>8}{0:>8}{0:>8}{'00000000':>8}", "D", 5)
    iges += iges_line(f"{308:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'':>8}{'':>8}{'':>8}{0:>8}", "D", 6)
    iges += iges_line(f"{408:>8}{4:>8}{0:>8}{0:>8}{0:>8}{0:>8}{0:>8}{0:>8}{'00000000':>8}", "D", 7)
    iges += iges_line(f"{408:>8}{0:>8}{0:>8}{1:>8}{0:>8}{'':>8}{'':>8}{'':>8}{0:>8}", "D", 8)
    iges += iges_line("124,1.,0.,0.,0.,0.,1.,0.,0.,0.,0.,1.,0.;", "P", 1)
    iges += iges_line("110,NaN,1.E400,0.,1.E308,-1.E308,0.;", "P", 2)
    iges += iges_line("308,0,1HA,1,7;", "P", 3)
    iges += iges_line("408,5,0.,0.,0.,1.E308;", "P", 4)
    iges += iges_line("S      1G      1D      8P      4", "T", 1)
    write(out, "cad/iges-cycle.igs", iges)
    write(out, "cad/iges-trunc.igs", iges[:300])
    write(out, "cad/obj-bad.obj", "v NaN inf 1e309\nv 1 2 3\nf 1 2 99999999999\nf -99999999 1 2\nf 0 0 0\nf 1/2/3/4/5\nvt 1e308\nusemtl ../../etc/passwd\nmtllib /etc/passwd\nl 1 2147483648\n")
    write(out, "cad/stl-huge-count.stl", b"\x00" * 80 + struct.pack("<I", 0xFFFFFFFF) + b"\x00" * 50)
    write(out, "cad/stl-nan.stl", b"\x00" * 80 + struct.pack("<I", 2) + (struct.pack("<12f", *[float("nan")] * 12) + b"\x00\x00") + (struct.pack("<12f", *[3.4e38] * 12) + b"\x00\x00"))
    write(out, "cad/stl-ascii-bad.stl", "solid x\nfacet normal NaN 0 0\nouter loop\nvertex 1e309 0 0\nvertex inf 1 1\nendloop\nendfacet\nfacet\n")
    write(out, "cad/ply-huge-count.ply", "ply\nformat binary_little_endian 1.0\nelement vertex 4294967295\nproperty float x\nproperty float y\nproperty float z\nelement face 4294967295\nproperty list uchar int vertex_indices\nend_header\n" + "\x00" * 64)
    write(out, "cad/ply-list-huge.ply", b"ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uint int vertex_indices\nend_header\n"
          + b"\x00" * 36 + struct.pack("<I", 0xFFFFFFFF) + b"\x00" * 16)
    write(out, "cad/ply-ascii-bad.ply", "ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nelement face 1\nproperty list uchar int vertex_indices\nend_header\nNaN inf\n1e309 -1e309\n255 0 1\n")
    write(out, "cad/off-huge.off", "OFF\n2147483647 2147483647 0\n0 0 0\n")
    write(out, "cad/off-bad-index.off", "OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 99999\n")
    write(out, "cad/gcode-arc.gcode", "G21\nG90\nG0 X0 Y0\nG2 X0 Y0 I1e300 J0\nG2 X1 Y0 R1e-300\nG3 X0 Y0 I0.0000000001 J0 P2147483647\nG1 XNaN Yinf\nG1 X1e309\nG2 X10 Y10 I1e-320 J1e-320\nG17 G2 X0 Y0 Z1e308 I1 J0 P99999999\n")
    write(out, "cad/gcode-loop.gcode", "O100 while [1 EQ 1]\nG1 X1\nO100 endwhile\nM98 P100 L2147483647\nM99\n" + "#1=[#1+1]\n" * 100)
    write(out, "cad/gerber-sr.gbr", "%FSLAX36Y36*%\n%MOMM*%\n%ADD10C,0.1*%\n%SRX99999Y99999I0.001J0.001*%\nD10*\nX0Y0D03*\n%SR*%\nM02*\n")
    write(out, "cad/gerber-macro.gbr", "%FSLAX36Y36*%\n%MOMM*%\n%AMBAD*1,1,$1/0,0,0*21,1,1e308,1e308,0,0,NaN*4,1,99999999,0,0,0*5,1,2147483647,0,0,1,0*$2=$2+$2*%\n%ADD10BAD,1*%\nD10*\nX0Y0D03*\nX999999999999999Y999999999999999D01*\nG75*G03X0Y0I0J0D01*\nM02*\n")
    write(out, "cad/gerber-deep-block.gbr", "%FSLAX36Y36*%\n%MOMM*%\n" + "%ABD10*%\n" * 50_000 + "%AB*%\n" * 50_000 + "M02*\n")
    write(out, "cad/excellon-repeat.drl", "M48\nMETRIC\nT1C1e308\n%\nT1\nX0Y0\nR2147483647X0.001Y0.001\nG85X0Y0\nX1Y1\nM30\n")
    write(out, "cad/hpgl-bad.plt", "IN;SP1;PU0,0;PD99999999999,99999999999;CI1e308;AA0,0,1e308,0.0001;SC0,0,0,0;IP0,0,0,0;PD1,1;EA1e308,1e308;RA-1e308,NaN;LB" + "x" * 100000)
    write(out, "cad/hpgl-arc-tiny.plt", "IN;SP1;PU0,0;PD;CI1000000,0.0000001;AA0,0,360000000,0.0001;")
    write(out, "cad/las-huge.las", b"LASF" + b"\x00" * 20 + bytes([1, 2]) + b"\x00" * 68 + struct.pack("<HIIBH", 227, 227, 0, 0, 20) + struct.pack("<I", 0xFFFFFFFF) + b"\x00" * 200)
    write(out, "cad/pcd-huge.pcd", "VERSION .7\nFIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nCOUNT 1 1 1\nWIDTH 4294967295\nHEIGHT 4294967295\nPOINTS 18446744073709551615\nDATA binary\n")
    write(out, "cad/xyz-nan.xyz", "NaN inf -inf\n1e309 1e309 1\n" * 10)
    write(out, "cad/vtk-huge.vtk", "# vtk DataFile Version 3.0\nx\nASCII\nDATASET POLYDATA\nPOINTS 2147483647 float\n0 0 0\nPOLYGONS 2147483647 2147483647\n3 0 1 2\n")
    write(out, "cad/3mf-bad.3mf", zip_bytes([("3D/3dmodel.model", '<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>'
          '<object id="1"><components><component objectid="1"/></components></object>'
          '<object id="2"><mesh><vertices><vertex x="NaN" y="1e309" z="0"/></vertices><triangles><triangle v1="0" v2="99999" v3="4294967296"/></triangles></mesh></object>'
          '</resources><build><item objectid="1" transform="1e308 0 0 0 1e308 0 0 0 1e308 0 0 0"/><item objectid="2"/></build></model>')]))
    write(out, "cad/x3d-cycle.x3d", '<X3D><Scene><Transform DEF="a" scale="1e308 1e308 1e308"><Transform USE="a"/><Inline url="file:///etc/passwd"/>'
          '<Shape><IndexedFaceSet coordIndex="0 1 99999999 -1"><Coordinate point="NaN 0 0 1e309 0 0"/></IndexedFaceSet></Shape></Transform></Scene></X3D>')
    write(out, "cad/vrml-deep.wrl", "#VRML V2.0 utf8\n" + "Transform { children [ " * 50_000 + "]}" * 50_000)
    write(out, "cad/dae-cycle.dae", '<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema"><library_nodes><node id="a"><instance_node url="#a"/></node></library_nodes>'
          '<library_visual_scenes><visual_scene id="s"><node><instance_node url="#a"/></node></visual_scene></library_visual_scenes><scene><instance_visual_scene url="#s"/></scene></COLLADA>')
    write(out, "cad/scad-deep.scad", "union() {" * 50_000 + "cube(1);" + "}" * 50_000)
    write(out, "cad/scad-recursion.scad", "module a() { a(); }\na();\nfunction f(x) = f(x);\necho(f(1));\nfor (i=[0:1e-300:1e308]) cube(i);\n")
    write(out, "cad/kicad-deep.kicad_pcb", "(kicad_pcb " + "(a " * 100_000 + ")" * 100_001)
    write(out, "cad/sat-bad.sat", "700 0 1 0\n@7 unknown 1e308 NaN\nbody $-1 $1 $1 $-1 #\n" * 10)

    # Cycles with nothing else wrong, so the reader reaches the cycle itself.
    write(out, "cad/ifc-placement-cycle-only.ifc", ifc_head
          + "#1=IFCCARTESIANPOINT((0.,0.,0.));\n#2=IFCAXIS2PLACEMENT3D(#1,$,$);\n"
          "#3=IFCLOCALPLACEMENT(#4,#2);\n#4=IFCLOCALPLACEMENT(#3,#2);\n#5=IFCLOCALPLACEMENT(#5,#2);\n"
          "#14=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#2,$);\n"
          "#40=IFCPOLYLINE((#1,#41));\n#41=IFCCARTESIANPOINT((1.,1.,0.));\n"
          "#13=IFCSHAPEREPRESENTATION(#14,'Body','Curve',(#40,#15));\n"
          "#15=IFCMAPPEDITEM(#16,#17);\n#16=IFCREPRESENTATIONMAP(#2,#13);\n#17=IFCCARTESIANTRANSFORMATIONOPERATOR3D($,$,#1,2.,$);\n"
          "#11=IFCPRODUCTDEFINITIONSHAPE($,$,(#13));\n"
          "#10=IFCWALL('0',$,'w',$,$,#3,#11,$,$);\n#12=IFCWALL('1',$,'w2',$,$,#5,#11,$,$);\n"
          "ENDSEC;\nEND-ISO-10303-21;\n")
    write(out, "diagram/bpmn-di-cycle-only.bpmn",
          '<definitions xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" '
          'xmlns:dc="http://www.omg.org/spec/DD/20100524/DC" xmlns:di="http://www.omg.org/spec/DD/20100524/DI">'
          '<process id="p"><subProcess id="s"><subProcess id="s2"/></subProcess><task id="t"/>'
          '<sequenceFlow id="f" sourceRef="f" targetRef="f"/><sequenceFlow id="g" sourceRef="t" targetRef="t"/>'
          '<laneSet id="ls"><lane id="l"><childLaneSet id="ls2"><lane id="l2"><flowNodeRef>l</flowNodeRef></lane></childLaneSet><flowNodeRef>l</flowNodeRef></lane></laneSet></process>'
          '<bpmndi:BPMNDiagram id="d"><bpmndi:BPMNPlane id="pl" bpmnElement="pl">'
          '<bpmndi:BPMNShape id="sh" bpmnElement="sh"><dc:Bounds x="NaN" y="1e309" width="-1" height="1e308"/></bpmndi:BPMNShape>'
          '<bpmndi:BPMNShape id="sh2" bpmnElement="s"><dc:Bounds x="0" y="0" width="1e308" height="1e308"/></bpmndi:BPMNShape>'
          '<bpmndi:BPMNShape id="sh3" bpmnElement="t"><dc:Bounds x="10" y="10" width="100" height="80"/></bpmndi:BPMNShape>'
          '<bpmndi:BPMNEdge id="e" bpmnElement="g">' + '<di:waypoint x="1e308" y="-1e308"/>' * 5000 + "</bpmndi:BPMNEdge>"
          "</bpmndi:BPMNPlane></bpmndi:BPMNDiagram>"
          '<bpmndi:BPMNDiagram id="d2"><bpmndi:BPMNPlane id="pl2" bpmnElement="s"/></bpmndi:BPMNDiagram></definitions>')
    write(out, "cad/x3d-use-cycle.x3d", '<X3D><Scene><Transform DEF="a"><Group DEF="b"><Transform USE="a"/><Group USE="b"/></Group>'
          '<Shape><IndexedFaceSet coordIndex="0 1 2 -1"><Coordinate point="0 0 0 1 0 0 0 1 0"/></IndexedFaceSet></Shape></Transform>'
          '<Transform USE="a"/></Scene></X3D>')
    write(out, "cad/dae-node-cycle.dae", '<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema">'
          '<library_geometries><geometry id="g"><mesh><source id="p"><float_array id="pa" count="9">0 0 0 1 0 0 0 1 0</float_array>'
          '<technique_common><accessor source="#pa" count="3" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common></source>'
          '<vertices id="v"><input semantic="POSITION" source="#p"/></vertices><triangles count="1"><input semantic="VERTEX" source="#v" offset="0"/><p>0 1 2</p></triangles></mesh></geometry></library_geometries>'
          '<library_nodes><node id="a"><instance_geometry url="#g"/><instance_node url="#b"/></node><node id="b"><instance_node url="#a"/></node></library_nodes>'
          '<library_visual_scenes><visual_scene id="s"><node><instance_node url="#a"/></node></visual_scene></library_visual_scenes><scene><instance_visual_scene url="#s"/></scene></COLLADA>')
    write(out, "cad/3mf-component-cycle.3mf", zip_bytes([("3D/3dmodel.model", '<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" unit="millimeter"><resources>'
          '<object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>'
          '<object id="2"><components><component objectid="3"/><component objectid="1"/></components></object>'
          '<object id="3"><components><component objectid="2"/></components></object>'
          '</resources><build><item objectid="2"/></build></model>')]))
    write(out, "geo/gpx-nan-only.gpx", '<gpx xmlns="http://www.topografix.com/GPX/1/1" version="1.1" creator="x"><trk><trkseg>'
          + '<trkpt lat="NaN" lon="1e309"/><trkpt lat="91" lon="-1e308"/><trkpt lat="1" lon="1"/>' * 1000 + "</trkseg></trk></gpx>")
    sop = dcm_el(0x0008, 0x0016, b"UI", b"1.2.840.10008.5.1.4.1.1.7\x00") + dcm_el(0x0008, 0x0018, b"UI", b"1.2.3.4\x00")
    pix8 = dcm_el(0x0028, 0x0002, b"US", struct.pack("<H", 1)) + dcm_el(0x0028, 0x0004, b"CS", b"MONOCHROME2 ") + dcm_el(0x0028, 0x0100, b"US", struct.pack("<H", 8)) + dcm_el(0x0028, 0x0101, b"US", struct.pack("<H", 8)) + dcm_el(0x0028, 0x0102, b"US", struct.pack("<H", 7)) + dcm_el(0x0028, 0x0103, b"US", struct.pack("<H", 0))
    write(out, "image/dicom-sop-huge-dims.dcm", dicom(sop + dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 65535)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 65535)) + pix8 + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 16)))
    write(out, "image/dicom-sop-short-pixels.dcm", dicom(sop + dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 64)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 64)) + pix8 + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 16)))
    write(out, "image/dicom-sop-frames.dcm", dicom(sop + dcm_el(0x0028, 0x0008, b"IS", b"999999") + dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 2)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 2)) + pix8 + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 4)))
    write(out, "image/dicom-sop-long-pixels.dcm", dicom(sop + dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 2)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 2)) + pix8 + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 4, length=0xFFFFFFF0)))
    odt_ct = [("mimetype", "application/vnd.oasis.opendocument.text"),
              ("META-INF/manifest.xml", '<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>')]
    odt_ns = 'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"'
    write(out, "zip/odt-billion-laughs.odt", zip_bytes(odt_ct + [("content.xml", '<?xml version="1.0"?>' + BILLION_LAUGHS_DTD + f'<office:document-content {odt_ns}><office:body><office:text><text:p>&lol9;</text:p></office:text></office:body></office:document-content>')]))
    write(out, "zip/odt-deep.odt", zip_bytes(odt_ct + [("content.xml", f'<office:document-content {odt_ns}><office:body><office:text>' + "<text:span>" * 100_000 + "x" + "</text:span>" * 100_000 + "</office:text></office:body></office:document-content>")]))
    write(out, "zip/ods-repeat.ods", zip_bytes([("mimetype", "application/vnd.oasis.opendocument.spreadsheet")] + odt_ct[1:] + [("content.xml", f'<office:document-content {odt_ns}><office:body><office:spreadsheet><table:table table:name="a">'
          '<table:table-column table:number-columns-repeated="1073741824"/><table:table-row table:number-rows-repeated="1073741824"><table:table-cell table:number-columns-repeated="1073741824" table:number-rows-spanned="2147483647"><text:p>x</text:p></table:table-cell></table:table-row>'
          "</table:table></office:spreadsheet></office:body></office:document-content>")]))
    write(out, "zip/epub-deep.epub", zip_bytes([
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="o.opf" media-type="application/oebps-package+xml"/></rootfiles></container>'),
        ("o.opf", '<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="o.opf" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/><itemref idref="c"/><itemref idref="c2"/></spine></package>'),
        ("c.xhtml", '<html xmlns="http://www.w3.org/1999/xhtml"><body>' + "<div>" * 100_000 + "x" + "</div>" * 100_000 + "</body></html>"),
    ]))

    # --- images ------------------------------------------------------------
    for w, h in ((100_000, 100_000), (0x7FFFFFFF, 0x7FFFFFFF), (1, 0x7FFFFFFF), (0, 0)):
        write(out, f"image/png-{w}x{h}.png", png(w, h))
        write(out, f"image/tiff-{w}x{h}.tiff", tiff(w, h))
        write(out, f"image/bmp-{w}x{h}.bmp", bmp(min(w, 0x7FFFFFFF), min(h, 0x7FFFFFFF)))
        write(out, f"image/jp2-{w}x{h}.j2k", jp2_codestream(w, h))
        write(out, f"image/pnm-{w}x{h}.ppm", f"P6\n{w} {h}\n255\n".encode() + b"\x00" * 64)
        write(out, f"image/pgm-{w}x{h}.pgm", f"P2\n{w} {h}\n65535\n0 0 0\n".encode())
        write(out, f"image/pam-{w}x{h}.pam", f"P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".encode() + b"\x00" * 64)
    write(out, "image/jpeg-65535.jpg", jpeg_sof(65535, 65535))
    write(out, "image/jpeg-0.jpg", jpeg_sof(0, 0))
    write(out, "image/gif-65535.gif", gif(65535, 65535))
    write(out, "image/webp-16383.webp", b"RIFF" + struct.pack("<I", 30) + b"WEBPVP8X" + struct.pack("<I", 10) + b"\x00\x00\x00\x00" + b"\xff\xff\x3f\xff\xff\x3f")
    write(out, "image/png-trunc-idat.png", png(64, 64)[:45])
    write(out, "image/png-bad-crc.png", png(4, 4).replace(b"IEND", b"IEND", 1)[:-4] + b"\x00\x00\x00\x00")
    write(out, "image/png-zlib-bomb.png", png(10_000, 10_000, zlib.compress(b"\x00" * (300 * 1024 * 1024), 9), color_type=0))
    write(out, "image/png-apng-many.png", b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 0, 0, 0, 0))
          + png_chunk(b"acTL", struct.pack(">II", 0x7FFFFFFF, 0)) + png_chunk(b"IDAT", zlib.compress(b"\x00\x00")) + png_chunk(b"IEND", b""))
    write(out, "image/jp2-zero-tiles.jp2", b"\x00\x00\x00\x0cjP  \r\n\x87\n" + b"\x00\x00\x00\x14ftypjp2 \x00\x00\x00\x00jp2 "
          + b"\x00\x00\x00\x2djp2h" + b"\x00\x00\x00\x16ihdr" + struct.pack(">IIHBBBB", 0xFFFFFFFF, 0xFFFFFFFF, 16384, 7, 7, 0, 0)
          + b"\x00\x00\x00\x0fcolr\x01\x00\x00\x00\x00\x00\x10" + b"\xff\xff\xff\xffjp2c" + jp2_codestream(1, 1)[:20])
    emf_header = lambda bounds, nbytes, nrecords: struct.pack("<II4i4i", 1, 108, *bounds, *bounds) + b" EMF" + struct.pack("<IIIHHIII", 0x10000, nbytes, nrecords, 1, 0, 0, 0, 0) + struct.pack("<ii", 1, 1) + struct.pack("<ii", 1, 1) + b"\x00" * 20
    write(out, "image/emf-huge-bounds.emf", emf_header((-2**31, -2**31, 2**31 - 1, 2**31 - 1), 0xFFFFFFFF, 0xFFFFFFFF) + struct.pack("<II", 14, 20) + b"\x00" * 12)
    write(out, "image/emf-zero-size-record.emf", emf_header((0, 0, 100, 100), 200, 3) + struct.pack("<II", 27, 0) * 4)
    write(out, "image/emf-huge-record.emf", emf_header((0, 0, 100, 100), 200, 3) + struct.pack("<II", 86, 0xFFFFFFF0) + struct.pack("<4iI", 0, 0, 1, 1, 0x7FFFFFFF))
    write(out, "image/emf-polyline-count.emf", emf_header((0, 0, 100, 100), 200, 3) + struct.pack("<II4iI", 4, 32, 0, 0, 1, 1, 0x7FFFFFFF) + struct.pack("<II", 14, 20) + b"\x00" * 12)
    write(out, "image/emf-stretchdib.emf", emf_header((0, 0, 100, 100), 400, 3) + struct.pack("<II", 81, 120) + struct.pack("<4i", 0, 0, 1, 1) + struct.pack("<iiiiiiIIIIIii", 0, 0, 0, 0, 100000, 100000, 80, 40, 120, 0, 0, 100000, 100000) + struct.pack("<IiiHHIIiiII", 40, 100000, 100000, 1, 32, 0, 0, 0, 0, 0, 0) + struct.pack("<II", 14, 20) + b"\x00" * 12)
    wmf_header = b"\xd7\xcd\xc6\x9a\x00\x00" + struct.pack("<hhhhH", -32768, -32768, 32767, 32767, 1440) + b"\x00\x00\x00\x00" + struct.pack("<H", 0)
    wmf_std = struct.pack("<HHHIHIH", 1, 9, 0x300, 0xFFFFFFFF, 0xFFFF, 0xFFFFFFFF, 0)
    write(out, "image/wmf-zero-record.wmf", wmf_header[:20] + struct.pack("<H", 0) + wmf_std + struct.pack("<IH", 0, 0x0325) * 4)
    write(out, "image/wmf-huge-record.wmf", wmf_header[:20] + struct.pack("<H", 0) + wmf_std + struct.pack("<IHH", 0x7FFFFFFF, 0x0325, 0x7FFF))
    write(out, "image/wmf-poly.wmf", wmf_header[:20] + struct.pack("<H", 0) + wmf_std + struct.pack("<IHH", 4, 0x0325, 0x7FFF) + struct.pack("<IH", 3, 0))
    write(out, "image/wmf-stretchdib.wmf", wmf_header[:20] + struct.pack("<H", 0) + wmf_std + struct.pack("<IH", 40, 0x0F43) + struct.pack("<IHhhhhhhhh", 0xCC0020, 0, 32767, 32767, 0, 0, 32767, 32767, 0, 0) + struct.pack("<IiiHHIIiiII", 40, 100000, 100000, 1, 24, 0, 0, 0, 0, 0, 0) + struct.pack("<IH", 3, 0))
    # DICOM
    big = dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 65535)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 65535))
    pix = dcm_el(0x0028, 0x0002, b"US", struct.pack("<H", 1)) + dcm_el(0x0028, 0x0100, b"US", struct.pack("<H", 16)) + dcm_el(0x0028, 0x0101, b"US", struct.pack("<H", 16)) + dcm_el(0x0028, 0x0004, b"CS", b"MONOCHROME2 ")
    write(out, "image/dicom-huge-dims.dcm", dicom(big + pix + dcm_el(0x0028, 0x0008, b"IS", b"99999999") + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 16)))
    write(out, "image/dicom-bad-length.dcm", dicom(dcm_el(0x0010, 0x0010, b"PN", b"AB", length=0xFFFF) + dcm_el(0x7FE0, 0x0010, b"OW", b"", length=0xFFFFFFF0)))
    write(out, "image/dicom-ob-huge.dcm", dicom(dcm_el(0x0009, 0x0010, b"OB", b"\x00" * 8, length=0x7FFFFFFF)))
    write(out, "image/dicom-undefined-seq.dcm", dicom(struct.pack("<HH", 0x0008, 0x1115) + b"SQ\x00\x00" + struct.pack("<I", 0xFFFFFFFF)
          + (struct.pack("<HHI", 0xFFFE, 0xE000, 0xFFFFFFFF) + struct.pack("<HH", 0x0008, 0x1115) + b"SQ\x00\x00" + struct.pack("<I", 0xFFFFFFFF)) * 5000))
    write(out, "image/dicom-odd-length.dcm", dicom(dcm_el(0x0028, 0x0010, b"US", b"\x01", length=1) + big + pix + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 7)))
    write(out, "image/dicom-frames.dcm", dicom(dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 1)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 1)) + pix + dcm_el(0x0028, 0x0008, b"IS", b"-1") + dcm_el(0x7FE0, 0x0010, b"OW", b"\x00" * 16)))
    write(out, "image/dicom-encapsulated-bad.dcm", dicom(dcm_el(0x0028, 0x0010, b"US", struct.pack("<H", 16)) + dcm_el(0x0028, 0x0011, b"US", struct.pack("<H", 16)) + pix
          + struct.pack("<HH", 0x7FE0, 0x0010) + b"OB\x00\x00" + struct.pack("<I", 0xFFFFFFFF) + struct.pack("<HHI", 0xFFFE, 0xE000, 0xFFFFFFF0) + b"\x00" * 8))
    write(out, "image/dicom-trunc.dcm", dicom(big + pix)[:150])

    # --- geospatial ---------------------------------------------------------
    shp_header = lambda shape_type, length_words: struct.pack(">7i", 9994, 0, 0, 0, 0, 0, length_words) + struct.pack("<2i4d4d", 1000, shape_type, -1e308, -1e308, 1e308, 1e308, 0, 0, 0, 0)
    polygon = struct.pack("<i4dii", 5, 0, 0, 1, 1, 0x7FFFFFFF, 0x7FFFFFFF) + struct.pack("<i", 0)
    write(out, "geo/shp-huge-parts.shp", shp_header(5, 50 + 4 + len(polygon) // 2) + struct.pack(">ii", 1, len(polygon) // 2) + polygon)
    write(out, "geo/shp-neg-length.shp", shp_header(5, 0x7FFFFFFF) + struct.pack(">ii", 1, -5) + polygon)
    write(out, "geo/shp-nan.shp", shp_header(1, 50 + 14) + struct.pack(">ii", 1, 10) + struct.pack("<idd", 1, float("nan"), float("inf")))
    write(out, "geo/dbf-huge.dbf", struct.pack("<BBBBIHH", 3, 99, 1, 1, 0xFFFFFFFF, 0xFFFF, 0xFFFF) + b"\x00" * 20 + b"NAME\x00\x00\x00\x00\x00\x00\x00C\x00\x00\x00\x00\xff\x00" + b"\x00" * 14 + b"\r")
    write(out, "geo/wkt-deep.wkt", "GEOMETRYCOLLECTION(" * 50_000 + "POINT(0 0)" + ")" * 50_000)
    write(out, "geo/wkt-nan.wkt", "POLYGON((NaN 0, 1e309 1, -inf 2, NaN 0))")
    write(out, "geo/kml-deep.kml", '<kml xmlns="http://www.opengis.net/kml/2.2">' + "<Folder>" * 100_000 + "</Folder>" * 100_000 + "</kml>")
    write(out, "geo/gpx-nan.gpx", '<gpx version="1.1" creator="x"><trk><trkseg>' + '<trkpt lat="NaN" lon="1e309"/><trkpt lat="91" lon="-1e308"/>' * 1000 + "</trkseg></trk></gpx>")
    write(out, "geo/topojson-arcs.topojson", json.dumps({"type": "Topology", "transform": {"scale": [1e308, 1e308], "translate": [1e308, 0]},
                                                         "objects": {"a": {"type": "Polygon", "arcs": [[0, -1, 2147483647, -2147483648]]}}, "arcs": [[[0, 0], [1e308, 1e308]]]}))
    write(out, "geo/geojson-huge-ring.geojson", json.dumps({"type": "Polygon", "coordinates": [[[0, 0]] * 2_000_000]}))
    write(out, "geo/asc-huge.asc", "ncols 4294967295\nnrows 4294967295\nxllcorner 0\nyllcorner 0\ncellsize 1e-320\nNODATA_value -9999\n1 2 3\n")
    write(out, "geo/asc-neg.asc", "ncols -5\nnrows -5\nxllcorner NaN\nyllcorner inf\ncellsize -1\n1 2 3\n")

    # --- legacy binary ------------------------------------------------------
    write(out, "legacy/doc-fat-cycle.doc", cfb_with_fat_cycle("WordDocument"))
    write(out, "legacy/ppt-fat-cycle.ppt", cfb_with_fat_cycle("PowerPoint Document"))
    write(out, "legacy/xls-fat-cycle.xls", cfb_with_fat_cycle("Workbook"))
    write(out, "legacy/msg-fat-cycle.msg", cfb_with_fat_cycle("__substg1.0_0037001F"))
    write(out, "legacy/cfb-header-only.doc", cfb_with_fat_cycle()[:512])
    write(out, "legacy/cfb-sector-shift.doc", bytes.fromhex("D0CF11E0A1B11AE1") + b"\x00" * 16 + struct.pack("<HHHH", 0x3E, 3, 0xFFFE, 30) + b"\x00" * 480)

    # --- text formats: malformed encodings -------------------------------
    for ext in ("md", "csv", "tsv", "txt", "tex", "rst", "adoc", "org", "ics", "vcf", "srt", "vtt", "eml", "mbox", "bib", "ris", "po", "rtf", "properties", "ini", "toml", "yaml"):
        write(out, f"text/bad-utf8.{ext}", b"\xef\xbb\xbfhello \xff\xfe\xc3\x28 \xed\xa0\x80 \xf4\x90\x80\x80 world\n" * 20)
        write(out, f"text/utf16-odd.{ext}", b"\xff\xfe" + "hello world\n".encode("utf-16-le") + b"\x00")
        write(out, f"text/utf16be.{ext}", b"\xfe\xff" + "hello\n\ud800".encode("utf-16-be", "surrogatepass"))
        write(out, f"text/nul-bytes.{ext}", b"\x00" * 4096)
        write(out, f"text/one-long-line.{ext}", b"a" * (6 * 1024 * 1024))
    write(out, "text/rtf-deep.rtf", "{\\rtf1 " + "{" * 200_000 + "x" + "}" * 200_000 + "}")
    write(out, "text/rtf-bin.rtf", "{\\rtf1 {\\pict\\pngblip\\picw999999999\\pich999999999 \\bin2147483647 ")
    write(out, "text/md-deep.md", "> " * 100_000 + "x\n" + "- " * 100_000 + "y\n" + "[" * 100_000 + "\n")
    write(out, "text/html-deep.html", "<div>" * 200_000 + "x" + "</div>" * 200_000)
    write(out, "text/html-table.html", "<table>" + "<tr>" + '<td colspan="2147483647" rowspan="2147483647">x</td>' * 10 + "</tr>" * 1000 + "</table>")
    write(out, "text/csv-quotes.csv", '"' + "a" * 1000 + "\n" * 1000)
    write(out, "text/csv-many-cols.csv", ",".join(["x"] * 1_000_000) + "\n")
    write(out, "text/tex-recursion.tex", "\\def\\a{\\a\\a}\\a\n\\newcommand{\\b}{\\b}\\b\n\\input{/etc/passwd}\n")
    write(out, "text/latex-deep.tex", "$" + "\\frac{" * 50_000 + "1" + "}{2}" * 50_000 + "$")
    write(out, "text/mathml-deep.mml", '<math xmlns="http://www.w3.org/1998/Math/MathML">' + "<mrow>" * 100_000 + "</mrow>" * 100_000 + "</math>")
    write(out, "text/yaml-alias-bomb.yaml", "a: &a [lol,lol,lol,lol,lol,lol,lol,lol,lol]\n" + "".join(f"{chr(98 + i)}: &{chr(98 + i)} [*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)},*{chr(97 + i)}]\n" for i in range(9)))
    write(out, "text/yaml-deep.yaml", "- " * 100_000 + "x\n")
    write(out, "text/yaml-flow-deep.yaml", "[" * 100_000 + "]" * 100_000)
    write(out, "text/toml-deep.toml", "a = " + "[" * 100_000 + "]" * 100_000)
    write(out, "text/ics-recur.ics", "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:00010101T000000Z\nRRULE:FREQ=SECONDLY;COUNT=2147483647\nEND:VEVENT\nEND:VCALENDAR\n")
    write(out, "text/eml-nested.eml", "MIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=a\n\n" + "--a\nContent-Type: multipart/mixed; boundary=a\n\n" * 50_000 + "--a--\n")
    write(out, "text/eml-b64-bad.eml", "MIME-Version: 1.0\nContent-Type: image/png\nContent-Transfer-Encoding: base64\n\n" + "!!!!" * 100 + "\n")
    write(out, "text/mhtml-cid-cycle.mhtml", "MIME-Version: 1.0\nContent-Type: multipart/related; boundary=a\n\n--a\nContent-Type: text/html\nContent-Location: a.html\n\n<iframe src=\"a.html\"></iframe><img src=\"cid:x\">\n--a\nContent-Type: text/html\nContent-ID: <x>\n\n<img src=\"a.html\">\n--a--\n")


# ---------------------------------------------------------------------------
# generic sweeps


EXTENSIONS = """
3dm 3dxml 3mf aasx abiword accdb adoc aln alto amf arff asc asciidoc asyncapi atom b2mml bcfzip bdf bed bedgraph bib biopax bmp bpmn
cbz cda cdf cellml cgns chart cif cir cml cmmn crg csv d2 dae dat db dbf dbk dc dcm dicom dif dio dita dmn doc docbook docm docx dot drawio
drl dwfx dwg dxf e57 ead embl emf eml emlx eps epub exo fa fasta fastq fb2 fdf fds fit fits fodg fodp fods fodt gb gbr gbxml gcode genbank
geojson geojsonl gexf gff gif gltf glb gml gpkg gpx graphml graphql gv h5 har hdf5 hpgl htm html hwpx ics idml ifc ifcxml ifczip iges igs
iiif inp ipynb j2k jats jdf jp2 jpeg jpg json jsonl jsonld jsonseq jt key kml kmz landxml las laz lcov maf marc marcxml markdown mathml
mbox md mermaid mets mhtml mmd mobi mol mol2 mrc msg msh nc newick nex nii nt numbers nwk obj odg odp ods odt off opml org oxps p21 pages
pam pbm pcd pdb pgm pie plantuml plist plt ply png pnm po potx ppm ppt pptx ps pts ptx puml qr rdf reqif ris rss rst rtf sam sat sbml scad
sch sdf shp sldx slk sqlite srt step stl sto stp svg svgz sxc sxd sxi sxw tex tif tiff toml topojson tsv ttl txt unv vcard vcf vdx vrml
vsd vsdx vss vtk vtp vtt vtu wacz warc webp wig wkt wmf wrl x3d xbrl xdp xfdf xgmml xhtml xls xlsb xlsm xlsx xmi xmind xml xodr xosc xps
xyz yaml yml excalidraw kicad_pcb kicad_sch asc ifc
""".split()



# --- round 4: diagrams, Visio, SVG input and archive paths ----------------------


def drawio_compressed(xml: bytes, url_encode: bool = True) -> str:
    """draw.io's compressed diagram body: raw deflate, then base64, of the URL-encoded XML."""
    import urllib.parse
    data = urllib.parse.quote(xml.decode("utf-8", "replace"), safe="").encode() if url_encode else xml
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    return base64.b64encode(packer.compress(data) + packer.flush()).decode()


def raw_deflate_of_zeros(size: int) -> bytes:
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    chunk = b"\x00" * (1 << 20)
    out = []
    for _ in range(size >> 20):
        out.append(packer.compress(chunk))
    out.append(packer.flush())
    return b"".join(out)


MX_HEAD = '<mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>'
MX_TAIL = "</root></mxGraphModel>"


def mxfile(*diagrams: str) -> str:
    return "<mxfile>" + "".join(f'<diagram id="d{i}" name="p{i}">{body}</diagram>' for i, body in enumerate(diagrams)) + "</mxfile>"


def vsdx(page: str, masters: str | None = None, extra: list[tuple[str, str | bytes]] | None = None) -> bytes:
    rel = "http://schemas.microsoft.com/visio/2010/relationships"
    entries: list[tuple[str, str | bytes]] = [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/document" Target="visio/document.xml"/></Relationships>'),
        ("visio/document.xml", '<VisioDocument xmlns="http://schemas.microsoft.com/office/visio/2012/main"/>'),
        ("visio/_rels/document.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
         f'<Relationship Id="rIdP" Type="{rel}/pages" Target="pages/pages.xml"/>'
         + (f'<Relationship Id="rIdM" Type="{rel}/masters" Target="masters/masters.xml"/>' if masters else "") + "</Relationships>"),
        ("visio/pages/pages.xml", '<Pages xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
         '<Page ID="0" NameU="P"><PageSheet><Cell N="PageWidth" V="8"/><Cell N="PageHeight" V="6"/></PageSheet><Rel r:id="rId1"/></Page></Pages>'),
        ("visio/pages/_rels/pages.xml.rels", f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/page" Target="page1.xml"/></Relationships>'),
        ("visio/pages/page1.xml", f'<PageContents xmlns="http://schemas.microsoft.com/office/visio/2012/main">{page}</PageContents>'),
    ]
    if masters:
        entries += [
            ("visio/masters/masters.xml", '<Masters xmlns="http://schemas.microsoft.com/office/visio/2012/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
             '<Master ID="1" NameU="M"><Rel r:id="rId1"/></Master><Master ID="2" NameU="N"><Rel r:id="rId2"/></Master></Masters>'),
            ("visio/masters/_rels/masters.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
             f'<Relationship Id="rId1" Type="{rel}/master" Target="master1.xml"/><Relationship Id="rId2" Type="{rel}/master" Target="master1.xml"/></Relationships>'),
            ("visio/masters/master1.xml", f'<MasterContents xmlns="http://schemas.microsoft.com/office/visio/2012/main">{masters}</MasterContents>'),
        ]
    return zip_bytes(entries + (extra or []))


def vshape(i: int, inner: str = "", master: str = "", x: str = "1", y: str = "1", w: str = "1", h: str = "1") -> str:
    attrs = f' Master="{master}"' if master else ""
    return (f'<Shape ID="{i}" Type="Shape"{attrs}><Cell N="PinX" V="{x}"/><Cell N="PinY" V="{y}"/><Cell N="Width" V="{w}"/>'
            f'<Cell N="Height" V="{h}"/><Cell N="LocPinX" V="0.5"/><Cell N="LocPinY" V="0.5"/>{inner}</Shape>')


def patch_zip_entry(data: bytearray, name: str, method: int, flags: int) -> None:
    """Set the compression method and flags of one entry, in both its headers."""
    offset = 0
    while (offset := data.find(b"PK\x01\x02", offset)) != -1:
        name_length = struct.unpack_from("<H", data, offset + 28)[0]
        if data[offset + 46: offset + 46 + name_length] == name.encode():
            struct.pack_into("<HH", data, offset + 8, flags, method)
            local = struct.unpack_from("<I", data, offset + 42)[0]
            struct.pack_into("<HH", data, local + 6, flags, method)
        offset += 4


def round4(out: Path) -> None:
    # --- draw.io compressed bodies --------------------------------------------
    cell = '<mxCell id="2" value="x" vertex="1" parent="1"><mxGeometry x="0" y="0" width="80" height="40" as="geometry"/></mxCell>'
    write(out, "r4/drawio/ok-compressed.drawio", mxfile(drawio_compressed((MX_HEAD + cell + MX_TAIL).encode())))
    write(out, "r4/drawio/inflate-bomb-1g.drawio", mxfile(base64.b64encode(raw_deflate_of_zeros(1 << 30)).decode()))
    write(out, "r4/drawio/inflate-bomb-64m-text.drawio", mxfile(drawio_compressed(b"%41" * ((64 << 20) // 3), url_encode=False)))
    write(out, "r4/drawio/truncated-deflate.drawio", mxfile(drawio_compressed((MX_HEAD + cell * 50 + MX_TAIL).encode())[:-40]))
    write(out, "r4/drawio/zlib-not-raw.drawio", mxfile(base64.b64encode(zlib.compress(b"<mxGraphModel/>")).decode()))
    write(out, "r4/drawio/bad-percent.drawio", mxfile(drawio_compressed(b"%zz%4%e3%81%%", url_encode=False)))
    write(out, "r4/drawio/percent-invalid-utf8.drawio", mxfile(drawio_compressed(b"%ff%fe%c3%28" * 1000, url_encode=False)))
    write(out, "r4/drawio/inflated-not-utf8.drawio", mxfile(base64.b64encode(zlib.compress(b"\xff\xfe\x00" * 1000)[2:-4]).decode()))
    write(out, "r4/drawio/base64-whitespace-garbage.drawio", mxfile("A" * 3 + "\n\t =" * 1000 + "====="))
    write(out, "r4/drawio/base64-huge.drawio", mxfile("QUFB" * (8 << 20)))
    write(out, "r4/drawio/compressed-nested-compressed.drawio",
          mxfile(drawio_compressed(mxfile(drawio_compressed((MX_HEAD + cell + MX_TAIL).encode())).encode())))
    write(out, "r4/drawio/compressed-entities.drawio",
          mxfile(drawio_compressed((BILLION_LAUGHS_DTD + MX_HEAD + '<mxCell id="2" value="&lol9;" vertex="1" parent="1"/>' + MX_TAIL).encode())))
    write(out, "r4/drawio/compressed-xxe.drawio",
          mxfile(drawio_compressed((XXE_DTD + MX_HEAD + '<mxCell id="2" value="&xxe;" vertex="1" parent="1"/>' + MX_TAIL).encode())))
    write(out, "r4/drawio/compressed-deep.drawio",
          mxfile(drawio_compressed((MX_HEAD + "<a>" * 100_000 + "</a>" * 100_000 + MX_TAIL).encode(), url_encode=False)))
    write(out, "r4/drawio/many-compressed-pages.drawio",
          mxfile(*[drawio_compressed((MX_HEAD + cell + MX_TAIL).encode())] * 3000))
    # Parent chains and groups.
    chain = "".join(f'<mxCell id="c{i}" vertex="1" parent="{"1" if i == 0 else f"c{i - 1}"}"><mxGeometry x="1" y="1" width="2" height="2" as="geometry"/></mxCell>'
                    for i in range(100_000))
    write(out, "r4/drawio/parent-chain-100k.drawio", mxfile(MX_HEAD + chain + MX_TAIL))
    cycle = "".join(f'<mxCell id="k{i}" vertex="1" parent="k{(i + 1) % 1000}"><mxGeometry width="2" height="2" as="geometry"/></mxCell>' for i in range(1000))
    write(out, "r4/drawio/parent-cycle-1000.drawio", mxfile(MX_HEAD + cycle + MX_TAIL))
    edges = "".join(f'<mxCell id="e{i}" edge="1" parent="1" source="e{(i + 1) % 1000}" target="e{i}"><mxGeometry relative="1" as="geometry"/></mxCell>' for i in range(1000))
    write(out, "r4/drawio/edges-to-edges-cycle.drawio", mxfile(MX_HEAD + edges + MX_TAIL))
    points = "".join(f'<mxPoint x="{i}" y="{i % 7}"/>' for i in range(500_000))
    write(out, "r4/drawio/edge-500k-points.drawio", mxfile(MX_HEAD + f'<mxCell id="e" edge="1" parent="1"><mxGeometry relative="1" as="geometry"><Array as="points">{points}</Array></mxGeometry></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/style-10mb.drawio", mxfile(MX_HEAD + f'<mxCell id="2" style="{"a=b;" * 2_500_000}" vertex="1" parent="1"><mxGeometry width="9" height="9" as="geometry"/></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/label-html-deep.drawio", mxfile(MX_HEAD + '<mxCell id="2" value="' + "&lt;div&gt;" * 100_000 + "x" + "&lt;/div&gt;" * 100_000
                                                         + '" style="html=1;" vertex="1" parent="1"><mxGeometry width="90" height="90" as="geometry"/></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/stencil-compressed-bomb.drawio", mxfile(MX_HEAD + '<mxCell id="2" style="shape=stencil(' + base64.b64encode(raw_deflate_of_zeros(256 << 20)).decode()
                                                                 + ');" vertex="1" parent="1"><mxGeometry width="9" height="9" as="geometry"/></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/image-data-uri-bogus.drawio", mxfile(MX_HEAD + '<mxCell id="2" style="shape=image;image=data:image/png,' + "%" * 100_000
                                                              + ';" vertex="1" parent="1"><mxGeometry width="9" height="9" as="geometry"/></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/image-local-file.drawio", mxfile(MX_HEAD + '<mxCell id="2" style="shape=image;image=file:///etc/passwd;" vertex="1" parent="1"><mxGeometry width="9" height="9" as="geometry"/></mxCell>'
                                                          + '<mxCell id="3" style="shape=image;image=../../../../etc/passwd;" vertex="1" parent="1"><mxGeometry width="9" height="9" as="geometry"/></mxCell>' + MX_TAIL))
    write(out, "r4/drawio/geometry-extremes.drawio", mxfile(MX_HEAD + "".join(
        f'<mxCell id="g{i}" vertex="1" parent="1" style="rotation={v};strokeWidth={v};fontSize={v};arcSize={v};"><mxGeometry x="{v}" y="{v}" width="{v}" height="{v}" as="geometry"/></mxCell>'
        for i, v in enumerate(["1e308", "-1e308", "NaN", "inf", "-0", "1e-320", "99999999999999999999999", ""])) + MX_TAIL))
    write(out, "r4/drawio/embedded.drawio.svg",
          '<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" content="'
          + mxfile(base64.b64encode(raw_deflate_of_zeros(1 << 30)).decode()).replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;") + '"/>')

    # --- Visio -----------------------------------------------------------------
    deep_shapes = '<Shapes>' + "".join(f'<Shape ID="{i}" Type="Group"><Shapes>' for i in range(2, 202)) + vshape(999) + "</Shapes></Shape>" * 200 + "</Shapes>"
    write(out, "r4/visio/groups-200-deep.vsdx", vsdx(deep_shapes))
    write(out, "r4/visio/shapes-300k.vsdx", vsdx("<Shapes>" + "".join(vshape(i + 2) for i in range(300_000)) + "</Shapes>"))
    rows = "".join(f'<Row T="LineTo"><Cell N="X" V="{i % 97}"/><Cell N="Y" V="{i % 89}"/></Row>' for i in range(500_000))
    write(out, "r4/visio/geometry-500k-rows.vsdx", vsdx("<Shapes>" + vshape(2, f'<Section N="Geometry"><Row T="MoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row>{rows}</Section>') + "</Shapes>"))
    nurbs = '<Row T="NURBSTo"><Cell N="X" V="1"/><Cell N="Y" V="1"/><Cell N="A" V="1"/><Cell N="B" V="1"/><Cell N="C" V="1"/><Cell N="D" V="1"/><Cell N="E" V="NURBS(1000000, 3, 0, 0, ' + ", ".join("0.5, 0.5, 0, 1" for _ in range(20_000)) + ')"/></Row>'
    write(out, "r4/visio/nurbs-huge.vsdx", vsdx("<Shapes>" + vshape(2, f'<Section N="Geometry"><Row T="MoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row>{nurbs}</Section>') + "</Shapes>"))
    poly = '<Row T="PolylineTo"><Cell N="X" V="1"/><Cell N="Y" V="1"/><Cell N="A" V="POLYLINE(0, 0, ' + ", ".join(f"{i % 9}, {i % 7}" for i in range(500_000)) + ')"/></Row>'
    write(out, "r4/visio/polyline-500k.vsdx", vsdx("<Shapes>" + vshape(2, f'<Section N="Geometry"><Row T="MoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row>{poly}</Section>') + "</Shapes>"))
    write(out, "r4/visio/extreme-cells.vsdx", vsdx("<Shapes>" + "".join(vshape(i + 2, x=v, y=v, w=v, h=v) for i, v in enumerate(["1e308", "-1e308", "NaN", "INF", "1e-320", "", "=1/0", "THEGUARD(1)"])) + "</Shapes>"))
    write(out, "r4/visio/master-self-reference.vsdx", vsdx("<Shapes>" + vshape(2, master="1") + vshape(3, master="999") + "</Shapes>",
                                                        masters="<Shapes>" + vshape(1, master="1") + vshape(5, master="2") + "</Shapes>"))
    write(out, "r4/visio/master-fan-out.vsdx", vsdx("<Shapes>" + "".join(vshape(i + 2, master="1") for i in range(50_000)) + "</Shapes>",
                                                 masters="<Shapes>" + "".join(vshape(i + 100, f'<Section N="Geometry"><Row T="MoveTo"><Cell N="X" V="0"/><Cell N="Y" V="0"/></Row><Row T="LineTo"><Cell N="X" V="1"/><Cell N="Y" V="1"/></Row></Section>') for i in range(200)) + "</Shapes>"))
    write(out, "r4/visio/text-10mb.vsdx", vsdx("<Shapes>" + vshape(2, "<Text>" + "word " * 2_000_000 + "</Text>") + "</Shapes>"))
    write(out, "r4/visio/text-fields-deep.vsdx", vsdx("<Shapes>" + vshape(2, "<Text>" + "<fld IX='0'>" * 200 + "x" + "</fld>" * 200 + "</Text>") + "</Shapes>"))
    write(out, "r4/visio/connects-cycle.vsdx", vsdx("<Shapes>" + vshape(2) + vshape(3) + "</Shapes><Connects>" + "".join(
        f'<Connect FromSheet="{2 + i % 2}" ToSheet="{3 - i % 2}" FromCell="BeginX" ToCell="PinX"/>' for i in range(100_000)) + "</Connects>"))
    write(out, "r4/visio/rels-escape.vsdx", vsdx("<Shapes/>", extra=[("visio/pages/_rels/pages.xml.rels",
          '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x" Target="../../../../../../etc/passwd"/></Relationships>')]))
    write(out, "r4/visio/image-foreign-bomb.vsdx", vsdx("<Shapes>" + vshape(2, '<ForeignData ForeignType="Bitmap"><Rel r:id="rIdImg" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></ForeignData>') + "</Shapes>",
          extra=[("visio/pages/_rels/page1.xml.rels", '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/a.png"/></Relationships>'),
                 ("visio/media/a.png", png(2_000_000_000, 2_000_000_000))]))
    vdx_head = '<?xml version="1.0"?><VisioDocument xmlns="http://schemas.microsoft.com/visio/2003/core"><Pages><Page ID="0"><PageSheet><PageProps><PageWidth>8</PageWidth><PageHeight>6</PageHeight></PageProps></PageSheet>'
    vdx_tail = "</Page></Pages></VisioDocument>"
    vdx_shape = lambda i, inner="": f'<Shape ID="{i}"><XForm><PinX>1</PinX><PinY>1</PinY><Width>1</Width><Height>1</Height></XForm>{inner}</Shape>'
    write(out, "r4/visio/vdx-deep-groups.vdx", vdx_head + "<Shapes>" + "".join(f'<Shape ID="{i}" Type="Group"><Shapes>' for i in range(2, 5002)) + vdx_shape(9) + "</Shapes></Shape>" * 5000 + "</Shapes>" + vdx_tail)
    write(out, "r4/visio/vdx-200k-shapes.vdx", vdx_head + "<Shapes>" + "".join(vdx_shape(i) for i in range(200_000)) + "</Shapes>" + vdx_tail)
    write(out, "r4/visio/vdx-geom-rows.vdx", vdx_head + "<Shapes>" + vdx_shape(2, "<Geom><MoveTo IX='1'><X>0</X><Y>0</Y></MoveTo>" + "".join(f"<LineTo IX='{i}'><X>{i % 5}</X><Y>NaN</Y></LineTo>" for i in range(500_000)) + "</Geom>") + "</Shapes>" + vdx_tail)
    write(out, "r4/visio/vdx-bindata-bomb.vdx", vdx_head + "<Shapes>" + vdx_shape(2, '<ForeignData ForeignType="Bitmap" CompressionType="PNG"><Rel/></ForeignData>') + "</Shapes>" + vdx_tail.replace("</VisioDocument>", '<Windows/><DocumentSettings/></VisioDocument>')
          .replace("</Pages>", "</Pages><BinData>" + base64.b64encode(png(2_000_000_000, 2_000_000_000)).decode() * 2 + "</BinData>"))
    write(out, "r4/visio/vdx-entities.vdx", BILLION_LAUGHS_DTD + vdx_head + "<Shapes>" + vdx_shape(2, "<Text>&lol9;</Text>") + "</Shapes>" + vdx_tail)

    # --- BPMN --------------------------------------------------------------------
    bpmn_ns = 'xmlns="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" xmlns:dc="http://www.omg.org/spec/DD/20100524/DC" xmlns:di="http://www.omg.org/spec/DD/20100524/DI"'
    nested = "".join(f'<subProcess id="s{i}">' for i in range(5000)) + '<task id="t"/>' + "</subProcess>" * 5000
    write(out, "r4/bpmn/subprocess-5000-deep.bpmn", f'<definitions {bpmn_ns}><process id="p">{nested}</process></definitions>')
    tasks = "".join(f'<task id="t{i}" name="task {i}"/>' for i in range(100_000))
    flows = "".join(f'<sequenceFlow id="f{i}" sourceRef="t{i}" targetRef="t{(i + 1) % 100_000}"/>' for i in range(100_000))
    write(out, "r4/bpmn/100k-tasks-cycle-no-di.bpmn", f'<definitions {bpmn_ns}><process id="p">{tasks}{flows}</process></definitions>')
    shapes = "".join(f'<bpmndi:BPMNShape id="sh{i}" bpmnElement="t{i}"><dc:Bounds x="{i * 120}" y="0" width="100" height="80"/></bpmndi:BPMNShape>' for i in range(100_000))
    write(out, "r4/bpmn/100k-tasks-di.bpmn", f'<definitions {bpmn_ns}><process id="p">{tasks}</process><bpmndi:BPMNDiagram><bpmndi:BPMNPlane bpmnElement="p">{shapes}</bpmndi:BPMNPlane></bpmndi:BPMNDiagram></definitions>')
    write(out, "r4/bpmn/dangling-refs.bpmn", f'<definitions {bpmn_ns}><process id="p"><sequenceFlow id="f" sourceRef="nope" targetRef="f"/><boundaryEvent id="b" attachedToRef="b"/>'
          '<task id="t" default="missing"/><callActivity id="c" calledElement="p"/></process><collaboration><participant id="x" processRef="x"/><messageFlow id="m" sourceRef="m" targetRef="m"/></collaboration></definitions>')
    write(out, "r4/bpmn/label-1mb.bpmn", f'<definitions {bpmn_ns}><process id="p"><task id="t" name="{"word " * 200_000}"/></process></definitions>')
    write(out, "r4/bpmn/duplicate-ids.bpmn", f'<definitions {bpmn_ns}><process id="p">' + '<task id="t"/>' * 50_000 + '<sequenceFlow id="t" sourceRef="t" targetRef="t"/></process></definitions>')
    write(out, "r4/bpmn/laneset-deep.bpmn", f'<definitions {bpmn_ns}><process id="p">' + "<laneSet><lane id='l'><childLaneSet>" * 3000 + "</childLaneSet></lane></laneSet>" * 3000 + "</process></definitions>")

    # --- Graphviz ------------------------------------------------------------------
    write(out, "r4/dot/html-label-deep.gv", "digraph G { a [label=<" + "<table><tr><td>" * 20_000 + "x" + "</td></tr></table>" * 20_000 + ">]; }")
    write(out, "r4/dot/html-label-unterminated.gv", "digraph G { a [label=<<b>" + "<" * 100_000 + "]; }")
    write(out, "r4/dot/record-deep.gv", 'digraph G { a [shape=record label="' + "{a|" * 20_000 + "x" + "}" * 20_000 + '"]; }')
    write(out, "r4/dot/edge-chain-100k.gv", "digraph G { " + " -> ".join(f"n{i}" for i in range(100_000)) + "; }")
    write(out, "r4/dot/escapes.gv", 'digraph G { a [label="' + "\\" * 100_001 + '"]; b [label="\\N\\G\\E\\T\\H\\L\\l\\r\\n"]; "\\"" -> "\\\\"; }')
    write(out, "r4/dot/nul-and-control.gv", "digraph G { a\x00b -> c\x01; d [label=\"\x00\"]; }")
    write(out, "r4/dot/ports-and-compass.gv", "digraph G { a:p1:ne -> b:::; c:\"\":\"\" -> d:n:s:e:w; " + "x:" * 50_000 + "y; }")
    write(out, "r4/dot/strict-multi-and-undirected-mix.gv", "strict digraph { a -- b; a -> b; a -> a; subgraph { a } -> subgraph { b }; edge [dir=both arrowhead=" + "dot" * 50_000 + "] }")
    write(out, "r4/dot/huge-numeric-attrs.gv", 'digraph G { graph [rankdir=LR ratio="1e308" margin="NaN,inf" pad="-1e308" splines=ortho]; node [shape=polygon sides=2147483647 peripheries=1000000 skew=1e308 distortion=NaN]; a; b; a -> b [arrowsize=1e308 labelangle=NaN]; }')
    write(out, "r4/dot/many-clusters-flat.gv", "digraph G {" + "".join(f"subgraph cluster_{i} {{ n{i}; }}" for i in range(50_000)) + "}")
    write(out, "r4/dot/comment-unterminated.gv", "digraph G { a /* " + "x" * 1_000_000)
    write(out, "r4/dot/utf16.gv", "\ufeffdigraph G { a -> b }".encode("utf-16-le"))

    # --- Mermaid ------------------------------------------------------------------
    write(out, "r4/mmd/sequence-100k.mmd", "sequenceDiagram\n" + "".join(f"A{i % 50}->>A{(i + 1) % 50}: m{i}\n" for i in range(100_000)))
    write(out, "r4/mmd/sequence-deep-blocks.mmd", "sequenceDiagram\n" + "loop l\n" * 20_000 + "A->>B: x\n" + "end\n" * 20_000)
    write(out, "r4/mmd/sequence-unbalanced.mmd", "sequenceDiagram\n" + "end\n" * 1000 + "alt a\nopt b\npar c\nA->>B: x\n")
    write(out, "r4/mmd/class-cycle.mmd", "classDiagram\n" + "".join(f"C{i} <|-- C{(i + 1) % 5000}\n" for i in range(5000)))
    write(out, "r4/mmd/state-deep.mmd", "stateDiagram-v2\n" + "".join(f"state S{i} {{\n" for i in range(20_000)) + "[*] --> X\n" + "}\n" * 20_000)
    write(out, "r4/mmd/mindmap-deep-indent.mmd", "mindmap\n" + "".join(" " * i + f"n{i}\n" for i in range(5_000)))
    write(out, "r4/mmd/pie-extremes.mmd", 'pie\n"a" : 1e308\n"b" : NaN\n"c" : -5\n"d" : 1e308\n"e" : inf\n')
    write(out, "r4/mmd/gantt-extremes.mmd", "gantt\ndateFormat X\n" + "".join(f"section s{i}\nt{i} :t{i}, {10**18}, {10**18}\n" for i in range(1000)))
    write(out, "r4/mmd/init-directive-huge.mmd", "%%{init: " + "{\"a\":" * 50_000 + "1" + "}" * 50_000 + "}%%\nflowchart TD\na-->b\n")
    write(out, "r4/mmd/frontmatter-unterminated.mmd", "---\ntitle: " + "x" * 1_000_000 + "\nflowchart TD\na-->b\n")
    write(out, "r4/mmd/label-markdown-nesting.mmd", 'flowchart TD\na["`' + "**_" * 30_000 + "x" + "_**" * 30_000 + '`"]-->b\n')
    write(out, "r4/mmd/er-many.mmd", "erDiagram\n" + "".join(f"E{i} ||--o{{ E{(i * 7) % 3000} : r\n" for i in range(30_000)))
    write(out, "r4/mmd/gitgraph.mmd", "gitGraph\n" + "".join(f"branch b{i}\ncommit\ncheckout main\nmerge b{i}\n" for i in range(5000)) + "checkout nope\nmerge nope\n")
    write(out, "r4/mmd/unknown-type.mmd", "zzzDiagram\n" + "a-->b\n" * 100_000)
    write(out, "r4/mmd/flow-edge-chain.mmd", "flowchart LR\n" + "-->".join(f"n{i}" for i in range(100_000)) + "\n")

    # --- SVG input -------------------------------------------------------------------
    svg = lambda body, head="": f'{head}<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">{body}</svg>'
    write(out, "r4/svg/groups-100k.svg", svg("<g>" * 100_000 + '<rect width="1" height="1"/>' + "</g>" * 100_000))
    write(out, "r4/svg/groups-1m.svg", svg("<g>" * 1_000_000 + "</g>" * 1_000_000))
    write(out, "r4/svg/nested-svg-10k.svg", svg('<svg viewBox="0 0 0 0" width="0">' * 10_000 + "</svg>" * 10_000))
    write(out, "r4/svg/tspan-100k.svg", svg("<text>" + "<tspan>" * 100_000 + "x" + "</tspan>" * 100_000 + "</text>"))
    write(out, "r4/svg/entities.svg", svg("<text>&lol9;</text>", BILLION_LAUGHS_DTD))
    write(out, "r4/svg/xxe.svg", svg("<text>&xxe;</text>", XXE_DTD))
    write(out, "r4/svg/parameter-entities.svg", svg("", '<!DOCTYPE s [<!ENTITY % a "<!ENTITY b \'x\'>"> %a;]>'))
    uses = '<defs><rect id="u0" width="1" height="1"/>' + "".join(f'<g id="u{i}"><use href="#u{i - 1}"/><use href="#u{i - 1}" x="1"/><use href="#u{i - 1}" y="1"/><use href="#u{i - 1}" x="1" y="1"/></g>' for i in range(1, 30)) + '</defs><use href="#u29"/>'
    write(out, "r4/svg/use-exponential.svg", svg(uses))
    write(out, "r4/svg/use-cycle.svg", svg('<g id="a"><use href="#b"/></g><g id="b"><use xlink:href="#a"/></g><use href="#a"/><use href="#self" id="self"/>'))
    write(out, "r4/svg/gradient-href-cycle.svg", svg('<defs><linearGradient id="g1" href="#g2"/><linearGradient id="g2" xlink:href="#g1"/><pattern id="p1" href="#p2"/><pattern id="p2" href="#p1"/></defs><rect width="9" height="9" fill="url(#g1)" stroke="url(#p1)"/>'))
    write(out, "r4/svg/clip-mask-cycle.svg", svg('<defs><clipPath id="c1" clip-path="url(#c2)"><rect width="9" height="9" clip-path="url(#c1)"/></clipPath><clipPath id="c2" clip-path="url(#c1)"/><mask id="m"><rect width="9" height="9" mask="url(#m)"/></mask></defs><rect width="9" height="9" clip-path="url(#c1)" mask="url(#m)"/>'))
    write(out, "r4/svg/pattern-self.svg", svg('<defs><pattern id="p" width="1" height="1" patternUnits="userSpaceOnUse"><rect width="1" height="1" fill="url(#p)"/></pattern></defs><rect width="99" height="99" fill="url(#p)"/>'))
    write(out, "r4/svg/marker-self.svg", svg('<defs><marker id="m" markerWidth="9" markerHeight="9"><path d="M0 0 L9 9" marker-start="url(#m)" marker-end="url(#m)"/></marker></defs><path d="M0 0 L50 50 L99 0" marker-mid="url(#m)"/>'))
    write(out, "r4/svg/filter-chain.svg", svg('<defs><filter id="f">' + "".join(f'<feGaussianBlur in="r{i}" result="r{i + 1}" stdDeviation="1e308"/>' for i in range(10_000)) + '</filter></defs><rect width="9" height="9" filter="url(#f)"/>'))
    write(out, "r4/svg/local-and-remote-refs.svg", svg('<image href="file:///etc/passwd" width="9" height="9"/><image href="../../../../etc/passwd" width="9" height="9"/><image href="http://127.0.0.1:9/x.png" width="9" height="9"/>'
                                                     '<use href="other.svg#x"/><style>@import url(http://127.0.0.1:9/a.css); rect { fill: url(http://127.0.0.1:9/f#x) }</style><feImage href="http://127.0.0.1:9/x"/>'))
    write(out, "r4/svg/css-huge.svg", svg("<style>" + "".join(f".c{i} rect, #i{i} > g ~ path:not(.x) {{ fill: #{i % 0xffffff:06x} }}\n" for i in range(200_000)) + '</style><rect class="c5" width="9" height="9"/>'))
    write(out, "r4/svg/path-garbage.svg", svg('<path d="' + "M" * 1_000_000 + '"/><path d="M 0 0 A 1e308 1e308 1e308 1 1 1e308 1e308 A 0 0 0 0 0 0 0 Z"/><path d="M1e400 1e400 L NaN inf"/><polyline points="' + "1," * 1_000_001 + '"/>'))
    write(out, "r4/svg/transforms-extreme.svg", svg('<g transform="' + "rotate(1e308) skewX(90) scale(1e308) matrix(0 0 0 0 0 0) " * 10_000 + '"><rect width="9" height="9"/></g>'))
    write(out, "r4/svg/foreign-object-html-deep.svg", svg('<foreignObject width="99" height="99"><div xmlns="http://www.w3.org/1999/xhtml">' + "<div>" * 100_000 + "x" + "</div>" * 100_000 + "</div></foreignObject>"))
    write(out, "r4/svg/svgz-bomb.svgz", gzip.compress(b"<svg xmlns='http://www.w3.org/2000/svg'>" + b" " * (1 << 30) + b"</svg>", 9))
    write(out, "r4/svg/utf16-and-bom.svg", "\ufeff".encode("utf-16-be") + svg('<text>é</text>').encode("utf-16-be"))
    write(out, "r4/svg/encoding-lie.svg", b'<?xml version="1.0" encoding="UTF-16"?>' + svg("<text>\xc3\xa9</text>").encode())

    # --- archives with odd paths -------------------------------------------------------
    odd_names = [
        "/etc/passwd", "../../../../tmp/x", "..\\..\\x.xml", "C:\\Windows\\x.xml", "word\\document.xml", "./word/document.xml",
        "word//document.xml", "word/./document.xml", "word/../word/document.xml", "a" * 65_000, "x\x00.xml", "\u202etxt.xml",
        "Word/Document.xml", "word/document.xml/", "e\u0301.xml", "\u00e9.xml", "con.xml", "nul", "",
    ]
    for ext in ("docx", "xlsx", "pptx", "vsdx", "epub", "cbz", "kmz", "3mf", "xmind", "idml", "hwpx", "aasx", "bcfzip", "omex", "ifczip", "xlsb", "fb2.zip", "zip"):
        entries: list[tuple[str, str | bytes]] = [(name, b"<x/>") for name in odd_names]
        write(out, f"r4/archive/odd-names.{ext}", zip_bytes(entries))
        write(out, f"r4/archive/backslash-parts.{ext}", zip_bytes([("[Content_Types].xml", CONTENT_TYPES), ("_rels\\.rels", ROOT_RELS.format(target="word/document.xml")),
                                                                  ("word\\document.xml", simple_docx_body("<w:p/>")), ("META-INF\\container.xml", "<container/>")]))
        # Unsupported compression method (12 = bzip2, 99 = AES) and the encrypted flag.
        for label, method, flags in (("bzip2", 12, 0), ("aes", 99, 1), ("encrypted", 8, 1), ("method-255", 255, 0)):
            data = bytearray(zip_bytes([("[Content_Types].xml", CONTENT_TYPES), ("word/document.xml", simple_docx_body("<w:p/>")), ("mimetype", "application/epub+zip")]))
            offset = 0
            while (offset := data.find(b"PK\x03\x04", offset)) != -1:
                struct.pack_into("<HH", data, offset + 6, flags, method)
                offset += 4
            offset = 0
            while (offset := data.find(b"PK\x01\x02", offset)) != -1:
                struct.pack_into("<HH", data, offset + 8, flags, method)
                offset += 4
            write(out, f"r4/archive/{label}.{ext}", bytes(data))
        # Symlink entries: Unix mode 0o120777 in the external attributes.
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as archive:
            info = zipfile.ZipInfo("word/document.xml")
            info.create_system = 3
            info.external_attr = (0o120777 << 16)
            archive.writestr(info, "/etc/passwd")
            archive.writestr("[Content_Types].xml", CONTENT_TYPES)
        write(out, f"r4/archive/symlink.{ext}", buffer.getvalue())
        # The same name twice with different content, and a 70,000-entry archive.
        write(out, f"r4/archive/duplicate-case.{ext}", zip_bytes([("word/document.xml", simple_docx_body("<w:p/>")), ("WORD/DOCUMENT.XML", "<bad"), ("word/document.xml", "<bad")]))
    write(out, "r4/archive/70k-entries.cbz", zip_bytes([(f"{i:06}.png", b"x") for i in range(70_000)]))
    write(out, "r4/archive/cbz-nested-zip.cbz", zip_bytes([("a.zip", zip_bytes([("b.png", png(1, 1))])), ("c.cbz", b"PK\x03\x04")]))

    # Odd paths inside packages that are otherwise the repository's valid samples.
    root = Path(__file__).resolve().parent.parent
    packages = [root / "samples/source" / name for name in ("sample.docx", "sample.pptx", "sample.xlsx", "sample.ifczip")]
    packages += sorted(path for path in (root / "tests/fixtures").iterdir()
                       if path.suffix in {".xlsb", ".epub", ".odp", ".ods", ".odt", ".3dxml", ".aasx", ".bcfzip", ".dwfx", ".hwpx",
                                          ".idml", ".key", ".kmz", ".numbers", ".omex", ".pages", ".xmind", ".docx", ".pptx", ".xlsx", ".wacz"})
    traversals = ["../../../../etc/passwd", "/etc/passwd", "file:///etc/passwd", "C:\\Windows\\win.ini", "%2e%2e/%2e%2e/etc/passwd",
                  "word/../../../x.xml", "\\\\server\\share\\x.xml", "http://127.0.0.1:9/x.xml", "", "#frag", "a" * 70_000]
    for package in packages:
        if not package.exists():
            continue
        with zipfile.ZipFile(package) as archive:
            original = [(info.filename, archive.read(info)) for info in archive.infolist()]
        main = max((entry for entry in original if entry[0].endswith((".xml", ".json", ".bin", ".opf", ".kml", ".ifc"))),
                   key=lambda entry: len(entry[1]), default=original[0])
        stem = package.name.replace(".", "-")
        variants = {"/" + main[0]: main[1], main[0].replace("/", "\\"): b"<bad", "./" + main[0]: b"<bad", main[0].upper(): b"<bad",
                    "../" + main[0]: b"<bad", main[0] + "/": b"", main[0] + "\x00": b"<bad"}
        write(out, f"r4/package/{stem}/shadow-before{package.suffix}", zip_bytes(list(variants.items()) + original))
        write(out, f"r4/package/{stem}/shadow-after{package.suffix}", zip_bytes(original + list(variants.items())))
        write(out, f"r4/package/{stem}/main-renamed-backslash{package.suffix}",
              zip_bytes([(name.replace("/", "\\") if name == main[0] else name, data) for name, data in original]))
        for index, target in enumerate(traversals):
            mutated = []
            for name, data in original:
                if name.endswith(".rels") or name.endswith("container.xml") or name.endswith(".opf") or name.endswith("manifest.xml"):
                    data = re.sub(rb'(Target|full-path|href|full_path)="[^"]*"', lambda m: m.group(1) + b'="' + target.encode() + b'"', data)
                mutated.append((name, data))
            write(out, f"r4/package/{stem}/target-{index}{package.suffix}", zip_bytes(mutated))
        for label, method, flags in (("method-12", 12, 0), ("method-99", 99, 1), ("encrypted", 8, 1)):
            data = bytearray(zip_bytes(original))
            patch_zip_entry(data, main[0], method, flags)
            write(out, f"r4/package/{stem}/main-{label}{package.suffix}", bytes(data))
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as archive:
            for name, data in original:
                info = zipfile.ZipInfo(name)
                if name == main[0]:
                    info.create_system = 3
                    info.external_attr = 0o120777 << 16
                    data = b"/etc/passwd"
                archive.writestr(info, data)
        write(out, f"r4/package/{stem}/main-symlink{package.suffix}", buffer.getvalue())

    # --- seed mutations of the repository's own diagram samples -----------------------
    rng = random.Random(4)
    for sample in [root / "samples/source/sample.drawio", root / "samples/source/sample.bpmn", root / "tests/fixtures/sample_bpmn.bpmn",
                   root / "samples/source/sample.dot", root / "samples/source/sample-architecture.dot", root / "samples/source/sample.mmd",
                   root / "samples/source/sample-sequence.mmd", root / "samples/source/sample.d2", root / "samples/source/sample.puml",
                   root / "samples/source/sample.vsd"]:
        if not sample.exists():
            continue
        data = sample.read_bytes()
        for index, mutant in enumerate(mutate_text(data, rng) * 4 if sample.suffix != ".vsd" else []):
            write(out, f"r4/seed/{sample.name}/mut-{index}{sample.suffix}", mutant)
        for index in range(1, 20):
            write(out, f"r4/seed/{sample.name}/trunc-{index * 5}{sample.suffix}", data[: len(data) * index // 20])
        for index in range(40):
            mutant = bytearray(data)
            for _ in range(rng.randint(1, 8)):
                position = rng.randrange(len(mutant))
                mutant[position] = rng.choice([0x00, 0xFF, ord("<"), ord(">"), ord('"'), ord("-"), ord("9"), rng.randrange(256)])
            write(out, f"r4/seed/{sample.name}/flip-{index}{sample.suffix}", bytes(mutant))



# --- draw.io grammar fuzzing ------------------------------------------------------


DRAWIO_EXTREMES = ["NaN", "nan", "inf", "-inf", "Infinity", "1e308", "-1e308", "1e309", "1e-320", "-0", "0", "-1",
                   "99999999999999999999", "4294967296", "0.5", "", "x", "1,5", "1e400", "-2147483649", "3.4e38"]


def drawio_vocabulary() -> tuple[list[str], list[str]]:
    """Style keys and shape names the draw.io reader looks for, read from its source."""
    root = Path(__file__).resolve().parent.parent / "src" / "drawio"
    keys: set[str] = set()
    names: set[str] = set()
    for source in sorted(root.glob("*.rs")):
        text = source.read_text(encoding="utf-8")
        keys.update(re.findall(r'style\.[a-z_]+\("([A-Za-z]+)"', text))
        names.update(re.findall(r'"((?:mxgraph\.)?[a-z][a-zA-Z0-9_.]{2,60})"', text))
    keys.update({"edgeStyle", "shape", "html", "whiteSpace", "points", "entryX", "entryY", "exitX", "exitY", "exitDx", "entryDx",
                 "sourcePortConstraint", "targetPortConstraint", "jettySize", "orthogonalLoop", "childLayout", "collapsible",
                 "startSize", "swimlaneLine", "container", "pointerEvents", "verticalLabelPosition", "labelPosition", "aspect"})
    return sorted(keys), sorted(names)


def drawio_fuzz(out: Path, count: int, rng: random.Random) -> None:
    keys, names = drawio_vocabulary()
    edge_styles = ["segmentEdgeStyle", "orthogonalEdgeStyle", "elbowEdgeStyle", "entityRelationEdgeStyle", "isometricEdgeStyle",
                   "loopEdgeStyle", "sideToSideEdgeStyle", "topToBottomEdgeStyle", "none", ""]
    named = ["swimlane", "ellipse", "rhombus", "triangle", "line", "group", "text", "label", "image", "table", "tableRow",
             "partialRectangle", "shape=table", "edgeLabel", "rounded=1", "html=1"]

    def number() -> str:
        if rng.random() < 0.35:
            return rng.choice(DRAWIO_EXTREMES)
        return str(rng.choice([rng.randint(-50, 400), round(rng.uniform(-2, 2), 3), rng.randint(0, 2000)]))

    def style() -> str:
        parts = []
        if rng.random() < 0.5:
            parts.append(rng.choice(named))
        for _ in range(rng.randint(0, 10)):
            key = rng.choice(keys)
            roll = rng.random()
            if key == "shape" or roll < 0.25:
                value = rng.choice(names) if names else "rect"
            elif key == "edgeStyle":
                value = rng.choice(edge_styles)
            elif roll < 0.8:
                value = number()
            else:
                value = rng.choice(["#ff0000", "none", "default", "1", "0", "%", ";", "=", "data:image/png,%", "é", "a" * 300])
            parts.append(f"{key}={value}")
        return ";".join(parts) + (";" if rng.random() < 0.5 else "")

    def html_label() -> str:
        roll = rng.random()
        if roll < 0.4:
            rows = rng.randint(0, 6)
            body = "".join(
                "<tr>" + "".join(
                    f'<{rng.choice(["td", "th"])} colspan="{rng.choice(["1", "2", "0", "-1", "99999", "x", "1e9"])}" '
                    f'style="font-size:{number()}px;text-align:{rng.choice(["left", "right", "center", "x"])}">'
                    f'{rng.choice(["a", "", "<b>b</b>", "<br>", "<table><tr><td>n</td></tr></table>", "&amp;", "x" * 50])}'
                    f'</{rng.choice(["td", "th", "tr", ""])}>'
                    for _ in range(rng.randint(0, 5))) + rng.choice(["</tr>", "", "<tr>"])
                for _ in range(rows))
            table = (f'<table border="{number()}" cellpadding="{number()}" cellspacing="{number()}" '
                     f'style="width:{rng.choice(["100%", "50px", number()])};height:{rng.choice(["100%", number()])};'
                     f'border-collapse:{rng.choice(["collapse", "separate"])};font-size:{number()}px">{body}'
                     f'{rng.choice(["</table>", "", "</table></table>"])}')
            return rng.choice([table, "</table>" + table, table + "<table", "<table>", "</table><table>", "x" + table])
        if roll < 0.6:
            return rng.choice(["<div>", "<span style=\"font-size:" + number() + "px\">", "<b>", "<i>", "<u>", "<font size=\"" + number() + "\">"]) * rng.randint(1, 50) + "x"
        if roll < 0.7:
            return "<br>" * rng.randint(0, 3000)
        return rng.choice(["", "x", "word " * rng.randint(1, 400), "&lt;b&gt;", "‮́", "a\x01b"])

    def escape(text: str) -> str:
        return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")

    def image() -> str:
        return rng.choice([
            "data:image/png," + base64.b64encode(png(rng.choice([1, 0, 100000]), rng.choice([1, 0, 100000]))).decode(),
            "data:image/png;base64," + base64.b64encode(png(1, 1)).decode(),
            "data:image/svg+xml," + base64.b64encode(f'<svg xmlns="http://www.w3.org/2000/svg" width="{number()}" height="{number()}"/>'.encode()).decode(),
            "data:image/svg+xml;base64,!!!", "data:image/jpeg;base64," + base64.b64encode(jpeg_sof(65535, 65535)).decode(),
            "data:,", "data:image/png;base64,", "data:image/gif;base64," + "A" * 1000,
        ])

    for index in range(count):
        cells = ['<mxCell id="0"/>', '<mxCell id="1" parent="0"/>']
        ids = ["1"]
        for cell in range(rng.randint(1, 25)):
            cid = f"c{cell}"
            parent = rng.choice(ids + ["missing", cid])
            st = style()
            if rng.random() < 0.15:
                st += ";image=" + image().replace(";", "%3B")
            value = escape(html_label()) if rng.random() < 0.7 else ""
            geometry = (f'<mxGeometry x="{number()}" y="{number()}" width="{number()}" height="{number()}" as="geometry"'
                        + (' relative="1"' if rng.random() < 0.2 else "") + ">")
            if rng.random() < 0.4:
                points = "".join(f'<mxPoint x="{number()}" y="{number()}"/>' for _ in range(rng.randint(0, 30)))
                geometry += f'<Array as="points">{points}</Array>'
            if rng.random() < 0.3:
                geometry += f'<mxPoint x="{number()}" y="{number()}" as="{rng.choice(["sourcePoint", "targetPoint", "offset"])}"/>'
            geometry += "</mxGeometry>"
            if rng.random() < 0.4 and len(ids) > 1:
                kind = (f'edge="1" source="{rng.choice(ids + ["nope", cid])}" target="{rng.choice(ids + ["nope", cid])}" '
                        f'style="edgeStyle={rng.choice(edge_styles)};{st}"')
            else:
                kind = f'vertex="1" style="{escape(st)}"'
            cells.append(f'<mxCell id="{cid}" value="{value}" {kind} parent="{parent}">{geometry}</mxCell>')
            ids.append(cid)
        model = (f'<mxGraphModel dx="{number()}" dy="{number()}" pageWidth="{number()}" pageHeight="{number()}" '
                 f'background="{rng.choice(["#fff", "none", "x"])}"><root>{"".join(cells)}</root></mxGraphModel>')
        wrap = rng.random()
        if wrap < 0.4:
            body = model
        elif wrap < 0.75:
            body = drawio_compressed(model.encode())
        elif wrap < 0.9:
            body = f"<![CDATA[{drawio_compressed(model.encode()) if rng.random() < 0.5 else model}]]>"
        else:
            body = drawio_compressed(model.encode(), url_encode=False)
        write(out, f"drawio-fuzz/{index // 500:03}/case-{index:05}.drawio", mxfile(body))


def cmmn_fuzz(out: Path, count: int, rng: random.Random) -> None:
    """Random CMMN models with Diagram Interchange, and mutations of the samples."""
    # Half the cases rarely use an extreme number: the reader refuses a model
    # with one bad bound, so those are the cases that reach the layout code.
    extreme = [0.3]

    def number() -> str:
        if rng.random() < extreme[0]:
            return rng.choice(DRAWIO_EXTREMES)
        return str(rng.choice([rng.randint(0, 2000), round(rng.uniform(1, 500), 2)]))

    kinds = ["humanTask", "processTask", "caseTask", "decisionTask", "task", "milestone", "stage", "eventListener",
             "timerEventListener", "userEventListener", "caseFileItem", "planningTable", "sentry", "discretionaryItem"]
    names = lambda: rng.choice(["", "Review", "word " * rng.randint(1, 3000), "x" * rng.randint(1, 20_000),
                                "&amp;&lt;", "‮́", "a\tb\nc"])
    for index in range(count):
        extreme[0] = 0.3 if index % 2 else 0.003
        items = rng.randint(1, 40)
        ids = [f"i{n}" for n in range(items)]
        nested = rng.randint(0, 120 if extreme[0] > 0.1 else 70) if rng.random() < 0.2 else 0
        model = "".join(f'<stage id="s{n}" name="{names()}">' for n in range(nested))
        for n, item in enumerate(ids):
            kind = rng.choice(kinds)
            model += (f'<planItem id="{item}" name="{names()}" definitionRef="{rng.choice(["d" + str(n), "missing", item, ""])}">'
                      + (f'<entryCriterion id="e{n}" sentryRef="{rng.choice(ids + ["nope"])}"/>' if rng.random() < 0.3 else "")
                      + f'</planItem><{kind} id="d{n}" name="{names()}"/>')
            if rng.random() < 0.3:
                model += (f'<sentry id="se{n}"><planItemOnPart id="op{n}" sourceRef="{rng.choice(ids + ["nope"])}">'
                          f'<standardEvent>{rng.choice(["complete", "x", ""])}</standardEvent></planItemOnPart></sentry>')
        model += "</stage>" * nested
        shapes = "".join(
            f'<cmmndi:CMMNShape id="sh{n}" cmmnElementRef="{rng.choice(ids + ["nope", "CasePlan"])}" isCollapsed="{rng.choice(["true", "false", "x"])}">'
            f'<dc:Bounds x="{number()}" y="{number()}" width="{number()}" height="{number()}"/>'
            + (f'<cmmndi:CMMNLabel><dc:Bounds x="{number()}" y="{number()}" width="{number()}" height="{number()}"/></cmmndi:CMMNLabel>' if rng.random() < 0.3 else "")
            + "</cmmndi:CMMNShape>"
            for n in range(rng.randint(0, items + 5)))
        edges = "".join(
            f'<cmmndi:CMMNEdge id="ed{n}" cmmnElementRef="{rng.choice(["op0", "nope", ""])}" '
            f'sourceCMMNElementRef="{rng.choice(ids + ["nope"])}" targetCMMNElementRef="{rng.choice(ids + ["nope"])}">'
            + "".join(f'<di:waypoint x="{number()}" y="{number()}"/>'
                      for _ in range(rng.choice([0, 1, 2, 5, 50, 5000] if extreme[0] > 0.1 else [2, 3, 5, 50])))
            + "</cmmndi:CMMNEdge>"
            for n in range(rng.randint(0, items)))
        diagrams = rng.choice([1, 1, 1, 0, 2, 150] if extreme[0] > 0.1 else [1, 1, 2])
        if diagrams > 2:
            # Many diagrams, each small: the file stays a few megabytes.
            shapes, edges = shapes[:2_000], ""
        di = "".join(f'<cmmndi:CMMNDiagram id="dg{d}" name="{names()}" cmmnElementRef="CasePlan">{shapes}{edges}</cmmndi:CMMNDiagram>'
                     for d in range(diagrams))
        document = ('<?xml version="1.0" encoding="UTF-8"?><definitions xmlns="http://www.omg.org/spec/CMMN/20151109/MODEL" '
                    'xmlns:cmmndi="http://www.omg.org/spec/CMMN/20151109/CMMNDI" xmlns:dc="http://www.omg.org/spec/CMMN/20151109/DC" '
                    'xmlns:di="http://www.omg.org/spec/CMMN/20151109/DI">'
                    f'<case id="Case"><casePlanModel id="CasePlan" name="{names()}">{model}</casePlanModel></case>'
                    f'<cmmndi:CMMNDI>{di}</cmmndi:CMMNDI></definitions>')
        write(out, f"cmmn-fuzz/{index // 500:03}/case-{index:05}.cmmn", document)
    root = Path(__file__).resolve().parent.parent / "samples" / "source"
    for sample in (root / "sample.cmmn", root / "sample.dmn"):
        if not sample.exists():
            continue
        data = sample.read_bytes()
        for index, mutant in enumerate(mutate_text(data, rng) * 5):
            write(out, f"cmmn-fuzz/seed/{sample.name}/mut-{index}{sample.suffix}", mutant)
        for index in range(1, 40):
            write(out, f"cmmn-fuzz/seed/{sample.name}/trunc-{index}{sample.suffix}", data[: len(data) * index // 40])
        for index in range(200):
            mutant = bytearray(data)
            for _ in range(rng.randint(1, 6)):
                position = rng.randrange(len(mutant))
                mutant[position] = rng.choice([0x00, 0xFF, ord("<"), ord(">"), ord('"'), ord("-"), ord("9"), ord("e"), rng.randrange(256)])
            write(out, f"cmmn-fuzz/seed/{sample.name}/flip-{index}{sample.suffix}", bytes(mutant))

def generic(out: Path, rng: random.Random) -> None:
    png_bytes = png(4, 4)
    zip_garbage = zip_bytes([("x.txt", "hello")])
    for ext in sorted(set(EXTENSIONS)):
        write(out, f"generic/{ext}/empty.{ext}", b"")
        write(out, f"generic/{ext}/one-byte.{ext}", b"\x00")
        write(out, f"generic/{ext}/random.{ext}", bytes(rng.getrandbits(8) for _ in range(4096)))
        write(out, f"generic/{ext}/png-bytes.{ext}", png_bytes)
        write(out, f"generic/{ext}/zip-bytes.{ext}", zip_garbage)
        write(out, f"generic/{ext}/pdf-header.{ext}", b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n1 0 obj<<>>endobj\n")
        write(out, f"generic/{ext}/cfb-header.{ext}", cfb_with_fat_cycle()[:1024])
        write(out, f"generic/{ext}/xml-root.{ext}", "<?xml version='1.0'?><root/>")
        write(out, f"generic/{ext}/json-root.{ext}", "{}")
        write(out, f"generic/{ext}/text.{ext}", "hello world\n")


def mutate_zip(data: bytes, rng: random.Random) -> list[bytes]:
    """Byte-flip, truncate and grow the XML parts inside a ZIP package."""
    try:
        source = zipfile.ZipFile(io.BytesIO(data))
        entries = [(info.filename, source.read(info.filename)) for info in source.infolist()]
    except Exception:
        return []
    mutants = []
    for _ in range(6):
        changed = []
        for name, blob in entries:
            if blob and rng.random() < 0.5 and (name.endswith(".xml") or name.endswith(".rels") or rng.random() < 0.2):
                blob = bytearray(blob)
                mode = rng.randrange(4)
                if mode == 0:
                    blob = blob[: rng.randrange(len(blob))]
                elif mode == 1:
                    for _ in range(max(1, len(blob) // 200)):
                        blob[rng.randrange(len(blob))] = rng.getrandbits(8)
                elif mode == 2:
                    # Replace numbers with hostile ones.
                    text = bytes(blob)
                    for token in (b'"0"', b'"1"', b'"2"', b'"100"'):
                        text = text.replace(token, rng.choice([b'"-1"', b'"99999999999999999999"', b'"NaN"', b'"1e309"', b'"-2147483648"', b'"4294967295"']))
                    blob = bytearray(text)
                else:
                    blob = blob.replace(b"/>", b"/>" * rng.randrange(1, 3), rng.randrange(1, 50))
                blob = bytes(blob)
            changed.append((name, blob))
        mutants.append(zip_bytes(changed))
    return mutants


def mutate_text(data: bytes, rng: random.Random) -> list[bytes]:
    out = []
    numbers = [b"-1", b"99999999999999999999", b"NaN", b"1e309", b"-2147483648", b"4294967295", b"0", b"1e-320", b"inf"]
    for _ in range(4):
        blob = bytearray(data)
        for _ in range(max(1, len(blob) // 300)):
            blob[rng.randrange(len(blob))] = rng.getrandbits(8)
        out.append(bytes(blob))
    # Numeric substitution.
    import re
    for _ in range(3):
        text = re.sub(rb"(?<![#\w])\d+(\.\d+)?", lambda m: rng.choice(numbers) if rng.random() < 0.15 else m.group(0), data)
        out.append(text)
    # Line duplication/shuffling.
    lines = data.split(b"\n")
    if len(lines) > 3:
        for _ in range(2):
            copy = lines[:]
            i, j = rng.randrange(len(copy)), rng.randrange(len(copy))
            copy[i], copy[j] = copy[j], copy[i]
            copy.insert(rng.randrange(len(copy)), copy[rng.randrange(len(copy))])
            out.append(b"\n".join(copy))
    return out


def seeds(out: Path, dirs: list[Path], rng: random.Random) -> None:
    for directory in dirs:
        for path in sorted(directory.rglob("*")):
            if not path.is_file() or path.stat().st_size > 4 * 1024 * 1024:
                continue
            data = path.read_bytes()
            if not data:
                continue
            suffix = "".join(path.suffixes[-2:]) if path.name.endswith((".chart.json", ".csl.json")) else path.suffix
            stem = f"{path.parent.name}-{path.stem}"[:60]
            base = f"seed/{stem}"
            for fraction in (0.1, 0.5, 0.9, 0.99):
                write(out, f"{base}/trunc-{int(fraction * 100)}{suffix}", data[: max(1, int(len(data) * fraction))])
            is_zip = data[:2] == b"PK"
            mutants = mutate_zip(data, rng) if is_zip else []
            mutants += mutate_text(data, rng)
            for index, mutant in enumerate(mutants):
                write(out, f"{base}/mut-{index}{suffix}", mutant)


# ---------------------------------------------------------------------------
# runner


def classify(code: int | None, stderr: str, outdir: Path, timed_out: bool, oom: bool) -> str:
    if timed_out:
        return "hang"
    if oom:
        return "oom"
    if "panicked at" in stderr or code == 101:
        return "panic"
    if code is not None and code < 0:
        return f"signal{-code}"
    if code == 0:
        svgs = list(outdir.glob("*.svg")) + list(outdir.glob("*.svgz"))
        if not svgs:
            return "ok-no-svg"
        manifest = outdir / "manifest.json"
        try:
            text = manifest.read_text()
            if '"warnings": []' not in text and "warning" in text:
                return "warning"
        except OSError:
            pass
        return "ok"
    return "error"


def rss_kib(pid: int) -> int:
    try:
        result = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True, timeout=5)
        return int(result.stdout.strip() or 0)
    except Exception:
        return 0


def run_one(binary: Path, path: Path, work: Path, timeout: float, max_rss_mib: int) -> tuple[str, str, float, int, str]:
    outdir = work / (str(abs(hash(str(path)))))
    shutil.rmtree(outdir, ignore_errors=True)
    outdir.mkdir(parents=True)
    start = time.monotonic()
    proc = subprocess.Popen([str(binary), str(path), "--output", str(outdir)], stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, start_new_session=True)
    stderr_chunks: list[bytes] = []
    reader = threading.Thread(target=lambda: stderr_chunks.append(proc.stderr.read()), daemon=True)
    reader.start()
    timed_out = oom = False
    peak = 0
    while True:
        try:
            code = proc.wait(timeout=0.1)
            break
        except subprocess.TimeoutExpired:
            pass
        peak = max(peak, rss_kib(proc.pid))
        if peak > max_rss_mib * 1024:
            oom = True
        if time.monotonic() - start > timeout:
            timed_out = True
        if oom or timed_out:
            os.killpg(proc.pid, signal.SIGKILL)
            code = proc.wait()
            break
    reader.join(timeout=5)
    elapsed = time.monotonic() - start
    stderr = b"".join(stderr_chunks).decode("utf-8", "replace")
    outcome = classify(code, stderr, outdir, timed_out, oom)
    message = " ".join(stderr.strip().splitlines()[-3:])[:300] if stderr else ""
    if CHECK_SVG and outcome in ("ok", "warning"):
        problem = check_pages(outdir)
        if problem:
            outcome, message = problem
    shutil.rmtree(outdir, ignore_errors=True)
    return str(path), outcome, elapsed, peak // 1024, message


CHECK_SVG = False
NUMERIC_ATTRIBUTE = re.compile(
    rb'\s(?:x|y|x1|x2|y1|y2|cx|cy|r|rx|ry|fx|fy|width|height|d|points|transform|viewBox|'
    rb'stroke-width|font-size|opacity|fill-opacity|stroke-opacity|stop-opacity|stroke-dasharray|'
    rb'stroke-dashoffset|offset|stroke-miterlimit|dx|dy|rotate|letter-spacing|textLength|'
    rb'gradientTransform|patternTransform)="([^"]*)"')
NON_FINITE = re.compile(rb"(?i)\b(?:nan|inf|infinity)\b")


def check_pages(outdir: Path) -> tuple[str, str] | None:
    """Flag non-finite numbers in numeric attributes, and pages rsvg-convert rejects."""
    pages = sorted(outdir.glob("*.svg")) + sorted(outdir.glob("*.svgz"))
    for page in pages[:20]:
        data = page.read_bytes()
        if page.suffix == ".svgz":
            import gzip
            data = gzip.decompress(data)
        for match in NUMERIC_ATTRIBUTE.finditer(data):
            if NON_FINITE.search(match.group(1)):
                return "nonfinite", f"{page.name}: {match.group(0)[:160].decode('utf-8', 'replace')}"
        try:
            result = subprocess.run(["rsvg-convert", "-w", "96", "-h", "96", "-o", str(outdir / ".check.png"), "-"],
                                    input=data, capture_output=True, timeout=30)
        except subprocess.TimeoutExpired:
            return "svg-slow", f"{page.name}: rsvg-convert took over 30 s"
        if result.returncode != 0:
            return "svg-rejected", f"{page.name}: {result.stderr.decode('utf-8', 'replace').strip()[:200]}"
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    gen = sub.add_parser("generate")
    gen.add_argument("out", type=Path)
    gen.add_argument("--seeds", type=Path, nargs="*", default=[])
    gen.add_argument("--seed", type=int, default=1)
    gen.add_argument("--only", choices=["targeted", "generic", "seeds", "round4", "drawio-fuzz", "cmmn-fuzz"], nargs="*")
    gen.add_argument("--count", type=int, default=3000, help="drawio-fuzz and cmmn-fuzz cases")
    run = sub.add_parser("run")
    run.add_argument("dir", type=Path)
    run.add_argument("--bin", type=Path, required=True)
    run.add_argument("--timeout", type=float, default=20)
    run.add_argument("--max-rss-mib", type=int, default=2048)
    run.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    run.add_argument("--report", type=Path)
    run.add_argument("--filter", default="")
    run.add_argument("--check-svg", action="store_true",
                     help="also flag non-finite numbers and pages rsvg-convert rejects")
    args = parser.parse_args()

    if args.command == "generate":
        rng = random.Random(args.seed)
        only = set(args.only or ["targeted", "generic", "seeds", "round4"])
        args.out.mkdir(parents=True, exist_ok=True)
        if "targeted" in only:
            targeted(args.out)
        if "generic" in only:
            generic(args.out, rng)
        if "seeds" in only and args.seeds:
            seeds(args.out, args.seeds, rng)
        if "round4" in only:
            round4(args.out)
        if "drawio-fuzz" in only:
            drawio_fuzz(args.out, args.count, rng)
        if "cmmn-fuzz" in only:
            cmmn_fuzz(args.out, args.count, rng)
        print(sum(1 for p in args.out.rglob("*") if p.is_file()), "inputs in", args.out)
        return 0

    global CHECK_SVG
    CHECK_SVG = args.check_svg
    inputs = sorted(p for p in args.dir.rglob("*") if p.is_file() and args.filter in str(p))
    work = Path(os.environ.get("TMPDIR", "/tmp")) / f"docsvg-malformed-{os.getpid()}"
    work.mkdir(parents=True, exist_ok=True)
    counts: dict[str, int] = {}
    report = open(args.report, "w") if args.report else None
    bad = []
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        for path, outcome, elapsed, peak, message in pool.map(
                lambda p: run_one(args.bin.resolve(), p, work, args.timeout, args.max_rss_mib), inputs):
            counts[outcome] = counts.get(outcome, 0) + 1
            line = f"{path}\t{outcome}\t{elapsed:.2f}\t{peak}\t{message}"
            if report:
                report.write(line + "\n")
                report.flush()
            if outcome in ("panic", "hang", "oom", "ok-no-svg", "nonfinite", "svg-rejected", "svg-slow") \
                    or outcome.startswith("signal") or elapsed > 5 or peak > 1024:
                bad.append(line)
                print(line, flush=True)
    shutil.rmtree(work, ignore_errors=True)
    print(json.dumps(counts, sort_keys=True))
    return 1 if any(o in counts for o in ("panic", "hang", "oom", "nonfinite", "svg-rejected", "svg-slow")) else 0


if __name__ == "__main__":
    sys.exit(main())
