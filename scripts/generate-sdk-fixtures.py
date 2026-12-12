#!/usr/bin/env python3
"""Write the annotation SDK compatibility fixtures.

    python3 scripts/generate-sdk-fixtures.py            # rewrite tests/fixtures/sdk
    python3 scripts/generate-sdk-fixtures.py --check    # fail if they differ

Every file is synthetic and deterministic, written here from scratch: no
third-party or user document is used. The documents exercise what anchors
must survive: a PDF page with a CropBox and /Rotate 90 drawn through nested
`cm` transforms, an SVG whose viewBox does not start at 0,0 under nested
group transforms, a DXF in model space, and two revisions each of a report
PDF and a draw.io flow for re-anchoring. Beside them it writes annotation
sidecars, a limited-patch case, and cases.json: the ground truth and the
outcomes the benchmark and tests expect. The expected outputs
(tests/fixtures/sdk/expected) are written by the Rust test suite with
DOCSVG_UPDATE_SDK_FIXTURES=1, and the SHA-256 of each document is recorded in
tests/fixtures/sdk/provenance.json.
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/fixtures/sdk/documents"
PROVENANCE = ROOT / "tests/fixtures/sdk/provenance.json"


def pdf(pages):
    """A PDF with Helvetica as /F1. pages: list of (page dictionary extras, content)."""
    objects = []

    def add(body):
        objects.append(body if isinstance(body, bytes) else body.encode("latin-1"))
        return len(objects)

    catalog = add("")
    pages_obj = add("")
    font = add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>")
    kids = []
    for extra, content in pages:
        data = content.encode("latin-1")
        stream = add(b"<< /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")
        kids.append(add(f"<< /Type /Page /Parent {pages_obj} 0 R /Resources << /Font << /F1 {font} 0 R >> >> /Contents {stream} 0 R {extra} >>"))
    objects[catalog - 1] = f"<< /Type /Catalog /Pages {pages_obj} 0 R >>".encode()
    objects[pages_obj - 1] = f"<< /Type /Pages /Kids [{' '.join(f'{k} 0 R' for k in kids)}] /Count {len(kids)} >>".encode()
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objects) + 1} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    return bytes(out)


def text(x, y, size, words):
    return f"BT /F1 {size} Tf {x} {y} Td ({words}) Tj ET\n"


# A page whose visible area (CropBox) is not the MediaBox and which the
# viewer turns a quarter clockwise. Shapes sit at known PDF user-space
# coordinates; the ground truth in provenance.json lists them.
ROTATED = pdf([(
    "/MediaBox [0 0 612 792] /CropBox [36 36 576 756] /Rotate 90",
    "0.8 0.1 0.1 rg 100 600 120 40 re f\n"
    "q 1 0 0 1 300 400 cm q 0.8660254 0.5 -0.5 0.8660254 0 0 cm 0 0.4 0.8 rg 0 0 80 30 re f Q Q\n"
    "q 2 0 0 2 50 100 cm 0.1 0.6 0.2 rg 10 10 25 15 re f Q\n"
    + text(100, 500, 14, "Inspection required")
    + text(100, 300, 12, "Inspection required")
    + text(320, 200, 12, "Valve V-101"),
)])


def report(lines, offset):
    content = "0.9 0.9 0.9 rg 40 740 532 30 re f\n" + text(50, 750, 16, "Quarterly inspection report")
    y = 700 - offset
    for line in lines:
        content += text(50, y, 12, line)
        y -= 24
    return pdf([("/MediaBox [0 0 612 792]", content)])


REPORT_V1 = report(["Site: North plant", "Pump P-7: vibration high", "Valve V-101: leaking", "Total findings: 2"], 0)
# The second revision adds a line above, so everything below moves down,
# rewrites one finding and repeats a line, which makes it ambiguous.
REPORT_V2 = report(["Site: North plant", "Inspector: K. Sato", "Pump P-7: vibration high", "Valve V-101: replaced",
                    "Total findings: 2", "Total findings: 2"], 0)


def drawio(cells):
    body = ['<mxfile host="docsvg-fixture"><diagram id="flow" name="Flow"><mxGraphModel dx="800" dy="600" grid="1" '
            'gridSize="10" page="1" pageWidth="600" pageHeight="300"><root><mxCell id="0"/><mxCell id="1" parent="0"/>']
    for cell_id, label, x, y in cells:
        body.append(f'<mxCell id="{cell_id}" value="{label}" style="rounded=1;whiteSpace=wrap;html=1;" vertex="1" parent="1">'
                    f'<mxGeometry x="{x}" y="{y}" width="120" height="60" as="geometry"/></mxCell>')
    body.append("</root></mxGraphModel></diagram></mxfile>\n")
    return "".join(body).encode()


FLOW_V1 = drawio([("pump-1", "Pump", 40, 40), ("valve-1", "Valve", 220, 40), ("tank-1", "Tank", 400, 40),
                  ("gauge-1", "Gauge", 40, 180)])
# Pump moved, the valve replaced by two new valves, tank unchanged, the
# gauge removed.
FLOW_V2 = drawio([("pump-1", "Pump", 60, 160), ("valve-2", "Valve", 220, 40), ("valve-3", "Valve", 220, 200),
                  ("tank-1", "Tank", 400, 40)])

# A viewBox away from the origin, scaled by width and height, with nested
# group transforms.
VIEWBOX_SVG = b"""<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="100 50 400 300">
  <rect x="120" y="70" width="60" height="40" fill="#c33"/>
  <g transform="translate(300 200)">
    <g transform="rotate(30)">
      <rect x="0" y="0" width="50" height="20" fill="#36c"/>
    </g>
    <g transform="scale(2) translate(10 5)">
      <rect x="0" y="0" width="20" height="10" fill="#3a3"/>
    </g>
  </g>
  <text x="150" y="300" font-size="12">Nested label</text>
</svg>
"""


def dxf():
    lines = ["0", "SECTION", "2", "ENTITIES"]
    def line(layer, x1, y1, x2, y2):
        lines.extend(["0", "LINE", "8", layer, "10", str(x1), "20", str(y1), "11", str(x2), "21", str(y2)])
    for (x1, y1, x2, y2) in [(0, 0, 1000, 0), (1000, 0, 1000, 600), (1000, 600, 0, 600), (0, 600, 0, 0)]:
        line("WALLS", x1, y1, x2, y2)
    line("PIPES", 200, 300, 800, 300)
    lines.extend(["0", "ENDSEC", "0", "EOF"])
    return ("\n".join(lines) + "\n").encode()


# ---------------------------------------------------------------------------
# Annotation sidecars, limited-patch cases and the expectations the
# benchmark (docsvg annotate bench) and the Rust tests hold them to.

DOCUMENT_IDS = {
    "rotated-cropped.pdf": "fixture-rotated",
    "report-v1.pdf": "fixture-report",
    "report-v2.pdf": "fixture-report",
    "flow-v1.drawio": "fixture-flow",
    "flow-v2.drawio": "fixture-flow",
    "viewbox-nested.svg": "fixture-viewbox",
    "plan.dxf": "fixture-plan",
}


def selector(kind, **fields):
    """A selector of `kind` ("rect" is a RectSelector, "textQuote" a TextQuoteSelector)."""
    return {"type": kind[0].upper() + kind[1:] + "Selector", **fields}


def annotation(ident, document, page, selectors, origin, label, comment=None, status=None):
    body = {"kind": "label", "label": label}
    if comment:
        body["comment"] = comment
    if origin == "manual":
        origin_value = {"type": "manual", "author": "fixture-reviewer"}
        status = status or "accepted"
    else:
        origin_value = {"type": "ai", "provider": "fixture", "model": "fixture-model", "runId": "run-1",
                        "promptVersion": "p1", "confidence": 0.8,
                        "evidence": [{"kind": "text", "note": "synthetic"}]}
        status = status or "needs_review"
    return {
        "schemaVersion": "1.0",
        "id": ident,
        "target": {"documentId": DOCUMENT_IDS[document], "sourceSha256": hashlib.sha256(DOCUMENTS[document]).hexdigest(),
                   "pageId": page, "selectors": selectors},
        "body": body,
        "origin": origin_value,
        "review": {"status": status, "requiresReview": status in ("proposed", "needs_review")},
        "revision": 1,
        "created": "2026-01-01T00:00:00Z",
    }


def sidecar(document, annotations):
    return {
        "schemaVersion": "1.0",
        "documentId": DOCUMENT_IDS[document],
        "sourceSha256": hashlib.sha256(DOCUMENTS[document]).hexdigest(),
        "revision": len(annotations),
        "annotations": annotations,
    }


def sidecars():
    p = "page-0001"
    rotated = "rotated-cropped.pdf"
    viewbox = "viewbox-nested.svg"
    report = "report-v1.pdf"
    flow = "flow-v1.drawio"
    plan = "plan.dxf"
    return {
        "rotated-cropped.json": sidecar(rotated, [
            annotation("red-box", rotated, p, [selector("element", id="pdf-path-1-1"),
                                                selector("rect", space="source", x=100, y=600, width=120, height=40)],
                       "manual", "equipment"),
            annotation("blue-box", rotated, p, [selector("rect", space="normalized", x=0.5, y=0.45, width=0.11, height=0.18)],
                       "manual", "equipment"),
            annotation("any-inspection", rotated, p, [selector("textQuote", exact="Inspection required")], "ai", "finding"),
            annotation("second-inspection", rotated, p, [selector("textQuote", exact="Inspection required", suffix="\nValve")],
                       "ai", "finding"),
            annotation("valve-tap", rotated, p, [selector("point", space="pixel", viewport={"width": 1440, "height": 1080, "devicePixelRatio": 1},
                                                          x=332, y=632)], "manual", "valve"),
            annotation("missing", rotated, p, [selector("element", id="pdf-path-9-9")], "manual", "equipment"),
            annotation("disagreeing", rotated, p, [selector("element", id="pdf-path-1-1"),
                                                   selector("rect", x=10, y=10, width=20, height=20)], "ai", "equipment"),
            annotation("two-shapes", rotated, p, [selector("multiRegion", selectors=[selector("element", id="pdf-path-1-1"),
                                                                                    selector("element", id="pdf-path-1-3")])],
                       "manual", "equipment"),
        ]),
        "viewbox-nested.json": sidecar(viewbox, [
            annotation("red", viewbox, p, [selector("rect", space="source", x=120, y=70, width=60, height=40)], "manual", "shape"),
            annotation("turned", viewbox, p, [selector("polygon", space="source",
                                                       points=[[285, 195], [350, 195], [350, 250], [285, 250]])], "manual", "shape"),
            annotation("scaled", viewbox, p, [selector("element", id="svg-rect-3")], "ai", "shape"),
            annotation("label", viewbox, p, [selector("textQuote", exact="Nested label")], "ai", "text"),
            annotation("leader", viewbox, p, [selector("polyline", points=[[20, 20], [220, 160]])], "manual", "leader"),
        ]),
        "report-v1.json": sidecar(report, [
            annotation("header", report, p, [selector("rect", x=38, y=20, width=538, height=34)], "manual", "header"),
            annotation("pump", report, p, [selector("element", id="pdf-text-1-4")], "manual", "finding"),
            annotation("site", report, p, [selector("textQuote", exact="Site: North plant")], "manual", "site"),
            annotation("valve", report, p, [selector("textQuote", exact="Valve V-101: leaking")], "ai", "finding"),
            annotation("total", report, p, [selector("textQuote", exact="Total findings: 2")], "manual", "total"),
        ]),
        "flow-v1.json": sidecar(flow, [
            annotation("pump", flow, p, [selector("element", id="drawio-pump-1")], "manual", "pump"),
            annotation("valve", flow, p, [selector("element", id="drawio-valve-1"), selector("textQuote", exact="Valve")],
                       "ai", "valve"),
            annotation("tank", flow, p, [selector("source", sourceId="tank-1")], "manual", "tank"),
            annotation("gauge", flow, p, [selector("element", id="drawio-gauge-1")], "manual", "gauge"),
        ]),
        "plan.json": sidecar(plan, [
            annotation("pipe", plan, p, [selector("polyline", space="source", points=[[200, 300], [800, 300]])], "manual", "pipe"),
            annotation("room", plan, p, [selector("rect", space="source", x=-10, y=-10, width=1020, height=620)], "manual", "room"),
        ]),
    }


# A page SVG and edits to it, for the unintended-change rate of a limited
# patch: only the valve may change.
PATCH_BEFORE = b"""<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120" viewBox="0 0 300 120">
  <rect id="pump" x="10" y="10" width="80" height="40" fill="#ddd" stroke="#333"/>
  <rect id="valve" x="110" y="10" width="80" height="40" fill="#ddd" stroke="#333"/>
  <rect id="tank" x="210" y="10" width="80" height="40" fill="#ddd" stroke="#333"/>
  <text id="caption" x="10" y="90" font-size="12">Line 3</text>
</svg>
"""
PATCH_LIMITED = PATCH_BEFORE.replace(b'id="valve" x="110" y="10" width="80" height="40" fill="#ddd"',
                                     b'id="valve" x="110" y="10" width="80" height="40" fill="#fc6"')
PATCH_SPILL = (PATCH_LIMITED.replace(b'id="pump" x="10" y="10" width="80" height="40" fill="#ddd" stroke="#333"',
                                     b'id="pump" x="10" y="10" width="80" height="40" fill="#ddd" stroke="#c00"')
               .replace(b"Line 3", b"Line 3 (edited)"))

PATCHES = {
    "patches/before.svg": PATCH_BEFORE,
    "patches/limited.svg": PATCH_LIMITED,
    "patches/spill.svg": PATCH_SPILL,
}

CASES = {
    "schemaVersion": "1.0",
    "tolerancePt": 0.5,
    "documents": [
        {"name": name.rsplit(".", 1)[0], "file": f"documents/{name}", "documentId": DOCUMENT_IDS[name]}
        for name in sorted(DOCUMENT_IDS)
    ],
    # Boxes in each source's own space (PDF user space, SVG user units, DXF
    # drawing units) and the element the converter draws them as.
    "groundTruth": [
        {"document": "rotated-cropped", "elementId": "pdf-path-1-1", "sourceBox": [100, 600, 220, 640],
         "what": "rectangle on a CropBox page turned by /Rotate 90"},
        {"document": "rotated-cropped", "elementId": "pdf-path-1-2", "sourceBox": [285.0, 400.0, 369.282032, 465.980762],
         "what": "rectangle turned 30 degrees inside a translated cm"},
        {"document": "rotated-cropped", "elementId": "pdf-path-1-3", "sourceBox": [70, 120, 120, 150],
         "what": "rectangle scaled by a nested cm"},
        {"document": "viewbox-nested", "elementId": "svg-rect-1", "sourceBox": [120, 70, 180, 110],
         "what": "rectangle under a viewBox starting at 100,50"},
        {"document": "viewbox-nested", "elementId": "svg-poly-2", "sourceBox": [290.0, 200.0, 343.30127, 242.320508],
         "what": "rectangle turned 30 degrees in nested groups"},
        {"document": "viewbox-nested", "elementId": "svg-rect-3", "sourceBox": [320, 210, 360, 230],
         "what": "rectangle scaled and translated in nested groups"},
        {"document": "plan", "elementId": "@0.0", "sourceBox": [200, 300, 800, 300],
         "what": "DXF line in model space, y up"},
    ],
    "resolve": [
        {"sidecar": "annotations/rotated-cropped.json", "document": "rotated-cropped", "expected": {
            "red-box": "resolved", "blue-box": "resolved", "any-inspection": "ambiguous",
            "second-inspection": "resolved", "valve-tap": "resolved", "missing": "orphaned",
            "disagreeing": "ambiguous", "two-shapes": "resolved"}},
        {"sidecar": "annotations/viewbox-nested.json", "document": "viewbox-nested", "expected": {
            "red": "resolved", "turned": "resolved", "scaled": "resolved", "label": "resolved", "leader": "resolved"}},
        {"sidecar": "annotations/report-v1.json", "document": "report-v1", "expected": {
            "header": "resolved", "pump": "resolved", "site": "resolved", "valve": "resolved", "total": "resolved"}},
        {"sidecar": "annotations/flow-v1.json", "document": "flow-v1", "expected": {
            "pump": "resolved", "valve": "resolved", "tank": "resolved", "gauge": "resolved"}},
        {"sidecar": "annotations/plan.json", "document": "plan", "expected": {"pipe": "resolved", "room": "resolved"}},
    ],
    "elementsInRegion": [
        {"sidecar": "annotations/rotated-cropped.json", "document": "rotated-cropped", "annotationId": "blue-box",
         "elementIds": ["pdf-path-1-2"]},
        {"sidecar": "annotations/rotated-cropped.json", "document": "rotated-cropped", "annotationId": "valve-tap",
         "elementIds": ["pdf-text-1-6"]},
        {"sidecar": "annotations/viewbox-nested.json", "document": "viewbox-nested", "annotationId": "red",
         "elementIds": ["svg-rect-1"]},
        {"sidecar": "annotations/viewbox-nested.json", "document": "viewbox-nested", "annotationId": "turned",
         "elementIds": ["svg-poly-2"]},
    ],
    "reanchor": [
        {"sidecar": "annotations/report-v1.json", "from": "report-v1", "to": "report-v2", "expected": {
            "header": "resolved", "pump": "resolved", "site": "resolved", "valve": "orphaned", "total": "ambiguous"}},
        {"sidecar": "annotations/flow-v1.json", "from": "flow-v1", "to": "flow-v2", "expected": {
            "pump": "resolved", "valve": "ambiguous", "tank": "resolved", "gauge": "orphaned"}},
    ],
    "patches": [
        {"name": "limited", "before": "patches/before.svg", "after": "patches/limited.svg", "allowed": ["valve"],
         "expectedUnintended": []},
        {"name": "spill", "before": "patches/before.svg", "after": "patches/spill.svg", "allowed": ["valve"],
         "expectedUnintended": ["caption", "pump"]},
    ],
}


DOCUMENTS = {
    "rotated-cropped.pdf": ROTATED,
    "report-v1.pdf": REPORT_V1,
    "report-v2.pdf": REPORT_V2,
    "flow-v1.drawio": FLOW_V1,
    "flow-v2.drawio": FLOW_V2,
    "viewbox-nested.svg": VIEWBOX_SVG,
    "plan.dxf": dxf(),
}


def outputs():
    """Every file this script writes, by path under tests/fixtures/sdk."""
    files = {f"documents/{name}": data for name, data in DOCUMENTS.items()}
    files.update({f"annotations/{name}": (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()
                  for name, value in sidecars().items()})
    files.update(PATCHES)
    files["cases.json"] = (json.dumps(CASES, indent=2) + "\n").encode()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true", help="fail if a document differs from what this writes")
    args = parser.parse_args()
    provenance = {
        "generator": "scripts/generate-sdk-fixtures.py",
        "description": "Synthetic documents for the annotation SDK fixtures: rotation, CropBox, nested transforms, a non-zero viewBox, DXF model space, and two revisions for re-anchoring.",
        "sha256": {f"tests/fixtures/sdk/documents/{name}": hashlib.sha256(data).hexdigest()
                   for name, data in sorted(DOCUMENTS.items())},
    }
    sdk = ROOT / "tests/fixtures/sdk"
    files = outputs()
    if args.check:
        stale = [name for name, data in files.items()
                 if not (sdk / name).exists() or (sdk / name).read_bytes() != data]
        if not PROVENANCE.exists() or json.loads(PROVENANCE.read_text()) != provenance:
            stale.append("provenance.json")
        if stale:
            print("out of date: " + ", ".join(stale), file=sys.stderr)
            return 1
        return 0
    for name, data in files.items():
        (sdk / name).parent.mkdir(parents=True, exist_ok=True)
        (sdk / name).write_bytes(data)
    PROVENANCE.write_text(json.dumps(provenance, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
