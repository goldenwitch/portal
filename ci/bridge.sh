#!/usr/bin/env bash
# Deploys the bridge reference community's Dropspots as containers on a dual-stack Docker
# network, each at its listed address, and runs the hard case through it, each portal in a
# container of its own:
#
# - Two members with one role each. The server only pitches, at its listed addresses. The
#   asker only catches, and has no address of its own to list.
# - A conversation between them, ci/ask.sh's and ci/serve.sh's: one request and its answer
#   at a time.
# - A path broken for real partway through. The asker is taken off the network for longer
#   than a tunnel survives silence, then put back, and the conversation has to go on.
# - An outsider, of another group, that reads the same Dropspots and finds no one.
#
# PORTAL_BRIDGE_IPV6=0 deploys only the IPv4 half; the community then has eight Dropspots
# withheld, fewer than its withholding floor.
set -euo pipefail
source "$(dirname "$0")/common.sh"

ipv6=${PORTAL_BRIDGE_IPV6:-1}
network=portal-bridge
# The containers run the host's binaries, mounted in, so the image's C library must be at least
# as new as the host's; ubuntu:24.04 matches the CI runner.
image=${PORTAL_BRIDGE_IMAGE:-ubuntu:24.04}
# The conversation: how many requests, the pause after each answer, and the answer after
# which the path breaks.
rounds=200
pause=0.1
break_after=20
# A silent tunnel is noticed within one and a half times the community's idle_timeout_seconds
# of 30, so a break this long loses it on both sides. Both then have their
# rejoin_budget_seconds of 120 to find each other again.
break_seconds=55

cleanup() {
    local status=$?
    # A failure shows what each portal reported, whichever check it failed at.
    if ((status != 0)); then
        for name in server asker outsider; do
            echo "--- $name, as the failure left it" >&2
            docker logs --tail 40 "$name" >&2 2>&1 || true
        done
    fi
    docker ps -aq --filter label=portal-bridge | xargs -r docker rm -f >/dev/null
    docker network rm "$network" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

# A container given only an IPv6 address, as an IPv6 Dropspot is, gets an IPv4 one
# automatically; the range keeps those clear of the listed hosts and the portals'.
subnets=(--subnet 10.77.0.0/24 --ip-range 10.77.0.192/26)
if ((ipv6)); then
    subnets+=(--ipv6 --subnet fd77:77::/64)
fi
docker network create --label portal-bridge "${subnets[@]}" "$network" >/dev/null

run() {
    docker run -d --label portal-bridge --network "$network" \
        -v "$bin:/opt/portal:ro" -v "$root/communities:/communities:ro" -v "$root/ci:/ci:ro" \
        "$@" >/dev/null
}

# Without IPv6, the IPv6 Dropspots are skipped and the rest keep their indices.
index=0
deployed=0
for host in $(hosts bridge); do
    if [[ $host == *:* ]]; then
        address=(--ip6 "$host")
        ((ipv6)) || { index=$((index + 1)); continue; }
    else
        address=(--ip "$host")
    fi
    run --name "dropspot-$index" "${address[@]}" "$image" \
        /opt/portal/portal-dropspot --community /communities/bridge.community --index "$index"
    index=$((index + 1))
    deployed=$((deployed + 1))
done
# A Dropspot that exited at start, unable to bind its address say, fails here rather than as a
# portal that finds no one.
running=$(docker ps -q --filter label=portal-bridge --filter status=running | wc -l)
echo "Deployed $deployed of $index Dropspots; $running running"
((running == deployed))
mint_keys bridge

# The server, at 10.77.0.100 and fd77:77::100, listening on both and catching no one.
server_address=(--ip 10.77.0.100)
server_listen=(--listen 10.77.0.100:7000)
if ((ipv6)); then
    server_address+=(--ip6 fd77:77::100)
    server_listen+=(--listen '[fd77:77::100]:7000')
fi
run --name server "${server_address[@]}" -v "$work/member:/key:ro" "$image" \
    sh /ci/serve.sh /opt/portal/examples/open /key/portal.key "${server_listen[@]}" --timeout 300
# The asker, at whatever address the network gives it, listening nowhere.
run --name asker -v "$work/member:/key:ro" "$image" \
    sh /ci/ask.sh /opt/portal/examples/open "$rounds" "$pause" /key/portal.key --catch --timeout 300
# The outsider both pitches and catches, as in ci/loopback.sh, and its timeout is how long it
# reads.
outsider_listen="--listen '10.77.0.102:7000'"
outsider_address=(--ip 10.77.0.102)
if ((ipv6)); then
    outsider_address+=(--ip6 fd77:77::102)
    outsider_listen+=" --listen '[fd77:77::102]:7000'"
fi
run --name outsider "${outsider_address[@]}" -v "$work/outsider:/key:ro" "$image" sh -c \
    "echo 'hello from an outsider' | /opt/portal/examples/open /key/portal.key $outsider_listen --catch --timeout 15"

# The path breaks once the conversation is under way, and comes back after the tunnel is lost.
deadline=$((SECONDS + 180))
# The log is taken whole before it is searched: a search that stops at its match would end
# the pipe early and read as a failure.
until grep -qx "answered $break_after" <<<"$(docker logs asker 2>&1)"; do
    if ((SECONDS >= deadline)); then
        echo "the conversation never reached answer $break_after" >&2
        exit 1
    fi
    sleep 1
done
docker network disconnect "$network" asker
echo "The asker is off the network for $break_seconds s"
sleep "$break_seconds"
docker network connect "$network" asker
echo "The asker is back on the network"

# Every portal's status is collected before any is judged, as in ci/loopback.sh.
declare -A status
for name in server asker outsider; do
    status[$name]=$(docker wait "$name")
    docker logs "$name" >"$work/$name.out" 2>"$work/$name.err"
done

# The asker got every answer, in turn, across the break: its tunnel was lost and another
# made. It only caught, so it published nothing and listened nowhere.
echo "--- asker"
cat "$work/asker.err"
grep -qx "answered $((rounds - 1))" "$work/asker.err"
grep -q "^Closed: " "$work/asker.err"
grep -Eq "[^_]lost: [1-9]" "$work/asker.err"
grep -Eq "established: ([2-9]|[1-9][0-9])" "$work/asker.err"
grep -q "writes: WriteTelemetry { rounds: 0," "$work/asker.err"
if grep -q "^Listening at" "$work/asker.err"; then
    echo "the asker listened at an address" >&2
    exit 1
fi

# The server ended its side too, and lost the same tunnel. It only pitched, so it read no
# Dropspot.
echo "--- server"
cat "$work/server.err"
grep -q "^Closed: " "$work/server.err"
grep -Eq "[^_]lost: [1-9]" "$work/server.err"
grep -Eq "[^_]reads: 0," "$work/server.err"

outsider_found_no_one
((status[server] == 0 && status[asker] == 0 && status[outsider] != 0))

# Step 6: a Dropspot emits no logs, telemetry, or diagnostics.
for container in $(docker ps -aq --filter label=portal-bridge --filter name=dropspot-); do
    if [[ -n $(docker logs "$container" 2>&1) ]]; then
        echo "Dropspot container $container wrote output" >&2
        exit 1
    fi
done
echo "The bridge community carried a conversation between two one-role members across a broken path"
