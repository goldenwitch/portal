#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
rescue_mode=${PORTAL_RESCUE_MODE:-self-test}
if [ "$rescue_mode" = network ]; then
	portal_binary=${PORTAL_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"}
else
	portal_binary=${PORTAL_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue"}
fi
kernel_path=${PORTAL_KERNEL:-"$(find /boot -maxdepth 1 -type f -name 'vmlinuz-*' | sort -V | tail -n 1)"}
output_directory=${1:-"$repo_root/target/portal-rescue-qemu"}
composition_path=${PORTAL_COMPOSITION:-"$repo_root/target/portal-composition"}
board_certificate_path=${PORTAL_BOARD_CERTIFICATE:-}
board_address=${PORTAL_BOARD_ADDRESS:-10.0.2.2:4646}
rescue_listen=${PORTAL_RESCUE_LISTEN:-0.0.0.0:4545}
rescue_announce=${PORTAL_RESCUE_ANNOUNCE:-}
boot_proof_only=${PORTAL_BOOT_PROOF_ONLY:-0}

require_command() {
	command -v "$1" >/dev/null 2>&1 || {
		echo "required command is missing: $1" >&2
		exit 1
	}
}

for command_name in cpio grub-mkstandalone losetup mcopy mmd mkfs.fat sgdisk; do
	require_command "$command_name"
done

for input_path in "$portal_binary" "$kernel_path"; do
	if [ ! -f "$input_path" ]; then
		echo "required input is missing: $input_path" >&2
		exit 1
	fi
done

if [ "$rescue_mode" = network ]; then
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
fi

if [ -e "$output_directory" ]; then
	echo "output already exists: $output_directory" >&2
	exit 1
fi

mkdir -p "$output_directory/EFI/BOOT" "$output_directory/boot/grub" "$output_directory/portal"
cp "$kernel_path" "$output_directory/boot/vmlinuz"
cp "$portal_binary" "$output_directory/portal/portal-rescue"
cp "$repo_root/portal-rescue/boot/grub.cfg" "$output_directory/boot/grub/grub.cfg"

grub-mkstandalone \
	-O x86_64-efi \
	-o "$output_directory/EFI/BOOT/BOOTX64.EFI" \
	"boot/grub/grub.cfg=$repo_root/portal-rescue/boot/grub.cfg"

initramfs_root=$(mktemp -d)
cleanup() {
	rm -rf "$initramfs_root"
}
trap cleanup EXIT INT TERM

mkdir -p "$initramfs_root/bin" "$initramfs_root/dev" "$initramfs_root/proc" \
	"$initramfs_root/sys" "$initramfs_root/tmp" "$initramfs_root/portal"
cp "$(command -v busybox)" "$initramfs_root/bin/busybox"
ln -s busybox "$initramfs_root/bin/sh"
for applet in mount poweroff ip ifconfig route udhcpc grep sleep kill cat; do
	ln -s busybox "$initramfs_root/bin/$applet"
done
cp "$portal_binary" "$initramfs_root/portal/portal-rescue"
if [ "$rescue_mode" = network ]; then
	mkdir -p "$initramfs_root/portal/composition"
	cp "$composition_path/composition.json" "$initramfs_root/portal/composition/composition.json"
	cp "$composition_path/composition.sha256" "$initramfs_root/portal/composition/composition.sha256"
	if [ -n "$board_certificate_path" ]; then
		cp "$board_certificate_path" "$initramfs_root/portal/board.der"
	fi
	cat > "$initramfs_root/portal/rescue.conf" <<EOF
PORTAL_BOARD_ADDRESS='$board_address'
PORTAL_RESCUE_LISTEN='$rescue_listen'
PORTAL_RESCUE_ANNOUNCE='$rescue_announce'
PORTAL_BOOT_PROOF_ONLY='$boot_proof_only'
PORTAL_BOARD_CERTIFICATE_PRESENT='$([ -n "$board_certificate_path" ] && echo 1 || echo 0)'
EOF
	mkdir -p "$initramfs_root/etc/udhcpc"
	cat > "$initramfs_root/etc/udhcpc/default.script" <<'EOF'
#!/bin/sh

case "$1" in
	deconfig)
		ifconfig "$interface" 0.0.0.0
		: > "/tmp/portal-ip.$interface"
		;;
	bound|renew)
		ifconfig "$interface" "$ip" netmask "${subnet:-255.255.255.0}"
		printf '%s\n' "$ip" > "/tmp/portal-ip.$interface"
		printf '%s\n' "$router" > "/tmp/portal-router.$interface"
		: > "/tmp/portal-dns.$interface"
		for nameserver in $dns; do
			echo "nameserver $nameserver" >> "/tmp/portal-dns.$interface"
		done
		;;
esac
EOF
	chmod 0755 "$initramfs_root/etc/udhcpc/default.script"
	cat > "$initramfs_root/init" <<'EOF'
#!/bin/sh

mount -t devtmpfs dev /dev 2>/dev/null || true
mount -t proc proc /proc
mount -t sysfs sysfs /sys
ifconfig lo 127.0.0.1 up 2>/dev/null || true
echo "PORTAL_INITRAMFS_READY=1"

network_interface=
rescue_ip=
for _attempt in 1 10; do
	for interface_path in /sys/class/net/*; do
		interface=${interface_path##*/}
		[ "$interface" = lo ] && continue
		started_path="/tmp/portal-dhcp-$interface.started"
		if [ ! -f "$started_path" ]; then
			: > "$started_path"
			ifconfig "$interface" up 2>/dev/null || true
			udhcpc -i "$interface" -q -n -t 5 -T 1 -s /etc/udhcpc/default.script \
				> "/tmp/portal-dhcp-$interface.log" 2>&1 &
			echo "$!" > "/tmp/portal-dhcp-$interface.pid"
		fi
	done
	for address_path in /tmp/portal-ip.*; do
		[ -f "$address_path" ] || continue
		address=$(cat "$address_path" 2>/dev/null || true)
		if [ -n "$address" ]; then
			network_interface=${address_path##*.}
			rescue_ip=$address
			break 2
		fi
	done
	echo "PORTAL_DHCP_SCAN=$_attempt"
	sleep 1
done

if [ -z "$network_interface" ]; then
	echo "PORTAL_NETWORK_READY=0"
	if [ -d /sys/class/net ] && [ -n "$(/bin/busybox ls /sys/class/net 2>/dev/null | grep -v '^lo$')" ]; then
		echo "PORTAL_NETWORK_FAILURE=dhcp"
	else
		echo "PORTAL_NETWORK_FAILURE=no-network-interface"
	fi
	echo "PORTAL_DHCP_LOGS=/tmp/portal-dhcp-*.log"
	exec /bin/sh
fi

route del default 2>/dev/null || true
gateway=$(cat "/tmp/portal-router.$network_interface" 2>/dev/null || true)
for router in $gateway; do
	route add default gw "$router" dev "$network_interface"
	break
done
: > /etc/resolv.conf
cat "/tmp/portal-dns.$network_interface" >> /etc/resolv.conf 2>/dev/null || true
for pid_path in /tmp/portal-dhcp-*.pid; do
	[ -f "$pid_path" ] || continue
	pid_interface=${pid_path#/tmp/portal-dhcp-}
	pid_interface=${pid_interface%.pid}
	if [ "$pid_interface" != "$network_interface" ]; then
		pid=$(cat "$pid_path" 2>/dev/null || true)
		[ -z "$pid" ] || kill "$pid" 2>/dev/null || true
	fi
done
. /portal/rescue.conf
	echo "PORTAL_NETWORK_INTERFACE=$network_interface"
	if [ -z "$rescue_ip" ]; then
		echo "PORTAL_NETWORK_READY=0"
		echo "PORTAL_NETWORK_FAILURE=dhcp"
		exec /bin/sh
	fi
	echo "PORTAL_NETWORK_READY=1"
if [ -z "$PORTAL_RESCUE_ANNOUNCE" ]; then
	rescue_port=${PORTAL_RESCUE_LISTEN##*:}
	PORTAL_RESCUE_ANNOUNCE="$rescue_ip:$rescue_port"
fi
echo "PORTAL_RESCUE_ANNOUNCE=$PORTAL_RESCUE_ANNOUNCE"

if [ "$PORTAL_BOOT_PROOF_ONLY" = 1 ]; then
	if [ "$PORTAL_BOARD_CERTIFICATE_PRESENT" = 1 ]; then
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			"$PORTAL_BOARD_ADDRESS" /portal/board.der /portal/composition \
			--announce "$PORTAL_RESCUE_ANNOUNCE" > /tmp/portal.log 2>&1 &
	else
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			/portal/composition --announce "$PORTAL_RESCUE_ANNOUNCE" > /tmp/portal.log 2>&1 &
	fi
	pid=$!
	for _attempt in 1 20; do
		if grep -q "endpoint listening on" /tmp/portal.log; then
			echo "PORTAL_NETWORK_BOOT_PROOF=ok"
			echo "PORTAL_BOOT_PROOF=ok"
			kill "$pid" 2>/dev/null || true
			wait "$pid" 2>/dev/null || true
			poweroff -f
		fi
		sleep 1
	done
	echo "PORTAL_NETWORK_BOOT_PROOF=failed"
	cat /tmp/portal.log 2>/dev/null || true
	kill "$pid" 2>/dev/null || true
	poweroff -f
fi

if [ "$PORTAL_BOARD_CERTIFICATE_PRESENT" = 1 ]; then
	exec /portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
		"$PORTAL_BOARD_ADDRESS" /portal/board.der /portal/composition \
		--announce "$PORTAL_RESCUE_ANNOUNCE"
fi
exec /portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
	/portal/composition --announce "$PORTAL_RESCUE_ANNOUNCE"
EOF
else
	cat > "$initramfs_root/init" <<'EOF'
#!/bin/sh

mount -t devtmpfs dev /dev 2>/dev/null || true
mount -t proc proc /proc
mount -t sysfs sysfs /sys
echo "PORTAL_INITRAMFS_READY=1"
/portal/portal-rescue
status=$?
echo "PORTAL_RESCUE_EXIT=$status"
if [ "$status" -eq 0 ]; then
	echo "PORTAL_BOOT_PROOF=ok"
else
	echo "PORTAL_BOOT_PROOF=failed"
fi
poweroff -f
EOF
fi
chmod 0755 "$initramfs_root/init" "$initramfs_root/portal/portal-rescue"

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