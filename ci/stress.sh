#!/usr/bin/env bash
# SPDX-License-Identifier: BUSL-1.1
# Runs the end-to-end tests many times over, several copies at once. A race in the session
# shows only under load, and one run of each test passes most days.
#
# Usage: ci/stress.sh COPIES ROUNDS: that many copies at once, each that many rounds.
# It needs jq.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
copies=${1:?usage: ci/stress.sh COPIES ROUNDS}
rounds=${2:?usage: ci/stress.sh COPIES ROUNDS}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Built once, with what the build reports in view. Cargo then says which executable it built;
# its messages for a person change with the terminal's colours, so this reads the JSON ones.
cargo test -p portal-cli --test rendezvous --no-run
binary=$(cargo test -p portal-cli --test rendezvous --no-run --message-format=json 2>/dev/null |
    jq -r 'select(.executable and .target.name == "rendezvous").executable')
if [[ ! -x $binary ]]; then
    echo "Cargo named no executable for the end-to-end tests: \"$binary\"" >&2
    exit 1
fi

run() {
    local copy=$1 round
    for round in $(seq "$rounds"); do
        if ! "$binary" >"$work/$copy-$round.log" 2>&1; then
            echo "copy $copy failed in round $round"
            return 1
        fi
    done
}
pids=()
for copy in $(seq "$copies"); do
    run "$copy" &
    pids+=($!)
done
failed=0
for pid in "${pids[@]}"; do
    wait "$pid" || failed=1
done
if ((failed)); then
    # Each failed run in full: the test's watchdog says where every portal stood.
    grep -l "test result: FAILED" "$work"/*.log | xargs -r cat
    exit 1
fi
echo "The end-to-end tests passed $((copies * rounds)) times, $copies at once"
