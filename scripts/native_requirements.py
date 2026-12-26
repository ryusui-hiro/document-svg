"""Read what a native binary needs from the system it is loaded on.

Every released binary has limits written into its headers: the glibc symbol
versions of an ELF file, the minimum macOS version of a Mach-O file, the DLLs
of a Windows one. This module reads them with the standard library alone, on
any system, and compares them with the `requires` entries of
release-targets.json, which the platform tables of the documentation follow.

    python3 scripts/native_requirements.py FILE [FILE ...]
    python3 scripts/native_requirements.py --tag win32-x64-msvc FILE

Without --tag it prints the requirements; with it, it also fails when the file
needs more than the target allows.
"""
import argparse
import json
from pathlib import Path
import re
import struct

TARGETS = json.loads((Path(__file__).resolve().parent / 'release-targets.json').read_text())
# The C and C++ runtime of Visual Studio. Windows does not come with
# VCRUNTIME140.dll, and Node.js does not bring it, so a binary that imports it
# fails on a fresh installation and in Windows containers.
WINDOWS_RUNTIME = re.compile(r'(?:vcruntime|msvcp|msvcr|concrt|ucrtbase|api-ms-win-crt-)', re.IGNORECASE)
# What a musl system always has. libgcc_s and libstdc++ are separate packages.
MUSL_LIBRARY = re.compile(r'(?:libc\.musl-|ld-musl-|libc\.so$)')

ELF_MACHINES = {62: 'x64', 183: 'arm64'}
MACHO_CPUS = {0x01000007: 'x64', 0x0100000C: 'arm64'}
PE_MACHINES = {0x8664: 'x64', 0xAA64: 'arm64'}


def text(data, offset):
    return data[offset:data.index(b'\0', offset)].decode('ascii', 'replace')


def version(value):
    return tuple(int(part) for part in value.split('.'))


def read_elf(data):
    if data[4] != 2 or data[5] != 1:
        raise ValueError('only 64-bit little-endian ELF files are released')
    machine = struct.unpack_from('<H', data, 18)[0]
    table, = struct.unpack_from('<Q', data, 32)
    size, count = struct.unpack_from('<HH', data, 54)
    loads, dynamic, interpreter = [], None, None
    for index in range(count):
        kind, _, offset, address, _, length, _, _ = struct.unpack_from('<IIQQQQQQ', data, table + index * size)
        if kind == 1:
            loads.append((address, offset, length))
        elif kind == 2:
            dynamic = (offset, length)
        elif kind == 3:
            interpreter = text(data, offset)

    def position(address):
        for start, offset, length in loads:
            if start <= address < start + length:
                return address - start + offset
        raise ValueError(f'address {address:#x} is in no segment')

    entries = {}
    needed = []
    if dynamic:
        for at in range(dynamic[0], dynamic[0] + dynamic[1], 16):
            tag, value = struct.unpack_from('<qQ', data, at)
            if tag == 0:
                break
            if tag == 1:
                needed.append(value)
            else:
                entries[tag] = value
    glibc = None
    libraries = []
    if 5 in entries:
        strings = position(entries[5])
        libraries = sorted(text(data, strings + value) for value in needed)
        # DT_VERNEED: which symbol versions each library has to provide.
        at = position(entries[0x6FFFFFFE]) if 0x6FFFFFFE in entries else None
        for _ in range(entries.get(0x6FFFFFFF, 0)):
            _, names, library, first, following = struct.unpack_from('<HHIII', data, at)
            name_at = at + first
            # libgcc_s names some of its own versions GLIBC_2.0, on musl too.
            of_libgcc = text(data, strings + library).startswith('libgcc_s')
            for _ in range(names):
                _, _, _, name, step = struct.unpack_from('<IHHII', data, name_at)
                found = re.fullmatch(r'GLIBC_([0-9.]+)', text(data, strings + name))
                if found and not of_libgcc and (glibc is None or version(found[1]) > version(glibc)):
                    glibc = found[1]
                name_at += step
            at += following
    return {'format': 'elf', 'cpu': ELF_MACHINES.get(machine, str(machine)), 'libraries': libraries,
            'glibc': glibc, 'interpreter': interpreter}


def read_macho(data):
    _, cpu, _, _, count, _, _, _ = struct.unpack_from('<IIIIIIII', data, 0)
    at, minimum, libraries = 32, None, []
    for _ in range(count):
        command, size = struct.unpack_from('<II', data, at)
        if command in (0x32, 0x24):  # LC_BUILD_VERSION, LC_VERSION_MIN_MACOSX
            packed, = struct.unpack_from('<I', data, at + (12 if command == 0x32 else 8))
            minimum = f'{packed >> 16}.{packed >> 8 & 0xFF}'
        elif command in (0xC, 0x80000018, 0x8000001F):  # load, weak and re-exported dylibs
            libraries.append(text(data, at + struct.unpack_from('<I', data, at + 8)[0]))
        at += size
    return {'format': 'mach-o', 'cpu': MACHO_CPUS.get(cpu, hex(cpu)), 'libraries': sorted(libraries), 'macos': minimum}


def read_pe(data):
    header, = struct.unpack_from('<I', data, 0x3C)
    if data[header:header + 4] != b'PE\0\0':
        raise ValueError('not a PE file')
    machine, sections = struct.unpack_from('<HH', data, header + 4)
    optional_size, = struct.unpack_from('<H', data, header + 20)
    optional = header + 24
    if struct.unpack_from('<H', data, optional)[0] != 0x20B:
        raise ValueError('only 64-bit PE files are released')
    table = optional + optional_size

    def position(address):
        for index in range(sections):
            size, start, length, offset = struct.unpack_from('<IIII', data, table + index * 40 + 8)
            if start <= address < start + max(size, length):
                return address - start + offset
        raise ValueError(f'address {address:#x} is in no section')

    libraries = set()
    # Imports (directory 1, 20 bytes each) and delay-loaded imports (13, 32 bytes).
    for directory, step, name_at in ((1, 20, 12), (13, 32, 4)):
        address, size = struct.unpack_from('<II', data, optional + 112 + directory * 8)
        if not size:
            continue
        at = position(address)
        while name := struct.unpack_from('<I', data, at + name_at)[0]:
            libraries.add(text(data, position(name)))
            at += step
    return {'format': 'pe', 'cpu': PE_MACHINES.get(machine, hex(machine)), 'libraries': sorted(libraries, key=str.lower)}


def read(data):
    if data[:4] == b'\x7fELF':
        return read_elf(data)
    if data[:4] == b'\xcf\xfa\xed\xfe':
        return read_macho(data)
    if data[:2] == b'MZ':
        return read_pe(data)
    raise ValueError('neither an ELF, a Mach-O nor a PE file')


def problems(found, target, *, glibc=None):
    """What `found` needs beyond `target`; glibc overrides the target's limit."""
    expected = {'linux': 'elf', 'darwin': 'mach-o', 'win32': 'pe'}[target['os']]
    if found['format'] != expected or found['cpu'] != target['cpu']:
        return [f'is a {found["format"]} file for {found["cpu"]}, not one for {target["tag"]}']
    result = []
    requires = target['requires']
    if target.get('libc') == 'glibc':
        limit = glibc or requires['glibc']
        if found['glibc'] and version(found['glibc']) > version(limit):
            result.append(f'needs glibc {found["glibc"]}, more than {limit}')
        if any('musl' in name for name in found['libraries']):
            result.append('is linked against musl')
    elif target.get('libc') == 'musl':
        extra = [name for name in found['libraries'] if not MUSL_LIBRARY.match(name)]
        if extra:
            result.append(f'needs {", ".join(extra)}, which a small musl image does not have')
        if found['glibc']:
            result.append('is linked against glibc')
    elif target['os'] == 'darwin':
        if found['macos'] is None or version(found['macos']) > version(requires['macos']):
            result.append(f'needs macOS {found["macos"]}, more than {requires["macos"]}')
    else:
        runtime = [name for name in found['libraries'] if WINDOWS_RUNTIME.match(name)]
        if runtime:
            result.append(f'needs the Visual C++ runtime ({", ".join(runtime)}); build it with target-feature=+crt-static')
    return result


def check(data, name, target, **options):
    found = problems(read(data), target, **options)
    if found:
        raise ValueError(f'{name}: ' + '; '.join(found))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--tag', choices=[target['tag'] for target in TARGETS])
    parser.add_argument('files', nargs='+', type=Path)
    args = parser.parse_args()
    target = next((item for item in TARGETS if item['tag'] == args.tag), None)
    failed = False
    for path in args.files:
        found = read(path.read_bytes())
        print(path.name, json.dumps(found))
        for problem in problems(found, target) if target else ():
            failed = True
            print(f'  {path.name} {problem}')
    raise SystemExit(1 if failed else 0)


if __name__ == '__main__':
    main()
