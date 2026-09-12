#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
    echo 'Run this setup as root.' >&2
    exit 1
fi

data_device=/dev/disk/by-label/VOID_DATA
data_mount=/mnt/void-data

if [ ! -b "$data_device" ] && command -v blkid >/dev/null 2>&1; then
    data_device=$(blkid -L VOID_DATA 2>/dev/null || true)
fi

if [ ! -b "$data_device" ]; then
    echo "Missing $data_device. The writable userspace partition is unavailable." >&2
    exit 1
fi

mkdir -p "$data_mount"
if ! mountpoint -q "$data_mount"; then
    mount "$data_device" "$data_mount"
fi
if ! mountpoint -q "$data_mount"; then
    echo "VOID_DATA did not mount at $data_mount." >&2
    exit 1
fi

mkdir -p \
    "$data_mount/home" \
    "$data_mount/root" \
    "$data_mount/var" \
    "$data_mount/opt" \
    "$data_mount/work"

printf 'Writable Void userspace mounted at %s\n' "$data_mount"