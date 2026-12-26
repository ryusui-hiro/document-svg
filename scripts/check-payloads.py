"""Look for programs hidden in the repository or in the files of a release.

An attack found on npm in December 2026 (CryRaster) carried an encrypted
Windows program as base64 text in the <metadata> of an SVG logo: a file that
draws normally and that image checks pass over. This script looks at what a
file holds beyond what it shows.

    python3 scripts/check-payloads.py repository
        every file Git would publish
    python3 scripts/check-payloads.py release DIRECTORY
        the archives of an assembled release: the packages for npm, PyPI and
        crates.io and the command archives

It is a tripwire for what has no business in this project, not a malware
scanner: a finding needs a person to look, and no finding proves nothing about
code that is written in plain sight. Only names and sizes are printed, never
the content.
"""
import argparse
import base64
import binascii
import io
import itertools
import json
from pathlib import Path, PurePosixPath
import re
import struct
import subprocess
import sys
import tarfile
import zipfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
TARGETS = json.loads((ROOT / 'scripts/release-targets.json').read_text(encoding='utf-8'))
LICENSES = {'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_LICENSES.txt'}

# The WebAssembly package, a file of the GitHub release only.
BROWSER = 'document-svg-browser'

# Text that no reader sees: more of it than this in one place is a finding.
MAX_HIDDEN_TEXT = 64 * 1024
# Long unbroken base64 outside a picture. The longest one in the repository
# today is a small test picture; what a program needs is far longer.
MAX_ENCODED_RUN = 64 * 1024
MIN_ENCODED_RUN = 256
MAX_MEMBER = 256 * 1024 * 1024
BASE64_RUN = re.compile(rb'[A-Za-z0-9+/_-]{%d,}={0,2}' % MIN_ENCODED_RUN)
# One line of such text broken into lines, as `base64 FILE` writes it, also
# between the quotes or comment marks of a program.
WRAPPED_LINE = re.compile(rb'(?:^|[^A-Za-z0-9+/_-])([A-Za-z0-9+/_-]+={0,2})(?:[\s"\'`,;*\\)][\s"\'`,;*\\)+nr/]*)?\Z')
MIN_WRAPPED_LINE = 40
PICTURE_URI = re.compile(rb'data:(image/[a-z0-9.+-]+|font/[a-z0-9.+-]+);base64,$')
# A tag up to any of its attributes. A quoted value may hold a `>`.
TAG_START = rb'<[a-z_](?:[^>"\']|"[^"]*"|\'[^\']*\')*?'
SVG_ACTIVE = re.compile(rb'<\s*(?:[a-z0-9]+:)?(script|foreignobject|iframe|object|embed|handler)\b', re.I)
SVG_EVENT = re.compile(TAG_START + rb'\son[a-z]+\s*=\s*["\']', re.I)
SVG_ADDRESS = re.compile(TAG_START + rb'\s(?:xlink:)?href\s*=\s*["\']\s*(?!#|data:image/)[^"\'\s]', re.I)
# Test inputs and artwork that are meant to be this way; the converter is
# tested against the first three. Each entry allows that one finding only.
EXPECTED = {
    ('tests/fixtures/code-media-kite.svg', 'is an SVG with an active <script> element'),
    ('tests/fixtures/layered/invalid/script.svg', 'is an SVG with an active <script> element'),
    ('tests/fixtures/layered/invalid/external.svg', 'is an SVG that refers to another file or site'),
    ('site/assets/og.svg', 'is an SVG that refers to another file or site'),
}
MACHINES = {
    ('linux', 'x64'): ('elf', 0x3E), ('linux', 'arm64'): ('elf', 0xB7),
    ('darwin', 'x64'): ('macho', 0x01000007), ('darwin', 'arm64'): ('macho', 0x0100000C),
    ('win32', 'x64'): ('pe', 0x8664), ('win32', 'arm64'): ('pe', 0xAA64),
}


def executable(data):
    """(format, machine) of a native program or library, or None."""
    if data[:4] == b'\x7fELF' and len(data) >= 20:
        return 'elf', struct.unpack_from('<H' if data[5] == 1 else '>H', data, 18)[0]
    if data[:4] in (b'\xcf\xfa\xed\xfe', b'\xce\xfa\xed\xfe') and len(data) >= 8:
        return 'macho', struct.unpack_from('<I', data, 4)[0]
    if data[:4] in (b'\xca\xfe\xba\xbe', b'\xfe\xed\xfa\xcf', b'\xfe\xed\xfa\xce'):
        return 'macho', 0
    if data[:2] == b'MZ' and len(data) >= 64:
        header = struct.unpack_from('<I', data, 60)[0]
        if data[header:header + 4] == b'PE\0\0' and len(data) >= header + 6:
            return 'pe', struct.unpack_from('<H', data, header + 4)[0]
    if data[:4] == b'\0asm':
        return 'wasm', 0
    return None


def picture_rest(data):
    """Bytes a PNG, JPEG or GIF carries after its end or in unknown chunks."""
    if data.startswith(b'\x89PNG\r\n\x1a\n'):
        offset, hidden = 8, 0
        while offset + 12 <= len(data):
            length, kind = struct.unpack_from('>I4s', data, offset)
            offset += 12 + length
            if kind == b'IEND':
                return hidden + max(0, len(data) - offset)
            if kind[0] & 0x20 and kind not in (b'tRNS', b'iCCP', b'sPLT', b'fdAT'):
                hidden += length
        return hidden
    if data.startswith(b'\xff\xd8\xff'):
        return jpeg_rest(data)
    if data[:6] in (b'GIF87a', b'GIF89a'):
        return gif_rest(data)
    return 0


# What the application segments of ordinary JPEG files begin with.
JPEG_SEGMENTS = (b'JFIF\0', b'JFXX\0', b'Exif\0', b'ICC_PROFILE\0', b'http://ns.adobe.com/', b'Photoshop 3.0\0',
                 b'Adobe', b'MPF\0', b'Ducky', b'JP\0', b'urn:iso:std:iso:ts:21496')
# The most an extension of a GIF holds that viewers read, by its label or name.
GIF_EXTENSIONS = {b'\x01': 4096, b'\xf9': 8, b'NETSCAPE2.0': 32, b'ANIMEXTS1.0': 32,
                  b'XMP DataXMP': 65536, b'ICCRGBG1012': 65536}


def jpeg_rest(data):
    """Bytes after the end marker, and in comments and unknown segments. The
    segments are walked: a second end marker behind the bytes would hide them
    from a search."""
    offset, hidden = 2, 0
    while offset + 4 <= len(data):
        if data[offset] != 0xFF:
            return hidden + len(data) - offset
        marker = data[offset + 1]
        if marker == 0xFF:
            offset += 1
        elif marker == 0xD9:
            return hidden + len(data) - offset - 2
        elif marker == 0x01 or 0xD0 <= marker <= 0xD7:
            offset += 2
        else:
            size = struct.unpack_from('>H', data, offset + 2)[0]
            if marker == 0xFE or 0xE0 <= marker <= 0xEF and not data.startswith(JPEG_SEGMENTS, offset + 4):
                hidden += size
            offset += 2 + size
            if marker == 0xDA:
                # Compressed data: FF is followed by 0 or a restart marker.
                following = re.compile(rb'\xff[^\x00\xff\xd0-\xd7]', re.S).search(data, offset)
                if not following:
                    return hidden
                offset = following.start()
    return hidden + max(0, len(data) - offset - 2)


def gif_rest(data):
    """Bytes after the trailer, and in comments and unknown extensions."""
    def table(flags):
        return 3 << ((flags & 7) + 1) if flags & 0x80 else 0

    def blocks(offset):
        start = offset
        while offset < len(data) and data[offset]:
            offset += data[offset] + 1
        return offset + 1, offset - start

    if len(data) < 13:
        return 0
    offset, hidden, seen = 13 + table(data[10]), 0, {}
    while offset < len(data):
        kind = data[offset]
        if kind == 0x3B:
            return hidden + len(data) - offset - 1
        if kind == 0x21 and offset + 2 < len(data):
            label = data[offset + 1]
            name = data[offset + 3:offset + 14] if label == 0xFF else bytes([label])
            offset, size = blocks(offset + 2)
            # A frame has a control extension of its own; the others come once.
            seen[name] = size if name == b'\xf9' else seen.get(name, 0) + size
            hidden += size if seen[name] > GIF_EXTENSIONS.get(name, 0) else 0
        elif kind == 0x2C and offset + 10 < len(data):
            offset, _ = blocks(offset + 11 + table(data[offset + 9]))
        else:
            return hidden + len(data) - offset
    return hidden


def is_picture(data):
    """Whether bytes start as one of the pictures or fonts a data URI holds."""
    return data.startswith((b'\x89PNG\r\n\x1a\n', b'\xff\xd8\xff', b'GIF87a', b'GIF89a', b'BM', b'II*\0', b'MM\0*',
                            b'\0\0\x01\0', b'wOFF', b'wOF2', b'OTTO', b'\0\x01\0\0', b'true', b'ttcf')) \
        or data[:4] == b'RIFF' and data[8:12] == b'WEBP' or data[4:8] == b'ftyp' \
        or data.lstrip()[:5] in (b'<svg ', b'<?xml')


def as_utf8(data):
    """Text in UTF-16 or UTF-32 as UTF-8, and anything else as it is."""
    for mark, name in ((b'\xff\xfe\0\0', 'utf-32'), (b'\0\0\xfe\xff', 'utf-32'),
                       (b'\xff\xfe', 'utf-16'), (b'\xfe\xff', 'utf-16'),
                       (b'<\0\0\0', 'utf-32-le'), (b'\0\0\0<', 'utf-32-be'),
                       (b'<\0', 'utf-16-le'), (b'\0<', 'utf-16-be')):
        if data.startswith(mark):
            return data.decode(name, 'replace').encode()
    return data


def decoded(run):
    """The bytes of a base64 run, also when they are compressed."""
    run = run.rstrip(b'=').replace(b'-', b'+').replace(b'_', b'/')
    try:
        data = base64.b64decode(run + b'=' * (-len(run) % 4))
    except (binascii.Error, ValueError):
        return []
    found = [data]
    for bits in (47, -15):
        try:
            found.append(zlib.decompressobj(bits).decompress(data, 1 << 16))
        except zlib.error:
            pass
    return found


def wrapped_runs(data):
    """(start, base64 text) of each run of lines of one length and a last,
    shorter one."""
    def joined():
        if len(lines) > 1 and sum(map(len, lines)) >= MIN_ENCODED_RUN:
            yield start, b''.join(lines)

    lines, start, offset = [], 0, 0
    for line in data.splitlines(keepends=True):
        match = WRAPPED_LINE.search(line)
        run = match[1] if match else b''
        if lines and 0 < len(run) < len(lines[0]):
            # The last line, and it may be the first of the next run.
            lines.append(run)
        if not lines or len(run) != len(lines[0]):
            yield from joined()
            lines, start = [], offset + (match.start(1) if match else 0)
        if len(run) >= MIN_WRAPPED_LINE:
            lines.append(run)
        offset += len(line)
    yield from joined()


def scan(data, svg=False):
    """What is wrong with one file, as short sentences."""
    problems = []
    if executable(data):
        return [f'is a native program or library ({executable(data)[0]})']
    rest = picture_rest(data)
    if rest > MAX_HIDDEN_TEXT // 16:
        problems.append(f'is a picture with {rest} bytes that are not drawn')
    data = as_utf8(data)
    if b'\0' in data[:4096] and not svg:
        return problems
    whole = ((match.start(), match[0]) for match in BASE64_RUN.finditer(data))
    for start, run in itertools.chain(whole, wrapped_runs(data)):
        picture = PICTURE_URI.search(data, max(0, start - 64), start)
        contents = decoded(run)
        # The label alone says nothing about what follows it.
        picture = picture and contents and is_picture(contents[0])
        for content in contents:
            if executable(content):
                problems.append(f'holds a native program as base64 text ({len(run)} characters)')
            elif picture and picture_rest(content) > MAX_HIDDEN_TEXT // 16:
                problems.append('embeds a picture with bytes that are not drawn')
        if not picture and len(run) > MAX_ENCODED_RUN:
            problems.append(f'holds {len(run)} characters of base64 that is not a picture')
    if svg:
        problems += scan_svg(data)
    return list(dict.fromkeys(problems))


def scan_svg(data):
    problems = []
    if match := SVG_ACTIVE.search(data):
        problems.append(f'is an SVG with an active <{match[1].decode().lower()}> element')
    if SVG_EVENT.search(data):
        problems.append('is an SVG with an event handler')
    if SVG_ADDRESS.search(data):
        problems.append('is an SVG that refers to another file or site')
    if re.search(rb'<!ENTITY', data, re.I):
        problems.append('is an SVG that declares entities')
    for block in re.finditer(rb'<metadata\b.*?</metadata>|<!--.*?-->', data, re.S | re.I):
        if len(block[0]) > MAX_HIDDEN_TEXT:
            problems.append(f'is an SVG with {len(block[0])} bytes of metadata or comments')
    return problems


def scan_named(name, data):
    lower = name.lower()
    if lower.endswith('.svgz') or data[:2] == b'\x1f\x8b':
        try:
            data = zlib.decompressobj(47).decompress(data, MAX_MEMBER)
        except zlib.error:
            pass
    return [problem for problem in scan(data, svg=lower.endswith(('.svg', '.svgz')))
            if not any(name == path or name.endswith('/' + path) and problem == allowed
                       for path, allowed in EXPECTED if problem == allowed)]


def check_repository():
    listed = subprocess.check_output(
        ['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z'], cwd=ROOT).decode().split('\0')
    problems, count = [], 0
    for name in sorted(set(filter(None, listed))):
        path = ROOT / name
        if path.is_file() and not path.is_symlink():
            count += 1
            problems += [f'{name}: {problem}' for problem in scan_named(name, path.read_bytes())]
    return problems, count


def members(path):
    """(name, bytes) of every file in an archive; refuses anything else in it."""
    names = set()

    def checked(name, size):
        parts = PurePosixPath(name).parts
        if name.startswith('/') or '\\' in name or ':' in name or '..' in parts:
            raise ValueError(f'{path.name}: unsafe path {name!r}')
        if name in names:
            raise ValueError(f'{path.name}: {name} is there twice')
        if size > MAX_MEMBER:
            raise ValueError(f'{path.name}: {name} is {size} bytes')
        names.add(name)

    if path.suffix in ('.whl', '.zip'):
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                if info.is_dir():
                    continue
                if (info.external_attr >> 16) & 0o170000 == 0o120000:
                    raise ValueError(f'{path.name}: {info.filename} is a link')
                checked(info.filename, info.file_size)
                yield info.filename, archive.read(info)
        return
    with tarfile.open(fileobj=io.BytesIO(path.read_bytes()), mode='r:gz') as archive:
        for info in archive:
            if info.isdir():
                continue
            if not info.isfile():
                raise ValueError(f'{path.name}: {info.name} is a link or a device')
            checked(info.name, info.size)
            yield info.name, archive.extractfile(info).read()


def files_below(source, *folders):
    return {file.relative_to(source).as_posix() for folder in folders
            for file in (source / folder).rglob('*') if file.is_file()}


def expected_npm_files(name, target):
    if target:
        return {f'document-svg.{target["tag"]}.node', 'package.json'} | LICENSES
    if name == BROWSER:
        source = ROOT / 'bindings/wasm'
        written = {file for file in files_below(source, 'web', 'examples') if not file.startswith('web/pkg/')}
        built = {f'web/pkg/document_svg_wasm{end}' for end in ('.js', '.d.ts', '_bg.wasm', '_bg.wasm.d.ts')}
        return written | built | {'README.md', 'package.json'} | LICENSES - {'THIRD_PARTY_NOTICES.md'}
    docs = files_below(ROOT / 'bindings/node', 'docs', 'examples')
    return {'index.js', 'native.js', 'load-error.js', 'index.d.ts', 'preview-ui.js', 'preview-ui.d.ts', 'README.md', 'package.json'} | LICENSES | docs


def check_npm(path, contents):
    """The package holds the files it is meant to, and installing it runs nothing."""
    problems = []
    package = json.loads(contents.get('package/package.json', b'{}'))
    scope = '@ryusui-hiro/' if package.get('name', '').startswith('@ryusui-hiro/') else ''
    name = package.get('name', '').removeprefix(scope)
    target = next((item for item in TARGETS if f'document-svg-{item["tag"]}' == name), None)
    if not target and name != 'document-svg' and package.get('name') != BROWSER:
        return [f'{path.name}: unexpected package name {package.get("name")!r}']
    for key in ('scripts', 'dependencies', 'peerDependencies', 'bundleDependencies', 'bundledDependencies',
                'bin', 'gypfile', 'binary', 'overrides'):
        if package.get(key):
            problems.append(f'{path.name}: package.json has {key}')
    version = package.get('version')
    optional = {} if target or name == BROWSER else {f'{scope}document-svg-{item["tag"]}': version for item in TARGETS}
    if package.get('optionalDependencies', {}) != optional:
        problems.append(f'{path.name}: optionalDependencies are not this release\'s own native packages')
    present = {member.removeprefix('package/') for member in contents}
    expected = expected_npm_files(name, target)
    problems += [f'{path.name}: unexpected file {file}' for file in sorted(present - expected)]
    problems += [f'{path.name}: missing file {file}' for file in sorted(expected - present)]
    return problems


def allowed_binary(path, name):
    """The machine a native file must be for, or None when it has no place there."""
    base = PurePosixPath(name).name
    if path.name.startswith('docsvg-browser-') and name == 'package/web/pkg/document_svg_wasm_bg.wasm':
        return 'wasm', 0
    for target in TARGETS:
        machine = MACHINES[target['os'], target['cpu']]
        if name == f'package/document-svg.{target["tag"]}.node':
            return machine
        if name == base and base == ('docsvg.exe' if target['os'] == 'win32' else 'docsvg') \
                and path.name.endswith(f'-{target["target"]}.zip'):
            return machine
    wheel = re.search(r'-(macosx|manylinux|musllinux|win)_?.*?(x86_64|amd64|aarch64|arm64)\.whl$', path.name)
    if wheel and re.fullmatch(r'document_svg/_native(\.abi3)?\.(so|pyd)', name):
        system = {'macosx': 'darwin', 'win': 'win32'}.get(wheel[1], 'linux')
        return MACHINES[system, 'x64' if wheel[2] in ('x86_64', 'amd64') else 'arm64']
    return None


def check_archive(path):
    try:
        contents = dict(members(path))
    except (ValueError, tarfile.TarError, zipfile.BadZipFile) as error:
        return [str(error)]
    problems = []
    if path.suffix == '.tgz':
        problems += check_npm(path, contents)
    native = 0
    for name, data in contents.items():
        machine = allowed_binary(path, name)
        if machine:
            native += 1
            if executable(data) != machine:
                problems.append(f'{path.name}: {name} is not a {machine[0]} file for its platform')
            continue
        folder, _, base = name.rpartition('/')
        if base in ('.npmrc', '.pypirc', 'binding.gyp') or base in ('build.rs', 'setup.py') and '/' not in folder:
            problems.append(f'{path.name}: {name} would run or configure something at install')
        problems += [f'{path.name}: {name} {problem}' for problem in scan_named(name, data)]
    if path.suffix in ('.whl', '.zip') and native != 1:
        problems.append(f'{path.name}: expected one native file, found {native}')
    return problems


def check_release(directory):
    archives = sorted(path for path in directory.iterdir()
                      if path.name.endswith(('.tgz', '.whl', '.zip', '.crate', '.tar.gz')))
    if not archives:
        return [f'{directory}: no release archives'], 0
    problems = []
    for path in archives:
        problems += check_archive(path)
    return problems, len(archives)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('repository')
    commands.add_parser('release').add_argument('directory', type=Path)
    args = parser.parse_args()
    if args.command == 'repository':
        problems, count = check_repository()
        what = 'files'
    else:
        problems, count = check_release(args.directory)
        what = 'archives'
    for problem in problems:
        print(f'FAIL: {problem}')
    print(f'Checked {count} {what} for hidden programs; {len(problems)} findings.')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main())
