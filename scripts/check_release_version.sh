#!/usr/bin/env bash
# Check that every place naming the extension version agrees.
#
# Usage: scripts/check_release_version.sh [tag]
#
# With a tag (vX.Y.Z), the tag must match too and CHANGELOG.md must have a
# section for the version. Prints the version.
set -euo pipefail

tag="${1:-}"
problems=0
problem() { echo "ERROR: $*" >&2; problems=$((problems + 1)); }

version="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
control="$(sed -n "s/^default_version = '\(.*\)'/\1/p" jsonb_delta.control)"

[[ "$control" == "$version" ]] ||
  problem "jsonb_delta.control says '$control', Cargo.toml says '$version'"
[[ -f "sql/jsonb_delta--$version.sql" ]] ||
  problem "sql/jsonb_delta--$version.sql is missing"
compgen -G "sql/jsonb_delta--*--$version.sql" >/dev/null ||
  problem "no upgrade script leads to $version"

if [[ -n "$tag" ]]; then
  [[ "$tag" == "v$version" ]] ||
    problem "the tag is '$tag', Cargo.toml says '$version'"
  grep -qF "## [$version]" CHANGELOG.md ||
    problem "CHANGELOG.md has no section for $version"
fi

[[ "$problems" -eq 0 ]] || exit 1
echo "$version"
