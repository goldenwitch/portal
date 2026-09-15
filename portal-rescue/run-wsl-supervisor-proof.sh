#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$target/release/portal-rescue-supervisor"
kernel=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the rescue kernel}
composition=${PORTAL_COMPOSITION:-"$repo_root/target/portal-supervisor-proof-composition"}
image_directory=${PORTAL_SUPERVISOR_IMAGE:-"$repo_root/target/portal-supervisor-proof-qemu"}
work_directory=${PORTAL_SUPERVISOR_PROOF_WORK:-/tmp/portal-supervisor-proof}

for input_path in "$endpoint" "$supervisor" "$kernel"; do
	if [ ! -f "$input_path" ]; then
		echo "required supervisor proof input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$image_directory" "$work_directory"
mkdir -p "$work_directory"
if [ -z "${PORTAL_COMPOSITION:-}" ]; then
	rm -rf "$composition"
	board_args=
	for index in $(seq 0 15); do
		server_id=$(printf 'board-%02d' "$index")
		board_args="$board_args --board-server $server_id 10.0.2.2:4646 localhost"
	done
	eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id supervisor-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"
fi

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_KERNEL="$kernel" \
PORTAL_COMPOSITION="$composition" \
PORTAL_NETWORK_WAIT_SECONDS=2 \
PORTAL_RESCUE_ACCEPT_WAIT_SECONDS=2 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$image_directory"

run_case() {
	case_name=$1
	qemu_nic=$2
	promises=$3
	serial_log="$work_directory/$case_name.serial.log"
	runner_log="$work_directory/$case_name.runner.log"
	QEMU_NIC="$qemu_nic" \
	QEMU_TIMEOUT=25s \
	QEMU_PROMISES="$promises" \
	QEMU_SERIAL_LOG="$serial_log" \
	sh "$repo_root/portal-rescue/run-qemu.sh" "$image_directory/portal-rescue.img" \
		> "$runner_log" 2>&1
	grep -F -q 'QEMU_EXIT=0' "$runner_log"
	grep -F -q 'QEMU_TERMINATION=promises' "$runner_log"
}

run_case \
	no-nic \
	none \
	'PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_TIMEOUT=1 PORTAL_NETWORK_RETRY=1'
grep -F -q 'PORTAL_NETWORK_TIMEOUT=1 seconds=2' "$work_directory/no-nic.serial.log"
grep -F -q 'PORTAL_NETWORK_RETRY=1' "$work_directory/no-nic.serial.log"
if grep -F -q 'PORTAL_SUPERVISOR_STATUS=completed' "$work_directory/no-nic.serial.log"; then
	echo "no-NIC proof unexpectedly completed the supervisor" >&2
	exit 1
fi

run_case \
	operator-timeout \
	'user,model=virtio-net-pci' \
	'PORTAL_INITRAMFS_READY=1 PORTAL_NETWORK_READY=1 PORTAL_RESCUE_ACCEPT_TIMEOUT=1 PORTAL_RESCUE_RESTART=1'
grep -F -q 'PORTAL_RESCUE_ACCEPT_TIMEOUT=1 seconds=2' "$work_directory/operator-timeout.serial.log"
grep -F -q 'PORTAL_RESCUE_RESTART=1' "$work_directory/operator-timeout.serial.log"

grep -F -q 'PORTAL_SUPERVISOR_STATE=acquiring-network' "$work_directory/operator-timeout.serial.log"

echo "wsl_supervisor_proof=ok"
echo "proof logs: $work_directory"
