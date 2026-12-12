#!/usr/bin/env python3
"""Write the robot work card fixtures.

    python3 scripts/generate-workcard-fixtures.py            # rewrite tests/fixtures/workcard
    python3 scripts/generate-workcard-fixtures.py --check    # fail if they differ

Every document is synthetic and written here from scratch: no third-party
or user document is used. The task is the RFC's example, three parts placed
into the compartments of a tray:

- documents/tray-asbuilt.svg            the as-built tray layout, drawing
                                        DWG-T1 revision B: slots and masses;
- documents/tray-asbuilt-rev-c.svg      revision C: P-102 and P-103 swapped
                                        slots (a card made on B is stale);
- documents/tray-asbuilt-missing.svg    revision B without P-103 (a missing
                                        part);
- documents/tray-asbuilt-duplicate.svg  P-102 listed twice with different
                                        slots (an ambiguous target);
- documents/procedure.pdf               work standard WS-12: payload, gripper
                                        opening, the tray lock hold.

It also writes the recipe that reads the evidence (RFC #139), the card spec,
the procedure's annotation sidecar (a person marked the safety note), a fake
adapter script with fixed observations, and provenance.json (SHA-256 of
every binary document).
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/workcard"


# ---------------------------------------------------------------------------
# The procedure, as a one-page PDF.

def pdf(content):
    """A one-page Letter PDF with Helvetica (WinAnsi) as /F1."""
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [5 0 R] /Count 1 >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]
    data = content.encode("latin-1")
    objects.append(b"<< /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")
    objects.append(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 4 0 R >>")
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    return bytes(out)


def procedure():
    runs = [
        (50, 740, 16, "Work Standard WS-12"),
        (50, 718, 11, "Tray kitting, tray T-1"),
        (50, 680, 12, "Max payload"), (220, 680, 12, "0.5 kg"),
        (50, 660, 12, "Gripper opening"), (220, 660, 12, "40 mm"),
        (50, 620, 12, "1. Confirm that every slot of the tray is empty."),
        (50, 600, 12, "2. Pick each part and place it in the slot the as-built drawing gives."),
        (50, 580, 12, "Tray lock must be engaged before placement."),
        (50, 560, 12, "3. Inspect that every part is seated in its slot."),
    ]
    content = "".join(f"BT /F1 {size} Tf {x} {y} Td ({words}) Tj ET\n" for x, y, size, words in runs)
    return pdf(content)


# ---------------------------------------------------------------------------
# The as-built drawing, as SVG.

def drawing(revision, parts):
    """parts: (part, name, slot, mass) rows, in the order listed."""
    lines = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="420pt" height="300pt" viewBox="0 0 420 300">',
        '  <rect x="0" y="0" width="420" height="300" fill="#ffffff"/>',
        '  <text x="20" y="28" font-family="Helvetica" font-size="14">AS-BUILT TRAY LAYOUT</text>',
        f'  <text x="20" y="44" font-family="Helvetica" font-size="9">Drawing DWG-T1 Rev {revision}</text>',
        '  <rect x="20" y="60" width="240" height="80" fill="none" stroke="#000000" stroke-width="1.5"/>',
    ]
    for n, slot in enumerate("ABC"):
        x = 20 + n * 80
        lines.append(f'  <rect x="{x + 4}" y="64" width="72" height="72" fill="#eef3f8" stroke="#336699"/>')
        lines.append(f'  <text x="{x + 22}" y="104" font-family="Helvetica" font-size="10">Slot {slot}</text>')
    lines.append('  <text x="280" y="80" font-family="Helvetica" font-size="9">Tray ID</text>')
    lines.append('  <text x="340" y="80" font-family="Helvetica" font-size="9">T-1</text>')
    lines.append('  <text x="20" y="166" font-family="Helvetica" font-size="10">Part list</text>')
    y = 184
    for part, name, slot, mass in parts:
        lines.append(f'  <text x="20" y="{y}" font-family="Helvetica" font-size="9">{part} {name}</text>')
        lines.append(f'  <text x="120" y="{y}" font-family="Helvetica" font-size="9">{part} slot</text>')
        lines.append(f'  <text x="180" y="{y}" font-family="Helvetica" font-size="9">{slot}</text>')
        lines.append(f'  <text x="220" y="{y}" font-family="Helvetica" font-size="9">{part} mass</text>')
        lines.append(f'  <text x="285" y="{y}" font-family="Helvetica" font-size="9">{mass}</text>')
        y += 18
    lines.append("</svg>")
    return ("\n".join(lines) + "\n").encode()


PARTS_B = [
    ("P-101", "Bracket", "A", "120 g"),
    ("P-102", "Spacer", "B", "85 g"),
    ("P-103", "Cover", "C", "240 g"),
]
PARTS_C = [
    ("P-101", "Bracket", "A", "120 g"),
    ("P-102", "Spacer", "C", "85 g"),
    ("P-103", "Cover", "B", "240 g"),
]


# ---------------------------------------------------------------------------
# The recipe, the card spec, the sidecar and the fake adapter.

def recipe():
    steps = []
    for part in ("p101", "p102", "p103"):
        label = "P-" + part[1:]
        steps.append({"id": f"{part}-slot", "type": "extract",
                      "description": f"The slot of {label}, right of its label in the part list",
                      "target": {"by": "label", "document": "drawing", "label": f"{label} slot", "value": "right"},
                      "as": "string"})
        steps.append({"id": f"{part}-mass", "type": "extract",
                      "target": {"by": "label", "document": "drawing", "label": f"{label} mass", "value": "right"},
                      "as": "quantity", "dimension": "mass"})
    steps.append({"id": "tray-id", "type": "extract",
                  "target": {"by": "label", "document": "drawing", "label": "Tray ID", "value": "right"},
                  "as": "string"})
    steps.append({"id": "max-payload", "type": "extract",
                  "target": {"by": "label", "document": "procedure", "label": "Max payload", "value": "right"},
                  "as": "quantity", "dimension": "mass"})
    steps.append({"id": "gripper-opening", "type": "extract",
                  "target": {"by": "label", "document": "procedure", "label": "Gripper opening", "value": "right"},
                  "as": "quantity", "dimension": "length"})
    for part in ("p101", "p102", "p103"):
        steps.append({"id": f"{part}-mass-kg", "type": "convert_unit",
                      "input": {"step": f"{part}-mass"}, "to": "kg"})
        steps.append({"id": f"{part}-payload", "type": "assert",
                      "description": "The part is within the robot's payload",
                      "left": {"step": f"{part}-mass-kg"}, "op": "le", "right": {"step": "max-payload"}})
    return {
        "schemaVersion": "1.0",
        "kind": "document-svg/recipe",
        "recipeId": "tray-kitting-evidence",
        "revision": 1,
        "title": "Evidence for kitting tray T-1",
        "description": "Read each part's slot and mass from the as-built tray layout and the payload and gripper opening from work standard WS-12, and check every part is within the payload.",
        "confirmation": {"status": "confirmed", "by": "fixture-reviewer", "at": "2026-12-01T09:00:00Z"},
        "documents": [
            {"role": "drawing", "family": "as-built-tray-layout", "formats": ["svg"],
             "markers": {"all": ["AS-BUILT TRAY LAYOUT"]}, "annotate": True},
            {"role": "procedure", "family": "work-standard", "formats": ["pdf"],
             "markers": {"all": ["Work Standard WS-12"]}},
        ],
        "requiredItems": [step["id"] for step in steps if step["type"] == "extract"],
        "steps": steps,
    }


def spec():
    objects = [
        {"objectId": "P-101", "label": "Bracket", "kind": "part", "evidence": ["p101-slot", "p101-mass"]},
        {"objectId": "P-102", "label": "Spacer", "kind": "part", "evidence": ["p102-slot", "p102-mass"]},
        {"objectId": "P-103", "label": "Cover", "kind": "part", "evidence": ["p103-slot", "p103-mass"]},
        {"objectId": "T-1", "label": "Kitting tray", "kind": "fixture", "evidence": ["tray-id"]},
    ]
    locations = [{"locationId": f"T-1/{slot}", "label": f"Slot {slot} of tray T-1", "evidence": ["tray-id"]}
                 for slot in "ABC"]
    steps = [{
        "stepId": "s1", "action": "observe",
        "description": "Observe tray {tray-id} and the three parts",
        "object": "T-1", "preconditions": ["tray-empty"], "evidence": ["tray-id"],
    }]
    previous = "s1"
    places = []
    n = 2
    for part, name in (("p101", "Bracket"), ("p102", "Spacer"), ("p103", "Cover")):
        label = "P-" + part[1:]
        steps.append({
            "stepId": f"s{n}", "action": "pick",
            "description": f"Pick {label} ({name}, {{{part}-mass}}); payload limit {{max-payload}}",
            "object": label, "after": [previous],
            "parameters": {"mass": {"evidence": f"{part}-mass"}, "maxPayload": {"evidence": "max-payload"},
                           "gripperOpening": {"evidence": "gripper-opening"}},
            "evidence": [f"{part}-mass", "max-payload", "gripper-opening"],
        })
        steps.append({
            "stepId": f"s{n + 1}", "action": "place",
            "description": f"Place {label} in slot {{{part}-slot}} of tray {{tray-id}}",
            "object": label, "destination": f"T-1/{{{part}-slot}}", "after": [f"s{n}"],
            "holds": ["tray-lock"], "evidence": [f"{part}-slot", "tray-lock"],
            "expected": [{"resultId": f"{part}-placed", "description": f"{label} is in slot {{{part}-slot}}",
                          "check": {"type": "object_at", "object": label, "location": f"T-1/{{{part}-slot}}"}}],
        })
        places.append(f"s{n + 1}")
        previous = f"s{n + 1}"
        n += 2
    steps.append({
        "stepId": f"s{n}", "action": "inspect",
        "description": "Inspect that every part is seated in its slot",
        "object": "T-1", "after": places,
        "evidence": ["p101-slot", "p102-slot", "p103-slot"],
        "expected": [{"resultId": f"{part}-final", "description": f"P-{part[1:]} is in slot {{{part}-slot}}",
                      "check": {"type": "object_at", "object": f"P-{part[1:]}", "location": f"T-1/{{{part}-slot}}"}}
                     for part in ("p101", "p102", "p103")],
    })
    evidence = [{"evidenceId": step, "step": step} for step in
                ("p101-slot", "p101-mass", "p102-slot", "p102-mass", "p103-slot", "p103-mass",
                 "tray-id", "max-payload", "gripper-opening")]
    evidence.append({"evidenceId": "tray-lock", "annotation": {"document": "procedure", "annotationId": "ann-tray-lock"}})
    return {
        "schemaVersion": "1.0",
        "kind": "document-svg/work-card-spec",
        "cardId": "tray-kitting-t1",
        "revision": 1,
        "title": "Kit three parts into tray T-1",
        "description": "Place P-101, P-102 and P-103 into the slots of tray T-1 the as-built drawing gives, following work standard WS-12.",
        "recipe": {"recipeId": "tray-kitting-evidence", "revision": 1},
        "documents": [
            {"role": "drawing", "documentId": "DWG-T1", "title": "As-built tray layout"},
            {"role": "procedure", "documentId": "WS-12", "title": "Work standard WS-12"},
        ],
        "evidence": evidence,
        "objects": objects,
        "locations": locations,
        "preconditions": [{
            "conditionId": "tray-empty", "description": "Every slot of tray T-1 is empty",
            "check": {"type": "locations_empty", "locations": ["T-1/A", "T-1/B", "T-1/C"]},
            "evidence": ["tray-id"],
        }],
        "safetyHolds": [{
            "holdId": "tray-lock", "description": "Tray lock engaged before placement",
            "releaseRole": "operator", "evidence": ["tray-lock"],
        }],
        "steps": steps,
    }


def sidecar():
    return {
        "schemaVersion": "1.0",
        "documentId": "WS-12",
        "revision": 1,
        "annotations": [{
            "schemaVersion": "1.0",
            "id": "ann-tray-lock",
            "target": {
                "documentId": "WS-12",
                "pageId": "page-0001",
                "selectors": [{"type": "TextQuoteSelector", "exact": "Tray lock must be engaged before placement."}],
            },
            "body": {"kind": "comment", "label": "safety hold", "comment": "A person must release this hold before any placement."},
            "origin": {"type": "manual", "author": "fixture-reviewer"},
            "review": {"status": "accepted"},
            "revision": 1,
        }],
    }


def observation(observation_id, positions):
    return {
        "observationId": observation_id,
        "frameId": "cell-1/top-camera",
        "calibrationRevision": "cal-2026-12-01",
        "objects": [{"objectId": part, "location": location} for part, location in positions],
    }


def fake_adapter():
    staging = [("P-101", "staging"), ("P-102", "staging"), ("P-103", "staging"), ("T-1", "cell-1")]
    after = {}
    placed = dict(staging)
    for step, part, slot in (("s3", "P-101", "T-1/A"), ("s5", "P-102", "T-1/B"), ("s7", "P-103", "T-1/C")):
        placed[part] = slot
        after[step] = {"reported": "success", "observation": observation(f"obs-{step}", sorted(placed.items()))}
    return {
        "capabilities": {
            "adapterId": "fake-cell-1",
            "kind": "fake",
            "capabilities": ["observe", "pick", "place", "inspect"],
            "frames": ["cell-1/top-camera"],
            "calibrationRevision": "cal-2026-12-01",
            "notes": ["fixed observations from a file; no robot, simulator or model"],
        },
        "initial": observation("obs-initial", staging),
        "steps": after,
    }


def pretty(value):
    return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()


def outputs():
    files = {
        "documents/tray-asbuilt.svg": drawing("B", PARTS_B),
        "documents/tray-asbuilt-rev-c.svg": drawing("C", PARTS_C),
        "documents/tray-asbuilt-missing.svg": drawing("B", PARTS_B[:2]),
        "documents/tray-asbuilt-duplicate.svg": drawing("B", PARTS_B + [("P-102", "Spacer", "C", "85 g")]),
        "documents/procedure.pdf": procedure(),
        "tray-kitting.recipe.json": pretty(recipe()),
        "tray-kitting.spec.json": pretty(spec()),
        "procedure.annotations.json": pretty(sidecar()),
        "fake-adapter.json": pretty(fake_adapter()),
    }
    binaries = sorted(name for name in files if name.endswith(".pdf"))
    files["provenance.json"] = pretty({
        "generator": "scripts/generate-workcard-fixtures.py",
        "description": "A synthetic as-built tray layout in four revisions and a work standard, for robot work cards. Written from scratch; no third-party or user data.",
        "sha256": {f"tests/fixtures/workcard/{name}": hashlib.sha256(files[name]).hexdigest() for name in binaries},
    })
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--check", action="store_true", help="fail if a file differs from what this writes")
    args = parser.parse_args()
    files = outputs()
    if args.check:
        stale = [name for name, data in files.items()
                 if not (FIXTURES / name).exists() or (FIXTURES / name).read_bytes() != data]
        if stale:
            print("out of date: " + ", ".join(sorted(stale)), file=sys.stderr)
            return 1
        return 0
    for name, data in files.items():
        (FIXTURES / name).parent.mkdir(parents=True, exist_ok=True)
        (FIXTURES / name).write_bytes(data)
    return 0


if __name__ == "__main__":
    sys.exit(main())
