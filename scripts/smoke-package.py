"""Check an installed document-svg package: convert one small file of each kind.

    python scripts/smoke-package.py SAMPLES

SAMPLES is samples/source. It needs nothing else from this repository, so a
container without the checkout can run it.
"""
from importlib.metadata import version
from pathlib import Path
import platform
import sys

from document_svg import preview

samples = Path(sys.argv[1])
names = ['sample.pdf', 'sample.docx', 'sample.xlsx', 'sample.pptx', 'sample.drawio', 'sample.dxf']
pages = 0
for name in names:
    report = preview(samples / name)
    assert report['pages'] and len(report['pages']) == report['page_count'], name
    assert all('<svg' in page['svg'] for page in report['pages']), name
    pages += report['page_count']
try:
    preview(samples / 'no-such-file.pdf')
except (OSError, ValueError, RuntimeError):
    pass
else:
    raise AssertionError('a missing file was converted')
print(f'document-svg {version("document-svg")}: {len(names)} files, {pages} pages on Python '
      f'{platform.python_version()} {platform.system()} {platform.machine()} {" ".join(platform.libc_ver())}')
