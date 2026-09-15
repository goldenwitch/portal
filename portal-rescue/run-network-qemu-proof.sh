#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$target/release/portal-desktop"
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$target/release/portal-rescue-supervisor"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
composition="$repo_root/target/portal-network-composition"
output_directory=${1:-"$repo_root/target/portal-rescue-network-qemu"}
work_directory=${PORTAL_NETWORK_PROOF_WORK:-/tmp/portal-network-qemu-proof}

for input_path in "$desktop" "$endpoint" "$supervisor"; do
	if [ ! -x "$input_path" ]; then
		echo "required musl binary is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$composition" "$output_directory" "$work_directory"
mkdir -p "$work_directory"
board_certificate="$work_directory/board.der"
board_log="$work_directory/board.log"
board_pid=
cleanup() {
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_address localhost"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id qemu-network-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"

"$desktop" board "$board_listen" "$board_certificate" >"$board_log" 2>&1 &
board_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$board_certificate" ] && break
	sleep 0.1
done
[ -f "$board_certificate" ]

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_COMPOSITION="$composition" \
PORTAL_BOARD_CERTIFICATE="$board_certificate" \
PORTAL_BOOT_PROOF_ONLY=1 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$output_directory"
QEMU_PROMISES='PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1 PORTAL_NETWORK_BOOT_PROOF=ok PORTAL_BOOT_PROOF=ok' \
sh "$repo_root/portal-rescue/run-qemu.sh" "$output_directory/portal-rescue.img"
echo "network_qemu_boot_proof=ok"
echo "proof logs: $work_directory"