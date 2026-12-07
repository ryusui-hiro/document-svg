#!/usr/bin/env python3
"""Write tests/fixtures/xlsx_realistic.xlsx: an invoice, a dashboard and terms.

The package is generated with the standard library and the packaging
helpers of `scripts/generate-xlsx-workbook-fixture.py` and
`scripts/generate-xlsx-business-fixture.py`, so the output is
byte-for-byte reproducible, which `tests/test_xlsx_fixture_generation.py`
checks.

Sheets, in workbook order:

1. Invoice    a logo anchored to one cell with offsets, a merged title, a
              wrapped address and note in merged ranges, an item table, a
              rotated "PAID" text box, and a signature picture anchored
              across a hidden column. Printed fit to one page wide and
              centred horizontally, within the print area B1:H30.
2. Lookup     hidden.
3. Dashboard  data bars over negative values and over a fixed 0..100 range,
              a three-colour scale, arrow and traffic-light icon sets (one
              reversed, without its values), wrapped text in a merged
              range, a picture cropped top and bottom and rotated, an arrow,
              a connector with an arrowhead, a gradient ellipse, a rotated
              box with text and a bottom-aligned text box. Landscape, with
              a column break after F.
4. Archive    very hidden.
5. Terms      long wrapped paragraphs in merged ranges, a shrink-to-fit
              cell, an indented cell, a manual row break and a scale of 80%.
6. Ledger     dates, accounting formats with a dash for zero, negatives in
              red, rich-text cells with coloured and bold runs, and a
              picture with a border.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "tests/fixtures/xlsx_realistic.xlsx"
MANIFEST = ROOT / "tests/fixtures/xlsx_realistic.provenance.json"


def load(name: str, path: str):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


base = load("xlsx_workbook_fixture", "scripts/generate-xlsx-workbook-fixture.py")
business = load("xlsx_business_fixture", "scripts/generate-xlsx-business-fixture.py")

R, MAIN, A, XML_HEAD = base.R, base.MAIN, base.A, base.XML_HEAD
relationships, emu, marker = base.relationships, base.emu, base.marker
picture, solid, drawing, number = base.picture, base.solid, base.drawing, base.number
worksheet, row_xml = business.worksheet, business.row_xml

ITEMS = [
    ("Consulting, March", 12, 150.0),
    ("Workshop materials", 30, 12.5),
    ("Travel", 1, 420.0),
    ("Licence renewal", 5, 99.0),
    ("Support hours", 18, 85.0),
]
SCORES = [42, -15, 88, 61, -40, 73, 5, 97, 30, -8]
TARGETS = [35, 120, 64, 12, 80, 50, 99, -10, 45, 70]
# (date serial, account, debit, credit)
LEDGER = [
    (46023, "Opening balance", 1500, 0),
    (46024, "Office rent", 0, 1200),
    (46027, "Consulting income", 2400, 0),
    (46030, "Travel", 0, 380.5),
    (46031, "Refund", 0, 0),
    (46034, "Equipment", 0, 3100),
]


def rich(reference: str, runs: list[tuple[str, str]], style: int = 0) -> str:
    """An inline rich-text cell: each run is (properties, text)."""
    body = "".join(
        (f"<r><rPr>{properties}</rPr>" if properties else "<r>")
        + f'<t xml:space="preserve">{text}</t></r>'
        for properties, text in runs
    )
    style_attribute = f' s="{style}"' if style else ""
    return f'<c r="{reference}"{style_attribute} t="inlineStr"><is>{body}</is></c>'


def text_shape(identifier: int, name: str, x: float, y: float, width: float, height: float, *,
               preset: str = "rect", fill: str = "<a:noFill/>", line: str = "", text: list[str],
               rotation: float = 0, align: str = "l", anchor: str = "t", text_box: bool = False,
               size: int = 1100, bold: bool = False, color: str = "000000") -> str:
    non_visual = '<xdr:cNvSpPr txBox="1"/>' if text_box else "<xdr:cNvSpPr/>"
    rotate = f' rot="{round(rotation * 60000)}"' if rotation else ""
    bold_attribute = ' b="1"' if bold else ""
    paragraphs = "".join(
        f'<a:p><a:pPr algn="{align}"/><a:r><a:rPr lang="en-US" sz="{size}"{bold_attribute}>'
        f"{solid(color)}</a:rPr><a:t>{line_text}</a:t></a:r></a:p>"
        for line_text in text
    )
    return (
        f'<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{identifier}" name="{name}"/>'
        f"{non_visual}</xdr:nvSpPr><xdr:spPr><a:xfrm{rotate}><a:off x=\"{emu(x)}\" y=\"{emu(y)}\"/>"
        f'<a:ext cx="{emu(width)}" cy="{emu(height)}"/></a:xfrm>'
        f'<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{fill}{line}</xdr:spPr>'
        f'<xdr:txBody><a:bodyPr wrap="square" rtlCol="0" anchor="{anchor}"/><a:lstStyle/>'
        f"{paragraphs}</xdr:txBody></xdr:sp>"
    )


def plain_shape(identifier: int, name: str, x: float, y: float, width: float, height: float, *,
                preset: str, fill: str, line: str) -> str:
    return (
        f'<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{identifier}" name="{name}"/>'
        f"<xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x=\"{emu(x)}\" y=\"{emu(y)}\"/>"
        f'<a:ext cx="{emu(width)}" cy="{emu(height)}"/></a:xfrm>'
        f'<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{fill}{line}</xdr:spPr></xdr:sp>'
    )


def connector(identifier: int, x: float, y: float, width: float, height: float) -> str:
    return (
        f'<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="{identifier}" name="Connector"/>'
        "<xdr:cNvCxnSpPr/></xdr:nvCxnSpPr><xdr:spPr><a:xfrm>"
        f'<a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(width)}" cy="{emu(height)}"/></a:xfrm>'
        '<a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom>'
        f'<a:ln w="25400">{solid("C00000")}<a:tailEnd type="triangle"/></a:ln></xdr:spPr>'
        "</xdr:cxnSp>"
    )


def anchor(kind: str, start: tuple, end: tuple, content: str) -> str:
    return (
        f'<xdr:twoCellAnchor editAs="{kind}">' + marker("from", *start) + marker("to", *end)
        + content + "<xdr:clientData/></xdr:twoCellAnchor>"
    )


def build() -> dict[str, bytes]:
    strings = base.Strings()
    s = strings.cell
    entries: dict[str, bytes] = {}
    line = lambda color, width=12700: f'<a:ln w="{width}">{solid(color)}</a:ln>'  # noqa: E731

    # ---- Invoice ---------------------------------------------------------
    invoice_rows = [
        row_xml(1, [s("D1", "INVOICE", 4), '<c r="E1" s="4"/>', '<c r="F1" s="4"/>']).replace(
            '<row r="1">', '<row r="1" ht="42" customHeight="1">'
        ),
        row_xml(3, [s("B3", "Example Trading Co.\n1-2-3 Sample Street\nTokyo 100-0001", 5),
                    s("E3", "Payment is due within 30 days of the invoice date. Thank you.", 6),
                    '<c r="F3" s="6"/>']),
        *[row_xml(number_row, [f'<c r="C{number_row}" s="5"/>', f'<c r="E{number_row}" s="6"/>',
                               f'<c r="F{number_row}" s="6"/>'])
          for number_row in range(4, 7)],
        row_xml(8, [s("B8", "Item", 1), s("C8", "Quantity", 1), s("D8", "Unit price", 1),
                    s("E8", "Amount", 1), s("F8", "Note", 1), s("G8", "Helper", 1)]),
    ]
    for index, (item, quantity, price) in enumerate(ITEMS):
        number_row = 9 + index
        invoice_rows.append(row_xml(number_row, [
            s(f"B{number_row}", item, 2), number(f"C{number_row}", quantity, style=2),
            number(f"D{number_row}", price, style=3),
            number(f"E{number_row}", quantity * price, f"C{number_row}*D{number_row}", style=3),
            f'<c r="F{number_row}" s="2"/>', number(f"G{number_row}", index + 1, style=2),
        ]))
    total = sum(quantity * price for _, quantity, price in ITEMS)
    invoice_rows.append(row_xml(15, [s("D15", "Total", 7), number("E15", total, "SUM(E9:E13)", style=7)]))
    invoice_rows.append(row_xml(18, [s("B18", "Authorised signature", 11)]))
    entries["xl/worksheets/sheet1.xml"] = worksheet(
        invoice_rows,
        sheet_pr='<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr>',
        columns='<col min="1" max="1" width="3" customWidth="1"/>'
        '<col min="2" max="2" width="28" customWidth="1"/>'
        '<col min="3" max="4" width="12" customWidth="1"/>'
        '<col min="5" max="5" width="14" customWidth="1"/>'
        '<col min="6" max="6" width="16" customWidth="1"/>'
        '<col min="7" max="7" width="10" hidden="1" customWidth="1"/>'
        '<col min="8" max="8" width="12" customWidth="1"/>',
        merges='<mergeCells count="3"><mergeCell ref="D1:F1"/><mergeCell ref="B3:C6"/>'
        '<mergeCell ref="E3:F6"/></mergeCells><printOptions horizontalCentered="1"/>',
        page_setup='<pageSetup paperSize="9" orientation="portrait" fitToWidth="1" fitToHeight="0"/>',
        after_setup='<drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet1.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing1.xml")
    )
    entries["xl/drawings/drawing1.xml"] = drawing([
        "<xdr:oneCellAnchor>" + marker("from", 1, 0, 6, 3)
        + f'<xdr:ext cx="{emu(96)}" cy="{emu(36)}"/>'
        + picture(2, "Logo", "rId1", 0, 0, 96, 36) + "<xdr:clientData/></xdr:oneCellAnchor>",
        anchor("absolute", (3, 15, 10, 4), (5, 19, 30, 2),
               text_shape(3, "Paid stamp", 0, 0, 0, 0, fill="<a:noFill/>",
                          line=line("C00000", 38100), text=["PAID"], rotation=-15, align="ctr",
                          anchor="ctr", text_box=True, size=2400, bold=True, color="C00000")),
        anchor("twoCell", (5, 17), (8, 21), picture(4, "Signature", "rId2", 0, 0, 0, 0)),
    ])
    entries["xl/drawings/_rels/drawing1.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image1.png"),
        ("rId2", f"{R}/image", "../media/image2.png"),
    )
    entries["xl/media/image1.png"] = base.png_bytes(
        96, 36, lambda x, y: (31, 78, 121) if x < 36 else ((255, 255, 255) if y % 12 < 8 else (180, 198, 231))
    )
    entries["xl/media/image2.png"] = base.png_bytes(
        120, 40, lambda x, y: (40, 40, 120) if abs(y - 20 - 12 * ((x // 15) % 2 * 2 - 1) * ((x % 15) / 15)) < 2
        else (255, 255, 255)
    )

    # ---- Lookup (hidden) and Archive (very hidden) -------------------------
    entries["xl/worksheets/sheet2.xml"] = worksheet(
        [row_xml(1, [s("A1", "Rate"), number("B1", 0.1)])],
        page_setup='<pageSetup orientation="portrait"/>',
    )
    entries["xl/worksheets/sheet4.xml"] = worksheet(
        [row_xml(1, [s("A1", "Archived")])], page_setup='<pageSetup orientation="portrait"/>'
    )

    # ---- Dashboard -------------------------------------------------------
    dashboard_rows = [row_xml(1, [s("A1", "Team", 1), s("B1", "Score", 1), s("C1", "Heat", 1),
                                  s("D1", "Trend", 1), s("E1", "Status", 1), s("F1", "Target", 1),
                                  s("H1", "Summary", 1)])]
    for index, (score, target) in enumerate(zip(SCORES, TARGETS)):
        number_row = 2 + index
        cells = [s(f"A{number_row}", f"Team {chr(65 + index)}", 2)]
        cells += [number(f"{column}{number_row}", score, style=2) for column in "BCDE"]
        cells.append(number(f"F{number_row}", target, style=2))
        if number_row == 2:
            cells.append(s("H2", "Scores are weekly averages. Teams below zero missed their "
                           "commitments and are reviewed on Monday.", 6))
            cells += [f'<c r="{column}2" s="6"/>' for column in "IJK"]
        elif number_row <= 5:
            cells += [f'<c r="{column}{number_row}" s="6"/>' for column in "HIJK"]
        dashboard_rows.append(row_xml(number_row, cells))
    formats = (
        '<conditionalFormatting sqref="B2:B11"><cfRule type="dataBar" priority="1"><dataBar>'
        '<cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule>'
        "</conditionalFormatting>"
        '<conditionalFormatting sqref="C2:C11"><cfRule type="colorScale" priority="2"><colorScale>'
        '<cfvo type="min"/><cfvo type="percentile" val="50"/><cfvo type="max"/>'
        '<color rgb="FFF8696B"/><color rgb="FFFFEB84"/><color rgb="FF63BE7B"/></colorScale>'
        "</cfRule></conditionalFormatting>"
        '<conditionalFormatting sqref="D2:D11"><cfRule type="iconSet" priority="3">'
        '<iconSet iconSet="3Arrows"><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/>'
        '<cfvo type="percent" val="67"/></iconSet></cfRule></conditionalFormatting>'
        '<conditionalFormatting sqref="E2:E11"><cfRule type="iconSet" priority="4">'
        '<iconSet iconSet="3TrafficLights1" showValue="0" reverse="1"><cfvo type="percent" val="0"/>'
        '<cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet></cfRule>'
        "</conditionalFormatting>"
        '<conditionalFormatting sqref="F2:F11"><cfRule type="dataBar" priority="5"><dataBar>'
        '<cfvo type="num" val="0"/><cfvo type="num" val="100"/><color rgb="FF63BE7B"/></dataBar>'
        "</cfRule></conditionalFormatting>"
    )
    entries["xl/worksheets/sheet3.xml"] = worksheet(
        dashboard_rows,
        columns='<col min="1" max="1" width="12" customWidth="1"/>'
        '<col min="2" max="6" width="11" customWidth="1"/>'
        '<col min="8" max="11" width="10" customWidth="1"/>',
        merges='<mergeCells count="1"><mergeCell ref="H2:K5"/></mergeCells>' + formats,
        page_setup='<pageSetup paperSize="9" orientation="landscape"/>',
        after_setup='<colBreaks count="1" manualBreakCount="1"><brk id="6" max="1048575" man="1"/>'
        '</colBreaks><drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet3.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing2.xml")
    )
    entries["xl/drawings/drawing2.xml"] = drawing([
        anchor("oneCell", (7, 6, 10, 6), (9, 13),
               picture(2, "Cropped rotated", "rId1", 0, 0, 0, 0,
                       crop='<a:srcRect t="20000" b="20000"/>', xfrm_attributes=' rot="1800000"')),
        anchor("oneCell", (10, 6), (12, 9),
               plain_shape(3, "Arrow", 0, 0, 0, 0, preset="rightArrow", fill=solid("70AD47"),
                           line=line("38572A"))),
        anchor("oneCell", (10, 10), (12, 13), connector(4, 0, 0, 0, 0)),
        anchor("oneCell", (13, 1), (15, 6),
               plain_shape(5, "Gradient ellipse", 0, 0, 0, 0, preset="ellipse",
                           fill='<a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0">'
                           '<a:srgbClr val="FFC000"/></a:gs><a:gs pos="100000"><a:srgbClr '
                           'val="C55A11"/></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/>'
                           "</a:gradFill>", line=line("843C0C"))),
        anchor("oneCell", (13, 7), (16, 11),
               text_shape(6, "Rotated box", 0, 0, 0, 0, preset="roundRect", fill=solid("DDEBF7"),
                          line=line("1F4E79"), text=["Review", "Monday"], rotation=20,
                          align="ctr", anchor="ctr")),
        anchor("oneCell", (1, 12), (6, 17),
               text_shape(7, "Footnote", 0, 0, 0, 0, fill=solid("F2F2F2"), line=line("A6A6A6"),
                          text=["Data as of the last Friday.", "Source: weekly report."],
                          align="r", anchor="b", text_box=True, size=900, color="595959")),
    ])
    entries["xl/drawings/_rels/drawing2.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image3.png")
    )
    entries["xl/media/image3.png"] = base.quadrant_png(100, 80)

    # ---- Terms -----------------------------------------------------------
    paragraph = ("These terms apply to every order placed with Example Trading Co. Prices exclude "
                 "tax unless stated. Deliveries are made within ten working days of the order, and "
                 "risk passes to the customer on delivery. ")
    terms_rows = [row_xml(1, [s("A1", "Terms and conditions", 8)])]
    for block in range(4):
        top = 3 + block * 8
        terms_rows.append(row_xml(top, [s(f"A{top}", f"{block + 1}. " + paragraph * (block + 1), 5)]))
    terms_rows.append(row_xml(36, [s("A36", "This line is long and shrinks to fit its cell", 9)]))
    terms_rows.append(row_xml(37, [s("A37", "Indented clause", 10)]))
    entries["xl/worksheets/sheet5.xml"] = worksheet(
        terms_rows,
        columns='<col min="1" max="8" width="11" customWidth="1"/>',
        merges='<mergeCells count="4">'
        + "".join(f'<mergeCell ref="A{3 + block * 8}:H{8 + block * 8}"/>' for block in range(4))
        + "</mergeCells>",
        page_setup='<pageSetup paperSize="9" orientation="portrait" scale="80"/>',
        after_setup='<rowBreaks count="1" manualBreakCount="1"><brk id="18" max="16383" man="1"/>'
        "</rowBreaks>",
    )

    # ---- Ledger ----------------------------------------------------------
    ledger_rows = [row_xml(1, [s("A1", "Date", 1), s("B1", "Account", 1), s("C1", "Debit", 1),
                               s("D1", "Credit", 1), s("E1", "Balance", 1), s("F1", "Change", 1),
                               s("G1", "Status", 1)])]
    balance = 0.0
    previous = None
    for index, (serial, account, debit, credit) in enumerate(LEDGER):
        number_row = 2 + index
        balance += debit - credit
        change = 0.0 if previous in (None, 0) else (balance - previous) / abs(previous)
        previous = balance
        ledger_rows.append(row_xml(number_row, [
            number(f"A{number_row}", serial, style=12), s(f"B{number_row}", account, 2),
            number(f"C{number_row}", debit, style=13), number(f"D{number_row}", credit, style=13),
            number(f"E{number_row}", balance, style=14),
            number(f"F{number_row}", round(change, 4), style=15),
        ]))
    ledger_rows[2] = ledger_rows[2].replace(
        "</row>", rich("G3", [("", "Status: "), ('<b/><color rgb="FF00B050"/>', "paid")], 2) + "</row>"
    )
    ledger_rows[6] = ledger_rows[6].replace(
        "</row>", rich("G7", [("", "Note: "), ('<i/><color rgb="FFC00000"/>', "over budget")], 2)
        + "</row>"
    )
    entries["xl/worksheets/sheet6.xml"] = worksheet(
        ledger_rows,
        columns='<col min="1" max="1" width="12" customWidth="1"/>'
        '<col min="2" max="2" width="20" customWidth="1"/>'
        '<col min="3" max="5" width="13" customWidth="1"/>'
        '<col min="6" max="6" width="9" customWidth="1"/>'
        '<col min="7" max="7" width="20" customWidth="1"/>',
        page_setup='<pageSetup paperSize="9" orientation="landscape"/>',
        after_setup='<drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet6.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing3.xml")
    )
    framed = picture(2, "Framed picture", "rId1", 0, 0, 0, 0).replace(
        "</xdr:spPr></xdr:pic>", f'<a:ln w="38100">{solid("1F4E79")}</a:ln></xdr:spPr></xdr:pic>'
    )
    entries["xl/drawings/drawing3.xml"] = drawing([anchor("oneCell", (1, 9, 6, 6), (3, 17), framed)])
    entries["xl/drawings/_rels/drawing3.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image3.png")
    )

    # ---- Workbook --------------------------------------------------------
    sheets = [("Invoice", ""), ("Lookup", ' state="hidden"'), ("Dashboard", ""),
              ("Archive", ' state="veryHidden"'), ("Terms", ""), ("Ledger", "")]
    entries["xl/workbook.xml"] = (
        XML_HEAD
        + f'<workbook xmlns="{MAIN}" xmlns:r="{R}"><sheets>'
        + "".join(f'<sheet name="{name}" sheetId="{index}"{state} r:id="rId{index}"/>'
                  for index, (name, state) in enumerate(sheets, 1))
        + '</sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="0">'
        "Invoice!$B$1:$H$30</definedName></definedNames></workbook>"
    ).encode()
    entries["xl/_rels/workbook.xml.rels"] = relationships(
        *[(f"rId{index}", f"{R}/worksheet", f"worksheets/sheet{index}.xml") for index in range(1, 7)],
        ("rId7", f"{R}/styles", "styles.xml"),
        ("rId8", f"{R}/sharedStrings", "sharedStrings.xml"),
    )
    thin = ('<left style="thin"><color rgb="FF808080"/></left><right style="thin"><color '
            'rgb="FF808080"/></right><top style="thin"><color rgb="FF808080"/></top><bottom '
            'style="thin"><color rgb="FF808080"/></bottom><diagonal/>')
    entries["xl/styles.xml"] = (
        XML_HEAD
        + f'<styleSheet xmlns="{MAIN}"><numFmts count="4">'
        '<numFmt numFmtId="164" formatCode="yyyy/mm/dd"/>'
        '<numFmt numFmtId="165" formatCode="_-* #,##0.00_-;\\-* #,##0.00_-;_-* &quot;-&quot;??_-;_-@_-"/>'
        '<numFmt numFmtId="166" formatCode="#,##0.00;[Red]\\-#,##0.00"/>'
        '<numFmt numFmtId="167" formatCode="0.0%;[Red]\\-0.0%"/></numFmts>'
        '<fonts count="4">'
        '<font><sz val="11"/><name val="Calibri"/></font>'
        '<font><b/><sz val="11"/><name val="Calibri"/></font>'
        '<font><b/><sz val="18"/><color rgb="FF1F4E79"/><name val="Calibri"/></font>'
        '<font><i/><sz val="9"/><color rgb="FF595959"/><name val="Calibri"/></font></fonts>'
        '<fills count="4"><fill><patternFill patternType="none"/></fill>'
        '<fill><patternFill patternType="gray125"/></fill>'
        '<fill><patternFill patternType="solid"><fgColor rgb="FFDDEBF7"/><bgColor indexed="64"/>'
        '</patternFill></fill><fill><patternFill patternType="solid"><fgColor rgb="FFFFF2CC"/>'
        '<bgColor indexed="64"/></patternFill></fill></fills>'
        f'<borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border>'
        f"<border>{thin}</border></borders>"
        '<cellXfs count="16"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>'
        '<xf numFmtId="0" fontId="1" fillId="2" borderId="1" applyFont="1" applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1"/>'
        '<xf numFmtId="4" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="2" fillId="0" borderId="0" applyFont="1" applyAlignment="1">'
        '<alignment horizontal="right" vertical="center"/></xf>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="0" applyAlignment="1">'
        '<alignment vertical="top" wrapText="1"/></xf>'
        '<xf numFmtId="0" fontId="0" fillId="3" borderId="1" applyFill="1" applyBorder="1" '
        'applyAlignment="1"><alignment horizontal="center" vertical="center" wrapText="1"/></xf>'
        '<xf numFmtId="4" fontId="1" fillId="0" borderId="1" applyNumberFormat="1" applyFont="1" '
        'applyBorder="1"/>'
        '<xf numFmtId="0" fontId="2" fillId="0" borderId="0" applyFont="1"/>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1" applyAlignment="1">'
        '<alignment shrinkToFit="1"/></xf>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="0" applyAlignment="1">'
        '<alignment horizontal="left" indent="2"/></xf>'
        '<xf numFmtId="0" fontId="3" fillId="0" borderId="0" applyFont="1"/>'
        '<xf numFmtId="164" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="165" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="166" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>'
        '<xf numFmtId="167" fontId="0" fillId="0" borderId="1" applyNumberFormat="1" applyBorder="1"/>'
        "</cellXfs></styleSheet>"
    ).encode()
    entries["xl/sharedStrings.xml"] = strings.xml()

    overrides = {
        "/xl/workbook.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        "/xl/styles.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
        "/xl/sharedStrings.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml",
    }
    for index in range(1, 7):
        overrides[f"/xl/worksheets/sheet{index}.xml"] = (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
        )
    for index in range(1, 4):
        overrides[f"/xl/drawings/drawing{index}.xml"] = "application/vnd.openxmlformats-officedocument.drawing+xml"
    defaults = {
        "rels": "application/vnd.openxmlformats-package.relationships+xml",
        "xml": "application/xml",
        "png": "image/png",
    }
    types = (
        XML_HEAD
        + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        + "".join(f'<Default Extension="{key}" ContentType="{value}"/>' for key, value in defaults.items())
        + "".join(f'<Override PartName="{key}" ContentType="{value}"/>' for key, value in overrides.items())
        + "</Types>"
    ).encode()
    package = {"[Content_Types].xml": types}
    package["_rels/.rels"] = relationships(("rId1", f"{R}/officeDocument", "xl/workbook.xml"))
    package.update(sorted(entries.items()))
    return package


def write(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, payload in build().items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o600 << 16
            archive.writestr(info, payload)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", type=Path, default=OUTPUT)
    args = parser.parse_args()
    write(args.output)
    if args.output.resolve() == OUTPUT:
        manifest = {
            "generator": "scripts/generate-xlsx-realistic-fixture.py",
            "description": "Synthetic five-sheet workbook: an invoice with a logo, merged wrapped "
            "text, a rotated text box and a picture across a hidden column, a hidden and a very "
            "hidden sheet, a dashboard with data bars, a colour scale, icon sets, a cropped and "
            "rotated picture, shapes and text boxes, and a terms sheet with wrapped merged "
            "paragraphs and a manual break. Every byte is generated by the script.",
            "license": "MIT OR Apache-2.0",
            "sha256": {
                "tests/fixtures/xlsx_realistic.xlsx": hashlib.sha256(OUTPUT.read_bytes()).hexdigest()
            },
        }
        MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n")
    print(args.output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
