#!/usr/bin/env python3
"""Write malformed and hostile PDFs that docsvg must survive.

    python3 scripts/generate-hostile-pdf-corpus.py out/hostile-pdfs
    python3 scripts/run-hostile-pdf-corpus.py out/hostile-pdfs target/debug/docsvg

Each file must come out as a page with a warning or as a clean error: never
a panic, a hang or unbounded memory use. The cases cover broken and
misleading cross-reference tables, truncated files, bad stream lengths and
object streams, reference cycles and recursion, Flate/LZW bombs, image
dimension bombs, broken embedded fonts, unbalanced or unknown content
operators, incremental updates, linearised files with broken hints and
encrypted files that open with an empty user password.

Every byte is generated here; no third-party or user document is used. The
bombs expand to gigabytes, so the directory holds about 75 MB of
compressed data. The AES cases need the `cryptography` package; the others
need only the standard library.
"""
import hashlib
import struct
import sys
import zlib
from pathlib import Path

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "hostile-pdfs")
OUT.mkdir(parents=True, exist_ok=True)

CONTENT = b"BT /F1 24 Tf 40 240 Td (Hello) Tj ET 0 0 1 rg 40 40 200 100 re f"


def stream(dict_body, data, length=None):
    length = len(data) if length is None else length
    return b"<< " + dict_body + b" /Length " + str(length).encode() + b" >>\nstream\n" + data + b"\nendstream"


def base_objects(content=CONTENT, page_extra=b"", resources=b"<< /Font << /F1 5 0 R >> >>", pages=None):
    return {
        1: b"<< /Type /Catalog /Pages 2 0 R >>",
        2: pages or b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources " + resources + b" " + page_extra + b" >>",
        4: stream(b"", content),
        5: b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    }


def build(objects, trailer_extra=b"", header=b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n", xref=True, root=1, shift=0, startxref=None, eof=True):
    out = bytearray(header)
    offsets = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += str(number).encode() + b" 0 obj\n" + objects[number] + b"\nendobj\n"
    size = max(objects) + 1
    xref_at = len(out)
    if xref:
        out += b"xref\n0 " + str(size).encode() + b"\n0000000000 65535 f \n"
        for number in range(1, size):
            if number in offsets:
                out += b"%010d 00000 n \n" % (offsets[number] + shift)
            else:
                out += b"0000000000 65535 f \n"
        out += b"trailer\n<< /Size " + str(size).encode() + b" /Root " + str(root).encode() + b" 0 R " + trailer_extra + b" >>\n"
    out += b"startxref\n" + str(xref_at if startxref is None else startxref).encode() + b"\n"
    if eof:
        out += b"%%EOF\n"
    return bytes(out), offsets


CASES = {}


def case(name, data):
    CASES[name] = data
    (OUT / f"{name}.pdf").write_bytes(data)


valid, offsets = build(base_objects())
case("00-valid", valid)

# --- cross-reference table -------------------------------------------------
case("xref-offsets-shifted", build(base_objects(), shift=7)[0])
case("xref-offsets-zero", valid.replace(b"%010d 00000 n" % offsets[3], b"0000000000 00000 n"))
case("xref-startxref-past-eof", build(base_objects(), startxref=10**9)[0])
case("xref-startxref-negative", build(base_objects(), startxref=-5)[0])
case("xref-missing", build(base_objects(), xref=False, startxref=0)[0])
case("xref-no-startxref", valid[: valid.rindex(b"startxref")])
case("xref-garbage", valid[: valid.index(b"xref\n0")] + b"xref\n0 6\nTHIS IS NOT AN XREF TABLE\ntrailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n" + str(valid.index(b"xref\n0")).encode() + b"\n%%EOF\n")
case("xref-size-huge", valid.replace(b"/Size 6", b"/Size 2147483647"))
case("xref-subsection-huge", valid.replace(b"xref\n0 6\n", b"xref\n0 4000000000\n"))
xref_at = valid.index(b"xref\n0")
case("xref-prev-self", valid.replace(b"/Root 1 0 R", b"/Root 1 0 R /Prev " + str(xref_at).encode()))
case("xref-prev-past-eof", valid.replace(b"/Root 1 0 R", b"/Root 1 0 R /Prev 999999999"))
case("xref-no-root", valid.replace(b"/Root 1 0 R", b""))
case("xref-root-not-dict", valid.replace(b"/Root 1 0 R", b"/Root 4 0 R"))

# xref stream with wrong /W
def xref_stream_pdf(w=b"[1 4 2]", index=None, extra=b"", entries=None):
    objs = base_objects()
    out = bytearray(b"%PDF-1.7\n")
    offs = {}
    for n in sorted(objs):
        offs[n] = len(out)
        out += str(n).encode() + b" 0 obj\n" + objs[n] + b"\nendobj\n"
    xref_at = len(out)
    rows = b"\x00\x00\x00\x00\x00\xff\xff"
    for n in range(1, 6):
        rows += b"\x01" + struct.pack(">I", offs[n]) + b"\x00\x00"
    rows += b"\x01" + struct.pack(">I", xref_at) + b"\x00\x00"
    if entries is not None:
        rows = entries
    data = zlib.compress(rows)
    body = b"<< /Type /XRef /Size 7 /Root 1 0 R /W " + w + (b" /Index " + index if index else b"") + b" /Filter /FlateDecode " + extra + b" /Length " + str(len(data)).encode() + b" >>\nstream\n" + data + b"\nendstream"
    out += b"6 0 obj\n" + body + b"\nendobj\nstartxref\n" + str(xref_at).encode() + b"\n%%EOF\n"
    return bytes(out)

case("xrefstm-valid", xref_stream_pdf())
case("xrefstm-w-huge", xref_stream_pdf(w=b"[1 4000000000 2]"))
case("xrefstm-w-negative", xref_stream_pdf(w=b"[1 -4 2]"))
case("xrefstm-w-zero", xref_stream_pdf(w=b"[0 0 0]"))
case("xrefstm-index-huge", xref_stream_pdf(index=b"[0 4000000000]"))
case("xrefstm-bomb", xref_stream_pdf(entries=b"\x01" * 400_000_000))

# --- truncated files ------------------------------------------------------
case("truncated-no-eof", valid[: valid.rindex(b"%%EOF")])
case("truncated-half", valid[: len(valid) // 2])
case("truncated-in-stream", valid[: valid.index(b"stream\n") + 20])
case("truncated-header-only", b"%PDF-1.7\n")
case("empty-file", b"")
case("not-a-pdf", b"hello world, this is not a pdf at all\n" * 10)
case("header-only-garbage", b"%PDF-1.7\n" + bytes(range(256)) * 40)

# --- stream lengths and object streams -----------------------------------
for label, length in [("short", 5), ("long", 100000), ("negative", -10), ("huge", 10**15), ("not-number", "/Foo")]:
    objs = base_objects()
    objs[4] = b"<< /Length " + str(length).encode() + b" >>\nstream\n" + CONTENT + b"\nendstream"
    case(f"stream-length-{label}", build(objs)[0])
objs = base_objects()
objs[4] = b"<< /Length 4 0 R >>\nstream\n" + CONTENT + b"\nendstream"
case("stream-length-self-reference", build(objs)[0])
objs = base_objects()
objs[4] = b"<< /Length 6 0 R >>\nstream\n" + CONTENT + b"\nendstream"
objs[6] = b"7 0 R"
objs[7] = b"6 0 R"
case("stream-length-reference-cycle", build(objs)[0])


def objstm_pdf(n=b"2", first=None, length=None, inner=None, filter_bomb=False):
    objs = base_objects()
    # put page tree objects 2 and 3 inside an object stream (object 6)
    body2 = objs.pop(2)
    body3 = objs.pop(3)
    header = b"2 0 3 " + str(len(body2) + 1).encode() + b" "
    payload = body2 + b" " + body3
    first_value = len(header) if first is None else first
    data = header + payload if inner is None else inner
    if filter_bomb:
        comp = zlib.compressobj(9)
        data = comp.compress(header + payload) + b"".join(comp.compress(b" " * (1 << 20)) for _ in range(600)) + comp.flush()
        objs[6] = b"<< /Type /ObjStm /N " + n + b" /First " + str(first_value).encode() + b" /Filter /FlateDecode /Length " + str(len(data)).encode() + b" >>\nstream\n" + data + b"\nendstream"
    else:
        objs[6] = b"<< /Type /ObjStm /N " + n + b" /First " + str(first_value).encode() + b" /Length " + str(len(data) if length is None else length).encode() + b" >>\nstream\n" + data + b"\nendstream"
    # xref stream pointing to compressed objects
    out = bytearray(b"%PDF-1.7\n")
    offs = {}
    for k in sorted(objs):
        offs[k] = len(out)
        out += str(k).encode() + b" 0 obj\n" + objs[k] + b"\nendobj\n"
    xref_at = len(out)
    rows = b"\x00\x00\x00\x00\x00\xff\xff"
    rows += b"\x01" + struct.pack(">I", offs[1]) + b"\x00\x00"
    rows += b"\x02" + struct.pack(">I", 6) + b"\x00\x00"
    rows += b"\x02" + struct.pack(">I", 6) + b"\x00\x01"
    rows += b"\x01" + struct.pack(">I", offs[4]) + b"\x00\x00"
    rows += b"\x01" + struct.pack(">I", offs[5]) + b"\x00\x00"
    rows += b"\x01" + struct.pack(">I", offs[6]) + b"\x00\x00"
    rows += b"\x01" + struct.pack(">I", xref_at) + b"\x00\x00"
    data = zlib.compress(rows)
    out += b"7 0 obj\n<< /Type /XRef /Size 8 /Root 1 0 R /W [1 4 2] /Filter /FlateDecode /Length " + str(len(data)).encode() + b" >>\nstream\n" + data + b"\nendstream\nendobj\nstartxref\n" + str(xref_at).encode() + b"\n%%EOF\n"
    return bytes(out)

case("objstm-valid", objstm_pdf())
case("objstm-n-huge", objstm_pdf(n=b"2000000000"))
case("objstm-n-negative", objstm_pdf(n=b"-3"))
case("objstm-first-past-end", objstm_pdf(first=100000))
case("objstm-first-negative", objstm_pdf(first=-50))
case("objstm-length-short", objstm_pdf(length=10))
case("objstm-length-long", objstm_pdf(length=100000))
case("objstm-offsets-garbage", objstm_pdf(inner=b"2 999999 3 -7 << /Type /Pages >>"))
case("objstm-bomb", objstm_pdf(filter_bomb=True))

# --- recursion and cycles -----------------------------------------------
case("pages-kids-self", build(base_objects(pages=b"<< /Type /Pages /Kids [3 0 R 2 0 R] /Count 2 >>"))[0])
objs = base_objects(pages=b"<< /Type /Pages /Kids [6 0 R] /Count 1 >>")
objs[6] = b"<< /Type /Pages /Parent 2 0 R /Kids [2 0 R 3 0 R] /Count 1 >>"
case("pages-kids-mutual", build(objs)[0])
objs = base_objects()
objs[3] = b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>"
case("page-parent-self-inherit", build(objs)[0])
objs = base_objects(pages=b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Parent 6 0 R >>")
objs[3] = b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>"
objs[6] = b"<< /Type /Pages /Kids [2 0 R] /Count 1 /Parent 2 0 R >>"
case("page-parent-cycle-inherit", build(objs)[0])
objs = base_objects(pages=b"<< /Type /Pages /Kids [3 0 R] /Count 1000000000 >>")
case("pages-count-huge", build(objs)[0])
objs = base_objects(resources=b"6 0 R")
objs[6] = b"<< /Font << /F1 5 0 R >> /XObject 6 0 R /ExtGState 6 0 R >>"
case("resources-self", build(objs)[0])
objs = base_objects(content=b"/X0 Do", resources=b"<< /XObject << /X0 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /X0 6 0 R >> >>", b"0 1 0 rg 0 0 10 10 re f /X0 Do")
case("xobject-self", build(objs)[0])
objs = base_objects(content=b"/X0 Do", resources=b"<< /XObject << /X0 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /X1 7 0 R >> >>", b"/X1 Do")
objs[7] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /X0 6 0 R >> >>", b"/X0 Do")
case("xobject-mutual", build(objs)[0])
# fan-out: each form draws the next one 4 times, 30 levels (exponential)
objs = base_objects(content=b"/X0 Do", resources=b"<< /XObject << /X0 10 0 R >> >>")
for level in range(30):
    nxt = 10 + level + 1
    if level == 29:
        objs[10 + level] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"0 0 1 1 re f")
    else:
        objs[10 + level] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /X 0 0 R >> >>".replace(b"/X 0 0 R", b"/X %d 0 R" % nxt), b"/X Do /X Do /X Do /X Do")
case("xobject-exponential-fanout", build(objs)[0])
# fan-out whose leaves draw nothing: the node budget never fills
for label, leaf in [("empty", b""), ("no-paint", b"0 0 m 10 10 l n"), ("state-only", b"q 1 0 0 1 1 1 cm 0.5 g Q")]:
    objs = base_objects(content=b"/X0 Do", resources=b"<< /XObject << /X0 10 0 R >> >>")
    for level in range(30):
        nxt = 10 + level + 1
        if level == 29:
            objs[10 + level] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300]", leaf)
        else:
            objs[10 + level] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /XObject << /X %d 0 R >> >>" % nxt, b"/X Do /X Do /X Do /X Do")
    case(f"xobject-exponential-fanout-{label}", build(objs)[0])
# one content stream that repeats a cheap operator many times
case("content-many-noop-ops", build(base_objects(content=b"0 g " * 3_000_000))[0])
# Type3 glyph fan-out: each glyph shows 4 glyphs of the next font
objs = base_objects(content=b"BT /T0 20 Tf 50 50 Td (aaaa) Tj ET", resources=b"<< /Font << /T0 20 0 R >> >>")
for level in range(20):
    fid, pid = 20 + 2 * level, 21 + 2 * level
    inner = b"BT /T 1 Tf (aaaa) Tj ET" if level < 19 else b""
    res = b"/Resources << /Font << /T %d 0 R >> >>" % (fid + 2) if level < 19 else b""
    objs[fid] = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a %d 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] %s >>" % (pid, res)
    objs[pid] = stream(b"", b"1000 0 d0 " + inner)
case("type3-exponential-fanout", build(objs)[0])
objs = base_objects(content=b"/Pattern cs /P0 scn 0 0 300 300 re f", resources=b"<< /Pattern << /P0 6 0 R >> >>")
objs[6] = stream(b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /Pattern << /P0 6 0 R >> >>", b"/Pattern cs /P0 scn 0 0 10 10 re f")
case("pattern-self", build(objs)[0])
objs = base_objects(content=b"/GS0 gs 0 0 300 300 re f", resources=b"<< /ExtGState << /GS0 6 0 R >> >>")
objs[6] = b"<< /SMask << /S /Luminosity /G 7 0 R >> >>"
objs[7] = stream(b"/Type /XObject /Subtype /Form /Group << /S /Transparency >> /BBox [0 0 300 300] /Resources << /ExtGState << /GS0 6 0 R >> >>", b"/GS0 gs 0 0 300 300 re f")
case("smask-self", build(objs)[0])
objs = base_objects(content=b"BT /T3 20 Tf 50 50 Td (a) Tj ET", resources=b"<< /Font << /T3 6 0 R >> >>")
objs[6] = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 7 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << /Font << /T3 6 0 R >> >> >>"
objs[7] = stream(b"", b"1000 0 d0 BT /T3 1 Tf (a) Tj ET 0 0 500 500 re f")
case("type3-glyph-self", build(objs)[0])
objs = base_objects()
objs[6] = b"6 0 R"
objs[3] = objs[3].replace(b"/Contents 4 0 R", b"/Contents 4 0 R /Annots 6 0 R /Rotate 6 0 R /MediaBox 6 0 R")
case("object-is-self-reference", build(objs)[0])
objs = base_objects()
for k in range(6, 6 + 5000):
    objs[k] = b"%d 0 R" % (k + 1)
objs[6 + 5000] = b"90"
objs[3] = objs[3].replace(b"/Contents 4 0 R", b"/Contents 4 0 R /Rotate 6 0 R")
case("reference-chain-long", build(objs)[0])
objs = base_objects()
objs[3] = objs[3].replace(b"/Contents 4 0 R", b"/Contents 4 0 R /Foo " + b"[" * 200000 + b"]" * 200000)
case("nesting-array-deep", build(objs)[0])
objs = base_objects()
objs[3] = objs[3].replace(b"/Contents 4 0 R", b"/Contents 4 0 R /Foo " + b"<< /A " * 100000 + b">> " * 100000)
case("nesting-dict-deep", build(objs)[0])
case("content-nesting-array-deep", build(base_objects(content=b"[" * 200000 + b"]" * 200000 + b" TJ"))[0])
objs = base_objects(content=b"/Span << /A " + b"<< /A " * 100000 + b">> " * 100001 + b"BDC EMC")
case("content-nesting-dict-deep", build(objs)[0])
case("outline-cycle", build({**base_objects(), 1: b"<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R >>", 6: b"<< /Type /Outlines /First 7 0 R /Last 7 0 R >>", 7: b"<< /Title (a) /Parent 6 0 R /Next 7 0 R /First 7 0 R >>"})[0])
case("acroform-field-cycle", build({**base_objects(page_extra=b"/Annots [7 0 R]"), 1: b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] >> >>", 6: b"<< /T (a) /Kids [7 0 R] /Parent 7 0 R /FT /Tx /V (x) >>", 7: b"<< /Type /Annot /Subtype /Widget /Rect [0 0 100 20] /Parent 6 0 R /Kids [6 0 R] /P 3 0 R >>"})[0])

# --- decompression bombs -------------------------------------------------
def flate_bomb(prefix=b"", fill=b"\x00", megabytes=1024):
    comp = zlib.compressobj(9)
    chunk = fill * (1 << 20)
    data = comp.compress(prefix)
    for _ in range(megabytes):
        data += comp.compress(chunk)
    return data + comp.flush()

def lzw_bomb(blocks=400):
    # Codes for a run of zeros: after a clear code, 0 then 258, 259, ... each
    # adds one more zero.  EarlyChange 1 widths.
    def width(code_index):
        return 9 if code_index <= 510 else 10 if code_index <= 1022 else 11 if code_index <= 2046 else 12
    out = bytearray()
    acc = 0
    nbits = 0
    def emit(code, w):
        nonlocal acc, nbits
        acc = (acc << w) | code
        nbits += w
        while nbits >= 8:
            nbits -= 8
            out.append((acc >> nbits) & 0xFF)
        acc &= (1 << nbits) - 1
    for _ in range(blocks):
        emit(256, 9)
        emit(0, 9)
        last = 0
        for code in range(258, 4094):
            emit(code, width(code))
            last = code
        emit(256, 12)
    emit(257, 9)
    if nbits:
        out.append((acc << (8 - nbits)) & 0xFF)
    return bytes(out)

bomb_content = flate_bomb(prefix=CONTENT + b"\n", fill=b" ")
objs = base_objects()
objs[4] = stream(b"/Filter /FlateDecode", bomb_content)
case("bomb-flate-content", build(objs)[0])
objs = base_objects()
objs[4] = stream(b"/Filter /LZWDecode", lzw_bomb())
case("bomb-lzw-content", build(objs)[0])
objs = base_objects()
objs[4] = stream(b"/Filter [/FlateDecode /FlateDecode]", zlib.compress(flate_bomb(fill=b" ", megabytes=4096), 9))
case("bomb-flate-nested", build(objs)[0])
pixel_bomb = flate_bomb(megabytes=1024)
objs = base_objects(content=b"q 200 0 0 200 50 50 cm /Im Do Q", resources=b"<< /XObject << /Im 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Image /Width 16384 /Height 16384 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode", pixel_bomb)
case("bomb-flate-image", build(objs)[0])
objs = base_objects(content=b"q 200 0 0 200 50 50 cm /Im Do Q", resources=b"<< /XObject << /Im 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode", pixel_bomb)
case("bomb-flate-image-small-dims", build(objs)[0])
objs = base_objects()
objs[5] = b"<< /Type /Font /Subtype /TrueType /BaseFont /Bomb /FirstChar 32 /LastChar 126 /Widths [" + b"500 " * 95 + b"] /ToUnicode 6 0 R >>"
objs[6] = stream(b"/Filter /FlateDecode", flate_bomb(fill=b" ", megabytes=2048))
case("bomb-flate-tounicode", build(objs)[0])
objs = base_objects()
objs[5] = b"<< /Type /Font /Subtype /TrueType /BaseFont /Bomb /FirstChar 32 /LastChar 126 /Widths [" + b"500 " * 95 + b"] /FontDescriptor 7 0 R >>"
objs[7] = b"<< /Type /FontDescriptor /FontName /Bomb /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 6 0 R >>"
objs[6] = stream(b"/Filter /FlateDecode", flate_bomb(megabytes=2048))
case("bomb-flate-fontfile", build(objs)[0])
objs = base_objects(content=b"/Indexed1 cs 0 sc 0 0 300 300 re f", resources=b"<< /ColorSpace << /Indexed1 [/Indexed /DeviceRGB 255 6 0 R] >> >>")
objs[6] = stream(b"/Filter /FlateDecode", flate_bomb(megabytes=2048))
case("bomb-flate-indexed-lookup", build(objs)[0])
objs = base_objects(content=b"/Sh sh", resources=b"<< /Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 300 0] /Function 6 0 R >> >> >>")
objs[6] = stream(b"/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [2] /BitsPerSample 8 /Filter /FlateDecode", flate_bomb(megabytes=2048))
case("bomb-flate-sampled-function", build(objs)[0])
objs = base_objects(content=b"/Sh sh", resources=b"<< /Shading << /Sh 6 0 R >> >>")
objs[6] = stream(b"/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 32 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 300 0 300 0 1 0 1 0 1] /Filter /FlateDecode", flate_bomb(megabytes=2048))
case("bomb-flate-mesh-shading", build(objs)[0])
objs = base_objects(content=b"/X0 Do", resources=b"<< /XObject << /X0 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Filter /FlateDecode", flate_bomb(prefix=b"0 0 1 rg 0 0 50 50 re f\n", fill=b" ", megabytes=2048))
case("bomb-flate-form-xobject", build(objs)[0])
objs = base_objects(content=b"BT /F1 24 Tf 40 240 Td (Hi) Tj ET", page_extra=b"/Annots [6 0 R]")
objs[6] = b"<< /Type /Annot /Subtype /Square /Rect [10 10 100 100] /AP << /N 7 0 R >> >>"
objs[7] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 90 90] /Filter /FlateDecode", flate_bomb(fill=b" ", megabytes=2048))
case("bomb-flate-annotation-appearance", build(objs)[0])
# many repeated pages each sharing one moderate-sized content (amplification)
objs = base_objects(pages=b"<< /Type /Pages /Kids [" + b"3 0 R " * 2000 + b"] /Count 2000 >>")
objs[4] = stream(b"/Filter /FlateDecode", zlib.compress(b"0 0 1 1 re f\n" * 400000, 9))
case("bomb-repeated-page-kid", build(objs)[0])

# 2000 distinct pages that all draw one shared stream of a million operators
objs = base_objects()
del objs[3]
objs[2] = b"<< /Type /Pages /Kids [" + b" ".join(b"%d 0 R" % (100 + k) for k in range(2000)) + b"] /Count 2000 >>"
for k in range(2000):
    objs[100 + k] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R >>"
objs[4] = stream(b"/Filter /FlateDecode", zlib.compress(b"0 g " * 1_000_000, 9))
case("bomb-shared-content-2000-pages", build(objs)[0])

# --- image dimensions -----------------------------------------------------
def image_case(name, dims, data=b"\x00" * 300, extra=b""):
    objs = base_objects(content=b"q 200 0 0 200 50 50 cm /Im Do Q", resources=b"<< /XObject << /Im 6 0 R >> >>")
    objs[6] = stream(b"/Type /XObject /Subtype /Image " + dims + b" " + extra, data)
    case(name, build(objs)[0])

image_case("image-huge-dims", b"/Width 2000000000 /Height 2000000000 /ColorSpace /DeviceRGB /BitsPerComponent 8")
image_case("image-negative-dims", b"/Width -100 /Height -100 /ColorSpace /DeviceRGB /BitsPerComponent 8")
image_case("image-zero-dims", b"/Width 0 /Height 0 /ColorSpace /DeviceRGB /BitsPerComponent 8")
image_case("image-real-dims", b"/Width 1e30 /Height 10.5 /ColorSpace /DeviceGray /BitsPerComponent 8")
image_case("image-overflow-product", b"/Width 4294967295 /Height 4294967295 /ColorSpace /DeviceCMYK /BitsPerComponent 16")
image_case("image-bpc-invalid", b"/Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 3")
image_case("image-bpc-huge", b"/Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 4096")
image_case("image-indexed-hival-huge", b"/Width 10 /Height 10 /ColorSpace [/Indexed /DeviceRGB 100000000 <00ff00>] /BitsPerComponent 8")
image_case("image-indexed-hival-negative", b"/Width 10 /Height 10 /ColorSpace [/Indexed /DeviceRGB -5 <00ff00>] /BitsPerComponent 8")
image_case("image-smask-missing", b"/Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 7 0 R")
objs = base_objects(content=b"q 200 0 0 200 50 50 cm /Im Do Q", resources=b"<< /XObject << /Im 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 7 0 R", b"\x80" * 100)
objs[7] = stream(b"/Type /XObject /Subtype /Image /Width 100000 /Height 100000 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode", flate_bomb(megabytes=1024))
case("image-smask-huge", build(objs)[0])
objs = base_objects(content=b"q 200 0 0 200 50 50 cm /Im Do Q", resources=b"<< /XObject << /Im 6 0 R >> >>")
objs[6] = stream(b"/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 6 0 R", b"\x80" * 100)
case("image-smask-self", build(objs)[0])
# JPEG header claiming 65500 x 65500
sof = b"\xff\xd8\xff\xc0\x00\x11\x08\xff\xdc\xff\xdc\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01\xff\xd9"
image_case("image-dct-huge-header", b"/Width 65500 /Height 65500 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", data=sof)
image_case("image-dct-garbage", b"/Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", data=b"\xff\xd8garbage" * 20)
image_case("image-ccitt-huge-columns", b"/Width 2000000 /Height 2000000 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 2000000 /Rows 2000000 >>", data=b"\x00" * 1000)
image_case("image-ccitt-garbage", b"/Width 100 /Height 100 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 100 /Rows 100 >>", data=bytes(range(256)) * 4)
jb2 = b"\x00\x00\x00\x00" + b"\x30" + b"\x00" + b"\x01" + struct.pack(">I", 19) + struct.pack(">IIII", 2000000000, 2000000000, 0, 0) + b"\x00\x00\x00"
image_case("image-jbig2-huge-page", b"/Width 100 /Height 100 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode", data=jb2 + b"\x00" * 64)
image_case("image-jbig2-garbage", b"/Width 100 /Height 100 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode", data=bytes(range(256)) * 4)
image_case("image-jpx-garbage", b"/Width 100 /Height 100 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode", data=b"\x00\x00\x00\x0cjP  \r\n\x87\n" + bytes(range(256)) * 4)
image_case("image-jpx-huge-siz", b"/Width 100 /Height 100 /Filter /JPXDecode", data=b"\xff\x4f\xff\x51\x00\x29\x00\x00" + struct.pack(">IIIIIIII", 0xFFFFFFF0, 0xFFFFFFF0, 0, 0, 0xFFFFFFF0, 0xFFFFFFF0, 0, 0) + b"\x00\x01\x07\x01\x01" + b"\xff\xd9")
objs = base_objects(content=b"q 200 0 0 200 50 50 cm BI /W 100000 /H 100000 /CS /RGB /BPC 8 ID \x00\x00\x00 EI Q")
case("inline-image-huge-dims", build(objs)[0])
objs = base_objects(content=b"q 200 0 0 200 50 50 cm BI /W -4 /H -4 /CS /G /BPC 8 ID \x00 EI Q")
case("inline-image-negative-dims", build(objs)[0])
objs = base_objects(content=b"q 200 0 0 200 50 50 cm BI /W 10 /H 10 /CS /G /BPC 8 ID " + b"\x00" * 30)
case("inline-image-no-ei", build(objs)[0])
objs = base_objects(content=b"q BI /W 10 /H 10 /CS /G /BPC 8 /F /Fl ID " + flate_bomb(megabytes=1024) + b" EI Q")
case("inline-image-flate-bomb", build(objs)[0])

# --- broken fonts --------------------------------------------------------
def font_case(name, subtype, file_key, data, extra=b"", descendant=False):
    content = b"BT /F1 24 Tf 40 240 Td (Hello) Tj ET" if not descendant else b"BT /F1 24 Tf 40 240 Td <00480065006c006c006f> Tj ET"
    objs = base_objects(content=content)
    if descendant:
        objs[5] = b"<< /Type /Font /Subtype /Type0 /BaseFont /Broken /Encoding /Identity-H /DescendantFonts [8 0 R] >>"
        objs[8] = b"<< /Type /Font /Subtype /" + subtype + b" /BaseFont /Broken /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /W [0 [500]] /DW 1000 >>"
    else:
        objs[5] = b"<< /Type /Font /Subtype /" + subtype + b" /BaseFont /Broken /FirstChar 32 /LastChar 126 /Widths [" + b"500 " * 95 + b"] /FontDescriptor 7 0 R >>"
    objs[7] = b"<< /Type /FontDescriptor /FontName /Broken /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /" + file_key + b" 6 0 R >>"
    objs[6] = stream(extra, data)
    case(name, build(objs)[0])

def ttf_header(num_tables, tables):
    out = struct.pack(">IHHHH", 0x00010000, num_tables, 0, 0, 0)
    for tag, offset, length in tables:
        out += tag + struct.pack(">III", 0, offset, length)
    return out

font_case("font-truetype-garbage", b"TrueType", b"FontFile2", bytes(range(256)) * 8)
font_case("font-truetype-tables-past-end", b"TrueType", b"FontFile2", ttf_header(4, [(b"head", 0x7FFFFFF0, 54), (b"loca", 100, 0x7FFFFFFF), (b"glyf", 0, 0xFFFFFFFF), (b"cmap", 12, 10**9)]) + b"\x00" * 64)
font_case("font-truetype-numtables-huge", b"TrueType", b"FontFile2", struct.pack(">IHHHH", 0x00010000, 65535, 0, 0, 0) + b"\x00" * 100)
# maxp with numGlyphs 65535, loca/glyf empty, head indexToLocFormat 1
head = struct.pack(">IIIIHHqqhhhhHHhhh", 0x00010000, 0, 0, 0x5F0F3CF5, 0, 1000, 0, 0, 0, 0, 1000, 1000, 0, 8, 2, 1, 0)
maxp = struct.pack(">IH", 0x00005000, 65535)
cmap = struct.pack(">HHHHI", 0, 1, 3, 1, 12) + struct.pack(">HHH", 4, 65535, 0) + b"\x00" * 8
tables = [(b"cmap", cmap), (b"glyf", b""), (b"head", head), (b"loca", b"\xff" * 16), (b"maxp", maxp)]
offset = 12 + 16 * len(tables)
directory = []
body = b""
for tag, data in tables:
    directory.append((tag, offset + len(body), len(data)))
    body += data + b"\x00" * ((4 - len(data) % 4) % 4)
font_case("font-truetype-inconsistent-tables", b"TrueType", b"FontFile2", ttf_header(len(tables), directory) + body)
font_case("font-cff-garbage", b"Type1", b"FontFile3", bytes(range(256)) * 8, extra=b"/Subtype /Type1C")
font_case("font-cff-index-huge", b"Type1", b"FontFile3", b"\x01\x00\x04\x04" + b"\xff\xff\x04" + b"\xff\xff\xff\xff" * 10, extra=b"/Subtype /Type1C")
# CFF with name index then a top dict pointing CharStrings to a huge INDEX
cff = b"\x01\x00\x04\x01" + b"\x00\x01\x01\x01\x02A" + b"\x00\x01\x01\x01\x06" + b"\x1d\x00\x00\x00\x20\x11" + b"\x00\x00" + b"\xff\xff\x04" + b"\x00\x00\x00\x01" * 3
font_case("font-cff-charstrings-huge", b"Type1", b"FontFile3", cff, extra=b"/Subtype /Type1C")
font_case("font-type1-garbage", b"Type1", b"FontFile", b"%!PS-AdobeFont-1.0: Broken\n/FontName /Broken def\ncurrentfile eexec\n" + bytes(range(256)) * 8, extra=b"/Length1 60 /Length2 2048 /Length3 0")
font_case("font-type1-lengths-huge", b"Type1", b"FontFile", b"%!PS-AdobeFont-1.0: Broken\ncurrentfile eexec\n" + b"\x00" * 64, extra=b"/Length1 4000000000 /Length2 -5 /Length3 0")
font_case("font-cid-truetype-garbage", b"CIDFontType2", b"FontFile2", bytes(range(256)) * 8, descendant=True)
font_case("font-cid-cff-garbage", b"CIDFontType0", b"FontFile3", bytes(range(256)) * 8, extra=b"/Subtype /CIDFontType0C", descendant=True)
font_case("font-opentype-garbage", b"TrueType", b"FontFile3", b"OTTO" + bytes(range(256)) * 8, extra=b"/Subtype /OpenType")
objs = base_objects(content=b"BT /F1 24 Tf 40 240 Td <0001> Tj ET")
objs[5] = b"<< /Type /Font /Subtype /Type0 /BaseFont /Broken /Encoding 6 0 R /DescendantFonts [8 0 R] >>"
objs[6] = stream(b"/Type /CMap /CMapName /Broken /UseCMap 6 0 R", b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> <FFFF> 0 endcidrange endcmap end end")
objs[8] = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Broken /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /W [0 4294967295 500] /W2 [0 4294967295 1000 500 880] >>"
case("font-cmap-usecmap-self", build(objs)[0])
objs = base_objects(content=b"BT /F1 24 Tf 40 240 Td (Hello) Tj ET")
objs[5] = b"<< /Type /Font /Subtype /TrueType /BaseFont /Broken /FirstChar 4294967295 /LastChar -5 /Widths 5 0 R >>"
case("font-widths-nonsense", build(objs)[0])
objs = base_objects(content=b"BT /F1 24 Tf 40 240 Td (Hello) Tj ET")
objs[5] = b"<< /Type /Font /Subtype /TrueType /BaseFont /Broken /ToUnicode 6 0 R >>"
objs[6] = stream(b"", b"1 beginbfrange <0000> <FFFFFFFF> <0041> endbfrange 1 beginbfrange <00> <FF> [" + b"<0041> " * 100000 + b"] endbfrange")
case("font-tounicode-huge-range", build(objs)[0])

# --- content-stream structure -----------------------------------------
case("content-unbalanced-Q-only", build(base_objects(content=b"Q Q Q Q " * 1000 + CONTENT))[0])
case("content-unbalanced-q-deep", build(base_objects(content=b"q " * 200000 + CONTENT))[0])
case("content-bt-without-et", build(base_objects(content=b"BT /F1 24 Tf 40 240 Td (Hello) Tj BT BT (x) Tj 0 0 1 rg 40 40 200 100 re f"))[0])
case("content-et-without-bt", build(base_objects(content=b"ET ET (x) Tj /F1 24 Tf (y) Tj 0 0 1 rg 40 40 200 100 re f"))[0])
case("content-unknown-operators", build(base_objects(content=b"1 2 3 frobnicate /Name zork " + CONTENT + b" (str) wibble"))[0])
case("content-wrong-operand-types", build(base_objects(content=b"(a) (b) (c) (d) (e) (f) cm /X /Y re f [1] w <> J (q) rg 1 2 Tf BT /F1 (x) Tf (y) 3 Td [/a /b] TJ ET " + CONTENT))[0])
case("content-missing-operands", build(base_objects(content=b"cm re m l c v y h f S rg RG k K Tf Td TD Tm Tj TJ ' \" d w J j M i gs sh Do BDC " + CONTENT))[0])
case("content-extreme-numbers", build(base_objects(content=b"1e308 0 0 1e308 0 0 cm 0 0 1 1 re f 1e-308 0 0 1e-308 0 0 cm 0 0 1 1 re f 0 0 0 0 0 0 cm 0 0 1 1 re f " + b"9" * 5000 + b" 0 m 1 1 l S " + CONTENT))[0])
case("content-binary-garbage", build(base_objects(content=bytes(range(256)) * 200))[0])
case("content-huge-path", build(base_objects(content=b"0 0 m " + b"1 1 l " * 2000000 + b"S"))[0])
case("content-huge-string", build(base_objects(content=b"BT /F1 12 Tf 0 0 Td (" + b"A" * 20_000_000 + b") Tj ET"))[0])
case("content-many-text-ops", build(base_objects(content=b"BT /F1 1 Tf " + b"(A) Tj " * 1000000 + b"ET"))[0])
case("content-dash-pathological", build(base_objects(content=b"[0.0001 0.0001] 0 d 1 w 0 0 m 300 300 l S [0 0] 0 d 0 0 m 300 0 l S [-1 -1] 0 d 0 0 m 0 300 l S"))[0])
case("content-unterminated-string", build(base_objects(content=b"BT /F1 12 Tf (never closed " + b"x" * 1000))[0])
case("content-compat-unbalanced", build(base_objects(content=b"BX BX BX " + CONTENT + b" EX EX EX EX EX"))[0])
case("content-marked-unbalanced", build(base_objects(content=b"EMC EMC /P BMC /P BMC " * 1000 + CONTENT))[0])
case("content-clip-without-path", build(base_objects(content=b"W n W* n W n " * 1000 + CONTENT))[0])
case("content-shading-missing", build(base_objects(content=b"/Nope sh /Nope Do /Nope gs /Nope cs /Nope scn " + CONTENT))[0])

# --- incremental updates ----------------------------------------------------
def incremental(base, base_offsets, new_objects, prev=None, extra=b""):
    out = bytearray(base)
    prev_xref = base.rindex(b"\nxref\n") + 1 if prev is None else prev
    offs = {}
    for number in sorted(new_objects):
        offs[number] = len(out)
        out += str(number).encode() + b" 0 obj\n" + new_objects[number] + b"\nendobj\n"
    xref_at = len(out)
    out += b"xref\n"
    for number in sorted(offs):
        out += b"%d 1\n%010d 00000 n \n" % (number, offs[number])
    size = max(max(base_offsets), max(offs)) + 1
    out += b"trailer\n<< /Size %d /Root 1 0 R /Prev %d %s >>\nstartxref\n%d\n%%%%EOF\n" % (size, prev_xref, extra, xref_at)
    return bytes(out)

case("incremental-valid", incremental(valid, offsets, {4: stream(b"", b"1 0 0 rg 40 40 200 100 re f")}))
case("incremental-adds-page", incremental(valid, offsets, {2: b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>", 6: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>"}))
upd = incremental(valid, offsets, {4: stream(b"", b"1 0 0 rg 40 40 200 100 re f")})
second_xref = upd.rindex(b"\nxref\n") + 1
case("incremental-prev-loop", incremental(upd, offsets, {4: stream(b"", b"0 1 0 rg 40 40 200 100 re f")}, prev=second_xref).replace(b"/Prev %d" % (valid.rindex(b"\nxref\n") + 1), b"/Prev %d" % second_xref))
case("incremental-prev-garbage", incremental(valid, offsets, {4: stream(b"", b"1 0 0 rg 40 40 200 100 re f")}, prev=17))
case("incremental-broken-update-xref", incremental(valid, offsets, {4: stream(b"", b"1 0 0 rg 40 40 200 100 re f")}).replace(b"xref\n4 1\n", b"xref\n4 1\nGARBAGE\n"))
case("incremental-deletes-page", valid + b"xref\n3 1\n0000000000 00001 f \ntrailer\n<< /Size 6 /Root 1 0 R /Prev %d >>\nstartxref\n%d\n%%%%EOF\n" % (valid.rindex(b"\nxref\n") + 1, len(valid)))
case("incremental-truncated-update", incremental(valid, offsets, {4: stream(b"", b"1 0 0 rg 40 40 200 100 re f")})[:-40])

# --- linearized with broken hints ------------------------------------------
lin_objs = base_objects()
lin_objs[6] = stream(b"/S 0", b"\xff" * 64)  # hint stream garbage
lin_objs[7] = b"<< /Linearized 1 /L 999999999 /H [ 99999 999999 ] /O 3 /E 1 /N 1 /T 12 >>"
lin, _ = build(lin_objs)
case("linearized-broken-hints", lin)
lin_objs[7] = b"<< /Linearized 1 /L 10 /H [ -1 -1 ] /O 99 /E -1 /N 1000000 /T -1 >>"
case("linearized-nonsense-dictionary", build(lin_objs)[0])
# first-page xref section at the start pointing to wrong place + main xref fine
lin_objs[7] = b"<< /Linearized 1 /L 1 /H [ 0 0 ] /O 3 /E 1 /N 1 /T 0 >>"
lin2, _ = build(lin_objs)
first = b"%PDF-1.7\n7 0 obj\n<< /Linearized 1 /L 1 /H [0 0] /O 3 /E 1 /N 1 /T 0 >>\nendobj\nxref\n7 1\n0000099999 00000 n \ntrailer\n<< /Size 8 /Root 1 0 R /Prev 0 >>\nstartxref\n0\n%%EOF\n"
case("linearized-broken-first-page-xref", first + lin2[len(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"):])

# --- encryption ---------------------------------------------------------------
PAD = bytes.fromhex("28BF4E5E4E758A4164004E56FFFA01082E2E00B6D0683E802F0CA9FE6453697A")


def rc4(key, data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) & 255
        s[i], s[j] = s[j], s[i]
    i = j = 0
    out = bytearray()
    for byte in data:
        i = (i + 1) & 255
        j = (j + s[i]) & 255
        s[i], s[j] = s[j], s[i]
        out.append(byte ^ s[(s[i] + s[j]) & 255])
    return bytes(out)


def encrypted_pdf(revision, key_bits, aes=False, aes256=False, wrong_u=False, user_password=b""):
    file_id = hashlib.md5(b"docsvg-hostile").digest()
    objs = base_objects()
    p = -4
    length = key_bits // 8
    if aes256:
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        file_key = hashlib.sha256(b"filekey").digest()
        salt_v, salt_k = b"\x01" * 8, b"\x02" * 8
        def hash6(pw, salt, udata=b""):
            k = hashlib.sha256(pw + salt + udata).digest()
            r = 0
            while True:
                k1 = (pw + k + udata) * 64
                e = Cipher(algorithms.AES(k[:16]), modes.CBC(k[16:32])).encryptor().update(k1)
                m = sum(e[:16]) % 3
                k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][m](e).digest()
                r += 1
                if r >= 64 and e[-1] <= r - 32:
                    return k[:32]
        u = hash6(user_password, salt_v) + salt_v + salt_k
        ue_key = hash6(user_password, salt_k)
        ue = Cipher(algorithms.AES(ue_key), modes.CBC(b"\x00" * 16)).encryptor().update(file_key)
        o_pw = b"owner"
        o = hash6(o_pw, salt_v, u) + salt_v + salt_k
        oe = Cipher(algorithms.AES(hash6(o_pw, salt_k, u)), modes.CBC(b"\x00" * 16)).encryptor().update(file_key)
        perms_plain = struct.pack("<i", p) + b"\xff\xff\xff\xff" + b"T" + b"adb" + b"\x00" * 4
        perms = Cipher(algorithms.AES(file_key), modes.ECB()).encryptor().update(perms_plain)
        if wrong_u:
            u = b"\x00" * 48
        key_for = lambda num: file_key
        encrypt = b"<< /Filter /Standard /V 5 /R %d /Length 256 /CF << /StdCF << /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> >> /StmF /StdCF /StrF /StdCF /O <%s> /U <%s> /OE <%s> /UE <%s> /Perms <%s> /P %d >>" % (revision, o.hex().encode(), u.hex().encode(), oe.hex().encode(), ue.hex().encode(), perms.hex().encode(), p)
    else:
        o_key = hashlib.md5(PAD).digest()
        if revision >= 3:
            for _ in range(50):
                o_key = hashlib.md5(o_key[:length]).digest()
        o = rc4(o_key[:length], PAD)
        if revision >= 3:
            for i in range(1, 20):
                o = rc4(bytes(b ^ i for b in o_key[:length]), o)
        h = hashlib.md5(PAD[:32] if not user_password else (user_password + PAD)[:32])
        h.update(o)
        h.update(struct.pack("<i", p))
        h.update(file_id)
        key = h.digest()
        if revision >= 3:
            for _ in range(50):
                key = hashlib.md5(key[:length]).digest()
        key = key[:length]
        if revision == 2:
            u = rc4(key, PAD)
        else:
            u = hashlib.md5(PAD + file_id).digest()
            u = rc4(key, u)
            for i in range(1, 20):
                u = rc4(bytes(b ^ i for b in key), u)
            u = u + b"\x00" * 16
        if wrong_u:
            u = b"\x11" * 32
        def key_for(num):
            k = hashlib.md5(key + struct.pack("<I", num)[:3] + b"\x00\x00" + (b"sAlT" if aes else b"")).digest()
            return k[: min(length + 5, 16)]
        if aes:
            encrypt = b"<< /Filter /Standard /V 4 /R 4 /Length 128 /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> /StmF /StdCF /StrF /StdCF /O <%s> /U <%s> /P %d >>" % (o.hex().encode(), u.hex().encode(), p)
        else:
            encrypt = b"<< /Filter /Standard /V %d /R %d /Length %d /O <%s> /U <%s> /P %d >>" % (1 if revision == 2 else 2, revision, key_bits, o.hex().encode(), u.hex().encode(), p)
    def enc(num, data):
        k = key_for(num)
        if aes or aes256:
            from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
            from cryptography.hazmat.primitives import padding
            iv = b"\x07" * 16
            padder = padding.PKCS7(128).padder()
            padded = padder.update(data) + padder.finalize()
            return iv + Cipher(algorithms.AES(k), modes.CBC(iv)).encryptor().update(padded)
        return rc4(k, data)
    objs[4] = stream(b"", enc(4, CONTENT))
    objs[8] = encrypt
    return build(objs, trailer_extra=b"/Encrypt 8 0 R /ID [<%s> <%s>]" % (file_id.hex().encode(), file_id.hex().encode()))[0]

case("encrypted-rc4-40-empty-user", encrypted_pdf(2, 40))
case("encrypted-rc4-128-empty-user", encrypted_pdf(3, 128))
case("encrypted-aes-128-empty-user", encrypted_pdf(4, 128, aes=True))
case("encrypted-aes-256-empty-user", encrypted_pdf(6, 256, aes256=True))
case("encrypted-rc4-128-user-password", encrypted_pdf(3, 128, user_password=b"secret"))
case("encrypted-aes-256-user-password", encrypted_pdf(6, 256, aes256=True, user_password=b"secret"))
case("encrypted-bad-u-entry", encrypted_pdf(3, 128, wrong_u=True))
case("encrypted-unknown-handler", build({**base_objects(), 8: b"<< /Filter /FooSecurity /V 9 /R 99 >>"}, trailer_extra=b"/Encrypt 8 0 R /ID [<00> <00>]")[0])
case("encrypted-dict-missing-entries", build({**base_objects(), 8: b"<< /Filter /Standard /V 2 /R 3 >>"}, trailer_extra=b"/Encrypt 8 0 R")[0])
truncated_enc = encrypted_pdf(3, 128)
case("encrypted-truncated", truncated_enc[: len(truncated_enc) - 120])

print(len(CASES), "cases written to", OUT)
