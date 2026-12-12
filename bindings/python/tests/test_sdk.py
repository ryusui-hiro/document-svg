"""Capabilities, in-memory conversion, SVG checks and prompt pages, checked against the
shared contract in tests/fixtures/sdk-capabilities. Runs under pytest and under
``python -m unittest``."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
from pathlib import Path

import document_svg
from document_svg import (
    capabilities,
    check_svg,
    convert_bytes,
    error_code,
    normalize_keys,
    preview,
    prompt,
    render_svg,
    svg_similarity,
)

REPOSITORY = Path(__file__).resolve().parents[3]
CONTRACT = json.loads((REPOSITORY / "tests/fixtures/sdk-capabilities/contract.json").read_text("utf-8"))
SAMPLE_PDF = REPOSITORY / "tests/fixtures/sample_browser.pdf"

LABEL = (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40" width="100" height="40">'
    '<rect id="box" x="2" y="2" width="40" height="20" fill="#eee"/>'
    '<text id="label" x="4" y="16" font-size="10">A label that is too long</text></svg>'
)


class CapabilitiesTest(unittest.TestCase):
    def test_follows_the_shared_contract_with_snake_case_keys(self) -> None:
        table = capabilities()
        self.assertEqual(table["schema"], CONTRACT["capabilities"]["schema"])
        self.assertEqual(table["schema_version"], CONTRACT["capabilities"]["schema_version"])
        self.assertEqual(table["runtime"], "python")
        self.assertEqual(table["package"], {"name": "document-svg", "version": document_svg.__version__})
        self.assertEqual(table["core"]["version"], document_svg.__version__)
        self.assertEqual([operation["id"] for operation in table["operations"]], CONTRACT["operations"])
        self.assertEqual(
            [code["code"] for code in table["error_codes"]],
            [code["code"] for code in CONTRACT["error_codes"]],
        )
        for operation in table["operations"]:
            self.assertIn(operation["status"], CONTRACT["support_levels"])
            if operation["status"] == "unsupported":
                self.assertTrue(operation["reason"], operation["id"])
            else:
                name = operation["entry_point"].split("(")[0]
                self.assertTrue(callable(getattr(document_svg, name)), operation["id"])
        bytes_formats = [f for f in table["input_formats"] if f["routes"]["bytes"] == "supported"]
        self.assertEqual(
            [(f["id"], f["extensions"]) for f in bytes_formats],
            [(f["source_format"], f["extensions"]) for f in CONTRACT["bytes_formats"]],
        )
        for entry in table["input_formats"]:
            self.assertNotEqual(entry["text_positions"], "supported", entry["id"])

    def test_matches_the_command_line_table(self) -> None:
        # The CLI table for the python runtime is the same JSON with the same keys.
        self.assertEqual(normalize_keys(normalize_keys(capabilities(), "camel"), "snake"), capabilities())


class ErrorCodeTest(unittest.TestCase):
    def test_codes_come_from_the_message_prefix(self) -> None:
        for code in CONTRACT["error_codes"]:
            if code["message_prefix"]:
                self.assertEqual(error_code(code["message_prefix"] + "detail"), code["code"])
        self.assertEqual(error_code("anything else"), "internal")

    def test_exceptions_keep_their_types_and_carry_the_code(self) -> None:
        with self.assertRaises(ValueError) as caught:
            convert_bytes("drawing.dxf", b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n")
        self.assertEqual(caught.exception.code, "unsupported_input")
        self.assertEqual(error_code(caught.exception), "unsupported_input")
        with self.assertRaises(OSError) as missing:
            prompt(REPOSITORY / "tests/fixtures/does-not-exist.svg")
        self.assertEqual(error_code(missing.exception), "io")
        with self.assertRaises(ValueError) as bad_mode:
            prompt(REPOSITORY / "tests/fixtures/does-not-exist.svg", mode="nope")  # type: ignore[arg-type]
        self.assertEqual(error_code(bad_mode.exception), "invalid_argument")
        with self.assertRaises(TypeError) as bad_type:
            convert_bytes("x.pdf", "not bytes")  # type: ignore[arg-type]
        self.assertEqual(error_code(bad_type.exception), "invalid_argument")


class NormalizeKeysTest(unittest.TestCase):
    def test_round_trips_the_contract_examples(self) -> None:
        for snake, camel in CONTRACT["naming"]["examples"].items():
            self.assertEqual(normalize_keys({snake: [{snake: "a_b"}]}, "camel"), {camel: [{camel: "a_b"}]})
            self.assertEqual(normalize_keys({camel: 1}, "snake"), {snake: 1})
        with self.assertRaises(ValueError):
            normalize_keys({}, "kebab")  # type: ignore[arg-type]


class ConvertBytesTest(unittest.TestCase):
    def test_converts_a_pdf_from_memory_with_opt_in_text_geometry(self) -> None:
        data = SAMPLE_PDF.read_bytes()
        plain = convert_bytes("sample_browser.pdf", data)
        self.assertEqual(plain["source_format"], "pdf")
        self.assertEqual(plain["page_count"], 1)
        self.assertNotIn("text_spans", plain["pages"][0])
        self.assertFalse(plain["partial"])
        self.assertEqual(plain["provenance"]["runtime"], "python")
        self.assertRegex(plain["provenance"]["source_sha256"], r"^[0-9a-f]{64}$")
        self.assertNotIn("text_span_origin", plain["provenance"])

        report = convert_bytes("sample_browser.pdf", bytearray(data), text_spans=True)
        page = report["pages"][0]
        self.assertEqual(page["view_box"], [0, 0, 612, 792])
        self.assertIn("Browser PDF preview", " ".join(span["text"] for span in page["text_spans"]))
        for span in page["text_spans"]:
            self.assertEqual(len(span["transform"]), 6)
            self.assertGreater(span["width"], 0)
        self.assertEqual(report["provenance"]["text_span_origin"], "converter")

        limited = convert_bytes("sample_browser.pdf", data, text_spans=True, max_total_text_bytes=3)
        self.assertEqual(limited["pages"][0]["text_spans"], [])
        self.assertTrue(limited["pages"][0]["text_spans_truncated"])
        self.assertTrue(limited["partial"])
        self.assertEqual(limited["pages"][0]["svg"], page["svg"])

    def test_enforces_limits(self) -> None:
        with self.assertRaises(ValueError) as caught:
            convert_bytes("x.pdf", bytes(10), max_input_bytes=4)
        self.assertEqual(caught.exception.code, "limit_exceeded")
        with self.assertRaises(ValueError) as page_limit:
            convert_bytes("sample_browser.pdf", SAMPLE_PDF.read_bytes(), max_page_svg_bytes=10)
        self.assertEqual(error_code(page_limit.exception), "limit_exceeded")

    def test_runs_from_several_threads(self) -> None:
        # The conversion runs outside the GIL; this checks that concurrent calls work,
        # not that they overlap.
        data = SAMPLE_PDF.read_bytes()
        results: list[int] = []
        threads = [
            threading.Thread(target=lambda: results.append(convert_bytes("a.pdf", data)["page_count"]))
            for _ in range(2)
        ]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(results, [1, 1])


class PreviewTextSpansTest(unittest.TestCase):
    def test_preview_returns_opt_in_text_spans_estimated_from_the_svg(self) -> None:
        report = preview(SAMPLE_PDF, text_spans=True)
        page = report["pages"][0]
        self.assertTrue(page["text_spans"])
        self.assertFalse(page["text_spans_truncated"])
        self.assertFalse(report["partial"])
        self.assertEqual(report["provenance"]["text_span_origin"], "svg-estimate")
        plain = preview(SAMPLE_PDF)
        self.assertNotIn("text_spans", plain["pages"][0])
        self.assertNotIn("provenance", plain)
        limited = preview(SAMPLE_PDF, text_spans=True, max_total_text_bytes=3)
        self.assertEqual(limited["pages"][0]["text_spans"], [])
        self.assertTrue(limited["partial"])


class ReviewTest(unittest.TestCase):
    def test_check_svg_reports_findings_and_edits(self) -> None:
        result = check_svg(LABEL)
        self.assertFalse(result["ok"])
        self.assertTrue(any(issue["kind"] == "text-overflow" for issue in result["report"]["issues"]))
        self.assertGreaterEqual(len(result["limitations"]), 2)
        self.assertNotIn("edits", result)

        edited = LABEL.replace('fill="#eee"', 'fill="#f00"')
        compared = check_svg(edited.encode(), before=LABEL, allow=["label"], protect=True)
        self.assertEqual(compared["unexpected_edits"], ["box"])
        self.assertEqual(compared["protected"]["status"], "changed")
        with self.assertRaises(ValueError):
            check_svg(LABEL, before=LABEL, protect=True, approve=[(0, 0, 0, 1)])

    def test_render_and_similarity(self) -> None:
        rendered = render_svg(LABEL)
        self.assertEqual(rendered["png"][:4], b"\x89PNG")
        self.assertGreater(rendered["width"], 0)
        self.assertNotIn("frame", rendered)
        score = svg_similarity(LABEL, rendered["png"], difference_image=True)
        self.assertGreater(score["pixels"], 0.99)
        self.assertEqual(score["drawing_png"][:4], b"\x89PNG")
        self.assertEqual(score["difference_png"][:4], b"\x89PNG")
        with tempfile.TemporaryDirectory() as folder:
            reference = Path(folder) / "reference.png"
            reference.write_bytes(rendered["png"])
            from_path = svg_similarity(LABEL, reference)
            self.assertNotIn("difference_png", from_path)
        with self.assertRaises(ValueError) as caught:
            render_svg("<svg")
        self.assertEqual(caught.exception.code, "invalid_input")

    def test_prompt_returns_the_page_bundle_and_its_text(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "label.svg"
            source.write_text(LABEL, "utf-8")
            result = prompt(source, mode="text", format="xml")
            self.assertEqual(result["page_count"], 1)
            self.assertFalse(result["partial"])
            self.assertEqual(result["pages"][0]["text"][0]["text"], "A label that is too long")
            self.assertIn("A label that is too long", result["text"])
            outline = prompt(source, mode="outline", pages=[1])
            self.assertTrue(any(item["id"] == "box" for item in outline["pages"][0]["outline"]))
            self.assertNotIn("text", outline)
            with self.assertRaises(ValueError) as caught:
                prompt(source, pages="3")
            self.assertEqual(caught.exception.code, "invalid_input")


if __name__ == "__main__":
    unittest.main()
