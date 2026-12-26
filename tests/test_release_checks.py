"""The checks that keep hidden programs out of the repository and the releases.

Every "program" here is a few header bytes followed by made-up text; none of
it can run.
"""
import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tarfile
import time
import zipfile
import zlib

import pytest

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


payloads = load("check-payloads")
build = load("verify-release-build")
lock = load("check-npm-lock")

WINDOWS = b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0" + struct.pack("<H", 0x8664) + b"harmless " * 200
LINUX = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HH", 3, 0x3E) + b"harmless " * 200


def svg(inside):
    return b'<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"/>' + inside + b"</svg>"


def test_the_repository_holds_no_hidden_program():
    problems, count = payloads.check_repository()
    assert problems == []
    assert count > 1000


@pytest.mark.parametrize("content, said", [
    (WINDOWS, "native program or library (pe)"),
    (LINUX, "native program or library (elf)"),
    (svg(b"<metadata>" + base64.b64encode(WINDOWS) + b"</metadata>"), "native program as base64"),
    (svg(b"<metadata>" + base64.b64encode(zlib.compress(WINDOWS + bytes(range(256)) * 40)) + b"</metadata>"),
     "native program as base64"),
    # What the attack did: encrypted, so only its size gives it away.
    (svg(b"<metadata>" + base64.b64encode(hashlib.sha512(b"x").digest() * 1000) + b"</metadata>"),
     "base64 that is not a picture"),
    (svg(b"<metadata>" + b"some words " * 9000 + b"</metadata>"), "bytes of metadata"),
    (svg(b"<script>x()</script>"), "active <script>"),
    (svg(b'<g onclick="x()"/>'), "event handler"),
    (svg(b'<image href="https://example.invalid/a.png"/>'), "another file or site"),
    (b'const data = "' + base64.b64encode(LINUX) + b'"', "native program as base64"),
])
def test_hidden_content_is_found(content, said):
    problems = payloads.scan_named("assets/logo.svg", content)
    assert any(said in problem for problem in problems), problems


JPEG = b"\xff\xd8\xff\xe0\0\x07JFIF\0\xff\xda\0\x02\x12\xff\0\x34\xff\xd9"
GIF = b"GIF89a\1\0\1\0\0\0\0" + b"\x21\xf9\4\0\0\0\0\0" + b",\0\0\0\0\1\0\1\0\0\2\2D\1\0;"
SECRET = bytes(range(1, 256)) * 1200  # stands for an encrypted program


@pytest.mark.parametrize("content, svg_file, said", [
    ('\ufeff<svg xmlns="http://www.w3.org/2000/svg"><script>x()</script></svg>'.encode("utf-16-le"), True, "active <script>"),
    ('<svg onload="x()"/>'.encode("utf-16-be"), True, "event handler"),
    (b'<svg aria-label="a>b" onload="x()"/>', True, "event handler"),
    (b"<svg><image title='a>b' href='https://example.test/x.png'/></svg>", True, "refers to another file"),
    (b'<svg><image href="data:image/png;base64,' + base64.b64encode(SECRET) + b'"/></svg>', True, "not a picture"),
    (b'data = """\n' + base64.encodebytes(WINDOWS) + b'"""', False, "native program"),
    (b'x = "' + base64.encodebytes(LINUX).replace(b"\n", b'" +\n    "') + b'"', False, "native program"),
    (b"-" * 80 + b"\n" + base64.encodebytes(LINUX), False, "native program"),
    (base64.encodebytes(SECRET), False, "not a picture"),
    (JPEG + SECRET + b"\xff\xd9", False, "not drawn"),
    (GIF + SECRET, False, "not drawn"),
    (JPEG[:2] + b"\xff\xfe\xff\xff" + SECRET[:65533] + JPEG[2:], False, "not drawn"),
    (GIF[:13] + (b"\x21\x01" + (b"\xff" + SECRET[:255]) * 15 + b"\0") * 60 + GIF[13:], False, "not drawn"),
    (GIF[:13] + b"\x21\xf9" + (b"\xff" + SECRET[:255]) * 900 + b"\0" + GIF[13:], False, "not drawn"),
])
def test_ways_around_the_checks_are_closed(content, svg_file, said):
    assert any(said in problem for problem in payloads.scan(content, svg=svg_file))


def test_long_lines_are_read_once():
    began = time.monotonic()
    payloads.scan(b"A+/" * 200_000 + b"\n" + b"<a b='" * 2_000, svg=True)
    assert time.monotonic() - began < 5


def test_whole_pictures_pass():
    for picture in (JPEG, GIF):
        assert payloads.picture_rest(picture) == 0
        assert payloads.scan(picture) == []


def test_ordinary_files_pass():
    picture = b"\x89PNG\r\n\x1a\n" + b"".join(
        struct.pack(">I4s", len(data), kind) + data + bytes(4)
        for kind, data in ((b"IHDR", bytes(13)), (b"IDAT", bytes(40_000)), (b"IEND", b"")))
    uri = b'<image href="data:image/png;base64,' + base64.b64encode(picture) + b'"/>'
    assert payloads.scan_named("a.svg", svg(uri + b"<metadata>an author</metadata>")) == []
    assert payloads.scan_named("a.png", picture) == []
    hidden = picture + b"harmless " * 1000
    assert "not drawn" in payloads.scan_named("a.png", hidden)[0]
    assert "not drawn" in payloads.scan_named("a.svg", svg(uri.replace(
        base64.b64encode(picture), base64.b64encode(hidden))))[0]


def npm_package(directory, tag="linux-x64-gnu", binary=LINUX, extra=(), **changes):
    name = f"document-svg-{tag}"
    manifest = {"name": name, "version": "9.9.9", "main": f"document-svg.{tag}.node", **changes}
    files = {"package.json": json.dumps(manifest).encode(), f"document-svg.{tag}.node": binary}
    files.update((license, b"text") for license in payloads.LICENSES)
    files.update(extra)
    path = directory / f"{name}-9.9.9.tgz"
    with tarfile.open(path, "w:gz") as archive:
        for file, data in files.items():
            info = tarfile.TarInfo(f"package/{file}")
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
    return path


def test_a_native_package_passes_only_as_it_is_meant_to_be(tmp_path):
    assert payloads.check_archive(npm_package(tmp_path)) == []
    for options, said in [
        ({"scripts": {"postinstall": "node x.js"}}, "package.json has scripts"),
        ({"dependencies": {"raster-decode": "1.0.0"}}, "package.json has dependencies"),
        ({"optionalDependencies": {"other": "1.0.0"}}, "optionalDependencies"),
        ({"extra": {"setup.js": b"x"}}, "unexpected file setup.js"),
        ({"binary": WINDOWS}, "is not a elf file for its platform"),
        ({"name": "document-svg-freebsd-x64"}, "unexpected package name"),
    ]:
        problems = payloads.check_archive(npm_package(tmp_path, **options))
        assert any(said in problem for problem in problems), (options, problems)


def test_the_browser_package_may_hold_its_webassembly_module_only(tmp_path):
    def package(name="docsvg-browser-2.4.0.tgz", extra=(), **changes):
        config = {"name": "document-svg-browser", "version": "2.4.0", **changes}
        files = {name: b"text" for name in payloads.expected_npm_files("document-svg-browser", None)}
        files |= {"web/pkg/document_svg_wasm_bg.wasm": b"\0asm\1\0\0\0", "package.json": json.dumps(config).encode()}
        with tarfile.open(tmp_path / name, "w:gz") as archive:
            for member, data in {**files, **dict(extra)}.items():
                info = tarfile.TarInfo("package/" + member)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        return tmp_path / name

    assert payloads.check_archive(package()) == []
    for options in ({"extra": {"web/pkg/other.wasm": b"\0asm\1\0\0\0"}}, {"extra": {"web/pkg/document_svg_wasm_bg.wasm": LINUX}},
                    {"scripts": {"postinstall": "node x.js"}}, {"name": "document-svg-2.4.0.tgz"}):
        assert payloads.check_archive(package(**options)), options

    release = tmp_path / "release"
    release.mkdir()
    path = package().rename(release / "docsvg-browser-2.4.0.tgz")
    built = {path.name: hashlib.sha256(path.read_bytes()).hexdigest()}
    assert build.compare(release, built) == ([], 1)
    assert build.compare(release, {path.name: "0" * 64})[0]


def test_the_loader_package_is_checked_for_every_file_it_ships():
    artifacts = load("release-artifacts")
    assert set(artifacts.NODE_FILES) <= payloads.expected_npm_files("document-svg", None)


def test_an_archive_with_a_link_or_a_path_outside_is_refused(tmp_path):
    for name, kind in (("package/a", tarfile.SYMTYPE), ("../a", tarfile.REGTYPE)):
        path = tmp_path / "bad.tgz"
        with tarfile.open(path, "w:gz") as archive:
            info = tarfile.TarInfo(name)
            info.type = kind
            info.linkname = "/etc/passwd"
            archive.addfile(info)
        assert len(payloads.check_archive(path)) == 1


def run(**changes):
    return {"id": 1, "run_number": 1, "head_sha": "c", "head_branch": "main", "event": "workflow_dispatch",
            "conclusion": "success", "head_repository": {"full_name": build.REPOSITORY}, **changes}


def test_only_a_run_from_main_counts_as_the_build():
    assert build.build_run("c", [run(), run(id=2, run_number=2)])["id"] == 2
    for changes in ({"head_sha": "d"}, {"head_branch": "x"}, {"event": "pull_request"}, {"conclusion": "failure"},
                    {"head_repository": {"full_name": "someone/document-svg"}}):
        with pytest.raises(SystemExit):
            build.build_run("c", [run(**changes)])


def test_release_files_must_be_the_ones_the_workflow_built(tmp_path):
    artifact = io.BytesIO()
    with zipfile.ZipFile(artifact, "w") as archive:
        archive.writestr("document-svg.linux-x64-gnu.node", LINUX)
        archive.writestr("docsvg-9.9.9.zip", b"command")
        archive.writestr("build-info.json", b"{}")
    built = build.built_files([artifact.getvalue()])
    assert set(built) == {"document-svg.linux-x64-gnu.node", "docsvg-9.9.9.zip"}

    release, source = tmp_path / "release", tmp_path / "source"
    release.mkdir()
    source.mkdir()
    for license in payloads.LICENSES:
        (source / license).write_bytes(b"text")
    npm_package(release)
    (release / "docsvg-9.9.9.zip").write_bytes(b"command")
    assert build.compare(release, built, source) == ([], 2)

    (release / "docsvg-9.9.9.zip").write_bytes(b"another")
    npm_package(release, binary=LINUX + b"!")
    problems, _ = build.compare(release, built, source)
    assert len(problems) == 2 and all("not the file the workflow built" in problem for problem in problems)

    npm_package(release, extra={"LICENSE": b"changed"})
    problems, _ = build.compare(release, built, source)
    assert any("LICENSE differs from the tagged commit" in problem for problem in problems)


def test_npm_lock_refuses_install_scripts_and_other_sources():
    good = {"resolved": "https://registry.npmjs.org/a/-/a-1.0.0.tgz", "integrity": "sha512-x"}
    assert lock.lock_problems({"lockfileVersion": 3, "packages": {"": {}, "node_modules/a": good}}) == []
    for changes in ({"hasInstallScript": True}, {"resolved": "https://example.invalid/a.tgz"}, {"integrity": "sha1-x"}):
        problems = lock.lock_problems({"lockfileVersion": 3, "packages": {"node_modules/a": {**good, **changes}}})
        assert len(problems) == 1, changes
    assert lock.manifest_problems({"scripts": {"postinstall": "x", "build": "y"}})
    assert lock.main() == 0


def test_every_publishing_workflow_checks_the_files_first():
    publish = (ROOT / "scripts/publish-npm-release.py").read_text(encoding="utf-8")
    pypi = (ROOT / ".github/workflows/publish-pypi.yml").read_text(encoding="utf-8")
    for text, publishing in ((publish, "'npm', 'publish'"), (pypi, "gh-action-pypi-publish")):
        for script in ("check-payloads.py", "verify-release-build.py"):
            assert text.index(script) < text.index(publishing), script
