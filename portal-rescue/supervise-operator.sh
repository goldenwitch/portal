#!/bin/sh
set -eu

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
	echo "usage: $0 OPERATOR_BINARY COMPOSITION_DIRECTORY [WORK_DIRECTORY]" >&2
	exit 2
fi

operator_binary=$1
composition_directory=$2
work_directory=${3:-/tmp/portal-operator-supervisor}
output_path="$work_directory/operator.log"
heartbeat_path="$work_directory/heartbeat"
checkpoint_path="$work_directory/checkpoint"

mkdir -p "$work_directory"
: > "$output_path"

write_atomic() {
	target=$1
	shift
	temporary="$target.tmp.$$"
	printf '%s\n' "$@" > "$temporary"
	mv "$temporary" "$target"
}

write_atomic "$checkpoint_path" \
	"phase=starting" \
	"started_epoch=$(date +%s)" \
	"output=$output_path" \
	"heartbeat=$heartbeat_path"

"$operator_binary" operator 0.0.0.0:0 \
	"$composition_directory/unused.der" \
	--composition "$composition_directory" > "$output_path" 2>&1 &
operator_pid=$!

cancel() {
	if kill -0 "$operator_pid" 2>/dev/null; then
		kill "$operator_pid" 2>/dev/null || true
		wait "$operator_pid" 2>/dev/null || true
	fi
	write_atomic "$checkpoint_path" \
		"phase=cancelled" \
		"epoch=$(date +%s)" \
		"output=$output_path" \
		"heartbeat=$heartbeat_path"
}
trap cancel INT TERM

while kill -0 "$operator_pid" 2>/dev/null; do
	phase=waiting
	if grep -q 'BOARD_RESOLVE_GENERATION=' "$output_path" 2>/dev/null; then
		phase=wake-seen
	fi
	if grep -q 'accepted=true' "$output_path" 2>/dev/null; then
		phase=wake-accepted
	fi
	if grep -q 'PORTAL_TIME_AGREEMENT=established' "$output_path" 2>/dev/null; then
		phase=time-agreed
	fi
	if grep -q 'operator received:' "$output_path" 2>/dev/null; then
		phase=complete
	fi
	epoch=$(date +%s)
	write_atomic "$heartbeat_path" \
		"phase=$phase" \
		"epoch=$epoch" \
		"pid=$operator_pid" \
		"output=$output_path"
	printf 'SUPERVISOR_HEARTBEAT phase=%s epoch=%s output=%s\n' "$phase" "$epoch" "$output_path"
	tail -n 3 "$output_path" 2>/dev/null || true
	sleep 5
done

set +e
wait "$operator_pid"
status=$?
set -e
phase=failed
if [ "$status" -eq 0 ]; then
	phase=complete
fi
write_atomic "$checkpoint_path" \
	"phase=$phase" \
	"epoch=$(date +%s)" \
	"exit_status=$status" \
	"output=$output_path" \
	"heartbeat=$heartbeat_path"
printf 'SUPERVISOR_CHECKPOINT phase=%s exit_status=%s checkpoint=%s\n' \
	"$phase" "$status" "$checkpoint_path"
cat "$output_path"
exit "$status"