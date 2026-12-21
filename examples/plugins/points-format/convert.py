#!/usr/bin/env python3
"""Sample docsvg format plugin command.

docsvg runs it as `python3 convert.py <absolute input path>` and reads one
JSON object from standard output:

    {"protocol": 1, "pages": [{"svg": "<svg ...>...</svg>"}], "warnings": []}

The input is a text file with one `x y` pair per line, each from 0 to 200.
Every pair becomes a dot on one 200 x 200 page. Errors go to standard error
with a non-zero exit status; docsvg shows the start of that text.
"""

import json
import sys

MAX_INPUT_BYTES = 1024 * 1024
MAX_POINTS = 10_000


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: convert.py INPUT", file=sys.stderr)
        return 2
    with open(sys.argv[1], "rb") as source:
        data = source.read(MAX_INPUT_BYTES + 1)
    if len(data) > MAX_INPUT_BYTES:
        print("the .points file is larger than 1 MiB", file=sys.stderr)
        return 1
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        print("the .points file is not UTF-8 text", file=sys.stderr)
        return 1

    dots = []
    warnings = []
    for number, line in enumerate(text.splitlines(), start=1):
        if not line.strip():
            continue
        try:
            x, y = (float(part) for part in line.split())
        except ValueError:
            warnings.append(f"line {number} is not an `x y` pair")
            continue
        if not (0 <= x <= 200 and 0 <= y <= 200):
            warnings.append(f"line {number} is outside the page")
            continue
        if len(dots) >= MAX_POINTS:
            print(f"a .points file may hold {MAX_POINTS} points", file=sys.stderr)
            return 1
        dots.append(f'<circle cx="{x:g}" cy="{y:g}" r="2" fill="#246BCE"/>')

    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" '
        'viewBox="0 0 200 200">'
        '<rect x="0.5" y="0.5" width="199" height="199" fill="#FFFFFF" stroke="#888888"/>'
        + "".join(dots)
        + "</svg>"
    )
    json.dump({"protocol": 1, "pages": [{"svg": svg}], "warnings": warnings}, sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main())
