"""Compare the SVG two docsvg builds write: size, gzip size, time and pixels.

Usage:
  cargo build --release --example svg_pixel_diff
  python3 scripts/benchmark-svg-output.py --before OLD/docsvg --after NEW/docsvg \
      --pixel-diff target/release/examples/svg_pixel_diff [--markdown]

Every file in samples/source is converted the way scripts/make_samples.py
converts it, plus three generated inputs: a 200-page text PDF, a 10,000-row
workbook, a draw.io page of 1,500 styled shapes joined by connectors and a
draw.io page that repeats five embedded icons 300 times. For each input the
script reports the bytes of the page SVGs, the same pages gzip-compressed at
level 9, the fastest of --repeats wall times, and how far the rendered pages
differ: --pixel-diff renders with resvg (the svg_pixel_diff example),
--rsvg-convert with librsvg (needs Pillow). Each reports the largest difference
in any colour channel and the share of pixels that differ by more than
--tolerance levels (default 8). A writer change that is meant to look the same
has to keep both at zero. Nothing is downloaded; generated inputs live in a
temporary directory.
"""
import argparse
import gzip
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import zipfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / 'samples' / 'source'


def large_pdf(path, pages=200, lines=55):
    """A text-heavy PDF: base-14 fonts, rules and filled boxes on every page."""
    objects = []

    def add(body):
        objects.append(body)
        return len(objects)

    font = add(b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
    bold = add(b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>')
    pages_id = len(objects) + 1 + pages * 2
    kids = []
    for page in range(pages):
        commands = ['0.2 0.3 0.8 rg 36 740 540 30 re f', 'BT /F2 16 Tf 1 1 1 rg 44 750 Td '
                    f'(Generated report page {page + 1}) Tj ET', '0 0 0 rg']
        for line in range(lines):
            y = 720 - line * 12.4
            text = (f'Line {line + 1}: quarterly figure {page * 97 + line * 13:>6} units, '
                    f'variance {((page + 1) * (line + 3)) % 17 - 8:+d}.{line % 10} percent')
            commands.append(f'BT /F1 9.5 Tf 40 {y:.2f} Td ({text}) Tj ET')
            if line % 5 == 0:
                commands.append(f'0.6 0.6 0.6 RG 0.5 w 40 {y - 3:.2f} m 572 {y - 3:.2f} l S')
            if line % 7 == 0:
                commands.append(f'0.9 0.5 0.1 rg 520 {y:.2f} {20 + line % 30} 6 re f 0 0 0 rg')
        stream = '\n'.join(commands).encode('latin-1')
        content = add(b'<< /Length %d >>\nstream\n' % len(stream) + stream + b'\nendstream')
        kids.append(add(f'<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 612 792] '
                        f'/Resources << /Font << /F1 {font} 0 R /F2 {bold} 0 R >> >> '
                        f'/Contents {content} 0 R >>'.encode()))
    assert add(f'<< /Type /Pages /Kids [{" ".join(f"{k} 0 R" for k in kids)}] /Count {pages} >>'
               .encode()) == pages_id
    catalog = add(f'<< /Type /Catalog /Pages {pages_id} 0 R >>'.encode())
    out = bytearray(b'%PDF-1.4\n')
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b'%d 0 obj\n' % number + body + b'\nendobj\n'
    xref = len(out)
    out += b'xref\n0 %d\n0000000000 65535 f \n' % (len(objects) + 1)
    for offset in offsets:
        out += b'%010d 00000 n \n' % offset
    out += b'trailer\n<< /Size %d /Root %d 0 R >>\nstartxref\n%d\n%%%%EOF\n' % (
        len(objects) + 1, catalog, xref)
    path.write_bytes(bytes(out))


def large_xlsx(path, rows=10000, columns=10):
    """A workbook with one long sheet of numbers and repeated labels."""
    labels = ['North', 'South', 'East', 'West', 'Central', 'Online', 'Retail', 'Wholesale']
    shared = labels + [f'Item {index}' for index in range(200)]
    def column(index):
        return chr(ord('A') + index)
    sheet = ['<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
             '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>']
    for row in range(1, rows + 1):
        cells = [f'<c r="A{row}" t="s"><v>{row % len(labels)}</v></c>',
                 f'<c r="B{row}" t="s"><v>{len(labels) + row % 200}</v></c>']
        for index in range(2, columns):
            cells.append(f'<c r="{column(index)}{row}"><v>{(row * 37 + index * 11) % 10007 / 7:.4f}</v></c>')
        sheet.append(f'<row r="{row}">{"".join(cells)}</row>')
    sheet.append('</sheetData></worksheet>')
    strings = ''.join(f'<si><t>{value}</t></si>' for value in shared)
    with zipfile.ZipFile(path, 'w', compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>')
        archive.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
        archive.writestr('xl/workbook.xml', '<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Ledger" sheetId="1" r:id="rId1"/></sheets></workbook>')
        archive.writestr('xl/_rels/workbook.xml.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>')
        archive.writestr('xl/worksheets/sheet1.xml', ''.join(sheet))
        archive.writestr('xl/sharedStrings.xml', f'<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{len(shared)}" uniqueCount="{len(shared)}">{strings}</sst>')


def dense_drawio(path, columns=30, rows=50):
    """One draw.io page of styled shapes in a grid, each joined to its neighbours."""
    styles = [
        'rounded=1;whiteSpace=wrap;html=1;fillColor=#DAE8FC;strokeColor=#6C8EBF;',
        'ellipse;whiteSpace=wrap;html=1;fillColor=#D5E8D4;strokeColor=#82B366;',
        'rhombus;whiteSpace=wrap;html=1;fillColor=#FFF2CC;strokeColor=#D6B656;',
        'rounded=0;whiteSpace=wrap;html=1;fillColor=#F8CECC;strokeColor=#B85450;dashed=1;',
        'rounded=1;whiteSpace=wrap;html=1;fillColor=#E1D5E7;gradientColor=#FFFFFF;strokeColor=#9673A6;',
        'shape=cylinder3;whiteSpace=wrap;html=1;size=8;fillColor=#F5F5F5;strokeColor=#666666;',
        'rounded=1;whiteSpace=wrap;html=1;shadow=1;fillColor=#FFFFFF;strokeColor=#000000;',
    ]
    cells = ['<mxCell id="0"/>', '<mxCell id="1" parent="0"/>']
    for row in range(rows):
        for column in range(columns):
            index = row * columns + column
            cells.append(
                f'<mxCell id="n{index}" value="Step {index}" style="{styles[index % len(styles)]}" '
                f'vertex="1" parent="1"><mxGeometry x="{40 + column * 120}" y="{40 + row * 90}" '
                f'width="80" height="50" as="geometry"/></mxCell>')
            for target, axis in ((index + 1, column + 1 < columns), (index + columns, row + 1 < rows)):
                if axis:
                    cells.append(
                        f'<mxCell id="e{index}-{target}" style="edgeStyle=orthogonalEdgeStyle;rounded=0;'
                        f'html=1;endArrow=block;" edge="1" parent="1" source="n{index}" target="n{target}">'
                        f'<mxGeometry relative="1" as="geometry"/></mxCell>')
    width, height = 80 + columns * 120, 80 + rows * 90
    path.write_text(
        f'<mxfile host="document-svg" version="1.0"><diagram id="dense" name="Dense">'
        f'<mxGraphModel dx="{width}" dy="{height}" grid="1" gridSize="10" pageWidth="{width}" '
        f'pageHeight="{height}" background="#FFFFFF"><root>{"".join(cells)}</root></mxGraphModel>'
        f'</diagram></mxfile>', encoding='utf-8')


def png(width, height, pixel):
    """A small RGB PNG, written without an imaging library."""
    def chunk(kind, data):
        body = kind + data
        return len(data).to_bytes(4, 'big') + body + zlib.crc32(body).to_bytes(4, 'big')
    rows = b''.join(b'\x00' + b''.join(bytes(pixel(x, y)) for x in range(width)) for y in range(height))
    header = width.to_bytes(4, 'big') + height.to_bytes(4, 'big') + bytes([8, 2, 0, 0, 0])
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header) + chunk(b'IDAT', zlib.compress(rows, 9))
            + chunk(b'IEND', b''))


def icon_drawio(path, columns=20, rows=15, kinds=5):
    """One draw.io page that repeats a few embedded icons, as architecture diagrams do."""
    import base64
    icons = []
    for kind in range(kinds):
        data = png(48, 48, lambda x, y, k=kind: ((x * 5 + k * 40) % 256, (y * 5 + k * 70) % 256,
                                                   ((x ^ y) * 3 + k * 25) % 256))
        icons.append(base64.b64encode(data).decode('ascii'))
    cells = ['<mxCell id="0"/>', '<mxCell id="1" parent="0"/>']
    for row in range(rows):
        for column in range(columns):
            index = row * columns + column
            cells.append(
                f'<mxCell id="i{index}" value="Icon {index}" style="shape=image;verticalLabelPosition=bottom;'
                f'verticalAlign=top;imageAspect=0;image=data:image/png,{icons[index % kinds]};" '
                f'vertex="1" parent="1"><mxGeometry x="{40 + column * 100}" y="{40 + row * 100}" '
                f'width="48" height="48" as="geometry"/></mxCell>')
    width, height = 80 + columns * 100, 80 + rows * 100
    path.write_text(
        f'<mxfile host="document-svg" version="1.0"><diagram id="icons" name="Icons">'
        f'<mxGraphModel dx="{width}" dy="{height}" grid="1" gridSize="10" pageWidth="{width}" '
        f'pageHeight="{height}" background="#FFFFFF"><root>{"".join(cells)}</root></mxGraphModel>'
        f'</diagram></mxfile>', encoding='utf-8')


def inputs(generated):
    """(label, path, extra arguments) for every input, as make_samples.py runs them."""
    result = []
    for path in sorted(SOURCE.iterdir()):
        if path.name == 'sample-stencils.xml' or path.name.startswith('.'):
            continue
        extra = ['--stencils', str(SOURCE / 'sample-stencils.xml')] if path.suffix == '.drawio' else []
        result.append((path.name, path, extra))
    pdf = generated / 'large-report.pdf'
    xlsx = generated / 'large-ledger.xlsx'
    drawio = generated / 'dense.drawio'
    large_pdf(pdf)
    large_xlsx(xlsx)
    dense_drawio(drawio)
    icons = generated / 'icons.drawio'
    icon_drawio(icons)
    result.append(('generated 200-page PDF', pdf, []))
    result.append(('generated 10,000-row XLSX', xlsx, []))
    result.append(('generated 1,500-shape draw.io', drawio, []))
    result.append(('generated 300-icon draw.io', icons, []))
    return result


def convert(binary, source, extra, destination, repeats):
    best = None
    for _ in range(repeats):
        if destination.exists():
            subprocess.run(['rm', '-rf', str(destination)], check=True)
        started = time.perf_counter()
        result = subprocess.run([str(binary), str(source), '--output', str(destination), *extra],
                                capture_output=True, text=True)
        elapsed = time.perf_counter() - started
        if result.returncode != 0:
            raise RuntimeError(f'{binary} failed on {source.name}: {result.stderr.strip()}')
        best = elapsed if best is None else min(best, elapsed)
    pages = sorted(destination.glob('page-*.svg'))
    raw = sum(page.stat().st_size for page in pages)
    packed = sum(len(gzip.compress(page.read_bytes(), compresslevel=9, mtime=0)) for page in pages)
    return {'pages': pages, 'bytes': raw, 'gzip': packed, 'seconds': best}


def pixel_difference(tool, before_pages, after_pages, tolerance):
    if len(before_pages) != len(after_pages):
        return {'error': f'{len(before_pages)} pages before, {len(after_pages)} after'}
    arguments = [str(tool), '--tolerance', str(tolerance)]
    for before, after in zip(before_pages, after_pages):
        arguments += [str(before), str(after)]
    result = subprocess.run(arguments, capture_output=True, text=True)
    worst, differing, pixels, errors = 0, 0, 0, []
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if 'error' in record:
            errors.append(record['error'])
            continue
        worst = max(worst, record['max_channel_difference'])
        differing += record['differing_pixels']
        pixels += record['pixels']
    if errors:
        return {'error': '; '.join(errors)}
    return {'max': worst, 'share': differing / pixels if pixels else 0.0}


def rsvg_difference(tool, before_pages, after_pages, tolerance, directory):
    """Render both sides with librsvg's rsvg-convert and compare them with Pillow."""
    try:
        from PIL import Image, ImageChops
    except ImportError:
        return {'error': '--rsvg-convert needs Pillow (pip install pillow)'}
    if len(before_pages) != len(after_pages):
        return {'error': f'{len(before_pages)} pages before, {len(after_pages)} after'}
    directory.mkdir(parents=True, exist_ok=True)
    worst, differing, pixels = 0, 0, 0
    for index, (before, after) in enumerate(zip(before_pages, after_pages)):
        rendered = []
        for side, page in (('before', before), ('after', after)):
            target = directory / f'{index}-{side}.png'
            result = subprocess.run([str(tool), '--background-color', 'white', '-o', str(target), str(page)],
                                    capture_output=True, text=True)
            if result.returncode != 0:
                return {'error': f'rsvg-convert failed on {page.name}: {result.stderr.strip()}'}
            rendered.append(Image.open(target).convert('RGBA'))
        if rendered[0].size != rendered[1].size:
            return {'error': f'{before.name}: {rendered[0].size} before, {rendered[1].size} after'}
        difference = ImageChops.difference(*rendered)
        worst = max(worst, max(high for _, high in difference.getextrema()))
        over = [band.point(lambda value: 255 if value > tolerance else 0) for band in difference.split()]
        mask = over[0]
        for band in over[1:]:
            mask = ImageChops.lighter(mask, band)
        differing += mask.histogram()[255]
        pixels += rendered[0].size[0] * rendered[0].size[1]
        for image in rendered:
            image.close()
    return {'max': worst, 'share': differing / pixels if pixels else 0.0}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--before', type=Path, required=True)
    parser.add_argument('--after', type=Path, required=True)
    parser.add_argument('--pixel-diff', type=Path, help='path to the svg_pixel_diff example binary')
    parser.add_argument('--rsvg-convert', type=Path,
                        help='also render with librsvg: path to rsvg-convert (needs Pillow)')
    parser.add_argument('--repeats', type=int, default=3)
    parser.add_argument('--markdown', action='store_true', help='print a Markdown table')
    parser.add_argument('--json', type=Path, help='also write the results to this file')
    parser.add_argument('--tolerance', type=int, default=8,
                        help='channel difference a pixel may have and still count as the same')
    parser.add_argument('--only', action='append', default=[],
                        help='run only inputs whose label contains this text (repeatable)')
    arguments = parser.parse_args()

    rows = []
    with tempfile.TemporaryDirectory(prefix='docsvg-svg-benchmark-') as temporary:
        temporary = Path(temporary)
        generated = temporary / 'inputs'
        generated.mkdir()
        for index, (label, source, extra) in enumerate(inputs(generated)):
            if arguments.only and not any(text in label for text in arguments.only):
                continue
            before = convert(arguments.before, source, extra, temporary / f'{index}-before', arguments.repeats)
            after = convert(arguments.after, source, extra, temporary / f'{index}-after', arguments.repeats)
            pixels = (pixel_difference(arguments.pixel_diff, before['pages'], after['pages'], arguments.tolerance)
                      if arguments.pixel_diff else None)
            rsvg = (rsvg_difference(arguments.rsvg_convert, before['pages'], after['pages'], arguments.tolerance,
                                    temporary / f'{index}-rsvg') if arguments.rsvg_convert else None)
            rows.append({
                'input': label, 'pages': len(after['pages']),
                'bytes_before': before['bytes'], 'bytes_after': after['bytes'],
                'gzip_before': before['gzip'], 'gzip_after': after['gzip'],
                'seconds_before': before['seconds'], 'seconds_after': after['seconds'],
                'pixels': pixels, 'rsvg': rsvg,
            })
            print(f'{label}: {before["bytes"]} -> {after["bytes"]} bytes', file=sys.stderr)

    if arguments.json:
        arguments.json.write_text(json.dumps(rows, indent=2) + '\n', encoding='utf-8')

    def change(old, new):
        return f'{(new - old) / old * 100:+.1f}%' if old else 'n/a'

    def pixel_cell(pixels):
        if pixels is None:
            return 'not measured'
        if 'error' in pixels:
            return f'error: {pixels["error"]}'
        return f'max {pixels["max"]}, {pixels["share"] * 100:.3f}% px'

    total = {key: sum(row[key] for row in rows)
             for key in ('bytes_before', 'bytes_after', 'gzip_before', 'gzip_after', 'seconds_before', 'seconds_after')}
    if arguments.markdown:
        print('| Input | Pages | Bytes before → after | Gzip before → after | Time before → after '
              '| resvg difference | rsvg difference |')
        print('|---|---:|---:|---:|---:|---|---|')
        for row in rows:
            print(f'| {row["input"]} | {row["pages"]} '
                  f'| {row["bytes_before"]:,} → {row["bytes_after"]:,} ({change(row["bytes_before"], row["bytes_after"])}) '
                  f'| {row["gzip_before"]:,} → {row["gzip_after"]:,} ({change(row["gzip_before"], row["gzip_after"])}) '
                  f'| {row["seconds_before"] * 1000:.0f} → {row["seconds_after"] * 1000:.0f} ms '
                  f'| {pixel_cell(row["pixels"])} | {pixel_cell(row["rsvg"])} |')
        print(f'| **Total** | {sum(row["pages"] for row in rows)} '
              f'| {total["bytes_before"]:,} → {total["bytes_after"]:,} ({change(total["bytes_before"], total["bytes_after"])}) '
              f'| {total["gzip_before"]:,} → {total["gzip_after"]:,} ({change(total["gzip_before"], total["gzip_after"])}) '
              f'| {total["seconds_before"] * 1000:.0f} → {total["seconds_after"] * 1000:.0f} ms | | |')
    else:
        for row in rows:
            print(f'{row["input"]:<28} {row["bytes_before"]:>10} {row["bytes_after"]:>10} '
                  f'{change(row["bytes_before"], row["bytes_after"]):>7} gzip {row["gzip_before"]:>9} '
                  f'{row["gzip_after"]:>9} {change(row["gzip_before"], row["gzip_after"]):>7} '
                  f'{row["seconds_before"] * 1000:7.0f}ms {row["seconds_after"] * 1000:7.0f}ms  {pixel_cell(row["pixels"])}  rsvg {pixel_cell(row["rsvg"])}')
        print(f'{"TOTAL":<28} {total["bytes_before"]:>10} {total["bytes_after"]:>10} '
              f'{change(total["bytes_before"], total["bytes_after"]):>7} gzip {total["gzip_before"]:>9} '
              f'{total["gzip_after"]:>9} {change(total["gzip_before"], total["gzip_after"]):>7}')
    failed = [row['input'] for row in rows
              for check in (row['pixels'], row['rsvg'])
              if check and ('error' in check or check['share'] > 0.001)]
    failed = list(dict.fromkeys(failed))
    if failed:
        print(f'pixel gate failed: {", ".join(failed)}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
