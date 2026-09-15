#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
	echo "usage: $0 COMMAND [ARGUMENT ...]" >&2
	exit 2
fi

if [ -f "$HOME/.cargo/env" ]; then
	. "$HOME/.cargo/env"
fi

source_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
native_root=${PORTAL_WSL_ROOT:-"$HOME/src/linuximage"}
if [ -z "${PORTAL_SOURCE_REVISION:-}" ]; then
	PORTAL_SOURCE_REVISION=$(git -C "$source_root" rev-parse HEAD 2>/dev/null || printf 'unknown')
	export PORTAL_SOURCE_REVISION
fi

command -v rsync >/dev/null 2>&1 || {
	echo "required command is missing: rsync" >&2
	exit 1
}

mkdir -p "$(dirname -- "$native_root")"
if [ "$source_root" != "$native_root" ]; then
	rsync -a --delete \
		--exclude .git/ \
		--exclude target/ \
		--exclude experiments/ \
		--exclude cloudflare/ \
		"$source_root/" "$native_root/"
fi

cd "$native_root"
exec "$@"