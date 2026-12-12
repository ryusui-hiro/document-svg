#!/usr/bin/env python3
"""Write the source documents `docsvg web` is tested with (tests/fixtures/web/).

Both are generated with the standard library, stored without compression and
dated 1980-01-01, so the output is byte-for-byte reproducible, which
`tests/test_web_fixture_generation.py` checks against the provenance file.

product-launch.pptx  one 16:9 slide introducing a product and its launch
                     event: a logo drawn as a group of shapes whose child
                     coordinates are half its size, a title and subtitle, a
                     cropped product photo with alternative text, a feature
                     list with numbers and a run linked to a spec sheet, a
                     "Pre-order now" button with no link (its behaviour is
                     unknown), a "Watch the demo" button linked on the shape,
                     a picture linked to an outside file that is never
                     fetched, and an event and contact footer.
event-flyer.pdf      one A5 page: a title, two paragraphs, a filled panel
                     and a URI link annotation over "Register online".

    python3 scripts/generate-web-fixtures.py          # rewrite the fixtures
    python3 scripts/generate-web-fixtures.py --check  # fail if they differ
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import struct
import sys
import zipfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FOLDER = ROOT / "tests/fixtures/web"
PPTX = FOLDER / "product-launch.pptx"
PDF = FOLDER / "event-flyer.pdf"
MANIFEST = FOLDER / "provenance.json"

A = "http://schemas.openxmlformats.org/drawingml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG_REL = "http://schemas.openxmlformats.org/package/2006/relationships"
XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PT = 12700  # EMU per point


def emu(points: float) -> int:
    return round(points * PT)


def png(width: int, height: int, pixel) -> bytes:
    """An RGB PNG whose IDAT is stored, not compressed, so it never depends on zlib's version."""
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw.extend(pixel(x, y))
    data = bytes(raw)
    # zlib header for "no compression", then stored deflate blocks of at most 65535 bytes.
    stream = bytearray(b"\x78\x01")
    for start in range(0, len(data), 65535):
        block = data[start:start + 65535]
        final = 1 if start + 65535 >= len(data) else 0
        stream.append(final)
        stream.extend(struct.pack("<HH", len(block), 0xFFFF ^ len(block)))
        stream.extend(block)
    stream.extend(struct.pack(">I", zlib.adler32(data)))

    def chunk(kind: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", bytes(stream)) + chunk(b"IEND", b"")


def lamp_pixel(x: int, y: int) -> tuple[int, int, int]:
    """A desk, a wall and a lamp shade, enough to tell the crop from the picture."""
    if y >= 24:
        return (150, 105, 60)  # desk
    if 18 <= x <= 29 and 6 <= y <= 12:
        return (242, 183, 5)  # shade
    if 23 <= x <= 24 and 12 < y < 24:
        return (60, 60, 60)  # stem
    return (230, 236, 245)  # wall


def run(text: str, size: int, color: str, bold: bool = False, link: str | None = None) -> str:
    bold_attr = ' b="1"' if bold else ""
    link_xml = f'<a:hlinkClick r:id="{link}"/>' if link else ""
    return (
        f'<a:r><a:rPr lang="en-US" sz="{size}"{bold_attr} dirty="0">'
        f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:latin typeface="Arial"/>{link_xml}</a:rPr>'
        f"<a:t>{text}</a:t></a:r>"
    )


def paragraph(*runs: str, align: str = "l") -> str:
    return f'<a:p><a:pPr algn="{align}"/>{"".join(runs)}</a:p>'


def text_box(shape_id: int, name: str, box, paragraphs, *, geometry="rect", fill=None, link=None,
             anchor="t") -> str:
    x, y, w, h = box
    fill_xml = f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>' if fill else "<a:noFill/>"
    link_xml = f'<a:hlinkClick r:id="{link}"/>' if link else ""
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{shape_id}" name="{name}">{link_xml}</p:cNvPr>'
        '<p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
        f'<p:spPr><a:xfrm><a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(w)}" cy="{emu(h)}"/></a:xfrm>'
        f'<a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom>{fill_xml}</p:spPr>'
        f'<p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"/><a:lstStyle/>'
        f'{"".join(paragraphs)}</p:txBody></p:sp>'
    )


def plain_shape(shape_id: int, name: str, box, geometry: str, fill: str) -> str:
    x, y, w, h = box
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{shape_id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>'
        f'<p:spPr><a:xfrm><a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(w)}" cy="{emu(h)}"/></a:xfrm>'
        f'<a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom>'
        f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>'
    )


def picture(shape_id: int, name: str, description: str, box, blip: str, crop: str = "") -> str:
    x, y, w, h = box
    return (
        f'<p:pic><p:nvPicPr><p:cNvPr id="{shape_id}" name="{name}" descr="{description}"/>'
        '<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        f'<p:blipFill>{blip}{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f'<p:spPr><a:xfrm><a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(w)}" cy="{emu(h)}"/></a:xfrm>'
        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
    )


def slide() -> str:
    navy, ink, muted, orange = "1F3A5F", "1A202C", "4A5568", "E85D04"
    # The logo's children are laid out at half size and the group scales them up.
    logo = (
        '<p:grpSp><p:nvGrpSpPr><p:cNvPr id="2" name="Aurora logo"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        f'<p:grpSpPr><a:xfrm><a:off x="{emu(40)}" y="{emu(30)}"/><a:ext cx="{emu(64)}" cy="{emu(64)}"/>'
        f'<a:chOff x="0" y="0"/><a:chExt cx="{emu(32)}" cy="{emu(32)}"/></a:xfrm></p:grpSpPr>'
        + plain_shape(3, "Logo sun", (0, 0, 32, 32), "ellipse", "F2B705")
        + plain_shape(4, "Logo base", (8, 18, 16, 8), "rect", navy)
        + "</p:grpSp>"
    )
    shapes = [
        logo,
        text_box(5, "Title", (124, 30, 780, 50), [paragraph(run("Aurora X1 Smart Lamp", 4000, navy, True))]),
        text_box(6, "Subtitle", (124, 82, 780, 28), [paragraph(run("Light that follows your day", 2000, muted))]),
        picture(7, "Product photo", "Aurora X1 lamp on a wooden desk", (40, 140, 420, 280),
                f'<a:blip r:embed="rId2"/>', '<a:srcRect l="5000" r="5000"/>'),
        text_box(8, "Features heading", (500, 140, 420, 34), [paragraph(run("Key features", 2400, ink, True))]),
        text_box(9, "Features", (500, 182, 420, 150), [
            paragraph(run("Battery life: 36 hours on one charge", 1600, ink)),
            paragraph(run("Weight: 420 g", 1600, ink)),
            paragraph(run("Price: ¥12,800 (tax included)", 1600, ink)),
            paragraph(run("See the ", 1600, ink), run("full spec sheet", 1600, "0563C1", link="rId3"),
                      run(" for dimensions.", 1600, ink)),
        ]),
        text_box(10, "Pre-order button", (500, 350, 180, 44),
                 [paragraph(run("Pre-order now", 1800, "FFFFFF", True), align="ctr")],
                 geometry="roundRect", fill=orange, anchor="ctr"),
        text_box(11, "Demo button", (700, 350, 200, 44),
                 [paragraph(run("Watch the demo", 1800, "FFFFFF", True), align="ctr")],
                 geometry="roundRect", fill=navy, link="rId4", anchor="ctr"),
        picture(12, "Colour options", "Aurora X1 in three colours", (40, 436, 160, 80), '<a:blip r:link="rId5"/>'),
        text_box(13, "Footer", (220, 440, 700, 60), [
            paragraph(run("Launch event: 14 March 2026, 18:00, Hall B", 1400, ink)),
            paragraph(run("Contact: sales@example.com", 1400, muted)),
        ]),
    ]
    return (
        XML_HEAD
        + f'<p:sld xmlns:a="{A}" xmlns:p="{P}" xmlns:r="{R}"><p:cSld>'
        '<p:bg><p:bgPr><a:solidFill><a:srgbClr val="F7F9FC"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>'
        '<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
        + "".join(shapes)
        + "</p:spTree></p:cSld></p:sld>"
    )


def relationships(entries) -> str:
    external_mode = ' TargetMode="External"'
    body = "".join(
        f'<Relationship Id="{rid}" Type="{kind}" Target="{target}"{external_mode if external else ""}/>'
        for rid, kind, target, external in entries
    )
    return XML_HEAD + f'<Relationships xmlns="{PKG_REL}">{body}</Relationships>'


def build_pptx() -> bytes:
    content_types = (
        XML_HEAD
        + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        '<Override PartName="/ppt/presentation.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>'
        '<Override PartName="/ppt/slides/slide1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>'
        "</Types>"
    )
    presentation = (
        XML_HEAD
        + f'<p:presentation xmlns:a="{A}" xmlns:p="{P}" xmlns:r="{R}">'
        '<p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>'
        f'<p:sldSz cx="{emu(960)}" cy="{emu(540)}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>'
    )
    parts = [
        ("[Content_Types].xml", content_types),
        ("_rels/.rels", relationships([("rId1", f"{REL}/officeDocument", "ppt/presentation.xml", False)])),
        ("ppt/presentation.xml", presentation),
        ("ppt/_rels/presentation.xml.rels", relationships([("rId1", f"{REL}/slide", "slides/slide1.xml", False)])),
        ("ppt/slides/slide1.xml", slide()),
        ("ppt/slides/_rels/slide1.xml.rels", relationships([
            ("rId2", f"{REL}/image", "../media/image1.png", False),
            ("rId3", f"{REL}/hyperlink", "https://example.com/aurora-x1/specs", True),
            ("rId4", f"{REL}/hyperlink", "https://example.com/aurora-x1/demo", True),
            ("rId5", f"{REL}/image", "https://example.com/aurora-x1/colours.png", True),
        ])),
        ("ppt/media/image1.png", png(48, 32, lamp_pixel)),
    ]
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
        for name, data in parts:
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            archive.writestr(info, data.encode("utf-8") if isinstance(data, str) else data)
    return buffer.getvalue()


def pdf_text(x: float, y: float, size: float, text: str, font: str = "F1") -> str:
    escaped = text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
    return f"BT /{font} {size:g} Tf 1 0 0 1 {x:g} {y:g} Tm ({escaped}) Tj ET\n"


def build_pdf() -> bytes:
    """An A5 event flyer (420 x 595 pt) with one URI link annotation."""
    content = (
        "0.95 0.96 0.98 rg 0 0 420 595 re f\n"
        "0.12 0.23 0.37 rg\n"
        + pdf_text(36, 530, 26, "Spring Maker Fair", "F2")
        + "0.1 0.1 0.1 rg\n"
        + pdf_text(36, 500, 13, "Saturday 18 April 2026, 10:00 to 17:00")
        + pdf_text(36, 482, 13, "City Hall, 2-1 Harbor Street")
        + "0.91 0.36 0.02 rg 36 380 348 80 re f\n"
        "1 1 1 rg\n"
        + pdf_text(52, 430, 16, "Free entry for 120 visitors", "F2")
        + pdf_text(52, 404, 12, "Workshops start every hour.")
        + "0.02 0.39 0.76 rg\n"
        + pdf_text(36, 340, 14, "Register online")
        + "0.1 0.1 0.1 rg\n"
        + pdf_text(36, 310, 11, "Questions: info@example.org")
    ).encode("latin-1")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 595] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> "
        b"/Contents 6 0 R /Annots [7 0 R] >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>",
        b"<< /Length " + str(len(content)).encode() + b" >>\nstream\n" + content + b"endstream",
        b"<< /Type /Annot /Subtype /Link /Rect [34 334 150 356] /Border [0 0 0] "
        b"/A << /S /URI /URI (https://example.org/maker-fair/register) >> >>",
    ]
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out.extend(f"{number} 0 obj\n".encode() + body + b"\nendobj\n")
    xref = len(out)
    out.extend(f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode())
    for offset in offsets:
        out.extend(f"{offset:010d} 00000 n \n".encode())
    out.extend(f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return bytes(out)


def outputs() -> dict[Path, bytes]:
    return {PPTX: build_pptx(), PDF: build_pdf()}


def manifest(files: dict[Path, bytes]) -> str:
    return json.dumps({
        "generator": "scripts/generate-web-fixtures.py",
        "description": "Synthetic product introduction slide and event flyer for docsvg web; no third-party content.",
        "sha256": {str(path.relative_to(ROOT)): hashlib.sha256(data).hexdigest() for path, data in files.items()},
    }, indent=2) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if the fixtures are out of date")
    args = parser.parse_args()
    files = outputs()
    expected = dict(files)
    expected[MANIFEST] = manifest(files).encode()
    if args.check:
        stale = [str(path.relative_to(ROOT)) for path, data in expected.items()
                 if not path.exists() or path.read_bytes() != data]
        if stale:
            print("out of date: " + ", ".join(stale), file=sys.stderr)
            return 1
        return 0
    FOLDER.mkdir(parents=True, exist_ok=True)
    for path, data in expected.items():
        path.write_bytes(data)
    return 0


if __name__ == "__main__":
    sys.exit(main())
