#!/usr/bin/env python3
"""Write the grounded-answer verification fixtures.

    python3 scripts/generate-grounding-fixtures.py            # rewrite tests/fixtures/grounding
    python3 scripts/generate-grounding-fixtures.py --check    # fail if they differ

Everything is synthetic and written here from scratch: a made-up quotation
with its specification (Markdown, two revisions, two pages each), a small
English data sheet (SVG) with a word hyphenated across lines and a ligature,
and fake model answers in the shape of schemas/1.0/grounded-answer.schema.json.
No model was run: the answers were written by hand to exercise correct,
misquoted, fabricated, wrong-page, stale, ambiguous, renumbered, wrong-unit,
uncited, inferred and computed claims. expected.json is the status the
verifier must give every claim; tests/grounding.rs holds it to that.

The answers name element ids of the element index (tbl_cell_1_29 and so on)
and the SHA-256 of the documents, so a change to the Markdown reader's layout
or to a document shows up here, not as a silent pass.
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/fixtures/grounding"

ESTIMATE_V1 = """# 御見積書

架空の見積書と仕様書です（docsvg のテスト用に作成した架空の内容）。

見積番号：Q-2026-0042　発行日：２０２６年１２月１日

宛先：架空工業株式会社 御中

件名：第二工場 制御盤更新工事

| 品目 | 数量 | 単価 | 金額 |
|---|---|---|---|
| 制御盤 A-1 | 2 台 | 1,200,000 円 | 2,400,000 円 |
| 配線工事 | 1 式 | 850,000 円 | 850,000 円 |
| 試運転調整 | 1 式 | 150,000 円 | 150,000 円 |
| 端子台 | 40 個 | 1,200 円 | 48,000 円 |
| 合計（税抜） | | | 3,448,000 円 |

## 見積条件

納期は受注後４５日以内とし、設置作業は平日の日中に行うものとします。なお、本見積の有効期限は発行日から３０日間です。

支払条件は検収月末締め翌月末払いとします。

既設盤の撤去および産業廃棄物の処分費用は本見積に含みません。

## 仕様書

### 1. 適用範囲

本仕様書は、第二工場に設置する制御盤 A-1 の製作、据付および試運転に適用する。

### 2. 電源

定格電圧は三相 200 V、周波数は 60 Hz とする。

最大消費電力は 3.5 kW とする。

### 3. 構造

盤の外形寸法は幅 800 mm、高さ 2,100 mm、奥行 600 mm とする。

保護等級は IP54 以上とし、扉には施錠装置を設ける。

### 4. 環境条件

使用周囲温度は 0 ℃ から 40 ℃ まで、相対湿度は 85 % 以下（結露なきこと）とする。

### 5. 試験

工場試験として、外観検査、絶縁抵抗試験および耐電圧試験を行う。

絶縁抵抗は DC 500 V メガーで 1 MΩ 以上とする。

耐電圧試験は AC 1,500 V を 1 分間印加して異常のないこととする。

### 6. 保証

保証期間は引渡し後 1 年間とする。

### 7. 提出図書

承認図、完成図および試験成績書を各 3 部提出する。

### 8. 塗装

盤の塗装色は マンセル 5Y7/1 とし、半艶仕上げとする。

### 9. 銘板

各機器には名称を記した銘板を取り付ける。

### 10. その他

本仕様書に定めのない事項は、別途協議のうえ決定する。

試運転調整は第二工場の稼働停止日に実施する。
"""

# The second revision changes a unit price and the warranty.
ESTIMATE_V2 = (ESTIMATE_V1
               .replace("| 端子台 | 40 個 | 1,200 円 | 48,000 円 |\n| 合計（税抜） | | | 3,448,000 円 |",
                        "| 端子台 | 40 個 | 1,300 円 | 52,000 円 |\n| 合計（税抜） | | | 3,452,000 円 |")
               .replace("保証期間は引渡し後 1 年間とする。", "保証期間は引渡し後 2 年間とする。"))

DATASHEET = """<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200" viewBox="0 0 400 200">
  <text id="title" x="20" y="30" font-size="16">Pump P-7 data sheet</text>
  <text id="line-1" x="20" y="60" font-size="12">The pump meets the conditions of speci-</text>
  <text id="line-2" x="20" y="76" font-size="12">fication DS-12 at 50 Hz.</text>
  <text id="line-3" x="20" y="100" font-size="12">Rated ﬂow: 12.5 m³/h</text>
</svg>
"""

DOCUMENTS = {
    "estimate-v1.md": ESTIMATE_V1.encode(),
    "estimate-v2.md": ESTIMATE_V2.encode(),
    "datasheet.svg": DATASHEET.encode(),
}


def sha(name):
    return hashlib.sha256(DOCUMENTS[name]).hexdigest()


def cite(page=None, exact=None, prefix=None, suffix=None, elements=None, bbox=None, page_id=None, **extra):
    citation = {}
    if page_id is not None:
        citation["pageId"] = page_id
    if page is not None:
        citation["page"] = page
    if exact is not None:
        quote = {"exact": exact}
        if prefix is not None:
            quote["prefix"] = prefix
        if suffix is not None:
            quote["suffix"] = suffix
        citation["quote"] = quote
    if elements:
        citation["elementIds"] = elements
    if bbox is not None:
        citation["bbox"] = dict(zip(("x", "y", "width", "height"), bbox))
    citation.update(extra)
    return citation


def claim(ident, text, citations, kind="quoted", values=None, computation=None, expect=None):
    item = {"id": ident, "text": text, "kind": kind, "citations": citations}
    if values:
        item["values"] = [dict(zip(("value", "unit"), value)) for value in values]
    if computation:
        item["computation"] = computation
    EXPECTED.setdefault(CURRENT[0], {})[ident] = expect
    return item


def inputs(*items):
    return [{"name": name, "value": value, "unit": unit, "citation": citation}
            for name, value, unit, citation in items]


EXPECTED = {}
CURRENT = [None]


def answer(document_id, revision, question, text, claims, status="answered"):
    value = {"schemaVersion": "1.0", "question": question, "answerStatus": status}
    if text is not None:
        value["answer"] = text
    value["document"] = {"documentId": document_id, "revision": revision}
    value["claims"] = claims
    value["origin"] = {"provider": "fixture", "model": "hand-written-fake", "runId": "fixture-1",
                       "promptVersion": "p1"}
    return value


def estimate_mixed():
    CURRENT[0] = "answers/estimate-mixed.json"
    claims = [
        claim("table-cell", "端子台の単価は 1,200 円です。",
              [cite(1, "1,200 円", elements=["tbl_cell_1_29"])], values=[(1200, "円")], expect="supported"),
        claim("wrapped-line", "見積の有効期限は発行日から 30 日間です。",
              [cite(1, "本見積の有効期限は発行日から30日間です")], values=[(30, "日")], expect="supported"),
        claim("full-width", "納期は受注後 45 日以内です。",
              [cite(1, "納期は受注後45日以内")], values=[(45, "日")], expect="supported"),
        claim("date", "発行日は 2026 年 12 月 1 日です。",
              [cite(1, "発行日：2026年12月1日")], expect="supported"),
        claim("element-only", "制御盤 A-1 の数量は 2 台です。",
              [cite(page_id="page-0001", elements=["tbl_cell_1_13"])], values=[(2, "台")], expect="supported"),
        claim("computed", "端子台の金額は 40 個 × 1,200 円 = 48,000 円です。", [], kind="computed",
              computation={"formula": "qty * unit_price",
                           "inputs": inputs(("qty", 40, "個", cite(1, "40 個", elements=["tbl_cell_1_28"])),
                                            ("unit_price", 1200, "円", cite(1, "1,200 円"))),
                           "result": {"value": 48000, "unit": "円"}},
              expect="supported"),
        claim("prefix", "試運転調整の数量は 1 式です。",
              [cite(1, "1 式", prefix="試運転調整")], expect="supported"),
        claim("element-narrows", "配線工事の数量は 1 式です。",
              [cite(1, "1 式", elements=["tbl_cell_1_18"])], expect="supported"),
        claim("box", "最大消費電力は 3.5 kW です。",
              [cite(1, "最大消費電力は 3.5 kW", bbox=(54, 720, 170, 18))], values=[(3.5, "kW")], expect="supported"),
        claim("misquoted", "定格電圧は単相 100 V です。",
              [cite(1, "定格電圧は単相 100 V")], values=[(100, "V")], expect="quote_not_found"),
        claim("fabricated", "盤内には冷却ファンを設けます。",
              [cite(2, "盤内には冷却ファンを設ける。")], expect="quote_not_found"),
        claim("wrong-page", "保証期間は引渡し後 1 年間です。",
              [cite(1, "保証期間は引渡し後 1 年間とする。")], expect="wrong_page"),
        claim("number-changed", "端子台の単価は 12,000 円です。",
              [cite(1, "1,200 円", elements=["tbl_cell_1_29"])], values=[(12000, "円")], expect="number_mismatch"),
        claim("number-in-text", "制御盤 A-1 の単価は 12,000,000 円です。",
              [cite(1, "1,200,000 円")], expect="number_mismatch"),
        claim("wrong-unit", "最大消費電力は 3.5 W です。",
              [cite(1, "最大消費電力は 3.5 kW とする。")], values=[(3.5, "W")], expect="unit_mismatch"),
        claim("uncited", "支払条件は月末締めです。", [], expect="uncited"),
        claim("inferred", "納期は 2027 年 1 月中旬になる見込みです。",
              [cite(1, "納期は受注後45日以内")], kind="inferred", expect="inferred_only"),
        claim("ambiguous", "配線工事の数量は 1 式です。",
              [cite(1, "1 式")], expect="ambiguous"),
        claim("other-cell", "端子台の単価は 1,200 円です。",
              [cite(1, "1,200 円", elements=["tbl_cell_1_30"])], expect="location_mismatch"),
        claim("other-box", "最大消費電力は 3.5 kW です。",
              [cite(1, "最大消費電力は 3.5 kW", bbox=(54, 80, 100, 15))], expect="location_mismatch"),
        claim("no-element", "端子台の単価は 1,200 円です。",
              [cite(1, "1,200 円", elements=["tbl_cell_9_99"])], expect="element_not_found"),
        claim("no-page", "保証期間は引渡し後 1 年間です。",
              [cite(9, "保証期間は引渡し後 1 年間とする。")], expect="page_not_found"),
        claim("other-document", "納期は受注後 45 日以内です。",
              [cite(1, "納期は受注後45日以内", documentId="another-estimate")], expect="wrong_document"),
        claim("old-revision", "端子台の単価は 1,300 円です。",
              [cite(1, "1,300 円", revision=sha("estimate-v2.md"))], expect="stale_revision"),
        claim("bad-sum", "合計は 3,500,000 円です。", [], kind="computed",
              computation={"formula": "a + b + c + d",
                           "inputs": inputs(("a", 2400000, "円", cite(1, "2,400,000 円")),
                                            ("b", 850000, "円", cite(1, "850,000 円", elements=["tbl_cell_1_20"])),
                                            ("c", 150000, "円", cite(1, "150,000 円", elements=["tbl_cell_1_25"])),
                                            ("d", 48000, "円", cite(1, "48,000 円"))),
                           "result": {"value": 3500000, "unit": "円"}},
              expect="computation_mismatch"),
        claim("half-cited", "保証期間は 1 年間で、塗装は半艶仕上げです。",
              [cite(2, "保証期間は引渡し後 1 年間とする。"), cite(2, "全艶仕上げとする。")],
              expect="quote_not_found"),
    ]
    return answer("fixture-estimate", sha("estimate-v1.md"), "見積の条件と仕様を教えてください。",
                  "端子台の単価は 1,200 円で、納期は受注後 45 日以内です。", claims)


def estimate_abstain():
    CURRENT[0] = "answers/estimate-abstain.json"
    EXPECTED[CURRENT[0]] = {}
    return answer("fixture-estimate", sha("estimate-v1.md"), "この盤の重量は何 kg ですか。",
                  "文書に記載なし。", [], status="not_in_document")


def estimate_strict():
    """Every field present, unused ones null: the strict schema's shape."""
    CURRENT[0] = "answers/estimate-strict.json"

    def strict_cite(page, exact, elements=()):
        return {"documentId": None, "revision": None, "pageId": None, "page": page,
                "quote": {"exact": exact, "prefix": None, "suffix": None},
                "elementIds": list(elements), "bbox": None}

    claims = [
        {"id": "voltage", "text": "定格電圧は三相 200 V です。", "kind": "quoted",
         "citations": [strict_cite(1, "定格電圧は三相 200 V")],
         "values": [{"value": 200, "unit": "V", "text": "200 V"}], "computation": None},
        {"id": "total", "text": "制御盤 A-1 の金額は 2 台 × 1,200,000 円 = 2,400,000 円です。", "kind": "computed",
         "citations": [], "values": [],
         "computation": {"formula": "count * price",
                         "inputs": [{"name": "count", "value": 2, "unit": "台",
                                     "citation": strict_cite(1, "2 台", ["tbl_cell_1_13"])},
                                    {"name": "price", "value": 1200000, "unit": "円",
                                     "citation": strict_cite(1, "1,200,000 円")}],
                         "result": {"value": 2400000, "unit": "円", "decimals": None}}},
    ]
    EXPECTED[CURRENT[0]] = {"voltage": "supported", "total": "supported"}
    return {"schemaVersion": "1.0", "question": "電圧と制御盤の金額は？", "answerStatus": "answered",
            "answer": None, "document": {"documentId": "fixture-estimate", "revision": sha("estimate-v1.md")},
            "claims": claims}


def datasheet():
    CURRENT[0] = "answers/datasheet.json"
    claims = [
        claim("hyphenated", "The pump meets the conditions of specification DS-12.",
              [cite(1, "conditions of specification DS-12")], expect="supported"),
        claim("ligature", "The rated flow is 12.5 m³/h.",
              [cite(1, "Rated flow: 12.5 m3/h")], values=[(12.5, "m³/h")], expect="supported"),
        claim("frequency", "It runs at 60 Hz.",
              [cite(1, "at 50 Hz")], values=[(60, "Hz")], expect="number_mismatch"),
    ]
    return answer("fixture-datasheet", sha("datasheet.svg"), "What does the data sheet say?", None, claims)


def files():
    written = {f"documents/{name}": data for name, data in DOCUMENTS.items()}
    EXPECTED.clear()
    for name, build in [("answers/estimate-mixed.json", estimate_mixed),
                        ("answers/estimate-abstain.json", estimate_abstain),
                        ("answers/estimate-strict.json", estimate_strict),
                        ("answers/datasheet.json", datasheet)]:
        value = build()
        written[name] = (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode()
    expected = {
        "description": "The status tests/grounding.rs expects for every claim of every answer, and the document each answer is checked against.",
        "documents": {"answers/estimate-mixed.json": "documents/estimate-v1.md",
                      "answers/estimate-abstain.json": "documents/estimate-v1.md",
                      "answers/estimate-strict.json": "documents/estimate-v1.md",
                      "answers/datasheet.json": "documents/datasheet.svg"},
        "claims": EXPECTED,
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
        print("stale grounding fixtures: " + ", ".join(stale) + "; run scripts/generate-grounding-fixtures.py",
              file=sys.stderr)
        return 1
    if not args.check:
        print(f"wrote {len(files())} files into {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
