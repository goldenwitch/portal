#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
kernel_version=${PORTAL_KERNEL_VERSION:-7.2.5}
kernel_cache=${PORTAL_KERNEL_CACHE:-/tmp/portal-kernel-cache}
source_directory="$kernel_cache/linux-$kernel_version"
archive_path="$kernel_cache/linux-$kernel_version.tar.xz"
build_directory=${PORTAL_KERNEL_BUILD:-/tmp/portal-kernel-minimal-build}
output_directory=${1:-"$repo_root/target/portal-kernel-minimal"}
jobs=${PORTAL_KERNEL_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

for command_name in curl tar xz make gcc bc perl; do
	require_command "$command_name"
done

mkdir -p "$kernel_cache"
if [ ! -d "$source_directory" ]; then
	if [ ! -f "$archive_path" ]; then
		curl --fail --location --retry 5 \
			"https://cdn.kernel.org/pub/linux/kernel/v7.x/linux-$kernel_version.tar.xz" \
			-o "$archive_path"
	fi
	tar -xJf "$archive_path" -C "$kernel_cache"
fi

if [ -e "$output_directory" ]; then
	echo "output already exists: $output_directory" >&2
	exit 1
fi
mkdir -p "$output_directory"
rm -rf "$build_directory"
mkdir -p "$build_directory"

make -C "$source_directory" O="$build_directory" tinyconfig

for option in \
	64BIT X86_64 MMU \
	BLK_DEV_INITRD BLOCK RD_GZIP BINFMT_ELF BINFMT_SCRIPT DEVTMPFS DEVTMPFS_MOUNT PROC_FS SYSFS TMPFS PRINTK \
	BLK_DEV_NVME ATA SATA_AHCI SCSI BLK_DEV_SD VIRTIO_BLK USB_STORAGE MMC MMC_BLOCK \
	PARTITION_ADVANCED EFI_PARTITION BLK_DEV_LOOP FAT_FS VFAT_FS NLS_CODEPAGE_437 NLS_ISO8859_1 \
	TTY VT VT_CONSOLE VT_HW_CONSOLE_BINDING VGA_CONSOLE UNIX98_PTYS EPOLL EVENTFD TIMERFD SIGNALFD FUTEX \
	FB FRAMEBUFFER_CONSOLE FB_EFI FB_SIMPLE DRM DRM_KMS_HELPER DRM_SIMPLEDRM EFI EFI_STUB \
	SERIAL_8250 SERIAL_8250_CONSOLE SERIAL_8250_PNP \
	INPUT INPUT_EVDEV INPUT_KEYBOARD KEYBOARD_ATKBD \
	HID HID_GENERIC USB_SUPPORT USB USB_HID \
	USB_XHCI_HCD USB_EHCI_HCD USB_OHCI_HCD USB_UHCI_HCD \
	PCI PCI_MSI PM PM_SLEEP SUSPEND ACPI \
	NET PACKET UNIX INET IPV6 NETDEVICES ETHERNET MII PHYLIB \
	VIRTIO_MENU VIRTIO VIRTIO_PCI VIRTIO_NET \
	E1000 E1000E IGB IGC R8169 \
	USB_NET_DRIVERS USB_USBNET USB_RTL8152 USB_NET_CDCETHER USB_NET_CDC_NCM USB_NET_AX8817X \
	FW_LOADER RANDOM_TRUST_CPU HW_RANDOM HW_RANDOM_VIRTIO; do
	"$source_directory/scripts/config" --file "$build_directory/.config" --enable "$option"
done

make -C "$source_directory" O="$build_directory" olddefconfig
make -C "$source_directory" O="$build_directory" -j"$jobs" bzImage

cp "$build_directory/arch/x86/boot/bzImage" "$output_directory/vmlinuz"
cp "$build_directory/.config" "$output_directory/config"
(cd "$output_directory" && sha256sum vmlinuz config) > "$output_directory/SHA256SUMS"

echo "Portal minimal kernel created: $output_directory/vmlinuz"
ls -lh "$output_directory/vmlinuz"