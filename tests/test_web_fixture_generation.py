import hashlib
import importlib.util
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    'web_fixture_generator', ROOT / 'scripts/generate-web-fixtures.py'
)
generator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(generator)


class WebFixtureTests(unittest.TestCase):
    def test_fixtures_are_deterministic_and_match_their_manifest(self):
        first = generator.outputs()
        self.assertEqual(first, generator.outputs())
        manifest = json.loads((ROOT / 'tests/fixtures/web/provenance.json').read_text())
        self.assertEqual(len(first), len(manifest['sha256']))
        for path, data in first.items():
            relative = path.relative_to(ROOT).as_posix() if path.is_absolute() else path.as_posix()
            self.assertEqual((ROOT / relative).read_bytes(), data, relative)
            self.assertEqual(hashlib.sha256(data).hexdigest(), manifest['sha256'][relative])
        self.assertEqual(
            (ROOT / 'tests/fixtures/web/provenance.json').read_text(), generator.manifest(first)
        )


if __name__ == '__main__':
    unittest.main()
