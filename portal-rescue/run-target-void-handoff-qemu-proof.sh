#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
rescue_target=${PORTAL_RESCUE_TARGET:-x86_64-unknown-linux-musl}
endpoint="$repo_root/target/$rescue_target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$rescue_target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the Portal recovery kernel}
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void payload image}
work_directory=${PORTAL_VOID_HANDOFF_WORK:-/tmp/portal-void-handoff-proof}
composition="$work_directory/composition"
image_directory="$work_directory/target-image"
target_image="$image_directory/portal-target.img"
serial_log="$work_directory/serial.log"
qemu_log="$work_directory/qemu.log"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}

for input_path in "$endpoint" "$supervisor" "$kernel" "$void_image"; do
	if [ ! -f "$input_path" ]; then
		echo "required Void handoff input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$work_directory"
mkdir -p "$work_directory"
board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_address localhost"
done
portal_entropy=${PORTAL_VOID_HANDOFF_ENTROPY:-$(openssl rand -hex 32)}
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id void-handoff-proof --portal-entropy '$portal_entropy'$board_args --entrypoint desktop desktop x86_64-unknown-linux-gnu --entrypoint rescue uefi-initramfs $rescue_target"

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_KERNEL="$kernel" \
PORTAL_KERNEL_CONFIG="$(dirname -- "$kernel")/config" \
PORTAL_COMPOSITION="$composition" \
PORTAL_VOID_IMAGE="$void_image" \
PORTAL_FIRMWARE_ROOT="${PORTAL_FIRMWARE_ROOT:-/lib/firmware}" \
PORTAL_REQUIRE_FIRMWARE=1 \
PORTAL_TARGET_IMAGE_SIZE="${PORTAL_TARGET_IMAGE_SIZE:-2G}" \
PORTAL_HANDOFF_STATE=void-handoff-armed \
PORTAL_VOID_HANDOFF=1 \
sh "$repo_root/portal-rescue/build-target-image.sh" "$image_directory"

QEMU_PROMISES='Welcome to Void!' \
QEMU_MEMORY="${PORTAL_QEMU_MEMORY:-2G}" \
QEMU_SERIAL_LOG="$serial_log" \
QEMU_TIMEOUT=60s \
sh "$repo_root/portal-rescue/run-qemu.sh" "$target_image" >"$qemu_log" 2>&1

grep -F -q 'Welcome to Void!' "$serial_log"
grep -F -q 'runit: enter stage: /etc/runit/1' "$serial_log"

echo "target_void_handoff_qemu_proof=ok"
echo "target_image=$target_image"
echo "serial_log=$serial_log"
echo "void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')"
