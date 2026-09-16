#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
host_target=${PORTAL_HOST_TARGET:-x86_64-unknown-linux-gnu}
rescue_target=${PORTAL_RESCUE_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$host_target/release/portal-desktop"
endpoint="$repo_root/target/$rescue_target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$rescue_target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the rescue kernel}
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the verified Void image}
work_directory=${PORTAL_ADMIN_WORK:-/tmp/portal-admin-workflow-proof}
composition_root="$work_directory/composition"
guest_composition="$composition_root/guest"
operator_composition="$composition_root/operator"
image_directory="$work_directory/image"
target_disk="$work_directory/target-disk.img"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
operator_board_address=${PORTAL_OPERATOR_BOARD_ADDRESS:-127.0.0.1:4646}
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
forward_port=${PORTAL_RESCUE_FORWARD_PORT:-4845}

for input_path in "$desktop" "$endpoint" "$supervisor" "$kernel" "$void_image"; do
	if [ ! -f "$input_path" ]; then
		echo "required admin workflow input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$work_directory"
mkdir -p "$work_directory"
truncate -s 2G "$target_disk"
board_certificate="$work_directory/board.der"
board_log="$work_directory/board.log"
serial_log="$work_directory/serial.log"
qemu_log="$work_directory/qemu.log"
operator_log="$work_directory/operator.log"
board_pid=
qemu_pid=
cleanup() {
	[ -z "$qemu_pid" ] || kill "$qemu_pid" 2>/dev/null || true
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_address localhost"
done
operator_board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	operator_board_args="$operator_board_args --board-server $server_id $operator_board_address localhost"
done
portal_entropy=${PORTAL_ADMIN_ENTROPY:-$(openssl rand -hex 32)}
eval "cargo run -p portal-compose -- mint --output '$guest_composition' --composition-id admin-workflow-proof --portal-entropy '$portal_entropy'$board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"
eval "cargo run -p portal-compose -- mint --output '$operator_composition' --composition-id admin-workflow-proof --portal-entropy '$portal_entropy'$operator_board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"

"$desktop" board "$board_listen" "$board_certificate" >"$board_log" 2>&1 &
board_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$board_certificate" ] && break
	sleep 0.1
done
[ -f "$board_certificate" ]

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_KERNEL="$kernel" \
PORTAL_COMPOSITION="$guest_composition" \
PORTAL_BOARD_CERTIFICATE="$board_certificate" \
PORTAL_RESCUE_ANNOUNCE="127.0.0.1:$forward_port" \
PORTAL_SESSION_PROOF_ONLY=1 \
PORTAL_REBOOT_PROOF_ONLY=1 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$image_directory"

QEMU_PROMISES='PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1' \
QEMU_KEEP_RUNNING=1 \
QEMU_EXTRA_DRIVE="$target_disk" \
QEMU_NIC="user,model=virtio-net-pci,hostfwd=udp::${forward_port}-:4545" \
QEMU_SERIAL_LOG="$serial_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$image_directory/portal-rescue.img" >"$qemu_log" 2>&1 &
qemu_pid=$!

for _attempt in $(seq 1 120); do
	if [ -s "$serial_log" ] && grep -q 'PORTAL_ENDPOINT_READY=1' "$serial_log" 2>/dev/null; then
		break
	fi
	sleep 0.25
done
grep -q 'PORTAL_NETWORK_READY=1' "$serial_log"
grep -q 'PORTAL_ENDPOINT_READY=1' "$serial_log"

"$desktop" operator \
	--board-certificate "$board_certificate" \
	--composition "$operator_composition" \
	--boot-image "$void_image" \
	--target-device /dev/vda \
	--reboot >"$operator_log" 2>&1

grep -F -q 'PORTAL_TARGET_SELECTED path=/dev/vda' "$operator_log"
grep -F -q 'PORTAL_BOOT_IMAGE=prepared' "$operator_log"
grep -F -q 'PORTAL_BOOT_IMAGE=written target=/dev/vda' "$operator_log"
grep -F -q 'PORTAL_REBOOT=scheduled' "$operator_log"
while ! grep -F -q 'PORTAL_BOOT_PROOF=ok' "$serial_log" 2>/dev/null; do
	sleep 1
done
wait "$qemu_pid"
grep -F -q 'PORTAL_BOOT_PROOF=ok' "$serial_log"

image_bytes=$(wc -c < "$void_image")
head -c "$image_bytes" "$target_disk" > "$work_directory/target-prefix.img"
image_sha256=$(sha256sum "$void_image" | awk '{print $1}')
prefix_sha256=$(sha256sum "$work_directory/target-prefix.img" | awk '{print $1}')
if [ "$image_sha256" != "$prefix_sha256" ]; then
	echo "target fixture prefix hash mismatch: image=$image_sha256 target=$prefix_sha256" >&2
	exit 1
fi

echo "wsl_admin_workflow_proof=ok"
echo "target_device=/dev/vda"
echo "void_image_sha256=$image_sha256"
echo "proof_logs=$work_directory"
