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
firmware_root=${PORTAL_FIRMWARE_ROOT:-/lib/firmware}
require_firmware=${PORTAL_REQUIRE_FIRMWARE:-0}
boot_proof_only=${PORTAL_BOOT_PROOF_ONLY:-0}
session_proof_only=${PORTAL_SESSION_PROOF_ONLY:-0}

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
for applet in mount poweroff ip ifconfig route udhcpc grep sleep kill cat tee tail; do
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
if [ "$rescue_mode" = network ]; then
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
PORTAL_BOARD_CERTIFICATE_PRESENT='$([ -n "$board_certificate_path" ] && echo 1 || echo 0)'
EOF
	if [ -n "$board_certificate_path" ]; then
		printf "PORTAL_BOARD_ADDRESS='%s'\n" "$board_address" >> "$initramfs_root/portal/rescue.conf"
	fi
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

portal_interface_snapshot() {
	interface=$1
	operstate=$(cat "/sys/class/net/$interface/operstate" 2>/dev/null || echo unknown)
	carrier=$(cat "/sys/class/net/$interface/carrier" 2>/dev/null || echo unknown)
	mac=$(cat "/sys/class/net/$interface/address" 2>/dev/null || echo unknown)
	state_file="/tmp/portal-interface-$interface.state"
	state="$operstate/$carrier/$mac"
	previous=$(cat "$state_file" 2>/dev/null || true)
	if [ "$state" != "$previous" ]; then
		printf '%s\n' "$state" > "$state_file"
		portal_stage "PORTAL_INTERFACE interface=$interface kind=hardware operstate=$operstate carrier=$carrier mac=$mac"
	fi
}

portal_interface_is_hardware() {
	[ -e "/sys/class/net/$1/device" ]
}

portal_dhcp_log_snapshot() {
	for log_path in /tmp/portal-dhcp-*.log; do
		[ -f "$log_path" ] || continue
		interface=${log_path#/tmp/portal-dhcp-}
		interface=${interface%.log}
		last_line=$(tail -n 1 "$log_path" 2>/dev/null || true)
		[ -n "$last_line" ] || continue
		portal_stage "PORTAL_DHCP_LOG interface=$interface message=$last_line"
	done
}

portal_update_source_file() {
	source_file=/tmp/portal-board-sources
	temporary_source_file="$source_file.tmp.$$"
	: > "$temporary_source_file"
	for address_path in /tmp/portal-ip.*; do
		[ -f "$address_path" ] || continue
		address=$(cat "$address_path" 2>/dev/null || true)
		[ -n "$address" ] || continue
		printf '%s\n' "$address" >> "$temporary_source_file"
	done
	mv "$temporary_source_file" "$source_file"
}

portal_source_snapshot() {
	sources=
	for source_path in /tmp/portal-board-sources; do
		[ -f "$source_path" ] || continue
		address=$(cat "$source_path" 2>/dev/null || true)
		[ -n "$address" ] || continue
		if [ -z "$sources" ]; then
			sources=$address
		else
			sources="$sources,$address"
		fi
	done
	if [ -n "$sources" ]; then
		portal_stage "PORTAL_BOARD_SOURCES=$sources"
	else
		portal_stage "PORTAL_BOARD_SOURCES=none reason=no-dhcp-lease"
	fi
}

ifconfig lo 127.0.0.1 up 2>/dev/null || true
	portal_stage "PORTAL_INITRAMFS_READY=1"

announce_interface=
rescue_ip=
_attempt=0

portal_start_dhcp() {
	interface=$1
	ifconfig "$interface" up 2>/dev/null || \
		portal_stage "PORTAL_INTERFACE_UP_FAILED interface=$interface"
	pid_path="/tmp/portal-dhcp-$interface.pid"
	pid=
	[ -f "$pid_path" ] && pid=$(cat "$pid_path" 2>/dev/null || true)
	if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then
		(
			while :; do
				udhcpc -f -i "$interface" -t 5 -T 1 -s /etc/udhcpc/default.script \
					>> "/tmp/portal-dhcp-$interface.log" 2>&1
				status=$?
				portal_stage "PORTAL_DHCP_PROCESS_EXIT interface=$interface status=$status"
				sleep 1
			done
		) &
		echo "$!" > "$pid_path"
		portal_stage "PORTAL_DHCP_SUPERVISOR=running interface=$interface pid=$(cat "$pid_path")"
	fi
}

portal_scan_interfaces() {
	for interface_path in /sys/class/net/*; do
		interface=${interface_path##*/}
		[ "$interface" = lo ] && continue
		if ! portal_interface_is_hardware "$interface"; then
			seen_file="/tmp/portal-interface-$interface.virtual"
			if [ ! -f "$seen_file" ]; then
				: > "$seen_file"
				portal_stage "PORTAL_INTERFACE_SKIP interface=$interface reason=virtual"
			fi
			continue
		fi
		portal_start_dhcp "$interface"
		portal_interface_snapshot "$interface"
	done
}

portal_interface_supervisor() {
	while :; do
		portal_scan_interfaces
		portal_update_source_file
		sleep 1
	done
}

while :; do
	_attempt=$((_attempt + 1))
	portal_scan_interfaces
	lease_count=0
	for address_path in /tmp/portal-ip.*; do
		[ -f "$address_path" ] || continue
		address=$(cat "$address_path" 2>/dev/null || true)
		if [ -n "$address" ]; then
			lease_count=$((lease_count + 1))
			if [ -z "$announce_interface" ]; then
				announce_interface=${address_path##*.}
				rescue_ip=$address
			fi
		fi
	done
	portal_stage "PORTAL_DHCP_SCAN=$_attempt"
	portal_stage "PORTAL_DHCP_LEASES=$lease_count announce_interface=${announce_interface:-none}"
	portal_dhcp_log_snapshot
	portal_update_source_file
	portal_source_snapshot
	if [ -n "$announce_interface" ]; then
		portal_interface_supervisor &
		portal_stage "PORTAL_INTERFACE_SUPERVISOR=running pid=$!"
		break
	fi
	portal_stage "PORTAL_NETWORK_WAITING=1 attempt=$_attempt"
	sleep 1
done

# Keep every leased interface active and install its gateway route. The
# wildcard listener remains reachable on every interface; the announce address
# is only the current single-address rendezvous representation.
route del default 2>/dev/null || true
configure_routes() {
	for router_path in /tmp/portal-router.*; do
		[ -f "$router_path" ] || continue
		interface=${router_path##*.}
		gateway=$(cat "$router_path" 2>/dev/null || true)
		[ -n "$gateway" ] || continue
		marker="/tmp/portal-route-$interface-$gateway"
		[ -f "$marker" ] && continue
		if route add default gw "$gateway" metric 100 dev "$interface" 2>/dev/null; then
			: > "$marker"
			portal_stage "PORTAL_NETWORK_ROUTE interface=$interface gateway=$gateway"
		else
			portal_stage "PORTAL_NETWORK_ROUTE_FAILED interface=$interface gateway=$gateway"
		fi
	done
}
configure_routes
(
	while :; do
		configure_routes
		sleep 1
	done
) &
: > /etc/resolv.conf
for dns_path in /tmp/portal-dns.*; do
	[ -f "$dns_path" ] || continue
	cat "$dns_path" >> /etc/resolv.conf 2>/dev/null || true
done
. /portal/rescue.conf
	portal_stage "PORTAL_NETWORK_ANNOUNCE_INTERFACE=$announce_interface"
	portal_stage "PORTAL_NETWORK_LEASES=$lease_count"
	if [ -z "$rescue_ip" ]; then
		portal_stage "PORTAL_NETWORK_WAITING=1 reason=dhcp-address"
		exit 1
	fi
	portal_stage "PORTAL_NETWORK_READY=1"
if [ -z "$PORTAL_RESCUE_ANNOUNCE" ]; then
		rescue_port=${PORTAL_RESCUE_LISTEN##*:}
	PORTAL_RESCUE_ANNOUNCE="$rescue_ip:$rescue_port"
fi
portal_stage "PORTAL_RESCUE_ANNOUNCE=$PORTAL_RESCUE_ANNOUNCE"

if [ "$PORTAL_BOOT_PROOF_ONLY" = 1 ]; then
	portal_stage "PORTAL_ENDPOINT_LAUNCH=1"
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
			portal_stage "PORTAL_ENDPOINT_READY=1"
			portal_stage "PORTAL_NETWORK_BOOT_PROOF=ok"
			portal_stage "PORTAL_BOOT_PROOF=ok"
			kill -9 "$pid" 2>/dev/null || true
			sleep 1
			exec poweroff -f
		fi
		sleep 1
	done
	portal_stage "PORTAL_NETWORK_BOOT_PROOF=failed"
	cat /tmp/portal.log 2>/dev/null || true
	kill "$pid" 2>/dev/null || true
	poweroff -f
fi

if [ "$PORTAL_SESSION_PROOF_ONLY" = 1 ]; then
	portal_stage "PORTAL_ENDPOINT_LAUNCH=1"
	if [ "$PORTAL_BOARD_CERTIFICATE_PRESENT" = 1 ]; then
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			"$PORTAL_BOARD_ADDRESS" /portal/board.der /portal/composition \
			--announce "$PORTAL_RESCUE_ANNOUNCE" 2>&1 | tee /tmp/portal.log /dev/tty0 /dev/ttyS0
	else
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			/portal/composition --announce "$PORTAL_RESCUE_ANNOUNCE" \
			2>&1 | tee /tmp/portal.log /dev/tty0 /dev/ttyS0
	fi
	status=$?
	portal_stage "PORTAL_RESCUE_EXIT=$status"
	if [ "$status" -eq 0 ]; then
		portal_stage "PORTAL_BOOT_PROOF=ok"
	else
		portal_stage "PORTAL_BOOT_PROOF=failed"
	fi
	sleep 1
	poweroff -f
fi

portal_run_endpoint() {
	: > /tmp/portal.log
	if [ "$PORTAL_BOARD_CERTIFICATE_PRESENT" = 1 ]; then
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			"$PORTAL_BOARD_ADDRESS" /portal/board.der /portal/composition \
			--announce "$PORTAL_RESCUE_ANNOUNCE" > /tmp/portal.log 2>&1 &
	else
		/portal/portal-rescue "$PORTAL_RESCUE_LISTEN" /portal/rescue.der \
			/portal/composition --announce "$PORTAL_RESCUE_ANNOUNCE" \
			> /tmp/portal.log 2>&1 &
	fi
	rescue_pid=$!
	(tail -f /tmp/portal.log | tee /dev/tty0 /dev/ttyS0 >/dev/null) &
	log_pid=$!
	wait "$rescue_pid"
	status=$?
	kill "$log_pid" 2>/dev/null || true
	wait "$log_pid" 2>/dev/null || true
	portal_stage "PORTAL_RESCUE_EXIT=$status"
	return "$status"
}

while :; do
	portal_stage "PORTAL_RESCUE_LAUNCH=1"
	portal_run_endpoint
	status=$?
	if [ "$status" -eq 0 ]; then
		portal_stage "PORTAL_RESCUE_RETURN=success"
	else
		portal_stage "PORTAL_RESCUE_RETURN=failure status=$status"
	fi
	portal_stage "PORTAL_RESCUE_RESTART=1"
	sleep 1
done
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