#!/usr/bin/env bash
# Every function the extension installs must have a section in docs/api-reference.md, and
# every function section there must describe a function that exists.
set -euo pipefail
cd "${1:-"$(dirname "$0")/.."}"

version="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
installed="$(sed -n 's/^CREATE  *FUNCTION "\([a-z0-9_]*\)".*/\1/p' "sql/jsonb_delta--$version.sql" | sort -u)"
documented="$(sed -n 's/^### \(jsonb_[a-z0-9_]*\)$/\1/p' docs/api-reference.md | sort -u)"

[[ -n "$installed" ]] || { echo "ERROR: found no function in the install script" >&2; exit 1; }

undocumented="$(comm -23 <(echo "$installed") <(echo "$documented"))"
stale="$(comm -13 <(echo "$installed") <(echo "$documented"))"
[[ -z "$undocumented" ]] || printf 'ERROR: no section in docs/api-reference.md for:\n%s\n' "$undocumented" >&2
[[ -z "$stale" ]] || printf 'ERROR: docs/api-reference.md describes functions that do not exist:\n%s\n' "$stale" >&2
[[ -z "$undocumented$stale" ]] || exit 1
echo "OK: all $(wc -l <<<"$installed") functions are documented"
