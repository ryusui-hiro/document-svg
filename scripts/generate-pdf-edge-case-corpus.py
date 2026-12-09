#!/usr/bin/env python3
"""Write PDFs that test edge cases PDF viewers handle and docsvg must match.

    python3 scripts/generate-pdf-edge-case-corpus.py out/edge-pdfs

Render each file with docsvg and with a reference renderer such as poppler's
`pdftocairo -png` and compare the pixels. The cases cover damaged structure
(missing `endobj` or `endstream`, wrong `/Length`, truncation, shifted
`startxref`, incremental updates, hybrid and broken cross-reference
streams), encryption that opens with an empty user password (RC4, AES-128,
AES-256 and the Identity crypt filter), embedded fonts without a cmap or
`/ToUnicode`, optional content (`/OFF`, `/BaseState`, OCMD policies and
`/VE`), shadings and patterns (Domain, Extend, zero-length axes, stitching,
tiling steps, text fills), transparency (blend modes, soft masks,
knockout groups and image masks), tagged text, `/Rotate` with a CropBox
(reversed, inherited, larger than the MediaBox), transparency groups and
soft masks inside forms (`/BC`, `/TR`), mesh shadings of types 4 to 7
(with a `/Function`, as patterns, in CMYK) and non-embedded TrueType fonts
(Wingdings, Symbol, Arial with a style suffix). Later cases cover Type3
fonts (`d0`/`d1`, colour, nested resources, widths outside
FirstChar..LastChar), annotation appearances (state dictionaries with and
without `/AS`, visibility flags, empty BBoxes, NoRotate, form fields),
optional content in forms and annotations, `/Rotate` with `/UserUnit`
(including invalid values), damaged cross-reference data (wrong offsets, a
catalog without `/Type`, broken object streams) and encryption with every
empty-password handler, including streams that choose their own `/Crypt`
filter. The round-5 cases add incremental updates (replaced, freed and
added objects, broken `/Prev`, cross-reference streams on classic tables),
CID fonts without `/ToUnicode` (`/W` and `/W2` forms, `/CIDToGIDMap`
streams, embedded CMaps with mixed code lengths and `/UseCMap`), more Type3
cases, blend modes on groups, strokes, text and images, soft masks, more
annotations without appearance streams, unusual page sizes and boxes, and
text state with an embedded TrueType font (missing or short `/Widths`,
rendering modes, spacing, rise, negative sizes and pattern fills), patterns
in forms, annotations, text and strokes, and operators given too many, too
few or wrongly typed operands, and image samples (16-bit, 2- and 4-bit,
`/Decode` arrays, short palettes, truncated data, `/Matte`, colour keys on
Indexed images and other colour spaces), and more annotation properties
without appearance streams (interior colours, line endings, zero-width
borders, opacity, FreeText `/DA` and `/Q`), and path and graphics-state
edge cases (zero-width lines, caps on points, odd dash arrays, empty and
even-odd clips, forms without resources, singular matrices).

Every byte is generated here; no third-party or user document is used. The
fonts are drawn with fontTools and the AES cases need the `cryptography`
package.
"""
import hashlib
import io
import struct
import sys
import zlib
from pathlib import Path

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else "edge-pdfs")
OUT.mkdir(parents=True, exist_ok=True)

DRAW = b"0 0 1 rg 40 40 120 80 re f 1 0 0 rg 200 200 100 100 re f 0 0.6 0 RG 8 w 40 300 m 360 360 l S"


def stream(d, data):
    return b"<< " + d + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"


def build(objs, trailer=b"", root=1, header=b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n", eof=True):
    out = bytearray(header)
    offs = {}
    for n in sorted(objs):
        offs[n] = len(out)
        out += b"%d 0 obj\n" % n + objs[n] + b"\nendobj\n"
    size = max(objs) + 1
    x = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % size
    for n in range(1, size):
        out += (b"%010d 00000 n \n" % offs[n]) if n in offs else b"0000000000 65535 f \n"
    out += b"trailer\n<< /Size %d /Root %d 0 R %s >>\nstartxref\n%d\n" % (size, root, trailer, x)
    if eof:
        out += b"%%EOF\n"
    return bytes(out), offs, x


def page_objs(content=DRAW, resources=b"", page_extra=b"", catalog_extra=b""):
    return {
        1: b"<< /Type /Catalog /Pages 2 0 R " + catalog_extra + b" >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Resources << " + resources + b" >> /Contents 4 0 R " + page_extra + b" >>",
        4: stream(b"", content),
    }


def case(name, data):
    (OUT / f"{name}.pdf").write_bytes(data)


# ---------------------------------------------------------------- damaged
valid, offs, xref_at = build(page_objs())
case("d00-valid", valid)
# a missing endobj after the page
case("d01-missing-endobj", valid.replace(b">>\nendobj\n4 0 obj", b">>\n4 0 obj", 1))
# endstream missing, Length correct
case("d02-missing-endstream", valid.replace(b"\nendstream\nendobj", b"\nendobj", 1))
# an extra endobj and garbage between objects
case("d03-extra-endobj-garbage", valid.replace(b"endobj\n4 0 obj", b"endobj\nendobj\n%garbage here\n)]>> junk\n4 0 obj", 1))
# Length too short / too long / indirect to missing object (xref offsets then fixed up by build)
for label, length in [("short", b"10"), ("long", b"5000"), ("missing-ref", b"99 0 R"), ("zero", b"0")]:
    o = page_objs()
    o[4] = b"<< /Length " + length + b" >>\nstream\n" + DRAW + b"\nendstream"
    case(f"d04-length-{label}", build(o)[0])
# Length is right but data has CRLF before endstream and is followed by stray bytes
o = page_objs()
o[4] = b"<< /Length %d >>\r\nstream\r\n" % len(DRAW) + DRAW + b"\r\nendstream"
case("d05-crlf-stream", build(o)[0])
# stream keyword followed by a lone CR (not allowed; common anyway)
o = page_objs()
o[4] = b"<< /Length %d >>\nstream\r" % len(DRAW) + DRAW + b"\nendstream"
case("d06-stream-lone-cr", build(o)[0])
# truncated: content stream last and cut, no xref
o = page_objs()
data = build(o)[0]
cut = data.index(b"xref\n0")
case("d07-truncated-after-objects", data[:cut])
case("d08-truncated-in-last-stream", data[: data.index(b"endstream") - 20])
# xref first entry starts at 1 instead of 0 (common producer bug)
bad = valid.replace(b"xref\n0 5\n0000000000 65535 f \n", b"xref\n1 4\n")
case("d09-xref-starts-at-1", bad)
# startxref off by a few bytes (points at whitespace before xref)
case("d10-startxref-off-by-2", valid.replace(b"startxref\n%d" % xref_at, b"startxref\n%d" % (xref_at - 2)))
case("d11-startxref-off-by-plus-3", valid.replace(b"startxref\n%d" % xref_at, b"startxref\n%d" % (xref_at + 3)))
# xref entries offset by a constant (prefix junk before %PDF, e.g. mail headers)
case("d12-junk-before-header", b"From: someone\r\nContent-Type: application/pdf\r\n\r\n" + valid)
# incremental update with a /Prev off by a few bytes
upd = bytearray(valid)
new4 = len(upd)
upd += b"4 0 obj\n" + stream(b"", b"1 0.5 0 rg 40 40 320 320 re f") + b"\nendobj\n"
x2 = len(upd)
upd += b"xref\n4 1\n%010d 00000 n \ntrailer\n<< /Size 5 /Root 1 0 R /Prev %d >>\nstartxref\n%d\n%%%%EOF\n" % (new4, xref_at - 3, x2)
case("d13-incremental-prev-off", bytes(upd))
upd2 = bytes(upd).replace(b"/Prev %d" % (xref_at - 3), b"/Prev %d" % xref_at)
case("d14-incremental-valid-orange", upd2)
# incremental update with no xref at all (just appended objects + trailer missing)
case("d15-incremental-appended-without-xref", valid + b"4 0 obj\n" + stream(b"", b"1 0.5 0 rg 40 40 320 320 re f") + b"\nendobj\n")


# hybrid-reference file: classic table + /XRefStm to an xref stream that
# lists objects inside an object stream (the page tree)
def hybrid():
    objs = page_objs()
    body2, body3 = objs.pop(2), objs.pop(3)
    header = b"2 0 3 %d " % (len(body2) + 1)
    objstm_data = header + body2 + b" " + body3
    objs[5] = b"<< /Type /ObjStm /N 2 /First %d /Length %d >>\nstream\n" % (len(header), len(objstm_data)) + objstm_data + b"\nendstream"
    out = bytearray(b"%PDF-1.5\n")
    o = {}
    for n in sorted(objs):
        o[n] = len(out)
        out += b"%d 0 obj\n" % n + objs[n] + b"\nendobj\n"
    xs = len(out)
    rows = b"".join([
        b"\x00" + struct.pack(">I", 0) + b"\xff\xff",
        b"\x01" + struct.pack(">I", o[1]) + b"\x00\x00",
        b"\x02" + struct.pack(">I", 5) + b"\x00\x00",
        b"\x02" + struct.pack(">I", 5) + b"\x00\x01",
        b"\x01" + struct.pack(">I", o[4]) + b"\x00\x00",
        b"\x01" + struct.pack(">I", o[5]) + b"\x00\x00",
        b"\x01" + struct.pack(">I", 0) + b"\x00\x00",
    ])
    xdata = zlib.compress(rows)
    out += b"6 0 obj\n<< /Type /XRef /Size 7 /W [1 4 2] /Filter /FlateDecode /Length %d >>\nstream\n" % len(xdata) + xdata + b"\nendstream\nendobj\n"
    classic = len(out)
    # the classic table lists only the uncompressed objects; 2 and 3 are free here
    out += b"xref\n0 7\n0000000000 65535 f \n%010d 00000 n \n0000000000 65535 f \n0000000000 65535 f \n%010d 00000 n \n%010d 00000 n \n%010d 00000 n \n" % (o[1], o[4], o[5], xs)
    out += b"trailer\n<< /Size 7 /Root 1 0 R /XRefStm %d >>\nstartxref\n%d\n%%%%EOF\n" % (xs, classic)
    return bytes(out)


case("d16-hybrid-xref", hybrid())


# object stream with /Extends chain and objects also defined uncompressed (uncompressed wins via xref)
def objstm_extends():
    objs = page_objs()
    body2, body3 = objs.pop(2), objs.pop(3)
    h1 = b"2 0 "
    d1 = h1 + body2
    h2 = b"3 0 "
    d2 = h2 + body3
    objs[5] = b"<< /Type /ObjStm /N 1 /First %d /Length %d >>\nstream\n" % (len(h1), len(d1)) + d1 + b"\nendstream"
    objs[6] = b"<< /Type /ObjStm /N 1 /First %d /Extends 5 0 R /Length %d >>\nstream\n" % (len(h2), len(d2)) + d2 + b"\nendstream"
    out = bytearray(b"%PDF-1.5\n")
    o = {}
    for n in sorted(objs):
        o[n] = len(out)
        out += b"%d 0 obj\n" % n + objs[n] + b"\nendobj\n"
    xs = len(out)
    rows = b"".join([
        b"\x00" + struct.pack(">I", 0) + b"\xff\xff",
        b"\x01" + struct.pack(">I", o[1]) + b"\x00\x00",
        b"\x02" + struct.pack(">I", 5) + b"\x00\x00",
        b"\x02" + struct.pack(">I", 6) + b"\x00\x00",
        b"\x01" + struct.pack(">I", o[4]) + b"\x00\x00",
        b"\x01" + struct.pack(">I", o[5]) + b"\x00\x00",
        b"\x01" + struct.pack(">I", o[6]) + b"\x00\x00",
        b"\x01" + struct.pack(">I", xs) + b"\x00\x00",
    ])
    xdata = zlib.compress(rows)
    out += b"7 0 obj\n<< /Type /XRef /Size 8 /Root 1 0 R /W [1 4 2] /Filter /FlateDecode /Length %d >>\nstream\n" % len(xdata) + xdata + b"\nendstream\nendobj\nstartxref\n%d\n%%%%EOF\n" % xs
    return bytes(out)


case("d17-objstm-extends", objstm_extends())
# xref stream whose offsets are all wrong: needs reconstruction including the object stream
h = hybrid()
case("d18-xrefstm-broken-with-objstm", h.replace(b"/XRefStm", b"/XRefStmX").replace(b"\n0000000000 65535 f \n0000000000 65535 f \n", b"\n0000000000 65535 f \n0000000000 65535 f \n", 1))
# a broken page tree in an object stream that only the scan can find
o = page_objs()
body2, body3 = o.pop(2), o.pop(3)
header = b"2 0 3 %d " % (len(body2) + 1)
od = header + body2 + b" " + body3
o[5] = b"<< /Type /ObjStm /N 2 /First %d /Length %d >>\nstream\n" % (len(header), len(od)) + od + b"\nendstream"
raw = build(o)[0]
case("d19-objstm-classic-xref-missing-entries", raw)

# ---------------------------------------------------------------- encryption
PAD = bytes.fromhex("28BF4E5E4E758A4164004E56FFFA01082E2E00B6D0683E802F0CA9FE6453697A")


def rc4(key, data):
    s = list(range(256)); j = 0
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) & 255; s[i], s[j] = s[j], s[i]
    i = j = 0; out = bytearray()
    for b in data:
        i = (i + 1) & 255; j = (j + s[i]) & 255; s[i], s[j] = s[j], s[i]
        out.append(b ^ s[(s[i] + s[j]) & 255])
    return bytes(out)


def aes_cbc(key, data):
    from cryptography.hazmat.primitives import padding
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
    iv = hashlib.md5(data + key).digest()
    p = padding.PKCS7(128).padder()
    padded = p.update(data) + p.finalize()
    return iv + Cipher(algorithms.AES(key), modes.CBC(iv)).encryptor().update(padded)


def encrypt_case(name, revision=3, bits=128, aes=False, aes256=False, encrypt_metadata=True, stmf=b"StdCF", strf=b"StdCF", extra_objs=None, content=DRAW, strings_in=None, annots=b""):
    fid = hashlib.md5(name.encode()).digest()
    p = -3904
    length = bits // 8
    objs = page_objs(content=content, page_extra=annots)
    if extra_objs:
        objs.update(extra_objs)
    if aes256:
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        fk = hashlib.sha256(name.encode()).digest()
        vs, ks = b"\x01" * 8, b"\x02" * 8
        def h6(pw, salt, u=b""):
            if revision == 5:
                return hashlib.sha256(pw + salt + u).digest()
            k = hashlib.sha256(pw + salt + u).digest(); r = 0
            while True:
                e = Cipher(algorithms.AES(k[:16]), modes.CBC(k[16:32])).encryptor().update((pw + k + u) * 64)
                k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][sum(e[:16]) % 3](e).digest(); r += 1
                if r >= 64 and e[-1] <= r - 32:
                    return k[:32]
        u = h6(b"", vs) + vs + ks
        ue = Cipher(algorithms.AES(h6(b"", ks)), modes.CBC(b"\x00" * 16)).encryptor().update(fk)
        o_ = h6(b"own", vs, u) + vs + ks
        oe = Cipher(algorithms.AES(h6(b"own", ks, u)), modes.CBC(b"\x00" * 16)).encryptor().update(fk)
        perms = Cipher(algorithms.AES(fk), modes.ECB()).encryptor().update(struct.pack("<i", p) + b"\xff\xff\xff\xff" + (b"T" if encrypt_metadata else b"F") + b"adb" + b"\x00" * 4)
        key_for = lambda n: fk
        enc = b"<< /Filter /Standard /V 5 /R %d /Length 256 /CF << /StdCF << /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> >> /StmF /%s /StrF /%s /O <%s> /U <%s> /OE <%s> /UE <%s> /Perms <%s> /P %d %s >>" % (
            revision, stmf, strf, o_.hex().encode(), u.hex().encode(), oe.hex().encode(), ue.hex().encode(), perms.hex().encode(), p, b"" if encrypt_metadata else b"/EncryptMetadata false")
        use_aes = True
    else:
        ok = hashlib.md5(PAD).digest()
        if revision >= 3:
            for _ in range(50):
                ok = hashlib.md5(ok[:length]).digest()
        o_ = rc4(ok[:length], PAD)
        if revision >= 3:
            for i in range(1, 20):
                o_ = rc4(bytes(b ^ i for b in ok[:length]), o_)
        hh = hashlib.md5(PAD); hh.update(o_); hh.update(struct.pack("<i", p)); hh.update(fid)
        if revision >= 4 and not encrypt_metadata:
            hh.update(b"\xff\xff\xff\xff")
        key = hh.digest()
        if revision >= 3:
            for _ in range(50):
                key = hashlib.md5(key[:length]).digest()
        key = key[:length]
        if revision == 2:
            u = rc4(key, PAD)
        else:
            u = rc4(key, hashlib.md5(PAD + fid).digest())
            for i in range(1, 20):
                u = rc4(bytes(b ^ i for b in key), u)
            u += b"\x00" * 16
        def key_for(n):
            return hashlib.md5(key + struct.pack("<I", n)[:3] + b"\x00\x00" + (b"sAlT" if aes else b"")).digest()[: min(length + 5, 16)]
        use_aes = aes
        if revision >= 4:
            cfm = b"AESV2" if aes else b"V2"
            fl = (b"/StmF /" + stmf if stmf else b"") + (b" /StrF /" + strf if strf else b"")
            enc = b"<< /Filter /Standard /V 4 /R 4 /Length %d /CF << /StdCF << /CFM /%s /AuthEvent /DocOpen /Length %d >> >> %s /O <%s> /U <%s> /P %d %s >>" % (
                bits, cfm, length, cfm and fl, o_.hex().encode(), u.hex().encode(), p, b"" if encrypt_metadata else b"/EncryptMetadata false")
        else:
            enc = b"<< /Filter /Standard /V %d /R %d /Length %d /O <%s> /U <%s> /P %d >>" % (1 if revision == 2 else 2, revision, bits, o_.hex().encode(), u.hex().encode(), p)
    def enc_bytes(n, data):
        k = key_for(n)
        return aes_cbc(k, data) if use_aes else rc4(k, data)
    if stmf not in (b"Identity", None):
        objs[4] = stream(b"", enc_bytes(4, content))
    for n, parts in (strings_in or {}).items():
        out = b""
        for i, part in enumerate(parts):
            if i % 2 == 0:
                out += part
            else:
                data = enc_bytes(n, part) if strf not in (b"Identity", None) else part
                out += b"<" + data.hex().encode() + b">"
        objs[n] = out
    objs[90] = enc
    case(name, build(objs, trailer=b"/Encrypt 90 0 R /ID [<%s> <%s>]" % (fid.hex().encode(), fid.hex().encode()))[0])


FREETEXT = {7: (b"<< /Type /Annot /Subtype /FreeText /Rect [40 140 360 190] /DA ", b"0 0 0 rg /Helv 18 Tf", b" /Contents ", b"Encrypted note", b" >>")}
ANNOT_REF = b"/Annots [7 0 R]"
encrypt_case("e01-rc4-40", revision=2, bits=40, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e02-rc4-128", revision=3, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e03-v4-rc4-cf", revision=4, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e04-aes-128", revision=4, aes=True, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e05-aes-128-no-metadata", revision=4, aes=True, encrypt_metadata=False, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e06-aes-256-r6", revision=6, aes256=True, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e07-aes-256-r5", revision=5, aes256=True, strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e08-aes-128-identity-streams", revision=4, aes=True, stmf=b"Identity", strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e09-aes-256-identity-strings", revision=6, aes256=True, strf=b"Identity", strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e10-attachments-only-both-identity", revision=4, aes=True, stmf=b"Identity", strf=b"Identity", strings_in=FREETEXT, annots=ANNOT_REF)
encrypt_case("e11-v4-no-stmf-strf", revision=4, aes=True, stmf=None, strf=None, strings_in=FREETEXT, annots=ANNOT_REF)

# ---------------------------------------------------------------- fonts
def glyph_box_font(cff=False, cmap_mode="unicode"):
    from fontTools.fontBuilder import FontBuilder
    names = [".notdef", "space", "A", "B", "C", "D", "E"]
    fb = FontBuilder(1000, isTTF=not cff)
    fb.setupGlyphOrder(names)
    if cmap_mode == "unicode":
        fb.setupCharacterMap({32: "space", 65: "A", 66: "B", 67: "C", 68: "D", 69: "E"})
    else:
        fb.setupCharacterMap({})
    shapes = {}
    for i, n in enumerate(names):
        h = hashlib.sha256(n.encode()).digest()
        rects = []
        if n == ".notdef":
            rects = [(50, 0, 550, 700)]
        elif n != "space":
            for r in range(5):
                for k in range(3):
                    if (h[r * 3 + k] & 1) or (r == 0 and k == 0):
                        rects.append((50 + k * 166, 700 - (r + 1) * 140, 50 + (k + 1) * 166, 700 - r * 140))
        shapes[n] = rects
    if cff:
        from fontTools.pens.t2CharStringPen import T2CharStringPen
        charstrings = {}
        for n in names:
            pen = T2CharStringPen(600, None)
            for x0, y0, x1, y1 in shapes[n]:
                pen.moveTo((x0, y0)); pen.lineTo((x0, y1)); pen.lineTo((x1, y1)); pen.lineTo((x1, y0)); pen.closePath()
            charstrings[n] = pen.getCharString()
        fb.setupCFF("BoxCFF", {"FullName": "BoxCFF"}, charstrings, {})
    else:
        from fontTools.pens.ttGlyphPen import TTGlyphPen
        glyphs = {}
        for n in names:
            pen = TTGlyphPen(None)
            for x0, y0, x1, y1 in shapes[n]:
                pen.moveTo((x0, y0)); pen.lineTo((x0, y1)); pen.lineTo((x1, y1)); pen.lineTo((x1, y0)); pen.closePath()
            glyphs[n] = pen.glyph()
        fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({n: (600, 50) for n in names})
    fb.setupHorizontalHeader(ascent=880, descent=-120)
    fb.setupNameTable({"familyName": "Box", "styleName": "Regular"})
    fb.setupOS2(); fb.setupPost()
    tt = fb.font
    if cmap_mode == "symbol30":
        from fontTools.ttLib.tables._c_m_a_p import cmap_format_4
        t = cmap_format_4(4); t.platformID = 3; t.platEncID = 0; t.language = 0
        t.cmap = {0xF020: "space", 0xF041: "A", 0xF042: "B", 0xF043: "C", 0xF044: "D", 0xF045: "E"}
        tt["cmap"].tables = [t]
    elif cmap_mode == "mac10":
        from fontTools.ttLib.tables._c_m_a_p import cmap_format_0
        t = cmap_format_0(0); t.platformID = 1; t.platEncID = 0; t.language = 0
        t.cmap = {32: "space", 65: "A", 66: "B", 67: "C", 68: "D", 69: "E"}
        tt["cmap"].tables = [t]
    elif cmap_mode == "none":
        del tt["cmap"]
    # Fixed timestamps keep the corpus byte-for-byte reproducible.
    tt.recalcTimestamp = False
    tt["head"].created = tt["head"].modified = 0
    b = io.BytesIO(); tt.save(b)
    whole = b.getvalue()
    if cff:
        return whole, tt["CFF "].compile(tt)
    return whole, None


def font_doc(name, font_dict, file_key, file_data, file_extra=b"", text=b"(ABCDE)", flags=32, encoding=b"", extra_objs=None):
    o = page_objs(content=b"BT /F1 48 Tf 40 250 Td " + text + b" Tj ET BT /F1 24 Tf 40 120 Td " + text + b" Tj ET", resources=b"/Font << /F1 5 0 R >>")
    o[5] = font_dict
    o[6] = b"<< /Type /FontDescriptor /FontName /Box /Flags %d /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /%s 7 0 R >>" % (flags, file_key)
    data = zlib.compress(file_data)
    o[7] = b"<< /Filter /FlateDecode " + file_extra + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"
    if extra_objs:
        o.update(extra_objs)
    case(name, build(o)[0])


W = b"/FirstChar 32 /LastChar 69 /Widths [600 " + b"0 " * 32 + b"600 600 600 600 600]"
ttf, _ = glyph_box_font()
font_doc("f01-truetype-plain", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + W + b" /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>", b"FontFile2", ttf)
sym, _ = glyph_box_font(cmap_mode="symbol30")
font_doc("f02-truetype-symbolic-30", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + W + b" /FontDescriptor 6 0 R >>", b"FontFile2", sym, flags=4)
mac, _ = glyph_box_font(cmap_mode="mac10")
font_doc("f03-truetype-mac-cmap", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + W + b" /FontDescriptor 6 0 R >>", b"FontFile2", mac, flags=4)
nocmap, _ = glyph_box_font(cmap_mode="none")
# without a cmap, codes are glyph ids: A=2..E=6
font_doc("f04-truetype-no-cmap", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box /FirstChar 0 /LastChar 6 /Widths [600 600 600 600 600 600 600] /FontDescriptor 6 0 R >>", b"FontFile2", nocmap, flags=4, text=b"<0203040506>")
font_doc("f05-truetype-symbolic-unicode-cmap", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + W + b" /FontDescriptor 6 0 R >>", b"FontFile2", ttf, flags=4)
otf, cff = glyph_box_font(cff=True)
font_doc("f06-cff-type1c", b"<< /Type /Font /Subtype /Type1 /BaseFont /BoxCFF " + W + b" /FontDescriptor 6 0 R >>", b"FontFile3", cff, file_extra=b"/Subtype /Type1C")
font_doc("f07-cff-type1c-differences", b"<< /Type /Font /Subtype /Type1 /BaseFont /BoxCFF /FirstChar 1 /LastChar 5 /Widths [600 600 600 600 600] /Encoding << /Differences [1 /A /B /C /D /E] >> /FontDescriptor 6 0 R >>", b"FontFile3", cff, file_extra=b"/Subtype /Type1C", text=b"<0102030405>")
font_doc("f08-opentype-cff", b"<< /Type /Font /Subtype /Type1 /BaseFont /BoxCFF " + W + b" /FontDescriptor 6 0 R >>", b"FontFile3", otf, file_extra=b"/Subtype /OpenType")
font_doc("f09-opentype-in-truetype-font", b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + W + b" /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>", b"FontFile3", ttf, file_extra=b"/Subtype /OpenType")
# CID CFF Identity-H, no ToUnicode; GIDs used as CIDs via Identity (bare CFF is not CID-keyed: name-keyed CFF in CIDFontType0)
font_doc("f10-cid-cff-no-tounicode", b"<< /Type /Font /Subtype /Type0 /BaseFont /BoxCFF /Encoding /Identity-H /DescendantFonts [8 0 R] >>", b"FontFile3", cff, file_extra=b"/Subtype /CIDFontType0C", text=b"<00020003000400050006>",
         extra_objs={8: b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /BoxCFF /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R /DW 600 >>"})
font_doc("f11-cid-truetype-no-tounicode", b"<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [8 0 R] >>", b"FontFile2", ttf, text=b"<00020003000400050006>",
         extra_objs={8: b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R /DW 600 /CIDToGIDMap /Identity >>"})
# standard 14 font with a Differences encoding using unusual glyph names
o = page_objs(content=b"BT /F1 36 Tf 30 250 Td <0102030405060708> Tj ET", resources=b"/Font << /F1 5 0 R >>")
o[5] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [1 /bullet /quotedblleft /Euro /uni2192 /afii10017 /g123 /fi /H] >> >>"
case("f12-std14-differences-names", build(o)[0])
o = page_objs(content=b"BT /F1 36 Tf 30 250 Td (abc) Tj ET", resources=b"/Font << /F1 5 0 R >>")
o[5] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Symbol >>"
case("f13-std14-symbol", build(o)[0])
o = page_objs(content=b"BT /F1 36 Tf 30 250 Td (abc) Tj ET", resources=b"/Font << /F1 5 0 R >>")
o[5] = b"<< /Type /Font /Subtype /Type1 /BaseFont /ZapfDingbats >>"
case("f14-std14-dingbats", build(o)[0])

# ---------------------------------------------------------------- optional content
def ocg_doc(name, ocprops, content, props=b"", extra=None):
    o = page_objs(content=content, resources=b"/Properties << " + props + b" >> /XObject << /Fm 9 0 R >>", catalog_extra=b"/OCProperties " + ocprops)
    o[5] = b"<< /Type /OCG /Name (A) >>"
    o[6] = b"<< /Type /OCG /Name (B) >>"
    o[9] = stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /OC 5 0 R", b"1 0 1 rg 300 40 60 60 re f")
    if extra:
        o.update(extra)
    case(name, build(o)[0])


VISIBLE = b"0 0 1 rg 40 300 60 60 re f "
ocg_doc("o01-off-array", b"<< /OCGs [5 0 R 6 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /b BDC 0 1 0 rg 200 40 80 80 re f EMC /Fm Do", props=b"/a 5 0 R /b 6 0 R")
ocg_doc("o02-basestate-off-on-array", b"<< /OCGs [5 0 R 6 0 R] /D << /BaseState /OFF /ON [6 0 R] >> >>", VISIBLE + b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /b BDC 0 1 0 rg 200 40 80 80 re f EMC /Fm Do", props=b"/a 5 0 R /b 6 0 R")
ocg_doc("o03-ocmd-anyoff", b"<< /OCGs [5 0 R 6 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /m BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /n BDC 0 1 0 rg 200 40 80 80 re f EMC", props=b"/m << /Type /OCMD /OCGs [5 0 R 6 0 R] /P /AnyOff >> /n << /Type /OCMD /OCGs [5 0 R 6 0 R] /P /AllOff >>")
ocg_doc("o04-ocmd-ve", b"<< /OCGs [5 0 R 6 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /m BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /n BDC 0 1 0 rg 200 40 80 80 re f EMC", props=b"/m << /Type /OCMD /VE [/And 5 0 R 6 0 R] >> /n << /Type /OCMD /VE [/Not 5 0 R] >>")
ocg_doc("o05-nested-hidden-inside-visible", b"<< /OCGs [5 0 R 6 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /b BDC 0 1 0 rg 200 40 80 80 re f /OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC 0 0 0 rg 200 200 50 50 re f EMC", props=b"/a 5 0 R /b 6 0 R")
ocg_doc("o06-hidden-text-and-image", b"<< /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /a BDC BT /Helv 40 Tf 40 200 Td (HIDDEN) Tj ET q 100 0 0 100 200 40 cm BI /W 2 /H 2 /CS /G /BPC 8 ID \x00\x00\x00\x00 EI Q EMC", props=b"/a 5 0 R")
ocg_doc("o07-annotation-oc-hidden", b"<< /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE, props=b"/a 5 0 R", extra={3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Contents 4 0 R /Annots [10 0 R] >>", 10: b"<< /Type /Annot /Subtype /Square /Rect [40 40 200 200] /C [1 0 0] /IC [1 0 0] /OC 5 0 R >>"})
ocg_doc("o08-usage-print-only", b"<< /OCGs [5 0 R] /D << /AS [<< /Event /View /OCGs [5 0 R] /Category [/View] >>] >> >>", VISIBLE + b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC", props=b"/a 5 0 R", extra={5: b"<< /Type /OCG /Name (PrintOnly) /Usage << /View << /ViewState /OFF >> /Print << /PrintState /ON >> >> >>"})
ocg_doc("o09-emc-unbalanced", b"<< /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC EMC 0 1 0 rg 200 40 80 80 re f", props=b"/a 5 0 R")
ocg_doc("o10-oc-direct-dict-in-bdc", b"<< /OCGs [5 0 R] /D << /OFF [5 0 R] >> >>", VISIBLE + b"/OC << /Type /OCMD /OCGs [5 0 R] >> BDC 1 0 0 rg 40 40 100 100 re f EMC", props=b"")

# ---------------------------------------------------------------- shadings and patterns
def shade_doc(name, content, resources, extra=None):
    o = page_objs(content=content, resources=resources)
    if extra:
        o.update(extra)
    case(name, build(o)[0])


F_RG = b"<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>"
shade_doc("s01-axial-extend", b"q 0 0 400 400 re W n /S sh Q", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [150 0 250 0] /Function " + F_RG + b" /Extend [true true] >> >>")
shade_doc("s02-axial-no-extend", b"q 0 0 400 400 re W n /S sh Q", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [150 0 250 0] /Function " + F_RG + b" /Extend [false false] >> >>")
shade_doc("s03-axial-domain", b"/S sh", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [50 0 350 0] /Domain [2 4] /Function << /FunctionType 2 /Domain [2 4] /C0 [1 1 0] /C1 [0 1 1] /N 1 >> /Extend [true true] >> >>")
shade_doc("s04-function-array", b"/S sh", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [50 0 350 0] /Function [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 2 >> << /FunctionType 2 /Domain [0 1] /C0 [0.5] /C1 [0.5] /N 1 >>] /Extend [true true] >> >>")
shade_doc("s05-radial-r0-larger", b"/S sh", b"/Shading << /S << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [200 200 150 200 200 30] /Function " + F_RG + b" /Extend [true true] >> >>")
shade_doc("s06-radial-no-extend", b"/S sh", b"/Shading << /S << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [200 200 20 200 200 150] /Function " + F_RG + b" /Extend [false false] >> >>")
shade_doc("s07-radial-focal-outside", b"/S sh", b"/Shading << /S << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [60 60 10 220 220 120] /Function " + F_RG + b" /Extend [true true] >> >>")
shade_doc("s08-stitching-function", b"/S sh", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [40 0 360 0] /Function << /FunctionType 3 /Domain [0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 1 0] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 0 1] /N 1 >>] /Bounds [0.3] /Encode [1 0 0 1] >> /Extend [true true] >> >>")
shade_doc("s09-shading-pattern-rotated-matrix", b"/Pattern cs /P0 scn 40 40 320 320 re f", b"/Pattern << /P0 << /PatternType 2 /Matrix [0.7071 0.7071 -0.7071 0.7071 200 0] /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Function " + F_RG + b" /Extend [true true] >> >> >>")
shade_doc("s10-shading-bbox-background", b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [100 0 300 0] /Function " + F_RG + b" /Background [0 1 0] /BBox [80 80 320 320] >> >> >>")
shade_doc("s11-shading-stroke", b"/Pattern CS /P0 SCN 20 w 40 40 m 360 360 l 360 40 l S", b"/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function " + F_RG + b" /Extend [true true] >> >> >>")
shade_doc("s12-shading-text-fill", b"BT /Pattern cs /P0 scn /F1 120 Tf 20 150 Td (Grad) Tj ET", b"/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >> >> /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function " + F_RG + b" /Extend [true true] >> >> >>")
TILE = stream(b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 30 /YStep 30 /Resources << >>", b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f")
shade_doc("s13-tiling-step-larger-than-bbox", b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 9 0 R >>", extra={9: TILE})
shade_doc("s14-tiling-negative-step", b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 9 0 R >>", extra={9: TILE.replace(b"/XStep 30 /YStep 30", b"/XStep -30 /YStep -30")})
shade_doc("s15-tiling-rotated-matrix", b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 9 0 R >>", extra={9: TILE.replace(b"/XStep 30", b"/Matrix [0.866 0.5 -0.5 0.866 0 0] /XStep 30")})
UNCOL = stream(b"/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>", b"0 0 m 20 20 l 2 w S 5 5 5 5 re f")
shade_doc("s16-uncolored-tiling", b"/CS0 cs 0 0.6 0 /P0 scn 20 20 360 360 re f", b"/ColorSpace << /CS0 [/Pattern /DeviceRGB] >> /Pattern << /P0 9 0 R >>", extra={9: UNCOL})
shade_doc("s17-tiling-pattern-in-pattern", b"/Pattern cs /P1 scn 20 20 360 360 re f", b"/Pattern << /P1 10 0 R >>", extra={9: TILE, 10: stream(b"/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 90 90] /XStep 100 /YStep 100 /Resources << /Pattern << /P0 9 0 R >> >>", b"/Pattern cs /P0 scn 0 0 90 90 re f")})
shade_doc("s18-shading-in-form-with-matrix", b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Matrix [1.5 0 0 1.5 50 50] /Resources << /Shading << /S << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [100 100 0 100 100 100] /Function " + F_RG + b" >> >> >>", b"0 0 200 200 re W n /S sh")})
shade_doc("s19-shading-cmyk-separation", b"/S sh", b"/Shading << /S << /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.8 1 0] /N 1 >>] /Coords [40 0 360 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> /Extend [true true] >> >>")
shade_doc("s20-axial-zero-length", b"q 40 40 320 320 re W n /S sh Q", b"/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [200 200 200 200] /Function " + F_RG + b" /Extend [true true] >> >>")

# ---------------------------------------------------------------- transparency
def tr_doc(name, content, resources, extra=None):
    shade_doc(name, content, resources, extra)


BG = b"0.9 0.6 0.1 rg 20 20 360 360 re f "
for mode in [b"Multiply", b"Screen", b"Overlay", b"Darken", b"ColorDodge", b"HardLight", b"Difference", b"Hue", b"Luminosity"]:
    tr_doc(f"t-blend-{mode.decode().lower()}", BG + b"/G0 gs 0.2 0.4 0.9 rg 100 100 200 200 re f", b"/ExtGState << /G0 << /BM /" + mode + b" >> >>")
tr_doc("t10-blend-array", BG + b"/G0 gs 0.2 0.4 0.9 rg 100 100 200 200 re f", b"/ExtGState << /G0 << /BM [/FooBar /Multiply] >> >>")
tr_doc("t11-softmask-alpha", BG + b"/G0 gs 0 0 1 rg 60 60 280 280 re f", b"/ExtGState << /G0 << /SMask << /S /Alpha /G 9 0 R >> >> >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >>", b"/GA gs 0 g 100 100 200 200 re f".replace(b"/GA gs ", b"") )})
tr_doc("t12-softmask-luminosity-gradient", BG + b"/G0 gs 0 0 1 rg 20 20 360 360 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> /Extend [true true] >> >> >>", b"/S sh")})
tr_doc("t13-softmask-none-resets", BG + b"/G0 gs 0 0 1 rg 20 20 100 100 re f /G1 gs 0 1 0 rg 200 200 150 150 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> /G1 << /SMask /None >> >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency >>", b"1 g 0 0 200 200 re f")})
tr_doc("t14-ca-and-CA", BG + b"/G0 gs 0 0 1 rg 10 w 1 0 0 RG 60 60 280 280 re B", b"/ExtGState << /G0 << /ca 0.4 /CA 0.7 >> >>")
tr_doc("t15-knockout-group", BG + b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /K true /I true >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>", b"/H gs 1 0 0 rg 80 80 160 160 re f 0 0 1 rg 160 160 160 160 re f")})
tr_doc("t16-isolated-group-with-blend", BG + b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /I true >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>", b"0 1 0 rg 80 80 160 160 re f /M gs 0 0 1 rg 160 160 160 160 re f")})
tr_doc("t17-image-smask", BG + b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 10 0 R", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00"), 10: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\xff\x80\x40\x00")})
tr_doc("t18-image-color-key-mask", BG + b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask [250 255 0 5 0 5]", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00")})
tr_doc("t19-stencil-mask-image", BG + b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Mask 10 0 R", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00"), 10: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /BitsPerComponent 1", b"\x40\x80")})
tr_doc("t20-smask-in-form-ext", BG + b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 10 0 R /BC [0] >> >> >> >>", b"/G0 gs 0 0 1 rg 20 20 360 360 re f"), 10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >>", b"1 g 100 100 200 200 re f")})

# ================================================================ round 3: rotation, optional content,
# transparency groups in forms, mesh shadings 4-7 and non-embedded TrueType

def doc(name, content, resources=b"", page_extra=b"", catalog_extra=b"", extra=None, media=b"[0 0 400 400]", pages_extra=b""):
    o = page_objs(content=content, resources=resources, page_extra=page_extra, catalog_extra=catalog_extra)
    o[3] = o[3].replace(b"/MediaBox [0 0 400 400]", b"/MediaBox " + media)
    o[2] = o[2].replace(b"/Count 1", b"/Count 1 " + pages_extra)
    if extra:
        o.update(extra)
    case(name, build(o)[0])


HELV = b"/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
ARROW = b"0 0 1 rg 50 50 100 40 re f 1 0 0 rg 50 50 40 200 re f BT /F1 30 Tf 1 0 0 1 120 300 Tm 0 g (Up) Tj ET"

# ------------------------------------------------------------ tagged text
doc("g-tag-01-span-actualtext", b"/Span << /ActualText (Hello) /MCID 0 >> BDC BT /F1 36 Tf 40 300 Td (H e l l o) Tj ET EMC /P << /MCID 1 >> BDC BT /F1 24 Tf 40 200 Td (Tagged paragraph) Tj ET EMC", HELV, page_extra=b"/StructParents 0", catalog_extra=b"/MarkInfo << /Marked true >>")
doc("g-tag-02-artifact", b"/Artifact << /Type /Pagination /Subtype /Header >> BDC BT /F1 14 Tf 40 370 Td (Page header artifact) Tj ET EMC /P << /MCID 0 >> BDC BT /F1 24 Tf 40 200 Td (Body text) Tj ET EMC /Artifact BMC 0.5 g 40 100 320 2 re f EMC", HELV, catalog_extra=b"/MarkInfo << /Marked true >>")
doc("g-tag-03-nested-marked", b"/Sect BMC /P << /MCID 0 >> BDC BT /F1 20 Tf 40 300 Td (Outer) Tj /Span << /MCID 1 /Lang (fr-FR) >> BDC ( imbrique) Tj EMC ( fin) Tj ET EMC EMC", HELV)
doc("g-tag-04-actualtext-replaces-glyphs", b"/Span << /ActualText <FEFF0066006900660074> >> BDC BT /F1 30 Tf 40 250 Td <01> Tj ET EMC BT /F1 30 Tf 40 150 Td (fifth) Tj ET", b"/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Differences [1 /fi] >> >> >>")
doc("g-tag-05-bdc-property-name", b"/P /MC0 BDC BT /F1 24 Tf 40 250 Td (Property list) Tj ET EMC", HELV + b" /Properties << /MC0 << /MCID 0 >> >>")
doc("g-tag-06-text-in-tagged-form", b"/P << /MCID 0 >> BDC q 1 0 0 1 40 200 cm /Fm Do Q EMC", HELV + b" /XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 100] /Resources << " + HELV + b" >>", b"/Span << /MCID 1 >> BDC BT /F1 24 Tf 0 20 Td (Form text) Tj ET EMC")})

# ------------------------------------------------------------ rotated pages
for rot in [90, 180, 270, -90, 450]:
    doc(f"g-rot-{rot}-cropbox", ARROW, HELV, page_extra=b"/Rotate %d /CropBox [30 40 330 380]" % rot)
doc("g-rot-90-mediabox-offset", ARROW.replace(b"50 50", b"150 150"), HELV, page_extra=b"/Rotate 90 /CropBox [120 120 420 460]", media=b"[100 100 500 500]")
doc("g-rot-270-inherited", ARROW, HELV, page_extra=b"/CropBox [0 0 300 400]", pages_extra=b"/Rotate 270")
doc("g-rot-90-cropbox-inherited", ARROW, HELV, page_extra=b"/Rotate 90", pages_extra=b"/CropBox [20 20 380 300]")
doc("g-rot-90-cropbox-larger-than-media", ARROW, HELV, page_extra=b"/Rotate 90 /CropBox [-50 -50 450 450]")
doc("g-rot-90-cropbox-reversed", ARROW, HELV, page_extra=b"/Rotate 90 /CropBox [330 380 30 40]")
doc("g-rot-90-annotation", ARROW, HELV, page_extra=b"/Rotate 90 /CropBox [0 0 400 300] /Annots [9 0 R 10 0 R]", extra={
    9: b"<< /Type /Annot /Subtype /Square /Rect [200 50 300 150] /C [0 0.6 0] /BS << /W 4 >> /F 4 >>",
    10: b"<< /Type /Annot /Subtype /FreeText /Rect [200 200 380 240] /DA (0 0 1 rg /Helv 16 Tf) /Contents (Rotated note) /F 4 >>"})
doc("g-rot-180-userunit", ARROW, HELV, page_extra=b"/Rotate 180 /CropBox [0 0 300 300] /UserUnit 1.5")

# ------------------------------------------------------------ optional content
def oc_doc(name, ocprops, content, props=b"", extra=None, resources=b""):
    o = {5: b"<< /Type /OCG /Name (A) >>", 6: b"<< /Type /OCG /Name (B) >>", 7: b"<< /Type /OCG /Name (C) >>"}
    if extra:
        o.update(extra)
    doc(name, b"0 0 1 rg 300 300 60 60 re f " + content, b"/Properties << /a 5 0 R /b 6 0 R /c 7 0 R " + props + b" >> " + resources, catalog_extra=b"/OCProperties " + ocprops, extra=o)

ALL = b"/OCGs [5 0 R 6 0 R 7 0 R]"
oc_doc("g-oc-01-off-xobject", b"<< " + ALL + b" /D << /OFF [5 0 R] >> >>", b"q 100 0 0 100 40 40 cm /Im Do Q /Fm Do", resources=b"/XObject << /Im 9 0 R /Fm 10 0 R >>", extra={
    9: stream(b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /OC 5 0 R", b"\xff\x00\x00"),
    10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /OC 6 0 R", b"0 1 0 rg 200 40 100 100 re f")})
oc_doc("g-oc-02-basestate-off", b"<< " + ALL + b" /D << /BaseState /OFF /ON [6 0 R] >> >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /b BDC 0 1 0 rg 200 40 100 100 re f EMC")
oc_doc("g-oc-03-viewstate-off", b"<< " + ALL + b" /D << /AS [<< /Event /View /OCGs [5 0 R] /Category [/View] >>] >> >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC", extra={5: b"<< /Type /OCG /Name (A) /Usage << /View << /ViewState /OFF >> >> >>"})
oc_doc("g-oc-04-printstate-off-view", b"<< " + ALL + b" /D << /AS [<< /Event /Print /OCGs [5 0 R] /Category [/Print] >>] >> >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC", extra={5: b"<< /Type /OCG /Name (A) /Usage << /Print << /PrintState /OFF >> >> >>"})
oc_doc("g-oc-05-nested-hidden-parent", b"<< " + ALL + b" /D << /OFF [5 0 R] >> >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f /OC /b BDC 0 1 0 rg 60 60 40 40 re f EMC EMC 0 0 0 rg 200 40 50 50 re f")
oc_doc("g-oc-06-allooff-ocmd", b"<< " + ALL + b" /D << /OFF [5 0 R 6 0 R] >> >>", b"/OC /m BDC 1 0 0 rg 40 40 100 100 re f EMC", props=b"/m << /Type /OCMD /OCGs [5 0 R 6 0 R] /P /AllOff >>")
oc_doc("g-oc-07-intent-design", b"<< " + ALL + b" /D << /OFF [] >> >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC", extra={5: b"<< /Type /OCG /Name (A) /Intent /Design >>"})
oc_doc("g-oc-08-annotation-oc", b"<< " + ALL + b" /D << /OFF [5 0 R] >> >>", b"", extra={})
oc_doc("g-oc-09-shading-and-text", b"<< " + ALL + b" /D << /OFF [5 0 R] >> >>", b"/OC /a BDC /Sh sh BT /F1 40 Tf 40 200 Td (Hidden) Tj ET EMC BT /F1 30 Tf 40 100 Td (Shown) Tj ET", resources=b"/Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> " + HELV)
oc_doc("g-oc-10-off-in-pattern-content", b"<< " + ALL + b" /D << /OFF [5 0 R] >> >>", b"/Pattern cs /P0 scn 40 40 200 200 re f", resources=b"/Pattern << /P0 9 0 R >>", extra={9: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Resources << /Properties << /a 5 0 R >> >>", b"0 1 0 rg 0 0 20 20 re f /OC /a BDC 1 0 0 rg 20 20 20 20 re f EMC")})
oc_doc("g-oc-11-configs-ignored", b"<< " + ALL + b" /D << /OFF [5 0 R] >> /Configs [<< /OFF [6 0 R] >>] >>", b"/OC /a BDC 1 0 0 rg 40 40 100 100 re f EMC /OC /b BDC 0 1 0 rg 200 40 100 100 re f EMC")

# ------------------------------------------------------------ transparency groups in forms
BG = b"0.95 0.85 0.3 rg 0 0 400 400 re f "
TWO = b"1 0 0 rg 40 40 160 160 re f 0 0 1 rg 120 120 160 160 re f"
def grp_doc(name, content, form_dict, form_content, extra_res=b"", extra=None):
    e = {9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] " + form_dict, form_content)}
    if extra:
        e.update(extra)
    doc(name, BG + content, b"/XObject << /Fm 9 0 R >> /ExtGState << /H << /ca 0.5 /CA 0.5 >> /M << /BM /Multiply >> " + extra_res + b" >>", extra=e)

grp_doc("g-grp-01-group-alpha", b"/H gs /Fm Do", b"/Group << /S /Transparency /I true >>", TWO)
grp_doc("g-grp-02-no-group-alpha", b"/H gs /Fm Do", b"", TWO)
grp_doc("g-grp-03-knockout", b"/Fm Do", b"/Group << /S /Transparency /K true >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>", b"/H gs " + TWO)
grp_doc("g-grp-04-nonisolated-multiply-inside", b"/Fm Do", b"/Group << /S /Transparency >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>", b"/M gs " + TWO)
grp_doc("g-grp-05-isolated-multiply-inside", b"/Fm Do", b"/Group << /S /Transparency /I true >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>", b"/M gs " + TWO)
grp_doc("g-grp-06-softmask-on-do", b"/SM gs /Fm Do", b"/Group << /S /Transparency >>", TWO, extra_res=b"/SM << /SMask << /S /Luminosity /G 10 0 R >> >>", extra={10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >>", b"/S sh")})
grp_doc("g-grp-07-softmask-inside-form", b"/Fm Do", b"/Group << /S /Transparency >> /Resources << /ExtGState << /SM << /SMask << /S /Alpha /G 10 0 R >> >> >> >>", b"/SM gs " + TWO, extra={10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency >> /Resources << /ExtGState << /Q << /ca 0.3 >> >> >>", b"0 g 0 0 200 400 re f /Q gs 200 0 200 400 re f")})
grp_doc("g-grp-08-softmask-bc", b"/SM gs /Fm Do", b"/Group << /S /Transparency >>", TWO, extra_res=b"/SM << /SMask << /S /Luminosity /G 10 0 R /BC [1] >> >>", extra={10: stream(b"/Type /XObject /Subtype /Form /BBox [100 100 300 300] /Group << /S /Transparency /CS /DeviceGray >>", b"0 g 150 150 100 100 re f")})
grp_doc("g-grp-09-nested-groups-alpha", b"/H gs /Fm Do", b"/Group << /S /Transparency /I true >> /Resources << /XObject << /In 10 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>", b"/H gs /In Do 0 1 0 rg 250 40 100 100 re f", extra={10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /I true >>", TWO)})
grp_doc("g-grp-10-group-matrix-bbox", b"/H gs /Fm Do", b"/Group << /S /Transparency /I true >> /Matrix [0.7071 0.7071 -0.7071 0.7071 200 0] /BBox [0 0 200 200]", TWO)
grp_doc("g-grp-11-softmask-tr", b"/SM gs /Fm Do", b"/Group << /S /Transparency >>", TWO, extra_res=b"/SM << /SMask << /S /Luminosity /G 10 0 R /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >>", extra={10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >>", b"1 g 0 0 200 400 re f")})
grp_doc("g-grp-12-ca-on-group-and-children", b"/H gs /Fm Do", b"/Group << /S /Transparency /I true >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>", b"/H gs " + TWO)
grp_doc("g-grp-13-stroke-alpha-group", b"/H gs /Fm Do", b"/Group << /S /Transparency >>", b"20 w 1 0 0 RG 40 40 m 360 360 l S 0 0 1 RG 40 360 m 360 40 l S")

# ------------------------------------------------------------ mesh shadings 4-7
def u16(v): return struct.pack(">H", v)
def mesh_doc(name, shading_dict, data, content=b"/S sh", pattern=False):
    sdict = stream(shading_dict, data)
    if pattern:
        doc(name, b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 << /PatternType 2 /Shading 9 0 R /Matrix [0.8 0 0 0.8 40 40] >> >>", extra={9: sdict})
    else:
        doc(name, content, b"/Shading << /S 9 0 R >>", extra={9: sdict})

def tri_vertices(vs, comps=3, bc=8):
    out = b""
    for f, x, y, *c in vs:
        out += bytes([f]) + u16(int(x / 400 * 65535)) + u16(int(y / 400 * 65535)) + bytes(int(v * 255) for v in c)
    return out
DEC = b"/Decode [0 400 0 400 0 1 0 1 0 1]"
T4 = b"/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 " + DEC
mesh_doc("g-mesh-04-free-triangles", T4, tri_vertices([(0, 40, 40, 1, 0, 0), (0, 360, 40, 0, 1, 0), (0, 200, 360, 0, 0, 1), (1, 360, 360, 1, 1, 0)]))
mesh_doc("g-mesh-04-function", b"/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 400 0 400 0 1] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>",
         b"".join(bytes([0]) + u16(int(x / 400 * 65535)) + u16(int(y / 400 * 65535)) + bytes([t]) for x, y, t in [(40, 40, 0), (360, 40, 128), (200, 360, 255)]))
mesh_doc("g-mesh-04-flag2", T4, tri_vertices([(0, 40, 40, 1, 0, 0), (0, 360, 40, 0, 1, 0), (0, 200, 200, 0, 0, 1), (2, 40, 360, 1, 1, 0)]))
mesh_doc("g-mesh-04-pattern-fill", T4, tri_vertices([(0, 0, 0, 1, 0, 0), (0, 400, 0, 0, 1, 0), (0, 200, 400, 0, 0, 1)]), pattern=True)
def lattice(rows, cols):
    out = b""
    for r in range(rows):
        for c in range(cols):
            x = 40 + c * 320 / (cols - 1); y = 40 + r * 320 / (rows - 1)
            out += u16(int(x / 400 * 65535)) + u16(int(y / 400 * 65535)) + bytes([int(255 * c / (cols - 1)), int(255 * r / (rows - 1)), 128])
    return out
mesh_doc("g-mesh-05-lattice", b"/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /VerticesPerRow 4 " + DEC, lattice(3, 4))
def patch(points, colours, flag=0):
    return bytes([flag]) + b"".join(u16(int(x / 400 * 65535)) + u16(int(y / 400 * 65535)) for x, y in points) + b"".join(bytes(int(v * 255) for v in c) for c in colours)
COONS = [(40, 40), (40, 150), (40, 250), (40, 360), (150, 380), (250, 330), (360, 360), (330, 250), (380, 150), (360, 40), (250, 70), (150, 20)]
C4 = [(1, 0, 0), (0, 1, 0), (0, 0, 1), (1, 1, 0)]
T6 = b"/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 " + DEC
mesh_doc("g-mesh-06-coons", T6, patch(COONS, C4))
mesh_doc("g-mesh-06-coons-flag1", T6, patch([(p[0] * 0.5, p[1]) for p in COONS], C4) + bytes([1]) + b"".join(u16(int(x / 400 * 65535)) + u16(int(y / 400 * 65535)) for x, y in [(250, 360), (300, 360), (360, 360), (360, 250), (360, 150), (360, 40), (300, 40), (250, 40)]) + bytes([0, 255, 255, 255, 0, 255]))
mesh_doc("g-mesh-06-pattern-fill", T6, patch(COONS, C4), pattern=True)
T7POINTS = COONS + [(120, 120), (120, 280), (280, 280), (280, 120)]
T7 = b"/ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 " + DEC
mesh_doc("g-mesh-07-tensor", T7, patch(T7POINTS, C4))
mesh_doc("g-mesh-07-cmyk", b"/ShadingType 7 /ColorSpace /DeviceCMYK /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 400 0 400 0 1 0 1 0 1 0 1]", patch(T7POINTS, [(1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 0.5)]))
mesh_doc("g-mesh-06-flate-32bit", b"/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 32 /BitsPerComponent 16 /BitsPerFlag 8 /Filter /FlateDecode " + DEC,
         zlib.compress(bytes([0]) + b"".join(struct.pack(">I", int(x / 400 * 0xFFFFFFFF)) + struct.pack(">I", int(y / 400 * 0xFFFFFFFF)) for x, y in COONS) + b"".join(struct.pack(">HHH", *(int(v * 65535) for v in c)) for c in C4)))
mesh_doc("g-mesh-04-bbox-background", T4 + b" /BBox [100 100 300 300] /Background [0 0 0]", tri_vertices([(0, 40, 40, 1, 0, 0), (0, 360, 40, 0, 1, 0), (0, 200, 360, 0, 0, 1)]), content=b"/S sh")

# ------------------------------------------------------------ non-embedded TrueType
def tt_doc(name, base, text, flags=4, encoding=b"", size=36):
    doc(name, b"BT /F1 %d Tf 30 250 Td " % size + text + b" Tj ET BT /F2 20 Tf 30 100 Td (reference) Tj ET",
        b"/Font << /F1 9 0 R /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        extra={9: b"<< /Type /Font /Subtype /TrueType /BaseFont /" + base + b" /FirstChar 32 /LastChar 126 /FontDescriptor 10 0 R " + encoding + b" >>",
               10: b"<< /Type /FontDescriptor /FontName /" + base + b" /Flags %d /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 >>" % flags})
tt_doc("g-tt-01-wingdings", b"Wingdings", b"(ABCJKL)")
tt_doc("g-tt-02-wingdings-f0-range", b"Wingdings-Regular", b"<F041F042F043>")
tt_doc("g-tt-03-symbol-truetype", b"Symbol", b"(abgdp)")
tt_doc("g-tt-04-webdings", b"Webdings", b"(abc)")
tt_doc("g-tt-05-arial-bold-comma", b"Arial,Bold", b"(Bold text)", flags=32, encoding=b"/Encoding /WinAnsiEncoding")
tt_doc("g-tt-06-arial-symbolic-flag", b"ArialMT", b"(Symbolic Arial)", flags=4)
tt_doc("g-tt-07-courier-new-differences", b"CourierNewPSMT", b"<01020304>", flags=32, encoding=b"/Encoding << /BaseEncoding /MacRomanEncoding /Differences [1 /A /eacute /Euro /bullet] >>")
tt_doc("g-tt-08-zapfdingbats-truetype", b"ZapfDingbats", b"(3456)")
tt_doc("g-tt-09-times-italic", b"TimesNewRomanPS-ItalicMT", b"(Italic serif)", flags=32 | 64, encoding=b"/Encoding /WinAnsiEncoding")
tt_doc("g-tt-10-wingdings-with-tounicode-absent-encoding", b"Wingdings", b"(lnu)", flags=4)


# many objects whose /Length is wrong and that have no endstream: the repair must stay bounded
o = page_objs()
for n in range(10, 3010):
    o[n] = b"<< /Length 1 >>\nstream\n" + b"q Q " * 50
case("d20-many-unterminated-streams", build(o)[0])

# ================================================================ round 4: Type3 fonts, annotation appearances,
# optional content, /Rotate and /UserUnit, damaged cross-reference tables and encryption

def r4(name, content, resources=b"", page_extra=b"", catalog_extra=b"", extra=None, media=b"[0 0 400 400]", pages_extra=b""):
    doc(name, content, resources, page_extra, catalog_extra, extra, media, pages_extra)


# ------------------------------------------------------------ Type3 fonts
SQUARE_D1 = b"1000 0 0 0 800 800 d1 0 0 800 800 re f"
TRI_D1 = b"1000 0 0 0 800 800 d1 0 0 m 800 0 l 400 800 l h f"


def t3_font(procs, matrix=b"[0.001 0 0 0.001 0 0]", bbox=b"[0 0 1000 1000]", first=65, widths=None, resources=b"", encoding=None):
    names = list(procs)
    widths = widths or [1000] * len(names)
    enc = encoding or (b"<< /Type /Encoding /Differences [%d " % first + b" ".join(b"/" + n for n in names) + b"] >>")
    return (b"<< /Type /Font /Subtype /Type3 /FontBBox " + bbox + b" /FontMatrix " + matrix + b" /CharProcs 20 0 R /Encoding " + enc
            + b" /FirstChar %d /LastChar %d /Widths [" % (first, first + len(names) - 1) + b" ".join(b"%d" % w for w in widths) + b"] " + resources + b" >>")


def t3_doc(name, text_ops, procs, font_kwargs=None, page_resources=b"", extra=None):
    objs = {9: t3_font(procs, **(font_kwargs or {}))}
    n = 21
    entries = b""
    for glyph, body in procs.items():
        objs[n] = stream(b"", body)
        entries += b"/" + glyph + b" %d 0 R " % n
        n += 1
    objs[20] = b"<< " + entries + b">>"
    if extra:
        objs.update(extra)
    r4(name, b"BT /T3 36 Tf " + text_ops + b" ET BT /F1 14 Tf 20 20 Td (Type3 reference line) Tj ET",
       b"/Font << /T3 9 0 R /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> " + page_resources, extra=objs)


SQ = {b"sq": SQUARE_D1, b"tri": TRI_D1}
t3_doc("k3-01-d1-uses-fill-colour", b"1 0 0 rg 40 300 Td (ABAB) Tj", SQ)
t3_doc("k3-02-d0-own-colour", b"1 0 0 rg 40 300 Td (ABAB) Tj", {b"sq": b"1000 0 d0 0 0 1 rg 0 0 800 800 re f", b"tri": b"1000 0 d0 0 0.6 0 rg 0 0 m 800 0 l 400 800 l h f"})
t3_doc("k3-03-fontmatrix-100-units", b"0 0 1 rg 40 300 Td (ABAB) Tj", {b"sq": b"100 0 0 0 80 80 d1 0 0 80 80 re f", b"tri": b"100 0 0 0 80 80 d1 0 0 m 80 0 l 40 80 l h f"}, {"matrix": b"[0.01 0 0 0.01 0 0]", "bbox": b"[0 0 100 100]", "widths": [100, 100]})
t3_doc("k3-04-fontmatrix-skewed", b"0 0 1 rg 40 300 Td (ABAB) Tj", SQ, {"matrix": b"[0.001 0 0.0004 0.001 0 0]"})
t3_doc("k3-05-fontmatrix-negative-y", b"0 0 1 rg 40 300 Td (ABAB) Tj", {b"sq": b"1000 0 0 -800 800 0 d1 0 -800 800 800 re f", b"tri": b"1000 0 0 -800 800 0 d1 0 0 m 800 0 l 400 -800 l h f"}, {"matrix": b"[0.001 0 0 -0.001 0 0]", "bbox": b"[0 -1000 1000 0]"})
t3_doc("k3-06-inline-image-mask-glyph", b"0.8 0 0.4 rg 40 300 Td (AAA) Tj", {b"im": b"1000 0 0 0 1000 1000 d1 q 1000 0 0 1000 0 0 cm BI /W 8 /H 8 /IM true /BPC 1 ID \x81\x42\x24\x18\x18\x24\x42\x81 EI Q"})
t3_doc("k3-07-spacing-scaling-tj", b"0 0.5 0 rg 50 Tz 5 Tc 40 300 Td [(A) -500 (B) 250 (AB)] TJ 100 Tz 0 Tc 0 -60 Td 20 Ts (AB) Tj", SQ)
t3_doc("k3-08-glyph-draws-shading", b"40 300 Td (AA) Tj", {b"sh": b"1000 0 d0 q 0 0 800 800 re W n /Sh sh Q"}, {"resources": b"/Resources << /Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 800 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>"})
t3_doc("k3-09-resources-from-page", b"40 300 Td (AA) Tj", {b"g": b"1000 0 d0 /Half gs 0 0 1 rg 0 0 800 800 re f"}, page_resources=b"/ExtGState << /Half << /ca 0.4 >> >>")
t3_doc("k3-10-rotated-text-matrix", b"1 0 0 rg 0.866 0.5 -0.5 0.866 120 150 Tm (ABAB) Tj", SQ)
t3_doc("k3-11-glyph-uses-form", b"40 300 Td (AA) Tj", {b"f": b"1000 0 d0 /Fx Do"}, {"resources": b"/Resources << /XObject << /Fx 30 0 R >> >>"}, extra={30: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 800 800]", b"0 0.5 0.5 rg 0 0 400 800 re f 1 0.5 0 rg 400 0 400 800 re f")})
t3_doc("k3-12-stroked-glyph", b"0 0 1 RG 40 300 Td (AB) Tj", {b"s": b"1000 0 0 0 800 800 d1 40 w 50 50 700 700 re S", b"t": TRI_D1})
t3_doc("k3-13-render-mode-invisible", b"3 Tr 40 300 Td (AB) Tj 0 Tr 0 -60 Td (BA) Tj", SQ)
t3_doc("k3-14-width-from-d0-vs-widths", b"1 0 0 rg 40 300 Td (ABAB) Tj", {b"sq": b"500 0 0 0 400 800 d1 0 0 400 800 re f", b"tri": TRI_D1}, {"widths": [1500, 500]})
t3_doc("k3-15-code-zero-and-high", b"0 0 1 rg 40 300 Td <00FF00FF> Tj", SQ, {"encoding": b"<< /Type /Encoding /Differences [0 /sq 255 /tri] >>", "first": 0, "widths": [1000] + [0] * 254 + [1000]})


# ------------------------------------------------------------ annotation appearance streams
def ap_doc(name, annots, extra=None, catalog_extra=b"", content=b"0.9 g 0 0 400 400 re f", page_extra=b"", media=b"[0 0 400 400]", refs=None):
    objs = {}
    refs_list = []
    for i, (annot, ap_streams) in enumerate(annots):
        n = 30 + i * 10
        objs[n] = annot
        for j, body in enumerate(ap_streams):
            objs[n + 1 + j] = body
        refs_list.append(b"%d 0 R" % n)
    if refs is not None:
        refs_list = refs
    if extra:
        objs.update(extra)
    r4(name, content, HELV, page_extra=b"/Annots [" + b" ".join(refs_list) + b"] " + page_extra, catalog_extra=catalog_extra, extra=objs, media=media)


def ap_form(bbox, body, extra=b""):
    return stream(b"/Type /XObject /Subtype /Form /BBox " + bbox + b" " + extra, body)


ap_doc("ap-01-bbox-offset", [(b"<< /Type /Annot /Subtype /Square /Rect [50 50 250 150] /F 4 /AP << /N 31 0 R >> >>", [ap_form(b"[100 100 300 200]", b"1 0 0 rg 100 100 200 100 re f 0 0 1 rg 100 100 50 50 re f")])])
ap_doc("ap-02-matrix-rotated", [(b"<< /Type /Annot /Subtype /Stamp /Rect [100 100 200 300] /F 4 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 200 100]", b"1 0 0 rg 0 0 200 100 re f 0 0 1 rg 0 0 50 50 re f", b"/Matrix [0 1 -1 0 0 0]")])])
ap_doc("ap-03-matrix-scaled-fit", [(b"<< /Type /Annot /Subtype /Stamp /Rect [50 50 350 150] /F 4 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 100 100]", b"0 0.6 0 rg 0 0 100 100 re f 1 1 0 rg 25 25 50 50 re f", b"/Matrix [2 0 0 1 0 0]")])])
ap_doc("ap-04-checkbox-as-on", [(b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /On /AS /On /Rect [50 250 110 310] /F 4 /AP << /N << /On 31 0 R /Off 32 0 R >> >> >>",
        [ap_form(b"[0 0 60 60]", b"0 0 0 RG 2 w 1 1 58 58 re S 0 0.5 0 rg 10 10 40 40 re f"), ap_form(b"[0 0 60 60]", b"0 0 0 RG 2 w 1 1 58 58 re S")]),
       (b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb2) /V /Off /AS /Off /Rect [150 250 210 310] /F 4 /AP << /N << /On 41 0 R /Off 42 0 R >> >> >>",
        [ap_form(b"[0 0 60 60]", b"0 0 0 RG 2 w 1 1 58 58 re S 0.8 0 0 rg 10 10 40 40 re f"), ap_form(b"[0 0 60 60]", b"0 0 0 RG 2 w 1 1 58 58 re S")])])
ap_doc("ap-05-state-dict-without-as", [(b"<< /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /Rect [50 250 110 310] /F 4 /AP << /N << /On 31 0 R /Off 32 0 R >> >> >>",
        [ap_form(b"[0 0 60 60]", b"0.8 0 0 rg 0 0 60 60 re f"), ap_form(b"[0 0 60 60]", b"0 0 0.8 rg 0 0 60 60 re f")])])
ap_doc("ap-06-flags-hidden-noview", [
    (b"<< /Type /Annot /Subtype /Square /Rect [20 20 120 120] /F 2 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 100 100]", b"1 0 0 rg 0 0 100 100 re f")]),
    (b"<< /Type /Annot /Subtype /Square /Rect [140 20 240 120] /F 32 /AP << /N 41 0 R >> >>", [ap_form(b"[0 0 100 100]", b"0 1 0 rg 0 0 100 100 re f")]),
    (b"<< /Type /Annot /Subtype /Square /Rect [260 20 360 120] /F 4 /AP << /N 51 0 R >> >>", [ap_form(b"[0 0 100 100]", b"0 0 1 rg 0 0 100 100 re f")]),
    (b"<< /Type /Annot /Subtype /Square /Rect [20 200 120 300] /F 0 /AP << /N 61 0 R >> >>", [ap_form(b"[0 0 100 100]", b"1 0 1 rg 0 0 100 100 re f")]),
    (b"<< /Type /Annot /Subtype /Foo /Rect [140 200 240 300] /F 1 /AP << /N 71 0 R >> >>", [ap_form(b"[0 0 100 100]", b"0 1 1 rg 0 0 100 100 re f")])])
ap_doc("ap-07-own-font-resources", [(b"<< /Type /Annot /Subtype /FreeText /Rect [40 150 360 250] /DA (/Helv 12 Tf 0 g) /Contents (ignored) /F 4 /AP << /N 31 0 R >> >>",
        [ap_form(b"[0 0 320 100]", b"0 0 0.6 rg BT /Fa 28 Tf 10 40 Td (From appearance) Tj ET", b"/Resources << /Font << /Fa << /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >> >> >>")])])
ap_doc("ap-08-group-alpha", [(b"<< /Type /Annot /Subtype /Square /Rect [50 50 350 350] /F 4 /CA 0.5 /AP << /N 31 0 R >> >>",
        [ap_form(b"[0 0 300 300]", b"1 0 0 rg 0 0 200 200 re f 0 0 1 rg 100 100 200 200 re f", b"/Group << /S /Transparency >>")])], content=b"0 0.6 0 rg 0 150 400 100 re f")
ap_doc("ap-09-only-down-appearance", [(b"<< /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (b) /Rect [50 50 250 150] /F 4 /AP << /D 31 0 R /R 32 0 R >> >>",
        [ap_form(b"[0 0 200 100]", b"1 0 0 rg 0 0 200 100 re f"), ap_form(b"[0 0 200 100]", b"0 0 1 rg 0 0 200 100 re f")])])
ap_doc("ap-10-reversed-rect", [(b"<< /Type /Annot /Subtype /Square /Rect [250 150 50 50] /F 4 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 200 100]", b"0.6 0 0.6 rg 0 0 200 100 re f 1 1 1 rg 0 0 50 50 re f")])])
ap_doc("ap-11-text-field-mk", [(b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (Jane Doe) /DA (/Helv 14 Tf 0 0 1 rg) /MK << /BG [1 1 0.6] /BC [1 0 0] >> /Rect [50 200 300 240] /F 4 /AP << /N 31 0 R >> >>",
        [ap_form(b"[0 0 250 40]", b"1 1 0.6 rg 0 0 250 40 re f 1 0 0 RG 1 w 0.5 0.5 249 39 re S /Tx BMC BT /Helv 14 Tf 0 0 1 rg 4 14 Td (Jane Doe) Tj ET EMC", b"/Resources << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>")])],
       catalog_extra=b"/AcroForm << /Fields [30 0 R] /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>")
ap_doc("ap-12-zero-bbox", [(b"<< /Type /Annot /Subtype /Square /Rect [50 50 250 150] /F 4 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 0 0]", b"1 0 0 rg 0 0 200 100 re f")])])
ap_doc("ap-13-rotated-page-widget", [(b"<< /Type /Annot /Subtype /Widget /FT /Tx /T (r) /V (Turned) /MK << /R 90 >> /Rect [50 50 90 250] /F 4 /AP << /N 31 0 R >> >>",
        [ap_form(b"[0 0 200 40]", b"0.8 0.9 1 rg 0 0 200 40 re f BT /Helv 20 Tf 0 0 0 rg 6 12 Td (Turned) Tj ET", b"/Matrix [0 1 -1 0 0 0] /Resources << /Font << /Helv << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>")])], page_extra=b"/Rotate 90")
ap_doc("ap-14-noview-and-print-flags", [(b"<< /Type /Annot /Subtype /Square /Rect [50 50 250 150] /F 36 /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 200 100]", b"1 0 0 rg 0 0 200 100 re f")]),
        (b"<< /Type /Annot /Subtype /Square /Rect [50 200 250 300] /F 256 /AP << /N 41 0 R >> >>", [ap_form(b"[0 0 200 100]", b"0 0 1 rg 0 0 200 100 re f")])])
ap_doc("ap-15-popup-not-drawn", [(b"<< /Type /Annot /Subtype /Text /Rect [50 300 70 320] /F 4 /Popup 40 0 R /Contents (note) /AP << /N 31 0 R >> >>", [ap_form(b"[0 0 20 20]", b"1 0.8 0 rg 0 0 20 20 re f")]),
        (b"<< /Type /Annot /Subtype /Popup /Rect [80 150 300 300] /Open true /Parent 30 0 R /F 0 >>", [])])
ap_doc("ap-16-radio-kids", [(b"<< /FT /Btn /Ff 49152 /T (choice) /V /B /Kids [31 0 R 32 0 R] >>", [
        b"<< /Type /Annot /Subtype /Widget /Parent 30 0 R /AS /Off /Rect [50 200 100 250] /F 4 /AP << /N << /A 33 0 R /Off 34 0 R >> >> >>",
        b"<< /Type /Annot /Subtype /Widget /Parent 30 0 R /AS /B /Rect [150 200 200 250] /F 4 /AP << /N << /B 35 0 R /Off 36 0 R >> >> >>",
        ap_form(b"[0 0 50 50]", b"0 0 0 RG 25 2 m 48 25 l 25 48 l 2 25 l h S 0 0 0 rg 15 15 20 20 re f"), ap_form(b"[0 0 50 50]", b"0 0 0 RG 25 2 m 48 25 l 25 48 l 2 25 l h S"),
        ap_form(b"[0 0 50 50]", b"0 0 0 RG 25 2 m 48 25 l 25 48 l 2 25 l h S 0 0 0 rg 15 15 20 20 re f"), ap_form(b"[0 0 50 50]", b"0 0 0 RG 25 2 m 48 25 l 25 48 l 2 25 l h S")])],
       catalog_extra=b"/AcroForm << /Fields [30 0 R] >>", refs=[b"31 0 R", b"32 0 R"])


# ------------------------------------------------------------ optional content
def oc4(name, content, props, ocgs=b"[5 0 R 6 0 R]", off=b"[5 0 R]", resources=b"", extra=None, page_extra=b""):
    o = {5: b"<< /Type /OCG /Name (Hidden) >>", 6: b"<< /Type /OCG /Name (Shown) >>"}
    if extra:
        o.update(extra)
    r4(name, content, b"/Properties << /h 5 0 R /s 6 0 R " + props + b" >> " + HELV + b" " + resources,
       catalog_extra=b"/OCProperties << /OCGs " + ocgs + b" /D << /OFF " + off + b" >> >>", extra=o, page_extra=page_extra)


oc4("oc4-01-annotation-oc", b"", b"", page_extra=b"/Annots [30 0 R 31 0 R]", extra={
    30: b"<< /Type /Annot /Subtype /Square /Rect [40 40 160 160] /OC 5 0 R /F 4 /C [1 0 0] /BS << /W 8 >> >>",
    31: b"<< /Type /Annot /Subtype /Square /Rect [220 40 340 160] /OC 6 0 R /F 4 /C [0 0 1] /BS << /W 8 >> >>"})
oc4("oc4-02-state-changes-in-hidden-content", b"/OC /h BDC 1 0 0 rg 2 0 0 2 0 0 cm 0 0 1 RG EMC 20 20 100 50 re f 5 w 20 120 m 180 120 l S", b"")
oc4("oc4-03-ocmd-anyoff-allon", b"/OC /m1 BDC 1 0 0 rg 40 40 120 120 re f EMC /OC /m2 BDC 0 0 1 rg 220 40 120 120 re f EMC /OC /m3 BDC 0 0.6 0 rg 40 220 120 120 re f EMC /OC /m4 BDC 0.6 0 0.6 rg 220 220 120 120 re f EMC",
    b"/m1 << /Type /OCMD /OCGs [5 0 R 6 0 R] /P /AnyOff >> /m2 << /Type /OCMD /OCGs [5 0 R 6 0 R] /P /AllOn >> /m3 << /Type /OCMD /OCGs 6 0 R >> /m4 << /Type /OCMD /OCGs [] /P /AllOn >>")
oc4("oc4-04-form-with-oc-and-inner-hidden", b"/Fm Do", b"", resources=b"/XObject << /Fm 9 0 R >>", extra={
    9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /OC 6 0 R /Resources << /Properties << /h 5 0 R >> >>", b"0 0.6 0 rg 40 40 120 120 re f /OC /h BDC 1 0 0 rg 220 40 120 120 re f EMC")})
oc4("oc4-05-unknown-property-name", b"/OC /nope BDC 1 0 0 rg 40 40 120 120 re f EMC 0 0 1 rg 220 40 120 120 re f", b"")
oc4("oc4-06-hidden-text-advances-nothing", b"BT /F1 30 Tf 40 200 Td (Visible ) Tj /OC /h BDC (HIDDEN ) Tj EMC (after) Tj ET", b"")
oc4("oc4-07-ocg-not-in-ocgs-array", b"/OC /x BDC 1 0 0 rg 40 40 120 120 re f EMC", b"/x 7 0 R", extra={7: b"<< /Type /OCG /Name (Unlisted) >>"})
oc4("oc4-08-hidden-image-and-shading", b"/OC /h BDC q 120 0 0 120 40 40 cm /Im Do Q /Sh sh EMC 0 0 1 rg 220 220 100 100 re f", b"",
    resources=b"/XObject << /Im 9 0 R >> /Shading << /Sh << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 1 0] /N 1 >> >> >>",
    extra={9: stream(b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8", b"\xff\x00\x00")})
oc4("oc4-09-on-overrides-baseoff", b"/OC /h BDC 1 0 0 rg 40 40 120 120 re f EMC /OC /s BDC 0 0 1 rg 220 40 120 120 re f EMC", b"", off=b"[5 0 R 6 0 R] /ON [6 0 R]")
oc4("oc4-10-nested-visible-in-hidden", b"/OC /h BDC /OC /s BDC 1 0 0 rg 40 40 120 120 re f EMC EMC 0 0 1 rg 220 40 120 120 re f", b"")


# ------------------------------------------------------------ /Rotate and /UserUnit
for label, extra in [("uu-01-userunit-2", b"/UserUnit 2"), ("uu-02-userunit-2-rotate-90", b"/UserUnit 2 /Rotate 90"), ("uu-03-userunit-half", b"/UserUnit 0.5"),
                     ("uu-04-rotate-45", b"/Rotate 45"), ("uu-05-rotate-minus-270", b"/Rotate -270"), ("uu-06-rotate-real-90", b"/Rotate 90.0"),
                     ("uu-07-rotate-720", b"/Rotate 720"), ("uu-08-userunit-zero", b"/UserUnit 0"), ("uu-09-userunit-3-cropbox", b"/UserUnit 3 /CropBox [50 50 250 350]"),
                     ("uu-10-rotate-indirect", b"/Rotate 9 0 R")]:
    r4(label, ARROW, HELV, page_extra=extra, extra={9: b"270"} if b"9 0 R" in extra else None)
r4("uu-11-rotate-on-pages-overridden", ARROW, HELV, page_extra=b"/Rotate 0", pages_extra=b"/Rotate 90")
r4("uu-12-userunit-on-pages-ignored", ARROW, HELV, pages_extra=b"/UserUnit 2")
r4("uu-13-rotate-180-annotation", ARROW, HELV, page_extra=b"/Rotate 180 /Annots [9 0 R]", extra={9: b"<< /Type /Annot /Subtype /Square /Rect [200 50 300 150] /C [0 0.6 0] /BS << /W 4 >> /F 4 >>"})
r4("uu-14-norotate-annotation", ARROW, HELV, page_extra=b"/Rotate 90 /Annots [9 0 R]", extra={9: b"<< /Type /Annot /Subtype /Stamp /Rect [200 200 300 250] /F 20 /AP << /N 10 0 R >> >>",
    10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Resources << " + HELV + b" >>", b"1 0 0 rg 0 0 100 50 re f BT /F1 20 Tf 1 g 10 15 Td (UP) Tj ET")})


# ------------------------------------------------------------ damaged cross-reference tables
base, offs, xref_at = build(page_objs())
def shift_offsets(data, delta):
    head, tail = data.split(b"xref\n", 1)
    lines = tail.split(b"\n")
    out = []
    for line in lines:
        if len(line) == 19 and line.endswith(b" n ") and line[:10].isdigit():
            out.append(b"%010d" % (int(line[:10]) + delta) + line[10:])
        else:
            out.append(line)
    return head + b"xref\n" + b"\n".join(out)
case("x-01-offsets-shifted-5", shift_offsets(base, 5))
case("x-02-offsets-shifted-minus-3", shift_offsets(base, -3))
case("x-03-no-xref-no-startxref", base[:base.index(b"xref\n")] + b"trailer\n<< /Size 5 /Root 1 0 R >>\n%%EOF\n")
case("x-04-garbage-before-header", b"GARBAGE " * 20 + b"\n" + base)
case("x-05-cr-line-endings", base.replace(b"\n", b"\r"))
o = page_objs(); dup = build(o)[0]
dup = dup.replace(b"4 0 obj", b"4 0 obj\n<< /Length 18 >>\nstream\n1 0 0 rg 0 0 50 50 re f\nendstream\nendobj\n4 0 obj", 1)
case("x-06-duplicate-object-last-wins", dup)
case("x-07-trailer-without-root", base.replace(b"/Root 1 0 R", b""))
case("x-08-xref-size-too-small", base.replace(b"xref\n0 5\n", b"xref\n0 3\n", 1))
case("x-09-xref-points-to-wrong-object", base.replace(b"%010d 00000 n \n" % offs[3], b"%010d 00000 n \n" % offs[2], 1))
case("x-10-startxref-past-eof", base[:base.rindex(b"startxref")] + b"startxref\n999999\n%%EOF\n")
case("x-11-object-number-in-wrong-generation", base.replace(b"4 0 obj", b"4 1 obj", 1))
case("x-12-missing-eof-trailing-garbage", base.replace(b"%%EOF\n", b"") + b"\x00\x00junk junk")
case("x-13-catalog-type-missing", base.replace(b"<< /Type /Catalog /Pages", b"<< /Pages", 1))
case("x-14-pages-count-wrong", base.replace(b"/Count 1", b"/Count 7", 1))
case("x-15-kids-points-to-missing", base.replace(b"/Kids [3 0 R]", b"/Kids [3 0 R 77 0 R]", 1).replace(b"/Count 1", b"/Count 2", 1))


# ------------------------------------------------------------ encryption with an empty user password
def estr(text):
    """A string to be encrypted with the object that holds it."""
    return b"\x01" + text.hex().encode() + b"\x02"


def security_handler(name, revision, bits=128, aes=False, encrypt_metadata=True, crypt_filters=b""):
    fid = hashlib.md5(name.encode()).digest()
    p = -3904
    length = bits // 8
    if revision >= 5:
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        fk = hashlib.sha256(name.encode()).digest()
        vs, ks = b"\x01" * 8, b"\x02" * 8
        def h6(pw, salt, u=b""):
            k = hashlib.sha256(pw + salt + u).digest(); r = 0
            while True:
                e = Cipher(algorithms.AES(k[:16]), modes.CBC(k[16:32])).encryptor().update((pw + k + u) * 64)
                k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][sum(e[:16]) % 3](e).digest(); r += 1
                if r >= 64 and e[-1] <= r - 32:
                    return k[:32]
        u = h6(b"", vs) + vs + ks
        ue = Cipher(algorithms.AES(h6(b"", ks)), modes.CBC(b"\x00" * 16)).encryptor().update(fk)
        o_ = h6(b"own", vs, u) + vs + ks
        oe = Cipher(algorithms.AES(h6(b"own", ks, u)), modes.CBC(b"\x00" * 16)).encryptor().update(fk)
        perms = Cipher(algorithms.AES(fk), modes.ECB()).encryptor().update(struct.pack("<i", p) + b"\xff\xff\xff\xff" + (b"T" if encrypt_metadata else b"F") + b"adb" + b"\x00" * 4)
        enc = b"<< /Filter /Standard /V 5 /R 6 /Length 256 /CF << /StdCF << /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> %s >> /StmF /StdCF /StrF /StdCF /O <%s> /U <%s> /OE <%s> /UE <%s> /Perms <%s> /P %d %s >>" % (
            crypt_filters, o_.hex().encode(), u.hex().encode(), oe.hex().encode(), ue.hex().encode(), perms.hex().encode(), p, b"" if encrypt_metadata else b"/EncryptMetadata false")
        return enc, fid, (lambda n: fk), True
    ok = hashlib.md5(PAD).digest()
    if revision >= 3:
        for _ in range(50):
            ok = hashlib.md5(ok[:length]).digest()
    o_ = rc4(ok[:length], PAD)
    if revision >= 3:
        for i in range(1, 20):
            o_ = rc4(bytes(b ^ i for b in ok[:length]), o_)
    hh = hashlib.md5(PAD); hh.update(o_); hh.update(struct.pack("<i", p)); hh.update(fid)
    if revision >= 4 and not encrypt_metadata:
        hh.update(b"\xff\xff\xff\xff")
    key = hh.digest()
    if revision >= 3:
        for _ in range(50):
            key = hashlib.md5(key[:length]).digest()
    key = key[:length]
    if revision == 2:
        u = rc4(key, PAD)
    else:
        u = rc4(key, hashlib.md5(PAD + fid).digest())
        for i in range(1, 20):
            u = rc4(bytes(b ^ i for b in key), u)
        u += b"\x00" * 16
    key_for = lambda n: hashlib.md5(key + struct.pack("<I", n)[:3] + b"\x00\x00" + (b"sAlT" if aes else b"")).digest()[: min(length + 5, 16)]
    if revision >= 4:
        cfm = b"AESV2" if aes else b"V2"
        enc = b"<< /Filter /Standard /V 4 /R 4 /Length %d /CF << /StdCF << /CFM /%s /AuthEvent /DocOpen /Length %d >> %s >> /StmF /StdCF /StrF /StdCF /O <%s> /U <%s> /P %d %s >>" % (
            bits, cfm, length, crypt_filters, o_.hex().encode(), u.hex().encode(), p, b"" if encrypt_metadata else b"/EncryptMetadata false")
    else:
        enc = b"<< /Filter /Standard /V %d /R %d /Length %d /O <%s> /U <%s> /P %d >>" % (1 if revision == 2 else 2, revision, bits, o_.hex().encode(), u.hex().encode(), p)
    return enc, fid, key_for, aes


def encrypted_doc(name, objs, revision=4, bits=128, aes=True, encrypt_metadata=True, plain=(), crypt_filters=b"", object_stream=()):
    """Encrypt every stream and every `estr` string of `objs`, except the objects in `plain`;
    the objects in `object_stream` go into one encrypted object stream instead."""
    import re
    enc, fid, key_for, use_aes = security_handler(name, revision, bits, aes, encrypt_metadata, crypt_filters)
    def cipher(n, data):
        k = key_for(n)
        return aes_cbc(k, data) if use_aes else rc4(k, data)
    def plain_strings(body):
        return re.sub(rb"\x01([0-9a-f]*)\x02", lambda m: b"<" + m.group(1) + b">", body)
    out = {}
    for n, body in objs.items():
        if n in object_stream:
            continue
        if n in plain:
            out[n] = plain_strings(body)
            continue
        if b"\nstream\n" in body and body.endswith(b"\nendstream"):
            head, data = body.split(b"\nstream\n", 1)
            data = data[: -len(b"\nendstream")]
            data = cipher(n, data)
            head = re.sub(rb"/Length \d+", b"/Length %d" % len(data), plain_strings(head))
            out[n] = head + b"\nstream\n" + data + b"\nendstream"
        else:
            out[n] = re.sub(rb"\x01([0-9a-f]*)\x02", lambda m: b"<" + cipher(n, bytes.fromhex(m.group(1).decode())).hex().encode() + b">", body)
    out[90] = enc
    trailer = b"/Encrypt 90 0 R /ID [<%s> <%s>]" % (fid.hex().encode(), fid.hex().encode())
    if not object_stream:
        case(name, build(out, trailer=trailer)[0])
        return
    # Objects packed into object stream 80, with a cross-reference stream.
    members = sorted(object_stream)
    bodies = [plain_strings(objs[n]) for n in members]
    header, offset = b"", 0
    for n, body in zip(members, bodies):
        header += b"%d %d " % (n, offset)
        offset += len(body) + 1
    packed = header + b"".join(body + b"\n" for body in bodies)
    data = cipher(80, packed)
    out[80] = b"<< /Type /ObjStm /N %d /First %d /Length %d >>\nstream\n" % (len(members), len(header), len(data)) + data + b"\nendstream"
    pdf = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = {}
    for n in sorted(out):
        offsets[n] = len(pdf)
        pdf += b"%d 0 obj\n" % n + out[n] + b"\nendobj\n"
    size = max(max(out), max(members)) + 2
    xref_number = size - 1
    rows = b""
    for n in range(size):
        if n == xref_number:
            rows += struct.pack(">BIH", 1, len(pdf), 0)
        elif n in offsets:
            rows += struct.pack(">BIH", 1, offsets[n], 0)
        elif n in members:
            rows += struct.pack(">BIH", 2, 80, members.index(n))
        else:
            rows += struct.pack(">BIH", 0, 0, 0)
    xref_at = len(pdf)
    pdf += b"%d 0 obj\n<< /Type /XRef /Size %d /W [1 4 2] /Root 1 0 R %s /Length %d >>\nstream\n" % (xref_number, size, trailer, len(rows)) + rows + b"\nendstream\nendobj\n"
    pdf += b"startxref\n%d\n%%%%EOF\n" % xref_at
    case(name, bytes(pdf))


def enc_page(content, resources=b"", page_extra=b"", extra=None):
    o = page_objs(content=content, resources=resources, page_extra=page_extra)
    if extra:
        o.update(extra)
    return o


T3_RES = b"/Font << /T3 9 0 R >>"
T3_OBJS = {9: t3_font(SQ), 20: b"<< /sq 21 0 R /tri 22 0 R >>", 21: stream(b"", SQUARE_D1), 22: stream(b"", TRI_D1)}
for label, kw in [("rc4-128", dict(revision=3, aes=False)), ("aes-128", dict(revision=4, aes=True)), ("aes-256", dict(revision=6))]:
    encrypted_doc(f"en-01-{label}-type3-charprocs", enc_page(b"1 0 0 rg BT /T3 40 Tf 40 300 Td (ABAB) Tj ET", T3_RES, extra=T3_OBJS), **kw)
    encrypted_doc(f"en-02-{label}-appearance-stream", enc_page(b"0.9 g 0 0 400 400 re f", HELV, page_extra=b"/Annots [30 0 R]", extra={
        30: b"<< /Type /Annot /Subtype /FreeText /Rect [40 150 360 250] /DA " + estr(b"/Helv 12 Tf 0 g") + b" /Contents " + estr(b"Encrypted contents") + b" /F 4 /AP << /N 31 0 R >> >>",
        31: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 320 100] /Resources << " + HELV + b" >>", b"0 0 0.6 rg BT /F1 24 Tf 10 40 Td (Appearance text) Tj ET")}), **kw)
    encrypted_doc(f"en-03-{label}-flate-image", enc_page(b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>", extra={
        9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode", zlib.compress(b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00"))}), **kw)
    encrypted_doc(f"en-04-{label}-object-stream", enc_page(b"0 0 1 rg 40 40 320 100 re f BT /F1 30 Tf 40 250 Td (In an object stream) Tj ET", HELV), object_stream=(2, 3), **kw)
    encrypted_doc(f"en-05-{label}-widget-value", enc_page(b"0.9 g 0 0 400 400 re f", page_extra=b"/Annots [30 0 R]", extra={
        30: b"<< /Type /Annot /Subtype /Widget /FT /Tx /T " + estr(b"field") + b" /V " + estr(b"Secret value") + b" /DA " + estr(b"/Helv 18 Tf 0 0 1 rg") + b" /Rect [40 200 360 240] /F 4 >>"}), **kw)
encrypted_doc("en-06-aes-128-identity-crypt-filter-on-one-stream", enc_page(b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={
    9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Filter [/Crypt] /DecodeParms [<< /Name /Identity >>]", b"0 0.6 0 rg 40 40 320 320 re f")}), revision=4, aes=True, plain=(9,))
encrypted_doc("en-07-aes-256-metadata-plain", {**enc_page(DRAW), 1: b"<< /Type /Catalog /Pages 2 0 R /Metadata 9 0 R >>", 9: stream(b"/Type /Metadata /Subtype /XML", b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>")}, revision=6, encrypt_metadata=False, plain=(9,))
encrypted_doc("en-08-rc4-40-strings-in-annots", enc_page(b"0.9 g 0 0 400 400 re f", page_extra=b"/Annots [30 0 R]", extra={
    30: b"<< /Type /Annot /Subtype /FreeText /Rect [40 150 360 250] /DA " + estr(b"0 0 1 rg /Helv 20 Tf") + b" /Contents " + estr(b"RC4 40-bit note") + b" /F 4 >>"}), revision=2, bits=40, aes=False)
encrypted_doc("en-09-aes-128-shading-pattern-tiling", enc_page(b"/Pattern cs /P0 scn 20 20 360 360 re f", b"/Pattern << /P0 9 0 R >>", extra={
    9: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Resources << >>", b"1 0 0 rg 0 0 20 20 re f 0 0 1 rg 20 20 20 20 re f")}), revision=4, aes=True)
encrypted_doc("en-10-aes-256-softmask-form", enc_page(b"0.9 0.6 0.1 rg 0 0 400 400 re f /G gs 0 0 1 rg 40 40 320 320 re f", b"/ExtGState << /G << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={
    9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceGray >>", b"1 g 100 100 200 200 re f")}), revision=6)

# ================================================================ round 5: incremental updates, CID fonts without
# /ToUnicode, more Type3 cases, blend modes, soft masks, annotations without appearance streams, page sizes

def r5(name, content, resources=b"", page_extra=b"", catalog_extra=b"", extra=None, media=b"[0 0 400 400]", pages_extra=b""):
    doc(name, content, resources, page_extra, catalog_extra, extra, media, pages_extra)


# ------------------------------------------------------------ incremental updates
def update(data, objs, prev, size, trailer=b"", free=(), xref=True, prev_value=None):
    """Append an incremental update holding `objs` (and free entries) to `data`."""
    out = bytearray(data)
    if not out.endswith(b"\n"):
        out += b"\n"
    offs = {}
    for n in sorted(objs):
        offs[n] = len(out)
        out += b"%d 0 obj\n" % n + objs[n] + b"\nendobj\n"
    x = len(out)
    if xref:
        out += b"xref\n0 1\n0000000000 65535 f \n"
        for n in sorted(set(offs) | set(free)):
            if n in free:
                out += b"%d 1\n0000000000 00001 f \n" % n
            else:
                out += b"%d 1\n%010d 00000 n \n" % (n, offs[n])
    out += b"trailer\n<< /Size %d /Root 1 0 R /Prev %d %s >>\nstartxref\n%d\n%%%%EOF\n" % (size, prev if prev_value is None else prev_value, trailer, x)
    return bytes(out), x


IU_BASE, _, IU_X = build(page_objs(resources=HELV))
ORANGE = stream(b"", b"1 0.5 0 rg 40 40 320 320 re f")
GREEN = stream(b"", b"0 0.6 0 rg 100 100 200 200 re f")
iu1, iu1x = update(IU_BASE, {4: ORANGE}, IU_X, 5)
case("iu-01-update-replaces-content", iu1)
case("iu-02-two-updates", update(iu1, {4: GREEN}, iu1x, 5)[0])
iu3, _ = update(IU_BASE, {3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Resources << " + HELV + b" >> /Contents 4 0 R /Rotate 90 >>"}, IU_X, 5)
case("iu-03-update-rotates-page", iu3)
case("iu-04-update-adds-annotation", update(IU_BASE, {3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Resources << " + HELV + b" >> /Contents 4 0 R /Annots [5 0 R] >>",
                                                     5: b"<< /Type /Annot /Subtype /Square /Rect [150 150 350 350] /C [0 0.6 0] /BS << /W 6 >> /F 4 >>"}, IU_X, 6)[0])
# the update frees object 4 (the content): the page draws nothing from it
case("iu-05-update-frees-content", update(IU_BASE, {3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Resources << " + HELV + b" >> /Contents [4 0 R 5 0 R] >>", 5: GREEN}, IU_X, 6, free=(4,))[0])
# /Prev of the update points into the middle of the file
case("iu-06-prev-points-into-object", update(IU_BASE, {4: ORANGE}, IU_X, 5, prev_value=IU_X - 40)[0])
# the newest xref is broken (its offset entry points at garbage), the older table is fine
bad_upd, bad_x = update(IU_BASE, {4: ORANGE}, IU_X, 5)
case("iu-07-newest-xref-entry-wrong", bad_upd[:bad_x] + bad_upd[bad_x:].replace(b"%010d 00000 n" % bad_upd.rindex(b"4 0 obj"), b"%010d 00000 n" % 3, 1))
# an update whose trailer has no /Root (it inherits it through /Prev)
iu8, _ = update(IU_BASE, {4: ORANGE}, IU_X, 5)
case("iu-08-update-trailer-without-root", iu8.replace(b"/Root 1 0 R /Prev", b"/Prev", 1))
# the update is a cross-reference stream following a classic table
def xrefstm_update(data, objs, prev, size):
    out = bytearray(data)
    offs = {}
    for n in sorted(objs):
        offs[n] = len(out)
        out += b"%d 0 obj\n" % n + objs[n] + b"\nendobj\n"
    x = len(out)
    xn = size
    offs[xn] = x
    rows = b"".join(b"\x01" + struct.pack(">I", offs[n]) + b"\x00\x00" for n in sorted(offs))
    index = b" ".join(b"%d 1" % n for n in sorted(offs))
    out += b"%d 0 obj\n<< /Type /XRef /Size %d /Index [%s] /W [1 4 2] /Root 1 0 R /Prev %d /Length %d >>\nstream\n" % (xn, xn + 1, index, prev, len(rows)) + rows + b"\nendstream\nendobj\n"
    out += b"startxref\n%d\n%%%%EOF\n" % x
    return bytes(out)
case("iu-09-xref-stream-update-on-classic", xrefstm_update(IU_BASE, {4: ORANGE}, IU_X, 5))
# a later update redefines the catalog's /Pages to a new tree with two pages
case("iu-10-update-new-page-tree", update(IU_BASE, {1: b"<< /Type /Catalog /Pages 5 0 R >>", 5: b"<< /Type /Pages /Kids [6 0 R 3 0 R] /Count 2 >>",
                                                   6: b"<< /Type /Page /Parent 5 0 R /MediaBox [0 0 300 200] /Contents 7 0 R >>", 7: GREEN,
                                                   3: b"<< /Type /Page /Parent 5 0 R /MediaBox [0 0 400 400] /Resources << " + HELV + b" >> /Contents 4 0 R >>"}, IU_X, 8)[0])
# an update appended after a file that lacks %%EOF
case("iu-11-update-after-missing-eof", update(IU_BASE.replace(b"%%EOF\n", b""), {4: ORANGE}, IU_X, 5)[0])
# update whose startxref is off by a few bytes
iu12, iu12x = update(IU_BASE, {4: ORANGE}, IU_X, 5)
case("iu-12-update-startxref-off", iu12[:iu12.rindex(b"startxref")] + b"startxref\n%d\n%%%%EOF\n" % (iu12x + 4))


# ------------------------------------------------------------ CID fonts without /ToUnicode
_cid_ttf, _ = glyph_box_font()
_cid_otf, _cid_cff = glyph_box_font(cff=True)


def cid_doc(name, cid_font, text, file_key=b"FontFile2", file_data=None, file_extra=b"", encoding=b"/Identity-H", extra=None, size=48):
    data = zlib.compress(file_data if file_data is not None else _cid_ttf)
    objs = {
        5: b"<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding " + encoding + b" /DescendantFonts [8 0 R] >>",
        6: b"<< /Type /FontDescriptor /FontName /Box /Flags 4 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /" + file_key + b" 7 0 R >>",
        7: b"<< /Filter /FlateDecode " + file_extra + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream",
        8: cid_font,
    }
    if extra:
        objs.update(extra)
    r5(name, b"BT /F1 %d Tf 40 250 Td " % size + text + b" Tj ET BT /F2 14 Tf 20 20 Td (CID reference line) Tj ET",
       b"/Font << /F1 5 0 R /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>", extra=objs)


CID2 = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R "
cid_doc("cid-01-w-array-ranges", CID2 + b"/DW 600 /W [2 [300 900] 4 6 450] /CIDToGIDMap /Identity >>", b"<00020003000400050006>")
cid_doc("cid-02-dw-missing", CID2 + b"/CIDToGIDMap /Identity >>", b"<00020003000400050006>")
gidmap = zlib.compress(b"\x00\x00" * 10 + b"\x00\x06\x00\x05\x00\x04\x00\x03\x00\x02")
cid_doc("cid-03-cidtogidmap-stream", CID2 + b"/DW 600 /CIDToGIDMap 9 0 R >>", b"<000A000B000C000D000E>", extra={9: b"<< /Filter /FlateDecode /Length %d >>\nstream\n" % len(gidmap) + gidmap + b"\nendstream"})
cid_doc("cid-04-cidtogidmap-missing", CID2 + b"/DW 600 >>", b"<00020003000400050006>")
cid_doc("cid-05-identity-v-w2", CID2 + b"/DW 600 /W2 [2 [-1000 300 880] 3 6 -800 300 880] /CIDToGIDMap /Identity >>", b"<00020003000400050006>", encoding=b"/Identity-V", size=40)
cid_doc("cid-06-identity-v-default-metrics", CID2 + b"/DW 600 /CIDToGIDMap /Identity >>", b"<00020003000400050006>", encoding=b"/Identity-V", size=40)
cmap = (b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Mixed def /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def\n"
        b"2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange\n"
        b"2 begincidrange <41> <45> 2 <8141> <8145> 2 endcidrange\nendcmap CMapName currentdict /CMap defineresource pop end end")
cid_doc("cid-07-embedded-cmap-mixed-widths", CID2 + b"/DW 600 /CIDToGIDMap /Identity >>", b"<41428143444145>", encoding=b"9 0 R", extra={9: stream(b"/Type /CMap /CMapName /Mixed /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>", cmap)})
cmap_bf = cmap.replace(b"/CMapName /Mixed def", b"/CMapName /Uses def").replace(b"2 begincodespacerange <00> <7F> <8000> <FFFF> endcodespacerange\n", b"").replace(b"2 begincidrange <41> <45> 2 <8141> <8145> 2 endcidrange", b"/Mixed usecmap 1 begincidrange <46> <46> 6 endcidrange")
cid_doc("cid-08-cmap-usecmap", CID2 + b"/DW 600 /CIDToGIDMap /Identity >>", b"<414281434446>", encoding=b"9 0 R",
        extra={9: stream(b"/Type /CMap /CMapName /Uses /UseCMap 10 0 R /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>", cmap_bf),
               10: stream(b"/Type /CMap /CMapName /Mixed /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>", cmap)})
CID0 = b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /BoxCFF /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R "
cid_doc("cid-09-cff-w-array", CID0 + b"/DW 600 /W [2 [900 300 900 300 900]] >>", b"<00020003000400050006>", file_key=b"FontFile3", file_data=_cid_cff, file_extra=b"/Subtype /CIDFontType0C")
cid_doc("cid-10-opentype-in-cidfont0", CID0 + b"/DW 600 >>", b"<00020003000400050006>", file_key=b"FontFile3", file_data=_cid_otf, file_extra=b"/Subtype /OpenType")
# not embedded: a predefined Japanese CMap
r5("cid-11-unembedded-predefined-cmap", b"BT /F1 36 Tf 40 250 Td <30423044304630483046> Tj ET BT /F1 36 Tf 40 150 Td <65E5672C8A9E> Tj ET",
   b"/Font << /F1 5 0 R >>", extra={
       5: b"<< /Type /Font /Subtype /Type0 /BaseFont /KozMinPr6N-Regular /Encoding /UniJIS-UCS2-H /DescendantFonts [8 0 R] >>",
       8: b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /KozMinPr6N-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 6 0 R /DW 1000 >>",
       6: b"<< /Type /FontDescriptor /FontName /KozMinPr6N-Regular /Flags 4 /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>"})
cid_doc("cid-12-w-array-overlapping", CID2 + b"/DW 600 /W [2 6 300 4 [1200]] /CIDToGIDMap /Identity >>", b"<00020003000400050006>")


# ------------------------------------------------------------ more Type3 cases
t3_doc("t3x-01-glyph-text-with-page-font", b"0 0 1 rg 40 300 Td (AA) Tj", {b"t": b"1000 0 d0 BT /F1 600 Tf 100 100 Td (x) Tj ET"})
t3_doc("t3x-02-d1-then-colour-ignored", b"0 0.6 0 rg 40 300 Td (AAA) Tj", {b"q": b"1000 0 0 0 800 800 d1 1 0 0 rg 0 0 800 800 re f"})
t3_doc("t3x-03-fontmatrix-translation", b"1 0 0 rg 40 300 Td (ABAB) Tj", SQ, {"matrix": b"[0.001 0 0 0.001 0.2 0.1]"})
t3_doc("t3x-04-glyph-clips", b"0 0 1 rg 40 300 Td (AA) Tj", {b"c": b"1000 0 0 0 800 800 d1 0 0 400 400 re W n 0 0 800 800 re f"})
t3_doc("t3x-05-text-clip-mode-7", b"7 Tr 40 300 Td (ABAB) Tj 0 Tr 1 0 0 rg 0 0 400 400 re f", SQ)
t3_doc("t3x-06-negative-width", b"1 0 0 rg 300 300 Td (ABAB) Tj", SQ, {"widths": [-1000, -1000]})
t3_doc("t3x-07-glyph-uses-own-type3", b"40 300 Td (AB) Tj", {b"o": b"1000 0 d0 0 0 1 rg BT /T3 0.5 Tf (B) Tj ET", b"tri": TRI_D1}, {"resources": b"/Resources << /Font << /T3 9 0 R >> >>"})
t3_doc("t3x-08-fill-and-stroke-render-mode", b"2 Tr 30 w 0 0 1 RG 1 0 0 rg 40 300 Td (AB) Tj", SQ)
t3_doc("t3x-09-text-in-pattern-colour", b"/Pattern cs /P scn 40 300 Td (ABAB) Tj", SQ, page_resources=b"/Pattern << /P 30 0 R >>",
       extra={30: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>", b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f")})
t3_doc("t3x-10-zero-font-size", b"1 0 0 rg 0 Tf 40 300 Td (AB) Tj /T3 36 Tf (AB) Tj", SQ)
t3_doc("t3x-11-word-spacing-on-code-32", b"0 0 1 rg 40 Tw 40 300 Td (A A A) Tj", {b"sq": SQUARE_D1, b"space": b"500 0 d0"}, {"encoding": b"<< /Differences [32 /space 65 /sq] >>", "first": 32, "widths": [500] + [0] * 32 + [1000]})


# ------------------------------------------------------------ blend modes
BMBG = b"1 0 0 rg 20 20 180 360 re f 0 0.7 0.2 rg 200 20 180 360 re f 0.2 0.2 0.8 rg 20 260 360 120 re f "
for mode in [b"Lighten", b"ColorBurn", b"SoftLight", b"Exclusion", b"Saturation", b"Color"]:
    r5(f"bm-{mode.decode().lower()}", BMBG + b"/G0 gs 0.9 0.8 0.1 rg 80 80 240 240 re f", b"/ExtGState << /G0 << /BM /" + mode + b" >> >>")
r5("bm-07-multiply-with-alpha", BMBG + b"/G0 gs 0.2 0.6 0.9 rg 80 80 240 240 re f", b"/ExtGState << /G0 << /BM /Multiply /ca 0.5 >> >>")
r5("bm-08-screen-on-stroke", BMBG + b"/G0 gs 0.2 0.6 0.9 RG 30 w 80 80 240 240 re S", b"/ExtGState << /G0 << /BM /Screen >> >>")
r5("bm-09-difference-on-text", BMBG + b"/G0 gs 1 1 1 rg BT /F1 90 Tf 40 160 Td (DIFF) Tj ET", HELV + b" /ExtGState << /G0 << /BM /Difference >> >>")
r5("bm-10-multiply-on-image", BMBG + b"/G0 gs q 240 0 0 240 80 80 cm /Im Do Q", b"/ExtGState << /G0 << /BM /Multiply >> >> /XObject << /Im 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8", b"\xff\xff\x00\x00\xff\xff\xff\x00\xff\x80\x80\x80")})
r5("bm-11-blend-reset-by-normal", BMBG + b"/G0 gs 0.9 0.8 0.1 rg 40 40 150 150 re f /G1 gs 0.9 0.8 0.1 rg 210 210 150 150 re f", b"/ExtGState << /G0 << /BM /Multiply >> /G1 << /BM /Normal >> >>")
r5("bm-12-blend-restored-by-Q", BMBG + b"q /G0 gs 0.9 0.8 0.1 rg 40 40 150 150 re f Q 0.9 0.8 0.1 rg 210 210 150 150 re f", b"/ExtGState << /G0 << /BM /Multiply >> >>")
r5("bm-13-nonisolated-group-multiply", BMBG + b"/Fm Do", b"/XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency >> /Resources << /ExtGState << /M << /BM /Multiply >> >> >>", b"/M gs 0.9 0.8 0.1 rg 80 80 240 240 re f")})
r5("bm-14-group-itself-blended", BMBG + b"/G0 gs /Fm Do", b"/ExtGState << /G0 << /BM /Multiply >> >> /XObject << /Fm 9 0 R >>", extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /I true >>", b"0.9 0.8 0.1 rg 80 80 240 240 re f 1 1 1 rg 160 160 80 80 re f")})


# ------------------------------------------------------------ soft masks
SMBG = b"0.9 0.6 0.1 rg 0 0 400 400 re f "
def gray_group(body, bbox=b"[0 0 400 400]", extra=b""):
    return stream(b"/Type /XObject /Subtype /Form /BBox " + bbox + b" /Group << /S /Transparency /CS /DeviceGray >> " + extra, body)
r5("sm-01-luminosity-rgb-group", SMBG + b"/G0 gs 0 0 1 rg 0 0 400 400 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency /CS /DeviceRGB >>", b"1 0 0 rg 50 50 150 300 re f 0 1 0 rg 200 50 150 300 re f")})
r5("sm-02-mask-fixed-at-gs-ctm", SMBG + b"q 0.5 0 0 0.5 0 0 cm /G0 gs Q 0 0 1 rg 0 0 400 400 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: gray_group(b"1 g 100 100 200 200 re f")})
r5("sm-03-mask-survives-ctm-change", SMBG + b"/G0 gs 0.5 0 0 0.5 0 0 cm 0 0 1 rg 0 0 800 800 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: gray_group(b"1 g 100 100 200 200 re f")})
r5("sm-04-mask-ends-at-Q", SMBG + b"q /G0 gs 0 0 1 rg 0 0 200 400 re f Q 0 0.6 0 rg 200 0 200 400 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: gray_group(b"1 g 50 50 300 300 re f")})
r5("sm-05-mask-on-image", SMBG + b"/G0 gs q 300 0 0 300 50 50 cm /Im Do Q", b"/ExtGState << /G0 << /SMask << /S /Alpha /G 9 0 R >> >> >> /XObject << /Im 10 0 R >>",
   extra={9: gray_group(b"0 g 0 0 200 400 re f"), 10: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00")})
r5("sm-06-mask-on-text", SMBG + b"/G0 gs 0 0 1 rg BT /F1 120 Tf 20 150 Td (MASK) Tj ET", HELV + b" /ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: gray_group(b"1 g 0 0 200 400 re f")})
r5("sm-07-image-smask-decode-inverted", SMBG + b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 10 0 R", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00"),
          10: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Decode [1 0]", b"\xff\x80\x40\x00")})
r5("sm-08-image-smask-other-size", SMBG + b"q 300 0 0 300 50 50 cm /Im Do Q", b"/XObject << /Im 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 10 0 R", b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00"),
          10: stream(b"/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\xff\xc0\x80\x00")})
r5("sm-09-alpha-mask-with-ca", SMBG + b"/G0 gs 0 0 1 rg 0 0 400 400 re f", b"/ExtGState << /G0 << /SMask << /S /Alpha /G 9 0 R >> >> >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >>", b"0 g 50 50 150 300 re f /H gs 200 50 150 300 re f")})
r5("sm-10-nested-masks-form", SMBG + b"/G0 gs /Fm Do", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >> /XObject << /Fm 10 0 R >>",
   extra={9: gray_group(b"1 g 0 0 400 200 re f"),
          10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] /Resources << /ExtGState << /G1 << /SMask << /S /Luminosity /G 11 0 R >> >> >> >>", b"/G1 gs 0 0 1 rg 0 0 400 400 re f"),
          11: gray_group(b"1 g 0 0 200 400 re f")})
r5("sm-11-luminosity-bc-white-tr-identity", SMBG + b"/G0 gs 0 0 1 rg 0 0 400 400 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R /BC [1] /TR /Identity >> >> >>", extra={9: gray_group(b"0 g 100 100 200 200 re f")})
r5("sm-12-mask-group-with-matrix", SMBG + b"/G0 gs 0 0 1 rg 0 0 400 400 re f", b"/ExtGState << /G0 << /SMask << /S /Luminosity /G 9 0 R >> >> >>", extra={9: gray_group(b"1 g 0 0 100 100 re f", extra=b"/Matrix [2 0 0 2 50 50]")})


# ------------------------------------------------------------ annotations without appearance streams
def na(name, annot, page_extra=b"", media=b"[0 0 400 400]"):
    r5(name, b"0.95 g 0 0 400 400 re f", HELV, page_extra=b"/Annots [9 0 R] " + page_extra, extra={9: b"<< /Type /Annot /F 4 " + annot + b" >>"}, media=media)
na("na-01-square-dashed", b"/Subtype /Square /Rect [50 50 350 350] /C [1 0 0] /BS << /W 6 /S /D /D [12 6] >>")
na("na-02-circle-border-array", b"/Subtype /Circle /Rect [50 50 350 250] /C [0 0 1] /Border [0 0 8]")
na("na-03-square-opacity", b"/Subtype /Square /Rect [50 50 350 350] /C [0 0 0] /IC [0 0.6 0] /CA 0.4 /BS << /W 10 >>")
na("na-04-line-leader", b"/Subtype /Line /Rect [40 100 360 300] /L [60 150 340 150] /LL 60 /LLE 10 /C [0 0 1] /BS << /W 3 >>")
na("na-05-polyline-arrows", b"/Subtype /PolyLine /Rect [40 40 360 360] /Vertices [60 60 200 340 340 60] /LE [/OpenArrow /ClosedArrow] /C [0.6 0 0.6] /BS << /W 4 >>")
na("na-06-underline-squiggly", b"/Subtype /Squiggly /Rect [50 180 350 220] /QuadPoints [50 220 350 220 50 180 350 180] /C [1 0 0]")
na("na-07-underline", b"/Subtype /Underline /Rect [50 180 350 220] /QuadPoints [50 220 350 220 50 180 350 180] /C [0 0 1]")
na("na-08-ink-multiple-strokes", b"/Subtype /Ink /Rect [40 40 360 360] /InkList [[50 50 200 350 350 50] [50 300 350 300]] /C [0 0.5 0] /BS << /W 5 >>")
na("na-09-stamp-without-ap", b"/Subtype /Stamp /Rect [80 150 320 250] /Name /Approved /C [1 0 0]")
na("na-10-text-comment-icon", b"/Subtype /Text /Rect [100 300 124 324] /Name /Comment /C [0 0.6 1] /Contents (note)")
na("na-11-caret", b"/Subtype /Caret /Rect [180 180 220 220] /C [0 0 1]")
na("na-12-highlight-without-quadpoints", b"/Subtype /Highlight /Rect [50 180 350 220] /C [1 1 0]")
na("na-13-square-rd", b"/Subtype /Square /Rect [50 50 350 350] /RD [40 40 40 40] /C [1 0 0] /BS << /W 6 >>")
na("na-14-circle-no-colour", b"/Subtype /Circle /Rect [50 50 350 350] /BS << /W 6 >>")
na("na-15-square-on-rotated-page", b"/Subtype /Square /Rect [50 50 250 150] /C [1 0 0] /IC [1 1 0] /BS << /W 6 >>", page_extra=b"/Rotate 90")
na("na-16-polygon-cloudy", b"/Subtype /Polygon /Rect [40 40 360 360] /Vertices [60 60 340 60 200 340] /BE << /S /C /I 1 >> /C [0 0 1] /BS << /W 3 >>")


# ------------------------------------------------------------ page sizes and boxes
PG = b"0 0 1 rg 0 0 100 100 re f 1 0 0 rg 100 100 100 100 re f BT /F1 40 Tf 20 250 Td 0 g (Page) Tj ET"
r5("pg-01-huge-14400", PG + b" 0 0.6 0 rg 7000 7000 400 400 re f", HELV, media=b"[0 0 14400 14400]")
r5("pg-02-tiny-3pt", b"1 0 0 rg 0 0 1.5 3 re f", media=b"[0 0 3 3]")
r5("pg-03-negative-origin", PG.replace(b"0 0 100 100", b"-500 -500 100 100").replace(b"100 100 100 100", b"-400 -400 100 100").replace(b"20 250 Td", b"-480 -250 Td"), HELV, media=b"[-500 -500 -100 -100]")
r5("pg-04-mediabox-inherited", PG, HELV, media=b"[0 0 400 400]", pages_extra=b"/MediaBox [0 0 300 200]")
o = page_objs(content=PG, resources=HELV)
o[3] = o[3].replace(b"/MediaBox [0 0 400 400] ", b"")
o[2] = o[2].replace(b"/Count 1", b"/Count 1 /MediaBox [0 0 300 200]")
case("pg-05-mediabox-only-on-pages", build(o)[0])
o = page_objs(content=PG, resources=HELV)
o[3] = o[3].replace(b"/MediaBox [0 0 400 400] ", b"")
case("pg-06-mediabox-missing", build(o)[0])
r5("pg-07-mediabox-reversed", PG, HELV, media=b"[400 300 0 0]")
r5("pg-08-rotate-270-offset-origin", PG.replace(b"0 0 100 100", b"100 100 100 100").replace(b"100 100 100 100 re f BT", b"200 200 100 100 re f BT").replace(b"20 250 Td", b"120 350 Td"), HELV, media=b"[100 100 500 400]", page_extra=b"/Rotate 270")
r5("pg-09-narrow-tall", b"0 0 1 rg 0 0 10 2500 re f 1 0 0 rg 10 2500 10 2500 re f", media=b"[0 0 20 5000]")
r5("pg-10-mediabox-indirect-entries", PG, HELV, media=b"[0 0 9 0 R 10 0 R]", extra={9: b"300", 10: b"250"})
r5("pg-11-mediabox-real-numbers", PG, HELV, media=b"[0.5 0.25 300.75 200.5]")
r5("pg-12-huge-beyond-limit", PG, HELV, media=b"[0 0 20000 20000]")
r5("pg-13-cropbox-inherited", PG, HELV, pages_extra=b"/CropBox [0 0 200 200]")
r5("pg-14-rotate-90-artbox-ignored", PG, HELV, page_extra=b"/Rotate 90 /ArtBox [0 0 100 100] /TrimBox [0 0 150 150] /BleedBox [0 0 50 50]")


# ------------------------------------------------------------ text state with embedded fonts
_fx_ttf = _cid_ttf
FX_WIDTHS = b"/FirstChar 32 /LastChar 69 /Widths [600 " + b"0 " * 32 + b"600 600 600 600 600]"


def fx_doc(name, content, font_dict=None, file_key=b"FontFile2", data=None, flags=32, extra=None, resources=b""):
    blob = zlib.compress(data if data is not None else _fx_ttf)
    objs = {
        5: font_dict if font_dict is not None else b"<< /Type /Font /Subtype /TrueType /BaseFont /Box " + FX_WIDTHS + b" /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
        6: b"<< /Type /FontDescriptor /FontName /Box /Flags %d /FontBBox [0 -120 1000 880] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 /" % flags + file_key + b" 7 0 R >>",
        7: b"<< /Filter /FlateDecode /Length %d >>\nstream\n" % len(blob) + blob + b"\nendstream",
    }
    if extra:
        objs.update(extra)
    r5(name, content + b" BT /F2 14 Tf 20 20 Td (text reference line) Tj ET", b"/Font << /F1 5 0 R /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> " + resources, extra=objs)


TT = b"<< /Type /Font /Subtype /TrueType /BaseFont /Box "
TT_TAIL = b" /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
fx_doc("fx-01-truetype-without-widths", b"BT /F1 40 Tf 40 250 Td (ABCDE) Tj ET", TT + TT_TAIL)
fx_doc("fx-02-widths-shorter-than-lastchar", b"BT /F1 40 Tf 40 250 Td (ABCDE) Tj ET", TT + b"/FirstChar 65 /LastChar 69 /Widths [600 600]" + TT_TAIL)
fx_doc("fx-03-firstchar-missing", b"BT /F1 40 Tf 40 250 Td (ABCDE) Tj ET", TT + b"/LastChar 69 /Widths [600 600 600 600 600]" + TT_TAIL)
fx_doc("fx-04-widths-wider-than-glyphs", b"BT /F1 40 Tf 40 250 Td (ABCDE) Tj ET", TT + b"/FirstChar 65 /LastChar 69 /Widths [1200 1200 1200 1200 1200]" + TT_TAIL)
fx_doc("fx-05-render-mode-1-stroke", b"BT 1 Tr 2 w 0 0 1 RG /F1 48 Tf 40 250 Td (ABCDE) Tj ET")
fx_doc("fx-06-render-mode-2-fill-stroke", b"BT 2 Tr 3 w 1 0 0 RG 0 0 1 rg /F1 48 Tf 40 250 Td (ABCDE) Tj ET")
fx_doc("fx-07-render-mode-3-then-0", b"BT 3 Tr /F1 48 Tf 40 250 Td (ABC) Tj 0 Tr (DE) Tj ET")
fx_doc("fx-08-render-mode-7-clip", b"BT 7 Tr /F1 60 Tf 40 250 Td (ABCDE) Tj ET 1 0 0 rg 0 0 400 400 re f")
fx_doc("fx-09-render-mode-5-stroke-clip", b"BT 5 Tr 2 w 0 0 1 RG /F1 60 Tf 40 250 Td (ABCDE) Tj ET 0 0.6 0 rg 0 0 400 400 re f")
fx_doc("fx-10-horizontal-scale-50", b"BT 50 Tz /F1 48 Tf 40 250 Td (ABCDE) Tj ET")
fx_doc("fx-11-rise", b"BT /F1 40 Tf 40 250 Td (AB) Tj 15 Ts (CD) Tj -15 Ts (E) Tj ET")
fx_doc("fx-12-char-spacing-negative", b"BT -8 Tc /F1 48 Tf 40 250 Td (ABCDE) Tj ET")
fx_doc("fx-13-word-spacing-single-byte", b"BT 30 Tw /F1 40 Tf 40 250 Td (AB CD E) Tj ET")
CIDF = b"<< /Type /Font /Subtype /Type0 /BaseFont /Box /Encoding /Identity-H /DescendantFonts [8 0 R] >>"
CIDD = {8: b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Box /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 6 0 R /DW 600 /CIDToGIDMap /Identity >>"}
fx_doc("fx-14-word-spacing-two-byte-ignored", b"BT 30 Tw /F1 40 Tf 40 250 Td <0002000300010004> Tj ET", CIDF, extra=CIDD)
fx_doc("fx-15-tj-kerning-cid", b"BT /F1 40 Tf 40 250 Td [<0002> -400 <0003> 300 <0004> -1000 <0005>] TJ ET", CIDF, extra=CIDD)
fx_doc("fx-16-negative-font-size", b"BT /F1 -40 Tf 200 250 Td (ABCDE) Tj ET")
fx_doc("fx-17-skewed-text-matrix", b"BT /F1 40 Tf 1 0 0.5 1 40 200 Tm (ABCDE) Tj ET")
fx_doc("fx-18-text-inside-clip", b"q 0 0 150 400 re W n BT /F1 48 Tf 40 250 Td (ABCDE) Tj ET Q")
fx_doc("fx-19-text-leading-quote", b"BT /F1 30 Tf 50 TL 40 300 Td (ABC) Tj (DE) ' 10 5 (AB) \" ET")
fx_doc("fx-20-cid-dw-zero", b"BT /F1 40 Tf 40 250 Td <00020003000400050006> Tj ET", CIDF,
       extra={8: CIDD[8].replace(b"/DW 600", b"/DW 0")})
fx_doc("fx-21-cid-w-missing-dw-default-1000", b"BT /F1 40 Tf 40 250 Td <00020003000400050006> Tj ET", CIDF,
       extra={8: CIDD[8].replace(b"/DW 600 ", b"")})
fx_doc("fx-22-symbolic-differences", b"BT /F1 48 Tf 40 250 Td <0102030405> Tj ET", TT + b"/FirstChar 1 /LastChar 5 /Widths [600 600 600 600 600] /Encoding << /Differences [1 /A /B /C /D /E] >> /FontDescriptor 6 0 R >>", flags=4)
fx_doc("fx-23-font-without-descriptor-flags", b"BT /F1 48 Tf 40 250 Td (ABCDE) Tj ET", flags=0)
fx_doc("fx-24-text-pattern-fill", b"/Pattern cs /P scn BT /F1 60 Tf 40 250 Td (ABCDE) Tj ET", resources=b"/Pattern << /P 9 0 R >>", extra={9: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>", b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f")})


# ------------------------------------------------------------ patterns in forms, annotations, text and strokes
CHECKER = b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>"
CHECKER_CELL = b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f"
AXIAL = b"<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 400 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >>"


def pt(name, content, patterns, extra=None, resources=b"", page_extra=b""):
    objs = {30: stream(CHECKER, CHECKER_CELL)}
    if extra:
        objs.update(extra)
    r5(name, content, HELV + b" /Pattern << " + patterns + b" >> " + resources, page_extra=page_extra, extra=objs)


FORM_PAT = b"/Resources << /Pattern << /P 30 0 R >> >>"
pt("pt-01-pattern-in-form-with-matrix", b"q 1 0 0 1 50 50 cm /Fm Do Q", b"/P 30 0 R", resources=b"/XObject << /Fm 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Matrix [2 0 0 2 0 0] " + FORM_PAT, b"/Pattern cs /P scn 0 0 140 140 re f")})
pt("pt-02-pattern-in-form-after-cm", b"/Fm Do", b"/P 30 0 R", resources=b"/XObject << /Fm 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 400 400] " + FORM_PAT, b"/Pattern cs /P scn 0.7 0.7 -0.7 0.7 200 100 cm 0 0 150 150 re f")})
pt("pt-03-pattern-set-before-cm", b"/Pattern cs /P scn 2 0 0 2 0 0 cm 20 20 150 150 re f", b"/P 30 0 R")
pt("pt-04-pattern-matrix-rotated", b"/Pattern cs /P scn 50 50 300 300 re f", b"/P 31 0 R",
   extra={31: stream(CHECKER + b" /Matrix [0.7 0.7 -0.7 0.7 200 0]", CHECKER_CELL)})
pt("pt-05-uncoloured-tiling", b"/Pattern cs /P scn 50 50 140 300 re f /Cs12 cs 0 0.6 0 /U scn 210 50 140 300 re f", b"/P 30 0 R /U 31 0 R",
   extra={31: stream(b"/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>", b"0 0 10 10 re f 10 10 10 10 re f")},
   resources=b"/ColorSpace << /Cs12 [/Pattern /DeviceRGB] >>")
pt("pt-06-tiling-overlapping-step", b"/Pattern cs /P scn 50 50 300 300 re f", b"/P 31 0 R",
   extra={31: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 30 30] /XStep 20 /YStep 20 /Resources << >>", b"1 0 0 rg 0 0 30 30 re f 0 0 1 rg 5 5 10 10 re f")})
pt("pt-07-tiling-negative-step", b"/Pattern cs /P scn 50 50 300 300 re f", b"/P 31 0 R",
   extra={31: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 20 20] /XStep -20 /YStep -20 /Resources << >>", CHECKER_CELL)})
pt("pt-08-shading-pattern-text-fill", b"/Pattern cs /S scn BT /F1 72 Tf 30 200 Td (Shade) Tj ET", b"/S << /PatternType 2 /Shading " + AXIAL + b" >>")
pt("pt-09-shading-pattern-stroke", b"/Pattern CS /S SCN 20 w 60 60 280 280 re S", b"/S << /PatternType 2 /Shading " + AXIAL + b" >>")
pt("pt-10-tiling-text-fill-helvetica", b"/Pattern cs /P scn BT /F1 90 Tf 30 180 Td (Tile) Tj ET", b"/P 30 0 R")
pt("pt-11-tiling-stroke-text", b"/Pattern CS /P SCN 3 w BT 1 Tr /F1 90 Tf 30 180 Td (Tile) Tj ET", b"/P 30 0 R")
pt("pt-12-pattern-in-annotation-appearance", b"0.95 g 0 0 400 400 re f", b"/P 30 0 R", page_extra=b"/Annots [9 0 R]",
   extra={9: b"<< /Type /Annot /Subtype /Square /F 4 /Rect [100 100 300 300] /AP << /N 10 0 R >> >>",
          10: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] " + FORM_PAT, b"/Pattern cs /P scn 0 0 200 200 re f")})
pt("pt-13-nested-pattern-cell", b"/Pattern cs /Outer scn 50 50 300 300 re f", b"/Outer 31 0 R",
   extra={31: stream(b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 80 80] /XStep 80 /YStep 80 /Resources << /Pattern << /P 30 0 R >> >>", b"/Pattern cs /P scn 0 0 60 60 re f")})
pt("pt-14-shading-pattern-with-background", b"/Pattern cs /S scn 50 50 300 300 re f", b"/S << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Background [0 1 0] /Coords [150 0 250 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [false false] >> >>")
pt("pt-15-shading-pattern-matrix-in-form", b"q 1 0 0 1 40 40 cm /Fm Do Q", b"", resources=b"/XObject << /Fm 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Matrix [1 0 0 1 20 20] /Resources << /Pattern << /S << /PatternType 2 /Matrix [1 0 0 1 50 0] /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >> >>", b"/Pattern cs /S scn 0 0 300 300 re f")})
pt("pt-16-pattern-on-rotated-page", b"/Pattern cs /P scn 50 50 300 150 re f", b"/P 30 0 R", page_extra=b"/Rotate 90")


# ------------------------------------------------------------ operators with too many or too few operands
OPS = b"0.9 g 0 0 400 400 re f "
r5("op-01-cm-seven-operands", OPS + b"0 0 1 rg 9 1 0 0 1 100 100 cm 0 0 100 100 re f", HELV)
r5("op-02-rg-four-operands", OPS + b"1 0 0 1 rg 50 50 300 300 re f", HELV)
r5("op-03-rg-two-operands", OPS + b"0 0 1 rg 1 0 rg 50 50 300 300 re f", HELV)
r5("op-04-re-three-operands", OPS + b"0 0 1 rg 50 50 300 re 100 100 50 50 re f", HELV)
r5("op-05-td-three-operands", OPS + b"BT /F1 30 Tf 0 50 300 Td (Three) Tj ET", HELV)
r5("op-06-w-two-operands", OPS + b"0 0 1 RG 30 2 w 50 200 m 350 200 l S", HELV)
r5("op-07-m-four-operands", OPS + b"0 0 1 RG 6 w 300 300 50 50 m 350 350 l S", HELV)
r5("op-08-rg-string-operand", OPS + b"0 0 1 rg 1 (x) 0 rg 50 50 300 300 re f", HELV)
r5("op-09-rg-leading-string", OPS + b"0 0 1 rg (x) 1 0 0 rg 50 50 300 300 re f", HELV)
r5("op-10-tj-number-operand", OPS + b"BT /F1 30 Tf 50 200 Td 5 Tj (After) Tj ET", HELV)
r5("op-11-tf-three-operands", OPS + b"BT /F1 /F1 40 Tf 50 200 Td (Font) Tj ET", HELV)
r5("op-12-k-five-operands", OPS + b"0 1 0 0 1 k 50 50 300 300 re f", HELV)


# ------------------------------------------------------------ image samples, decode arrays and colour spaces
def im(name, dictionary, data, content=b"q 300 0 0 300 50 50 cm /Im Do Q", extra=None, resources=b""):
    objs = {9: stream(b"/Type /XObject /Subtype /Image " + dictionary, data)}
    if extra:
        objs.update(extra)
    r5(name, b"0.85 g 0 0 400 400 re f " + content, b"/XObject << /Im 9 0 R >> " + resources, extra=objs)


def grid(w, h, pixel):
    return b"".join(pixel(x, y) for y in range(h) for x in range(w))


def pack(values, bits, w):
    """Pack rows of `bits`-bit samples, each row padded to a byte."""
    out = bytearray()
    for row in range(len(values) // w):
        acc = 0
        n = 0
        for v in values[row * w:(row + 1) * w]:
            acc = (acc << bits) | v
            n += bits
            while n >= 8:
                n -= 8
                out.append((acc >> n) & 0xFF)
        if n:
            out.append((acc << (8 - n)) & 0xFF)
    return bytes(out)


RGB4 = lambda x, y: [b"\xff\x00\x00", b"\x00\xff\x00", b"\x00\x00\xff", b"\xff\xff\x00"][(x + y) % 4]
im("im-01-rgb-16-bit", b"/Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 16",
   grid(4, 4, lambda x, y: b"".join(bytes([c, 0x80]) for c in RGB4(x, y))))
im("im-02-smask-matte", b"/Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 10 0 R",
   b"\x80\x00\x00\x00\x00\x80",
   extra={10: stream(b"/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Matte [0 0 0]", b"\x80\x80")})
im("im-03-indexed-lookup-short", b"/Width 4 /Height 1 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff00>] /BitsPerComponent 8", b"\x00\x01\x02\x03")
im("im-04-rgb-decode-inverted", b"/Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Decode [1 0 1 0 1 0]", grid(4, 4, RGB4))
im("im-05-imagemask-decode-inverted", b"/Width 4 /Height 4 /ImageMask true /BitsPerComponent 1 /Decode [1 0]",
   pack([(x + y) % 2 for y in range(4) for x in range(4)], 1, 4), content=b"0 0 1 rg q 300 0 0 300 50 50 cm /Im Do Q")
im("im-06-gray-1-bit-decode", b"/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Decode [1 0]",
   pack([(x // 2 + y // 2) % 2 for y in range(8) for x in range(8)], 1, 8))
im("im-07-gray-4-bit", b"/Width 16 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 4", pack(list(range(16)), 4, 16))
im("im-08-indexed-2-bit", b"/Width 4 /Height 2 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /BitsPerComponent 2",
   pack([0, 1, 2, 3, 3, 2, 1, 0], 2, 4))
im("im-09-flipped-matrix", b"/Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8", grid(4, 4, lambda x, y: RGB4(x, 0) if y == 0 else b"\x40\x40\x40"),
   content=b"q 300 0 0 -300 50 350 cm /Im Do Q")
im("im-10-data-truncated", b"/Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8", grid(4, 2, RGB4))
im("im-11-cmyk", b"/Width 4 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8", b"\xff\x00\x00\x00\x00\xff\x00\x00\x00\x00\xff\x00\x00\x00\x00\x80")
im("im-12-lab", b"/Width 3 /Height 1 /ColorSpace [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] /BitsPerComponent 8", b"\x80\xff\x80\x80\x80\x00\xff\x80\x80")
im("im-13-calrgb", b"/Width 4 /Height 4 /ColorSpace [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] /BitsPerComponent 8", grid(4, 4, RGB4))
im("im-14-indexed-decode", b"/Width 4 /Height 1 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /BitsPerComponent 8 /Decode [3 0]", b"\x00\x01\x02\x03")
im("im-15-smask-higher-resolution", b"/Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 10 0 R", b"\xff\x00\x00\x00\x00\xff\x00\xff\x00\xff\xff\x00",
   extra={10: stream(b"/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8", grid(8, 8, lambda x, y: b"\xff" if (x + y) % 2 else b"\x00"))})
im("im-16-color-key-indexed", b"/Width 4 /Height 1 /ColorSpace [/Indexed /DeviceRGB 3 <ff000000ff000000ffffff00>] /BitsPerComponent 8 /Mask [1 2]", b"\x00\x01\x02\x03")
im("im-17-separation-image", b"/Width 4 /Height 1 /ColorSpace [/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.8 0 0.4] /N 1 >>] /BitsPerComponent 8", b"\x00\x55\xaa\xff")
im("im-18-iccbased-bad-profile", b"/Width 4 /Height 4 /ColorSpace [/ICCBased 10 0 R] /BitsPerComponent 8", grid(4, 4, RGB4),
   extra={10: stream(b"/N 3 /Alternate /DeviceRGB", b"not an icc profile")})


# ------------------------------------------------------------ more annotation properties without appearance streams
na("nb-01-polygon-interior", b"/Subtype /Polygon /Rect [40 40 360 360] /Vertices [60 60 200 340 340 60] /C [0 0 1] /IC [1 1 0] /BS << /W 4 >>")
na("nb-02-line-closed-arrow-interior", b"/Subtype /Line /Rect [40 100 360 300] /L [60 200 340 200] /LE [/ClosedArrow /Circle] /IC [0 1 0] /C [1 0 0] /BS << /W 4 >>")
na("nb-03-square-zero-border", b"/Subtype /Square /Rect [50 50 350 350] /C [1 0 0] /IC [0 0 1] /BS << /W 0 >>")
na("nb-04-square-border-array-zero", b"/Subtype /Square /Rect [50 50 350 350] /C [1 0 0] /IC [0 0 1] /Border [0 0 0]")
na("nb-05-ink-opacity", b"/Subtype /Ink /Rect [40 40 360 360] /InkList [[50 50 350 350] [50 350 350 50]] /C [0 0 1] /CA 0.4 /BS << /W 20 >>")
na("nb-06-highlight-opacity", b"/Subtype /Highlight /Rect [50 180 350 220] /QuadPoints [50 220 350 220 50 180 350 180] /C [1 1 0] /CA 0.5")
na("nb-07-strikeout", b"/Subtype /StrikeOut /Rect [50 180 350 220] /QuadPoints [50 220 350 220 50 180 350 180] /C [1 0 0]")
na("nb-08-square-cmyk-colour", b"/Subtype /Square /Rect [50 50 350 350] /C [0 1 1 0] /IC [0.2 0 0 0] /BS << /W 6 >>")
na("nb-09-circle-gray-colour", b"/Subtype /Circle /Rect [50 50 350 350] /C [0.5] /IC [0.9] /BS << /W 6 >>")
na("nb-10-text-icon-note", b"/Subtype /Text /Rect [100 300 124 324] /Name /Note /C [1 1 0]")
na("nb-11-text-icon-key", b"/Subtype /Text /Rect [100 300 124 324] /Name /Key /C [1 0.5 0]")
na("nb-12-freetext-da-colour-align", b"/Subtype /FreeText /Rect [50 150 350 250] /Contents (Centred red) /DA (1 0 0 rg /Helv 20 Tf) /Q 1")
na("nb-13-freetext-border-zero", b"/Subtype /FreeText /Rect [50 150 350 250] /Contents (No border) /DA (0 0 1 rg /Helv 20 Tf) /BS << /W 0 >>")
na("nb-14-line-dashed", b"/Subtype /Line /Rect [40 100 360 300] /L [60 200 340 200] /C [0 0 1] /BS << /W 6 /S /D /D [20 10] >>")
na("nb-15-polyline-butt-square-ends", b"/Subtype /PolyLine /Rect [40 40 360 360] /Vertices [60 60 200 340 340 60] /LE [/Square /Butt] /IC [1 0 1] /C [0 0 0] /BS << /W 3 >>")
na("nb-16-duplicate-flags-key", b"/Subtype /Square /Rect [50 50 350 350] /C [1 0 0] /F 2")


# ------------------------------------------------------------ path and graphics-state edge cases
GX = b"0.9 g 0 0 400 400 re f 0 0 1 RG 0 0 1 rg "
r5("gx-01-zero-width-line", GX + b"0 w 50 200 m 350 200 l S 50 210 m 350 260 l S", HELV)
r5("gx-02-round-cap-dots", GX + b"20 w 1 J 100 200 m 100 200 l S 200 200 m h S 300 200 m 300 200 l S", HELV)
r5("gx-03-square-cap-zero-length", GX + b"20 w 2 J 100 200 m 100 200 l S 300 200 m 300 200 l S", HELV)
r5("gx-04-dash-all-zero", GX + b"6 w [0 0] 0 d 50 200 m 350 200 l S", HELV)
r5("gx-05-dash-negative-phase", GX + b"6 w [30 10] -15 d 50 200 m 350 200 l S", HELV)
r5("gx-06-dash-odd-count", GX + b"6 w [30] 0 d 50 200 m 350 200 l S [30 10 5] 0 d 50 250 m 350 250 l S", HELV)
r5("gx-07-miter-limit-below-one", GX + b"12 w 0.5 M 50 100 m 200 300 l 350 100 l S", HELV)
r5("gx-08-re-negative-size", GX + b"300 300 -200 -150 re f", HELV)
r5("gx-09-clip-without-path", GX + b"q W n 1 0 0 rg 50 50 300 300 re f Q", HELV)
r5("gx-10-clip-even-odd", GX + b"q 50 50 300 300 re 100 100 200 200 re W* n 1 0 0 rg 0 0 400 400 re f Q", HELV)
r5("gx-11-clip-zero-area", GX + b"q 100 100 0 200 re W n 1 0 0 rg 0 0 400 400 re f Q 50 50 40 40 re f", HELV)
r5("gx-12-fill-open-subpaths", GX + b"50 50 m 200 350 l 350 50 l 100 300 m 300 300 l 200 100 l f", HELV)
r5("gx-13-stroke-after-close-and-move", GX + b"8 w 50 50 m 150 50 l 150 150 l h 250 250 m S", HELV)
r5("gx-14-form-without-resources", GX + b"q 1 0 0 1 50 50 cm /Fm Do Q", HELV + b" /XObject << /Fm 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"BT /F1 30 Tf 10 100 Td (Inherited) Tj ET")})
r5("gx-15-form-singular-matrix", GX + b"/Fm Do 50 50 40 40 re f", HELV + b" /XObject << /Fm 9 0 R >>",
   extra={9: stream(b"/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Matrix [0 0 0 0 0 0]", b"1 0 0 rg 0 0 300 300 re f")})
r5("gx-16-cm-singular-then-restore", GX + b"q 0 0 0 0 0 0 cm 1 0 0 rg 0 0 400 400 re f Q 50 50 40 40 re f", HELV)


print("wrote", len(list(OUT.glob("*.pdf"))))
