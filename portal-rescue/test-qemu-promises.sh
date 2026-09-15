#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
image_path=${1:-"$repo_root/target/portal-rescue-network-qemu/portal-rescue.img"}
output_log=$(mktemp)
serial_log=$(mktemp)
cleanup() {
	rm -f "$output_log" "$serial_log"
}
trap cleanup EXIT INT TERM

if QEMU_TIMEOUT=2s \
	QEMU_PROMISES=PORTAL_PROMISE_NEVER=1 \
	QEMU_SERIAL_LOG="$serial_log" \
	sh "$repo_root/portal-rescue/run-qemu.sh" "$image_path" >"$output_log" 2>&1; then
	status=0
else
	status=$?
fi

if [ "$status" -ne 124 ]; then
	echo "expected promise timeout exit 124, got $status" >&2
	cat "$output_log" >&2
	exit 1
fi
grep -F -q 'QEMU_TERMINATION=timeout' "$output_log"
grep -F -q 'QEMU_PENDING_PROMISES=PORTAL_PROMISE_NEVER=1' "$output_log"
echo "qemu_promise_timeout=ok"