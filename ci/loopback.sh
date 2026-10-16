#!/usr/bin/env bash
# Deploys the loopback reference community's Dropspots as one process each on 127.0.1.x,
# pitches from 127.0.0.1, and catches the pitcher through them.
set -euo pipefail
source "$(dirname "$0")/common.sh"

pids=()
cleanup() {
    kill "${pids[@]}" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

index=0
for host in $(hosts loopback); do
    "$bin/portal-dropspot" --community "$root/communities/loopback.community" --index "$index" \
        >"$work/dropspot-$index.log" 2>&1 &
    pids+=($!)
    index=$((index + 1))
done
echo "Deployed $index Dropspots"

mint_keys loopback
"$bin/portal-cli" pitch "$work/member/portal.key" --listen 127.0.0.1:7000 --tunnels 1 >"$work/pitch.log" 2>&1 &
pitcher=$!
pids+=("$pitcher")

outsider_finds_nothing 5
member_catches loopback
wait "$pitcher"
cat "$work/pitch.log"

# A Dropspot emits no logs, telemetry, or diagnostics.
for log in "$work"/dropspot-*.log; do
    if [[ -s $log ]]; then
        echo "a Dropspot wrote output: $log" >&2
        exit 1
    fi
done
echo "The loopback community carried a rendezvous"
