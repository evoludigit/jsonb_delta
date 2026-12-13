#!/usr/bin/env bash
#
# notify-uptime-kuma.sh — report a daily benchmark run to an Uptime Kuma push
# monitor. bench_daily.sh calls it as `--notify` with two arguments:
#
#   notify-uptime-kuma.sh <exit status> <one-line summary>
#
# Exit 0 pushes status=up, anything else status=down, with the summary as the
# message. Set the monitor's heartbeat interval a little over a day: a night on
# which the box never got quiet sends nothing (bench_daily.sh does not notify
# refusals), and the missing heartbeat raises the alert.
#
# The push URL carries the monitor's token, so it comes from the environment
# (the unit's EnvironmentFile), never from the repository:
#
#   BENCH_KUMA_PUSH_URL=https://kuma.example/api/push/<token>

set -euo pipefail

[[ $# -eq 2 ]] || { echo "usage: $0 <exit status> <summary>" >&2; exit 64; }
[[ -n "${BENCH_KUMA_PUSH_URL:-}" ]] || { echo "$0: BENCH_KUMA_PUSH_URL is not set" >&2; exit 78; }

status=down
[[ "$1" == 0 ]] && status=up

curl --fail --silent --show-error --max-time 30 --get \
    --data-urlencode "status=$status" \
    --data-urlencode "msg=$2" \
    "$BENCH_KUMA_PUSH_URL"
