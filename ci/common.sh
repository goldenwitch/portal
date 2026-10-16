# Shared by ci/loopback.sh and ci/bridge.sh: mint keys for a deployed community, show that an
# outsider learns nothing from it, and catch a member's pitcher through it.

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
bin=${PORTAL_BIN:-$root/target/release}
work=$(mktemp -d)

# The hosts a reference community's source lists, in index order, without brackets.
hosts() {
    sed -n 's/^host = "\[\{0,1\}\([^]"]*\)\]\{0,1\}"$/\1/p' "$root/communities/$1.toml"
}

# Mints a member key and an outsider key (another group) for the community.
mint_keys() {
    mkdir -p "$work/member" "$work/outsider"
    "$bin/portal-cli" validate "$root/communities/$1.community"
    "$bin/portal-cli" mint-key "$root/communities/$1.community" --group-label ci-member --output-dir "$work/member"
    "$bin/portal-cli" mint-key "$root/communities/$1.community" --group-label ci-outsider --output-dir "$work/outsider"
}

# An outsider reads the Dropspots while the member pitches, opens nothing, and finds no one.
outsider_finds_nothing() {
    if "$bin/portal-cli" catch "$work/outsider/portal.key" --timeout "$1" >"$work/outsider.log" 2>&1; then
        cat "$work/outsider.log"
        echo "an outsider caught a pitcher" >&2
        return 1
    fi
    cat "$work/outsider.log"
    grep -q "no rendezvous" "$work/outsider.log"
    grep -Eq "reads: [1-9]" "$work/outsider.log"
    grep -q "opened: 0," "$work/outsider.log"
}

# A member catches the pitcher and exchanges an HTTP/3 request through the tunnel.
member_catches() {
    local message="hello through the $1 community"
    "$bin/portal-cli" catch "$work/member/portal.key" --message "$message" --timeout 120 | tee "$work/member.log"
    grep -q "^Tunnel ready for window " "$work/member.log"
    grep -q "^Reply 200 OK: POST /echo $message$" "$work/member.log"
}
