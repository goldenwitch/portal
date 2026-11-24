#!/usr/bin/env bash
# Checks that every formula in the Markdown docs draws on GitHub: it survives GitHub's
# Markdown parser, MathJax renders it, it uses no macro GitHub refuses, and it fits the page.
# It needs python3, node and npm, and fetches the parser and MathJax into target/math.
#
# Usage: ci/math.sh [FILE...]; with no files, every tracked Markdown file.
#        ci/math.sh --preview FILE writes that file as GitHub draws it and prints where,
#        to open in a browser.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=${MATH_WORK:-$root/target/math}
mkdir -p "$work"

# The parser GitHub runs, and the renderer it names.
if [ ! -x "$work/venv/bin/python" ]; then
    python3 -m venv "$work/venv"
fi
"$work/venv/bin/pip" install --quiet --disable-pip-version-check cmarkgfm==2025.10.22
if [ ! -d "$work/node_modules/mathjax-full" ]; then
    npm install --silent --no-audit --no-fund --prefix "$work" mathjax-full@3.2.1
fi

"$work/venv/bin/python" "$root/ci/math.py" "$work" "$@"
