#!/usr/bin/env python3
"""Checks that every formula in the docs reaches MathJax as it was written, and renders.

GitHub runs Markdown first, with cmark-gfm, and looks for math in what is left. A fenced
`math` block passes untouched, and so does an inline expression written as a code span
between dollar signs. A plain inline expression between dollar signs is ordinary text to
Markdown, which eats its backslash escapes and reads its underscores as emphasis.

This check runs the same parser and requires each expression to come through unchanged.
It then renders each one with MathJax, refuses the macros GitHub refuses and the forms
MathJax draws wrong without an error, and refuses a display formula too wide for the page.

Usage: math.py MATHJAX_DIR [FILE...]; with no files, every tracked Markdown file.
       math.py MATHJAX_DIR --preview FILE writes the page as GitHub draws it, to look at.
"""

import html
import json
import pathlib
import re
import subprocess
import sys

import cmarkgfm

# Macros GitHub answers with "The following macros are not allowed".
REFUSED = ["operatorname"]
# What MathJax draws without an error, and draws wrong.
MISDRAWN = [
    (
        re.compile(r'\\mathtt\{[^{}]*"'),
        'a quoted string in \\mathtt draws its quotes as primes; write it in \\texttt',
    ),
    (
        re.compile(r"\\text(tt)?\{[^{}]*\\"),
        "text mode draws a macro's backslash; write a name with \\_ in \\mathtt",
    ),
]
# A display formula wider than this, in MathJax's ex, scrolls sideways on GitHub's page,
# which holds about 140 at its widest.
WIDEST_EX = 110.0

FENCE = re.compile(r"^( {0,3})(`{3,}|~{3,})\s*(\S*)")
CODE_FORM = re.compile(r"\$`([^`]+)`\$")
CODE_SPAN = re.compile(r"(`+)(?!`).+?(?<!`)\1(?!`)", re.S)
# An opening dollar has no space after it, and a closing one has none before it and no
# digit after it. An expression stays within its paragraph.
PLAIN_FORM = re.compile(r"(?<![\\$])\$(?![\s$])((?:[^$\n]|\n(?!\s*\n))+?)(?<![\s\\])\$(?![\d$])")


def squeeze(text):
    """Text with every run of whitespace as one space, as it reaches the page."""
    return " ".join(text.split())


def blank(match):
    """The match with every character but its newlines blanked, so offsets still hold."""
    return re.sub(r"[^\n]", " ", match.group(0))


def expressions(text):
    """Each formula of a Markdown source: its line, how it is written, and its TeX."""
    found = []
    prose = []
    fence = None
    for number, line in enumerate(text.split("\n"), 1):
        opened = FENCE.match(line)
        if fence is None and opened:
            fence = (opened.group(2), opened.group(3) == "math", number, [])
            prose.append("")
        elif fence is not None:
            marker, is_math, start, body = fence
            if line.strip().startswith(marker) and line.strip().strip(marker[0]) == "":
                if is_math:
                    found.append((start, "block", "\n".join(body)))
                fence = None
            else:
                body.append(line)
            prose.append("")
        else:
            prose.append(line)
    prose = "\n".join(prose)

    def line_of(offset):
        return prose.count("\n", 0, offset) + 1

    for match in CODE_FORM.finditer(prose):
        found.append((line_of(match.start()), "code", match.group(1)))
    prose = CODE_SPAN.sub(blank, CODE_FORM.sub(blank, prose))
    for match in PLAIN_FORM.finditer(prose):
        found.append((line_of(match.start()), "plain", match.group(1)))
    return sorted(found)


def survives(form, tex, page):
    """Whether Markdown hands `tex` on unchanged, given the page it renders."""
    if form == "block":
        return True
    if form == "code":
        return "$<code>" + squeeze(tex) + "</code>$" in page
    return "$" + squeeze(tex) + "$" in page


PAGE = """<!doctype html><meta charset="utf-8"><title>{name}</title>
<style>body{{font:16px/1.5 -apple-system,Segoe UI,Helvetica,Arial,sans-serif;max-width:980px;
margin:24px auto;padding:0 24px}} code{{background:#eff1f3;padding:.2em .4em;border-radius:6px;
font-size:85%}} pre{{background:#f6f8fa;padding:16px;overflow:auto}} pre code{{background:none;
padding:0}} table{{border-collapse:collapse}} td,th{{border:1px solid #d1d9e0;padding:6px 13px}}
.formula{{overflow-x:auto}}</style>
<script>MathJax = {{tex: {{packages: ['base', 'ams']}}}};</script>
<script src="file://{mathjax}/node_modules/mathjax-full/es5/tex-svg.js"></script>
<body>{body}</body>
"""


def preview(mathjax, name):
    """The page GitHub draws for one file: cmark-gfm, then MathJax over what is left."""
    body = cmarkgfm.github_flavored_markdown_to_html(pathlib.Path(name).read_text())
    body = re.sub(
        r'<pre lang="math"><code>(.*?)</code></pre>',
        lambda block: '<div class="formula">\\[' + block.group(1) + "\\]</div>",
        body,
        flags=re.S,
    )
    body = re.sub(r"\$<code>(.*?)</code>\$", lambda span: "\\(" + span.group(1) + "\\)", body)
    body = PLAIN_FORM.sub(lambda span: "\\(" + span.group(1) + "\\)", body)
    out = pathlib.Path(mathjax) / "preview.html"
    out.write_text(PAGE.format(name=name, mathjax=mathjax, body=body))
    print(out)
    return 0


def main():
    mathjax = sys.argv[1]
    if sys.argv[2:3] == ["--preview"]:
        return preview(mathjax, sys.argv[3])
    here = pathlib.Path(__file__).resolve().parent
    files = sys.argv[2:] or subprocess.run(
        ["git", "ls-files", "*.md"], cwd=here.parent, capture_output=True, text=True, check=True
    ).stdout.split()

    failures = []
    checked = []
    for name in files:
        path = here.parent / name
        text = path.read_text()
        page = squeeze(html.unescape(cmarkgfm.github_flavored_markdown_to_html(text)))
        for line, form, tex in expressions(text):
            where = f"{name}:{line}"
            if not survives(form, tex, page):
                failures.append(
                    f"{where}: Markdown changes this formula before it is rendered; "
                    f"write it as $`...`$: {squeeze(tex)}"
                )
                continue
            for macro in REFUSED:
                if re.search(r"\\" + macro + r"(?![A-Za-z])", tex):
                    failures.append(f"{where}: GitHub refuses the macro \\{macro}")
            for pattern, why in MISDRAWN:
                if pattern.search(tex):
                    failures.append(f"{where}: {why}")
            checked.append({"where": where, "display": form == "block", "tex": tex})

    rendered = subprocess.run(
        ["node", str(here / "math.js"), mathjax],
        input=json.dumps(checked),
        capture_output=True,
        text=True,
        check=True,
    )
    for formula, outcome in zip(checked, json.loads(rendered.stdout)):
        if outcome.get("error"):
            failures.append(f"{formula['where']}: MathJax: {outcome['error']}")
        elif formula["display"] and outcome["widest_ex"] > WIDEST_EX:
            failures.append(
                f"{formula['where']}: a line of this formula is {outcome['widest_ex']:.0f} ex "
                f"wide, past the page's {WIDEST_EX:.0f}; break it"
            )

    for failure in failures:
        print(failure)
    print(f"{len(checked)} formulas in {len(files)} files, {len(failures)} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
