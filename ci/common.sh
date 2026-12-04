# SPDX-License-Identifier: BUSL-1.1
# Shared by ci/loopback.sh and ci/bridge.sh: where the binaries and a community's hosts are,
# keys for a deployed community, and the checks on what a member's and an outsider's portal
# report.

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# PORTAL_BIN points at binaries built in another target directory.
bin=${PORTAL_BIN:-$root/target/release}
work=$(mktemp -d)

# The hosts a reference community's source lists, in index order, without brackets.
hosts() {
    sed -n 's/^host = "\[\{0,1\}\([^]"]*\)\]\{0,1\}"$/\1/p' "$root/communities/$1.toml"
}

# Mints a member key and an outsider key for the community. The outsider's group is another,
# so it reads the same Dropspots without the members' keys.
mint_keys() {
    mkdir -p "$work/member" "$work/outsider"
    "$bin/portal-cli" validate "$root/communities/$1.community"
    "$bin/portal-cli" mint-key "$root/communities/$1.community" --group-label ci-member --output-dir "$work/member"
    "$bin/portal-cli" mint-key "$root/communities/$1.community" --group-label ci-outsider --output-dir "$work/outsider"
}

# A member's portal wrote the other member's message out, ended, and closed: the open example
# reports "Closed:" only when its session ended delivered.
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
# and gave up. Each check reads a field of the state the open example reports.
outsider_found_no_one() {
    echo "--- outsider"
    cat "$work/outsider.err"
    # Nothing came out of its portal, which ended only at its timeout.
    [[ ! -s $work/outsider.out ]]
    grep -q "the session did not end" "$work/outsider.err"
    # It read Dropspots (`reads`, not `failed_reads`), so it found no one in what it read.
    grep -Eq "[^_]reads: [1-9]" "$work/outsider.err"
    # Its own pitcher publishes too; every window it observed was its own.
    grep -Eq "discoveries: ([0-9]+), own: \1," "$work/outsider.err"
    # It knocked no one (`knocks`, not `failed_knocks`), and no tunnel reached its session.
    grep -Eq "[^_]knocks: 0," "$work/outsider.err"
    grep -q "Progress { tunnels: 0," "$work/outsider.err"
}
