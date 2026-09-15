#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$target/release/portal-rescue-supervisor"
board_host=${PORTAL_BOARD_HOST:?PORTAL_BOARD_HOST must be the deployed Worker hostname}
composition="$repo_root/target/portal-cloudflare-composition"
output_directory=${1:-"$repo_root/target/portal-rescue-cloudflare-qemu"}

for input_path in "$endpoint" "$supervisor"; do
	if [ ! -x "$input_path" ]; then
		echo "required musl binary is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$composition" "$output_directory"
board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_host:443 $board_host"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id cloudflare-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_COMPOSITION="$composition" \
PORTAL_BOOT_PROOF_ONLY=1 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$output_directory"
QEMU_PROMISES='PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1 PORTAL_NETWORK_BOOT_PROOF=ok PORTAL_BOOT_PROOF=ok' \
sh "$repo_root/portal-rescue/run-qemu.sh" "$output_directory/portal-rescue.img"
echo "cloudflare_qemu_boot_proof=ok"