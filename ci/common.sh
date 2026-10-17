# Shared by ci/loopback.sh and ci/bridge.sh: mint keys for a deployed community, open two
# members' portals and an outsider's through it, and check what came out of each.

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

# A member's portal wrote the other member's message out, ended, and closed.
member_received() {
    local name=$1 expected=$2
    echo "--- $name"
    cat "$work/$name.err"
    if ! grep -qx "$expected" "$work/$name.out"; then
        echo "$name expected \"$expected\" and got:" >&2
        cat "$work/$name.out" >&2
        return 1
    fi
    grep -q "^Closed: " "$work/$name.err"
}

# The outsider's portal read the Dropspots, observed only its own windows, knocked no one,
# and gave up.
outsider_found_no_one() {
    echo "--- outsider"
    cat "$work/outsider.err"
    [[ ! -s $work/outsider.out ]]
    grep -q "the pipe did not end" "$work/outsider.err"
    grep -Eq "[^_]reads: [1-9]" "$work/outsider.err"
    grep -Eq "discoveries: ([0-9]+), own: \1," "$work/outsider.err"
    grep -Eq "[^_]knocks: 0," "$work/outsider.err"
    grep -q "tunnels: 0," "$work/outsider.err"
}
