#!/usr/bin/env bash
#
# bench_profile.sh — print the machine profile a benchmark result is keyed to.
#
# A timing means something only next to the machine that produced it. This prints
# that machine as `key: value` lines, ending with `profile_id`: a short hash of
# every field that changes how fast the same code runs (CPU, cores, SMT, RAM,
# kernel, OS, frequency policy, turbo, PostgreSQL version and build). Two runs with
# the same profile_id are comparable; a new id starts a new baseline.
#
# It is self-contained, so it also describes a remote host:
#
#   scripts/bench_profile.sh --pg-config /usr/lib/postgresql/17/bin/pg_config
#   ssh host bash -s -- --pg-config PATH < scripts/bench_profile.sh
#
# BENCH_SYSROOT (default empty) prefixes every /proc, /sys and /etc path read;
# the tests point it at a fake machine.

set -euo pipefail

ROOT="${BENCH_SYSROOT:-}"
CPU="$ROOT/sys/devices/system/cpu"

die() { printf 'bench_profile: %s\n' "$*" >&2; exit 1; }

# First line of a file, or the fallback if it is missing or unreadable.
read_or() {
    local v=""
    [[ -r "$1" ]] && v="$(head -n1 "$1")"
    echo "${v:-$2}"
}

sha12() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum
    else shasum -a 256
    fi | cut -c1-12
}

pg_config=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --pg-config) [[ $# -ge 2 ]] || die "--pg-config needs a path"; pg_config="$2"; shift 2 ;;
        *) die "unknown argument: $1 (usage: $0 [--pg-config PATH])" ;;
    esac
done
[[ -n "$pg_config" ]] || pg_config="$(command -v pg_config || true)"
[[ -n "$pg_config" && -x "$pg_config" ]] || die "pg_config not found or not executable: '${pg_config}'"

cpuinfo="$ROOT/proc/cpuinfo"
[[ -r "$cpuinfo" ]] || die "cannot read $cpuinfo"

cpu_model="$(sed -n 's/^model name[[:space:]]*: *//p' "$cpuinfo" | head -n1)"
threads="$(grep -c '^processor' "$cpuinfo")"
# Distinct (socket, core) pairs; a VM that hides topology counts one per thread.
cores="$(awk -F': *' '/^physical id/ {s=$2} /^core id/ {print s "/" $2}' "$cpuinfo" | sort -u | wc -l)"
[[ "$cores" -gt 0 ]] || cores="$threads"
if grep -qE '^flags.*\bhypervisor\b' "$cpuinfo"; then virt=hypervisor; else virt=none; fi

mem_kb="$(awk '/^MemTotal:/ {print $2}' "$ROOT/proc/meminfo" 2>/dev/null)"
[[ "$mem_kb" =~ ^[0-9]+$ ]] || die "cannot read MemTotal from $ROOT/proc/meminfo"
ram_gib=$(( (mem_kb + 524288) / 1048576 ))

# Every governor in use, comma-separated: one CPU left on powersave is a finding.
shopt -s nullglob
governor_files=("$CPU"/cpu[0-9]*/cpufreq/scaling_governor)
shopt -u nullglob
governor=none
if [[ ${#governor_files[@]} -gt 0 ]]; then
    governor="$(sort -u "${governor_files[@]}" | paste -sd, -)"
fi

# intel_pstate inverts the sense (no_turbo); other drivers expose cpufreq/boost.
turbo_state() { if [[ "$1" == "$2" ]]; then echo on; else echo off; fi; }
turbo=unknown
if [[ -r "$CPU/intel_pstate/no_turbo" ]]; then
    turbo="$(turbo_state "$(read_or "$CPU/intel_pstate/no_turbo" 1)" 0)"
elif [[ -r "$CPU/cpufreq/boost" ]]; then
    turbo="$(turbo_state "$(read_or "$CPU/cpufreq/boost" 0)" 1)"
fi

os="$(sed -n 's/^PRETTY_NAME="\{0,1\}\([^"]*\)"\{0,1\}$/\1/p' "$ROOT/etc/os-release" 2>/dev/null | head -n1)"

identity="$(cat <<EOF
cpu: ${cpu_model:-unknown}
cores: $cores
threads: $threads
smt: $(read_or "$CPU/smt/control" unknown)
ram_gib: $ram_gib
kernel: $(read_or "$ROOT/proc/sys/kernel/osrelease" unknown)
os: ${os:-unknown}
virt: $virt
board: $(read_or "$ROOT/sys/class/dmi/id/sys_vendor" unknown) $(read_or "$ROOT/sys/class/dmi/id/product_name" unknown)
governor: $governor
scaling_driver: $(read_or "$CPU/cpufreq/policy0/scaling_driver" none)
turbo: $turbo
pg_version: $("$pg_config" --version)
pg_build: $("$pg_config" --configure | sha12)
EOF
)"

printf '%s\n' "$identity"
printf 'profile_id: %s\n' "$(printf '%s\n' "$identity" | sha12)"
