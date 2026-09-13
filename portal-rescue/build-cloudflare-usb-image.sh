#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
board_host=${PORTAL_BOARD_HOST:?PORTAL_BOARD_HOST must be the deployed Worker hostname}
composition=${PORTAL_COMPOSITION:-"$repo_root/target/portal-usb-composition"}
output_directory=${1:-"$repo_root/target/portal-rescue-usb"}

if [ ! -x "$endpoint" ]; then
	echo "required musl binary is missing: $endpoint" >&2
	exit 1
fi

if [ -e "$composition" ] || [ -e "$output_directory" ]; then
	echo "composition or output already exists; choose a new path" >&2
	exit 1
fi

board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_host:443 $board_host"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id portal-usb-test$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"

PORTAL_RESCUE_MODE=network \
PORTAL_BINARY="$endpoint" \
PORTAL_COMPOSITION="$composition" \
PORTAL_BOOT_PROOF_ONLY=0 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$output_directory"

image_path="$output_directory/portal-rescue.img"
sha256sum "$image_path"
echo "portal_usb_image=$image_path"
echo "portal_usb_composition=$composition"