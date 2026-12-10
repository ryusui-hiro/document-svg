#!/usr/bin/env python3
"""Write a corpus of generated PDFs that exercise the PDF features real
documents use, for comparing docsvg with a reference renderer.

    python3 scripts/generate-pdf-fidelity-corpus.py out/pdf-corpus

Convert each file with docsvg, rasterise the SVG pages (headless Chrome
handles every filter docsvg emits) and compare them with a reference such as
`pdftocairo -png -cropbox -r 108`. The files are deterministic.

Everything is written here, including the embedded TrueType font (block
glyphs drawn by fontTools); no third-party or user document is used.
Requires fontTools and Pillow (with libtiff, for the CCITT/JBIG2 data).
"""
import io
import math
import struct
import sys
import zlib
from pathlib import Path

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "pdf-corpus")
OUT.mkdir(parents=True, exist_ok=True)


class Pdf:
    def __init__(self):
        self.objs = []
    def reserve(self):
        self.objs.append(None); return len(self.objs)
    def add(self, body, num=None):
        if isinstance(body, str): body = body.encode("latin-1")
        if num is None:
            self.objs.append(body); return len(self.objs)
        self.objs[num - 1] = body; return num
    def stream(self, dict_body, data, compress=False, num=None):
        if isinstance(data, str): data = data.encode("latin-1")
        if compress:
            data = zlib.compress(data); dict_body += " /Filter /FlateDecode"
        body = f"<< {dict_body} /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"
        return self.add(body, num)
    def save(self, name, root):
        out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"); offs = []
        for i, b in enumerate(self.objs, 1):
            offs.append(len(out)); out += f"{i} 0 obj\n".encode() + b + b"\nendobj\n"
        x = len(out)
        out += f"xref\n0 {len(offs)+1}\n0000000000 65535 f \n".encode()
        for o in offs: out += f"{o:010d} 00000 n \n".encode()
        out += f"trailer\n<< /Size {len(offs)+1} /Root {root} 0 R >>\nstartxref\n{x}\n%%EOF\n".encode()
        (OUT / name).write_bytes(out)


def doc(name, pages, extra_catalog=""):
    """pages: list of (pdf, content, resources, page_extra). All share one Pdf."""
    pdf = pages[0][0]
    pages_num = pdf.reserve()
    kids = []
    for _, content, resources, extra in pages:
        c = pdf.stream("", content, compress=True)
        kids.append(pdf.add(f"<< /Type /Page /Parent {pages_num} 0 R /Resources << {resources} >> /Contents {c} 0 R {extra} >>"))
    pdf.add(f"<< /Type /Pages /Kids [{' '.join(f'{k} 0 R' for k in kids)}] /Count {len(kids)} /MediaBox [0 0 400 400] >>", pages_num)
    root = pdf.add(f"<< /Type /Catalog /Pages {pages_num} 0 R {extra_catalog} >>")
    pdf.save(name, root)


# ---------------------------------------------------------------- font
def make_font():
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    import hashlib
    latin = "ABCDEFGHIJKLMNOP"
    cjk = "日本語縦書文字"
    names = [".notdef", "space"] + [f"g{c}" for c in latin] + [f"u{ord(c):04X}" for c in cjk]
    cmap = {32: "space"}
    for c in latin: cmap[ord(c)] = f"g{c}"
    for c in cjk: cmap[ord(c)] = f"u{ord(c):04X}"
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(names); fb.setupCharacterMap(cmap)
    glyphs, metrics, vmetrics = {}, {}, {}
    for n in names:
        pen = TTGlyphPen(None)
        wide = n.startswith("u")
        adv = 1000 if wide else 600
        if n not in (".notdef", "space"):
            h = hashlib.sha256(n.encode()).digest()
            cols = 5 if wide else 3
            cw = (adv - 100) // cols; ch = 700 // 5
            for r in range(5):
                for k in range(cols):
                    if (h[r * cols + k] & 1) or (r == 0 and k == 0):  # top-left always on -> orientation marker
                        x0 = 50 + k * cw; y0 = 700 - (r + 1) * ch
                        pen.moveTo((x0, y0)); pen.lineTo((x0, y0 + ch)); pen.lineTo((x0 + cw, y0 + ch)); pen.lineTo((x0 + cw, y0)); pen.closePath()
        elif n == ".notdef":
            pen.moveTo((50, 0)); pen.lineTo((50, 700)); pen.lineTo((550, 700)); pen.lineTo((550, 0)); pen.closePath()
        glyphs[n] = pen.glyph(); metrics[n] = (adv, 50); vmetrics[n] = (1000, 120)
    fb.setupGlyf(glyphs); fb.setupHorizontalMetrics(metrics); fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupVerticalMetrics(vmetrics); fb.setupVerticalHeader(ascent=500, descent=-500)
    fb.setupNameTable({"familyName": "FidelityTest", "styleName": "Regular"})
    fb.setupOS2(); fb.setupPost()
    b = io.BytesIO(); fb.save(b)
    gids = {c: names.index(cmap[ord(c)]) for c in latin + cjk + " "}
    widths = {c: (1000 if ord(c) > 255 else 600) for c in latin + cjk}
    widths[" "] = 600
    return b.getvalue(), gids, widths

FONT, GIDS, WIDTHS = make_font()


def simple_font(pdf):
    ff = pdf.stream(f"/Length1 {len(FONT)}", FONT, compress=True)
    fd = pdf.add(f"<< /Type /FontDescriptor /FontName /AAAAAA+FidelityTest /Flags 32 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /FontFile2 {ff} 0 R >>")
    w = " ".join(str(WIDTHS.get(chr(c), 600)) for c in range(32, 81))
    return pdf.add(f"<< /Type /Font /Subtype /TrueType /BaseFont /AAAAAA+FidelityTest /FirstChar 32 /LastChar 80 /Widths [{w}] /Encoding /WinAnsiEncoding /FontDescriptor {fd} 0 R >>")


def cid_font(pdf, vertical=False):
    ff = pdf.stream(f"/Length1 {len(FONT)}", FONT, compress=True)
    fd = pdf.add(f"<< /Type /FontDescriptor /FontName /BBBBBB+FidelityTest /Flags 4 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /FontFile2 {ff} 0 R >>")
    w = " ".join(f"{GIDS[c]} [{WIDTHS[c]}]" for c in WIDTHS if c != " ")
    vert = " /DW2 [880 -1000]" if vertical else ""
    desc = pdf.add(f"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /BBBBBB+FidelityTest /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {fd} 0 R /CIDToGIDMap /Identity /DW 1000 /W [{w}]{vert} >>")
    bf = "\n".join(f"<{GIDS[c]:04X}> <{ord(c):04X}>" for c in WIDTHS)
    tu = pdf.stream("", f"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def 1 begincodespacerange <0000> <FFFF> endcodespacerange {len(WIDTHS)} beginbfchar\n{bf}\nendbfchar endcmap CMapName currentdict /CMap defineresource pop end end")
    enc = "Identity-V" if vertical else "Identity-H"
    return pdf.add(f"<< /Type /Font /Subtype /Type0 /BaseFont /BBBBBB+FidelityTest /Encoding /{enc} /DescendantFonts [{desc} 0 R] /ToUnicode {tu} 0 R >>")


def cid_hex(text):
    return "<" + "".join(f"{GIDS[c]:04X}" for c in text) + ">"


def label(text, x, y, size=9):
    return f"BT /FL {size} Tf {x} {y} Td ({text}) Tj ET\n"

# ---------------------------------------------------------------- 01 type3
def type3():
    pdf = Pdf()
    sq = pdf.stream("", "500 0 0 0 450 450 d1 0 0 450 450 re f")
    tri = pdf.stream("", "500 0 0 0 450 450 d1 0 0 m 450 0 l 225 450 l h f")
    colored = pdf.stream("", "600 0 d0 1 0 0 rg 0 0 250 250 re f 0 0 1 rg 250 250 250 250 re f")
    ring = pdf.stream("", "500 0 0 0 450 450 d1 0 0 450 450 re 100 100 250 250 re f*")
    font = pdf.add(f"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 500 500] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /sq {sq} 0 R /tri {tri} 0 R /col {colored} 0 R /ring {ring} 0 R >> /Encoding << /Type /Encoding /Differences [65 /sq /tri /col /ring] >> /FirstChar 65 /LastChar 68 /Widths [500 500 600 500] /Resources << >> >>")
    c = "0 0.5 0 rg BT /T3 60 Tf 30 300 Td (ABCD) Tj ET\n"
    c += "0.2 0.2 0.8 rg BT /T3 40 Tf 1 0 0.3 1 30 200 Tm (DCBA) Tj ET\n"
    c += "BT /T3 30 Tf 2 Tr 1 0 0 RG 2 w 30 100 Td (ABD) Tj ET\n"
    # Type3 with non-default FontMatrix and y-flip
    sq2 = pdf.stream("", "10 0 0 0 8 8 d1 0 0 8 4 re f")
    font2 = pdf.add(f"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 -0.1 0 0] /CharProcs << /a {sq2} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [10] /Resources << >> >>")
    c += "0.6 0 0.6 rg BT /T4 40 Tf 250 100 Td (aaa) Tj ET\n"
    doc("01-type3.pdf", [(pdf, c, f"/Font << /T3 {font} 0 R /T4 {font2} 0 R >>", "")])

# ---------------------------------------------------------------- 02 cid
def cid():
    pdf = Pdf()
    h = cid_font(pdf); v = cid_font(pdf, vertical=True)
    c = f"0 0 0 rg BT /H 36 Tf 20 340 Td {cid_hex('日本語縦書文字')} Tj ET\n"
    c += f"BT /H 24 Tf 20 290 Td [{cid_hex('日本')} -500 {cid_hex('語')}] TJ ET\n"
    c += f"0.7 0 0 rg BT /V 36 Tf 300 360 Td {cid_hex('日本語縦書')} Tj ET\n"
    c += f"0 0 0.7 rg BT /V 24 Tf 3 Tc 200 360 Td [{cid_hex('文字')} 500 {cid_hex('日本')}] TJ ET\n"
    c += f"0 0 0 rg BT /H 20 Tf 20 60 Td {cid_hex('ABCDEF')} Tj ET\n"
    doc("02-cid-identity.pdf", [(pdf, c, f"/Font << /H {h} 0 R /V {v} 0 R >>", "")])

# ---------------------------------------------------------------- 03 render modes
def render_modes():
    pdf = Pdf(); f = simple_font(pdf)
    sh = pdf.add("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >>")
    c = "1 0.5 0 rg 0 0 0.6 RG 1.5 w\n"
    for mode in range(8):
        y = 360 - mode * 45
        c += f"BT /F 40 Tf {mode} Tr 20 {y} Td (ABCDEF) Tj ET\n"
    # clip modes: paint the shading after ET so the clip shows through
    c2 = ""
    for mode in (4, 5, 6, 7):
        y = 360 - (mode - 4) * 80
        c2 += f"q 1 0.5 0 rg 0 0 0.6 RG 1 w BT /F 50 Tf {mode} Tr 20 {y} Td (ABCDEF) Tj ET /Sh sh Q\n"
    # invisible OCR text over a "scan"
    img = bytes([200 if (x // 8 + y // 8) % 2 else 240 for y in range(64) for x in range(64)])
    im = pdf.stream("/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8", img, compress=True)
    c3 = "q 300 0 0 300 50 50 cm /Im Do Q 0 0 0 rg BT /F 30 Tf 3 Tr 60 200 Td (HIDDEN) Tj ET\n"  # mode 3: OCR layer
    c3 += "BT /F 30 Tf 0 Tr 0 0 1 rg 60 100 Td (PLAIN) Tj ET\n"
    res = f"/Font << /F {f} 0 R >> /Shading << /Sh {sh} 0 R >> /XObject << /Im {im} 0 R >>"
    doc("03-text-render-modes.pdf", [(pdf, c, res, ""), (pdf, c2, res, ""), (pdf, c3, res, "")])

# ---------------------------------------------------------------- 04 shadings 1-7
def fn_rgb(c0, c1):
    return f"<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>"

def shadings():
    pdf = Pdf(); objs = {}
    # type 1: sampled function 2-in 3-out
    samples = bytes(v for y in range(8) for x in range(8) for v in (x * 36, y * 36, 255 - x * 18 - y * 18))
    sfn = pdf.stream("/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Size [8 8] /BitsPerSample 8", samples)
    objs["S1"] = pdf.add(f"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] /Matrix [110 0 0 110 20 270] /Function {sfn} 0 R >>")
    # type 1: postscript calculator
    calc = pdf.stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]", "{ 2 copy mul 3 1 roll }")
    objs["S1b"] = pdf.add(f"<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] /Matrix [110 0 0 110 145 270] /Function {calc} 0 R >>")
    objs["S2"] = pdf.add(f"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [270 270 380 380] /Function {fn_rgb('1 1 0','0 0.5 1')} /Extend [false false] >>")
    st = f"<< /FunctionType 3 /Domain [0 1] /Functions [{fn_rgb('1 0 0','0 1 0')} {fn_rgb('0 1 0','0 0 1')}] /Bounds [0.5] /Encode [0 1 0 1] >>"
    objs["S3"] = pdf.add(f"<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [75 205 5 75 205 55] /Function {st} /Extend [true true] >>")
    objs["S3b"] = pdf.add(f"<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [160 180 0 210 210 50] /Function {fn_rgb('1 1 1','0.5 0 0.5')} /Extend [true false] >>")
    # type 4 free-form triangle mesh
    def bits_t4(tris):
        d = bytearray()
        for (x, y, r, g, b) in tris:
            d += bytes([0]) + struct.pack(">HH", int(x / 400 * 65535), int(y / 400 * 65535)) + bytes([r, g, b])
        return bytes(d)
    t4 = bits_t4([(270, 140, 255, 0, 0), (380, 140, 0, 255, 0), (325, 250, 0, 0, 255), (380, 250, 255, 255, 0)])
    # 4th vertex with flag 1 continues
    t4 = bytearray(t4); t4[9 * 3] = 1
    objs["S4"] = pdf.stream("/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 400 0 400 0 1 0 1 0 1]", bytes(t4))
    # type 5 lattice 3x3
    d = bytearray()
    for j in range(3):
        for i in range(3):
            x = 20 + i * 55; y = 20 + j * 50 + (10 if i == 1 else 0)
            d += struct.pack(">HH", int(x / 400 * 65535), int(y / 400 * 65535)) + bytes([i * 120, j * 120, 200])
    objs["S5"] = pdf.stream("/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /VerticesPerRow 3 /Decode [0 400 0 400 0 1 0 1 0 1]", bytes(d))
    # type 6 coons patch
    def patch(points, colors, flag=0, tensor=False):
        dd = bytearray([flag])
        for (x, y) in points: dd += struct.pack(">HH", int(x / 400 * 65535), int(y / 400 * 65535))
        for col in colors: dd += bytes(col)
        return bytes(dd)
    ox, oy = 140, 20
    pts = [(0, 0), (0, 40), (0, 80), (0, 110), (40, 130), (80, 90), (110, 110), (100, 70), (120, 30), (110, 0), (70, 20), (30, -10)]
    pts = [(ox + x, oy + y) for x, y in pts]
    objs["S6"] = pdf.stream("/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 400 0 400 0 1 0 1 0 1]", patch(pts, [(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)]))
    ox = 270
    pts7 = [(ox + x - 140 + 140, oy + y) for x, y in [(0, 0), (0, 40), (0, 80), (0, 110), (40, 110), (80, 110), (110, 110), (110, 70), (110, 30), (110, 0), (70, 0), (30, 0)]]
    inner = [(ox + 30, oy + 30), (ox + 30, oy + 80), (ox + 80, oy + 80), (ox + 80, oy + 30)]
    objs["S7"] = pdf.stream("/ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 400 0 400 0 1 0 1 0 1]", patch(pts7 + [inner[0], inner[1], inner[2], inner[3]], [(0, 255, 255), (255, 0, 255), (255, 255, 0), (0, 0, 0)]))
    c = ""
    cells = {"S1": (20, 270), "S1b": (145, 270), "S2": (270, 270), "S3": (20, 145), "S3b": (145, 145)}
    for k, (x, y) in cells.items():
        c += f"q {x} {y} 110 110 re W n /{k} sh Q\n"
    c += "q /S4 sh Q q /S5 sh Q q /S6 sh Q q /S7 sh Q\n"
    # shading as a pattern fill
    pat = pdf.add(f"<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function {fn_rgb('0 0 0','1 1 1')} /Extend [true true] >> /Matrix [110 0 0 110 270 145] >>")
    c += "q /Pattern cs /P0 scn 270 145 110 110 re f Q\n"
    res = "/Shading << " + " ".join(f"/{k} {v} 0 R" for k, v in objs.items()) + f" >> /Pattern << /P0 {pat} 0 R >>"
    doc("04-shadings.pdf", [(pdf, c, res, "")])

# ---------------------------------------------------------------- 05 tiling
def tiling():
    pdf = Pdf()
    p1 = pdf.stream("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>", "1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f")
    p2 = pdf.stream("/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 12 12] /XStep 12 /YStep 12 /Resources << >>", "1.5 w 0 0 m 12 12 l S 4 4 3 3 re f")
    p3 = pdf.stream("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 30 30] /XStep 40 /YStep 30 /Matrix [0.866 0.5 -0.5 0.866 0 0] /Resources << >>", "0 0.6 0 rg 15 15 m 30 15 l 15 30 l h f")
    c = "q /Pattern cs /P1 scn 20 220 160 160 re f Q\n"
    c += "q /Cs1 cs 0.8 0.1 0.5 /P2 scn 220 220 160 160 re f Q\n"
    c += "q /Pattern cs /P3 scn 20 20 160 160 re f Q\n"
    c += "q /Pattern CS /P1 SCN 12 w 240 40 120 120 re S Q\n"
    res = f"/Pattern << /P1 {p1} 0 R /P2 {p2} 0 R /P3 {p3} 0 R >> /ColorSpace << /Cs1 [/Pattern /DeviceRGB] >>"
    doc("05-tiling-patterns.pdf", [(pdf, c, res, "")])

# ---------------------------------------------------------------- 06 smask + blend
BLENDS = ["Normal", "Multiply", "Screen", "Overlay", "Darken", "Lighten", "ColorDodge", "ColorBurn", "HardLight", "SoftLight", "Difference", "Exclusion", "Hue", "Saturation", "Color", "Luminosity"]

def smask_blend():
    pdf = Pdf()
    grad = pdf.add(f"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [20 0 380 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> /Extend [true true] >>")
    lum = pdf.stream(f"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Shading << /G {grad} 0 R >> >>", "/G sh")
    alpha_form = pdf.stream("/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency >>", "0 0 0 rg 200 300 m 260 300 260 380 200 380 c 140 380 140 300 200 300 c f")
    gs = {
        "L": f"<< /SMask << /Type /Mask /S /Luminosity /G {lum} 0 R >> >>",
        "A": f"<< /SMask << /Type /Mask /S /Alpha /G {alpha_form} 0 R >> >>",
        "Lbc": f"<< /SMask << /Type /Mask /S /Luminosity /G {alpha_form} 0 R /BC [1] >> >>",
        "N": "<< /SMask /None /ca 1 /BM /Normal >>",
        "H": "<< /ca 0.5 /CA 0.5 >>",
    }
    for b in BLENDS: gs[b] = f"<< /BM /{b} >>"
    # image with smask
    sm = pdf.stream("/Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace /DeviceGray /BitsPerComponent 8", bytes(int(255 * (1 - math.hypot(x - 16, y - 16) / 16)) if math.hypot(x - 16, y - 16) < 16 else 0 for y in range(32) for x in range(32)), compress=True)
    im = pdf.stream(f"/Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask {sm} 0 R", bytes(v for y in range(32) for x in range(32) for v in (x * 8, 100, y * 8)), compress=True)
    c = "q /L gs 0.9 0.1 0.1 rg 20 300 180 80 re f Q\n"
    c += "q /A gs 0.1 0.3 0.9 rg 120 290 200 100 re f Q\n"
    c += "q /Lbc gs 0 0.6 0 rg 300 290 90 100 re f Q\n"
    c += "q 100 0 0 100 280 170 cm /Im Do Q\n"
    page1 = c
    c = ""
    for i, b in enumerate(BLENDS):
        x = 20 + (i % 4) * 95; y = 300 - (i // 4) * 95
        c += f"0.2 0.6 0.9 rg {x} {y} 60 80 re f 1 0.8 0.2 rg {x+20} {y-10} 60 50 re f\n"
        c += f"q /{b} gs 0.9 0.2 0.4 rg {x+30} {y+20} 50 60 re f Q\n"
    gsres = "/ExtGState << " + " ".join(f"/{k} {pdf.add(v)} 0 R" for k, v in gs.items()) + " >>"
    res = gsres + f" /XObject << /Im {im} 0 R >>"
    doc("06-softmask-blend.pdf", [(pdf, page1, res, ""), (pdf, c, res, "")])

# ---------------------------------------------------------------- 07 groups
def groups():
    pdf = Pdf()
    a = pdf.add("<< /ca 0.6 >>"); m = pdf.add("<< /BM /Multiply /ca 1 >>")
    circles = "".join(f"{r} {g} {b} rg {cx+40} {cy} m {cx+40} {cy+22} {cx+22} {cy+40} {cx} {cy+40} c {cx-22} {cy+40} {cx-40} {cy+22} {cx-40} {cy} c {cx-40} {cy-22} {cx-22} {cy-40} {cx} {cy-40} c {cx+22} {cy-40} {cx+40} {cy-22} {cx+40} {cy} c f\n" for (r, g, b, cx, cy) in [(1, 0, 0, 80, 80), (0, 0.8, 0, 120, 80), (0, 0, 1, 100, 115)])
    def form(group, body, extra_res=""):
        return pdf.stream(f"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency {group} >> /Resources << /ExtGState << /A {a} 0 R /M {m} 0 R >> {extra_res} >>", body)
    k_on = form("/K true", "/A gs " + circles)
    k_off = form("/K false", "/A gs " + circles)
    iso = form("/I true", "/M gs " + circles)
    noniso = form("/I false", "/M gs " + circles)
    bg = "0.9 0.9 0.3 rg 0 0 400 400 re f 0.3 0.3 0.3 rg 0 190 400 20 re f 190 0 20 400 re f\n"
    c = bg + "q /Kon Do Q q 200 0 0 1 0 0 cm 1 0 0 1 0 0 cm Q q 1 0 0 1 200 0 cm /Koff Do Q q 1 0 0 1 0 200 cm /Iso Do Q q 1 0 0 1 200 200 cm /Non Do Q\n"
    res = f"/XObject << /Kon {k_on} 0 R /Koff {k_off} 0 R /Iso {iso} 0 R /Non {noniso} 0 R >>"
    doc("07-transparency-groups.pdf", [(pdf, c, res, "")])

# ---------------------------------------------------------------- 08 annots
def annots():
    pdf = Pdf()
    an = [
        "/Subtype /Square /Rect [20 300 120 380] /C [1 0 0] /IC [1 1 0] /BS << /W 3 >>",
        "/Subtype /Circle /Rect [140 300 240 380] /C [0 0 1] /BS << /W 2 /S /D /D [4 2] >>",
        "/Subtype /Line /Rect [260 300 380 380] /L [265 305 375 375] /C [0 0.5 0] /BS << /W 2 >> /LE [/None /OpenArrow]",
        "/Subtype /Ink /Rect [20 200 120 280] /InkList [[25 205 50 270 75 210 115 275]] /C [0.5 0 0.5] /BS << /W 3 >>",
        "/Subtype /Polygon /Rect [140 200 240 280] /Vertices [145 205 235 205 190 275] /C [0 0 0] /IC [0 1 1]",
        "/Subtype /PolyLine /Rect [260 200 380 280] /Vertices [265 205 300 275 340 205 375 275] /C [1 0.5 0]",
        "/Subtype /Highlight /Rect [20 140 180 170] /QuadPoints [20 170 180 170 20 140 180 140] /C [1 1 0]",
        "/Subtype /Underline /Rect [200 140 380 170] /QuadPoints [200 170 380 170 200 140 380 140] /C [0 0 1]",
        "/Subtype /StrikeOut /Rect [20 100 180 130] /QuadPoints [20 130 180 130 20 100 180 100] /C [1 0 0]",
        "/Subtype /Squiggly /Rect [200 100 380 130] /QuadPoints [200 130 380 130 200 100 380 100] /C [0 0.6 0]",
        "/Subtype /Text /Rect [20 40 44 64] /C [1 0.8 0] /Name /Comment /Contents (note)",
        "/Subtype /FreeText /Rect [80 30 380 80] /Contents (ABCD) /DA (0 0 1 rg /Helv 14 Tf) /C [0.9 0.9 0.9]",
        "/Subtype /Link /Rect [20 380 380 395] /Border [0 0 1] /C [0 0 1] /A << /S /URI /URI (https://example.com) >>",
    ]
    nums = [pdf.add(f"<< /Type /Annot {a} /F 4 >>") for a in an]
    c = "0 0 0 rg 20 155 m 180 155 l S\n" + "".join(f"0.3 g {x} 150 m {x} 160 l S\n" for x in range(25, 180, 15))
    doc("08-annotations-no-ap.pdf", [(pdf, c, "", f"/Annots [{' '.join(f'{n} 0 R' for n in nums)}]")])

# ---------------------------------------------------------------- 09 OCG
def ocg():
    pdf = Pdf()
    on = pdf.add("<< /Type /OCG /Name (On) >>"); off = pdf.add("<< /Type /OCG /Name (Off) >>")
    off2 = pdf.add("<< /Type /OCG /Name (Off2) >>")
    ocmd = pdf.add(f"<< /Type /OCMD /OCGs [{on} 0 R {off} 0 R] /P /AllOn >>")
    ocmd_any = pdf.add(f"<< /Type /OCMD /OCGs [{on} 0 R {off} 0 R] /P /AnyOn >>")
    fx = pdf.stream(f"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /OC {off2} 0 R", "1 0 1 rg 220 220 160 160 re f")
    im = pdf.stream(f"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /OC {off} 0 R", bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]))
    annot = pdf.add(f"<< /Type /Annot /Subtype /Square /Rect [20 20 120 120] /C [1 0 0] /BS << /W 6 >> /OC {off} 0 R /F 4 >>")
    c = "/OC /pOn BDC 0 0.6 0 rg 20 220 160 160 re f EMC\n"
    c += "/OC /pOff BDC 1 0 0 rg 40 240 120 120 re f EMC\n"
    c += "/Fx Do\n"
    c += "/OC /pMd BDC 0 0 1 rg 220 20 160 80 re f EMC\n"
    c += "/OC /pAny BDC 0.5 0.5 0 rg 220 120 160 80 re f EMC\n"
    c += "q 100 0 0 100 150 150 cm /Im Do Q\n"
    res = f"/Properties << /pOn {on} 0 R /pOff {off} 0 R /pMd {ocmd} 0 R /pAny {ocmd_any} 0 R >> /XObject << /Fx {fx} 0 R /Im {im} 0 R >>"
    cat = f"/OCProperties << /OCGs [{on} 0 R {off} 0 R {off2} 0 R] /D << /ON [{on} 0 R] /OFF [{off} 0 R {off2} 0 R] >> >>"
    doc("09-optional-content.pdf", [(pdf, c, res, f"/Annots [{annot} 0 R]")], cat)

# ---------------------------------------------------------------- 10 rotate/crop
def rotate():
    pdf = Pdf(); f = simple_font(pdf)
    def body(w, h, x0=0, y0=0):
        return (f"1 0 0 rg {x0} {y0} {w} {h} re 4 w S 0 0 1 rg {x0+10} {y0+10} 40 20 re f 0 0.6 0 rg {x0+w-50} {y0+h-30} 40 20 re f "
                f"0 g BT /F 24 Tf {x0+20} {y0+h/2} Td (ABC) Tj ET\n")
    res = f"/Font << /F {f} 0 R >>"
    pages = [
        (pdf, body(300, 200), res, "/MediaBox [0 0 300 200] /Rotate 90"),
        (pdf, body(300, 200), res, "/MediaBox [0 0 300 200] /Rotate 180"),
        (pdf, body(300, 200), res, "/MediaBox [0 0 300 200] /Rotate 270"),
        (pdf, body(300, 200, 50, 80), res, "/MediaBox [0 0 400 400] /CropBox [40 70 360 290]"),
        (pdf, body(300, 200, -100, 50), res, "/MediaBox [-110 40 210 260] /Rotate -90"),
        (pdf, body(300, 200, 50, 80), res, "/MediaBox [0 0 400 400] /CropBox [40 70 360 290] /Rotate 90 /UserUnit 1"),
    ]
    doc("10-rotate-crop.pdf", pages)

# ---------------------------------------------------------------- 11 images
def g4_and_bits():
    from PIL import Image, ImageDraw
    im = Image.new("1", (96, 64), 1)
    d = ImageDraw.Draw(im)
    d.rectangle([4, 4, 40, 30], fill=0); d.ellipse([50, 10, 90, 58], fill=0); d.line([0, 63, 95, 0], fill=0, width=3)
    b = io.BytesIO(); im.save(b, "TIFF", compression="group4", strip_size=1 << 20)
    t = Image.open(io.BytesIO(b.getvalue()))
    offs = t.tag_v2[273]; counts = t.tag_v2[279]
    assert len(offs) == 1, offs
    raw = b.getvalue()[offs[0]:offs[0] + counts[0]]
    packed = im.tobytes()  # 1 = white in PIL mode "1"
    return raw, packed, im.size

def jbig2_from_mmr(mmr, w, h):
    def seg(num, typ, data, page=1):
        return struct.pack(">I", num) + bytes([typ, 0, page]) + struct.pack(">I", len(data)) + data
    page_info = struct.pack(">IIIIBH", w, h, 0, 0, 0, 0)
    region = struct.pack(">IIIIB", w, h, 0, 0, 0) + bytes([1]) + mmr
    return seg(0, 48, page_info) + seg(1, 38, region) + seg(2, 49, b"")

def images():
    pdf = Pdf()
    g4, packed, (w, h) = g4_and_bits()
    ccitt = pdf.stream(f"/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns {w} /Rows {h} /BlackIs1 false >>", g4)
    jb = jbig2_from_mmr(g4, w, h)
    jbig2 = pdf.stream(f"/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode", jb)
    jbmask = pdf.stream(f"/Type /XObject /Subtype /Image /Width {w} /Height {h} /ImageMask true /Decode [1 0] /Filter /JBIG2Decode", jb)
    raw_rgb = bytes(v for y in range(8) for x in range(8) for v in (x * 32, y * 32, 128))
    hexd = raw_rgb.hex().upper() + ">"
    flate_hex = zlib.compress(raw_rgb).hex().upper() + ">"
    c = "q 160 0 0 107 20 270 cm /Cc Do Q\n"
    c += "q 160 0 0 107 220 270 cm /Jb Do Q\n"
    c += "q 0.8 0 0 rg 160 0 0 107 220 150 cm /Jm Do Q\n"
    c += f"q 80 0 0 80 20 150 cm BI /W 8 /H 8 /CS /RGB /BPC 8 /F /AHx ID\n{hexd}\nEI Q\n"
    c += f"q 80 0 0 80 110 150 cm BI /W 8 /H 8 /CS /RGB /BPC 8 /F [/AHx /Fl] ID\n{flate_hex}\nEI Q\n"
    c += "q 0 0 1 rg 80 0 0 80 20 40 cm BI /W 8 /H 8 /IM true /D [1 0] ID\n" + "".join(chr(v) for v in [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81]) + "\nEI Q\n"
    c += "q 80 0 0 80 110 40 cm BI /W 8 /H 8 /CS /G /BPC 8 /I true ID\n" + "".join(chr(x * 30) for y in range(8) for x in range(8)) + "\nEI Q\n"
    gray4 = bytes(((x * 2) << 4) | (x * 2 + 1) for y in range(16) for x in range(8))
    c += "q 80 0 0 80 200 40 cm /G4 Do Q\n"
    g4im = pdf.stream("/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 4 /Decode [1 0]", gray4)
    idx = pdf.stream("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace [/Indexed /DeviceRGB 3 <FF000000FF000000FFFFFF00>] /BitsPerComponent 2 /Interpolate true", bytes([0b00011011, 0b11100100, 0b00011011, 0b11100100]))
    c += "q 80 0 0 80 300 40 cm /Ix Do Q\n"
    res = f"/XObject << /Cc {ccitt} 0 R /Jb {jbig2} 0 R /Jm {jbmask} 0 R /G4 {g4im} 0 R /Ix {idx} 0 R >>"
    doc("11-images.pdf", [(pdf, c, res, "")])

# ---------------------------------------------------------------- 12 strokes
def strokes():
    pdf = Pdf()
    c = "0 g\n"
    for i, cap in enumerate([0, 1, 2]):
        c += f"{cap} J 14 w {40+i*0} {360-i*30} m 180 {360-i*30} l S 1 0 0 RG 0.5 w {40} {360-i*30} m 180 {360-i*30} l S 0 G\n"
    for i, join in enumerate([0, 1, 2]):
        x = 220 + i * 60
        c += f"{join} j 0 J 10 w {x} 280 m {x+20} 370 l {x+40} 280 l S\n"
    c += "0 j 10 w 2 M 40 200 m 70 260 l 100 200 l S 10 M 120 200 m 150 260 l 180 200 l S\n"
    dashes = ["[6 3] 0", "[6 3] 4", "[2 2 8 2] 0", "[] 0", "[0 6] 0", "[10] 5"]
    for i, d in enumerate(dashes):
        y = 170 - i * 22
        cap = 1 if d == "[0 6] 0" else 0
        c += f"{cap} J 0 0 0.8 RG 4 w [{d.split(']')[0][1:]}] {d.split(']')[1]} d 40 {y} m 360 {y} l S\n"
    c += "[] 0 d 0 J 0 w 1 0 0 RG 220 200 m 380 260 l S\n"  # hairline
    c += "q 1 0 0 0.3 0 0 cm 0 0.5 0 RG 12 w 220 700 m 380 800 l S Q\n"  # anisotropic stroke
    c += "1 j 6 w 0.5 0 0.5 RG [8 4] 0 d 220 30 m 380 30 l 380 50 l 220 50 l h S\n"
    doc("12-strokes.pdf", [(pdf, c, "", "")])

for f in [type3, cid, render_modes, shadings, tiling, smask_blend, groups, annots, ocg, rotate, images, strokes]:
    try:
        f()
    except Exception:
        import traceback

        traceback.print_exc()
        print("FAILED", f.__name__)
print("wrote", ", ".join(sorted(p.name for p in OUT.glob("*.pdf"))))
