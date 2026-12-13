#!/usr/bin/env bash
# Tests for scripts/systemd/notify-uptime-kuma.sh, the example notifier the
# daily benchmark calls with `<exit status> <summary>`. A stub curl records the
# request instead of sending it.
#
# Usage: test/bench/notify_test.sh    (exit status is the result)

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NOTIFY="$REPO_ROOT/scripts/systemd/notify-uptime-kuma.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin"
cat > "$WORK/bin/curl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$@" > "$WORK/request"
EOF
chmod +x "$WORK/bin/curl"

failures=0
ok()   { printf '  ok    %s\n' "$1"; }
fail() { failures=$((failures + 1)); printf '  FAIL  %s\n' "$1"; }
check() {
    local name="$1"; shift
    if "$@"; then ok "$name"; else fail "$name"; fi
}

URL="https://kuma.example.invalid/api/push/token123"
notify() { rm -f "$WORK/request"; PATH="$WORK/bin:$PATH" BENCH_KUMA_PUSH_URL="$URL" "$NOTIFY" "$@"; }
sent() { grep -qxF -- "$1" "$WORK/request" 2>/dev/null; }

echo "notify-uptime-kuma.sh"

notify 0 "abc123: 49 ok"
check "exit 0 pushes status=up"          sent "status=up"
check "it pushes the summary as msg"     sent "msg=abc123: 49 ok"
check "it pushes to the configured URL"  sent "$URL"

notify 1 "abc123: regression beyond the noise in: x"
check "exit 1 pushes status=down"        sent "status=down"

notify 4 "abc123: the build failed"
check "exit 4 pushes status=down"        sent "status=down"

rm -f "$WORK/request"
if PATH="$WORK/bin:$PATH" BENCH_KUMA_PUSH_URL="" "$NOTIFY" 0 "x" >/dev/null 2>&1; then
    fail "it refuses without BENCH_KUMA_PUSH_URL"
else
    ok "it refuses without BENCH_KUMA_PUSH_URL"
fi
check "nothing is sent without a URL" test ! -e "$WORK/request"

if notify >/dev/null 2>&1; then fail "it refuses without arguments"
else ok "it refuses without arguments"; fi

echo
if [[ $failures -eq 0 ]]; then echo "notify-uptime-kuma.sh: all checks passed"
else echo "notify-uptime-kuma.sh: $failures check(s) FAILED"; exit 1; fi
