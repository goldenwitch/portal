#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target_binary=${PORTAL_TARGET_BINARY:-"$repo_root/target/x86_64-unknown-linux-gnu/release/portal-target"}
void_image=${PORTAL_VOID_IMAGE:?PORTAL_VOID_IMAGE must point to the Void live ISO}
endpoint_binary=${PORTAL_ENDPOINT_BINARY:-"$repo_root/target/x86_64-unknown-linux-musl/release/portal-rescue-endpoint"}
agent_target_binary=${PORTAL_AGENT_TARGET_BINARY:-"$repo_root/target/x86_64-unknown-linux-gnu/release/portal-target"}
composition=${PORTAL_COMPOSITION:?PORTAL_COMPOSITION must point to a verified Portal composition}
output_directory=${1:-"$repo_root/target/portal-void-packages"}

if [ ! -x "$target_binary" ]; then
	echo "portal-target binary is missing: $target_binary" >&2
	exit 1
fi

set -- package-agent \
	--void-image "$void_image" \
	--endpoint-binary "$endpoint_binary" \
	--target-binary "$agent_target_binary" \
	--composition "$composition" \
	--output-directory "$output_directory"

if [ -n "${PORTAL_BOARD_CERTIFICATE:-}" ]; then
	set -- "$@" --board-certificate "$PORTAL_BOARD_CERTIFICATE"
fi
if [ -n "${PORTAL_AGENT_ANNOUNCE:-}" ]; then
	set -- "$@" --agent-announce "$PORTAL_AGENT_ANNOUNCE"
fi
if [ -n "${PORTAL_PACKAGE_WORK:-}" ]; then
	set -- "$@" --work-directory "$PORTAL_PACKAGE_WORK"
fi
if [ -n "${PORTAL_PACKAGE_NAME:-}" ]; then
	set -- "$@" --package-name "$PORTAL_PACKAGE_NAME"
fi
if [ -n "${PORTAL_PACKAGE_VERSION:-}" ]; then
	set -- "$@" --package-version "$PORTAL_PACKAGE_VERSION"
fi

exec "$target_binary" "$@"
