#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$target/release/portal-desktop"
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
board_host=${PORTAL_BOARD_HOST:?PORTAL_BOARD_HOST must be the deployed Worker hostname}
composition="$repo_root/target/portal-cloudflare-desktop-composition"
image_directory="$repo_root/target/portal-rescue-cloudflare-desktop-qemu"
serial_log="$image_directory/portal-rescue.img.serial.log"
qemu_log=${PORTAL_CLOUDFLARE_QEMU_LOG:-/tmp/portal-cloudflare-qemu.log}
operator_log=${PORTAL_CLOUDFLARE_OPERATOR_LOG:-/tmp/portal-cloudflare-operator.log}
serial_log=${PORTAL_CLOUDFLARE_SERIAL_LOG:-/tmp/portal-cloudflare-serial.log}
host_forward=${PORTAL_RESCUE_FORWARD_PORT:-4845}

for input_path in "$desktop" "$endpoint"; do
	if [ ! -x "$input_path" ]; then
		echo "required musl binary is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$composition" "$image_directory"
board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_host:443 $board_host"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id cloudflare-desktop-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"

PORTAL_RESCUE_MODE=network \
PORTAL_BINARY="$endpoint" \
PORTAL_COMPOSITION="$composition" \
PORTAL_BOOT_PROOF_ONLY=0 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$image_directory"

QEMU_NIC="user,model=virtio-net-pci,hostfwd=tcp::${host_forward}-:4545" \
QEMU_SERIAL_LOG="$serial_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$image_directory/portal-rescue.img" >"$qemu_log" 2>&1 &
qemu_pid=$!
cleanup() {
	kill "$qemu_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

for _attempt in $(seq 1 120); do
	if [ -s "$serial_log" ] && grep -q 'PORTAL_NETWORK_READY=1' "$serial_log" 2>/dev/null; then
		break
	fi
	sleep 0.25
done
grep -q 'PORTAL_NETWORK_READY=1' "$serial_log"

"$desktop" operator "127.0.0.1:$host_forward" "$composition/unused.der" \
	--composition "$composition" >"$operator_log" 2>&1
grep -q 'operator received: endpoint received: hello from operator' "$operator_log"
wait "$qemu_pid"
grep -q 'PORTAL_BOOT_PROOF=ok' "$serial_log"
echo "cloudflare_desktop_qemu_proof=ok"
echo "qemu log: $qemu_log"
echo "operator log: $operator_log"
