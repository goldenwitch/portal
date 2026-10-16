#!/usr/bin/env bash
# Deploys the bridge reference community's sixteen Dropspots as containers on a dual-stack
# Docker network, each at its listed address and port 443, runs a pitcher in a container of
# its own, and catches it from the host.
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
listen=(--listen 10.77.0.100:7000)
pitcher_address=(--ip 10.77.0.100)
if ((ipv6)); then
    listen+=(--listen "[fd77:77::100]:7000")
    pitcher_address+=(--ip6 fd77:77::100)
fi
run --name pitcher "${pitcher_address[@]}" -v "$work/member:/key:ro" "$image" \
    /opt/portal/portal-cli pitch /key/portal.key "${listen[@]}" --tunnels 1

outsider_finds_nothing 10
member_catches bridge
status=$(docker wait pitcher)
docker logs pitcher
((status == 0))

# A Dropspot emits no logs, telemetry, or diagnostics.
for container in $(docker ps -aq --filter label=portal-bridge --filter name=dropspot-); do
    if [[ -n $(docker logs "$container" 2>&1) ]]; then
        echo "Dropspot container $container wrote output" >&2
        exit 1
    fi
done
echo "The bridge community carried a rendezvous"
