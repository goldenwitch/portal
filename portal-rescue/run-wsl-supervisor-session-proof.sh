#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
host_target=${PORTAL_HOST_TARGET:-x86_64-unknown-linux-gnu}
rescue_target=${PORTAL_RESCUE_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$host_target/release/portal-desktop"
endpoint="$repo_root/target/$rescue_target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$rescue_target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the rescue kernel}
work_directory=${PORTAL_SUPERVISOR_SESSION_WORK:-/tmp/portal-supervisor-session-proof}
image_directory="$work_directory/image"
guest_composition="$work_directory/guest-composition"
operator_composition="$work_directory/operator-composition"
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
operator_board_address=${PORTAL_OPERATOR_BOARD_ADDRESS:-127.0.0.1:4646}
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
forward_port=${PORTAL_RESCUE_FORWARD_PORT:-4845}
evidence_output="$work_directory/evidence.tsv"

for input_path in "$desktop" "$endpoint" "$supervisor" "$kernel"; do
	if [ ! -f "$input_path" ]; then
		echo "required supervisor session input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$work_directory"
mkdir -p "$work_directory"
board_certificate="$work_directory/board.der"
board_log="$work_directory/board.log"
qemu_log="$work_directory/qemu.log"
serial_log="$work_directory/serial.log"
operator_log="$work_directory/operator.log"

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
portal_entropy=${PORTAL_SUPERVISOR_SESSION_ENTROPY:-$(openssl rand -hex 32)}
eval "cargo run -p portal-compose -- mint --output '$guest_composition' --composition-id supervisor-session-proof --portal-entropy '$portal_entropy'$board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"
eval "cargo run -p portal-compose -- mint --output '$operator_composition' --composition-id supervisor-session-proof --portal-entropy '$portal_entropy'$operator_board_args --entrypoint desktop desktop $host_target --entrypoint rescue uefi-initramfs $rescue_target"

board_pid=
qemu_pid=
cleanup() {
	[ -z "$qemu_pid" ] || kill "$qemu_pid" 2>/dev/null || true
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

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
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$image_directory"

QEMU_PROMISES='PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_ENDPOINT_READY=1' \
QEMU_KEEP_RUNNING=1 \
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
	--evidence-output "$evidence_output" >"$operator_log" 2>&1
grep -F -q 'PORTAL_EVIDENCE=written' "$operator_log"
grep -F -q 'kernel.release' "$evidence_output"
grep -F -q 'network.interfaces' "$evidence_output"

kill "$qemu_pid" 2>/dev/null || true
wait "$qemu_pid" 2>/dev/null || true
grep -q 'PORTAL_BOOT_PROOF=ok' "$serial_log"
echo "wsl_supervisor_session_proof=ok"
echo "evidence_output=$evidence_output"
echo "proof_logs=$work_directory"
