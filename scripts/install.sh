#!/bin/sh
# Installs the Catalyst terminal app from the latest GitHub release.
#
#   curl -fsSL https://github.com/leifiyoo/catalyst/releases/latest/download/install.sh | sh
#
# Set CATALYST_INSTALL_DIR to install somewhere other than ~/.local/bin.

set -eu

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$2" "$1"
  else
    echo "Install curl or wget first." >&2
    exit 1
  fi
}

# The shell runs this script while it downloads. Nothing happens before the last line
# arrived, so a dropped connection can't run half of it.
main() {
  repo="leifiyoo/catalyst"
  dir="${CATALYST_INSTALL_DIR:-$HOME/.local/bin}"
  # PATH entries are compared as text, and most have no slash at the end.
  if [ "$dir" != / ]; then dir="${dir%/}"; fi

  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64 | Linux-amd64) platform=linux-x64 ;;
    Linux-aarch64 | Linux-arm64) platform=linux-arm64 ;;
    Darwin-arm64) platform=darwin-arm64 ;;
    Darwin-x86_64) platform=darwin-x64 ;;
    *)
      echo "Catalyst has no terminal build for $(uname -s) $(uname -m)." >&2
      exit 1
      ;;
  esac

  base="https://github.com/$repo/releases/latest/download"
  archive="catalyst-$platform.tar.gz"
  work=$(mktemp -d)
  stage=
  trap 'rm -rf "$work"; if [ -n "$stage" ]; then rm -rf "$stage"; fi' EXIT
  # Some shells skip the EXIT trap when a signal ends them, and leave the staged files behind.
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM

  echo "Downloading $archive…"
  fetch "$base/$archive" "$work/$archive"
  fetch "$base/SHA256SUMS" "$work/SHA256SUMS"

  expected=$(awk -v name="$archive" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$work/$archive" | cut -d ' ' -f 1)
  else
    actual=$(shasum -a 256 "$work/$archive" | cut -d ' ' -f 1)
  fi
  if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
    echo "The download's checksum doesn't match. Nothing was installed." >&2
    exit 1
  fi

  tar -xzf "$work/$archive" -C "$work"
  mkdir -p "$dir"
  stage=$(mktemp -d "$dir/.catalyst.XXXXXX")
  mv "$work/catalyst" "$stage/catalyst"
  chmod 755 "$stage/catalyst"
  if ! version=$("$stage/catalyst" --version); then
    echo "Catalyst could not run from $dir. Nothing was installed." >&2
    exit 1
  fi
  if [ -d "$dir/catalyst" ]; then
    echo "A directory already exists at $dir/catalyst. Nothing was installed." >&2
    exit 1
  fi
  mv -f "$stage/catalyst" "$dir/catalyst"

  echo "Installed $version to $dir/catalyst"
  case ":$PATH:" in
    *":$dir:"*) echo "Start it with: catalyst" ;;
    *) echo "Add $dir to your PATH, or start it with: $dir/catalyst" ;;
  esac
}

main
