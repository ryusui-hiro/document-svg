#!/usr/bin/env python3
"""Draw the architecture diagrams of the guides with docsvg itself.

The diagrams are written as draw.io files in docs/diagrams/, one per language,
from the layout below, then converted by docsvg into site/assets/diagrams/.
The site build only copies nothing and runs nothing: it links the SVGs. So the
pages stay the same on every machine, manifest.json records which source and
which SVG belong together, and --check (run by tests/test_site.py) fails when
a source no longer matches this script or an SVG no longer matches its source.

    python3 scripts/make-diagrams.py                       # write sources and SVGs
    python3 scripts/make-diagrams.py --docsvg target/release/docsvg
    python3 scripts/make-diagrams.py --check               # no docsvg needed
"""

import argparse
import hashlib
from html import escape
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCES = ROOT / "docs/diagrams"
OUTPUT = ROOT / "site/assets/diagrams"
MANIFEST = OUTPUT / "manifest.json"
LANGS = ("en", "ja", "zh")

# Fill and outline per kind of box, close to the site's palette.
STYLES = {
    "input": "rounded=1;whiteSpace=wrap;html=1;fillColor=#F1F5F9;strokeColor=#64748B;fontColor=#0F172A;",
    "step": "rounded=1;whiteSpace=wrap;html=1;fillColor=#DBEAFE;strokeColor=#3454D1;fontColor=#0F172A;",
    "model": "rounded=1;whiteSpace=wrap;html=1;fillColor=#EDE9FE;strokeColor=#7C4DD6;fontColor=#0F172A;",
    "write": "rounded=1;whiteSpace=wrap;html=1;fillColor=#DCFCE7;strokeColor=#1A7F37;fontColor=#0F172A;",
    "output": "shape=document;whiteSpace=wrap;html=1;size=0.12;fillColor=#FFFFFF;strokeColor=#64748B;fontColor=#0F172A;",
    "limit": "rounded=1;whiteSpace=wrap;html=1;dashed=1;fillColor=#FEF3C7;strokeColor=#9A6200;fontColor=#3F2D00;",
}
EDGE = "edgeStyle=orthogonalEdgeStyle;rounded=0;html=1;endArrow=block;endFill=1;strokeColor=#334155;fontColor=#334155;"
DASHED = EDGE + "dashed=1;endArrow=open;"


def label(title, detail=""):
    """A box label: the title in bold, then a smaller line of detail."""
    return {lang: (f"<b>{escape(title[lang])}</b>" + (f"<br>{escape(detail[lang])}" if detail else ""))
            for lang in LANGS}


def same(text):
    return {lang: text for lang in LANGS}


# name -> (page title, boxes, edges). A box is (id, kind, x, y, w, h, label);
# an edge is (source, target, label or None, dashed).
DIAGRAMS = {
    "pipeline": (
        {"en": "From a file to SVG pages", "ja": "ファイルから SVG ページまで", "zh": "从文件到 SVG 页面"},
        [
            ("file", "input", 20, 40, 130, 70, label({"en": "Input file", "ja": "入力ファイル", "zh": "输入文件"},
                                                     same(".pdf .pptx .dxf …"))),
            ("detect", "step", 190, 40, 160, 70, label({"en": "Detect", "ja": "形式の判定", "zh": "识别格式"},
                                                        same("SourceFormat::detect"))),
            ("reader", "step", 390, 40, 170, 70, label({"en": "Reader", "ja": "読み込み処理", "zh": "读取器"},
                                                        same("src/<family>/<format>.rs"))),
            ("ir", "model", 710, 40, 160, 70, label({"en": "Page IR", "ja": "ページ IR", "zh": "页面 IR"},
                                                     same("ir::Page, Node, warnings"))),
            ("writer", "write", 610, 190, 180, 70, label({"en": "SVG writer", "ja": "SVG の書き出し", "zh": "SVG 写出"},
                                                        same("PageSink · svg::write_page"))),
            ("bytes", "write", 820, 190, 180, 70, label({"en": "In memory", "ja": "メモリ上", "zh": "内存中"},
                                                        same("BytePageSink · convert_bytes"))),
            ("files", "output", 610, 310, 180, 80, label({"en": "Files", "ja": "ファイル", "zh": "文件"},
                                                         same("page-NNNN.svg, conversion.json"))),
            ("callback", "output", 820, 310, 180, 80, label(
                {"en": "Your code", "ja": "呼び出し側", "zh": "调用方"},
                {"en": "preview(), WebAssembly", "ja": "preview()、WebAssembly", "zh": "preview()、WebAssembly"})),
            ("limits", "limit", 330, 190, 210, 90, label(
                {"en": "Limits on every read", "ja": "読み取りごとの上限", "zh": "每次读取都有上限"},
                same("max_input_bytes · max_zip_entry_bytes · max_xml_events · max_pages"))),
        ],
        [
            ("file", "detect", None, False),
            ("detect", "reader", None, False),
            ("reader", "ir", {"en": "one page at a time", "ja": "1 ページずつ", "zh": "逐页"}, False),
            ("ir", "writer", None, False),
            ("ir", "bytes", None, False),
            ("writer", "files", None, False),
            ("bytes", "callback", None, False),
            ("limits", "reader", None, True),
        ],
    ),
    "after": (
        {"en": "Tidying SVG and going back", "ja": "SVG の整形と書き戻し", "zh": "整理 SVG 与写回"},
        [
            ("svg", "input", 20, 150, 140, 70, label({"en": "SVG pages", "ja": "SVG ページ", "zh": "SVG 页面"},
                                                     same("page-NNNN.svg / .svgz"))),
            ("transform", "step", 220, 30, 190, 70, label(
                {"en": "transform", "ja": "transform", "zh": "transform"}, same("transform_svg · src/transform/"))),
            ("parse", "step", 220, 210, 190, 70, label(
                {"en": "SVG reader", "ja": "SVG の読み込み", "zh": "SVG 读取"}, same("src/svg/"))),
            ("tidy", "output", 470, 25, 210, 80, label(
                {"en": "Smaller or recoloured SVG", "ja": "小さく・色を変えた SVG", "zh": "更小或换色的 SVG"},
                same("--minify --precision --monochrome --responsive"))),
            ("reverse", "model", 470, 210, 190, 70, label(
                {"en": "reverse", "ja": "reverse", "zh": "reverse"}, same("svg_to_document · src/reverse.rs"))),
            ("office", "output", 720, 120, 260, 70, label(
                {"en": "Office and PDF", "ja": "Office と PDF", "zh": "Office 与 PDF"},
                {"en": "each page as a vector picture", "ja": "各ページをベクター画像として", "zh": "每页作为矢量图片"})),
            ("drawio", "output", 720, 210, 260, 70, label(
                same("draw.io"),
                {"en": "editable shapes if the source is embedded", "ja": "ソースを埋め込めば編集できる図形",
                 "zh": "嵌入了源文件时为可编辑图形"})),
            ("cad", "output", 720, 300, 260, 70, label(
                {"en": "CAD, 3D, images, code", "ja": "CAD・3D・画像・コード", "zh": "CAD、3D、图像、代码"},
                {"en": "geometry, pixels or components", "ja": "形状、画素、コンポーネント", "zh": "几何、像素或组件"})),
        ],
        [
            ("svg", "transform", None, False),
            ("svg", "parse", None, False),
            ("transform", "tidy", None, False),
            ("parse", "reverse", None, False),
            ("reverse", "office", None, False),
            ("reverse", "drawio", None, False),
            ("reverse", "cad", None, False),
        ],
    ),
    "library": (
        {"en": "Keeping converted files in a library", "ja": "変換結果をライブラリに保存する", "zh": "把转换结果保存到资料库"},
        [
            ("file", "input", 20, 120, 140, 70, label({"en": "Input file", "ja": "入力ファイル", "zh": "输入文件"},
                                                      same("report.pdf"))),
            ("add", "step", 200, 120, 200, 70, label(same("library add"), {
                "en": "SHA-256 + options + version → id", "ja": "SHA-256 + 設定 + 版 → ID",
                "zh": "SHA-256 + 选项 + 版本 → ID"})),
            ("entry", "write", 610, 20, 220, 270, label(same("entries/<id>/"),
                                                        same("entry.json · page-NNNN.svg · conversion.json · source/"))),
            ("find", "step", 900, 20, 230, 70, label(same("list · find · show"), {
                "en": "by title, tag or the file's bytes", "ja": "タイトル・タグ・ファイルの中身で",
                "zh": "按标题、标签或文件内容"})),
            ("path", "step", 900, 120, 230, 70, label(same("path --page N"), {
                "en": "the absolute path of a page", "ja": "ページの絶対パス", "zh": "页面的绝对路径"})),
            ("export", "step", 900, 220, 230, 70, label(same("export · reverse"), {
                "en": "copy out, or back to Office", "ja": "書き出し、Office への書き戻し", "zh": "导出或写回 Office"})),
            ("web", "output", 1190, 120, 200, 70, label(
                {"en": "Links", "ja": "参照", "zh": "引用"}, same("Markdown · HTML <img>"))),
            ("share", "output", 1190, 220, 200, 70, label(
                {"en": "Shared copies", "ja": "共有用のコピー", "zh": "共享副本"}, same("folder · .pptx · .drawio"))),
            ("agent", "limit", 610, 340, 220, 70, label(
                {"en": "AI assistant", "ja": "AI アシスタント", "zh": "AI 助手"},
                {"en": "checks the library first", "ja": "先にライブラリを確認", "zh": "先查资料库"})),
        ],
        [
            ("file", "add", None, False),
            ("add", "entry", {"en": "new: convert · same: reuse", "ja": "新規は変換・同じなら再利用",
                              "zh": "新文件转换·相同则复用"}, False),
            ("entry", "find", None, False),
            ("entry", "path", None, False),
            ("entry", "export", None, False),
            ("path", "web", None, False),
            ("export", "share", None, False),
            ("agent", "entry", None, True),
        ],
    ),
}


def drawio(name, lang):
    """The draw.io file for one diagram in one language, always the same bytes."""
    title, boxes, edges = DIAGRAMS[name]
    width = max(x + w for _, _, x, _, w, _, _ in boxes) + 20
    height = max(y + h for _, _, _, y, _, h, _ in boxes) + 20
    cells = ['        <mxCell id="0"/>', '        <mxCell id="1" parent="0"/>']
    for ident, kind, x, y, w, h, text in boxes:
        cells.append(f'        <mxCell id="{ident}" value="{escape(text[lang], quote=True)}" style="{STYLES[kind]}" '
                     f'vertex="1" parent="1">\n          <mxGeometry x="{x}" y="{y}" width="{w}" height="{h}" '
                     f'as="geometry"/>\n        </mxCell>')
    for n, (source, target, text, dashed) in enumerate(edges, start=1):
        value = escape(text[lang], quote=True) if text else ""
        cells.append(f'        <mxCell id="e{n}" value="{value}" style="{DASHED if dashed else EDGE}" edge="1" '
                     f'parent="1" source="{source}" target="{target}">\n'
                     f'          <mxGeometry relative="1" as="geometry"/>\n        </mxCell>')
    return (f'<mxfile host="document-svg" version="1.0">\n'
            f'  <diagram id="{name}" name="{escape(title[lang], quote=True)}">\n'
            f'    <mxGraphModel dx="{width}" dy="{height}" grid="0" pageWidth="{width}" pageHeight="{height}" '
            f'background="#FFFFFF">\n      <root>\n' + "\n".join(cells) + "\n      </root>\n    </mxGraphModel>\n"
            "  </diagram>\n</mxfile>\n")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def outputs():
    """Every source file this script writes: path -> bytes."""
    return {SOURCES / f"{name}.{lang}.drawio": drawio(name, lang).encode("utf-8")
            for name in DIAGRAMS for lang in LANGS}


def check():
    """Problems with the committed sources, SVGs and manifest, without running docsvg."""
    problems = []
    for path, data in outputs().items():
        if not path.exists() or path.read_bytes() != data:
            problems.append(f"{path.relative_to(ROOT)} does not match scripts/make-diagrams.py")
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8")) if MANIFEST.exists() else {"diagrams": {}}
    for name in DIAGRAMS:
        for lang in LANGS:
            key = f"{name}.{lang}"
            entry = manifest["diagrams"].get(key)
            source, svg = SOURCES / f"{key}.drawio", OUTPUT / f"{key}.svg"
            if not entry or not svg.exists():
                problems.append(f"{svg.relative_to(ROOT)} is missing: run python3 scripts/make-diagrams.py")
                continue
            if source.exists() and entry["source_sha256"] != sha256(source.read_bytes()):
                problems.append(f"{svg.relative_to(ROOT)} was drawn from an older {source.name}")
            if entry["svg_sha256"] != sha256(svg.read_bytes()):
                problems.append(f"{svg.relative_to(ROOT)} was changed by hand")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if the sources or SVGs are out of date")
    parser.add_argument("--docsvg", default="target/release/docsvg", help="the docsvg executable to draw with")
    args = parser.parse_args()
    if args.check:
        problems = check()
        print(*problems, sep="\n", file=sys.stderr) if problems else print("diagrams are up to date")
        sys.exit(1 if problems else 0)
    docsvg = shutil.which(args.docsvg) or str(ROOT / args.docsvg)
    version = subprocess.run([docsvg, "--version"], check=True, capture_output=True, text=True).stdout.strip()
    SOURCES.mkdir(parents=True, exist_ok=True)
    OUTPUT.mkdir(parents=True, exist_ok=True)
    manifest = {"generator": "scripts/make-diagrams.py", "docsvg": version, "diagrams": {}}
    for path, data in outputs().items():
        path.write_bytes(data)
        key = path.name[: -len(".drawio")]
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder) / "out"
            subprocess.run([docsvg, str(path), "--output", str(out), "--no-metadata"], check=True,
                           capture_output=True)
            svg = (out / "page-0001.svg").read_bytes()
        (OUTPUT / f"{key}.svg").write_bytes(svg)
        manifest["diagrams"][key] = {"source": path.relative_to(ROOT).as_posix(),
                                     "source_sha256": sha256(data), "svg_sha256": sha256(svg)}
        print(f"drew {path.relative_to(ROOT)} -> site/assets/diagrams/{key}.svg")
    MANIFEST.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
