#!/usr/bin/env bash
# SPDX-License-Identifier: BUSL-1.1
# Checks that every source file opens with the repository's SPDX license identifier, as a
# comment on its first line, or on its second after a shebang. Source files are those git
# tracks, and new ones it does not ignore.
#
# Usage: ci/spdx.sh [--fix]: with --fix, it adds the identifier to each file without one.
set -euo pipefail

fix=false
case ${1-} in
'') ;;
--fix) fix=true ;;
*)
    echo "usage: ci/spdx.sh [--fix]" >&2
    exit 2
    ;;
esac

cd "$(dirname "$0")/.."
missing=0
while IFS= read -r file; do
    [[ -f $file ]] || continue
    case $file in
    *.rs | *.js) header='// SPDX-License-Identifier: BUSL-1.1' ;;
    *) header='# SPDX-License-Identifier: BUSL-1.1' ;;
    esac
    first=$(head -n 1 "$file")
    # Rust's inner attributes open with `#![`; only a script has a shebang.
    shebang=0
    if [[ $file != *.rs && $first == '#!'* ]]; then
        shebang=1
    fi
    line=$(sed -n "$((shebang + 1))p" "$file")
    if [[ ${line%$'\r'} == "$header" ]]; then
        continue
    fi
    if ! $fix; then
        echo "$file: needs '$header' first, after any shebang; ci/spdx.sh --fix adds it" >&2
        missing=$((missing + 1))
        continue
    fi
    # The identifier takes the file's own line ending.
    ending=$'\n'
    if [[ $first == *$'\r' ]]; then
        ending=$'\r\n'
    fi
    # Rewritten in place, so the file keeps its mode.
    temporary=$(mktemp)
    {
        head -n "$shebang" "$file"
        printf '%s%s' "$header" "$ending"
        tail -n "+$((shebang + 1))" "$file"
    } >"$temporary"
    cat "$temporary" >"$file"
    rm "$temporary"
    echo "$file: added '$header'"
done < <(git ls-files --cached --others --exclude-standard '*.rs' '*.sh' '*.py' '*.js')
if ((missing > 0)); then
    echo "$missing file(s) without the license identifier" >&2
    exit 1
fi
