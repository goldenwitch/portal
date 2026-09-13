#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
desktop="$repo_root/target/$target/release/portal-desktop"
rescue="$repo_root/target/$target/release/portal-rescue-endpoint"
composition=${PORTAL_COMPOSITION:-"$repo_root/target/portal-composition"}
board_address=${PORTAL_BOARD_ADDRESS:-127.0.0.1:4846}
rescue_address=${PORTAL_RESCUE_ADDRESS:-127.0.0.1:4845}
work_directory=${PORTAL_PROOF_WORK:-/tmp/portal-musl-proof}

for input_path in "$desktop" "$rescue" "$composition/composition.json"; do
	if [ ! -f "$input_path" ]; then
		echo "required proof input is missing: $input_path" >&2
		exit 1
	fi
done

rm -rf "$work_directory"
mkdir -p "$work_directory"
board_certificate="$work_directory/board.der"
rescue_certificate="$work_directory/rescue.der"
board_log="$work_directory/board.log"
rescue_log="$work_directory/rescue.log"
operator_log="$work_directory/operator.log"

board_pid=
rescue_pid=
cleanup() {
	[ -z "$rescue_pid" ] || kill "$rescue_pid" 2>/dev/null || true
	[ -z "$board_pid" ] || kill "$board_pid" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

"$desktop" board "$board_address" "$board_certificate" >"$board_log" 2>&1 &
board_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$board_certificate" ] && break
	sleep 0.1
done
[ -f "$board_certificate" ]

"$rescue" "$rescue_address" "$rescue_certificate" "$board_address" \
	"$board_certificate" "$composition" >"$rescue_log" 2>&1 &
rescue_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$rescue_certificate" ] && break
	sleep 0.1
done
[ -f "$rescue_certificate" ]

"$desktop" operator "$rescue_address" "$rescue_certificate" "$board_address" \
	"$board_certificate" --composition "$composition" >"$operator_log" 2>&1
grep -q "operator received: endpoint received: hello from operator" "$operator_log"
wait "$rescue_pid"

echo "musl_rescue_to_desktop=ok"
echo "proof logs: $work_directory"