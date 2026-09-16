#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
host_target=${PORTAL_HOST_TARGET:-x86_64-unknown-linux-gnu}
rescue_target=${PORTAL_RESCUE_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$host_target/release/portal-desktop"
endpoint="$repo_root/target/$rescue_target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$rescue_target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the Portal recovery kernel}
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void payload image}
work_directory=${PORTAL_TARGET_HANDOFF_WORK:-/tmp/portal-target-handoff-proof}
composition_root="$work_directory/composition"
guest_composition="$composition_root/guest"
operator_composition="$composition_root/operator"
image_directory="$work_directory/target-image"
target_image="$image_directory/portal-target.img"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
operator_board_address=${PORTAL_OPERATOR_BOARD_ADDRESS:-127.0.0.1:4646}
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
forward_port=${PORTAL_RESCUE_FORWARD_PORT:-4845}
handoff_state=${PORTAL_HANDOFF_STATE:-prepared}

for input_path in "$desktop" "$endpoint" "$supervisor" "$kernel" "$void_image"; do
	if [ ! -f "$input_path" ]; then
		echo "required target handoff input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$work_directory"
mkdir -p "$work_directory" "$composition_root"
board_certificate="$work_directory/board.der"
board_log="$work_directory/board.log"
serial_log="$work_directory/serial.log"
qemu_log="$work_directory/qemu.log"
operator_log="$work_directory/operator.log"
serial_after_reboot_log="$work_directory/serial-after-reboot.log"
qemu_after_reboot_log="$work_directory/qemu-after-reboot.log"
operator_after_reboot_log="$work_directory/operator-after-reboot.log"
board_pid=
qemu_pid=
cleanup() {
	[ -z "$qemu_pid" ] || kill "$qemu_pid" 2>/dev/null || true
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

stop_qemu() {
	if [ -n "$qemu_pid" ]; then
		kill "$qemu_pid" 2>/dev/null || true
		wait "$qemu_pid" 2>/dev/null || true
		qemu_pid=
	fi
}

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
portal_entropy=${PORTAL_TARGET_HANDOFF_ENTROPY:-$(openssl rand -hex 32)}
eval "cargo run -p portal-compose -- mint --output '$guest_composition' --composition-id target-handoff-proof --portal-entropy '$portal_entropy'$board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"
eval "cargo run -p portal-compose -- mint --output '$operator_composition' --composition-id target-handoff-proof --portal-entropy '$portal_entropy'$operator_board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"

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
PORTAL_KERNEL_CONFIG="$(dirname -- "$kernel")/config" \
PORTAL_COMPOSITION="$guest_composition" \
PORTAL_BOARD_CERTIFICATE="$board_certificate" \
PORTAL_VOID_IMAGE="$void_image" \
PORTAL_RESCUE_ANNOUNCE="127.0.0.1:$forward_port" \
PORTAL_FIRMWARE_ROOT="${PORTAL_FIRMWARE_ROOT:-/lib/firmware}" \
PORTAL_REQUIRE_FIRMWARE=1 \
PORTAL_TARGET_IMAGE_SIZE="${PORTAL_TARGET_IMAGE_SIZE:-2G}" \
PORTAL_HANDOFF_STATE="$handoff_state" \
sh "$repo_root/portal-rescue/build-target-image.sh" "$image_directory"

QEMU_PROMISES="PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1 PORTAL_TARGET_RECOVERY=1 PORTAL_HANDOFF_STATE=$handoff_state" \
QEMU_KEEP_RUNNING=1 \
QEMU_NIC="user,model=virtio-net-pci,hostfwd=udp::${forward_port}-:4545" \
QEMU_SERIAL_LOG="$serial_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$target_image" >"$qemu_log" 2>&1 &
qemu_pid=$!

for _attempt in $(seq 1 160); do
	if grep -q 'PORTAL_ENDPOINT_READY=1' "$serial_log" 2>/dev/null && \
		grep -q 'PORTAL_TARGET_RECOVERY=1' "$serial_log" 2>/dev/null; then
		break
	fi
	sleep 0.25
done
grep -q 'PORTAL_INITRAMFS_READY=1' "$serial_log"
grep -q 'PORTAL_NETWORK_READY=1' "$serial_log"
grep -q 'PORTAL_ENDPOINT_READY=1' "$serial_log"
grep -q 'PORTAL_TARGET_RECOVERY=1' "$serial_log"

"$desktop" operator \
	--board-certificate "$board_certificate" \
	--composition "$operator_composition" >"$operator_log" 2>&1

grep -F -q 'PORTAL_TIME_AGREEMENT=established' "$operator_log"
grep -F -q 'operator received: endpoint received: hello from operator' "$operator_log"
grep -F -q "PORTAL_HANDOFF_STATE=$handoff_state" "$serial_log"
grep -F -q 'partition.1.name=PORTAL-ESP' "$image_directory/layout-manifest.txt"
grep -F -q 'partition.2.name=PORTAL-RECOVERY' "$image_directory/layout-manifest.txt"
grep -F -q 'partition.3.name=VOID' "$image_directory/layout-manifest.txt"

stop_qemu

QEMU_PROMISES="PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1 PORTAL_TARGET_RECOVERY=1 PORTAL_HANDOFF_STATE=$handoff_state" \
QEMU_KEEP_RUNNING=1 \
QEMU_NIC="user,model=virtio-net-pci,hostfwd=udp::${forward_port}-:4545" \
QEMU_SERIAL_LOG="$serial_after_reboot_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$target_image" >"$qemu_after_reboot_log" 2>&1 &
qemu_pid=$!

for _attempt in $(seq 1 160); do
	if grep -q 'PORTAL_TARGET_RECOVERY=1' "$serial_after_reboot_log" 2>/dev/null && \
		grep -q "PORTAL_HANDOFF_STATE=$handoff_state" "$serial_after_reboot_log" 2>/dev/null; then
		break
	fi
	sleep 0.25
done
grep -q 'PORTAL_TARGET_RECOVERY=1' "$serial_after_reboot_log"
grep -q "PORTAL_HANDOFF_STATE=$handoff_state" "$serial_after_reboot_log"

"$desktop" operator \
	--board-certificate "$board_certificate" \
	--composition "$operator_composition" >"$operator_after_reboot_log" 2>&1
grep -F -q 'PORTAL_TIME_AGREEMENT=established' "$operator_after_reboot_log"
grep -F -q 'operator received: endpoint received: hello from operator' "$operator_after_reboot_log"

echo "target_handoff_qemu_proof=ok"
echo "target_image=$target_image"
echo "layout_manifest=$image_directory/layout-manifest.txt"
echo "handoff_journal=$image_directory/handoff.journal"
echo "operator_log=$operator_log"
echo "serial_log=$serial_log"
echo "operator_after_reboot_log=$operator_after_reboot_log"
echo "serial_after_reboot_log=$serial_after_reboot_log"
