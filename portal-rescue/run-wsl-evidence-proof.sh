#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-gnu}
desktop="$repo_root/target/$target/release/portal-desktop"
rescue="$repo_root/target/$target/release/portal-rescue-endpoint"
work_directory=${PORTAL_EVIDENCE_PROOF_WORK:-/tmp/portal-evidence-proof}
composition="$work_directory/composition"
board_address=${PORTAL_BOARD_ADDRESS:-127.0.0.1:4646}
rescue_address=${PORTAL_RESCUE_ADDRESS:-127.0.0.1:4845}
evidence_output="$work_directory/evidence.tsv"

for input_path in "$desktop" "$rescue"; do
	if [ ! -x "$input_path" ]; then
		echo "required WSL Portal binary is missing: $input_path" >&2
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

board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_address localhost"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id wsl-evidence-proof$board_args --entrypoint desktop desktop $target --entrypoint rescue wsl-rescue $target"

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

"$rescue" "$rescue_address" "$rescue_certificate" \
	--board-certificate "$board_certificate" "$composition" \
	--announce "$rescue_address" >"$rescue_log" 2>&1 &
rescue_pid=$!
for _attempt in $(seq 1 100); do
	[ -f "$rescue_certificate" ] && break
	sleep 0.1
done
[ -f "$rescue_certificate" ]

"$desktop" operator \
	--board-certificate "$board_certificate" \
	--composition "$composition" \
	--evidence-output "$evidence_output" >"$operator_log" 2>&1
grep -F -q 'PORTAL_EVIDENCE=written' "$operator_log"
wait "$rescue_pid"

for key in \
	kernel.release \
	kernel.cmdline \
	storage.block-devices \
	network.interface.lo \
	pci.devices \
	usb.devices \
	graphics.drm \
	devices.dri; do
	grep -F -q "${key}" "$evidence_output"
done

echo "wsl_evidence_proof=ok"
echo "evidence_output=$evidence_output"
echo "proof_logs=$work_directory"