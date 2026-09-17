#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
void_image=${PORTAL_VOID_IMAGE:-/mnt/d/git/linuximage/target/portal-void/void-live-x86_64-20250202-base.iso}
composition=${PORTAL_COMPOSITION:-/mnt/d/git/linuximage/target/portal-rescue-usb-5ec477d-pacing}
bootstrap_initramfs=${PORTAL_BOOTSTRAP_INITRAMFS:-/mnt/d/git/linuximage/target/portal-rescue-usb-admin-20260915/boot/initramfs}
kernel=${PORTAL_KERNEL:-/mnt/d/git/linuximage/target/portal-kernel-minimal-admin/vmlinuz}
kernel_config=${PORTAL_KERNEL_CONFIG:-/mnt/d/git/linuximage/target/portal-kernel-minimal-admin/config}
target_bytes=${PORTAL_TARGET_BYTES:-2000398934016}
target_model=${PORTAL_TARGET_MODEL:-CT2000E100SSD8}
target_serial=${PORTAL_TARGET_SERIAL:-2533EAEDED10}
source_revision=${PORTAL_SOURCE_REVISION:-unknown}
output_directory=${PORTAL_PHYSICAL_OUTPUT:-"$repo_root/target/portal-physical-artifacts"}
windows_output=${PORTAL_WINDOWS_OUTPUT:-/mnt/d/git/linuximage/target/portal-physical-artifacts}
work_directory=${PORTAL_PHYSICAL_WORK:-/tmp/portal-physical-artifacts}
staging_directory="$output_directory/staging"
package_repository="$output_directory/packages"
rescue_directory="$output_directory/rescue"
bootstrap_directory="$work_directory/bootstrap"
package_work="$work_directory/package-work"

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

require_file() {
	if [ ! -f "$1" ]; then
		echo "required file is missing: $1" >&2
		exit 1
	fi
}

for command_name in awk cargo cpio dd gzip mcopy sgdisk sha256sum stat unsquashfs; do
	require_command "$command_name"
done
for input_path in "$void_image" "$bootstrap_initramfs" "$kernel" "$kernel_config" \
	"$composition/composition.json" "$composition/composition.sha256"; do
	require_file "$input_path"
done

if [ -e "$output_directory" ]; then
	if [ "${PORTAL_CLEAN:-0}" = 1 ]; then
		rm -rf "$output_directory"
	else
		echo "output already exists: $output_directory (set PORTAL_CLEAN=1 to replace it)" >&2
		exit 1
	fi
fi
rm -rf "$work_directory"
mkdir -p "$output_directory" "$work_directory" "$bootstrap_directory"

echo "portal_physical_phase=bootstrap"
(cd "$bootstrap_directory" && gzip -dc "$bootstrap_initramfs" | cpio -id --quiet bin/busybox)
(cd "$bootstrap_directory" && gzip -dc "$bootstrap_initramfs" | cpio -id --quiet lib/firmware/rtl_nic/*)
busybox="$bootstrap_directory/bin/busybox"
firmware_root="$bootstrap_directory/lib/firmware"
require_file "$busybox"

echo "portal_physical_phase=build"
if [ "${PORTAL_BUILD_BINARIES:-1}" = 1 ]; then
	cargo build --release -p portal-desktop --bin portal-desktop -p portal-rescue --bins --target x86_64-unknown-linux-gnu
	cargo build --release -p portal-rescue --bins --target x86_64-unknown-linux-musl
fi
target_binary="$repo_root/target/x86_64-unknown-linux-gnu/release/portal-target"
endpoint_binary="$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"
supervisor_binary="$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-supervisor"
desktop_binary="$repo_root/target/x86_64-unknown-linux-gnu/release/portal-desktop"
require_file "$target_binary"
require_file "$endpoint_binary"
require_file "$supervisor_binary"
require_file "$desktop_binary"

echo "portal_physical_phase=rescue"
PORTAL_BINARY="$endpoint_binary" \
PORTAL_SUPERVISOR_BINARY="$supervisor_binary" \
PORTAL_KERNEL="$kernel" \
PORTAL_KERNEL_CONFIG="$kernel_config" \
PORTAL_COMPOSITION="$composition" \
PORTAL_FIRMWARE_ROOT="$firmware_root" \
PORTAL_BUSYBOX="$busybox" \
PORTAL_REQUIRE_FIRMWARE=1 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$rescue_directory"
require_file "$rescue_directory/portal-rescue.img"

echo "portal_physical_phase=partition-plan"
"$target_binary" plan-partitions --target-bytes "$target_bytes" --output "$output_directory/partition-plan.txt"

echo "portal_physical_phase=package"
PORTAL_TARGET_BINARY="$target_binary" \
PORTAL_AGENT_TARGET_BINARY="$target_binary" \
PORTAL_ENDPOINT_BINARY="$endpoint_binary" \
PORTAL_VOID_IMAGE="$void_image" \
PORTAL_COMPOSITION="$composition" \
PORTAL_PACKAGE_WORK="$package_work" \
sh "$repo_root/portal-rescue/build-void-portal-package.sh" "$package_repository"

echo "portal_physical_phase=staging"
PORTAL_TARGET_BINARY="$target_binary" \
PORTAL_VOID_IMAGE="$void_image" \
PORTAL_VOID_PACKAGE_REPOSITORY="$package_repository" \
PORTAL_ENDPOINT_BINARY="$endpoint_binary" \
PORTAL_SUPERVISOR_BINARY="$supervisor_binary" \
PORTAL_KERNEL="$kernel" \
PORTAL_KERNEL_CONFIG="$kernel_config" \
PORTAL_COMPOSITION="$composition" \
PORTAL_FIRMWARE_ROOT="$firmware_root" \
PORTAL_BUSYBOX="$busybox" \
PORTAL_TARGET_IMAGE_SIZE=4G \
PORTAL_INITIAL_HANDOFF_STATE=verified \
PORTAL_VOID_HANDOFF=0 \
PORTAL_REQUIRE_FIRMWARE=1 \
sh "$repo_root/portal-rescue/build-installed-void-target-image.sh" "$staging_directory"

staging_image="$staging_directory/portal-installed-void.img"
require_file "$staging_image"

partition_start() {
	sgdisk -i "$1" "$staging_image" | sed -n 's/^First sector: \([0-9][0-9]*\).*/\1/p'
}

partition_end() {
	sgdisk -i "$1" "$staging_image" | sed -n 's/^Last sector: \([0-9][0-9]*\).*/\1/p'
}

extract_partition() {
	partition_number=$1
	name=$2
	start=$(partition_start "$partition_number")
	end=$(partition_end "$partition_number")
	if [ -z "$start" ] || [ -z "$end" ] || [ "$end" -lt "$start" ]; then
		echo "could not read staging partition geometry: $partition_number" >&2
		exit 1
	fi
	count=$((end - start + 1))
	path="$output_directory/$name.img"
	dd if="$staging_image" of="$path" bs=512 skip="$start" count="$count" conv=sparse status=none
	sha256sum "$path" > "$path.sha256"
	printf '%s start=%s end=%s bytes=%s path=%s\n' "$name" "$start" "$end" "$((count * 512))" "$path"
}

echo "portal_physical_phase=extract"
extract_partition 1 portal-esp
extract_partition 2 portal-recovery
extract_partition 3 void-root

cat > "$output_directory/partition-artifact-manifest.txt" <<EOF
portal_physical_partition_manifest=1
source_revision=$source_revision
composition_sha256=$(awk '{print $1}' "$composition/composition.sha256")
target_model=$target_model
target_serial=$target_serial
target_bytes=$target_bytes
staging_image=$staging_image
portal_esp=$output_directory/portal-esp.img
portal_recovery=$output_directory/portal-recovery.img
void_root=$output_directory/void-root.img
EOF

mkdir -p "$windows_output"
cp "$rescue_directory/portal-rescue.img" "$windows_output/portal-rescue.img"
cp "$composition/composition.json" "$windows_output/composition.json"
cp "$composition/composition.sha256" "$windows_output/composition.sha256"
cp "$output_directory/partition-plan.txt" "$windows_output/partition-plan.txt"
cp "$output_directory/partition-artifact-manifest.txt" "$windows_output/partition-artifact-manifest.txt"

echo "portal_physical_artifacts=$output_directory"
echo "portal_physical_windows_artifacts=$windows_output"