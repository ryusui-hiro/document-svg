#!/usr/bin/env python3
"""Rebuild src/pdf/cid_tables/*.txt from Adobe's CMap resources.

    git clone https://github.com/adobe-type-tools/cmap-resources
    python3 scripts/build-cid-tables.py path/to/cmap-resources [--check]

Each table gives the text of the CIDs of one character collection, so that a
PDF that names CIDs without embedding the font can still be read. A line is
one of

    <cid> <characters>    consecutive CIDs from <cid>, one character each
    v <cid> <characters>  as above, for the vertical form of the characters
    = <cid> <characters>  the CID that the Unicode CMaps give these characters,
                          where no line above says so
    + <cid> <characters>  the CIDs that the JIS X 0213:2004 CMaps use instead

A CID that no Unicode or legacy encoding names, such as a rare variant form,
has no line.
"""

import sys
from pathlib import Path

REVISION = 'f5cf3bca7fdfeaceb77aa82847e974f2306c20b4'
ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / 'src/pdf/cid_tables'
# Collection directory, columns in the order they are trusted, and legacy
# columns with the codec that reads them.
TABLES = {
    'japan1': ('Adobe-Japan1-7', ['UniJIS-UTF32', 'UniJISX0213-UTF32', 'UniJIS2004-UTF32', 'UniJISX02132004-UTF32'],
               [('90ms-RKSJ', 'cp932'), ('RKSJ', 'cp932'), ('EUC', 'euc_jp'), ('78-EUC', 'euc_jp'), ('Add-RKSJ', 'cp932')]),
    'gb1': ('Adobe-GB1-6', ['UniGB-UTF32'], [('GBK-EUC', 'gbk'), ('GB-EUC', 'gbk')]),
    'cns1': ('Adobe-CNS1-7', ['UniCNS-UTF32'], [('ETen-B5', 'cp950'), ('HKscs-B5', 'big5hkscs')]),
    'korea1': ('Adobe-Korea1-2', ['UniKS-UTF32'], [('KSCms-UHC', 'cp949'), ('KSCms-UHC-HW', 'cp949')]),
    'kr': ('Adobe-KR-9', ['UniAKR-UTF32'], []),
}
# Half-width forms are listed under the en space and the like; the encodings
# they come from say which letters they are.
HALF_WIDTH = {'japan1': (231, 632), 'gb1': (814, 939), 'cns1': (13648, 13742), 'korea1': (8094, 8190)}


def awkward(char):
    """Characters that share a CID with a plainer one."""
    code = ord(char)
    return (code in (0xa0, 0xad, 0x2002, 0x2003, 0x2011, 0x2015, 0x2126, 0x212b)
            or 0x2b0 <= code <= 0x36f or 0x2e80 <= code <= 0x2fdf or 0xe000 <= code <= 0xf8ff
            or 0xfe10 <= code <= 0xfe4f or 0xf900 <= code <= 0xfaff
            or 0x2f800 <= code <= 0x2fa1f)


def codes(field):
    for item in field.split(','):
        if item != '*':
            yield item.rstrip('v'), item.endswith('v')


def legacy(row, columns):
    for index, codec in columns:
        for code, vertical in codes(row[index]):
            raw = bytes.fromhex(code)
            try:
                text = raw.decode(codec)
            except UnicodeDecodeError:
                continue
            if len(text) == 1 and text.isprintable() and not 0xe000 <= ord(text) <= 0xf8ff:
                yield text, vertical


def table(root, name):
    directory, unicode_columns, legacy_columns = TABLES[name]
    lines = (root / directory / 'cid2code.txt').read_text().splitlines()
    rows = [line.split('\t') for line in lines if line and not line.startswith('#')]
    header = {title: index for index, title in enumerate(rows[0])}
    unicode_columns = [header[title] for title in unicode_columns]
    legacy_columns = [(header[title], codec) for title, codec in legacy_columns]
    first, last = HALF_WIDTH.get(name, (1, 0))
    text, vertical, extra, revised, mapped = {}, {}, {}, {}, {}
    for row in rows[1:]:
        cid = int(row[0])
        if cid == 0:
            continue
        found = [(chr(int(code, 16)), upright)
                 for index in unicode_columns for code, upright in codes(row[index])]
        if not found or first <= cid <= last:
            found = list(legacy(row, legacy_columns)) or found
        found = list(dict.fromkeys(found))
        for code, is_vertical in codes(row[unicode_columns[0]]):
            if not is_vertical:
                mapped[chr(int(code, 16))] = cid
        upright = [char for char, is_vertical in found if is_vertical]
        flat = [char for char, is_vertical in found if not is_vertical]
        if upright and all(awkward(char) for char in flat):
            vertical[cid] = min(upright, key=lambda char: (awkward(char), ord(char)))
        elif flat:
            text[cid] = min(flat, key=lambda char: (awkward(char), found.index((char, False))))
    # What a reader of the lines above takes each character's CID to be: the
    # lowest that has it. Say so where Adobe's CMap names another.
    plain = {char: cid for cid, char in sorted(text.items(), reverse=True)}
    for char, cid in mapped.items():
        if plain.get(char) != cid and not 0xe000 <= ord(char) <= 0xf8ff:
            extra[cid] = extra.get(cid, '') + char
            plain[char] = cid
    if name == 'japan1':
        for row in rows[1:]:
            for code, is_vertical in codes(row[header['UniJIS2004-UTF32']]):
                char = chr(int(code, 16))
                if not is_vertical and plain.get(char) != int(row[0]) and int(row[0]):
                    revised[int(row[0])] = char
    out = [f'# Adobe-{directory.split("-")[1]}: generated by scripts/build-cid-tables.py from',
           f'# https://github.com/adobe-type-tools/cmap-resources at {REVISION}.',
           '# Copyright 1990-2023 Adobe. See licenses/Adobe-CMap-Resources.txt.']
    for prefix, entries in (('', text), ('v ', vertical)):
        start, run = None, ''
        for cid in sorted(entries):
            if start is None or cid != start + len(run) or len(run) == 64:
                if run:
                    out.append(f'{prefix}{start} {run}')
                start, run = cid, ''
            run += entries[cid]
        if run:
            out.append(f'{prefix}{start} {run}')
    out += [f'= {cid} {chars}' for cid, chars in sorted(extra.items())]
    out += [f'+ {cid} {char}' for cid, char in sorted(revised.items())]
    return '\n'.join(out) + '\n'


def main():
    args = [arg for arg in sys.argv[1:] if arg != '--check']
    if len(args) != 1:
        raise SystemExit(__doc__)
    OUT.mkdir(exist_ok=True)
    for name in TABLES:
        path, built = OUT / f'{name}.txt', table(Path(args[0]), name)
        if '--check' in sys.argv:
            if path.read_text(encoding='utf-8') != built:
                raise SystemExit(f'{path} is out of date')
        else:
            path.write_text(built, encoding='utf-8')


if __name__ == '__main__':
    main()
