#!/usr/bin/env bash
# Runs the end-to-end tests many times over, several copies at once. A race in the session
# shows only under load, and one run of each test passes most days.
#
# Usage: ci/stress.sh [COPIES [ROUNDS]]: 3 copies at once, 10 rounds each, by default.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
copies=${1:-3}
rounds=${2:-10}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Built once. Cargo names the test's executable as it builds it.
binary=$(cargo test -p portal-cli --test rendezvous --no-run 2>&1 |
    sed -n 's/^ *Executable .*(\(.*\))$/\1/p')
[[ -x $binary ]]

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
