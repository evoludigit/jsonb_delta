#!/usr/bin/env bash
# Run the QuickCheck property tests with a chosen number of cases per property.
#
# Usage: scripts/run_property_tests.sh [cases]   (default 10000)
#        PG_VERSION selects the PostgreSQL feature to build with (default 17).
set -euo pipefail

cases=${1:-10000}
pg_version=${PG_VERSION:-17}

log=$(mktemp)
trap 'rm -f "$log"' EXIT

QUICKCHECK_TESTS=$cases cargo test --release --lib \
    --no-default-features --features "pg${pg_version}" \
    property_tests:: -- --nocapture | tee "$log"

# cargo succeeds when a filter matches nothing, so count what actually ran.
passed=$(sed -nE 's/^test result: ok\. ([0-9]+) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
if [ "$passed" -eq 0 ]; then
    echo "ERROR: no property test ran" >&2
    exit 1
fi

echo "$passed properties held for up to $cases cases each"
