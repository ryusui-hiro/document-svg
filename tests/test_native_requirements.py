"""The release check that reads what a binary needs from its headers."""
import importlib.util
import json
from pathlib import Path
import re
import struct

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("native_requirements", ROOT / "scripts/native_requirements.py")
native = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(native)
TARGETS = {target["tag"]: target for target in native.TARGETS}


def elf(libraries, versions=(), machine=62):
    """A shared library with only the headers the check reads.

    `versions` lists (library, symbol version) pairs, one per library.
    """
    strings = b"\0"
    at = {}
    for name in [*libraries, *(item for pair in versions for item in pair)]:
        at[name] = len(strings)
        strings += name.encode() + b"\0"
    dynamic = 64 + 2 * 56
    entries = [(1, at[name]) for name in libraries]
    tables = dynamic + 16 * (len(entries) + 4)
    needs = b"".join(
        struct.pack("<HHIII", 1, 1, at[library], 16, 32 if index + 1 < len(versions) else 0)
        + struct.pack("<IHHII", 0, 0, 0, at[version], 0)
        for index, (library, version) in enumerate(versions))
    entries += [(5, tables)]
    if versions:
        entries += [(0x6FFFFFFE, tables + len(strings)), (0x6FFFFFFF, len(versions))]
    entries += [(0, 0)] * (len(libraries) + 4 - len(entries))
    body = b"".join(struct.pack("<qQ", *entry) for entry in entries) + strings + needs
    header = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack(
        "<HHIQQQIHHHHHH", 3, machine, 1, 0, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    size = dynamic + len(body)
    return (header + struct.pack("<IIQQQQQQ", 1, 4, 0, 0, 0, size, size, 4096)
            + struct.pack("<IIQQQQQQ", 2, 4, dynamic, dynamic, dynamic, 16 * len(entries), 16 * len(entries), 8) + body)


def macho(minimum, cpu=0x0100000C):
    major, minor = minimum
    command = struct.pack("<IIIIII", 0x32, 24, 1, major << 16 | minor << 8, 15 << 16, 0)
    return struct.pack("<IIIIIIII", 0xFEEDFACF, cpu, 0, 6, 1, len(command), 0, 0) + command


def pe(libraries, machine=0x8664):
    base, offset = 0x1000, 0x200
    names = offset + 20 * (len(libraries) + 1)
    table = text = b""
    for name in libraries:
        table += struct.pack("<IIIII", 0, 0, 0, names - offset + base + len(text), 0)
        text += name.encode() + b"\0"
    body = table + bytes(20) + text
    optional = bytearray(240)
    struct.pack_into("<H", optional, 0, 0x20B)
    struct.pack_into("<II", optional, 112 + 8, base, len(table) + 20)
    head = b"MZ" + bytes(0x3A) + struct.pack("<I", 0x40) + b"PE\0\0"
    head += struct.pack("<HHIIIHH", machine, 1, 0, 0, 0, len(optional), 0) + optional
    head += b".rdata\0\0" + struct.pack("<IIIIIIHHI", len(body), base, len(body), offset, 0, 0, 0, 0, 0)
    return head.ljust(offset, b"\0") + body


@pytest.mark.parametrize("tag, data, problem", [
    ("linux-x64-gnu", elf(["libc.so.6"], [("libc.so.6", "GLIBC_2.17")]), None),
    ("linux-x64-gnu", elf(["libc.so.6", "libm.so.6"], [("libc.so.6", "GLIBC_2.9"), ("libm.so.6", "GLIBC_2.29")]), "glibc 2.29"),
    ("linux-x64-gnu", elf(["libc.musl-x86_64.so.1"]), "musl"),
    ("linux-x64-gnu", elf(["libc.so.6"], machine=183), "arm64"),
    ("linux-x64-musl", elf(["libc.musl-x86_64.so.1"]), None),
    ("linux-x64-musl", elf(["libc.musl-x86_64.so.1", "libgcc_s.so.1"], [("libgcc_s.so.1", "GLIBC_2.0")]), "libgcc_s"),
    ("darwin-arm64", macho((11, 0)), None),
    ("darwin-arm64", macho((13, 5)), "macOS 13.5"),
    ("darwin-x64", macho((11, 0)), "arm64"),
    ("win32-x64-msvc", pe(["KERNEL32.dll", "bcryptprimitives.dll"]), None),
    ("win32-x64-msvc", pe(["KERNEL32.dll", "VCRUNTIME140.dll"]), "Visual C++"),
    ("win32-arm64-msvc", pe(["api-ms-win-crt-heap-l1-1-0.dll"], 0xAA64), "Visual C++"),
    ("win32-x64-msvc", macho((11, 0)), "mach-o"),
], ids=lambda value: "binary" if isinstance(value, bytes) else str(value))
def test_refuses_what_the_target_does_not_have(tag, data, problem):
    if problem is None:
        native.check(data, "binary", TARGETS[tag])
    else:
        with pytest.raises(ValueError, match=re.escape(problem)):
            native.check(data, "binary", TARGETS[tag])


def test_a_wheel_may_need_the_glibc_of_its_tag():
    data = elf(["libc.so.6"], [("libc.so.6", "GLIBC_2.28")])
    native.check(data, "wheel", TARGETS["linux-x64-gnu"], glibc="2.28")
    with pytest.raises(ValueError):
        native.check(data, "node", TARGETS["linux-x64-gnu"])


def test_refuses_an_unknown_file():
    with pytest.raises(ValueError, match="neither"):
        native.read(b"#!/bin/sh\n")


def test_the_build_makes_every_target_with_the_flags_the_check_needs():
    workflow = (ROOT / ".github/workflows/build-release.yml").read_text(encoding="utf-8")
    entries = workflow.split("          - runner: ")[1:9]
    built = {re.search(r"tag: '([^']+)'", entry)[1]: entry for entry in entries}
    assert built.keys() == TARGETS.keys()
    for tag, target in TARGETS.items():
        assert target["target"] in built[tag], tag
        assert ("+crt-static" in built[tag]) == (target["os"] == "win32"), tag


def test_the_documented_versions_are_the_checked_ones():
    glibc = {target["requires"]["glibc"] for target in TARGETS.values() if target.get("libc") == "glibc"}
    macos = {target["requires"]["macos"].split(".")[0] for target in TARGETS.values() if target["os"] == "darwin"}
    assert len(glibc) == len(macos) == 1
    for lang in ("en", "ja", "zh"):
        page = (ROOT / f"docs/guide/{lang}/installation.md").read_text(encoding="utf-8")
        section = page.split("{#platforms}")[1].split("{#platforms-check}")[0]
        rows = [line for line in section.splitlines() if line.startswith("| ")]
        assert f"glibc {next(iter(glibc))}" in next(row for row in rows if "RHEL" in row), lang
        assert next(iter(macos)) in next(row for row in rows if "macOS" in row).split("|")[2], lang
    assert json.loads((ROOT / "bindings/node/package.json").read_text())["engines"]["node"] == ">=18"
