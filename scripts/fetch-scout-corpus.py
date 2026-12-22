#!/usr/bin/env python3
"""Fetch the public files a `docsvg scout` corpus lists into a cache folder.

Usage:
    python3 scripts/fetch-scout-corpus.py corpus.json --cache DIR
        [--docsvg PATH] [--max-files N] [--max-mib N] [--render REFERENCES]

Downloads run over https only, one after the other, and a file is kept only
when its SHA-256 is the one the corpus lists. docsvg checks the corpus first,
so a file without a known licence is not fetched. Nothing is written outside
the cache folder, and the references folder with --render.

--render draws office files with LibreOffice and poppler (`soffice` and
`pdftoppm`), when both are installed, for `docsvg scout run --references`.
Those programs open files from the internet: run it where that is all right.

Exit status 0 when every file is there, 1 when one is not.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request

OFFICE = {"docx", "xlsx", "pptx", "odt", "ods", "odp", "doc", "xls", "ppt", "rtf"}
PAGES = 10


class HttpsOnly(urllib.request.HTTPRedirectHandler):
    """Follows a redirect only to another https address."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.lower().startswith("https://"):
            raise urllib.error.URLError("redirected away from https")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def listed(docsvg, corpus, cache):
    """The files of the corpus as `docsvg scout list` checked them."""
    done = subprocess.run(
        [docsvg, "scout", "list", str(corpus), "--cache", str(cache), "--json"],
        capture_output=True, text=True, timeout=60, check=False,
    )
    if done.returncode not in (0, 1) or not done.stdout.strip():
        raise SystemExit(f"docsvg refused the corpus:\n{done.stdout}{done.stderr}")
    return json.loads(done.stdout)["files"]


def fetch(entry, cache, limit, opener):
    """Downloads one file; returns why it was not kept, or None."""
    digest = hashlib.sha256()
    size = 0
    handle, partial = tempfile.mkstemp(prefix=".partial-", dir=cache)
    try:
        with os.fdopen(handle, "wb") as out:
            request = urllib.request.Request(
                entry["url"], headers={"User-Agent": "docsvg-scout"})
            with opener.open(request, timeout=30) as answer:
                while chunk := answer.read(1 << 16):
                    size += len(chunk)
                    if size > limit:
                        return f"larger than {limit} bytes"
                    digest.update(chunk)
                    out.write(chunk)
        if digest.hexdigest() != entry["sha256"]:
            return f"its sha256 is {digest.hexdigest()}, not the one listed"
        os.replace(partial, cache / entry["file"])
        return None
    except (OSError, ValueError) as problem:
        return str(problem)
    finally:
        Path(partial).unlink(missing_ok=True)


def render(entry, cache, references):
    """Draws an office file as page-N.png; returns why not, or None."""
    target = references / entry["sha256"]
    if target.is_dir():
        return None
    with tempfile.TemporaryDirectory(prefix="docsvg-scout-") as folder:
        folder = Path(folder)
        try:
            subprocess.run(
                ["soffice", f"-env:UserInstallation={(folder / 'profile').as_uri()}",
                 "--headless", "--convert-to", "pdf", "--outdir", str(folder),
                 str((cache / entry["file"]).resolve())],
                capture_output=True, timeout=180, check=True)
            # soffice reports success for a file it could not load.
            if not (folder / f"{entry['sha256']}.pdf").is_file():
                return "soffice could not load it"
            subprocess.run(
                ["pdftoppm", "-png", "-r", "96", "-l", str(PAGES),
                 str(folder / f"{entry['sha256']}.pdf"), str(folder / "page")],
                capture_output=True, timeout=180, check=True)
        except (OSError, subprocess.SubprocessError) as problem:
            return str(problem)
        pages = sorted(folder.glob("page-*.png"))
        if not pages:
            return "no page was drawn"
        drawn = folder / "drawn"
        drawn.mkdir()
        for page in pages:
            # pdftoppm pads the number: page-01.png.
            number = int(page.stem.rpartition("-")[2])
            shutil.move(page, drawn / f"page-{number}.png")
        shutil.copytree(drawn, target)
    return None


def main(arguments=None, opener=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n", maxsplit=1)[0])
    parser.add_argument("corpus", type=Path)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--docsvg", default="docsvg")
    parser.add_argument("--max-files", type=int, default=100)
    parser.add_argument("--max-mib", type=int, default=64)
    parser.add_argument("--render", type=Path, metavar="REFERENCES")
    options = parser.parse_args(arguments)
    opener = opener or urllib.request.build_opener(HttpsOnly)
    options.cache.mkdir(parents=True, exist_ok=True)
    files = listed(options.docsvg, options.corpus, options.cache)
    left = 0
    fetched = 0
    for entry in files:
        if entry["cached"]:
            continue
        if fetched >= options.max_files:
            left += 1
            continue
        fetched += 1
        problem = fetch(entry, options.cache, options.max_mib << 20, opener)
        print(f"{'failed' if problem else 'fetched'} {entry['id']}"
              + (f": {problem}" if problem else ""))
        left += problem is not None
    if options.render:
        if not (shutil.which("soffice") and shutil.which("pdftoppm")):
            print("not rendered: soffice and pdftoppm are not both installed")
            left += 1
        else:
            for entry in files:
                if entry["format"] in OFFICE and (options.cache / entry["file"]).is_file():
                    problem = render(entry, options.cache, options.render)
                    print(f"{'not rendered' if problem else 'rendered'} {entry['id']}"
                          + (f": {problem}" if problem else ""))
                    left += problem is not None
    print(f"{len(files)} files, {left} left")
    return 1 if left else 0


if __name__ == "__main__":
    sys.exit(main())
