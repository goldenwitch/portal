#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$target/release/portal-desktop"
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the rescue kernel}
work_directory=${PORTAL_ADMIN_WORK:-/tmp/portal-admin-workflow-proof}
composition="$work_directory/composition"
image_directory="$work_directory/image"
target_disk="$work_directory/target-disk.img"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
forward_port=${PORTAL_RESCUE_FORWARD_PORT:-4845}

for input_path in "$desktop" "$endpoint" "$supervisor" "$kernel"; do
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
portal_entropy=${PORTAL_ADMIN_ENTROPY:-$(openssl rand -hex 32)}
eval "cargo run --quiet -p portal-compose -- mint --output '$composition' --composition-id admin-workflow-proof --portal-entropy '$portal_entropy'$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"
eval "cargo run --quiet -p portal-compose -- verify --composition '$composition'"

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
PORTAL_COMPOSITION="$composition" \
PORTAL_BOARD_CERTIFICATE="$board_certificate" \
PORTAL_RESCUE_ANNOUNCE="127.0.0.1:$forward_port" \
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
	--composition "$composition" \
	--boot-image "$image_directory/portal-rescue.img" \
	--target-device /dev/vda \
	--reboot >"$operator_log" 2>&1

grep -F -q 'PORTAL_TARGET_SELECTED path=/dev/vda' "$operator_log"
grep -F -q 'PORTAL_BOOT_IMAGE=written target=/dev/vda' "$operator_log"
grep -F -q 'PORTAL_REBOOT=scheduled' "$operator_log"
wait "$qemu_pid"
qemu_pid=

image_bytes=$(wc -c < "$image_directory/portal-rescue.img")
head -c "$image_bytes" "$target_disk" > "$work_directory/target-prefix.img"
image_sha256=$(sha256sum "$image_directory/portal-rescue.img" | awk '{print $1}')
prefix_sha256=$(sha256sum "$work_directory/target-prefix.img" | awk '{print $1}')
[ "$image_sha256" = "$prefix_sha256" ]

QEMU_PROMISES='PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1' \
QEMU_KEEP_RUNNING=1 \
QEMU_NIC="user,model=virtio-net-pci,hostfwd=udp::${forward_port}-:4545" \
QEMU_SERIAL_LOG="$serial_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$target_disk" >"$qemu_log" 2>&1 &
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
	--composition "$composition" >"$operator_log" 2>&1
grep -F -q 'operator received: endpoint received: hello from operator' "$operator_log"
kill "$qemu_pid" 2>/dev/null || true
wait "$qemu_pid" 2>/dev/null || true
qemu_pid=

echo "admin_workflow_proof=ok"
echo "target_image=$image_directory/portal-rescue.img"
echo "target_image_sha256=$image_sha256"
echo "proof_logs=$work_directory"
