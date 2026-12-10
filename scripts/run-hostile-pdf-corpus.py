#!/usr/bin/env python3
"""Run docsvg on every PDF from generate-hostile-pdf-corpus.py.

    python3 scripts/run-hostile-pdf-corpus.py CORPUS DOCSVG [NAME-FRAGMENT ...]

Prints one line per file: outcome (ok, error, PANIC, SIGNAL, TIMEOUT or
MEMORY), seconds, peak resident memory and the warnings or error. A file is
killed after 60 seconds or 2500 MB. Output pages are written to a temporary
directory and deleted straight away.
"""
import json
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

corpus, binary = Path(sys.argv[1]), sys.argv[2]
only = sys.argv[3:]
TIMEOUT, RSS_CAP_MB = 60, 2500
out = Path(tempfile.mkdtemp(prefix="docsvg-hostile-"))

def run(pdf):
    name = pdf.stem
    target = out / name
    shutil.rmtree(target, ignore_errors=True)
    start = time.time()
    p = subprocess.Popen([binary, str(pdf), "--output", str(target), "--json"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    peak = 0; killed = None
    chunks = {"out": b"", "err": b""}
    def reader(stream, key):
        chunks[key] = stream.read()
    threads = [threading.Thread(target=reader, args=(p.stdout, "out")), threading.Thread(target=reader, args=(p.stderr, "err"))]
    for t in threads: t.start()
    while p.poll() is None:
        try:
            rss = int(subprocess.run(["ps", "-o", "rss=", "-p", str(p.pid)], capture_output=True, text=True).stdout.strip() or 0) // 1024
            peak = max(peak, rss)
        except ValueError:
            pass
        if peak > RSS_CAP_MB:
            killed = f"MEMORY>{RSS_CAP_MB}MB"; p.kill(); break
        if time.time() - start > TIMEOUT:
            killed = f"TIMEOUT>{TIMEOUT}s"; p.kill(); break
        time.sleep(0.1)
    p.wait()
    for t in threads: t.join()
    elapsed = time.time() - start
    err = chunks["err"].decode("utf-8", "replace")
    code = p.returncode
    if killed:
        status, detail = killed, ""
    elif "panicked" in err:
        status, detail = "PANIC", " ".join(l for l in err.splitlines() if "panicked" in l or l.startswith("  "))[:300]
    elif code < 0 or code > 128:
        status, detail = f"SIGNAL{code}", err[-300:]
    elif code:
        status = "error"
        lines = [l.strip() for l in err.splitlines() if l.strip() and l.strip() != "Caused by:"]
        detail = (lines[-1] if lines else "")[:200]
    else:
        status = "ok"
        try:
            report = json.loads(chunks["out"])
            pages = report.get("pages", [])
            warns = sorted({w for pg in pages for w in pg.get("warnings", [])} | set(report.get("warnings", [])))
            detail = f"{len(pages)}p; " + " | ".join(w[:120] for w in warns[:4])
        except Exception as e:
            detail = f"bad json {e}"
    shutil.rmtree(target, ignore_errors=True)
    return f"{name:40} {status:16} {elapsed:6.1f}s {peak:6d}MB  {detail}"

pdfs = [p for p in sorted(corpus.glob("*.pdf")) if not only or any(o in p.stem for o in only)]
with ThreadPoolExecutor(4) as pool:
    for line in pool.map(run, pdfs):
        print(line, flush=True)
shutil.rmtree(out, ignore_errors=True)
