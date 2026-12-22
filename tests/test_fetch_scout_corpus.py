"""scripts/fetch-scout-corpus.py, with a stand-in docsvg and no network."""

import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
import urllib.error

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "fetch_scout_corpus", ROOT / "scripts/fetch-scout-corpus.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class Opener:
    """Answers with the bytes of a table instead of the network."""

    def __init__(self, pages):
        self.pages = pages
        self.asked = []

    def open(self, request, timeout):
        self.asked.append(request.full_url)
        if request.full_url not in self.pages:
            raise urllib.error.URLError("not found")
        return io.BytesIO(self.pages[request.full_url])


class FetchScoutCorpus(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.cache = self.root / "cache"

    def entry(self, name, content, url=None):
        digest = hashlib.sha256(content).hexdigest()
        return {"id": name, "url": url or f"https://example.org/{name}", "sha256": digest,
                "format": "csv", "file": f"{digest}.csv", "cached": False}

    def run_main(self, files, opener, *more, code=1):
        stand_in = self.root / "docsvg"
        listing = json.dumps({"files": files, "missing": len(files)})
        stand_in.write_text(
            f"#!{sys.executable}\nimport sys\nprint({listing!r})\nsys.exit({code})\n")
        stand_in.chmod(0o755)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            status = MODULE.main(
                ["corpus.json", "--cache", str(self.cache), "--docsvg", str(stand_in), *more],
                opener)
        return status, out.getvalue()

    def test_only_the_listed_bytes_are_kept(self):
        good, other = self.entry("good", b"a,b\n"), self.entry("other", b"x\n")
        gone = self.entry("gone", b"y\n")
        opener = Opener({good["url"]: b"a,b\n", other["url"]: b"changed\n"})
        status, out = self.run_main([good, other, gone], opener)
        self.assertEqual(status, 1)
        self.assertEqual([p.name for p in self.cache.iterdir()], [good["file"]])
        self.assertIn("fetched good", out)
        self.assertIn("failed other", out)
        self.assertIn("failed gone", out)

    def test_limits_and_what_is_cached(self):
        first, second = self.entry("first", b"1\n" * 10), self.entry("second", b"2\n")
        done = {**self.entry("done", b"3\n"), "cached": True}
        opener = Opener({first["url"]: b"1\n" * 10, second["url"]: b"2\n"})
        status, _ = self.run_main([done, first, second], opener, "--max-files", "1")
        self.assertEqual(status, 1)
        self.assertEqual(opener.asked, [first["url"]])
        problem = MODULE.fetch(first, self.cache, 5, opener)
        self.assertIn("larger than", problem)

    def test_a_refused_corpus_fetches_nothing(self):
        opener = Opener({})
        with self.assertRaises(SystemExit):
            self.run_main([self.entry("one", b"1")], opener, code=3)
        self.assertEqual(opener.asked, [])

    def test_a_redirect_stays_on_https(self):
        with self.assertRaises(urllib.error.URLError):
            MODULE.HttpsOnly().redirect_request(
                None, None, 302, "", {}, "http://example.org/x")


if __name__ == "__main__":
    unittest.main()
