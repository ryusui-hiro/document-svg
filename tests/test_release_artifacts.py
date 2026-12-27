"""Regression checks for release identity, ABI and bundled notices."""
import importlib.util
import json
import re
from pathlib import Path
import re
import tarfile
import zipfile

import pytest


SPEC = importlib.util.spec_from_file_location(
    "release_artifacts", Path(__file__).resolve().parents[1] / "scripts/release-artifacts.py"
)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


def wheel(tmp_path, *, version="0.1.1", tag="cp310-abi3-linux_x86_64", omit=None, extra=None):
    path = tmp_path / "test.whl"
    root = f"document_svg-{version}.dist-info"
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr(f"{root}/METADATA", f"Name: document-svg\nVersion: {version}\nLicense-Expression: MIT OR Apache-2.0\n")
        archive.writestr(f"{root}/WHEEL", f"Tag: {tag}\n")
        for name in ("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_LICENSES.txt"):
            if name != omit:
                archive.writestr(f"{root}/licenses/legal/{name}", "test notice")
        archive.writestr("document_svg/_native.abi3.so", b"fixture")
        if extra:
            archive.writestr(extra, b"fixture")
    return path


def test_accepts_nested_license_directory(tmp_path):
    release.check_wheel(wheel(tmp_path), "0.1.1")


@pytest.mark.parametrize("options", [
    {"version": "0.1.0"},
    {"tag": "cp313-cp313-linux_x86_64"},
    {"omit": "THIRD_PARTY_LICENSES.txt"},
    {"extra": "document_svg.libs/libexample.so.1"},
])
def test_rejects_unexpected_wheel_or_missing_notices(tmp_path, options):
    with pytest.raises(ValueError):
        release.check_wheel(wheel(tmp_path, **options), "0.1.1")


def test_reads_what_the_wheel_needs(tmp_path, monkeypatch):
    seen = []
    monkeypatch.setattr(release.native_requirements, "check", lambda *args, **options: seen.append((args, options)))
    target = release.TARGETS[0]
    release.check_wheel(wheel(tmp_path), "0.1.1", target)
    assert seen == [((b"fixture", "test.whl", target), {"glibc": "2.28"})]


def test_browser_package_stays_out_of_the_npm_workflow():
    """publish-npm-release.py takes document-svg-*.tgz and refuses unknown packages."""
    publish = (Path(__file__).resolve().parents[1] / "scripts/publish-npm-release.py").read_text(encoding="utf-8")
    assert "prefix = 'document-svg-' if kind == 'npm' else 'ryusui-hiro-document-svg-'" in publish
    assert not release.browser_archive("1.2.3").startswith(("document-svg-", "ryusui-hiro-document-svg-"))


def test_refuses_a_browser_package_without_the_module(tmp_path):
    path = tmp_path / "docsvg-browser-0.1.1.tgz"
    package = tmp_path / "package"
    package.mkdir()
    (package / "package.json").write_text(json.dumps({"name": "document-svg-browser", "version": "0.1.1"}))
    with tarfile.open(path, "w:gz") as archive:
        archive.add(package, "package")
    with pytest.raises(ValueError, match="missing"):
        release.check_browser(path, "0.1.1")
    with pytest.raises(ValueError, match="identity"):
        release.check_browser(path, "0.1.2")


def test_the_node_package_ships_every_file_its_entry_loads():
    root = Path(__file__).resolve().parents[1] / "bindings/node"
    for name in ("index.js", "load-error.js"):
        for loaded in re.findall(r"require\('\./([^']+)'\)", (root / name).read_text(encoding="utf-8")):
            assert loaded in release.NODE_FILES or loaded == "package.json", loaded
    files = json.loads((root / "package.json").read_text(encoding="utf-8"))["files"]
    assert set(release.NODE_FILES) - {"README.md"} <= set(files)


def test_refuses_mixed_source_commits_before_packaging(tmp_path, monkeypatch):
    artifacts = tmp_path / "artifacts"
    artifacts.mkdir()
    tag = release.TARGETS[0]["tag"]
    (artifacts / "build-info.json").write_text(json.dumps({
        "tag": tag, "version": "0.1.1", "commit": "wrong", "files": {},
    }))
    monkeypatch.setattr(release, "version", lambda: "0.1.1")
    with pytest.raises(ValueError, match="revision/version mismatch"):
        release.assemble(artifacts, tmp_path / "output", "expected")


def test_python_license_copies_match_binding_notices():
    root = Path(__file__).resolve().parents[1] / "bindings/python"
    for name in release.LICENSES:
        assert (root / "legal" / name).read_bytes() == (root / name).read_bytes()


def test_only_the_released_command_is_built_with_format_plugins():
    """The docsvg binaries of a release load format plugins; nothing else does."""
    import tomllib

    root = Path(__file__).resolve().parents[1]
    workflow = (root / ".github/workflows/build-release.yml").read_text(encoding="utf-8")
    builds = [line for line in workflow.splitlines() if "cargo build" in line and "--bin docsvg" in line]
    assert len(builds) == 2, builds
    assert all("--features format-plugins" in line for line in builds), builds
    # The Node and Python builds in the same workflow do not name the feature.
    others = [line for line in workflow.splitlines()
              if "format-plugins" in line and line not in builds and not line.lstrip().startswith("#")]
    assert others == [], others

    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    assert cargo["features"]["format-plugins"] == []
    assert "format-plugins" not in cargo["features"]["default"]
    for binding in ("node", "python", "wasm"):
        manifest = tomllib.loads((root / "bindings" / binding / "Cargo.toml").read_text(encoding="utf-8"))
        dependency = manifest["dependencies"]["document-svg"]
        assert "format-plugins" not in dependency.get("features", []), binding
        assert "format-plugins" not in str(manifest.get("features", {})), binding


def test_followed_sources_are_named_and_their_licenses_bundled():
    root = Path(__file__).resolve().parents[1]
    spec = importlib.util.spec_from_file_location("audit_licenses", root / "scripts/audit-licenses.py")
    audit = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(audit)
    bundle = (root / "THIRD_PARTY_LICENSES.txt").read_text(encoding="utf-8")
    for file, subject in audit.SOURCE_NOTICES.items():
        text = (root / "licenses" / file).read_text(encoding="utf-8")
        assert subject in bundle
        assert audit.normalize_license_text(text).rstrip() in bundle
    for binding in ("node", "python", "python/legal", "wasm"):
        copy = root / "bindings" / binding / "THIRD_PARTY_LICENSES.txt"
        assert copy.read_text(encoding="utf-8") == bundle

    # Every source file the notices name points back to them at its head.
    notices = (root / "THIRD_PARTY_NOTICES.md").read_text(encoding="utf-8")
    section = notices.split("## draw.io, mxGraph and rough.js")[1].split("\n## ")[0]
    named = set(re.findall(r"(\w+\.rs)`", section))
    assert {"artwork.rs", "bpmn.rs", "flowchart.rs", "mod.rs", "shapes.rs"} <= named
    for name in named:
        source = (root / "src/drawio" / name).read_text(encoding="utf-8")
        head = source[: re.search(r"^[^/\n]", source, re.M).start()]
        assert "THIRD_PARTY_NOTICES.md" in head, name
    # Shapes and marks converted from the stencil libraries are listed.
    for outline in ("mxgraph.basic.smiley", "compensation", "half_circle", "pointed_oval"):
        assert outline in section
