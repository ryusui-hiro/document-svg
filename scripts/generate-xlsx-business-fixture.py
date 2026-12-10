#!/usr/bin/env python3
"""Write tests/fixtures/xlsx_business.xlsx: what a business report workbook prints.

The package is generated with the standard library and the packaging
helpers of `scripts/generate-xlsx-workbook-fixture.py`, so the output is
byte-for-byte reproducible, which `tests/test_xlsx_fixture_generation.py`
checks.

Sheets, in workbook order:

1. Outline    four regions of six items, each with a summary row. The rows
              of two regions are grouped and collapsed, columns D:E are
              grouped and hidden, the print area is A1:H25 with row 1 as
              the print title and a manual break after row 12, and two
              comments are printed after the sheet (cellComments="atEnd").
2. Charts     a smoothed scatter chart with axis titles, columns combined
              with a percentage line on a secondary axis, horizontal bars
              with value labels, and a pie with percentage labels.
3. Drawings   a picture anchored over the merged range B3:D8, and a group of
              a rounded box, a picture and an ellipse whose child
              coordinates are twice its size.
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
OUTPUT = ROOT / "tests/fixtures/xlsx_business.xlsx"
MANIFEST = ROOT / "tests/fixtures/xlsx_business.provenance.json"

_spec = importlib.util.spec_from_file_location(
    "xlsx_workbook_fixture", ROOT / "scripts/generate-xlsx-workbook-fixture.py"
)
base = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(base)

R, MAIN, A, C, XML_HEAD = base.R, base.MAIN, base.A, base.C, base.XML_HEAD
relationships, emu, marker = base.relationships, base.emu, base.marker
picture, shape, solid, drawing = base.picture, base.shape, base.solid, base.drawing

REGIONS = ["North", "South", "East", "West"]
# Q1..Q4 for each item of each region: a fixed table, so totals are exact.
SALES = [
    [[67, 52, 98, 67], [75, 40, 79, 33], [75, 61, 99, 88], [33, 45, 44, 48], [28, 51, 48, 98], [91, 37, 64, 60]],
    [[41, 77, 30, 58], [62, 18, 95, 22], [55, 66, 21, 47], [12, 90, 36, 71], [80, 25, 64, 19], [32, 59, 83, 40]],
    [[73, 52, 52, 20], [68, 75, 63, 62], [80, 29, 33, 50], [39, 88, 33, 13], [18, 57, 48, 61], [23, 54, 52, 18]],
    [[59, 14, 72, 36], [26, 81, 47, 90], [94, 33, 15, 62], [47, 70, 58, 11], [15, 42, 99, 54], [66, 23, 38, 77]],
]
MONTHS = [f"M{index}" for index in range(1, 9)]
SALES_BY_MONTH = [71, 102, 105, 93, 67, 115, 63, 113]
MARGIN = [0.31, 0.15, 0.16, 0.29, 0.1, 0.19, 0.22, 0.13]
X_VALUES = [1.5, 3, 4.5, 6, 7.5, 9, 10.5, 12]
Y_VALUES = [1.1, 5.5, 6.9, 1.9, 7.9, 8.1, 7.8, 8.9]
SHARE = [19, 19, 9, 18, 30]


def column_letter(index: int) -> str:
    return "ABCDEFGHIJKLMNOPQRSTUVWXYZ"[index - 1]


def row_xml(number: int, cells: list[str], *, level: int = 0, hidden: bool = False,
            collapsed: bool = False) -> str:
    attributes = f' outlineLevel="{level}"' if level else ""
    attributes += ' hidden="1"' if hidden else ""
    attributes += ' collapsed="1"' if collapsed else ""
    return f'<row r="{number}"{attributes}>{"".join(cells)}</row>'


def worksheet(rows: list[str], *, sheet_pr: str = "", columns: str = "", merges: str = "",
              page_setup: str = "", after_setup: str = "") -> bytes:
    cols = f"<cols>{columns}</cols>" if columns else ""
    return (
        XML_HEAD
        + f'<worksheet xmlns="{MAIN}" xmlns:r="{R}">{sheet_pr}<sheetViews><sheetView '
        'workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="15" '
        f'outlineLevelRow="1" outlineLevelCol="1"/>{cols}<sheetData>{"".join(rows)}</sheetData>'
        f"{merges}"
        '<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>'
        f"{page_setup}{after_setup}</worksheet>"
    ).encode()


def rich_title(text: str) -> str:
    return (
        f"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></c:rich>"
        '</c:tx><c:overlay val="0"/></c:title>'
    )


def reference(kind: str, formula: str, values: list, numbers: bool) -> str:
    points = "".join(f'<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>' for index, value in enumerate(values))
    if numbers:
        return (
            f"<c:{kind}><c:numRef><c:f>{formula}</c:f><c:numCache><c:formatCode>General</c:formatCode>"
            f'<c:ptCount val="{len(values)}"/>{points}</c:numCache></c:numRef></c:{kind}>'
        )
    return (
        f"<c:{kind}><c:strRef><c:f>{formula}</c:f><c:strCache>"
        f'<c:ptCount val="{len(values)}"/>{points}</c:strCache></c:strRef></c:{kind}>'
    )


def series(index: int, name: str, body: str, extra: str = "") -> str:
    return (
        f'<c:ser><c:idx val="{index}"/><c:order val="{index}"/><c:tx><c:v>{name}</c:v></c:tx>'
        f"{extra}{body}</c:ser>"
    )


def axis(kind: str, identifier: int, cross: int, position: str, *, title: str = "",
         gridlines: bool = False, extra: str = "") -> str:
    return (
        f'<c:{kind}><c:axId val="{identifier}"/><c:scaling><c:orientation val="minMax"/></c:scaling>'
        f'<c:delete val="0"/><c:axPos val="{position}"/>'
        + ("<c:majorGridlines/>" if gridlines else "")
        + (rich_title(title) if title else "")
        + f'<c:crossAx val="{cross}"/>{extra}</c:{kind}>'
    )


def chart(title: str, plot_area: str, legend: bool = True) -> bytes:
    legend_xml = '<c:legend><c:legendPos val="r"/><c:overlay val="0"/></c:legend>' if legend else ""
    return (
        XML_HEAD
        + f'<c:chartSpace xmlns:c="{C}" xmlns:a="{A}" xmlns:r="{R}"><c:chart>{rich_title(title)}'
        f'<c:autoTitleDeleted val="0"/><c:plotArea>{plot_area}</c:plotArea>{legend_xml}'
        '<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart></c:chartSpace>'
    ).encode()


def build() -> dict[str, bytes]:
    strings = base.Strings()
    s = strings.cell
    number = base.number
    entries: dict[str, bytes] = {}

    # ---- Outline ---------------------------------------------------------
    headings = ["Region", "Item", "Q1", "Q2", "Q3", "Q4", "Total", "Note"]
    rows = [row_xml(1, [s(f"{column_letter(index + 1)}1", text, 1) for index, text in enumerate(headings)])]
    current = 2
    for region_index, region in enumerate(REGIONS):
        hidden = region in ("South", "West")
        first = current
        for item_index, quarters in enumerate(SALES[region_index]):
            cells = [s(f"A{current}", region, 2), s(f"B{current}", f"Item {item_index + 1}", 2)]
            for quarter, value in enumerate(quarters):
                cells.append(number(f"{column_letter(quarter + 3)}{current}", value, style=2))
            cells.append(number(f"G{current}", sum(quarters), f"SUM(C{current}:F{current})", style=2))
            if current == 2:
                cells.append(s("H2", "see note", 2))
            rows.append(row_xml(current, cells, level=1, hidden=hidden))
            current += 1
        totals = [s(f"A{current}", f"{region} total", 3), s(f"B{current}", "", 3)]
        for quarter in range(5):
            letter = column_letter(quarter + 3)
            value = sum(
                sum(item) if quarter == 4 else item[quarter] for item in SALES[region_index]
            )
            totals.append(number(f"{letter}{current}", value, f"SUM({letter}{first}:{letter}{current - 1})", style=3))
        rows.append(row_xml(current, totals, collapsed=hidden))
        current += 1
    entries["xl/worksheets/sheet1.xml"] = worksheet(
        rows,
        sheet_pr='<sheetPr><outlinePr summaryBelow="1"/><pageSetUpPr fitToPage="0"/></sheetPr>',
        columns='<col min="4" max="5" width="9.140625" hidden="1" outlineLevel="1"/>'
        '<col min="6" max="6" width="9.140625" collapsed="1"/>'
        '<col min="8" max="8" width="18" customWidth="1"/>',
        page_setup='<pageSetup paperSize="1" orientation="portrait" cellComments="atEnd"/>',
        after_setup='<rowBreaks count="1" manualBreakCount="1"><brk id="12" max="16383" man="1"/>'
        '</rowBreaks><legacyDrawing r:id="rId2"/>',
    )
    entries["xl/worksheets/_rels/sheet1.xml.rels"] = relationships(
        ("rId1", f"{R}/comments", "../comments1.xml"),
        ("rId2", f"{R}/vmlDrawing", "../drawings/vmlDrawing1.vml"),
    )
    entries["xl/comments1.xml"] = (
        XML_HEAD
        + f'<comments xmlns="{MAIN}"><authors><author>Reviewer</author><author>Analyst</author>'
        '</authors><commentList><comment ref="H2" authorId="0"><text><r><rPr><b/><sz val="9"/>'
        '</rPr><t>Reviewer:</t></r><r><rPr><sz val="9"/></rPr><t xml:space="preserve">\n'
        'Checked by finance on 3 March.</t></r></text></comment><comment ref="C3" authorId="1">'
        '<text><r><rPr><b/><sz val="9"/></rPr><t>Analyst:</t></r><r><rPr><sz val="9"/></rPr>'
        '<t xml:space="preserve">\nEstimate; final figure due in April.</t></r></text></comment>'
        "</commentList></comments>"
    ).encode()
    note_shape = (
        '<v:shape type="#_x0000_t202" style="position:absolute;visibility:hidden" '
        'fillcolor="#ffffe1"><v:textbox/><x:ClientData ObjectType="Note"><x:Row>{row}</x:Row>'
        "<x:Column>{column}</x:Column></x:ClientData></v:shape>"
    )
    entries["xl/drawings/vmlDrawing1.vml"] = (
        '<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" '
        'xmlns:x="urn:schemas-microsoft-com:office:excel"><v:shapetype id="_x0000_t202" '
        'coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"/>'
        + note_shape.format(row=1, column=7)
        + note_shape.format(row=2, column=2)
        + "</xml>"
    ).encode()

    # ---- Charts ----------------------------------------------------------
    chart_rows = [row_xml(1, [s(f"{column_letter(index + 1)}1", text, 1) for index, text in
                              enumerate(["Month", "Sales", "Margin %", "X", "Y", "Share"])])]
    for index, month in enumerate(MONTHS):
        number_row = index + 2
        cells = [
            s(f"A{number_row}", month),
            number(f"B{number_row}", SALES_BY_MONTH[index]),
            number(f"C{number_row}", MARGIN[index], style=4),
            number(f"D{number_row}", X_VALUES[index]),
            number(f"E{number_row}", Y_VALUES[index]),
        ]
        if index < len(SHARE):
            cells.append(number(f"F{number_row}", SHARE[index]))
        chart_rows.append(row_xml(number_row, cells))
    entries["xl/worksheets/sheet2.xml"] = worksheet(
        chart_rows,
        page_setup='<pageSetup paperSize="1" orientation="landscape"/>',
        after_setup='<drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet2.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing1.xml")
    )
    frame = lambda identifier, name, relationship: base.chart_frame(identifier, name, relationship)  # noqa: E731
    anchor = lambda start, end, content: (  # noqa: E731
        '<xdr:twoCellAnchor editAs="oneCell">' + marker("from", *start) + marker("to", *end)
        + content + "<xdr:clientData/></xdr:twoCellAnchor>"
    )
    entries["xl/drawings/drawing1.xml"] = drawing(
        [
            anchor((7, 0), (15, 15), frame(2, "Scatter", "rId1")),
            anchor((7, 16), (15, 32), frame(3, "Sales and margin", "rId2")),
            anchor((0, 10), (7, 25), frame(4, "Labelled bars", "rId3")),
            anchor((0, 26), (7, 42), frame(5, "Share", "rId4")),
        ]
    )
    entries["xl/drawings/_rels/drawing1.xml.rels"] = relationships(
        *[(f"rId{index}", f"{R}/chart", f"../charts/chart{index}.xml") for index in range(1, 5)]
    )
    months = reference("cat", "Charts!$A$2:$A$9", MONTHS, False)
    entries["xl/charts/chart1.xml"] = chart(
        "Scatter",
        '<c:scatterChart><c:scatterStyle val="smoothMarker"/><c:varyColors val="0"/>'
        + series(0, "Y", reference("xVal", "Charts!$D$2:$D$9", X_VALUES, True)
                 + reference("yVal", "Charts!$E$2:$E$9", Y_VALUES, True) + '<c:smooth val="1"/>',
                 '<c:marker><c:symbol val="circle"/><c:size val="5"/></c:marker>')
        + '<c:axId val="1"/><c:axId val="2"/></c:scatterChart>'
        + axis("valAx", 1, 2, "b", title="X", extra='<c:crossBetween val="midCat"/>')
        + axis("valAx", 2, 1, "l", title="Y", gridlines=True, extra='<c:crossBetween val="midCat"/>'),
    )
    entries["xl/charts/chart2.xml"] = chart(
        "Sales and margin",
        '<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/><c:varyColors val="0"/>'
        + series(0, "Sales", months + reference("val", "Charts!$B$2:$B$9", SALES_BY_MONTH, True),
                 f"<c:spPr>{solid('4472C4')}</c:spPr>")
        + '<c:gapWidth val="150"/><c:axId val="10"/><c:axId val="100"/></c:barChart>'
        '<c:lineChart><c:grouping val="standard"/><c:varyColors val="0"/>'
        + series(1, "Margin %", months + reference("val", "Charts!$C$2:$C$9", MARGIN, True)
                 + '<c:smooth val="0"/>',
                 f'<c:spPr><a:ln w="22225">{solid("ED7D31")}</a:ln></c:spPr>'
                 '<c:marker><c:symbol val="none"/></c:marker>')
        + '<c:marker val="1"/><c:axId val="10"/><c:axId val="200"/></c:lineChart>'
        + axis("catAx", 10, 100, "b")
        + axis("valAx", 100, 10, "l", title="Sales", gridlines=True,
               extra='<c:crossBetween val="between"/>')
        + axis("valAx", 200, 10, "r", title="Margin",
               extra='<c:crosses val="max"/><c:crossBetween val="between"/>').replace(
                   '<c:axPos val="r"/>', '<c:axPos val="r"/><c:numFmt formatCode="0%" sourceLinked="0"/>'),
    )
    entries["xl/charts/chart3.xml"] = chart(
        "Labelled bars",
        '<c:barChart><c:barDir val="bar"/><c:grouping val="clustered"/><c:varyColors val="0"/>'
        + series(0, "Sales", reference("cat", "Charts!$A$2:$A$6", MONTHS[:5], False)
                 + reference("val", "Charts!$B$2:$B$6", SALES_BY_MONTH[:5], True),
                 f"<c:spPr>{solid('4472C4')}</c:spPr>")
        + '<c:dLbls><c:showLegendKey val="0"/><c:showVal val="1"/><c:showCatName val="0"/>'
        '<c:showSerName val="0"/><c:showPercent val="0"/></c:dLbls>'
        '<c:gapWidth val="150"/><c:axId val="30"/><c:axId val="300"/></c:barChart>'
        + axis("catAx", 30, 300, "l")
        + axis("valAx", 300, 30, "b", gridlines=True),
        legend=False,
    )
    entries["xl/charts/chart4.xml"] = chart(
        "Share",
        '<c:pieChart><c:varyColors val="1"/>'
        + series(0, "Share", reference("cat", "Charts!$A$2:$A$6", MONTHS[:5], False)
                 + reference("val", "Charts!$F$2:$F$6", SHARE, True))
        + '<c:dLbls><c:showLegendKey val="0"/><c:showVal val="0"/><c:showCatName val="0"/>'
        '<c:showSerName val="0"/><c:showPercent val="1"/></c:dLbls>'
        '<c:firstSliceAng val="0"/></c:pieChart>',
    )

    # ---- Drawings --------------------------------------------------------
    drawing_rows = [
        row_xml(1, [s("A1", "Picture over a merged range B3:D8", 1), s("F1", "Grouped shapes and picture", 1)]),
        row_xml(3, [s("B3", "merged", 5), *[f'<c r="{letter}3" s="5"/>' for letter in "CD"]]),
        *[row_xml(number_row, [f'<c r="{letter}{number_row}" s="5"/>' for letter in "BCD"])
          for number_row in range(4, 9)],
    ]
    entries["xl/worksheets/sheet3.xml"] = worksheet(
        drawing_rows,
        merges='<mergeCells count="1"><mergeCell ref="B3:D8"/></mergeCells>',
        page_setup='<pageSetup paperSize="1" orientation="portrait"/>',
        after_setup='<drawing r:id="rId1"/>',
    )
    entries["xl/worksheets/_rels/sheet3.xml.rels"] = relationships(
        ("rId1", f"{R}/drawing", "../drawings/drawing2.xml")
    )
    group = (
        '<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="10" name="Group 1"/><xdr:cNvGrpSpPr/>'
        '</xdr:nvGrpSpPr><xdr:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1" cy="1"/>'
        f'<a:chOff x="0" y="0"/><a:chExt cx="{emu(480)}" cy="{emu(320)}"/></a:xfrm></xdr:grpSpPr>'
        + shape(11, "Box", 0, 0, 480, 60, preset="roundRect", fill=solid("FCE4D6"),
                line=f'<a:ln w="12700">{solid("1F4E79")}</a:ln>', text="Grouped header")
        + picture(12, "Grouped picture", "rId1", 0, 80, 220, 240)
        + shape(13, "Ellipse", 260, 80, 220, 240, preset="ellipse", fill=solid("E2EFDA"),
                line=f'<a:ln w="12700">{solid("1F4E79")}</a:ln>', text="Ellipse")
        + "</xdr:grpSp>"
    )
    entries["xl/drawings/drawing2.xml"] = drawing(
        [
            '<xdr:twoCellAnchor editAs="twoCell">' + marker("from", 1, 2, 4, 4) + marker("to", 4, 8)
            + picture(2, "Merged picture", "rId1", 0, 0, 0, 0)
            + "<xdr:clientData/></xdr:twoCellAnchor>",
            '<xdr:twoCellAnchor editAs="oneCell">' + marker("from", 5, 2) + marker("to", 9, 13)
            + group + "<xdr:clientData/></xdr:twoCellAnchor>",
        ]
    )
    entries["xl/drawings/_rels/drawing2.xml.rels"] = relationships(
        ("rId1", f"{R}/image", "../media/image1.png")
    )
    entries["xl/media/image1.png"] = base.png_bytes(
        96, 60,
        lambda x, y: (20, 130, 120) if not (8 <= x < 88 and 8 <= y < 52)
        else ((255, 200, 0) if (x - 48) ** 2 / 400 + (y - 30) ** 2 / 196 <= 1 else
              ((255, 255, 255) if not (12 <= x < 84 and 12 <= y < 48) else (20, 130, 120))),
    )

    # ---- Workbook --------------------------------------------------------
    sheets = ["Outline", "Charts", "Drawings"]
    entries["xl/workbook.xml"] = (
        XML_HEAD
        + f'<workbook xmlns="{MAIN}" xmlns:r="{R}"><sheets>'
        + "".join(f'<sheet name="{name}" sheetId="{index}" r:id="rId{index}"/>'
                  for index, name in enumerate(sheets, 1))
        + '</sheets><definedNames><definedName name="_xlnm.Print_Area" localSheetId="0">'
        "Outline!$A$1:$H$25</definedName><definedName name=\"_xlnm.Print_Titles\" localSheetId=\"0\">"
        "Outline!$1:$1</definedName></definedNames></workbook>"
    ).encode()
    entries["xl/_rels/workbook.xml.rels"] = relationships(
        *[(f"rId{index}", f"{R}/worksheet", f"worksheets/sheet{index}.xml") for index in range(1, 4)],
        ("rId4", f"{R}/styles", "styles.xml"),
        ("rId5", f"{R}/sharedStrings", "sharedStrings.xml"),
    )
    thin = '<left style="thin"><color rgb="FF808080"/></left><right style="thin"><color rgb="FF808080"/></right><top style="thin"><color rgb="FF808080"/></top><bottom style="thin"><color rgb="FF808080"/></bottom><diagonal/>'
    entries["xl/styles.xml"] = (
        XML_HEAD
        + f'<styleSheet xmlns="{MAIN}"><numFmts count="0"/><fonts count="2"><font><sz val="11"/>'
        '<name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts>'
        '<fills count="3"><fill><patternFill patternType="none"/></fill>'
        '<fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid">'
        '<fgColor rgb="FFDDEBF7"/><bgColor indexed="64"/></patternFill></fill></fills>'
        f'<borders count="2"><border><left/><right/><top/><bottom/><diagonal/></border><border>{thin}</border></borders>'
        '<cellXfs count="6"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>'
        '<xf numFmtId="0" fontId="1" fillId="2" borderId="1" applyFont="1" applyFill="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1"/>'
        '<xf numFmtId="0" fontId="1" fillId="0" borderId="1" applyFont="1" applyBorder="1"/>'
        '<xf numFmtId="9" fontId="0" fillId="0" borderId="0" applyNumberFormat="1"/>'
        '<xf numFmtId="0" fontId="0" fillId="0" borderId="1" applyBorder="1" applyAlignment="1">'
        '<alignment horizontal="center" vertical="center"/></xf></cellXfs></styleSheet>'
    ).encode()
    entries["xl/sharedStrings.xml"] = strings.xml()

    overrides = {
        "/xl/workbook.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
        "/xl/styles.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml",
        "/xl/sharedStrings.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml",
        "/xl/comments1.xml": "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
    }
    for index in range(1, 4):
        overrides[f"/xl/worksheets/sheet{index}.xml"] = (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
        )
    for index in range(1, 3):
        overrides[f"/xl/drawings/drawing{index}.xml"] = "application/vnd.openxmlformats-officedocument.drawing+xml"
    for index in range(1, 5):
        overrides[f"/xl/charts/chart{index}.xml"] = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml"
    defaults = {
        "rels": "application/vnd.openxmlformats-package.relationships+xml",
        "xml": "application/xml",
        "png": "image/png",
        "vml": "application/vnd.openxmlformats-officedocument.vmlDrawing",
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
            "generator": "scripts/generate-xlsx-business-fixture.py",
            "description": "Synthetic three-sheet report workbook: grouped and hidden rows and "
            "columns, a print area with print titles and a manual break, comments printed at the "
            "end, scatter, combination, labelled bar and pie charts, a picture over merged cells "
            "and a group of shapes and a picture. Every byte is generated by the script.",
            "license": "MIT OR Apache-2.0",
            "sha256": {
                "tests/fixtures/xlsx_business.xlsx": hashlib.sha256(OUTPUT.read_bytes()).hexdigest()
            },
        }
        MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n")
    print(args.output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
