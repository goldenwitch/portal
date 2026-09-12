#!/bin/sh
set -eu

data_mount=/mnt/void-data
if [ ! -d "$data_mount" ]; then
    echo "Missing $data_mount. Run void-userspace-setup.sh first." >&2
    exit 1
fi

timestamp=$(date -u +%Y%m%dT%H%M%SZ 2>/dev/null || echo unknown)
report_dir="$data_mount/troubleshooting"
report="$report_dir/boot-$timestamp.txt"
mkdir -p "$report_dir"

run_command() {
    name=$1
    shift
    printf '\n$ %s' "$name"
    for argument in "$@"; do
        printf ' %s' "$argument"
    done
    printf '\n'
    "$@" 2>&1 || true
}

{
    printf 'Void live diagnostics\n'
    printf 'UTC: %s\n' "$timestamp"
    run_command 'uname -a' uname -a
    run_command 'id' id
    run_command 'cat /proc/cmdline' cat /proc/cmdline
    run_command 'lsblk -f' lsblk -f
    run_command 'findmnt' findmnt
    run_command 'dmesg | tail -n 200' sh -c 'dmesg 2>&1 | tail -n 200'
    run_command 'lspci -nnk' lspci -nnk
    run_command 'ps' ps
    if command -v sv >/dev/null 2>&1; then
        run_command 'sv status /var/service/*' sh -c 'sv status /var/service/*'
    fi
} > "$report"

cat "$report"
printf '\nDiagnostic report: %s\n' "$report"
