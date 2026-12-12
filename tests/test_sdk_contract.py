"""The SDK contract (tests/fixtures/sdk-capabilities/contract.json), the capabilities
JSON Schema and the type declarations of each binding say the same thing.

Needs no build and no third-party package; runs under pytest or ``python -m unittest``.
The runtime tables themselves are checked by tests/sdk_capabilities.rs and the
binding tests.
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CONTRACT = json.loads((ROOT / "tests/fixtures/sdk-capabilities/contract.json").read_text("utf-8"))
SCHEMA = json.loads((ROOT / "schemas/sdk-capabilities.schema.json").read_text("utf-8"))


def quoted(text: str) -> list[str]:
    return re.findall(r"['\"]([^'\"]+)['\"]", text)


class ContractTest(unittest.TestCase):
    def test_schema_enumerations_match_the_contract(self) -> None:
        definitions = SCHEMA["$defs"]
        self.assertEqual(definitions["runtime"]["enum"], CONTRACT["runtimes"])
        self.assertEqual(definitions["support"]["enum"], CONTRACT["support_levels"])
        self.assertEqual(definitions["operation"]["properties"]["id"]["enum"], CONTRACT["operations"])
        self.assertEqual(
            definitions["error_code"]["properties"]["code"]["enum"],
            [code["code"] for code in CONTRACT["error_codes"]],
        )
        self.assertEqual(SCHEMA["properties"]["schema"]["const"], CONTRACT["capabilities"]["schema"])
        self.assertTrue(
            re.fullmatch(SCHEMA["properties"]["schema_version"]["pattern"], CONTRACT["capabilities"]["schema_version"])
        )
        self.assertEqual(CONTRACT["capabilities"]["json_schema"], "schemas/sdk-capabilities.schema.json")

    def test_schema_requires_every_property_it_declares(self) -> None:
        def walk(node: object) -> None:
            if isinstance(node, dict):
                if node.get("type") == "object" and "properties" in node:
                    self.assertEqual(sorted(node["required"]), sorted(node["properties"]), node.get("title"))
                    self.assertFalse(node.get("additionalProperties", True))
                for value in node.values():
                    walk(value)
            elif isinstance(node, list):
                for value in node:
                    walk(value)

        walk(SCHEMA)

    def test_naming_examples_are_camel_case_of_their_keys(self) -> None:
        for snake, camel in CONTRACT["naming"]["examples"].items():
            head, *rest = snake.split("_")
            self.assertEqual(head + "".join(part.capitalize() for part in rest), camel)

    def test_browser_types_follow_the_contract(self) -> None:
        types = (ROOT / "bindings/wasm/web/index.d.ts").read_text("utf-8")
        source = re.search(r"export type BrowserSourceFormat =([^\n]+)", types)
        self.assertEqual(quoted(source[1]), [f["source_format"] for f in CONTRACT["bytes_formats"]])
        codes = re.search(r"export type BrowserErrorCode =([\s\S]*?)\n\n", types)
        self.assertEqual(quoted(codes[1]), [code["code"] for code in CONTRACT["error_codes"]])
        support = re.search(r"export type CapabilitySupport =([^\n]+)", types)
        self.assertEqual(quoted(support[1]), CONTRACT["support_levels"])
        runtime = re.search(r"export type CapabilityRuntime =([^\n]+)", types)
        self.assertEqual(quoted(runtime[1]), CONTRACT["runtimes"])
        prefix = CONTRACT["host_events"]["dom_event_prefix"]
        for name in CONTRACT["host_events"]["names"]:
            self.assertIn(f"'{prefix}{name}': CustomEvent<", types)

    def test_python_types_follow_the_contract(self) -> None:
        source = (ROOT / "bindings/python/python/document_svg/__init__.py").read_text("utf-8")
        codes = re.search(r"ErrorCode = Literal\[([\s\S]*?)\]", source)
        self.assertEqual(quoted(codes[1]), [code["code"] for code in CONTRACT["error_codes"]])
        formats = re.search(r"SourceFormat = Literal\[([^\]]+)\]", source)
        self.assertEqual(quoted(formats[1]), [f["source_format"] for f in CONTRACT["bytes_formats"]])
        levels = re.search(r"SupportLevel = Literal\[([^\]]+)\]", source)
        self.assertEqual(quoted(levels[1]), CONTRACT["support_levels"])

    def test_node_types_follow_the_contract(self) -> None:
        types = (ROOT / "bindings/node/index.d.ts").read_text("utf-8")
        self.assertIn("sourceFormat: 'pdf' | 'docx' | 'xlsx' | 'pptx' | 'flat-opc'", types)
        for name in ("capabilities", "convertBytes", "checkSvg", "renderSvg", "svgSimilarity", "prompt", "errorCode", "normalizeKeys"):
            self.assertRegex(types, rf"export declare function {name}\(", name)

    def test_browser_package_stays_private(self) -> None:
        package = json.loads((ROOT / "bindings/wasm/package.json").read_text("utf-8"))
        self.assertIs(package["private"], True)
        self.assertEqual(package["exports"]["."]["default"], "./web/index.js")
        entry = (ROOT / "bindings/wasm/web/index.js").read_text("utf-8")
        self.assertNotIn("require(", entry)
        self.assertNotIn(".node", entry)


if __name__ == "__main__":
    unittest.main()
