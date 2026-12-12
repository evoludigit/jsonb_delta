#!/usr/bin/env bash
# Test that scripts/provision_bench_vps.sh records the machine profile through
# scripts/bench_profile.sh, so the published and the daily runs share one
# definition of "the same machine".
#
# No cloud account is touched: stub `hcloud` and `ssh` commands go first on PATH.
# The ssh stub runs the remote command locally with the stdin it was given, which
# is exactly what the real one does on the far side.
#
# Usage: test/bench/provision_profile_test.sh    (exit status is the result)

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin" "$WORK/results"

cat > "$WORK/bin/hcloud" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
    "context active")   echo test-context ;;
    "server describe")  exit 0 ;;
    "server ip")        echo 203.0.113.7 ;;
    *) echo "hcloud stub: unexpected call: $*" >&2; exit 1 ;;
esac
EOF

cat > "$WORK/bin/ssh" <<'EOF'
#!/usr/bin/env bash
# Drop options up to the destination, then run the remote command here.
[[ -n "${STUB_SSH_FAIL:-}" ]] && { echo "ssh: connect to host: Connection refused" >&2; exit 255; }
while [[ $# -gt 0 && "$1" != *@* ]]; do shift; done
shift
exec bash -c "$*"
EOF

cat > "$WORK/bin/pg_config" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    --version)   echo "PostgreSQL 17.99" ;;
    --configure) echo "'--prefix=/stub'" ;;
esac
EOF
chmod +x "$WORK/bin/"*

failures=0
ok()   { printf '  ok    %s\n' "$1"; }
fail() { failures=$((failures + 1)); printf '  FAIL  %s\n' "$1"; [[ -n "${2:-}" ]] && printf '%s\n' "$2" | sed 's/^/        /'; }

echo "provision_bench_vps.sh profile"

cd "$REPO_ROOT" || exit 1
if ! out="$(PATH="$WORK/bin:$PATH" RESULTS_DIR="$WORK/results" \
            BENCH_PG_CONFIG="$WORK/bin/pg_config" \
            ./scripts/provision_bench_vps.sh profile 2>&1)"; then
    fail "profile succeeds against a (stubbed) live host" "$out"
fi

recorded="$WORK/results/machine-profile.txt"
expected="$(./scripts/bench_profile.sh --pg-config "$WORK/bin/pg_config")"

if [[ -f "$recorded" ]] && grep -qxF "$(grep '^profile_id:' <<<"$expected")" "$recorded"; then
    ok "records the profile_id bench_profile.sh computes"
else
    fail "records the profile_id bench_profile.sh computes" "$(cat "$recorded" 2>/dev/null)"
fi

missing=""
while IFS= read -r line; do
    grep -qxF "$line" "$recorded" 2>/dev/null || missing+="$line"$'\n'
done <<<"$expected"
if [[ -z "$missing" ]]; then ok "records every bench_profile.sh field"
else fail "records every bench_profile.sh field" "missing: $missing"; fi

for key in provider instance location image commit; do
    if grep -q "^$key:" "$recorded" 2>/dev/null; then ok "keeps the $key header"
    else fail "keeps the $key header"; fi
done

if PATH="$WORK/bin:$PATH" RESULTS_DIR="$WORK/unreachable" STUB_SSH_FAIL=1 \
        ./scripts/provision_bench_vps.sh profile >/dev/null 2>&1; then
    fail "fails when the host cannot be profiled"
else
    ok "fails when the host cannot be profiled"
fi

echo
if [[ $failures -eq 0 ]]; then echo "provision profile: all checks passed"
else echo "provision profile: $failures check(s) FAILED"; exit 1; fi
