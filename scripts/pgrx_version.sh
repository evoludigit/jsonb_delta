#!/usr/bin/env bash
# Print the pgrx version pinned in Cargo.toml; cargo-pgrx must have the same one.
set -euo pipefail

cd "$(dirname "$0")/.."
version="$(sed -n 's/^pgrx = "=\([0-9][^"]*\)"$/\1/p' Cargo.toml)"
[[ -n "$version" ]] || { echo "ERROR: Cargo.toml does not pin pgrx" >&2; exit 1; }
echo "$version"
