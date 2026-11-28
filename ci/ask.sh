#!/bin/sh
# SPDX-License-Identifier: BUSL-1.1
# One side of a toy conversation over a portal, for the scripts that deploy a community. It
# asks for a sum on a line and waits for the answer before it asks the next, as an application
# speaking a protocol would; ci/serve.sh answers. It reports each answer on standard error,
# fails on a wrong one, and ends with the portal's own status.
#
# Usage: ask.sh OPEN ROUNDS PAUSE [the open example's arguments]
set -eu

open=$1 rounds=$2 pause=$3
shift 3
work=$(mktemp -d)
mkfifo "$work/requests" "$work/answers"
"$open" "$@" <"$work/requests" >"$work/answers" &
portal=$!
# Opened in the order the portal opens them, so neither waits on the other.
exec 3>"$work/requests" 4<"$work/answers"

round=0
while [ "$round" -lt "$rounds" ]; do
    echo "$round $((2 * round))" >&3
    if ! read -r answer <&4; then
        echo "round $round: the portal ended before its answer" >&2
        exit 1
    fi
    # Every answer is its own request's: none lost, repeated, or out of turn.
    if [ "$answer" != "$((3 * round))" ]; then
        echo "round $round: expected $((3 * round)) and got \"$answer\"" >&2
        exit 1
    fi
    echo "answered $round" >&2
    round=$((round + 1))
    sleep "$pause"
done
# The asker says so and ends its stream, and the portal ends once the server's has.
echo bye >&3
exec 3>&-
wait "$portal"
