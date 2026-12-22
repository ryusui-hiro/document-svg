#!/usr/bin/env python3
"""Measure how accurately `docsvg prompt --mode text` reads documents.

    python3 scripts/benchmark-accuracy.py --docsvg target/release/docsvg
    python3 scripts/benchmark-accuracy.py --before OLD --after NEW --json out.json

Every input is generated here, with its ground truth, so the score says what
a model receives from docsvg and not how good a hand-picked file is. Nothing
is downloaded. The inputs cover what decides whether an answer is right:

  text      words of the document that reach the output (multiset recall)
  words     words that arrive whole on one line, not split across lines
  numbers   figures as shown (1,234.50, 5.25%, (1,500)), whole on one line
  order     blocks in reading order, each read straight after the one before
  rows      table rows whose cells share one line of text, left to right
  struck    struck-through text marked as struck (and nothing else marked)

A metric is scored only for cases whose truth has something to measure.
`--keep DIR` writes the generated inputs there for inspection.
"""
import argparse
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib


# ---------------------------------------------------------------- truth

class Case:
    def __init__(self, name, filename, use, data, blocks=(), numbers=(), rows=(),
                 struck=(), unstruck=()):
        self.name = name
        self.filename = filename
        self.use = use
        self.data = data
        # Runs of text that must be read one straight after another. A plain
        # list is one run; a list of lists is several (a table between them).
        blocks = list(blocks)
        self.blocks = blocks if blocks and isinstance(blocks[0], list) else [blocks]
        self.numbers = list(numbers)      # figures as displayed
        self.rows = [list(row) for row in rows]
        self.struck = list(struck)        # strings drawn struck through
        self.unstruck = list(unstruck)    # look-alikes that must stay unmarked


# ---------------------------------------------------------------- PDF

def block_font():
    """A TrueType font made here, so nothing is downloaded: every glyph is a
    block, with Helvetica's advance and side bearings of about 7% of it, as
    the letters of a proportional font have. The converter draws its text as
    outlines, as it does any embedded font no browser has."""
    glyphs = [b'']  # .notdef, empty
    metrics = [(500, 0)]
    for code in range(32, 127):
        advance = HELVETICA[code - 32]
        if code == 32:
            glyphs.append(b''); metrics.append((advance, 0)); continue
        bearing = max(20, advance * 7 // 100)
        x0, x1, y0, y1 = bearing, advance - bearing, 0, 520 if chr(code).islower() else 720
        points = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)]
        data = struct.pack('>hhhhh', 1, x0, y0, x1, y1) + struct.pack('>H', 3)
        data += struct.pack('>H', 0) + bytes([1] * 4)
        previous = 0
        xs = []
        for x, _ in points:
            xs.append(x - previous); previous = x
        previous = 0
        ys = []
        for _, y in points:
            ys.append(y - previous); previous = y
        data += b''.join(struct.pack('>h', v) for v in xs) + b''.join(struct.pack('>h', v) for v in ys)
        if len(data) % 2: data += b'\0'
        glyphs.append(data); metrics.append((advance, x0))
    count = len(glyphs)
    glyf = b''.join(glyphs)
    offsets = [0]
    for g in glyphs: offsets.append(offsets[-1] + len(g))
    loca = b''.join(struct.pack('>I', o) for o in offsets)
    hmtx = b''.join(struct.pack('>Hh', a, l) for a, l in metrics)
    head = struct.pack('>IIIIHHqqhhhhHHhhh', 0x00010000, 0x00010000, 0, 0x5F0F3CF5, 0, 1000, 0, 0,
                       0, -200, 1000, 800, 0, 8, 2, 1, 0)
    hhea = struct.pack('>Ihhh' 'Hhhh' 'hhh' 'hhhhh' 'H', 0x00010000, 800, -200, 0, 1100, 0, 0, 1000,
                       1, 0, 0, 0, 0, 0, 0, 0, count)
    maxp = struct.pack('>IHHHHHHHHHHHHHH', 0x00010000, count, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0)
    # cmap format 4, (3,1): U+0020..U+007E -> glyphs 1..95
    seg = [(32, 126, 1 - 32), (0xFFFF, 0xFFFF, 1)]
    segx2 = len(seg) * 2
    sub = struct.pack('>HHHHHHH', 4, 0, 0, segx2, 2, 0, 2)
    sub += b''.join(struct.pack('>H', e) for _, e, _ in seg) + b'\0\0'
    sub += b''.join(struct.pack('>H', s) for s, _, _ in seg)
    sub += b''.join(struct.pack('>h', d) for _, _, d in seg)
    sub += b''.join(struct.pack('>H', 0) for _ in seg)
    sub = sub[:2] + struct.pack('>H', len(sub)) + sub[4:]
    cmap = struct.pack('>HHHHI', 0, 1, 3, 1, 12) + sub
    post = struct.pack('>IIhhIIIII', 0x00030000, 0, -100, 50, 0, 0, 0, 0, 0)
    tables = {b'cmap': cmap, b'glyf': glyf, b'head': head, b'hhea': hhea, b'hmtx': hmtx,
              b'loca': loca, b'maxp': maxp, b'post': post}
    tags = sorted(tables)
    out = struct.pack('>IHHHH', 0x00010000, len(tags), 128, 3, len(tags) * 16 - 128)
    offset = 12 + 16 * len(tags)
    directory, body = b'', b''
    for tag in tags:
        data = tables[tag]
        padded = data + b'\0' * (-len(data) % 4)
        checksum = sum(struct.unpack('>%dI' % (len(padded) // 4), padded)) & 0xFFFFFFFF
        directory += tag + struct.pack('>III', checksum, offset + len(body), len(data))
        body += padded
    return out + directory + body


def pdf_bytes(pages, width=612, height=792):
    """pages: content streams. Helvetica as /F1, no embedded font, and an
    embedded font as /F2, the way most PDFs carry their fonts: a family no
    browser has, so its glyphs are drawn as outlines."""
    objects = []

    def add(body):
        objects.append(body if isinstance(body, bytes) else body.encode('latin-1'))
        return len(objects)

    font = add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>')
    program = block_font()
    font_file = add(f'<< /Length {len(program)} /Length1 {len(program)} >>\nstream\n'.encode()
                    + program + b'\nendstream')
    descriptor = add('<< /Type /FontDescriptor /FontName /BMKAAA+BlockSans /Flags 32 '
                     '/FontBBox [0 -200 1000 800] /Ascent 800 /Descent -200 /CapHeight 720 '
                     f'/ItalicAngle 0 /StemV 80 /FontFile2 {font_file} 0 R >>')
    embedded = add('<< /Type /Font /Subtype /TrueType /BaseFont /BMKAAA+BlockSans /FirstChar 32 '
                   f'/LastChar 126 /Widths [{" ".join(map(str, HELVETICA))}] '
                   f'/FontDescriptor {descriptor} 0 R /Encoding /WinAnsiEncoding >>')
    pages_number = add(b'')  # filled below
    kids = []
    for content in pages:
        data = zlib.compress(content.encode('latin-1'))
        stream = add(f'<< /Length {len(data)} /Filter /FlateDecode >>\nstream\n'.encode()
                     + data + b'\nendstream')
        kids.append(add(f'<< /Type /Page /Parent {pages_number} 0 R /MediaBox [0 0 {width} {height}] '
                        f'/Resources << /Font << /F1 {font} 0 R /F2 {embedded} 0 R >> >> /Contents {stream} 0 R >>'))
    objects[pages_number - 1] = (f'<< /Type /Pages /Kids [{" ".join(f"{k} 0 R" for k in kids)}] '
                                 f'/Count {len(kids)} >>').encode()
    root = add(f'<< /Type /Catalog /Pages {pages_number} 0 R >>')
    out = bytearray(b'%PDF-1.7\n')
    offsets = []
    for index, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f'{index} 0 obj\n'.encode() + body + b'\nendobj\n'
    xref = len(out)
    out += f'xref\n0 {len(objects) + 1}\n0000000000 65535 f \n'.encode()
    for offset in offsets:
        out += f'{offset:010d} 00000 n \n'.encode()
    out += (f'trailer\n<< /Size {len(objects) + 1} /Root {root} 0 R >>\n'
            f'startxref\n{xref}\n%%EOF\n').encode()
    return bytes(out)


def pdf_escape(text):
    return text.replace('\\', '\\\\').replace('(', '\\(').replace(')', '\\)')


def text_at(x, y, text, size=10):
    return f'BT /F1 {size} Tf 1 0 0 1 {x} {y} Tm ({pdf_escape(text)}) Tj ET\n'


# Helvetica advances of U+0020 to U+007E in thousandths of an em (the
# standard 14 font metrics), so placed glyphs sit where a PDF writer puts them.
HELVETICA = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667,
    722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611,
    722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278,
    556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500,
    500, 500, 334, 260, 334, 584,
]


def helvetica_width(text, size):
    return sum(HELVETICA[ord(c) - 32] if ' ' <= c <= '~' else 556 for c in text) * size / 1000


LEFT = [
    'Revenue grew in every region during the year.',
    'Europe led with steady renewals from large customers.',
    'Asia added three new distribution partners.',
    'Costs stayed flat while headcount rose slightly.',
    'The board approved the expansion plan in March.',
]
RIGHT = [
    'Next year the team will open an office in Lyon.',
    'Hiring focuses on support and field engineering.',
    'Capital spending is limited to existing projects.',
    'A new pricing model starts in the second quarter.',
    'Risks include currency swings and slower demand.',
]


def pdf_two_column():
    content = text_at(72, 730, 'Annual Review of Operations', 16)
    for index, (left, right) in enumerate(zip(LEFT, RIGHT)):
        # 9 pt type with an 18 pt gutter, as in a two-column paper.
        y = 690 - index * 11
        content += text_at(72, y, left, 9) + text_at(336, y, right, 9)
    return Case('pdf-two-column', 'two-column.pdf', 'LLM input, RAG',
                pdf_bytes([content]),
                blocks=['Annual Review of Operations', *LEFT, *RIGHT])


TABLE = [
    ['Region', 'Units', 'Revenue', 'Change'],
    ['North', '1,204', '1,234.50', '5.25%'],
    ['South', '987', '(1,500.00)', '-2.10%'],
    ['East', '12,045', '98,765.43', '12.00%'],
    ['West', '0', '2,05', '0.50%'],
]


def pdf_table():
    content = text_at(72, 730, 'Sales by region', 14)
    lefts = [72, 180, 280, 400]
    rights = [170, 270, 390, 500]
    top = 712
    for row_index, row in enumerate(TABLE):
        y = top - 16 - row_index * 20
        for column, cell in enumerate(row):
            if column == 0:
                content += text_at(lefts[0] + 4, y, cell)
            else:
                content += text_at(rights[column] - 4 - helvetica_width(cell, 10), y, cell)
    content += '0.5 w\n'
    for row_index in range(len(TABLE) + 1):
        y = top - row_index * 20 - 0
        content += f'72 {y + 0} m 500 {y + 0} l S\n'
    for x in [72, 170, 270, 390, 500]:
        content += f'{x} {top} m {x} {top - 20 * len(TABLE)} l S\n'
    numbers = [cell for row in TABLE[1:] for cell in row[1:]]
    return Case('pdf-table', 'table.pdf', 'tables, figures', pdf_bytes([content]),
                blocks=['Sales by region'], numbers=numbers, rows=TABLE)


def pdf_kerned():
    """Text the way word processors write it: kerning inside words in TJ
    arrays, and one glyph per show operator for spaced-out labels."""
    content = 'BT /F1 11 Tf 1 0 0 1 72 720 Tm '
    content += '[(The total f) 20 (ell to ) -20 (1,204 units in W) 60 (ave 2.) ] TJ ET\n'
    content += 'BT /F1 11 Tf 1 0 0 1 72 700 Tm '
    content += '[(Invoice) -280 (number) -280 (INV-2026-0412)] TJ ET\n'
    # Characters placed one by one, as some exporters do.
    x = 72.0
    for char in 'Balance due 3,480.00 EUR':
        content += f'BT /F1 11 Tf 1 0 0 1 {x:.2f} 680 Tm ({pdf_escape(char)}) Tj ET\n'
        x += helvetica_width(char, 11)
    return Case('pdf-kerned', 'kerned.pdf', 'LLM input, evidence', pdf_bytes([content]),
                blocks=['The total fell to 1,204 units in Wave 2.',
                        'Invoice number INV-2026-0412', 'Balance due 3,480.00 EUR'],
                numbers=['1,204', 'INV-2026-0412', '3,480.00'])


PARAGRAPH = [
    'We measured the response of the sensor at 25 temperatures',
    'between -40 and 85 degrees, and the error stayed below 0.8%',
    'in every run except the coldest, where it reached 1.35%.',
]


def tj_array(text):
    """A TJ array the way TeX writes one: a kerning pair inside most words
    and the word spaces stretched by positioning, not by space glyphs."""
    parts = []
    for word in text.split(' '):
        if len(word) > 3:
            parts.append(f'({pdf_escape(word[:2])}) 15 ({pdf_escape(word[2:])})')
        else:
            parts.append(f'({pdf_escape(word)})')
    return '[' + ' -333 '.join(parts) + '] TJ'


def pdf_paragraph():
    content = ''
    for index, line in enumerate(PARAGRAPH):
        content += f'BT /F1 10 Tf 1 0 0 1 72 {700 - index * 12} Tm {tj_array(line)} ET\n'
    return Case('pdf-paragraph', 'paragraph.pdf', 'LLM input, RAG, evidence', pdf_bytes([content]),
                blocks=PARAGRAPH, numbers=['25', '-40', '85', '0.8%', '1.35%'])


EMBEDDED_LINES = [
    'Samples from 14 wells were tested in June, and 12 of them met the limit.',
    'Median nitrate was 3.75 mg/L across 1,204 readings from the field.',
    'The two wells over the limit lie downhill of the old quarry.',
]


def pdf_embedded():
    """Text in an embedded font, as nearly every PDF from an office suite or
    TeX is: a heading placed one glyph at a time and lines with kerning in
    TJ arrays. The converter draws these glyphs as outlines."""
    content = ''
    x = 72.0
    for char in 'Field Report on Water Quality':
        content += f'BT /F2 16 Tf 1 0 0 1 {x:.2f} 730 Tm ({pdf_escape(char)}) Tj ET\n'
        x += helvetica_width(char, 16)
    for index, line in enumerate(EMBEDDED_LINES):
        content += f'BT /F2 9 Tf 1 0 0 1 72 {700 - index * 12} Tm {tj_array(line)} ET\n'
    return Case('pdf-embedded-font', 'embedded-font.pdf', 'LLM input, RAG, evidence',
                pdf_bytes([content]),
                blocks=['Field Report on Water Quality', *EMBEDDED_LINES],
                numbers=['14', '12', '3.75', '1,204'])


WRAPPED = [
    ['Risk', 'Impact', 'Mitigation'],
    ['Supplier delay', 'Shipments to the northern region could slip by up to three weeks in winter.',
     'Keep a second supplier on standby and order fuel two weeks early.'],
    ['Currency swings', 'A 10% fall in the yen would raise import costs by about 310,000 a year.',
     'Hedge half of the expected exposure each quarter.'],
    ['Staff turnover', 'Losing senior drivers slows onboarding and raises overtime.',
     'Offer retention bonuses after eighteen months.'],
]


def wrap(text, width, size):
    lines, line = [], ''
    for word in text.split():
        trial = f'{line} {word}'.strip()
        if line and helvetica_width(trial, size) > width:
            lines.append(line)
            line = word
        else:
            line = trial
    return lines + [line]


def pdf_wrapped_table():
    """A ruled table whose cells wrap their text, as a report's risk register
    or a contract's schedule does: each cell must be read whole, in its row."""
    content = text_at(72, 730, 'Operating hazards and responses', 14)
    lefts, width, size, leading = [72, 200, 360, 520], [120, 152, 152], 10, 12
    top = 712
    content += '0.5 w\n'
    rules = [top]
    y = top
    for row in WRAPPED:
        wrapped = [wrap(cell, width[column] - 8, size) for column, cell in enumerate(row)]
        for column, cell_lines in enumerate(wrapped):
            for index, line in enumerate(cell_lines):
                content += text_at(lefts[column] + 4, y - 14 - index * leading, line, size)
        y -= 8 + leading * max(map(len, wrapped))
        rules.append(y)
    for rule in rules:
        content += f'72 {rule} m 520 {rule} l S\n'
    for x in lefts:
        content += f'{x} {top} m {x} {y} l S\n'
    return Case('pdf-wrapped-table', 'wrapped-table.pdf', 'tables, evidence', pdf_bytes([content]),
                blocks=['Operating hazards and responses', *(cell for row in WRAPPED for cell in row)])


def pdf_struck():
    content = text_at(72, 730, 'Correction notice', 14)
    old, new = '1,200,000', '1,350,000'
    content += text_at(72, 700, 'Contract amount:')
    content += text_at(160, 700, old)
    content += text_at(220, 700, new)
    width = helvetica_width(old, 10)
    # A separate stroke through the middle of the old figure.
    content += f'0.8 w 1 0 0 RG {159} {703.4} m {161 + width:.2f} {703.4} l S 0 0 0 RG\n'
    # Controls: an underline, and a table rule just above a line of text.
    content += text_at(72, 670, 'Due date:') + text_at(160, 670, '2026-04-01')
    content += f'0.6 w 160 668 m {160 + helvetica_width("2026-04-01", 10):.2f} 668 l S\n'
    content += text_at(72, 640, 'Paid to date:') + text_at(160, 640, '600,000')
    content += '0.5 w 72 652 m 300 652 l S\n'
    return Case('pdf-struck', 'struck.pdf', 'evidence checking', pdf_bytes([content]),
                blocks=['Correction notice', 'Contract amount: 1,200,000 1,350,000',
                        'Due date: 2026-04-01', 'Paid to date: 600,000'],
                numbers=[old, new, '2026-04-01', '600,000'],
                struck=[old], unstruck=[new, '2026-04-01', '600,000'])


# ---------------------------------------------------------------- OOXML

def docx_run(text, strike=False, bold=False, size=None):
    props = ''
    if bold:
        props += '<w:b/>'
    if strike:
        props += '<w:strike/>'
    if size:
        props += f'<w:sz w:val="{size}"/>'
    rpr = f'<w:rPr>{props}</w:rPr>' if props else ''
    return f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>'


def docx_paragraph(*runs):
    return '<w:p>' + ''.join(runs) + '</w:p>'


def zip_bytes(files):
    import io
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, 'w', zipfile.ZIP_DEFLATED) as archive:
        for name, body in files.items():
            archive.writestr(name, body)
    return buffer.getvalue()


W = 'http://schemas.openxmlformats.org/wordprocessingml/2006/main'
R = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships'


def docx_report():
    paragraphs = [
        docx_paragraph(docx_run('Quarterly Report', bold=True, size=32)),
        docx_paragraph(docx_run('Sales rose in the third quarter thanks to renewals.')),
        docx_paragraph(docx_run('The approved budget is '), docx_run('4,800,000', strike=True),
                       docx_run(' '), docx_run('5,100,000'), docx_run(' yen.')),
    ]
    rows = [['Item', 'Q2', 'Q3'], ['Licences', '1,020', '1,310'], ['Services', '480', '455'],
            ['Margin', '41.5%', '43.0%']]
    table = '<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblBorders>' + ''.join(
        f'<w:{side} w:val="single" w:sz="4"/>' for side in
        ['top', 'left', 'bottom', 'right', 'insideH', 'insideV']) + '</w:tblBorders></w:tblPr>'
    table += '<w:tblGrid>' + '<w:gridCol w:w="2000"/>' * 3 + '</w:tblGrid>'
    for row in rows:
        table += '<w:tr>' + ''.join(
            f'<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{docx_paragraph(docx_run(cell))}</w:tc>'
            for cell in row) + '</w:tr>'
    table += '</w:tbl>'
    closing = docx_paragraph(docx_run('Prepared by the finance team.'))
    body = ''.join(paragraphs) + table + closing + (
        '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/>'
        '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>')
    document = f'<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>'
    files = {
        '[Content_Types].xml': '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
        '_rels/.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        'word/document.xml': document,
    }
    return Case('docx-report', 'report.docx', 'LLM input, evidence', zip_bytes(files),
                blocks=[['Quarterly Report', 'Sales rose in the third quarter thanks to renewals.',
                         'The approved budget is 4,800,000 5,100,000 yen.'],
                        ['Prepared by the finance team.']],
                numbers=['4,800,000', '5,100,000', '1,020', '1,310', '480', '455', '41.5%', '43.0%'],
                rows=rows, struck=['4,800,000'], unstruck=['5,100,000'])


A = 'http://schemas.openxmlformats.org/drawingml/2006/main'
P = 'http://schemas.openxmlformats.org/presentationml/2006/main'


def docx_japanese():
    paragraphs = [
        docx_paragraph(docx_run('月次報告', bold=True, size=32)),
        docx_paragraph(docx_run('売上は前月比で増加し、主な要因は新規契約の獲得です。')),
        docx_paragraph(docx_run('予算は'), docx_run('3,200万円', strike=True), docx_run('から4,100万円に改めました。')),
    ]
    body = ''.join(paragraphs) + (
        '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>'
        '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>')
    document = f'<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>'
    files = {
        '[Content_Types].xml': '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
        '_rels/.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        'word/document.xml': document,
    }
    return Case('docx-japanese', 'report-ja.docx', 'LLM input, evidence', zip_bytes(files),
                blocks=['月次報告', '売上は前月比で増加し、主な要因は新規契約の獲得です。',
                        '予算は3,200万円から4,100万円に改めました。'],
                numbers=['3,200', '4,100'], struck=['3,200万円'], unstruck=['4,100万円'])


def pptx_textbox(shape_id, x, y, cx, cy, paragraphs):
    body = ''
    for paragraph in paragraphs:
        runs = ''
        for text, strike in paragraph:
            attrs = ' strike="sngStrike"' if strike else ''
            runs += f'<a:r><a:rPr lang="en-US" sz="1600"{attrs}/><a:t>{text}</a:t></a:r>'
        body += f'<a:p>{runs}</a:p>'
    return (f'<p:sp><p:nvSpPr><p:cNvPr id="{shape_id}" name="Text {shape_id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
            f'<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>'
            f'<p:txBody><a:bodyPr wrap="square"/><a:lstStyle/>{body}</p:txBody></p:sp>')


PPTX_LEFT = ['Wins this quarter', 'Closed the Osaka account.', 'Shipped release 4.2 on time.']
PPTX_RIGHT = ['Open risks', 'Supplier delay on sensors.', 'Two senior roles unfilled.']
PPTX_TABLE = [['Metric', 'Target', 'Actual'], ['NPS', '45', '52'], ['Churn', '3.0%', '2.4%']]


def pptx_slide():
    emu = 12700
    shapes = pptx_textbox(2, 40 * emu, 30 * emu, 640 * emu, 50 * emu,
                          [[('Quarterly business review', False)]])
    shapes += pptx_textbox(3, 40 * emu, 100 * emu, 300 * emu, 120 * emu,
                           [[(text, False)] for text in PPTX_LEFT])
    shapes += pptx_textbox(4, 380 * emu, 100 * emu, 300 * emu, 120 * emu,
                           [[(text, False)] for text in PPTX_RIGHT])
    shapes += pptx_textbox(5, 40 * emu, 230 * emu, 640 * emu, 30 * emu,
                           [[('Forecast: ', False), ('12.4M', True), (' 13.1M', False)]])
    grid = ''.join(f'<a:gridCol w="{200 * emu}"/>' for _ in range(3))
    table_rows = ''
    for row in PPTX_TABLE:
        cells = ''.join(f'<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1400"/><a:t>{cell}</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>' for cell in row)
        table_rows += f'<a:tr h="{28 * emu}">{cells}</a:tr>'
    shapes += (f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="6" name="Table"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>'
               f'<p:xfrm><a:off x="{40 * emu}" y="{280 * emu}"/><a:ext cx="{600 * emu}" cy="{84 * emu}"/></p:xfrm>'
               f'<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid>{grid}</a:tblGrid>{table_rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>')
    slide = (f'<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}"><p:cSld><p:spTree>'
             '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
             f'{shapes}</p:spTree></p:cSld></p:sld>')
    files = {
        '[Content_Types].xml': '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>'
        '<Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>',
        '_rels/.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>',
        'ppt/presentation.xml': f'<?xml version="1.0"?><p:presentation xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}">'
        '<p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="9144000" cy="5143500"/></p:presentation>',
        'ppt/_rels/presentation.xml.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>',
        'ppt/slides/slide1.xml': slide,
    }
    return Case('pptx-slide', 'slide.pptx', 'LLM input, tables', zip_bytes(files),
                blocks=['Quarterly business review', *PPTX_LEFT, *PPTX_RIGHT, 'Forecast: 12.4M 13.1M'],
                numbers=['12.4M', '13.1M', '45', '52', '3.0%', '2.4%'],
                rows=PPTX_TABLE, struck=['12.4M'], unstruck=['13.1M'])


def xlsx_sheet():
    # (value, style, shown)
    rows = [
        [('Item', 0, 'Item'), ('Amount', 0, 'Amount'), ('Share', 0, 'Share'), ('Date', 0, 'Date')],
        [('Rent', 0, 'Rent'), (1234.5, 1, '1,234.50'), (0.0525, 2, '5.25%'), (46113, 3, '2026-04-01')],
        [('Refund', 0, 'Refund'), (-1500, 4, '(1,500)'), (0.1, 2, '10.00%'), (46143, 3, '2026-05-01')],
        [('Secret', 0, 'Secret'), ('X', 0, 'X'), ('-', 0, '-'), (46174, 3, '2026-06-01')],
        [('Old price', 0, 'Old price'), (980, 5, '980'), (0.02, 2, '2.00%'), (46204, 3, '2026-07-01')],
    ]
    strings = []

    def shared(text):
        if text not in strings:
            strings.append(text)
        return strings.index(text)

    sheet_rows = ''
    for row_index, row in enumerate(rows, 1):
        cells = ''
        for column, (value, style, _) in enumerate(row):
            ref = f'{"ABCD"[column]}{row_index}'
            if isinstance(value, str):
                cells += f'<c r="{ref}" t="s" s="{style}"><v>{shared(value)}</v></c>'
            else:
                cells += f'<c r="{ref}" s="{style}"><v>{value}</v></c>'
        sheet_rows += f'<row r="{row_index}">{cells}</row>'
    sheet = ('<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
             '<cols><col min="1" max="4" width="14" customWidth="1"/></cols>'
             f'<sheetData>{sheet_rows}</sheetData></worksheet>')
    styles = ('<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
              '<numFmts count="2"><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/><numFmt numFmtId="165" formatCode="#,##0;(#,##0)"/></numFmts>'
              '<fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><strike/><sz val="11"/><name val="Calibri"/></font></fonts>'
              '<fills count="1"><fill><patternFill patternType="none"/></fill></fills>'
              '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs>'
              '<cellXfs count="6"><xf numFmtId="0"/><xf numFmtId="4" applyNumberFormat="1"/><xf numFmtId="10" applyNumberFormat="1"/>'
              '<xf numFmtId="164" applyNumberFormat="1"/><xf numFmtId="165" applyNumberFormat="1"/><xf numFmtId="0" fontId="1" applyFont="1"/></cellXfs>'
              '</styleSheet>')
    shared_xml = ('<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
                  + ''.join(f'<si><t>{text}</t></si>' for text in strings) + '</sst>')
    files = {
        '[Content_Types].xml': '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        '<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>'
        '<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>',
        '_rels/.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        'xl/workbook.xml': f'<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="{R}">'
        '<sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>',
        'xl/_rels/workbook.xml.rels': '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>',
        'xl/worksheets/sheet1.xml': sheet,
        'xl/styles.xml': styles,
        'xl/sharedStrings.xml': shared_xml,
    }
    shown = [[cell[2] for cell in row] for row in rows]
    numbers = [cell for row in shown[1:] for cell in row[1:] if re.search(r'\d', cell)]
    return Case('xlsx-sheet', 'budget.xlsx', 'tables, figures, evidence', zip_bytes(files),
                numbers=numbers, rows=shown, struck=['980'], unstruck=['1,234.50', 'X'])


# ---------------------------------------------------------------- text formats

def html_page():
    html = ('<!doctype html><html><head><meta charset="utf-8"><title>Price list</title></head><body>'
            '<h1>Price list</h1><p>Prices include tax and delivery within the city.</p>'
            '<p>Standard plan: <del>2,980</del> 2,480 per month.</p>'
            '<table border="1"><tr><th>Plan</th><th>Seats</th><th>Price</th></tr>'
            '<tr><td>Starter</td><td>5</td><td>1,200</td></tr>'
            '<tr><td>Team</td><td>25</td><td>4,800</td></tr></table>'
            '<p>Orders placed after <s>March 31</s> April 15 use the new prices.</p>'
            '</body></html>')
    return Case('html-page', 'prices.html', 'RAG, evidence', html.encode(),
                blocks=[['Price list', 'Prices include tax and delivery within the city.',
                         'Standard plan: 2,980 2,480 per month.'],
                        ['Orders placed after March 31 April 15 use the new prices.']],
                numbers=['2,980', '2,480', '1,200', '4,800'],
                rows=[['Plan', 'Seats', 'Price'], ['Starter', '5', '1,200'], ['Team', '25', '4,800']],
                struck=['2,980', 'March 31'], unstruck=['2,480', 'April 15'])


def markdown_page():
    text = ('# Release checklist\n\nAll items must be signed off before the release.\n\n'
            '| Step | Owner | Due |\n|---|---|---|\n| Freeze | Aiko | 2026-03-02 |\n| Test | Ben | 2026-03-09 |\n\n'
            'Budget: ~~15,000~~ 18,500 USD.\n')
    return Case('markdown', 'checklist.md', 'RAG, LLM input', text.encode(),
                blocks=[['Release checklist', 'All items must be signed off before the release.'],
                        ['Budget: 15,000 18,500 USD.']],
                numbers=['2026-03-02', '2026-03-09', '15,000', '18,500'],
                rows=[['Step', 'Owner', 'Due'], ['Freeze', 'Aiko', '2026-03-02'], ['Test', 'Ben', '2026-03-09']],
                struck=['15,000'], unstruck=['18,500'])


CASES = [pdf_two_column, pdf_table, pdf_wrapped_table, pdf_kerned, pdf_paragraph, pdf_embedded,
         pdf_struck,
         docx_report,
         docx_japanese, pptx_slide,
         xlsx_sheet, html_page, markdown_page]


# ---------------------------------------------------------------- scoring

STRIKE_MARKS = (('~~', '~~'), ('<del>', '</del>'), ('<s>', '</s>'))


def read(docsvg, path, workdir):
    """Text lines from `docsvg prompt --mode text --format json`, per page."""
    result = subprocess.run([str(docsvg), 'prompt', str(path), '--mode', 'text', '--format', 'json'],
                            capture_output=True, text=True, cwd=workdir)
    if result.returncode != 0:
        return None, result.stderr.strip().splitlines()[-1:] or ['failed']
    bundle = json.loads(result.stdout)
    lines = []
    for page in bundle.get('pages', []):
        for line in page.get('text', []):
            lines.append(line)
    return {'lines': lines, 'tokens': bundle.get('approx_tokens', 0)}, None


def plain(text):
    for start, end in STRIKE_MARKS:
        text = text.replace(start, '').replace(end, '')
    return text


def words(text):
    return re.findall(r'[\w%.,()\-:]+', text)


def norm(text):
    return ' '.join(plain(text).split()).lower()


def ratio(good, total):
    return None if total == 0 else good / total


def score(case, output):
    lines = output['lines']
    texts = [plain(line['text']) for line in lines]
    joined = norm(' '.join(texts))
    out_words = [w.lower() for t in texts for w in words(t)]
    metrics = {}

    truth_text = [block for run in case.blocks for block in run] + [cell for row in case.rows for cell in row]
    truth_words = [w.lower() for t in truth_text for w in words(t)]
    bag = {}
    for word in out_words:
        bag[word] = bag.get(word, 0) + 1
    found = 0
    for word in truth_words:
        if bag.get(word, 0) > 0:
            bag[word] -= 1
            found += 1
    metrics['text'] = ratio(found, len(truth_words))

    long_words = [w for w in truth_words if len(w) > 1]
    line_words = [set(x.lower() for x in words(t)) for t in texts]
    metrics['words'] = ratio(sum(any(w in s for s in line_words) for w in long_words), len(long_words))

    def whole(figure, text):
        # Bounded by anything but ASCII letters, digits and separators, so a
        # figure inside Japanese text (予算は3,200万円) still counts.
        return re.search(r'(?<![0-9A-Za-z.,])' + re.escape(figure) + r'(?![0-9A-Za-z,]|\.\d)',
                         text) is not None

    metrics['numbers'] = ratio(sum(any(whole(n, t) for t in texts) for n in case.numbers),
                               len(case.numbers))

    pairs = [pair for run in case.blocks for pair in zip(run, run[1:])]
    if pairs:
        # Each block must be read straight after the one before it: a model
        # given "left line, right line, left line" reads neither column.
        good = 0
        for first, second in pairs:
            start = joined.find(norm(first))
            if start < 0:
                continue
            end = start + len(norm(first))
            following = joined.find(norm(second), end)
            good += following >= 0 and following - end <= 1
        metrics['order'] = ratio(good, len(pairs))

    if case.rows:
        good = 0
        for row in case.rows:
            places = []
            for cell in row:
                hits = [line for line, text in zip(lines, texts)
                        if whole(cell, text) or norm(text) == norm(cell)]
                places.append(hits)
            ok = all(places)
            if ok:
                # some choice of hits on one baseline, increasing x
                for first in places[0]:
                    y, x = first['y'], first['x']
                    size = max(first.get('size', 10), 1)
                    chain = True
                    for hits in places[1:]:
                        nxt = [h for h in hits if abs(h['y'] - y) <= size * 0.5 and h['x'] >= x]
                        if not nxt:
                            # a whole row in one line also counts
                            nxt = [h for h in hits if h is first]
                        if not nxt:
                            chain = False
                            break
                        x = min(h['x'] for h in nxt)
                    if chain:
                        break
                else:
                    ok = False
            good += ok
        metrics['rows'] = ratio(good, len(case.rows))

    if case.struck:
        def marked(fragment):
            for line in lines:
                raw = line['text']
                if line.get('struck') and fragment in raw:
                    return True
                for start, end in STRIKE_MARKS:
                    for inner in re.findall(re.escape(start) + '(.*?)' + re.escape(end), raw):
                        if fragment in inner:
                            return True
            return False
        hits = sum(marked(f) for f in case.struck)
        false = sum(marked(f) for f in case.unstruck)
        total = len(case.struck) + len(case.unstruck)
        metrics['struck'] = (hits + len(case.unstruck) - false) / total if hits else 0.0
    metrics['tokens'] = output['tokens']
    return metrics


METRICS = ['text', 'words', 'numbers', 'order', 'rows', 'struck']


def run(docsvg, keep=None):
    results = {}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(keep) if keep else Path(tmp)
        root.mkdir(parents=True, exist_ok=True)
        for make in CASES:
            case = make()
            path = root / case.filename
            path.write_bytes(case.data)
            output, error = read(docsvg, path, root)
            if output is None:
                results[case.name] = {'use': case.use, 'error': error[0]}
                continue
            results[case.name] = {'use': case.use, **score(case, output)}
    return results


def summary(results):
    totals = {}
    for metric in METRICS:
        values = [r[metric] for r in results.values() if r.get(metric) is not None]
        # a failed conversion counts as zero for every metric it was meant to score
        totals[metric] = (sum(values) / len(values)) if values else None
    return totals


def pct(value):
    return '—' if value is None else f'{value * 100:.0f}%'


def table(named):
    names = list(named)
    cases = list(next(iter(named.values())))
    out = ['| case | use | ' + ' | '.join(f'{m} ({n})' if len(names) > 1 else m
                                         for m in METRICS for n in names) + ' |']
    out.append('|' + '---|' * (2 + len(METRICS) * len(names)))
    for case in cases:
        first = named[names[0]][case]
        cells = []
        for metric in METRICS:
            for name in names:
                row = named[name][case]
                cells.append('error' if 'error' in row else pct(row.get(metric)))
        out.append(f'| {case} | {first["use"]} | ' + ' | '.join(cells) + ' |')
    sums = {name: summary(named[name]) for name in names}
    out.append('| **mean** | | ' + ' | '.join(pct(sums[n][m]) for m in METRICS for n in names) + ' |')
    return '\n'.join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--docsvg', help='CLI to measure')
    parser.add_argument('--before', help='CLI before a change')
    parser.add_argument('--after', help='CLI after a change')
    parser.add_argument('--json', help='write the scores here')
    parser.add_argument('--keep', help='write the generated inputs to this folder')
    args = parser.parse_args()
    named = {}
    if args.docsvg:
        named['score'] = run(Path(args.docsvg).resolve(), args.keep)
    if args.before:
        named['before'] = run(Path(args.before).resolve(), args.keep)
    if args.after:
        named['after'] = run(Path(args.after).resolve(), args.keep)
    if not named:
        parser.error('give --docsvg, or --before and --after')
    print(table(named))
    if args.json:
        Path(args.json).write_text(json.dumps(named, indent=2) + '\n', encoding='utf-8')
    for name, results in named.items():
        for case, row in results.items():
            if 'error' in row:
                print(f'{name}: {case} failed: {row["error"]}', file=sys.stderr)


if __name__ == '__main__':
    main()
