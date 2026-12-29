#!/usr/bin/env bash
# Fuzz the shipped code that does not need PostgreSQL.
#
# Usage: scripts/fuzz.sh [seconds] [target ...]   (default: 60, every target)
#
# Needs cargo-fuzz and the Rust toolchain named below. Inputs worth keeping are
# collected in fuzz/corpus; one that fails is written to fuzz/artifacts.
#
#   FUZZ_HIDE_FAILURE=1  do not print a failure, only that there is one. The
#                        nightly logs are public, and the code is in use.
set -euo pipefail

toolchain=${FUZZ_TOOLCHAIN:-nightly-2026-12-01}
seconds=${1:-60}
shift || true

cd "$(dirname "${BASH_SOURCE[0]}")/.."
targets=("$@")
if [ ${#targets[@]} -eq 0 ]; then
    for file in fuzz/fuzz_targets/*.rs; do
        targets+=("$(basename "$file" .rs)")
    done
fi

log=$(mktemp)
trap 'rm -f "$log"' EXIT
failed=0

for target in "${targets[@]}"; do
    # Built apart from the run, so that a compiler error is always shown.
    cargo "+$toolchain" fuzz build "$target"

    options=(-max_total_time="$seconds" -max_len=2048 -timeout=10 -rss_limit_mb=2048 -print_final_stats=1)
    if [ -f "fuzz/$target.dict" ]; then
        options+=(-dict="fuzz/$target.dict")
    fi

    status=0
    cargo "+$toolchain" fuzz run "$target" -- "${options[@]}" >"$log" 2>&1 || status=$?
    runs=$(sed -n 's/^stat::number_of_executed_units: *//p' "$log")

    if [ "$status" -ne 0 ]; then
        failed=1
        if [ -n "${FUZZ_HIDE_FAILURE:-}" ]; then
            echo "FAILED: $target. To see it, run: scripts/fuzz.sh $seconds $target"
        else
            grep -a -m1 -A8 -E "panicked|ERROR: " "$log" || true
            tail -n 20 "$log"
            echo "FAILED: $target"
        fi
    elif [ "${runs:-0}" -eq 0 ]; then
        failed=1
        echo "FAILED: $target tried no input"
    else
        echo "OK: $target, $runs inputs"
    fi
done
exit "$failed"
