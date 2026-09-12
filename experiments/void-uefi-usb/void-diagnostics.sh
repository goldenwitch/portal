#!/bin/sh
set -eu

data_mount=/mnt/void-data
if [ ! -d "$data_mount" ] || ! mountpoint -q "$data_mount"; then
    echo "$data_mount is not mounted. Run void-userspace-setup.sh first." >&2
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
    run_command 'ls -la /dev/dri' ls -la /dev/dri
    run_command 'dmesg graphics filter' sh -c 'dmesg 2>&1 | grep -Ei "drm|amdgpu|i915|xe|nouveau|nvidia|simpledrm|fbcon|edid|modeset|firmware" | tail -n 200'
    run_command 'DRM connector status' sh -c 'for status in /sys/class/drm/card*/status; do [ -e "$status" ] || continue; printf "%s: " "$status"; cat "$status"; done'
    run_command 'display processes' sh -c 'ps aux 2>&1 | grep -E "Xorg|Xwayland|wayland|sway|startx|lightdm|slim|lxdm|sddm|gdm|xfce" | grep -v grep || true'
    run_command 'ps' ps
    if command -v sv >/dev/null 2>&1; then
        run_command 'sv status /var/service/*' sh -c 'sv status /var/service/*'
    fi
} > "$report"

cat "$report"
printf '\nDiagnostic report: %s\n' "$report"
