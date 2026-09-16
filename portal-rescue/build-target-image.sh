#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
portal_binary=${PORTAL_BINARY:-"$repo_root/target/$target/release/portal-rescue-endpoint"}
supervisor_binary=${PORTAL_SUPERVISOR_BINARY:-"$repo_root/target/$target/release/portal-rescue-supervisor"}
kernel_path=${PORTAL_KERNEL:?PORTAL_KERNEL must point to the Portal recovery kernel}
kernel_config=${PORTAL_KERNEL_CONFIG:-"$(dirname -- "$kernel_path")/config"}
composition_path=${PORTAL_COMPOSITION:?PORTAL_COMPOSITION must point to the Portal recovery composition}
board_certificate_path=${PORTAL_BOARD_CERTIFICATE:-}
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void payload image}
output_directory=${1:-"$repo_root/target/portal-target-image"}
target_image="$output_directory/portal-target.img"
recovery_tree="$output_directory/portal-recovery-tree"
target_image_size=${PORTAL_TARGET_IMAGE_SIZE:-2G}
handoff_state=${PORTAL_HANDOFF_STATE:-prepared}
void_handoff=${PORTAL_VOID_HANDOFF:-0}
firmware_root=${PORTAL_FIRMWARE_ROOT:-/lib/firmware}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

for command_name in blockdev dd losetup mcopy mmd mkfs.fat sgdisk truncate; do
	require_command "$command_name"
done

for input_path in "$portal_binary" "$supervisor_binary" "$kernel_path" "$kernel_config" \
	"$composition_path/composition.json" "$composition_path/composition.sha256" "$void_image"; do
	if [ ! -f "$input_path" ]; then
		echo "required target-image input is missing: $input_path" >&2
		exit 1
	fi
done
if [ -n "$board_certificate_path" ] && [ ! -f "$board_certificate_path" ]; then
	echo "configured board certificate is missing: $board_certificate_path" >&2
	exit 1
fi

if [ -e "$output_directory" ]; then
	echo "target-image output already exists: $output_directory" >&2
	exit 1
fi
mkdir -p "$output_directory"

target_grub_config="$output_directory/target-grub.cfg"
sed 's/console=tty0/console=tty0 portal.recovery.device=auto/' \
	"$repo_root/portal-rescue/boot/grub.cfg" > "$target_grub_config"
cat >> "$target_grub_config" <<'EOF'

insmod iso9660
menuentry "Void live handoff" {
	set gfxpayload=text
	linux (hd0,gpt3)/boot/vmlinuz root=live:CDLABEL=VOID_LIVE ro init=/sbin/init \
		rd.luks=0 rd.md=0 rd.dm=0 loglevel=4 gpt add_efi_memmap \
		vconsole.unicode=1 vconsole.keymap=us locale.LANG=en_US.UTF-8 \
		console=ttyS0 portal.handoff=1 rd.live.overlay.overlayfs=1
	initrd (hd0,gpt3)/boot/initrd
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
PORTAL_REQUIRE_FIRMWARE=1 \
PORTAL_TARGET_RECOVERY=1 \
PORTAL_GRUB_CONFIG="$target_grub_config" \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$recovery_tree"

truncate -s "$target_image_size" "$target_image"
sgdisk --clear \
	--new=1:2048:+512M \
	--typecode=1:EF00 \
	--change-name=1:PORTAL-ESP \
	--new=2:0:+64M \
	--typecode=2:8300 \
	--change-name=2:PORTAL-RECOVERY \
	--new=3:0:0 \
	--typecode=3:8300 \
	--change-name=3:VOID \
	"$target_image" >/dev/null

layout_manifest="$output_directory/layout-manifest.txt"
{
	echo "layout_version=portal-target-layout-v1"
	echo "target_image=$target_image"
	echo "partition.1.name=PORTAL-ESP"
	echo "partition.1.role=portal-boot"
	echo "partition.2.name=PORTAL-RECOVERY"
	echo "partition.2.role=portal-journal"
	echo "partition.3.name=VOID"
	echo "partition.3.role=void-payload"
	echo "void_image=$void_image"
	echo "void_image_bytes=$(wc -c < "$void_image")"
	echo "void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')"
	echo "--- sgdisk ---"
	sgdisk -p "$target_image"
} > "$layout_manifest"

handoff_journal="$output_directory/handoff.journal"
cat > "$handoff_journal" <<EOF
journal_version=1
state=$handoff_state
target_layout=portal-target-layout-v1
void_image_bytes=$(wc -c < "$void_image")
void_image_sha256=$(sha256sum "$void_image" | awk '{print $1}')
portal_recovery=installed
void_payload=staged
EOF

image_loop=
cleanup() {
	if [ -n "$image_loop" ]; then
		losetup --detach "$image_loop" 2>/dev/null || true
	fi
}
trap cleanup EXIT INT TERM
image_loop=$(losetup --find --show --partscan "$target_image")
esp_partition="${image_loop}p1"
recovery_partition="${image_loop}p2"
void_partition="${image_loop}p3"
for _attempt in 1 2 3 4 5 6 7 8 9 10; do
	[ -b "$esp_partition" ] && [ -b "$recovery_partition" ] && [ -b "$void_partition" ] && break
	sleep 1
done
if [ ! -b "$esp_partition" ] || [ ! -b "$recovery_partition" ] || [ ! -b "$void_partition" ]; then
	echo "target GPT partitions did not appear for $target_image" >&2
	exit 1
fi

mkfs.fat -F 32 -n PORTALESP "$esp_partition" >/dev/null
mkfs.fat -F 32 -n PORTALREC "$recovery_partition" >/dev/null
for directory in EFI EFI/BOOT boot boot/grub portal; do
	mmd -i "$esp_partition" "::/$directory"
done
mcopy -i "$esp_partition" "$recovery_tree/EFI/BOOT/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
mcopy -i "$esp_partition" "$recovery_tree/boot/grub/grub.cfg" ::/boot/grub/grub.cfg
mcopy -i "$esp_partition" "$recovery_tree/boot/vmlinuz" ::/boot/vmlinuz
mcopy -i "$esp_partition" "$recovery_tree/boot/initramfs" ::/boot/initramfs
mcopy -i "$esp_partition" "$recovery_tree/portal/portal-rescue" ::/portal/portal-rescue
mcopy -i "$recovery_partition" "$layout_manifest" ::/layout.manifest
mcopy -i "$recovery_partition" "$handoff_journal" ::/handoff.journal

void_capacity=$(blockdev --getsize64 "$void_partition")
void_bytes=$(wc -c < "$void_image")
if [ "$void_bytes" -gt "$void_capacity" ]; then
	echo "Void payload is $void_bytes bytes but VOID partition is $void_capacity bytes" >&2
	exit 1
fi
dd if="$void_image" of="$void_partition" bs=4M conv=fsync status=progress
sync

image_sha256=$(sha256sum "$target_image" | awk '{print $1}')
void_sha256=$(sha256sum "$void_image" | awk '{print $1}')
cat > "$output_directory/artifact-manifest.txt" <<EOF
portal_target_artifact_manifest=1
layout_manifest=$layout_manifest
layout_manifest_sha256=$(sha256sum "$layout_manifest" | awk '{print $1}')
handoff_journal=$handoff_journal
handoff_state=$handoff_state
image=$target_image
image_bytes=$(wc -c < "$target_image")
image_sha256=$image_sha256
void_image=$void_image
void_image_bytes=$void_bytes
void_image_sha256=$void_sha256
void_handoff=$void_handoff
portal_recovery_tree=$recovery_tree
portal_recovery_boot=PORTAL_TARGET_RECOVERY=1
EOF
printf 'target_image_sha256=%s\n' "$image_sha256"
printf 'void_image_sha256=%s\n' "$void_sha256"
echo "target_artifact_manifest=$output_directory/artifact-manifest.txt"
echo "portal_target_image=$target_image"
