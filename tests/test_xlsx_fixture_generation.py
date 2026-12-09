import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location(
    'xlsx_fixture_generator', ROOT / 'scripts/generate-xlsx-workbook-fixture.py'
)
generator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(generator)
business_spec = importlib.util.spec_from_file_location(
    'xlsx_business_fixture_generator', ROOT / 'scripts/generate-xlsx-business-fixture.py'
)
business = importlib.util.module_from_spec(business_spec)
business_spec.loader.exec_module(business)
realistic_spec = importlib.util.spec_from_file_location(
    'xlsx_realistic_fixture_generator', ROOT / 'scripts/generate-xlsx-realistic-fixture.py'
)
realistic = importlib.util.module_from_spec(realistic_spec)
realistic_spec.loader.exec_module(realistic)


class XlsxFixtureGenerationTests(unittest.TestCase):
    def test_workbook_fixture_is_reproduced_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'book.xlsx'
            generator.write(output)
            fixture = (ROOT / 'tests/fixtures/xlsx_workbook_fidelity.xlsx').read_bytes()
            self.assertEqual(output.read_bytes(), fixture)
        manifest = json.loads((ROOT / 'tests/fixtures/xlsx_workbook.provenance.json').read_text())
        self.assertEqual(
            manifest['sha256']['tests/fixtures/xlsx_workbook_fidelity.xlsx'],
            hashlib.sha256(fixture).hexdigest(),
        )

    def test_generated_pictures_carry_their_real_signatures(self):
        package = generator.build()
        self.assertTrue(package['xl/media/image1.png'].startswith(b'\x89PNG\r\n\x1a\n'))
        self.assertTrue(package['xl/media/image2.jpeg'].startswith(b'\xff\xd8'))
        self.assertTrue(package['xl/media/image2.jpeg'].endswith(b'\xff\xd9'))
        self.assertTrue(package['xl/media/image3.gif'].startswith(b'GIF89a'))
        self.assertEqual(package['xl/media/image4.emf'][40:44], b' EMF')
        self.assertTrue(package['xl/media/image5.wmf'].startswith(b'\xd7\xcd\xc6\x9a'))


class XlsxBusinessFixtureGenerationTests(unittest.TestCase):
    def test_business_fixture_is_reproduced_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'book.xlsx'
            business.write(output)
            fixture = (ROOT / 'tests/fixtures/xlsx_business.xlsx').read_bytes()
            self.assertEqual(output.read_bytes(), fixture)
        manifest = json.loads((ROOT / 'tests/fixtures/xlsx_business.provenance.json').read_text())
        self.assertEqual(
            manifest['sha256']['tests/fixtures/xlsx_business.xlsx'],
            hashlib.sha256(fixture).hexdigest(),
        )

    def test_business_fixture_hides_two_regions_and_prints_comments_at_the_end(self):
        package = business.build()
        sheet = package['xl/worksheets/sheet1.xml'].decode()
        self.assertEqual(sheet.count('outlineLevel="1" hidden="1"'), 12)
        self.assertIn('cellComments="atEnd"', sheet)
        self.assertIn('<brk id="12"', sheet)
        self.assertIn('<c:crosses val="max"/>', package['xl/charts/chart2.xml'].decode())


class XlsxRealisticFixtureGenerationTests(unittest.TestCase):
    def test_realistic_fixture_is_reproduced_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'book.xlsx'
            realistic.write(output)
            fixture = (ROOT / 'tests/fixtures/xlsx_realistic.xlsx').read_bytes()
            self.assertEqual(output.read_bytes(), fixture)
        manifest = json.loads((ROOT / 'tests/fixtures/xlsx_realistic.provenance.json').read_text())
        self.assertEqual(
            manifest['sha256']['tests/fixtures/xlsx_realistic.xlsx'],
            hashlib.sha256(fixture).hexdigest(),
        )

    def test_realistic_fixture_hides_two_sheets_and_uses_2007_data_bars(self):
        package = realistic.build()
        workbook = package['xl/workbook.xml'].decode()
        self.assertIn('name="Lookup" sheetId="2" state="hidden"', workbook)
        self.assertIn('name="Archive" sheetId="4" state="veryHidden"', workbook)
        dashboard = package['xl/worksheets/sheet3.xml'].decode()
        self.assertEqual(dashboard.count('type="dataBar"'), 2)
        self.assertNotIn('x14:', dashboard)
        self.assertIn('inlineStr', package['xl/worksheets/sheet6.xml'].decode())


if __name__ == '__main__':
    unittest.main()
