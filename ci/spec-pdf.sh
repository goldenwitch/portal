#!/usr/bin/env bash
# SPDX-License-Identifier: BUSL-1.1
# Builds the spec as one PDF: spec/index.md first, then each document in the order the index
# links it, then any document the index does not link. Links between documents lead to their
# place in the PDF; links outside spec/ lead to the repository on GitHub.
#
# Usage: ci/spec-pdf.sh [output]: the PDF is target/spec/portal-spec.pdf by default.
# It needs pandoc and XeLaTeX with the DejaVu fonts; on Ubuntu, the packages pandoc,
# texlive-xetex, texlive-latex-recommended, texlive-latex-extra, lmodern and fonts-dejavu-core.
# REPO_BLOB, when set, is the GitHub URL links outside spec/ go under, such as
# https://github.com/goldenwitch/portal/blob/<commit>.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
output=$(realpath -m "${1:-$root/target/spec/portal-spec.pdf}")
mkdir -p "$(dirname "$output")"
cd "$root/spec"

# The index's links to spec documents, in order and once each.
documents=(index.md)
while IFS= read -r document; do
    if [[ -f $document && ! " ${documents[*]} " == *" $document "* ]]; then
        documents+=("$document")
    fi
done < <(grep -oE '\]\([^)#:]+\.md' index.md | sed 's/^](//' | grep -v '^\.\./')
# Every other spec document, so none is left out.
while IFS= read -r document; do
    if [[ ! " ${documents[*]} " == *" $document "* ]]; then
        documents+=("$document")
    fi
done < <(find . -name '*.md' -printf '%P\n' | LC_ALL=C sort)

metadata=()
if [[ -n ${REPO_BLOB-} ]]; then
    metadata=(--metadata "repo_blob=$REPO_BLOB")
fi

pandoc "${documents[@]}" \
    --from gfm \
    --file-scope \
    --lua-filter "$root/ci/spec-pdf.lua" \
    "${metadata[@]}" \
    --metadata title="Portal Specifications" \
    --toc --toc-depth=1 \
    --pdf-engine=xelatex \
    --variable mainfont="DejaVu Serif" \
    --variable sansfont="DejaVu Sans" \
    --variable monofont="DejaVu Sans Mono" \
    --variable fontsize=10pt \
    --variable geometry:margin=2cm \
    --variable colorlinks=true \
    --include-in-header "$root/ci/spec-pdf.tex" \
    --output "$output"

echo "$output: ${#documents[@]} documents: ${documents[*]}"
