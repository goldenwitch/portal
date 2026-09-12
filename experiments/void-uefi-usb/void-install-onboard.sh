#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
    echo 'Run this installer as root.' >&2
    exit 1
fi

if [ "$#" -ne 1 ]; then
    echo "Usage: $0 /dev/nvme0n1" >&2
    exit 2
fi

target=$1
case "$target" in
    /dev/nvme[0-9]*n[0-9]|/dev/sd[a-z]*|/dev/vd[a-z]*|/dev/mmcblk[0-9]*) ;;
    *)
        echo "Refusing unexpected whole-disk path: $target" >&2
        exit 2
        ;;
esac

if [ ! -b "$target" ]; then
    echo "Target is not a block device: $target" >&2
    exit 1
fi

if [ "$(lsblk -dnro TYPE "$target")" != 'disk' ]; then
    echo "Target is not a whole disk: $target" >&2
    exit 1
fi

removable=$(lsblk -dnro RM "$target" | tr -d ' ')
if [ "$removable" != '0' ]; then
    echo "Refusing removable target: $target" >&2
    exit 1
fi

transport=$(lsblk -dnro TRAN "$target" | tr -d ' ')
if [ "$transport" = 'usb' ]; then
    echo "Refusing USB target: $target" >&2
    exit 1
fi

if lsblk -nrpo MOUNTPOINT "$target" | grep -q '[^[:space:]]'; then
    echo "Target has mounted children; unmount them before installation: $target" >&2
    exit 1
fi

for node in $(lsblk -nrpo NAME "$target"); do
    node_name=${node##*/}
    if find "/sys/class/block/$node_name/holders" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null | grep -q .; then
        echo "Target has active device-mapper/RAID holders: $node" >&2
        exit 1
    fi
    if swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq "$node"; then
        echo "Target has active swap: $node" >&2
        exit 1
    fi
done

if ! command -v void-installer >/dev/null 2>&1; then
    echo 'void-installer is not available in this live environment.' >&2
    exit 1
fi

lsblk -o NAME,MODEL,SIZE,TYPE,FSTYPE,MOUNTPOINTS "$target"
printf 'This will let void-installer repartition and install to %s. Type the exact path to continue: ' "$target"
IFS= read -r confirmation
if [ "$confirmation" != "$target" ]; then
    echo 'Target confirmation did not match; nothing was changed.' >&2
    exit 1
fi

cat <<'EOF'
Starting void-installer.
Recommended installer choices:
  Source: Local
  Partition: GPT with an EFI System Partition
  Bootloader: install GRUB to the selected onboard disk
    Disk: select the exact path confirmed above; void-installer will ask again
EOF

exec void-installer
