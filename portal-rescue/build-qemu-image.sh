#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
portal_binary=${PORTAL_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"}
supervisor_binary=${PORTAL_SUPERVISOR_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-supervisor"}
kernel_path=${PORTAL_KERNEL:-"$(find /boot -maxdepth 1 -type f -name 'vmlinuz-*' | sort -V | tail -n 1)"}
output_directory=${1:-"$repo_root/target/portal-rescue-qemu"}
composition_path=${PORTAL_COMPOSITION:-"$repo_root/target/portal-composition"}
board_certificate_path=${PORTAL_BOARD_CERTIFICATE:-}
grub_config=${PORTAL_GRUB_CONFIG:-"$repo_root/portal-rescue/boot/grub.cfg"}
rescue_listen=${PORTAL_RESCUE_LISTEN:-0.0.0.0:4545}
rescue_announce=${PORTAL_RESCUE_ANNOUNCE:-}
firmware_root=${PORTAL_FIRMWARE_ROOT:-/lib/firmware}
busybox_binary=${PORTAL_BUSYBOX:-$(command -v busybox || true)}
require_firmware=${PORTAL_REQUIRE_FIRMWARE:-0}
boot_proof_only=${PORTAL_BOOT_PROOF_ONLY:-0}
session_proof_only=${PORTAL_SESSION_PROOF_ONLY:-0}
reboot_proof_only=${PORTAL_REBOOT_PROOF_ONLY:-0}
target_recovery=${PORTAL_TARGET_RECOVERY:-0}
rescue_accept_wait_seconds=${PORTAL_RESCUE_ACCEPT_WAIT_SECONDS:-60}
network_wait_seconds=${PORTAL_NETWORK_WAIT_SECONDS:-120}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

for command_name in cpio grub-mkstandalone ldd losetup mcopy mmd mkfs.fat sgdisk; do
	require_command "$command_name"
done

for input_path in "$portal_binary" "$supervisor_binary" "$kernel_path"; do
	if [ ! -f "$input_path" ]; then
		echo "required input is missing: $input_path" >&2
		exit 1
	fi
done
if [ ! -f "$busybox_binary" ]; then
	echo "static BusyBox binary is missing: ${busybox_binary:-unset}" >&2
	exit 1
fi
busybox_linkage=$(ldd "$busybox_binary" 2>&1 || true)
case "$busybox_linkage" in
	*"not a dynamic executable"*) ;;
	*)
		echo "BusyBox must be statically linked for the initramfs: $busybox_binary" >&2
		printf '%s\n' "$busybox_linkage" >&2
		exit 1
		;;
esac

for input_path in "$composition_path/composition.json" "$composition_path/composition.sha256"; do
	if [ ! -f "$input_path" ]; then
		echo "required network rescue input is missing: $input_path" >&2
		exit 1
	fi
done
if [ -n "$board_certificate_path" ] && [ ! -f "$board_certificate_path" ]; then
	echo "configured board certificate is missing: $board_certificate_path" >&2
	exit 1
fi

if [ -e "$output_directory" ]; then
	echo "output already exists: $output_directory" >&2
	exit 1
fi

mkdir -p "$output_directory/EFI/BOOT" "$output_directory/boot/grub" "$output_directory/portal"
cp "$kernel_path" "$output_directory/boot/vmlinuz"
cp "$portal_binary" "$output_directory/portal/portal-rescue"
cp "$grub_config" "$output_directory/boot/grub/grub.cfg"

grub-mkstandalone \
	-O x86_64-efi \
	-o "$output_directory/EFI/BOOT/BOOTX64.EFI" \
	"boot/grub/grub.cfg=$grub_config"

initramfs_root=$(mktemp -d)
cleanup() {
	rm -rf "$initramfs_root"
}
trap cleanup EXIT INT TERM

mkdir -p "$initramfs_root/bin" "$initramfs_root/dev" "$initramfs_root/proc" \
	"$initramfs_root/sys" "$initramfs_root/tmp" "$initramfs_root/portal"
cp "$busybox_binary" "$initramfs_root/bin/busybox"
ln -s busybox "$initramfs_root/bin/sh"
for applet in blockdev cat mkdir mount poweroff reboot ifconfig route udhcpc dmesg; do
	ln -s busybox "$initramfs_root/bin/$applet"
done
if [ -d "$firmware_root/rtl_nic" ]; then
	command -v zstd >/dev/null 2>&1 || {
		echo "required command is missing: zstd (needed to unpack Realtek firmware)" >&2
		exit 1
	}
	mkdir -p "$initramfs_root/lib/firmware/rtl_nic"
	for firmware_path in "$firmware_root"/rtl_nic/*; do
		[ -f "$firmware_path" ] || continue
		firmware_name=${firmware_path##*/}
		case "$firmware_name" in
			*.zst)
				zstd --quiet --decompress --stdout "$firmware_path" \
					> "$initramfs_root/lib/firmware/rtl_nic/${firmware_name%.zst}"
				;;
			*)
				cp "$firmware_path" "$initramfs_root/lib/firmware/rtl_nic/$firmware_name"
				;;
		esac
	done
elif [ "$require_firmware" = 1 ]; then
	echo "required Realtek firmware directory is missing: $firmware_root/rtl_nic" >&2
	exit 1
fi
if [ -d "$initramfs_root/lib/firmware/rtl_nic" ]; then
	firmware_count=$(find "$initramfs_root/lib/firmware/rtl_nic" -type f | wc -l)
	echo "Portal initramfs includes rtl_nic firmware files: $firmware_count"
fi
cp "$portal_binary" "$initramfs_root/portal/portal-rescue"
cp "$supervisor_binary" "$initramfs_root/portal/portal-rescue-supervisor"
	mkdir -p "$initramfs_root/portal/composition"
	cp "$composition_path/composition.json" "$initramfs_root/portal/composition/composition.json"
	cp "$composition_path/composition.sha256" "$initramfs_root/portal/composition/composition.sha256"
	if [ -n "$board_certificate_path" ]; then
		cp "$board_certificate_path" "$initramfs_root/portal/board.der"
	fi
	cat > "$initramfs_root/portal/rescue.conf" <<EOF
PORTAL_RESCUE_LISTEN='$rescue_listen'
export PORTAL_BOARD_SOURCE_FILE='/tmp/portal-board-sources'
PORTAL_RESCUE_ANNOUNCE='$rescue_announce'
PORTAL_BOOT_PROOF_ONLY='$boot_proof_only'
PORTAL_SESSION_PROOF_ONLY='$session_proof_only'
PORTAL_REBOOT_PROOF_ONLY='$reboot_proof_only'
PORTAL_TARGET_RECOVERY='$target_recovery'
PORTAL_BOARD_CERTIFICATE_PRESENT='$([ -n "$board_certificate_path" ] && echo 1 || echo 0)'
PORTAL_RESCUE_ACCEPT_WAIT_SECONDS='$rescue_accept_wait_seconds'
PORTAL_NETWORK_WAIT_SECONDS='$network_wait_seconds'
EOF
	mkdir -p "$initramfs_root/etc/udhcpc"
	cat > "$initramfs_root/etc/udhcpc/default.script" <<'EOF'
#!/bin/sh

	portal_stage() {
		message=$1
		wrote_console=0
		for console in /dev/tty0 /dev/ttyS0; do
			[ -c "$console" ] || continue
			printf '%s\n' "$message" > "$console" 2>/dev/null || true
			wrote_console=1
		done
		[ "$wrote_console" -eq 1 ] || printf '%s\n' "$message"
	}

case "$1" in
	deconfig)
		ifconfig "$interface" 0.0.0.0
		: > "/tmp/portal-ip.$interface"
		portal_stage "PORTAL_DHCP_EVENT=deconfig interface=$interface"
		;;
	bound|renew)
		ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}"
		printf '%s\n' "$ip" > "/tmp/portal-ip.$interface"
		printf '%s\n' "$router" > "/tmp/portal-router.$interface"
		: > "/tmp/portal-dns.$interface"
		for nameserver in $dns; do
			echo "nameserver $nameserver" >> "/tmp/portal-dns.$interface"
		done
		portal_stage "PORTAL_DHCP_EVENT=$1 interface=$interface address=$ip router=${router:-none}"
		;;
esac
EOF
	chmod 0755 "$initramfs_root/etc/udhcpc/default.script"
	cat > "$initramfs_root/init" <<'EOF'
#!/bin/sh

portal_stage() {
	message=$1
	wrote_console=0
	for console in /dev/tty0 /dev/ttyS0; do
		[ -c "$console" ] || continue
		printf '%s\n' "$message" > "$console" 2>/dev/null || true
		wrote_console=1
	done
	[ "$wrote_console" -eq 1 ] || printf '%s\n' "$message"
}

mount -t devtmpfs dev /dev 2>/dev/null || true
portal_stage "PORTAL_INIT_ENTRY=1"
mount -t proc proc /proc
mount -t sysfs sysfs /sys
portal_stage "PORTAL_RECOVERY_SCAN=begin"
recovery_device=
for argument in $(cat /proc/cmdline); do
	case "$argument" in
		portal.recovery.device=*) recovery_device=${argument#*=} ;;
	esac
done
portal_stage "PORTAL_RECOVERY_DEVICE=${recovery_device:-auto}"
if [ "$recovery_device" = auto ] || [ -z "$recovery_device" ]; then
	recovery_devices="/dev/vda2 /dev/sda2 /dev/nvme0n1p2 /dev/mmcblk0p2"
else
	recovery_devices="$recovery_device"
fi
mkdir -p /portal/recovery
for recovery_candidate in $recovery_devices; do
	portal_stage "PORTAL_RECOVERY_TRY=$recovery_candidate"
	[ -b "$recovery_candidate" ] || continue
	if mount -t vfat -o ro "$recovery_candidate" /portal/recovery 2>/dev/null; then
		portal_stage "PORTAL_HANDOFF_MOUNT=$recovery_candidate"
		if [ -f /portal/recovery/handoff.journal ]; then
			while IFS='=' read -r key value; do
				if [ "$key" = state ]; then
					portal_stage "PORTAL_HANDOFF_STATE=$value"
				fi
			done < /portal/recovery/handoff.journal
		fi
		break
	fi
done
portal_stage "PORTAL_RECOVERY_SCAN=complete"
portal_stage "PORTAL_SUPERVISOR_EXEC=1"
exec /portal/portal-rescue-supervisor
EOF
chmod 0755 "$initramfs_root/init" "$initramfs_root/portal/portal-rescue" \
	"$initramfs_root/portal/portal-rescue-supervisor"
if [ "$(head -c 2 "$initramfs_root/init")" != '#!' ]; then
	echo "generated initramfs /init does not begin with a shebang" >&2
	exit 1
fi

(cd "$initramfs_root" && find . -print | cpio -o -H newc 2>/dev/null | gzip -9) \
	> "$output_directory/boot/initramfs"

image_path="$output_directory/portal-rescue.img"
truncate -s 256M "$image_path"
sgdisk --clear \
	--new=1:2048:0 \
	--typecode=1:EF00 \
	--change-name=1:PORTAL_EFI \
	"$image_path" >/dev/null

esp_loop=
cleanup_image_loop() {
	if [ -n "$esp_loop" ]; then
		losetup --detach "$esp_loop" 2>/dev/null || true
	fi
}
trap cleanup_image_loop EXIT INT TERM
esp_loop=$(losetup --find --show --partscan "$image_path")
esp_partition="${esp_loop}p1"
for _attempt in 1 2 3 4 5; do
	[ -b "$esp_partition" ] && break
	sleep 1
done
if [ ! -b "$esp_partition" ]; then
	echo "GPT EFI partition did not appear for $image_path" >&2
	exit 1
fi
mkfs.fat -F 32 -n PORTAL "$esp_partition" >/dev/null
for directory in EFI EFI/BOOT boot boot/grub portal; do
	mmd -i "$esp_partition" "::/$directory"
done
mcopy -i "$esp_partition" "$output_directory/EFI/BOOT/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp_partition" "$output_directory/boot/grub/grub.cfg" ::/boot/grub/grub.cfg
mcopy -i "$esp_partition" "$output_directory/boot/vmlinuz" ::/boot/vmlinuz
mcopy -i "$esp_partition" "$output_directory/boot/initramfs" ::/boot/initramfs
mcopy -i "$esp_partition" "$output_directory/portal/portal-rescue" ::/portal/portal-rescue

(cd "$output_directory" && sha256sum \
	EFI/BOOT/BOOTX64.EFI \
	boot/grub/grub.cfg \
	boot/vmlinuz \
	boot/initramfs \
	portal/portal-rescue \
	portal-rescue.img) > "$output_directory/SHA256SUMS"

echo "Portal QEMU image created: $image_path"