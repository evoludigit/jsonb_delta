#!/usr/bin/env bash
# Install a release tarball on a clean Debian system and use it.
#
# Usage, as root in a throwaway container:
#   scripts/test_release_tarball.sh <tarball> <pg-major>
set -euo pipefail

tarball="$1"
major="$2"
export DEBIAN_FRONTEND=noninteractive

apt-get update -qq
apt-get install -y -qq postgresql-common ca-certificates >/dev/null
/usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y >/dev/null
apt-get install -y -qq "postgresql-$major" >/dev/null

owners() { stat -c '%u:%g %a %n' / /usr /usr/lib /usr/lib/postgresql /usr/share; }
before="$(owners)"
tar -xzf "$tarball" -C /
diff <(echo "$before") <(owners) || { echo "ERROR: the tarball changes system directories" >&2; exit 1; }
pg_ctlcluster "$major" main start 2>/dev/null || pg_ctlcluster "$major" main status

sql() { runuser -u postgres -- psql -v ON_ERROR_STOP=1 -qAtc "$1"; }
sql "CREATE EXTENSION jsonb_delta"
got="$(sql "SELECT jsonb_apply_changeset('{\"price\": 1.50}', '[{\"op\": \"set\", \"path\": \"x\", \"value\": 1}]')")"
want='{"x": 1, "price": 1.50}'
[[ "$got" == "$want" ]] || { echo "ERROR: got $got, want $want" >&2; exit 1; }

# shellcheck source=/dev/null
. /etc/os-release
echo "OK: jsonb_delta $(sql "SELECT extversion FROM pg_extension WHERE extname = 'jsonb_delta'")" \
  "on PostgreSQL $major, $PRETTY_NAME"
