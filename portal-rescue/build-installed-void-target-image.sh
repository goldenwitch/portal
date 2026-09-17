#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void live ISO}
package_repository=${PORTAL_VOID_PACKAGE_REPOSITORY:?PORTAL_VOID_PACKAGE_REPOSITORY must point to the local XBPS repository}
portal_binary=${PORTAL_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"}
supervisor_binary=${PORTAL_SUPERVISOR_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-supervisor"}
target_binary=${PORTAL_TARGET_BINARY:-"$repo_root/target/x86_64-unknown-linux-gnu/release/portal-target"}
kernel_path=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the Portal recovery kernel}
kernel_config=${PORTAL_KERNEL_CONFIG:-"$(dirname -- "$kernel_path")/config"}
composition_path=${PORTAL_COMPOSITION:?PORTAL_COMPOSITION must point to the Portal recovery composition}
board_certificate_path=${PORTAL_BOARD_CERTIFICATE:-}
output_directory=${1:-"$repo_root/target/portal-installed-void-image"}
target_image="$output_directory/portal-installed-void.img"
target_image_size=${PORTAL_TARGET_IMAGE_SIZE:-8G}
firmware_root=${PORTAL_FIRMWARE_ROOT:-/lib/firmware}
void_handoff=${PORTAL_VOID_HANDOFF:-0}
rescue_announce=${PORTAL_RESCUE_ANNOUNCE:-}
initial_handoff_state=${PORTAL_INITIAL_HANDOFF_STATE:-void-handoff-armed}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}
for command_name in blkid blockdev chroot dd losetup mcopy mmd mkfs.ext4 mkfs.fat mount sgdisk truncate umount unsquashfs; do
	require_command "$command_name"
done
for input_path in "$void_image" "$portal_binary" "$supervisor_binary" "$target_binary" "$kernel_path" "$kernel_config" \
	"$composition_path/composition.json" "$composition_path/composition.sha256"; do
	if [ ! -f "$input_path" ]; then
		echo "required installed-void input is missing: $input_path" >&2
		exit 1
	fi
done
if [ ! -d "$package_repository" ]; then
	echo "XBPS package repository is missing: $package_repository" >&2
	exit 1
fi
if [ -n "$board_certificate_path" ] && [ ! -f "$board_certificate_path" ]; then
	echo "configured board certificate is missing: $board_certificate_path" >&2
	exit 1
fi
if [ -e "$output_directory" ]; then
	echo "installed-void output already exists: $output_directory" >&2
	exit 1
fi
mkdir -p "$output_directory"

work_directory=${PORTAL_INSTALLED_VOID_WORK:-$(mktemp -d /root/portal-installed-void.XXXXXX)}
work_owned=${PORTAL_INSTALLED_VOID_WORK:+0}
work_owned=${work_owned:-1}
iso_mount="$work_directory/iso"
squash_directory="$work_directory/squash"
source_root="$work_directory/source-root"
void_root="$work_directory/void-root"
recovery_tree="$work_directory/recovery-tree"
package_cache="$void_root/var/cache/portal-packages"
mkdir -p "$iso_mount" "$squash_directory" "$source_root" "$void_root"
cleanup() {
	umount "$void_root" 2>/dev/null || true
	umount "$source_root" 2>/dev/null || true
	umount "$iso_mount" 2>/dev/null || true
	if [ -n "${image_loop:-}" ]; then
		losetup --detach "$image_loop" 2>/dev/null || true
	fi
	if [ "$work_owned" = 1 ]; then
		rm -rf "$work_directory"
	fi
}
trap cleanup EXIT INT TERM

mount -o loop,ro -t iso9660 "$void_image" "$iso_mount"
unsquashfs -d "$squash_directory" "$iso_mount/LiveOS/squashfs.img" >/dev/null
mount -o loop,ro -t ext3 "$squash_directory/LiveOS/ext3fs.img" "$source_root"

void_kernel=$(find "$source_root/boot" -maxdepth 1 -type f -name 'vmlinuz-*' | sort | tail -n 1)
void_initrd=$(find "$source_root/boot" -maxdepth 1 -type f -name 'initramfs-*.img' | sort | tail -n 1)
if [ -z "$void_kernel" ] || [ -z "$void_initrd" ]; then
	echo "Void root does not contain a versioned kernel and initramfs" >&2
	exit 1
fi
void_kernel_name=${void_kernel#"$source_root"}
void_initrd_name=${void_initrd#"$source_root"}

truncate -s "$target_image_size" "$target_image"
sgdisk --clear \
	--new=1:2048:+512M \
	--typecode=1:EF00 \
	--change-name=1:PORTAL-ESP \
	--new=2:0:+256M \
	--typecode=2:8300 \
	--change-name=2:PORTAL-RECOVERY \
	--new=3:0:0 \
	--typecode=3:8300 \
	--change-name=3:VOID \
	"$target_image" >/dev/null
image_loop=$(losetup --find --show --partscan "$target_image")
esp_partition="${image_loop}p1"
recovery_partition="${image_loop}p2"
void_partition="${image_loop}p3"
for _attempt in 1 2 3 4 5 6 7 8 9 10; do
	[ -b "$esp_partition" ] && [ -b "$recovery_partition" ] && [ -b "$void_partition" ] && break
	sleep 1
done
for partition in "$esp_partition" "$recovery_partition" "$void_partition"; do
	if [ ! -b "$partition" ]; then
		echo "installed-void GPT partition did not appear: $partition" >&2
		exit 1
	fi
done
mkfs.fat -F 32 -n PORTALESP "$esp_partition" >/dev/null
mkfs.fat -F 32 -n PORTALREC "$recovery_partition" >/dev/null
mkfs.ext4 -F -L VOIDROOT "$void_partition" >/dev/null
mount "$void_partition" "$void_root"

cp -a "$source_root"/. "$void_root"/
mkdir -p "$package_cache"
cp -a "$package_repository"/. "$package_cache"/
chroot "$void_root" /usr/bin/xbps-install -r / -y -R /var/cache/portal-packages portal-agent
rm -rf "$package_cache"

partuuid=$(blkid -s PARTUUID -o value "$void_partition")
target_grub_config="$output_directory/target-grub.cfg"
sed 's/console=tty0/console=tty0 portal.recovery.device=auto/' \
	"$repo_root/portal-rescue/boot/grub.cfg" > "$target_grub_config"
cat >> "$target_grub_config" <<EOF

insmod ext2
menuentry "Installed Void handoff" {
	set gfxpayload=text
	linux (hd0,gpt3)$void_kernel_name root=PARTUUID=$partuuid ro init=/sbin/init \
		console=ttyS0 portal.handoff=1
	initrd (hd0,gpt3)$void_initrd_name
}
EOF
if [ "$void_handoff" = 1 ]; then
	sed -i 's/^set default=0.*/set default=1/' "$target_grub_config"
fi

PORTAL_BINARY="$portal_binary" \
PORTAL_SUPERVISOR_BINARY="$supervisor_binary" \
PORTAL_KERNEL="$kernel_path" \
PORTAL_KERNEL_CONFIG="$kernel_config" \
PORTAL_COMPOSITION="$composition_path" \
PORTAL_BOARD_CERTIFICATE="$board_certificate_path" \
PORTAL_FIRMWARE_ROOT="$firmware_root" \
PORTAL_BUSYBOX="${PORTAL_BUSYBOX:-}" \
PORTAL_REQUIRE_FIRMWARE="${PORTAL_REQUIRE_FIRMWARE:-1}" \
PORTAL_TARGET_RECOVERY=1 \
PORTAL_GRUB_CONFIG="$target_grub_config" \
PORTAL_RESCUE_ANNOUNCE="$rescue_announce" \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$recovery_tree"

for directory in EFI EFI/BOOT boot boot/grub portal; do
	mmd -i "$esp_partition" "::/$directory"
done
mcopy -i "$esp_partition" "$recovery_tree/EFI/BOOT/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp_partition" "$recovery_tree/boot/grub/grub.cfg" ::/boot/grub/grub.cfg
mcopy -i "$esp_partition" "$recovery_tree/boot/vmlinuz" ::/boot/vmlinuz
mcopy -i "$esp_partition" "$recovery_tree/boot/initramfs" ::/boot/initramfs
mcopy -i "$esp_partition" "$recovery_tree/portal/portal-rescue" ::/portal/portal-rescue

void_image_bytes=$(wc -c < "$void_image")
void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')
portal_package="portal-agent-0.1.0_1"
portal_package_sha256=$(sha256sum "$package_repository/portal-agent-0.1.0_1.x86_64.xbps" | awk '{print $1}')
"$target_binary" write-metadata \
	--layout-manifest "$work_directory/layout.manifest" \
	--handoff-journal "$work_directory/handoff.journal" \
	--target-image "$target_image" \
	--void-image "$void_image" \
	--void-image-bytes "$void_image_bytes" \
	--void-image-sha256 "$void_image_sha256" \
	--state "$initial_handoff_state" \
	--void-root installed-from-live-root \
	--portal-package "$portal_package" \
	--portal-package-sha256 "$portal_package_sha256"
mcopy -i "$recovery_partition" "$work_directory/handoff.journal" ::/handoff.journal
mcopy -i "$recovery_partition" "$work_directory/layout.manifest" ::/layout.manifest

cat > "$output_directory/artifact-manifest.txt" <<EOF
portal_installed_void_artifact_manifest=1
image=$target_image
image_bytes=$(wc -c < "$target_image")
image_sha256=$(sha256sum "$target_image" | awk '{print $1}')
void_image=$void_image
void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')
void_root=installed-from-live-root
portal_package=$portal_package
portal_package_sha256=$portal_package_sha256
handoff_state=$initial_handoff_state
EOF

echo "portal_installed_void_image=$target_image"
echo "portal_installed_void_manifest=$output_directory/artifact-manifest.txt"
