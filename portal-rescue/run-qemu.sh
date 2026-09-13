#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
image_path=${1:-"$repo_root/target/portal-rescue-qemu/portal-rescue.img"}
ovmf_code=${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}
ovmf_vars_template=${OVMF_VARS_TEMPLATE:-/usr/share/OVMF/OVMF_VARS_4M.fd}
serial_log=${QEMU_SERIAL_LOG:-"$image_path.serial.log"}
qemu_nic=${QEMU_NIC:-user,model=virtio-net-pci}

for input_path in "$image_path" "$ovmf_code" "$ovmf_vars_template"; do
	if [ ! -f "$input_path" ]; then
		echo "required QEMU input is missing: $input_path" >&2
		exit 1
	fi
done

ovmf_vars=$(mktemp)
cleanup() {
	rm -f "$ovmf_vars"
}
trap cleanup EXIT INT TERM
cp "$ovmf_vars_template" "$ovmf_vars"
: > "$serial_log"

set +e
timeout 45s qemu-system-x86_64 \
	-machine q35 \
	-m 512M \
	-display none \
	-monitor none \
	-serial "file:$serial_log" \
	-nic "$qemu_nic" \
	-no-reboot \
	-drive "if=pflash,format=raw,readonly=on,file=$ovmf_code" \
	-drive "if=pflash,format=raw,file=$ovmf_vars" \
	-drive "format=raw,file=$image_path" \
	2>> "$serial_log"
status=$?
set -e

echo "QEMU_EXIT=$status"
cat "$serial_log"
if [ "$status" -ne 0 ]; then
	echo "QEMU boot did not exit successfully; serial log: $serial_log" >&2
	exit "$status"
fi
if ! grep -q 'PORTAL_BOOT_PROOF=ok' "$serial_log"; then
	echo "QEMU exited without the Portal boot proof marker; serial log: $serial_log" >&2
	exit 1
fi
echo "QEMU_BOOT_PROOF=ok"