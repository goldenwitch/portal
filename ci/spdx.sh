#!/usr/bin/env bash
# SPDX-License-Identifier: BUSL-1.1
# Checks that every tracked source file opens with the repository's SPDX license identifier,
# as a comment on its first line, or on its second after a shebang.
set -euo pipefail

cd "$(dirname "$0")/.."
missing=0
while IFS= read -r file; do
    case $file in
    *.rs | *.js) header='// SPDX-License-Identifier: BUSL-1.1' ;;
    *) header='# SPDX-License-Identifier: BUSL-1.1' ;;
    esac
    line=$(head -n 1 "$file" | tr -d '\r')
    # Rust's inner attributes open with `#![`; only a script has a shebang.
    if [[ $file != *.rs && $line == '#!'* ]]; then
        line=$(sed -n 2p "$file" | tr -d '\r')
    fi
    if [[ $line != "$header" ]]; then
        echo "$file: needs '$header' first, after any shebang" >&2
        missing=$((missing + 1))
    fi
done < <(git ls-files '*.rs' '*.sh' '*.py' '*.js')
if ((missing > 0)); then
    echo "$missing file(s) without the license identifier" >&2
    exit 1
fi
