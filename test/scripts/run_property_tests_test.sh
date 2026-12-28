#!/usr/bin/env bash
# Tests scripts/run_property_tests.sh against a stand-in cargo: the runner must
# fail when tests fail, and also when the filter matches no test at all.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cat > "$tmp/cargo" <<'FAKE'
#!/usr/bin/env bash
printf '%s\n' "$FAKE_OUTPUT"
exit "$FAKE_STATUS"
FAKE
chmod +x "$tmp/cargo"

failures=0
# expect <name> <pass|fail> <cargo status> <cargo output>
expect() {
    local got=pass
    PATH="$tmp:$PATH" FAKE_STATUS=$3 FAKE_OUTPUT=$4 \
        "$root/scripts/run_property_tests.sh" 10 > "$tmp/out" 2>&1 || got=fail
    if [ "$got" = "$2" ]; then
        echo "ok: $1"
    else
        echo "FAILED: $1 (expected $2, got $got)"
        cat "$tmp/out"
        failures=$((failures + 1))
    fi
}

expect "tests that ran and passed" pass 0 $'running 4 tests\ntest result: ok. 4 passed; 0 failed;'
expect "a failing test" fail 101 $'running 4 tests\ntest result: FAILED. 3 passed; 1 failed;'
expect "a filter that matches nothing" fail 0 $'running 0 tests\ntest result: ok. 0 passed; 0 failed;'
expect "no test output" fail 0 ""

exit "$((failures > 0))"
