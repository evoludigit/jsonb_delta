#!/usr/bin/env bash
# Tests scripts/fuzz.sh with a stand-in for cargo.
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/scripts/fuzz.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat >"$work/cargo" <<'STUB'
#!/usr/bin/env bash
case "$3" in
    build) exit "${BUILD_STATUS:-0}" ;;
    run) echo "$RUN_OUTPUT"; exit "${RUN_STATUS:-0}" ;;
esac
STUB
chmod +x "$work/cargo"

# expect NAME STATUS TEXT [VARIABLE=VALUE ...]
expect() {
    local name=$1 want=$2 text=$3 status=0 out
    shift 3
    out=$(env PATH="$work:$PATH" "$@" "$script" 1 path 2>&1) || status=$?
    if [ "$status" -ne "$want" ] || [[ "$out" != *"$text"* ]]; then
        echo "FAIL: $name: status $status, output: $out" >&2
        exit 1
    fi
    echo "ok: $name"
}

ran='stat::number_of_executed_units: 42'
expect "a clean run passes" 0 "OK: path, 42 inputs" RUN_OUTPUT="$ran"
expect "a crash fails and is shown" 1 "panicked at x" RUN_STATUS=1 RUN_OUTPUT="panicked at x"
expect "a run without input fails" 1 "tried no input" RUN_OUTPUT="stat::number_of_executed_units: 0"
expect "a run without statistics fails" 1 "tried no input" RUN_OUTPUT=""
expect "a build failure fails" 101 "" BUILD_STATUS=101 RUN_OUTPUT="$ran"

out=$(PATH="$work:$PATH" FUZZ_HIDE_FAILURE=1 RUN_STATUS=1 RUN_OUTPUT="panicked at x" "$script" 1 path 2>&1) && exit 1
if [[ "$out" == *panicked* || "$out" != *"FAILED: path"* ]]; then
    echo "FAIL: a hidden failure was shown: $out" >&2
    exit 1
fi
echo "ok: a hidden failure is only announced"
