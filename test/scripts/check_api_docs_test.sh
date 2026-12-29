#!/usr/bin/env bash
# Tests scripts/check_api_docs.sh in a throwaway tree.
set -euo pipefail

script="$(cd "$(dirname "$0")/../.." && pwd)/scripts/check_api_docs.sh"
tree="$(mktemp -d)"
trap 'rm -rf "$tree"' EXIT
mkdir "$tree/sql" "$tree/docs"
echo 'version = "1.2.3"' >"$tree/Cargo.toml"

failures=0
# expect <pass|fail> <name> <installed functions> <documented functions>
expect() {
  local want="$1" name="$2" got=pass
  : >"$tree/sql/jsonb_delta--1.2.3.sql"
  : >"$tree/docs/api-reference.md"
  for f in $3; do echo "CREATE  FUNCTION \"$f\"(" >>"$tree/sql/jsonb_delta--1.2.3.sql"; done
  for f in $4; do echo "### $f" >>"$tree/docs/api-reference.md"; done
  "$script" "$tree" >/dev/null 2>&1 || got=fail
  if [[ "$got" == "$want" ]]; then
    echo "ok: $name"
  else
    echo "FAILED: $name: expected $want, got $got"
    failures=$((failures + 1))
  fi
}

expect pass "everything documented" "jsonb_a jsonb_b" "jsonb_b jsonb_a"
expect fail "a function without a section" "jsonb_a jsonb_b" "jsonb_a"
expect fail "a section without a function" "jsonb_a" "jsonb_a jsonb_b"
expect fail "nothing on either side" "" ""

exit "$((failures > 0))"
