#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
host_target=${PORTAL_HOST_TARGET:-x86_64-unknown-linux-gnu}
rescue_target=${PORTAL_RESCUE_TARGET:-x86_64-unknown-linux-musl}
desktop_binary=${PORTAL_DESKTOP_BINARY:-"$repo_root/target/$host_target/release/portal-desktop"}
target_binary=${PORTAL_TARGET_BINARY:-"$repo_root/target/$host_target/release/portal-target"}
endpoint_binary=${PORTAL_ENDPOINT_BINARY:-"$repo_root/target/$rescue_target/release/portal-rescue-endpoint"}
supervisor_binary=${PORTAL_SUPERVISOR_BINARY:-"$repo_root/target/$rescue_target/release/portal-rescue-supervisor"}
kernel=${PORTAL_KERNEL:-"$repo_root/target/portal-kernel-minimal-admin/vmlinuz"}
kernel_config=${PORTAL_KERNEL_CONFIG:-"$(dirname -- "$kernel")/config"}
void_image=${PORTAL_VOID_IMAGE:-/mnt/d/git/linuximage/target/portal-void/void-live-x86_64-20250202-base.iso}
work_directory=${PORTAL_INSTALLED_VOID_WORK:-"$repo_root/target/portal-installed-void-callback"}
package_work=${PORTAL_PACKAGE_WORK:-"$work_directory/package-work"}
image_directory="$work_directory/target"
composition="$work_directory/composition"
operator_composition="$work_directory/operator-composition"
package_repository="$work_directory/packages"
board_certificate="$work_directory/board.der"
build_log="$work_directory/build.log"
musl_build_log="$work_directory/build-musl.log"
board_log="$work_directory/board.log"
composition_log="$work_directory/composition.log"
operator_composition_log="$work_directory/operator-composition.log"
package_log="$work_directory/package.log"
image_log="$work_directory/image.log"
qemu_log="$work_directory/qemu.log"
operator_log="$work_directory/operator.log"
serial_log="$work_directory/void.serial.log"
completion_journal="$work_directory/completion.journal"
target_image="$image_directory/portal-installed-void.img"
board_listen=${PORTAL_BOARD_LISTEN:-0.0.0.0:4646}
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
operator_board_address=${PORTAL_OPERATOR_BOARD_ADDRESS:-127.0.0.1:4646}
board_server_name=${PORTAL_BOARD_SERVER_NAME:-localhost}
agent_forward_port=${PORTAL_AGENT_FORWARD_PORT:-4847}
agent_announce=${PORTAL_AGENT_ANNOUNCE:-127.0.0.1:$agent_forward_port}
target_image_size=${PORTAL_TARGET_IMAGE_SIZE:-4G}
qemu_memory=${PORTAL_QEMU_MEMORY:-2G}
qemu_timeout=${PORTAL_QEMU_TIMEOUT:-120s}
proof_timeout=${PORTAL_PROOF_TIMEOUT:-150}
start_timeout=${PORTAL_START_TIMEOUT:-15}
heartbeat_seconds=${PORTAL_HEARTBEAT_SECONDS:-10}
build_binaries=${PORTAL_BUILD_BINARIES:-1}
portal_entropy=${PORTAL_VOID_HANDOFF_ENTROPY:-}

require_file() {
        if [ ! -f "$1" ]; then
                echo "required file is missing: $1" >&2
                exit 1
        fi
}

require_executable() {
        if [ ! -x "$1" ]; then
                echo "required executable is missing: $1" >&2
                exit 1
        fi
}

wait_for_file() {
        path=$1
        process_id=$2
        log_path=$3
        deadline=$(( $(date +%s) + start_timeout ))
        while [ ! -s "$path" ]; do
                if ! kill -0 "$process_id" 2>/dev/null; then
                        cat "$log_path" >&2 || true
                        echo "process exited before creating $path" >&2
                        exit 1
                fi
                if [ "$(date +%s)" -ge "$deadline" ]; then
                        cat "$log_path" >&2 || true
                        echo "timed out waiting for $path" >&2
                        exit 124
                fi
                sleep 1
        done
}

heartbeat_loop() {
        phase_name=$1
        process_id=$2
        log_path=$3
        started_at=$4
        while kill -0 "$process_id" 2>/dev/null; do
                now=$(date +%s)
                log_bytes=$(wc -c <"$log_path" 2>/dev/null || printf '0')
                latest_line=$(tail -n 1 "$log_path" 2>/dev/null || true)
                latest_line=$(printf '%s' "$latest_line" | tr '\r' ' ')
                printf 'portal_heartbeat phase=%s elapsed_seconds=%s pid=%s log_bytes=%s latest=%s\n' \
                        "$phase_name" "$((now - started_at))" "$process_id" "$log_bytes" "$latest_line"
                sleep "$heartbeat_seconds"
        done
}

run_logged() {
        phase_name=$1
        log_path=$2
        shift 2
        : >"$log_path"
        started_at=$(date +%s)
        "$@" >"$log_path" 2>&1 &
        process_id=$!
        heartbeat_loop "$phase_name" "$process_id" "$log_path" "$started_at" &
        heartbeat_id=$!
        if wait "$process_id"; then
                status=0
        else
                status=$?
        fi
        kill "$heartbeat_id" 2>/dev/null || true
        wait "$heartbeat_id" 2>/dev/null || true
        finished_at=$(date +%s)
        printf 'portal_phase_end phase=%s elapsed_seconds=%s status=%s log_bytes=%s\n' \
                "$phase_name" "$((finished_at - started_at))" "$status" "$(wc -c <"$log_path")"
        return "$status"
}

mint_composition() {
        output_directory=$1
        server_address=$2
        log_path=$3
        set -- cargo run --quiet -p portal-compose -- mint \
                --output "$output_directory" \
                --composition-id installed-void-callback-proof \
                --portal-entropy "$portal_entropy"
        for index in $(seq 0 15); do
                server_id=$(printf 'board-%02d' "$index")
                set -- "$@" --board-server "$server_id" "$server_address" "$board_server_name"
        done
        set -- "$@" \
                --entrypoint desktop desktop "$host_target" \
                --entrypoint rescue uefi-initramfs "$rescue_target"
        "$@" >"$log_path" 2>&1
        cargo run --quiet -p portal-compose -- verify --composition "$output_directory" >>"$log_path" 2>&1
}

board_pid=
qemu_pid=
operator_pid=
qemu_started_at=
recovery_loop=
recovery_offset=
cleanup() {
        for process_id in "$operator_pid" "$qemu_pid" "$board_pid"; do
                if [ -n "$process_id" ] && kill -0 "$process_id" 2>/dev/null; then
                        kill "$process_id" 2>/dev/null || true
                fi
        done
        if [ -n "$recovery_loop" ]; then
                losetup --detach "$recovery_loop" 2>/dev/null || true
        fi
}
trap cleanup EXIT INT TERM

require_file "$kernel"
require_file "$kernel_config"
require_file "$void_image"
command -v cargo >/dev/null 2>&1 || {
        echo "required command is missing: cargo" >&2
        exit 1
}
for command_name in grep losetup mcopy sgdisk; do
        command -v "$command_name" >/dev/null 2>&1 || {
                echo "required command is missing: $command_name" >&2
                exit 1
        }
done

rm -rf "$work_directory" "$package_work"
mkdir -p "$work_directory"

if [ "$build_binaries" = 1 ]; then
        echo "portal_proof_phase=build"
        run_logged build "$build_log" cargo build --release \
                -p portal-desktop --bin portal-desktop \
                -p portal-rescue --bins --target "$host_target"
        run_logged build-musl "$musl_build_log" cargo build --release \
                -p portal-rescue --bins --target "$rescue_target"
else
        echo "portal_proof_phase=build skipped=1"
fi

require_executable "$desktop_binary"
require_executable "$target_binary"
require_file "$endpoint_binary"
require_file "$supervisor_binary"

echo "portal_proof_phase=board"
"$desktop_binary" board "$board_listen" "$board_certificate" >"$board_log" 2>&1 &
board_pid=$!
wait_for_file "$board_certificate" "$board_pid" "$board_log"

if [ -z "$portal_entropy" ]; then
        portal_entropy=$(od -An -N32 -tx1 /dev/urandom | tr -d '[:space:]')
fi
if [ "${#portal_entropy}" -ne 64 ]; then
        echo "PORTAL_VOID_HANDOFF_ENTROPY must encode exactly 32 bytes" >&2
        exit 2
fi

echo "portal_proof_phase=composition"
mint_composition "$composition" "$board_address" "$composition_log"
mint_composition "$operator_composition" "$operator_board_address" "$operator_composition_log"

echo "portal_proof_phase=package"
run_logged package "$package_log" env \
        PORTAL_TARGET_BINARY="$target_binary" \
        PORTAL_AGENT_TARGET_BINARY="$target_binary" \
        PORTAL_ENDPOINT_BINARY="$endpoint_binary" \
        PORTAL_VOID_IMAGE="$void_image" \
        PORTAL_COMPOSITION="$composition" \
        PORTAL_BOARD_CERTIFICATE="$board_certificate" \
        PORTAL_AGENT_ANNOUNCE="$agent_announce" \
        PORTAL_PACKAGE_WORK="$package_work" \
        sh "$repo_root/portal-rescue/build-void-portal-package.sh" "$package_repository"

echo "portal_proof_phase=image"
run_logged image "$image_log" env \
        PORTAL_TARGET_BINARY="$target_binary" \
        PORTAL_VOID_IMAGE="$void_image" \
        PORTAL_VOID_PACKAGE_REPOSITORY="$package_repository" \
        PORTAL_ENDPOINT_BINARY="$endpoint_binary" \
        PORTAL_SUPERVISOR_BINARY="$supervisor_binary" \
        PORTAL_KERNEL="$kernel" \
        PORTAL_KERNEL_CONFIG="$kernel_config" \
        PORTAL_COMPOSITION="$composition" \
        PORTAL_BOARD_CERTIFICATE="$board_certificate" \
        PORTAL_TARGET_IMAGE_SIZE="$target_image_size" \
        PORTAL_REQUIRE_FIRMWARE=0 \
        PORTAL_VOID_HANDOFF=1 \
        PORTAL_RESCUE_ANNOUNCE="$agent_announce" \
        sh "$repo_root/portal-rescue/build-installed-void-target-image.sh" "$image_directory"
require_file "$target_image"
recovery_start=$(sgdisk -i 2 "$target_image" | sed -n 's/^First sector: \([0-9][0-9]*\).*/\1/p')
if [ -z "$recovery_start" ]; then
        echo "could not determine PORTAL-RECOVERY start sector" >&2
        exit 1
fi
recovery_offset=$((recovery_start * 512))

read_completion_journal() {
        rm -f "$completion_journal"
        recovery_loop=$(losetup --find --show --offset "$recovery_offset" "$target_image")
        if mcopy -i "$recovery_loop" ::/handoff.journal "$completion_journal" 2>/dev/null; then
                status=0
        else
                status=1
        fi
        losetup --detach "$recovery_loop" 2>/dev/null || true
        recovery_loop=
        return "$status"
}

echo "portal_proof_phase=qemu"
QEMU_PROMISES='Welcome to Void!' \
QEMU_MEMORY="$qemu_memory" \
QEMU_TIMEOUT="$qemu_timeout" \
QEMU_KEEP_RUNNING=1 \
QEMU_NIC="user,model=virtio-net-pci,hostfwd=udp::$agent_forward_port-:4545" \
QEMU_SERIAL_LOG="$serial_log" \
sh "$repo_root/portal-rescue/run-qemu.sh" "$target_image" >"$qemu_log" 2>&1 &
qemu_pid=$!
qemu_started_at=$(date +%s)

"$desktop_binary" operator \
        --board-certificate "$board_certificate" \
        --composition "$operator_composition" \
        --complete >"$operator_log" 2>&1 &
operator_pid=$!

deadline=$(( $(date +%s) + proof_timeout ))
next_heartbeat=$(( $(date +%s) + heartbeat_seconds ))
while kill -0 "$operator_pid" 2>/dev/null; do
        if ! kill -0 "$qemu_pid" 2>/dev/null; then
                cat "$qemu_log" "$operator_log" >&2 || true
                echo "QEMU exited before the operator completed" >&2
                exit 1
        fi
        if [ "$(date +%s)" -ge "$deadline" ]; then
                cat "$qemu_log" "$operator_log" >&2 || true
                echo "timed out waiting for the Portal operator callback" >&2
                exit 124
        fi
        now=$(date +%s)
        if [ "$now" -ge "$next_heartbeat" ]; then
                printf 'portal_heartbeat phase=qemu elapsed_seconds=%s qemu_pid=%s operator_pid=%s serial_bytes=%s operator_log_bytes=%s\n' \
                        "$((now - qemu_started_at))" "$qemu_pid" "$operator_pid" \
                        "$(wc -c <"$serial_log")" "$(wc -c <"$operator_log")"
                next_heartbeat=$((now + heartbeat_seconds))
        fi
        sleep 1
done
if ! wait "$operator_pid"; then
        cat "$qemu_log" "$operator_log" >&2 || true
        echo "Portal operator callback failed" >&2
        exit 1
fi
operator_pid=

grep -F -q 'PORTAL_VOID_FIRST_BOOT=complete' "$operator_log"
completion_deadline=$(( $(date +%s) + proof_timeout ))
while :; do
        if read_completion_journal && grep -F -q 'state=complete' "$completion_journal"; then
                break
        fi
        if [ "$(date +%s)" -ge "$completion_deadline" ]; then
                cat "$operator_log" "$image_log" >&2 || true
                echo "timed out waiting for durable complete journal state" >&2
                exit 124
        fi
        sleep 1
done
grep -F -q 'Welcome to Void!' "$serial_log"
grep -F -q 'runit: enter stage: /etc/runit/1' "$serial_log"
kill "$qemu_pid" 2>/dev/null || true
wait "$qemu_pid" 2>/dev/null || true
qemu_pid=

echo "installed_void_callback_qemu_proof=ok"
echo "target_image=$target_image"
echo "composition=$composition"
echo "package_repository=$package_repository"
echo "board_log=$board_log"
echo "operator_log=$operator_log"
echo "serial_log=$serial_log"
echo "completion_journal=$completion_journal"