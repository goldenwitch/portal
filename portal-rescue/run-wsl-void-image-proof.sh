#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-gnu}
desktop="$repo_root/target/$target/release/portal-desktop"
rescue="$repo_root/target/$target/release/portal-rescue-endpoint"
work_directory=${PORTAL_VOID_PROOF_WORK:-/tmp/portal-void-image-proof}
void_image=${PORTAL_VOID_IMAGE:-"$work_directory/void-live-x86_64-20250202-base.iso"}
target_disk_image=${PORTAL_VOID_TARGET_IMAGE:-"$work_directory/target-disk.img"}
board_address=${PORTAL_BOARD_ADDRESS:-127.0.0.1:4646}
rescue_address=${PORTAL_RESCUE_ADDRESS:-127.0.0.1:4845}
composition="$work_directory/composition"
expected_sha256=0f7439f500740f62dd18972cae448cec7d8a85032c7eb8f1bf946100d9a92161
void_uri=${PORTAL_VOID_IMAGE_URI:-https://repo-default.voidlinux.org/live/current/void-live-x86_64-20250202-base.iso}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

for command_name in cargo curl dd losetup sha256sum stat truncate; do
	require_command "$command_name"
done

mkdir -p "$work_directory"
mkdir -p "$(dirname -- "$void_image")"
if [ ! -f "$void_image" ]; then
	echo "downloading Void image: $void_uri"
	curl --fail --location --retry 5 "$void_uri" -o "$void_image"
fi
actual_sha256=$(sha256sum "$void_image" | awk '{print $1}')
if [ "$actual_sha256" != "$expected_sha256" ]; then
	echo "Void image SHA-256 mismatch: $actual_sha256 != $expected_sha256" >&2
	exit 1
fi

for input_path in "$desktop" "$rescue"; do
	if [ ! -x "$input_path" ]; then
		echo "required Portal binary is missing: $input_path" >&2
		echo "build with: cargo build --release -p portal-desktop -p portal-rescue --target $target" >&2
		exit 1
	fi
done

rm -rf "$composition"
board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_address localhost"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id wsl-void-image-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue wsl-rescue $target"

image_bytes=$(stat -c '%s' "$void_image")
target_bytes=$((image_bytes + 512 * 1024 * 1024))
if [ -e "$target_disk_image" ]; then
	echo "target disk image already exists: $target_disk_image" >&2
	exit 1
fi
truncate -s "$target_bytes" "$target_disk_image"

loop_device=
board_pid=
rescue_pid=
board_certificate="$work_directory/board.der"
rescue_certificate="$work_directory/rescue.der"
board_log="$work_directory/board.log"
rescue_log="$work_directory/rescue.log"
operator_log="$work_directory/operator.log"
cleanup() {
	[ -z "$rescue_pid" ] || kill "$rescue_pid" 2>/dev/null || true
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
	[ -z "$loop_device" ] || losetup --detach "$loop_device" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

loop_device=$(losetup --find --show "$target_disk_image")
echo "wsl_void_target=$loop_device"

"$desktop" board "$board_address" "$board_certificate" >"$board_log" 2>&1 &
board_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$board_certificate" ] && break
	sleep 0.1
done
[ -f "$board_certificate" ]

"$rescue" "$rescue_address" "$rescue_certificate" \
	--board-certificate "$board_certificate" "$composition" \
	--announce "$rescue_address" >"$rescue_log" 2>&1 &
rescue_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$rescue_certificate" ] && break
	sleep 0.1
done
[ -f "$rescue_certificate" ]

"$desktop" operator \
	--board-certificate "$board_certificate" \
	--composition "$composition" \
	--boot-image "$void_image" \
	--target-device "$loop_device" >"$operator_log" 2>&1
grep -F -q 'PORTAL_BOOT_IMAGE=written' "$operator_log"
wait "$rescue_pid"

written_sha256=$(dd if="$target_disk_image" iflag=count_bytes count="$image_bytes" status=none | sha256sum | awk '{print $1}')
if [ "$written_sha256" != "$expected_sha256" ]; then
	echo "written Void image SHA-256 mismatch: $written_sha256 != $expected_sha256" >&2
	exit 1
fi

echo "wsl_void_image_proof=ok"
echo "void_image=$void_image"
echo "void_image_sha256=$expected_sha256"
echo "target_disk_image=$target_disk_image"
echo "target_disk_bytes=$target_bytes"
echo "proof_logs=$work_directory"