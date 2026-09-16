#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
image_path=${1:-"$repo_root/target/portal-rescue-qemu/portal-rescue.img"}
ovmf_code=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}
ovmf_vars_template=${OVMF_VARS_TEMPLATE:-/usr/share/OVMF/OVMF_VARS_4M.fd}
serial_log=${QEMU_SERIAL_LOG:-"$image_path.serial.log"}
qemu_nic=${QEMU_NIC:-user,model=virtio-net-pci}
qemu_memory=${QEMU_MEMORY:-512M}
qemu_timeout=${QEMU_TIMEOUT:-45s}
qemu_promises=${QEMU_PROMISES:-'PORTAL_BOOT_PROOF=ok'}
keep_running=${QEMU_KEEP_RUNNING:-0}
extra_drive=${QEMU_EXTRA_DRIVE:-}

for input_path in "$image_path" "$ovmf_code" "$ovmf_vars_template"; do
	if [ ! -f "$input_path" ]; then
		echo "required QEMU input is missing: $input_path" >&2
		exit 1
	fi
done
if [ -n "$extra_drive" ] && [ ! -f "$extra_drive" ]; then
	echo "configured QEMU extra drive is missing: $extra_drive" >&2
	exit 1
fi
extra_drive_args=
if [ -n "$extra_drive" ]; then
	extra_drive_args="-drive format=raw,file=$extra_drive,if=virtio"
fi

ovmf_vars=$(mktemp)
cleanup() {
	rm -f "$ovmf_vars"
}
trap cleanup EXIT INT TERM
cp "$ovmf_vars_template" "$ovmf_vars"
: > "$serial_log"

case "$qemu_timeout" in
	*s) qemu_timeout=${qemu_timeout%s} ;;
esac
case "$qemu_timeout" in
	''|*[!0-9]*)
		echo "QEMU_TIMEOUT must be a number of seconds or a number followed by s: $qemu_timeout" >&2
		exit 1
		;;
esac

qemu_system_pid=
cleanup_qemu() {
	if [ -n "$qemu_system_pid" ] && kill -0 "$qemu_system_pid" 2>/dev/null; then
		kill "$qemu_system_pid" 2>/dev/null || true
		wait "$qemu_system_pid" 2>/dev/null || true
	fi
}
trap cleanup_qemu EXIT INT TERM

qemu-system-x86_64 \
	-machine q35 \
	-m "$qemu_memory" \
	-display none \
	-monitor none \
	-serial "file:$serial_log" \
	-nic "$qemu_nic" \
	-device virtio-rng-pci \
	-no-reboot \
	-drive "if=pflash,format=raw,readonly=on,file=$ovmf_code" \
	-drive "if=pflash,format=raw,file=$ovmf_vars" \
	-drive "format=raw,file=$image_path" \
	$extra_drive_args \
	2>> "$serial_log" &
qemu_system_pid=$!

pending_promises=$qemu_promises
deadline=$(( $(date +%s) + qemu_timeout ))
status=0
termination=promises
while [ -n "$pending_promises" ]; do
	next_pending=
	for promise in $pending_promises; do
		if grep -F -q -- "$promise" "$serial_log" 2>/dev/null; then
			echo "QEMU_PROMISE_FULFILLED=$promise"
		else
			next_pending="$next_pending${next_pending:+ }$promise"
		fi
	done
	pending_promises=$next_pending
	[ -z "$pending_promises" ] && break
	if ! kill -0 "$qemu_system_pid" 2>/dev/null; then
		guest_status=0
		wait "$qemu_system_pid" 2>/dev/null || guest_status=$?
		if [ "$guest_status" -eq 0 ]; then
			status=1
		else
			status=$guest_status
		fi
		termination=guest
		break
	fi
	if [ "$(date +%s)" -ge "$deadline" ]; then
		status=124
		termination=timeout
		break
	fi
	sleep 0.1
done

if [ "$keep_running" = 1 ] && [ "$status" -eq 0 ] && [ -z "$pending_promises" ]; then
	termination=guest
	guest_status=0
	wait "$qemu_system_pid" 2>/dev/null || guest_status=$?
	if [ "$guest_status" -ne 0 ]; then
		status=$guest_status
	fi
else
	cleanup_qemu
fi

echo "QEMU_EXIT=$status"
echo "QEMU_TERMINATION=$termination"
echo "QEMU_PENDING_PROMISES=$pending_promises"
cat "$serial_log"
if [ "$status" -ne 0 ]; then
	echo "QEMU_PENDING_PROMISES=$pending_promises" >&2
	echo "QEMU boot did not exit successfully; serial log: $serial_log" >&2
	exit "$status"
fi
echo "QEMU_BOOT_PROOF=ok"