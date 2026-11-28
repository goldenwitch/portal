#!/bin/sh
# SPDX-License-Identifier: BUSL-1.1
# The other side of ci/ask.sh's conversation: it answers each line of two numbers with their
# sum, until the asker says bye, and ends with the portal's own status.
#
# Usage: serve.sh OPEN [the open example's arguments]
set -eu

open=$1
shift
work=$(mktemp -d)
mkfifo "$work/requests" "$work/answers"
# A shell loop, which reads a line as it comes: awk would wait for a full buffer of them.
while read -r first second; do
    # The asker is done: this side's stream ends too, which lets both portals end.
    if [ "$first" = bye ]; then
        break
    fi
    echo "$((first + second))"
done <"$work/requests" >"$work/answers" &
# Opened in the order the loop opens them, so neither waits on the other.
"$open" "$@" >"$work/requests" <"$work/answers"
