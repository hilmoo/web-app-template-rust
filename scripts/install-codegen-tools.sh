#!/usr/bin/env bash
set -euo pipefail

BUFFA_VERSION=0.9.2
CONNECT_RUST_VERSION=0.9.1

INSTALL_DIR="${INSTALL_DIR:-/usr/local/bin}"
TOOLS="${*:-buffa connect-rust}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

as_root() {
  if [ -w "$INSTALL_DIR" ]; then "$@"; else sudo "$@"; fi
}

fetch_checked() {
  local repo="$1" tag="$2" asset="$3" dir="$4"
  mkdir -p "$dir"
  curl -fsSL -o "$dir/$asset" "https://github.com/$repo/releases/download/$tag/$asset"
  curl -fsSL -o "$dir/checksums-sha256.txt" "https://github.com/$repo/releases/download/$tag/checksums-sha256.txt"
  (cd "$dir" && grep " $asset\$" checksums-sha256.txt | sha256sum -c -)
}

install_plugin() {
  local repo="$1" version="$2" name="$3"
  local asset="$name-v$version-linux-x86_64"
  fetch_checked "$repo" "v$version" "$asset" "$work/$name"
  as_root install -m 755 "$work/$name/$asset" "$INSTALL_DIR/$name"
}

for tool in $TOOLS; do
  case "$tool" in
    buffa)
      install_plugin anthropics/buffa "$BUFFA_VERSION" protoc-gen-buffa
      install_plugin anthropics/buffa "$BUFFA_VERSION" protoc-gen-buffa-packaging
      ;;
    connect-rust)
      install_plugin connectrpc/connect-rust "$CONNECT_RUST_VERSION" protoc-gen-connect-rust
      ;;
    *)
      echo "unknown tool: $tool" >&2
      exit 1
      ;;
  esac
done
