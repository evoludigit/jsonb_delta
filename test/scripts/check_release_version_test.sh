#!/usr/bin/env bash
# Tests scripts/check_release_version.sh in a throwaway tree.
set -euo pipefail

script="$(cd "$(dirname "$0")/../.." && pwd)/scripts/check_release_version.sh"
tree="$(mktemp -d)"
trap 'rm -rf "$tree"' EXIT
cd "$tree"
mkdir sql

reset() {
  rm -f sql/*
  echo 'version = "1.2.3"' >Cargo.toml
  echo "default_version = '1.2.3'" >jsonb_delta.control
  touch sql/jsonb_delta--1.2.3.sql sql/jsonb_delta--1.2.2--1.2.3.sql
  echo '## [1.2.3]' >CHANGELOG.md
}

failures=0
expect() {
  local want="$1" name="$2" got=pass
  shift 2
  "$script" "$@" >/dev/null 2>&1 || got=fail
  if [[ "$got" == "$want" ]]; then
    echo "ok: $name"
  else
    echo "FAILED: $name: expected $want, got $got"
    failures=$((failures + 1))
  fi
  reset
}

reset
expect pass "a consistent tree without a tag"
expect pass "a consistent tree with its tag" v1.2.3
expect fail "a different tag" v1.2.4
expect fail "a tag without the v" 1.2.3
echo "default_version = '1.2.2'" >jsonb_delta.control
expect fail "a control file left behind" v1.2.3
rm sql/jsonb_delta--1.2.3.sql
expect fail "no install script" v1.2.3
rm sql/jsonb_delta--1.2.2--1.2.3.sql
expect fail "no upgrade script" v1.2.3
echo '## [1.2.2]' >CHANGELOG.md
expect fail "no changelog section" v1.2.3

exit "$((failures > 0))"
