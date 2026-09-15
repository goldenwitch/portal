#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${PORTAL_TARGET:-x86_64-unknown-linux-musl}
endpoint="$repo_root/target/$target/release/portal-rescue-endpoint"
supervisor="$repo_root/target/$target/release/portal-rescue-supervisor"
board_host=${PORTAL_BOARD_HOST:?PORTAL_BOARD_HOST must be the deployed Worker hostname}
kernel_path=${PORTAL_KERNEL:-"$repo_root/target/portal-kernel-minimal/vmlinuz"}
kernel_config=${PORTAL_KERNEL_CONFIG:-"$(dirname -- "$kernel_path")/config"}
composition=${PORTAL_COMPOSITION:-"$repo_root/target/portal-usb-composition"}
output_directory=${1:-"$repo_root/target/portal-rescue-usb"}
firmware_root=${PORTAL_FIRMWARE_ROOT:-/lib/firmware}
source_revision=${PORTAL_SOURCE_REVISION:-unknown}

for input_path in "$endpoint" "$supervisor"; do
	if [ ! -x "$input_path" ]; then
		echo "required musl binary is missing: $input_path" >&2
		exit 1
	fi
done
if [ ! -f "$kernel_path" ]; then
	echo "required custom rescue kernel is missing: $kernel_path" >&2
	exit 1
fi
if [ ! -f "$kernel_config" ]; then
	echo "custom rescue kernel config is missing: $kernel_config" >&2
	exit 1
fi
for required_option in \
	CONFIG_PRINTK=y CONFIG_TTY=y CONFIG_VT=y CONFIG_VT_CONSOLE=y CONFIG_VGA_CONSOLE=y \
	CONFIG_FRAMEBUFFER_CONSOLE=y CONFIG_FB_EFI=y CONFIG_DRM_SIMPLEDRM=y \
	CONFIG_SERIAL_8250_CONSOLE=y CONFIG_FW_LOADER=y CONFIG_R8169=y CONFIG_USB_RTL8152=y; do
	if ! grep -qx "$required_option" "$kernel_config"; then
		echo "custom rescue kernel is missing $required_option: $kernel_config" >&2
		exit 1
	fi
done

firmware_directory="$firmware_root/rtl_nic"
firmware_count=$(find "$firmware_directory" -type f 2>/dev/null | wc -l)
if [ "$firmware_count" -eq 0 ]; then
	echo "required Realtek firmware inventory is empty: $firmware_directory" >&2
	exit 1
fi

if [ -e "$composition" ] || [ -e "$output_directory" ]; then
	echo "composition or output already exists; choose a new path" >&2
	exit 1
fi

board_args=
for index in $(seq 0 15); do
	server_id=$(printf 'board-%02d' "$index")
	board_args="$board_args --board-server $server_id $board_host:443 $board_host"
done
eval "cargo run -p portal-compose -- mint --output '$composition' --composition-id portal-usb-test$board_args --entrypoint desktop desktop $target --entrypoint rescue uefi-initramfs $target"

PORTAL_BINARY="$endpoint" \
PORTAL_SUPERVISOR_BINARY="$supervisor" \
PORTAL_KERNEL="$kernel_path" \
PORTAL_COMPOSITION="$composition" \
PORTAL_FIRMWARE_ROOT="$firmware_root" \
PORTAL_REQUIRE_FIRMWARE=1 \
sh "$repo_root/portal-rescue/build-qemu-image.sh" "$output_directory"

image_path="$output_directory/portal-rescue.img"
image_sha256=$(sha256sum "$image_path" | awk '{print $1}')
composition_sha256=$(awk '{print $1}' "$composition/composition.sha256")
kernel_sha256=$(sha256sum "$kernel_path" | awk '{print $1}')
kernel_config_sha256=$(sha256sum "$kernel_config" | awk '{print $1}')
firmware_inventory_file="$output_directory/.firmware-inventory"
for firmware_path in "$firmware_directory"/*; do
	[ -f "$firmware_path" ] || continue
	sha256sum "$firmware_path" >> "$firmware_inventory_file"
done
firmware_inventory_sha256=$(sort "$firmware_inventory_file" | sha256sum | awk '{print $1}')
rm -f "$firmware_inventory_file"
cat > "$output_directory/artifact-manifest.txt" <<EOF
portal_artifact_manifest=1
source_revision=$source_revision
board_host=$board_host
image=$image_path
image_bytes=$(wc -c < "$image_path")
image_sha256=$image_sha256
composition=$composition
composition_sha256=$composition_sha256
kernel=$kernel_path
kernel_sha256=$kernel_sha256
kernel_config=$kernel_config
kernel_config_sha256=$kernel_config_sha256
firmware_root=$firmware_directory
firmware_count=$firmware_count
firmware_inventory_sha256=$firmware_inventory_sha256
EOF
printf 'image_sha256=%s\n' "$image_sha256"
printf 'artifact_manifest=%s\n' "$output_directory/artifact-manifest.txt"
echo "portal_usb_image=$image_path"
echo "portal_usb_composition=$composition"