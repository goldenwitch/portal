#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void live ISO}
endpoint_binary=${PORTAL_ENDPOINT_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"}
composition=${PORTAL_COMPOSITION:?PORTAL_COMPOSITION must point to a verified Portal composition}
board_certificate=${PORTAL_BOARD_CERTIFICATE:-}
agent_announce=${PORTAL_AGENT_ANNOUNCE:-}
output_directory=${1:-"$repo_root/target/portal-void-packages"}
package_version=${PORTAL_PACKAGE_VERSION:-0.1.0_1}
package_name=${PORTAL_PACKAGE_NAME:-portal-agent}

for command_name in cpio mount umount unsquashfs; do
	command -v "$command_name" >/dev/null 2>&1 || {
		echo "required command is missing: $command_name" >&2
		exit 1
	}
done
for input_path in "$void_image" "$endpoint_binary" "$composition/composition.json" "$composition/composition.sha256"; do
	if [ ! -f "$input_path" ]; then
		echo "required package input is missing: $input_path" >&2
		exit 1
	fi
done
if [ -n "$board_certificate" ] && [ ! -f "$board_certificate" ]; then
	echo "configured board certificate is missing: $board_certificate" >&2
	exit 1
fi
if [ -e "$output_directory" ]; then
	echo "package output already exists: $output_directory" >&2
	exit 1
fi
mkdir -p "$output_directory"

work_directory=${PORTAL_PACKAGE_WORK:-}
if [ -n "$work_directory" ]; then
	if [ -e "$work_directory" ]; then
		echo "package work directory already exists: $work_directory" >&2
		exit 1
	fi
	mkdir -p "$work_directory"
else
	work_directory=$(mktemp -d)
fi
iso_mount="$work_directory/iso"
void_root="$work_directory/root"
void_squash="$work_directory/squash"
stage="$work_directory/stage"
out="$work_directory/out"
mkdir -p "$iso_mount" "$void_root" "$void_squash" "$stage" "$out"
cleanup() {
	umount "$void_root/tmp" 2>/dev/null || true
	umount "$void_root" 2>/dev/null || true
	umount "$iso_mount" 2>/dev/null || true
	rm -rf "$work_directory"
}
trap cleanup EXIT INT TERM

mount -o loop,ro -t iso9660 "$void_image" "$iso_mount"
unsquashfs -d "$void_squash" "$iso_mount/LiveOS/squashfs.img" >/dev/null
mount -o loop,ro -t ext3 "$void_squash/LiveOS/ext3fs.img" "$void_root"

mkdir -p \
	"$stage/etc/portal/composition" \
	"$stage/etc/sv/portal-agent" \
	"$stage/etc/runit/runsvdir/default" \
	"$stage/usr/libexec" \
	"$stage/var/lib/portal"
cp "$endpoint_binary" "$stage/usr/libexec/portal-rescue-endpoint"
cp "$composition/composition.json" "$stage/etc/portal/composition/composition.json"
cp "$composition/composition.sha256" "$stage/etc/portal/composition/composition.sha256"
if [ -n "$board_certificate" ]; then
	cp "$board_certificate" "$stage/etc/portal/board.der"
fi
if [ -n "$agent_announce" ]; then
	printf '%s\n' "$agent_announce" > "$stage/etc/portal/announce"
fi
ln -s /etc/sv/portal-agent "$stage/etc/runit/runsvdir/default/portal-agent"
cat > "$stage/etc/sv/portal-agent/run" <<'EOF'
#!/bin/sh
set -eu

recovery=/run/portal-recovery
mkdir -p "$recovery"
mount -L PORTALREC "$recovery" 2>/dev/null || true
journal="$recovery/handoff.journal"
if [ ! -f "$journal" ]; then
	exit 1
fi
state=$(sed -n 's/^state=//p' "$journal")
if [ "$state" != "void-handoff-armed" ]; then
	exit 1
fi
sed "s/^state=.*/state=void-first-boot/" "$journal" > "$journal.tmp"
mv "$journal.tmp" "$journal"

announce=
if [ -f /etc/portal/announce ]; then
	announce=$(cat /etc/portal/announce)
else
	while :; do
		address=$(ip -4 -o addr show scope global | awk 'NR == 1 { sub(/\/.*/, "", $4); print $4 }')
		[ -n "$address" ] && break
		sleep 1
	done
	announce="$address:4545"
fi

board_args=
if [ -f /etc/portal/board.der ]; then
	board_args="--board-certificate /etc/portal/board.der"
fi
exec /usr/libexec/portal-rescue-endpoint \
	0.0.0.0:4545 \
	/var/lib/portal/rescue.der \
	$board_args \
	--composition /etc/portal/composition \
	--announce "$announce"
EOF
chmod 0755 "$stage/etc/sv/portal-agent/run" "$stage/usr/libexec/portal-rescue-endpoint"

mount --bind "$work_directory" "$void_root/tmp"
chroot "$void_root" /bin/sh -eu -c \
	"cd /tmp/out && xbps-create -A x86_64 -n '$package_name-$package_version' -s 'Portal first-boot rescue agent' /tmp/stage"
chroot "$void_root" /bin/sh -eu -c \
	"cd /tmp/out && xbps-rindex -a ./*.xbps"
cp "$out"/*.xbps "$output_directory/"
find "$out" -maxdepth 1 -type f -not -name '*.xbps' -exec cp {} "$output_directory/" \;

cat > "$output_directory/package-manifest.txt" <<EOF
portal_void_package_manifest=1
package=$package_name-$package_version
package_sha256=$(sha256sum "$output_directory/$package_name-$package_version.x86_64.xbps" | awk '{print $1}')
void_image=$void_image
void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')
composition=$composition
composition_sha256=$(awk '{print $1}' "$composition/composition.sha256")
board_certificate=${board_certificate:-none}
board_certificate_sha256=$(if [ -f "$board_certificate" ]; then sha256sum "$board_certificate" | awk '{print $1}'; else echo none; fi)
agent_announce=$agent_announce
service=portal-agent
callback_state=void-first-boot
EOF

echo "portal_void_package=$output_directory/$package_name-$package_version.x86_64.xbps"
echo "portal_void_repository=$output_directory"
echo "portal_void_package_manifest=$output_directory/package-manifest.txt"
