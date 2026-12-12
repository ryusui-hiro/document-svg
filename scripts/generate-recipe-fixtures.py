#!/usr/bin/env python3
"""Write the inspection recipe compatibility fixtures.

    python3 scripts/generate-recipe-fixtures.py            # rewrite tests/fixtures/recipe
    python3 scripts/generate-recipe-fixtures.py --check    # fail if they differ

Every document is synthetic and written here from scratch: no third-party
or user document is used. They are one small family of forms, the ACME pump
inspection report (form IR-7), and the specification sheet it is checked
against:

- report-a.pdf      the report the recipe was demonstrated on;
- report-b.pdf      a report of the same form never demonstrated: other
                    positions, another field order, the model number written
                    in the label's own line, the pressure in MPa;
- report-missing    no discharge pressure;
- report-ambiguous  two discharge pressures (stage 1 and stage 2);
- report-units      the pressure in psi and the temperature in degrees F;
- report-void       a voided report (an exception of the recipe);
- report-draft      a draft (a counter-example the recipe retired);
- calibration.pdf   another form family with the same labels;
- spec.xlsx         the specification sheet, limits in MPa and degrees C.

The recipes (recipes/*.recipe.json) are written by hand: they are the
contract examples. This script writes the documents, the demonstration
package (the recipe with the operation log recorded on report-a), the
stored outputs of the external classifier step, cases.json (what every run
is expected to resolve and propose) and provenance.json (SHA-256 of every
document).
"""
import argparse
import hashlib
import json
import sys
import zipfile
from io import BytesIO
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "tests/fixtures/recipe"


# ---------------------------------------------------------------------------
# PDF forms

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


class Form:
    """Text runs in drawing order. The PDF reader numbers text elements
    pdf-text-1-N in that order, which the demonstration log relies on."""

    def __init__(self):
        self.runs = []

    def text(self, x, y, size, words):
        self.runs.append((x, y, size, words))
        return self

    def field(self, label, value, y, label_x=50, value_x=220, size=12):
        self.text(label_x, y, size, label)
        if value is not None:
            self.text(value_x, y, size, value)
        return self

    def element_id(self, words):
        matches = [n for n, run in enumerate(self.runs, 1) if run[3] == words]
        assert len(matches) == 1, words
        return f"pdf-text-1-{matches[0]}"

    def run(self, words):
        return next(run for run in self.runs if run[3] == words)

    def pdf(self):
        content = "".join(f"BT /F1 {size} Tf {x} {y} Td ({words}) Tj ET\n" for x, y, size, words in self.runs)
        return pdf(content)


def report(model, pressure, temperature, remark, serial="S-1001", extra=None, measurements=None):
    form = (Form()
            .text(50, 740, 16, "ACME Pump Inspection Report")
            .text(50, 718, 10, "Form IR-7")
            .field("Model No.", model, 680)
            .field("Serial No.", serial, 660)
            .field("Inspection date", "2026-11-02", 640)
            .text(50, 600, 14, "Measurements"))
    if measurements:
        measurements(form)
    else:
        if pressure is not None:
            form.field("Discharge pressure", pressure, 575)
        form.field("Motor temperature", temperature, 555)
    form.text(50, 515, 14, "Remarks").field("Inspector remark", remark, 490)
    if extra:
        extra(form)
    return form


REPORT_A = report("PX-200", "450 kPa", "71 \xb0C", "Slight noise at start-up")

# The same form filled in by another office: the title and form number
# elsewhere, the model number in the label's own line, the measurements in
# another order with an extra one, the pressure in MPa.
REPORT_B = (Form()
            .text(160, 750, 16, "ACME Pump Inspection Report")
            .text(470, 770, 9, "Form IR-7")
            .text(60, 700, 12, "Model No.: PX-100")
            .text(60, 680, 12, "Serial No.: S-2040")
            .text(60, 660, 12, "Site: South yard")
            .text(60, 620, 14, "Measurements")
            .field("Ambient temperature", "24 \xb0C", 596, 60, 300)
            .field("Motor temperature", "88 \xb0C", 576, 60, 300)
            .field("Discharge pressure", "0.38 MPa", 556, 60, 300)
            .text(60, 516, 14, "Remarks")
            .field("Inspector remark", "Bearing noise, replace within a month", 492, 60, 300))

REPORT_MISSING = report("PX-300", None, "64 \xb0C", "None", serial="S-3003")


REPORT_AMBIGUOUS = (Form()
                    .text(50, 740, 16, "ACME Pump Inspection Report")
                    .text(50, 718, 10, "Form IR-7")
                    .field("Model No.", "PX-200", 680)
                    .text(50, 640, 14, "Measurements")
                    .text(50, 615, 13, "Stage 1").field("Discharge pressure", "300 kPa", 597)
                    .text(50, 575, 13, "Stage 2").field("Discharge pressure", "455 kPa", 557)
                    .field("Motor temperature", "70 \xb0C", 537)
                    .text(50, 500, 14, "Remarks")
                    .field("Inspector remark", "Two-stage pump", 476))

REPORT_UNITS = report("PX-200", "65.3 psi", "160 \xb0F", "Gauge in psi")
REPORT_VOID = report("PX-200", "450 kPa", "71 \xb0C", "Wrong pump", extra=lambda form: form.text(300, 380, 40, "VOID"))
REPORT_DRAFT = report("PX-200", "450 kPa", "71 \xb0C", "To be confirmed", extra=lambda form: form.text(300, 380, 40, "DRAFT"))

CALIBRATION = (Form()
               .text(50, 740, 16, "ACME Calibration Certificate")
               .text(50, 718, 10, "Form CC-2")
               .field("Model No.", "PX-200", 680)
               .text(50, 600, 14, "Measurements")
               .field("Discharge pressure", "470 kPa", 575)
               .field("Motor temperature", "90 \xb0C", 555))

FORMS = {
    "report-a.pdf": REPORT_A,
    "report-b.pdf": REPORT_B,
    "report-missing.pdf": REPORT_MISSING,
    "report-ambiguous.pdf": REPORT_AMBIGUOUS,
    "report-units.pdf": REPORT_UNITS,
    "report-void.pdf": REPORT_VOID,
    "report-draft.pdf": REPORT_DRAFT,
    "calibration.pdf": CALIBRATION,
}


# ---------------------------------------------------------------------------
# The specification sheet (XLSX, stored without compression so the bytes do
# not depend on the zlib version).

SPEC_ROWS = [
    ["Model", "Max pressure (MPa)", "Max temperature (\xb0C)"],
    ["PX-100", 0.4, 80],
    ["PX-200", 0.42, 85],
    ["PX-300", 0.6, 90],
]


def column_letter(index):
    return "ABCDEFGHIJ"[index]


def xlsx(rows, sheet="Pumps"):
    def cell(reference, value):
        if isinstance(value, str):
            return f'<c r="{reference}" t="inlineStr"><is><t>{value}</t></is></c>'
        return f'<c r="{reference}"><v>{value}</v></c>'

    sheet_rows = "".join(
        f'<row r="{r}">' + "".join(cell(f"{column_letter(c)}{r}", value) for c, value in enumerate(row)) + "</row>"
        for r, row in enumerate(rows, 1))
    head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
    main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    parts = {
        "[Content_Types].xml": head + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        "</Types>",
        "_rels/.rels": head + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": head + f'<workbook xmlns="{main}" xmlns:r="{rel}"><sheets>'
        f'<sheet name="{sheet}" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": head + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'<Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>',
        "xl/worksheets/sheet1.xml": head + f'<worksheet xmlns="{main}"><cols><col min="1" max="3" width="22" customWidth="1"/></cols>'
        f"<sheetData>{sheet_rows}</sheetData></worksheet>",
    }
    buffer = BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_STORED) as archive:
        for name, text in parts.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            archive.writestr(info, text.encode("utf-8"))
    return buffer.getvalue()


DOCUMENTS = {name: form.pdf() for name, form in FORMS.items()}
DOCUMENTS["spec.xlsx"] = xlsx(SPEC_ROWS)


def sha(name):
    return hashlib.sha256(DOCUMENTS[name]).hexdigest()


# ---------------------------------------------------------------------------
# The demonstration: what a person did on report-a, as the application's
# structured operation log records it. Page coordinates are where they
# clicked on report-a; the recipe never uses them on another document.

def demonstration():
    form = REPORT_A

    def point(words):
        x, y, size, _ = form.run(words)
        return {"x": x + 4, "y": round(792 - y - size * 0.3, 1)}

    def select(seq, step, words, role="report"):
        return {"seq": seq, "action": "select", "stepId": step, "document": role, "pageId": "page-0001",
                "elementId": form.element_id(words), "text": words, "pointer": point(words)}

    operations = [
        select(1, "model", "PX-200"),
        select(2, "pressure", "450 kPa"),
        select(3, "temperature", "71 \xb0C"),
        {"seq": 4, "action": "lookup", "stepId": "spec-pressure", "document": "spec", "pageId": "page-0001",
         "sourceId": "Pumps!B3", "text": "0.42"},
        {"seq": 5, "action": "lookup", "stepId": "spec-temperature", "document": "spec", "pageId": "page-0001",
         "sourceId": "Pumps!C3", "text": "85"},
        {"seq": 6, "action": "convert", "stepId": "limit-kpa", "from": "MPa", "to": "kPa"},
        {"seq": 7, "action": "compare", "stepId": "pressure-ok", "note": "450 kPa is above 420 kPa"},
        {"seq": 8, "action": "annotate", "stepId": "flag-pressure", "pageId": "page-0001",
         "elementId": form.element_id("450 kPa"), "comment": "Above the PX-200 maximum."},
    ]
    return {
        "id": "demo-1",
        "recordedBy": "fixture-inspector",
        "recordedAt": "2026-11-20T10:00:00Z",
        "documents": [
            {"role": "report", "documentId": "fixture-report-a", "sourceSha256": sha("report-a.pdf"),
             "sourceName": "report-a.pdf"},
            {"role": "spec", "documentId": "fixture-spec", "sourceSha256": sha("spec.xlsx"), "sourceName": "spec.xlsx"},
        ],
        "operations": operations,
    }


def package():
    recipe = json.loads((FIXTURES / "recipes/pump-inspection.recipe.json").read_text("utf-8"))
    return {
        "schemaVersion": "1.0",
        "kind": "document-svg/recipe-package",
        "recipe": recipe,
        "demonstrations": [demonstration()],
    }


# ---------------------------------------------------------------------------
# The external classifier's stored answers: the run record of a fresh run
# keeps them, and a replay uses them instead of asking again.

def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def inputs_digest(inputs):
    return "sha256:" + hashlib.sha256(canonical(inputs).encode("utf-8")).hexdigest()


def remark_output(form, output):
    remark = form.runs[[run[3] for run in form.runs].index("Inspector remark") + 1][3]
    inputs = {"remark": {"type": "string", "value": remark}}
    return {"stepId": "severity", "capability": "classify-remark", "modelId": "fixture-classifier-1",
            "provider": "fixture", "inputsDigest": inputs_digest(inputs), "observation": "inferred",
            "output": output}


EXTERNAL = {
    "external/remarks-report-a.json": [remark_output(REPORT_A, "routine")],
    "external/remarks-report-b.json": [remark_output(REPORT_B, "attention")],
}


# ---------------------------------------------------------------------------
# What every run is expected to do.

PUMP = "recipes/pump-inspection.recipe.json"
REMARKS = "recipes/remarks-review.recipe.json"
DOCUMENT_IDS = {name: "fixture-" + name.rsplit(".", 1)[0] for name in DOCUMENTS}


def pump_run(name, document, status, demonstrated=False, targets=None, values=None, statuses=None, proposals=(),
             reasons=()):
    return {
        "name": name, "recipe": PUMP, "demonstrated": demonstrated,
        "documents": {"report": f"documents/{document}", "spec": "documents/spec.xlsx"},
        "status": status, "targets": targets or {}, "values": values or {}, "targetStatus": statuses or {},
        "proposals": list(proposals), "reasons": list(reasons),
    }


CASES = {
    "schemaVersion": "1.0",
    "description": "One run per case: the recipe, the documents by role, and what the run must resolve, extract and propose. targets maps a step to the text of the element it must resolve to; targetStatus to its resolution status.",
    "documentIds": {f"documents/{name}": ident for name, ident in sorted(DOCUMENT_IDS.items())},
    "runs": [
        pump_run("success", "report-a.pdf", "planned", demonstrated=True,
                 targets={"model": "PX-200", "pressure": "450 kPa", "temperature": "71 \xb0C", "spec-pressure": "0.42",
                          "spec-temperature": "85"},
                 values={"model": "PX-200", "pressure-kpa": "450 kPa", "limit-kpa": "420 kPa", "pressure-ok": "fail",
                         "temperature-ok": "pass", "pressure-running": "pass"},
                 proposals=["flag-pressure"]),
        pump_run("undemonstrated", "report-b.pdf", "planned",
                 targets={"model": "Model No.: PX-100", "pressure": "0.38 MPa", "temperature": "88 \xb0C",
                          "spec-pressure": "0.4", "spec-temperature": "80"},
                 values={"model": "PX-100", "pressure-kpa": "380 kPa", "limit-kpa": "400 kPa", "pressure-ok": "pass",
                         "temperature-c": "88 \xb0C", "limit-c": "80 \xb0C", "temperature-ok": "fail"},
                 proposals=["flag-temperature"]),
        pump_run("missing-item", "report-missing.pdf", "blocked",
                 targets={"model": "PX-300"}, statuses={"pressure": "missing"}, reasons=["pressure"]),
        pump_run("same-name-candidates", "report-ambiguous.pdf", "blocked",
                 statuses={"pressure": "ambiguous"}, reasons=["pressure"]),
        pump_run("different-units", "report-units.pdf", "planned",
                 targets={"pressure": "65.3 psi", "temperature": "160 \xb0F"},
                 values={"pressure-kpa": "450.227651 kPa", "temperature-c": "71.111111 \xb0C", "pressure-ok": "fail",
                         "temperature-ok": "pass"},
                 proposals=["flag-pressure"]),
        pump_run("different-family", "calibration.pdf", "not_applicable", reasons=["Form IR-7"]),
        pump_run("exception", "report-void.pdf", "not_applicable", reasons=["void-form"]),
        pump_run("deprecated-counter-example", "report-draft.pdf", "planned", proposals=["flag-pressure"]),
        {
            "name": "external-routine", "recipe": REMARKS, "demonstrated": True,
            "documents": {"report": "documents/report-a.pdf"}, "external": "external/remarks-report-a.json",
            "status": "planned", "targets": {"remark-cell": "Slight noise at start-up"},
            "values": {"severity": "routine", "routine": "pass"}, "targetStatus": {}, "proposals": [], "reasons": [],
        },
        {
            "name": "external-attention", "recipe": REMARKS, "demonstrated": False,
            "documents": {"report": "documents/report-b.pdf"}, "external": "external/remarks-report-b.json",
            "status": "planned", "targets": {"remark-cell": "Bearing noise, replace within a month"},
            "values": {"severity": "attention", "routine": "fail"}, "targetStatus": {}, "proposals": ["ask"],
            "reasons": [],
        },
    ],
}


def outputs():
    """Every file this script writes, by path under tests/fixtures/recipe."""
    files = {f"documents/{name}": data for name, data in DOCUMENTS.items()}
    files["pump-inspection.package.json"] = (json.dumps(package(), indent=2, ensure_ascii=False) + "\n").encode()
    files.update({name: (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()
                  for name, value in EXTERNAL.items()})
    files["cases.json"] = (json.dumps(CASES, indent=2, ensure_ascii=False) + "\n").encode()
    files["provenance.json"] = (json.dumps({
        "generator": "scripts/generate-recipe-fixtures.py",
        "description": "Synthetic forms of one family (ACME pump inspection report, form IR-7), another family with the same labels, and the specification sheet they are checked against. Written from scratch; no third-party or user data.",
        "sha256": {f"tests/fixtures/recipe/documents/{name}": hashlib.sha256(data).hexdigest()
                   for name, data in sorted(DOCUMENTS.items())},
    }, indent=2) + "\n").encode()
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
