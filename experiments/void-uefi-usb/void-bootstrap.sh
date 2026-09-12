#!/bin/sh
set -eu

if [ "$(id -u)" -ne 0 ]; then
    echo 'Run this bootstrap as root.' >&2
    exit 1
fi

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
"$script_dir/void-userspace-setup.sh"
"$script_dir/void-diagnostics.sh"

printf '\nOnboard install helper: %s/void-install-onboard.sh\n' "$script_dir"
printf 'Example: %s/void-install-onboard.sh /dev/nvme0n1\n' "$script_dir"
