#!/usr/bin/env bash
# SPDX-License-Identifier: BUSL-1.1
# Deploys the loopback reference community's Dropspots as one process each, and runs on
# 127.0.0.1 the portals ci/common.sh checks.
set -euo pipefail
source "$(dirname "$0")/common.sh"

pids=()
cleanup() {
    kill "${pids[@]}" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# Each Dropspot's output goes to a file the Step 6 check below reads.
index=0
for host in $(hosts loopback); do
    "$bin/portal-dropspot" --community "$root/communities/loopback.community" --index "$index" \
        >"$work/dropspot-$index.log" 2>&1 &
    pids+=($!)
    index=$((index + 1))
done
echo "Deployed $index Dropspots"
mint_keys loopback

open_portal() {
    local name=$1 key=$2 port=$3 message=$4 timeout=$5
    echo "$message" | "$bin/examples/open" "$work/$key/portal.key" --listen "127.0.0.1:$port" --catch \
        --timeout "$timeout" >"$work/$name.out" 2>"$work/$name.err"
}
# The outsider's session can end only at its timeout, so its timeout is how long it reads; the
# members' bound how long their rendezvous may take.
open_portal first member 7000 "hello from the first member" 120 &
first=$!
open_portal second member 7001 "hello from the second member" 120 &
second=$!
open_portal outsider outsider 7002 "hello from an outsider" 10 &
outsider=$!

# Every portal's status is collected before any is judged, so a failure still shows what
# each portal reported.
statuses=()
for pid in "$first" "$second" "$outsider"; do
    status=0
    wait "$pid" || status=$?
    statuses+=("$status")
done
member_received first "hello from the second member"
member_received second "hello from the first member"
outsider_found_no_one
((statuses[0] == 0 && statuses[1] == 0 && statuses[2] != 0))

# Step 6: a Dropspot emits no logs, telemetry, or diagnostics.
for log in "$work"/dropspot-*.log; do
    if [[ -s $log ]]; then
        echo "a Dropspot wrote output: $log" >&2
        exit 1
    fi
done
echo "The loopback community carried both members' bytes"
