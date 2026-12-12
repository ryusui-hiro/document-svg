#!/usr/bin/env python3
"""Write the annotation session conformance fixtures.

    python3 scripts/generate-session-fixtures.py            # rewrite tests/fixtures/sdk-session
    python3 scripts/generate-session-fixtures.py --check    # fail if they differ

Every file is synthetic and deterministic, written here from scratch. Two
displays of one source are written as documents (manifest and element
index, the JSON `indexDocument` returns): layout A and layout B have the same
source hash, page size, converter version, options and rendition id, and
differ only in where the table row "Inlet pressure | 110 kPa" is drawn. The
converter version does not tell them apart; the display revision does.

Beside them: a sidecar of model proposals made on A, the command lists of the
scenarios (read-only, review, edit, lifecycle, and the layout change from A
to B) and cases.json, the outcome every runtime must report for each
command. The display revisions are computed here with the same definition as
document_svg::sdk::session::display_revision, and the Rust tests check that
the two agree. The example sessions in sessions/ and the re-created sessions
in expected/ are written by the Rust tests with
DOCSVG_UPDATE_SESSION_FIXTURES=1.
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/fixtures/sdk-session"

DOCUMENT_ID = "pump-record"
SOURCE_SHA = hashlib.sha256(b"document-svg session fixture: pump P-7 test record").hexdigest()
RENDITION = "rendition-fixture-1"
WIDTH, HEIGHT = 595.0, 842.0
SESSION = "session-a"
AT = "2026-12-12T09:00:00Z"


def row_texts(layout):
    """(element id, text, x, y) in paint order. Layout B moves row 1 only."""
    pressure_y = 190.0 if layout == "a" else 280.0
    return [
        ("t-title", "Pump P-7 test record", 56.0, 60.0),
        ("cell-h-item", "Item", 56.0, 150.0),
        ("cell-h-value", "Value", 300.0, 150.0),
        ("cell-r1-item", "Inlet pressure", 56.0, pressure_y),
        ("cell-r1-value", "110 kPa", 300.0, pressure_y),
        ("cell-r2-item", "Outlet temperature", 56.0, 220.0),
        ("cell-r2-value", "85 °C", 300.0, 220.0),
        ("cell-r3-item", "Flow", 56.0, 250.0),
        ("cell-r3-value", "12 m3/h", 300.0, 250.0),
    ]


def document(layout):
    elements = [{
        "elementId": "table-grid",
        "svgId": "table-grid",
        "depth": 0,
        "paintOrder": 0,
        "nodeType": "path",
        "role": "path",
        "contentKind": "vector",
        "bbox": {"x": 50.0, "y": 136.0, "width": 400.0, "height": 160.0},
        "transform": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        "visible": True,
        "opacity": 1.0,
        "approximate": False,
    }]
    lines = []
    offset = 0
    for order, (element_id, text, x, y) in enumerate(row_texts(layout), start=1):
        size = 16.0 if element_id == "t-title" else 12.0
        width = round(len(text) * size * 0.5, 3)
        top = y - size
        box = {"x": x, "y": top, "width": width, "height": size + 4.0}
        elements.append({
            "elementId": element_id,
            "svgId": element_id,
            "depth": 0,
            "paintOrder": order,
            "nodeType": "text",
            "role": "text",
            "contentKind": "text",
            "bbox": box,
            "quad": [[x, top], [x + width, top], [x + width, top + size + 4.0], [x, top + size + 4.0]],
            "transform": [1.0, 0.0, 0.0, 1.0, x, y],
            "visible": True,
            "opacity": 1.0,
            "approximate": True,
            "approximation": "text box estimated from the font size and advances, not from glyph outlines",
            "text": text,
            "textRange": [offset, offset + len(text)],
            "fontSize": size,
        })
        lines.append(text)
        offset += len(text) + 1
    page_text = "\n".join(lines)
    manifest = {
        "schemaVersion": "1.0",
        "documentId": DOCUMENT_ID,
        "sourceSha256": SOURCE_SHA,
        "sourceName": "pump-p7-record.pdf",
        "sourceFormat": "pdf",
        "sourceBytes": 4096,
        "renditionId": RENDITION,
        "converter": {
            "name": "document-svg",
            "version": "fixture",
            "optionsDigest": "sha256:" + "0" * 64,
            "options": {
                "includeMetadata": True,
                "precision": 5,
                "outlineEmbeddedPdfText": False,
                "embedDrawioSource": False,
                "rasterTones": 8,
                "rasterFidelity": "standard",
                "stencils": [],
            },
        },
        "coordinateSystem": {
            "unit": "pt",
            "origin": "top-left",
            "yAxis": "down",
            "matrix": "[a, b, c, d, e, f] maps (x, y) to (a*x + c*y + e, b*x + d*y + f)",
            "normalized": "x / page width and y / page height, 0..1, top-left origin",
        },
        "pageCount": 1,
        "pages": [{
            "pageId": "page-0001",
            "number": 1,
            "width": WIDTH,
            "height": HEIGHT,
            "viewBox": [0.0, 0.0, WIDTH, HEIGHT],
            "svg": "page-0001.svg",
            "elements": "page-0001.elements.json",
            "transforms": {
                "pageToNormalized": [1.0 / WIDTH, 0.0, 0.0, 1.0 / HEIGHT, 0.0, 0.0],
                "svgUserToPage": [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            },
            "elementCount": len(elements),
            "elementsTruncated": False,
            "textLength": len(page_text),
            "warnings": [],
        }],
        "warnings": [],
        "sourceLocators": {
            "format": "pdf",
            "available": False,
            "granularity": ["pdf-page", "pdf-resource"],
            "elementsWithLocator": 0,
            "elementsTotal": len(elements),
            "notes": "synthetic fixture: no source references; elements are located by page geometry and text",
        },
    }
    index = {
        "schemaVersion": "1.0",
        "documentId": DOCUMENT_ID,
        "pageId": "page-0001",
        "pageNumber": 1,
        "width": WIDTH,
        "height": HEIGHT,
        "text": page_text,
        "truncated": False,
        "elements": elements,
    }
    return {"manifest": manifest, "pages": [{"elements": index}]}


def number(value):
    return f"{round(value * 1000) / 1000 + 0.0:.3f}"


def display_revision(doc):
    """document_svg::sdk::session::display_revision, written again."""
    manifest = doc["manifest"]
    pages = []
    for page in manifest["pages"]:
        index = next(p["elements"] for p in doc["pages"] if p["elements"]["pageId"] == page["pageId"])
        elements = []
        for e in index["elements"]:
            box = e.get("bbox")
            quad = e.get("quad")
            elements.append([
                e["elementId"],
                e.get("parentId"),
                e["nodeType"],
                e["role"],
                [number(v) for v in (box["x"], box["y"], box["width"], box["height"])] if box else None,
                [number(v) for point in quad for v in point] if quad else None,
                e.get("text"),
                e.get("textRange"),
                e["visible"],
            ])
        pages.append([
            page["pageId"],
            [number(page["width"]), number(page["height"])],
            [number(v) for v in page["viewBox"]],
            [number(v) for v in page["transforms"]["svgUserToPage"]],
            index["text"],
            index["truncated"],
            elements,
        ])
    layout = ["document-svg/display/1", manifest["sourceSha256"], pages]
    text = json.dumps(layout, ensure_ascii=False, separators=(",", ":"))
    return "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest()


def proposal(identifier, selector, label, run="run-1"):
    return {
        "schemaVersion": "1.0",
        "id": identifier,
        "target": {
            "documentId": DOCUMENT_ID,
            "sourceSha256": SOURCE_SHA,
            "renditionId": RENDITION,
            "pageId": "page-0001",
            "selectors": [selector],
        },
        "body": {"kind": "label", "label": label},
        "origin": {"type": "ai", "provider": "fixture", "model": "fake-reader", "runId": run,
                   "promptVersion": "1", "confidence": None},
        "review": {"status": "needs_review", "requiresReview": True},
        "revision": 1,
    }


PRESSURE_RECT = {"type": "RectSelector", "x": 50.0, "y": 176.0, "width": 400.0, "height": 20.0}


def proposals():
    return {
        "schemaVersion": "1.0",
        "documentId": DOCUMENT_ID,
        "sourceSha256": SOURCE_SHA,
        "renditionId": RENDITION,
        "revision": 1,
        "annotations": [
            proposal("p-110-rect", PRESSURE_RECT, "pressure-reading"),
            proposal("p-110-cell", {"type": "ElementSelector", "id": "cell-r1-value"}, "pressure-value"),
            proposal("p-85", {"type": "TextQuoteSelector", "exact": "85 °C"}, "temperature-value"),
        ],
    }


def command(request, kind, revision_a, session=SESSION, at=AT, actor="reviewer-1", **fields):
    value = {"schemaVersion": "1.0", "requestId": request, "sessionId": session,
             "documentId": DOCUMENT_ID, "type": kind}
    if actor:
        value["actor"] = {"id": actor, "kind": "person"}
    if at:
        value["at"] = at
    value.update(fields)
    return value


def changing(request, kind, expected, display, **fields):
    return command(request, kind, None, expectedRevision=expected, expectedDisplayRevision=display, **fields)


def scenarios(display_a, display_b):
    """name -> (open options, commands, expected outcome per request)."""
    zoom1 = {"pageId": "page-0001", "viewport": {"width": 595.0, "height": 842.0, "devicePixelRatio": 1.0}, "rotation": 0}
    zoom2 = {"pageId": "page-0001", "viewport": {"width": 892.5, "height": 1263.0, "devicePixelRatio": 1.25}, "rotation": 0}
    turned = {"pageId": "page-0001", "viewport": {"width": 842.0, "height": 595.0, "devicePixelRatio": 2.0}, "rotation": 90}
    # The same drag over the "Inlet pressure | 110 kPa" row at zoom 1, at
    # zoom 1.5 with a device pixel ratio of 1.25, and with the page turned.
    drag1 = [[50.0, 176.0], [450.0, 196.0]]
    drag2 = [[x * 1.875 for x in point] for point in drag1]
    drag_turned = [[(HEIGHT - 196.0) * 2, 50.0 * 2], [(HEIGHT - 176.0) * 2, 450.0 * 2]]

    read_only = {
        "open": {"sessionId": SESSION, "createdAt": AT, "expiresAt": "2026-12-12T18:00:00Z",
                 "permissions": {"level": "read-only", "outputs": ["annotations"]},
                 "annotations": "annotations/proposals.json", "runtime": "native"},
        "commands": [
            command("ro-1", "read", None),
            command("ro-2", "view", None, view=zoom2),
            command("ro-3", "select", None, pageId="page-0001", region={"points": drag2}),
            command("ro-4", "export", None, format="annotations"),
            command("ro-5", "export", None, format="w3c"),
            changing("ro-6", "approve", 1, display_a, annotationId="p-110-rect"),
        ],
        "expected": {"ro-1": "applied", "ro-2": "applied", "ro-3": "permission_denied",
                     "ro-4": "applied", "ro-5": "output_not_allowed", "ro-6": "permission_denied"},
    }
    review = {
        "open": {"sessionId": SESSION, "createdAt": AT, "expiresAt": "2026-12-12T18:00:00Z",
                 "permissions": {"level": "review", "outputs": ["annotations", "decisions", "w3c"]},
                 "annotations": "annotations/proposals.json", "runtime": "native"},
        "commands": [
            command("rv-1", "view", None, view=zoom1),
            command("rv-2", "select", None, pageId="page-0001", region={"points": drag1}),
            command("rv-3", "view", None, view=zoom2),
            command("rv-4", "select", None, pageId="page-0001", region={"points": drag2}),
            command("rv-5", "select", None, pageId="page-0001", region={"points": drag_turned, "view": turned}),
            changing("rv-6", "approve", 1, display_a, annotationId="p-110-rect", note="row checked against the sheet"),
            # The same request sent again: the same result, nothing applied twice.
            changing("rv-6", "approve", 1, display_a, annotationId="p-110-rect", note="row checked against the sheet"),
            # Another host decided on revision 1 too: it came second.
            changing("rv-7", "reject", 1, display_a, annotationId="p-85", actor="reviewer-2"),
            # A request id reused for other content.
            changing("rv-6", "approve", 2, display_a, annotationId="p-85"),
            changing("rv-8", "approve", 2, display_a, annotationId="p-110-cell"),
            changing("rv-9", "reject", 3, display_a, annotationId="p-85", note="the reading is from the old sheet"),
            command("rv-10", "select", None, session="session-other", pageId="page-0001"),
            dict(command("rv-11", "read", None), documentId="another-document"),
            changing("rv-12", "edit", 4, display_a, remove="p-85"),
            changing("rv-13", "save", 4, display_a),
            command("rv-14", "confirmSave", None, revision=4),
            command("rv-15", "export", None, format="decisions"),
            changing("rv-16", "approve", 4, display_b, annotationId="p-85"),
            command("rv-17", "read", None),
        ],
        "expected": {"rv-1": "applied", "rv-2": "applied", "rv-3": "applied", "rv-4": "applied",
                     "rv-5": "applied", "rv-6": ["applied", "duplicate", "request_conflict"],
                     "rv-7": "stale_revision", "rv-8": "applied", "rv-9": "applied",
                     "rv-10": "session_mismatch", "rv-11": "document_mismatch", "rv-12": "permission_denied",
                     "rv-13": "applied", "rv-14": "applied", "rv-15": "applied",
                     "rv-16": "display_mismatch", "rv-17": "applied"},
    }
    manual = {
        "schemaVersion": "1.0",
        "id": "n-110",
        "target": {"documentId": DOCUMENT_ID, "pageId": "page-0001",
                   "selectors": [{"type": "ElementSelector", "id": "cell-r1-value"},
                                 {"type": "TextQuoteSelector", "exact": "110 kPa"}]},
        "body": {"kind": "comment", "comment": "Inlet pressure within range."},
        "origin": {"type": "manual", "author": "editor-1"},
        "review": {"status": "proposed"},
        "revision": 1,
    }
    changed = json.loads(json.dumps(manual))
    changed["body"]["comment"] = "Inlet pressure within range (limit 120 kPa)."
    nowhere = json.loads(json.dumps(manual))
    nowhere["id"] = "n-missing"
    nowhere["target"]["selectors"] = [{"type": "ElementSelector", "id": "no-such-cell"}]
    ambiguous = json.loads(json.dumps(manual))
    ambiguous["id"] = "n-cells"
    ambiguous["target"]["selectors"] = [{"type": "ElementSelector", "id": "cell-r1-value"},
                                        {"type": "ElementSelector", "id": "cell-r3-value"}]
    edit = {
        "open": {"sessionId": SESSION, "createdAt": AT,
                 "permissions": {"level": "edit", "outputs": ["annotations", "jsonl"]},
                 "runtime": "native"},
        "commands": [
            changing("ed-1", "edit", 0, display_a, annotation=manual, actor="editor-1"),
            changing("ed-2", "edit", 1, display_a, annotation=nowhere, actor="editor-1"),
            changing("ed-3", "edit", 1, display_a, annotation=ambiguous, actor="editor-1"),
            changing("ed-4", "approve", 1, display_a, annotationId="n-110", actor="editor-1"),
            changing("ed-5", "save", 2, display_a, actor="editor-1"),
            command("ed-6", "confirmSave", None, revision=2, actor="host"),
            # Changing what was approved sets it back to needs_review.
            changing("ed-7", "edit", 2, display_a, annotation=changed, actor="editor-1"),
            changing("ed-8", "propose", 3, display_a,
                     annotation=proposal("p-flow", {"type": "TextQuoteSelector", "exact": "12 m3/h"}, "flow-value"),
                     actor="model-1"),
            command("ed-9", "export", None, format="jsonl"),
            command("ed-10", "end", None, at="2026-12-12T10:00:00Z", actor="host"),
            changing("ed-11", "approve", 4, display_a, annotationId="p-flow", actor="editor-1"),
        ],
        "expected": {"ed-1": "applied", "ed-2": "invalid_annotation", "ed-3": "target_unresolved",
                     "ed-4": "applied", "ed-5": "applied", "ed-6": "applied", "ed-7": "applied",
                     "ed-8": "applied", "ed-9": "applied", "ed-10": "applied", "ed-11": "session_closed"},
    }
    lifecycle = {
        "open": {"sessionId": SESSION, "createdAt": AT, "expiresAt": "2026-12-12T12:00:00Z",
                 "permissions": {"level": "review", "outputs": ["annotations"]},
                 "annotations": "annotations/proposals.json", "runtime": "native"},
        "commands": [
            changing("lc-1", "approve", 1, display_a, annotationId="p-110-cell"),
            # The host renews the session but cannot widen it.
            command("lc-2", "renew", None, actor="host", expiresAt="2026-12-12T13:00:00Z",
                    permissions={"level": "edit", "outputs": ["annotations"]}),
            command("lc-3", "renew", None, actor="host", expiresAt="2026-12-12T13:00:00Z",
                    permissions={"level": "review", "outputs": []}),
            command("lc-4", "export", None, format="annotations"),
            command("lc-5", "renew", None, actor="host", expiresAt="not a time"),
            changing("lc-6", "approve", 2, display_a, annotationId="p-85", at="2026-12-12T13:00:00Z"),
            command("lc-7", "read", None, at="2026-12-12T13:30:00Z"),
        ],
        "expected": {"lc-1": "applied", "lc-2": "permission_denied", "lc-3": "applied",
                     "lc-4": "output_not_allowed", "lc-5": "invalid_command", "lc-6": "session_expired",
                     "lc-7": "applied"},
    }
    return {"read-only": read_only, "review": review, "edit": edit, "lifecycle": lifecycle}


def layout_change(display_a, display_b):
    """After the review scenario on A: re-create on B, work there, and re-create on A."""
    on_b = {"sessionId": "session-b", "createdAt": "2026-12-13T09:00:00Z",
            "permissions": {"level": "edit", "outputs": ["annotations", "decisions"]}, "runtime": "native"}
    on_a = {"sessionId": "session-a2", "createdAt": "2026-12-14T09:00:00Z",
            "permissions": {"level": "review", "outputs": ["annotations", "decisions"]}, "runtime": "native"}
    moved = proposal("p-110-rect", {"type": "RectSelector", "x": 50.0, "y": 266.0, "width": 400.0, "height": 20.0},
                     "pressure-reading")
    commands_b = [
        # The approval request made on A, sent again as it was: another session.
        changing("rv-6", "approve", 1, display_a, annotationId="p-110-rect", note="row checked against the sheet"),
        # Re-addressed to session B but still made on A's layout.
        changing("lb-1", "approve", 5, display_a, session="session-b", annotationId="p-110-rect"),
        changing("lb-2", "save", 5, display_a, session="session-b"),
        # Made on B: the rectangle no longer covers the row, so a person
        # specifies it again on B and decides again.
        changing("lb-3", "edit", 5, display_b, session="session-b", annotation=moved, actor="editor-1"),
        changing("lb-4", "approve", 6, display_b, session="session-b", annotationId="p-110-rect",
                 note="row moved in this layout; checked again"),
    ]
    return {
        "description": "The review session ends on layout A with every decision stored. Re-created on layout B (same source, page size, converter and rendition), no decision is carried over: each decided annotation is listed to specify again, with what its selectors find on B, and set back to needs_review, while the decisions made on A stay in the session. Requests made on A are refused on B. Re-created on A again, the annotations are exactly as they were on A.",
        "reopenOnB": {"from": "sessions/review.json", "document": "documents/layout-b.json", "options": on_b,
                      "expected": "expected/review-on-b.json",
                      "report": {"sameSource": True, "sameDisplay": False,
                                 "needsRespecify": ["p-110-rect", "p-110-cell", "p-85"], "restored": [],
                                 "recovered": 0}},
        "commandsOnB": {"session": "expected/review-on-b.json", "document": "documents/layout-b.json",
                        "commands": commands_b, "final": "expected/review-on-b-after.json",
                        "expected": {"rv-6": "session_mismatch", "lb-1": "display_mismatch",
                                     "lb-2": "display_mismatch", "lb-3": "applied", "lb-4": "applied"}},
        "reopenOnA": {"from": "expected/review-on-b.json", "document": "documents/layout-a.json", "options": on_a,
                      "expected": "expected/review-back-on-a.json", "sameAnnotationsAs": "sessions/review.json",
                      "report": {"sameSource": True, "sameDisplay": False,
                                 "needsRespecify": [], "restored": [], "recovered": 0}},
    }


def files():
    a, b = document("a"), document("b")
    display_a, display_b = display_revision(a), display_revision(b)
    out = {
        "documents/layout-a.json": a,
        "documents/layout-b.json": b,
        "annotations/proposals.json": proposals(),
    }
    cases = {
        "description": "Annotation session conformance: every runtime (Rust, the docsvg command, Node.js, WebAssembly) opens the sessions below, applies the commands in order and must report the outcome given for each request id: applied, duplicate, or the rejection code. A request id listed with several outcomes is sent that many times. Written by scripts/generate-session-fixtures.py.",
        "documentId": DOCUMENT_ID,
        "sourceSha256": SOURCE_SHA,
        "renditionId": RENDITION,
        "displayRevisions": {"layout-a": display_a, "layout-b": display_b},
        "scenarios": {},
        "layoutChange": layout_change(display_a, display_b),
        "zoomInvariant": {
            "description": "rv-2, rv-4 and rv-5 draw the same row at zoom 1, at zoom 1.5 with a device pixel ratio of 1.25, and on a page turned by 90 degrees: the selection is the same page-point selector and resolves to the same elements.",
            "requests": ["rv-2", "rv-4", "rv-5"],
            "selector": {**PRESSURE_RECT, "space": "page-pt"},
            "elementIds": ["cell-r1-item", "cell-r1-value"],
        },
        "capabilities": {
            "description": "What each runtime reports for the operations a session host needs beside the session. A host checks these instead of assuming.",
            "node": {"session": "supported", "render_svg": "approximate", "media": "unsupported", "index_document": "approximate"},
            "wasm": {"session": "supported", "render_svg": "unsupported", "media": "unsupported", "index_document": "approximate"},
            "mcp": {"session": "approximate", "render_svg": "approximate", "media": "approximate", "index_document": "approximate"},
        },
    }
    for name, scenario in scenarios(display_a, display_b).items():
        commands_file = f"commands/{name}.json"
        out[commands_file] = scenario["commands"]
        cases["scenarios"][name] = {
            "document": "documents/layout-a.json",
            "open": scenario["open"],
            "commands": commands_file,
            "expected": scenario["expected"],
            "session": f"sessions/{name}.json",
        }
    out["cases.json"] = cases
    return out


def render(value):
    return json.dumps(value, ensure_ascii=False, indent=2) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if the files differ")
    arguments = parser.parse_args()
    stale = []
    for name, value in files().items():
        path = OUT / name
        text = render(value)
        if arguments.check:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(name)
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    if stale:
        print("out of date: " + ", ".join(stale), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
