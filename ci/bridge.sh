#!/usr/bin/env bash
# Deploys the bridge reference community's sixteen Dropspots as containers on a dual-stack
# Docker network, each at its listed address and port 443, opens two members' portals and an
# outsider's in containers of their own, and checks that the members' messages crossed and the
# outsider found no one.
#
# PORTAL_BRIDGE_IPV6=0 deploys only the IPv4 half, for hosts without IPv6; the community
# then has eight Dropspots withheld, fewer than its withholding floor.
set -euo pipefail
source "$(dirname "$0")/common.sh"

ipv6=${PORTAL_BRIDGE_IPV6:-1}
network=portal-bridge
image=${PORTAL_BRIDGE_IMAGE:-ubuntu:24.04}

cleanup() {
    docker ps -aq --filter label=portal-bridge | xargs -r docker rm -f >/dev/null
    docker network rm "$network" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

subnets=(--subnet 10.77.0.0/24 --ip-range 10.77.0.192/26)
if ((ipv6)); then
    subnets+=(--ipv6 --subnet fd77:77::/64)
fi
docker network create --label portal-bridge "${subnets[@]}" "$network" >/dev/null

run() {
    docker run -d --label portal-bridge --network "$network" \
        -v "$bin:/opt/portal:ro" -v "$root/communities:/communities:ro" "$@" >/dev/null
}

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
running=$(docker ps -q --filter label=portal-bridge --filter status=running | wc -l)
echo "Deployed $deployed of $index Dropspots; $running running"
((running == deployed))
mint_keys bridge

# A portal in its own container at 10.77.0.<host> and fd77:77::<host>, listening on both.
open_portal() {
    local name=$1 key=$2 host=$3 message=$4 timeout=$5
    local address=(--ip "10.77.0.$host") listen="--listen '10.77.0.$host:7000'"
    if ((ipv6)); then
        address+=(--ip6 "fd77:77::$host")
        listen+=" --listen '[fd77:77::$host]:7000'"
    fi
    run --name "$name" "${address[@]}" -v "$work/$key:/key:ro" "$image" sh -c \
        "echo '$message' | /opt/portal/portal-cli open /key/portal.key $listen --timeout $timeout"
}
open_portal first member 100 "hello from the first member" 120
open_portal second member 101 "hello from the second member" 120
open_portal outsider outsider 102 "hello from an outsider" 15

for name in first second outsider; do
    status=$(docker wait "$name")
    docker logs "$name" >"$work/$name.out" 2>"$work/$name.err"
    if [[ $name == outsider ]]; then
        ((status != 0))
    else
        ((status == 0))
    fi
done
member_received first "hello from the second member"
member_received second "hello from the first member"
outsider_found_no_one

# A Dropspot emits no logs, telemetry, or diagnostics.
for container in $(docker ps -aq --filter label=portal-bridge --filter name=dropspot-); do
    if [[ -n $(docker logs "$container" 2>&1) ]]; then
        echo "Dropspot container $container wrote output" >&2
        exit 1
    fi
done
echo "The bridge community carried both members' bytes"
