#!/usr/bin/env python3
"""Measure anchoring on the annotation SDK fixtures, offline.

    python3 scripts/benchmark-annotations.py                 # Markdown report
    python3 scripts/benchmark-annotations.py --json out.json # and the raw numbers
    python3 scripts/benchmark-annotations.py --docsvg target/release/docsvg

Runs `docsvg annotate bench` on tests/fixtures/sdk (written by
scripts/generate-sdk-fixtures.py) and reports explicit-id resolution
accuracy, coordinate round-trip error, the resolved / orphaned / ambiguous
rates of re-anchoring to a new revision, and the unintended-change rate of
limited patches. No network and no model is used. It exits with 1 when a
measure misses what tests/fixtures/sdk/cases.json expects.
"""
import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def find_docsvg(given):
    if given:
        return [given]
    for candidate in (ROOT / "target/release/docsvg", ROOT / "target/debug/docsvg"):
        if candidate.exists():
            return [str(candidate)]
    if shutil.which("docsvg"):
        return ["docsvg"]
    return ["cargo", "run", "--quiet", "--bin", "docsvg", "--"]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--docsvg", help="docsvg to run (default: target/release, target/debug, PATH, or cargo run)")
    parser.add_argument("--fixtures", default=str(ROOT / "tests/fixtures/sdk"))
    parser.add_argument("--json", metavar="FILE", help="also write the raw report as JSON")
    args = parser.parse_args()
    command = find_docsvg(args.docsvg) + ["annotate", "bench", args.fixtures, "--json"]
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if result.returncode not in (0, 1) or not result.stdout.strip():
        sys.stderr.write(result.stderr)
        return 2
    report = json.loads(result.stdout)
    if args.json:
        Path(args.json).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    trip = report["roundTrip"]
    anchor = report["reanchor"]
    explicit = report["explicitId"]
    lines = [
        f"# Anchoring benchmark (docsvg {report['converterVersion']})",
        "",
        f"{report['documents']} documents, {report['elements']} elements, tolerance {report['tolerancePt']} pt.",
        "",
        "| Measure | Value |",
        "| --- | --- |",
        f"| Explicit-id resolution accuracy | {explicit['accuracy'] * 100:.1f}% "
        f"({explicit['correct']} of {explicit['elementIds'] + explicit['sourceIds']}) |",
        f"| Coordinate round trip, max / mean error | {trip['maxErrorPt']:.2e} / {trip['meanErrorPt']:.2e} pt "
        f"over {trip['points']} points |",
        f"| Source-space ground truth, max error | {trip['groundTruthMaxErrorPt']:.3f} pt over "
        f"{len(trip['groundTruth'])} boxes |",
        f"| Resolution as expected | {report['resolution']['asExpected']} of {report['resolution']['total']} |",
        f"| Re-anchor resolved / orphaned / ambiguous | {anchor['resolvedRate'] * 100:.0f}% / "
        f"{anchor['orphanedRate'] * 100:.0f}% / {anchor['ambiguousRate'] * 100:.0f}% of {anchor['total']} |",
        f"| Unintended-change rate of limited patches | {report['unintendedChangeRate'] * 100:.1f}% |",
        "",
        "Ground truth:",
        "",
    ]
    for truth in trip["groundTruth"]:
        lines.append(f"- {truth['document']} `{truth['elementId']}` ({truth['what']}): {truth['errorPt']:.3f} pt")
    lines += ["", "Re-anchoring:", ""]
    for case in anchor["cases"]:
        mark = "ok" if case["expected"] == case["actual"] else "UNEXPECTED"
        lines.append(f"- {case['case']} `{case['annotationId']}`: {case['actual']} by {case['method']} ({mark})")
    lines += ["", "Limited patches:", ""]
    for patch in report["patches"]:
        lines.append(f"- {patch['name']}: allowed {', '.join(patch['allowed'])}; unintended "
                     f"{', '.join(patch['unintendedChanges']) or 'none'} ({patch['unintendedRate'] * 100:.1f}%)")
    lines.append("")
    lines.append("All expectations met." if not report["failures"] else "Failures:\n" + "\n".join(
        f"- {failure}" for failure in report["failures"]))
    print("\n".join(lines))
    return 0 if not report["failures"] else 1


if __name__ == "__main__":
    sys.exit(main())
