#!/usr/bin/env python3
"""Write the meeting remark import fixtures.

    python3 scripts/generate-meeting-remarks-fixtures.py            # rewrite tests/fixtures/meeting-remarks
    python3 scripts/generate-meeting-remarks-fixtures.py --check    # fail if they differ

Everything is synthetic and written here from scratch: a made-up three-page
approval deck (draw.io, three pages), an earlier revision of it, a second
made-up deck whose second and third pages are nearly the same, and fake model
responses in the shape of schemas/1.0/meeting-remarks.schema.json. No model
was run and there is no recording: the recording's SHA-256 is the hash of a
fixed string, and tests/meeting_remarks.rs draws the frames of the "screen
share" itself from the decks' pages (scaled down, with margins, at given
seconds), so no picture is checked in. expected.json is what the importer
must do with every remark; tests/meeting_remarks.rs holds it to that.
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path
from xml.sax.saxutils import quoteattr

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/fixtures/meeting-remarks"

# Not a recording: a fixed string whose hash stands for one.
RECORDING = "synthetic meeting recording for docsvg tests; no audio or video exists".encode()
RECORDING_SHA256 = hashlib.sha256(RECORDING).hexdigest()

WIDTH, HEIGHT = 960, 540


def cell(ident, value, style, x, y, w, h):
    return (f'        <mxCell id="{ident}" value={quoteattr(value)} style={quoteattr(style)} vertex="1" parent="1">\n'
            f'          <mxGeometry x="{x}" y="{y}" width="{w}" height="{h}" as="geometry"/>\n'
            f'        </mxCell>\n')


def edge(ident, source, target):
    return (f'        <mxCell id="{ident}" style="endArrow=block;endFill=1;strokeWidth=3;strokeColor=#333333;" '
            f'edge="1" parent="1" source="{source}" target="{target}">\n'
            f'          <mxGeometry relative="1" as="geometry"/>\n'
            f'        </mxCell>\n')


def slide(page, title, band, cells):
    """One slide: a white background, a coloured band with the title, the cells."""
    body = cell(f"p{page}-bg", "", "rounded=0;whiteSpace=wrap;fillColor=#ffffff;strokeColor=#d0d0d0;", 0, 0, WIDTH, HEIGHT)
    body += cell(f"p{page}-band", "", f"rounded=0;fillColor={band};strokeColor=none;", 0, 0, WIDTH, 110)
    body += cell(f"p{page}-title", title,
                 "text;html=0;fontSize=34;fontStyle=1;fontColor=#ffffff;align=left;verticalAlign=middle;",
                 40, 20, 860, 70)
    body += "".join(cells)
    return (f'  <diagram id="page-{page}" name="Slide {page}">\n'
            f'    <mxGraphModel pageWidth="{WIDTH}" pageHeight="{HEIGHT}" grid="0">\n'
            f'      <root>\n        <mxCell id="0"/>\n        <mxCell id="1" parent="0"/>\n'
            f'{body}'
            f'      </root>\n    </mxGraphModel>\n  </diagram>\n')


def deck(slides):
    return ('<mxfile host="docsvg-fixture">\n' + "".join(slides) + "</mxfile>\n").encode()


def title_slide(page, title, subtitle):
    return slide(page, title, "#1f4e79", [
        cell(f"p{page}-subtitle", subtitle, "text;html=0;fontSize=22;fontColor=#1f4e79;align=left;", 40, 170, 700, 40),
        cell(f"p{page}-meeting", "設備委員会　2026 年 12 月", "text;html=0;fontSize=20;fontColor=#404040;align=left;", 40, 230, 600, 40),
        cell(f"p{page}-disc", "", "ellipse;fillColor=#9dc3e6;strokeColor=none;", 640, 250, 260, 260),
        cell(f"p{page}-dot", "", "ellipse;fillColor=#2e75b6;strokeColor=none;", 560, 420, 90, 90),
    ])


def cost_slide(page, title, rows, band="#c55a11"):
    cells = []
    for row, (item, amount) in enumerate(rows):
        y = 150 + row * 85
        last = row == len(rows) - 1
        fill = "#fbe5d6" if last else "#ffffff"
        style = f"rounded=0;whiteSpace=wrap;fillColor={fill};strokeColor=#c55a11;fontSize=24;"
        if last:
            style += "fontStyle=1;"
        cells.append(cell(f"p{page}-item-{row + 1}", item, style + "align=left;spacingLeft=16;", 80, y, 420, 70))
        cells.append(cell(f"p{page}-amount-{row + 1}", amount, style + "align=right;spacingRight=16;", 500, y, 380, 70))
    return slide(page, title, band, cells)


def schedule_slide(page):
    cells = []
    for step, (name, x) in enumerate([("設計", 60), ("製作", 360), ("据付", 660)]):
        cells.append(cell(f"p{page}-step-{step + 1}", name,
                          "rounded=1;whiteSpace=wrap;fillColor=#e2f0d9;strokeColor=#548235;strokeWidth=3;fontSize=30;fontStyle=1;",
                          x, 200, 240, 130))
    cells.append(edge(f"p{page}-arrow-1", f"p{page}-step-1", f"p{page}-step-2"))
    cells.append(edge(f"p{page}-arrow-2", f"p{page}-step-2", f"p{page}-step-3"))
    cells.append(cell(f"p{page}-note", "据付は平日の日中に行う（受注後４５日以内）",
                      "text;html=0;fontSize=22;fontColor=#385723;align=left;", 60, 400, 820, 50))
    return slide(page, "工程", "#548235", cells)


COSTS = [("制御盤 A-1", "2,400,000 円"), ("配線工事", "850,000 円"), ("試運転調整", "150,000 円"),
         ("合計（税抜）", "3,448,000 円")]
# The revision the meeting may have seen earlier: other amounts.
COSTS_V0 = [("制御盤 A-1", "2,400,000 円"), ("配線工事", "700,000 円"), ("試運転調整", "150,000 円"),
            ("合計（税抜）", "3,298,000 円")]
# The B option of the comparison deck: one amount and the total differ.
COSTS_B = [("制御盤 A-1", "2,400,000 円"), ("配線工事", "900,000 円"), ("試運転調整", "150,000 円"),
           ("合計（税抜）", "3,498,000 円")]

DOCUMENTS = {
    "deck.drawio": deck([
        title_slide(1, "第二工場 制御盤更新 稟議", "架空の資料（docsvg のテスト用）"),
        cost_slide(2, "費用の内訳", COSTS),
        schedule_slide(3),
    ]),
    "deck-v0.drawio": deck([
        title_slide(1, "第二工場 制御盤更新 稟議", "架空の資料（docsvg のテスト用）"),
        cost_slide(2, "費用の内訳", COSTS_V0),
        schedule_slide(3),
    ]),
    "similar.drawio": deck([
        title_slide(1, "制御盤更新 見積比較", "架空の資料（docsvg のテスト用）"),
        cost_slide(2, "見積 A 案", COSTS),
        cost_slide(3, "見積 B 案", COSTS_B),
    ]),
}


def sha(name):
    return hashlib.sha256(DOCUMENTS[name]).hexdigest()


ORIGIN = {"provider": "fixture", "model": "fake-meeting-model", "runId": "run-2026-12-01",
          "promptVersion": "meeting-remarks-v1"}


def remark(ident, start, end, summary, quote, pages, observation="observed", confidence=None, revision=None):
    return {"id": ident, "startSeconds": start, "endSeconds": end, "summary": summary, "quote": quote,
            "pages": pages, "observation": observation, "revision": revision, "confidence": confidence}


def candidates(document, remarks):
    return {
        "schema": "document-svg/meeting-remarks",
        "schemaVersion": "1.0",
        "document": {"documentId": None, "revision": sha(document)},
        "recording": {"sha256": RECORDING_SHA256, "durationSeconds": 180},
        "origin": ORIGIN,
        "remarks": remarks,
    }


# What the frames show (tests/meeting_remarks.rs draws them): page 1 from 0 to
# 30 s, page 2 from 30 to 90 s, page 3 from 90 to 120 s, a desktop that is no
# page at 125 s, page 2 beside a speaker tile at 135 s (given with a crop),
# nothing after 140 s.
DECK_REMARKS = [
    (remark("r-total", 52, 58, "合計金額が前回の説明と合わないという指摘", "3,448,000 円", [2], confidence=0.82),
     {"annotated": "page-0002", "flags": []}),
    (remark("r-design", 100, 104, "設計の期間をもう少し見込むべき", "設計", [3], confidence=0.7),
     {"annotated": "page-0003", "flags": []}),
    (remark("r-claim-mismatch", 60, 64, "配線工事の金額の根拠を確認したい", "配線工事", [3], confidence=0.9),
     {"annotated": "page-0002", "flags": ["page_claim_mismatch"]}),
    (remark("r-tile", 134, 137, "合計の行を太字にしてほしい", "合計（税抜）", [2], confidence=0.6),
     {"annotated": "page-0002", "flags": []}),
    (remark("r-inferred", 108, 112, "製作の矢印が逆に見えるという指摘（指差しから推定）", "製作", [], "inferred", 0.4),
     {"annotated": "page-0003", "flags": ["inferred"]}),
    (remark("r-not-on-page", 40, 45, "保守契約の費用が抜けている", "保守契約", [2], confidence=0.95),
     {"unplaced": "quote_not_found", "page": "page-0002"}),
    (remark("r-quote-elsewhere", 10, 12, "配線工事の内訳を表紙に書くべき", "配線工事", [1], confidence=0.5),
     {"unplaced": "quote_not_on_page", "page": "page-0001"}),
    (remark("r-quote-twice", 114, 118, "据付の日程を確認したい", "据付", [3]),
     {"unplaced": "quote_ambiguous", "page": "page-0003"}),
    (remark("r-no-quote", 26, 29, "表紙の文字色が読みにくい", None, [1], confidence=0.55),
     {"unplaced": "no_quote", "page": "page-0001"}),
    (remark("r-no-page", 20, 24, "7 ページ目のグラフの単位が違う", "設備委員会", [7], confidence=0.88),
     {"unplaced": "page_not_found"}),
    (remark("r-old", 70, 74, "配線工事が安すぎる（前の版の資料への指摘）", "700,000 円", [2],
            revision=sha("deck-v0.drawio")),
     {"unplaced": "stale_revision"}),
    (remark("r-no-frame", 150, 155, "最後に全体の質疑", "稟議", [1]),
     {"unplaced": "no_frame"}),
    (remark("r-other-screen", 124, 126, "別の画面を見ながらの発言", "稟議", [1]),
     {"unplaced": "frame_unmatched"}),
    (remark("r-backwards", 90, 80, "時刻が逆の候補", "設計", [3]),
     {"unplaced": "invalid"}),
]

# Frames: page 1 at 5 s, page 2 at 10 s, page 3 at 20 s.
SIMILAR_REMARKS = [
    (remark("s-title", 4, 6, "比較の前提を説明してほしい", "見積比較", [1]),
     {"annotated": "page-0001", "flags": []}),
    (remark("s-a", 9, 11, "A 案の配線工事が安い理由は", "850,000 円", [2], confidence=0.8),
     {"unplaced": "ambiguous_page", "candidates": ["page-0002", "page-0003"]}),
    (remark("s-b", 19, 21, "B 案の合計を確認したい", "3,498,000 円", [3], confidence=0.8),
     {"unplaced": "ambiguous_page", "candidates": ["page-0002", "page-0003"]}),
]


def files():
    written = {f"documents/{name}": data for name, data in DOCUMENTS.items()}
    for name, document, entries in [("remarks/deck.json", "deck.drawio", DECK_REMARKS),
                                    ("remarks/similar.json", "similar.drawio", SIMILAR_REMARKS)]:
        value = candidates(document, [entry for entry, _ in entries])
        written[name] = (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode()
    expected = {
        "description": "What tests/meeting_remarks.rs expects the importer to do with every remark, and the document each candidates file is imported against.",
        "recordingSha256": RECORDING_SHA256,
        "documents": {"remarks/deck.json": "documents/deck.drawio",
                      "remarks/similar.json": "documents/similar.drawio"},
        "remarks": {entry["id"]: outcome for entry, outcome in DECK_REMARKS + SIMILAR_REMARKS},
    }
    written["expected.json"] = (json.dumps(expected, ensure_ascii=False, indent=2) + "\n").encode()
    return written


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="fail if the fixtures differ")
    args = parser.parse_args()
    stale = []
    for relative, data in sorted(files().items()):
        path = OUT / relative
        if args.check:
            if not path.is_file() or path.read_bytes() != data:
                stale.append(relative)
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    if stale:
        print("stale meeting remark fixtures: " + ", ".join(stale)
              + "; run scripts/generate-meeting-remarks-fixtures.py", file=sys.stderr)
        return 1
    if not args.check:
        print(f"wrote {len(files())} files into {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
