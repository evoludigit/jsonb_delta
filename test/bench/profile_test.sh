#!/usr/bin/env bash
# Tests for scripts/bench_profile.sh.
#
# Each case builds a fake machine under a temporary BENCH_SYSROOT (proc, sys, etc
# and a stub pg_config), so the expected profile is known exactly and the test
# does not depend on the host it runs on.
#
# Usage: test/bench/profile_test.sh    (exit status is the result)

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PROFILE="$REPO_ROOT/scripts/bench_profile.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

failures=0
passes=0

ok()   { passes=$((passes + 1)); printf '  ok    %s\n' "$1"; }
fail() { failures=$((failures + 1)); printf '  FAIL  %s\n' "$1"; [[ -n "${2:-}" ]] && printf '        %s\n' "$2"; }

# A small machine: 1 socket, 2 cores, 2 threads each, SMT on.
# Every argument overrides one default so a case can change exactly one field.
make_machine() {
    local root="$1"; shift
    local governor=performance driver=intel_cpufreq no_turbo=0 smt=on
    local kernel=6.12.115-amd64 mem_kb=98765432 pg="PostgreSQL 17.12"
    local configure="'--prefix=/usr' '--with-llvm'" model="Test CPU @ 3.60GHz"
    local os='Debian GNU/Linux 13 (trixie)' hypervisor=""
    local kv
    for kv in "$@"; do
        case "$kv" in
            governor=*)   governor="${kv#*=}" ;;
            driver=*)     driver="${kv#*=}" ;;
            no_turbo=*)   no_turbo="${kv#*=}" ;;
            smt=*)        smt="${kv#*=}" ;;
            kernel=*)     kernel="${kv#*=}" ;;
            mem_kb=*)     mem_kb="${kv#*=}" ;;
            pg=*)         pg="${kv#*=}" ;;
            configure=*)  configure="${kv#*=}" ;;
            model=*)      model="${kv#*=}" ;;
            os=*)         os="${kv#*=}" ;;
            hypervisor=*) hypervisor="${kv#*=}" ;;
            *) echo "make_machine: unknown override $kv" >&2; exit 2 ;;
        esac
    done

    mkdir -p "$root/proc/sys/kernel" "$root/etc" "$root/bin" \
             "$root/sys/devices/system/cpu/smt" \
             "$root/sys/devices/system/cpu/intel_pstate" \
             "$root/sys/devices/system/cpu/cpufreq/policy0" \
             "$root/sys/class/dmi/id"

    local p core flags="fpu sse2${hypervisor:+ hypervisor}"
    : > "$root/proc/cpuinfo"
    for p in 0 1 2 3; do
        core=$((p % 2))
        printf 'processor\t: %s\nmodel name\t: %s\nphysical id\t: 0\ncore id\t\t: %s\nflags\t\t: %s\n\n' \
            "$p" "$model" "$core" "$flags" >> "$root/proc/cpuinfo"
        mkdir -p "$root/sys/devices/system/cpu/cpu$p/cpufreq"
        echo "$governor" > "$root/sys/devices/system/cpu/cpu$p/cpufreq/scaling_governor"
    done
    printf 'MemTotal:       %s kB\nMemFree:          1234 kB\n' "$mem_kb" > "$root/proc/meminfo"
    printf '%s\n' "$kernel" > "$root/proc/sys/kernel/osrelease"
    printf 'NAME="Debian GNU/Linux"\nPRETTY_NAME="%s"\n' "$os" > "$root/etc/os-release"
    echo "$smt" > "$root/sys/devices/system/cpu/smt/control"
    echo "$no_turbo" > "$root/sys/devices/system/cpu/intel_pstate/no_turbo"
    echo "$driver" > "$root/sys/devices/system/cpu/cpufreq/policy0/scaling_driver"
    echo "Test Vendor" > "$root/sys/class/dmi/id/sys_vendor"
    echo "Test Board" > "$root/sys/class/dmi/id/product_name"
    printf '1.00 0.50 0.25 1/100 4242\n' > "$root/proc/loadavg"

    cat > "$root/bin/pg_config" <<EOF
#!/usr/bin/env bash
case "\$1" in
    --version)   echo "$pg" ;;
    --configure) echo "$configure" ;;
    *) exit 1 ;;
esac
EOF
    chmod +x "$root/bin/pg_config"
}

# Run the profile script against a fake machine; prints its stdout.
profile_of() {
    local root="$1"
    BENCH_SYSROOT="$root" "$PROFILE" --pg-config "$root/bin/pg_config"
}

field() { sed -n "s/^$1: *//p"; }

# check NAME CMD...: pass when the command succeeds.
check() {
    local name="$1"; shift
    if "$@"; then ok "$name"; else fail "$name"; fi
}

is_hex12() { [[ "$1" =~ ^[0-9a-f]{12}$ ]]; }

expect_field() {
    local name="$1" out="$2" key="$3" want="$4" got
    got="$(field "$key" <<<"$out")"
    if [[ "$got" == "$want" ]]; then ok "$name"
    else fail "$name" "$key: want '$want', got '$got'"; fi
}

id_of() { profile_of "$1" | field profile_id; }

echo "bench_profile.sh"

# --- fields -----------------------------------------------------------------
make_machine "$WORK/base"
if ! base_out="$(profile_of "$WORK/base")"; then
    fail "runs on a complete fake machine" "exit status $?"
    base_out=""
fi

expect_field "reports the CPU model"              "$base_out" cpu            "Test CPU @ 3.60GHz"
expect_field "counts physical cores"              "$base_out" cores          "2"
expect_field "counts hardware threads"            "$base_out" threads        "4"
expect_field "reports SMT state"                  "$base_out" smt            "on"
expect_field "reports RAM in GiB"                 "$base_out" ram_gib        "94"
expect_field "reports the kernel"                 "$base_out" kernel         "6.12.115-amd64"
expect_field "reports the OS"                     "$base_out" os             "Debian GNU/Linux 13 (trixie)"
expect_field "reports bare metal"                 "$base_out" virt           "none"
expect_field "reports the board"                  "$base_out" board          "Test Vendor Test Board"
expect_field "reports the governor"               "$base_out" governor       "performance"
expect_field "reports the scaling driver"         "$base_out" scaling_driver "intel_cpufreq"
expect_field "reports turbo on (intel_pstate)"    "$base_out" turbo          "on"
expect_field "reports the PostgreSQL version"     "$base_out" pg_version     "PostgreSQL 17.12"

check "reports a PostgreSQL build digest" is_hex12 "$(field pg_build <<<"$base_out")"
check "reports a 12-hex profile id"       is_hex12 "$(field profile_id <<<"$base_out")"

make_machine "$WORK/mixed"
echo powersave > "$WORK/mixed/sys/devices/system/cpu/cpu3/cpufreq/scaling_governor"
expect_field "lists every governor in use" "$(profile_of "$WORK/mixed")" governor "performance,powersave"

make_machine "$WORK/vm" hypervisor=yes
expect_field "reports a hypervisor" "$(profile_of "$WORK/vm")" virt "hypervisor"

make_machine "$WORK/boost"
rm -r "$WORK/boost/sys/devices/system/cpu/intel_pstate"
echo 0 > "$WORK/boost/sys/devices/system/cpu/cpufreq/boost"
expect_field "reports turbo off (cpufreq boost)" "$(profile_of "$WORK/boost")" turbo "off"

make_machine "$WORK/nofreq"
rm -r "$WORK/nofreq/sys/devices/system/cpu/intel_pstate" \
      "$WORK/nofreq/sys/devices/system/cpu/cpufreq" \
      "$WORK/nofreq/sys/devices/system/cpu/cpu"*/cpufreq
nofreq_out="$(profile_of "$WORK/nofreq")"
expect_field "reports no governor when cpufreq is absent" "$nofreq_out" governor       "none"
expect_field "reports no driver when cpufreq is absent"   "$nofreq_out" scaling_driver "none"
expect_field "reports unknown turbo when not exposed"     "$nofreq_out" turbo          "unknown"

# The Hetzner script describes its remote host with `ssh host bash -s -- ARGS < script`.
from_stdin() {
    [[ "$(BENCH_SYSROOT="$WORK/base" bash -s -- --pg-config "$WORK/base/bin/pg_config" \
            < "$PROFILE")" == "$base_out" ]]
}
check "gives the same profile when piped to bash -s" from_stdin

refuses() { ! BENCH_SYSROOT="$WORK/base" "$PROFILE" "$@" >/dev/null 2>&1; }
check "refuses a pg_config that does not exist" refuses --pg-config "$WORK/does-not-exist"
check "rejects an unknown argument"             refuses --bogus

# --- profile id -------------------------------------------------------------
base_id="$(id_of "$WORK/base")"

make_machine "$WORK/again"
same_id()    { [[ "$(id_of "$1")" == "$base_id" ]]; }
changed_id() { [[ "$(id_of "$1")" != "$base_id" ]]; }

check "same machine gives the same id" same_id "$WORK/again"

printf '9.99 9.99 9.99 9/999 1\n' > "$WORK/again/proc/loadavg"
check "load does not change the id" same_id "$WORK/again"

# Every field that changes how fast the same code runs must start a new baseline.
for change in governor=powersave no_turbo=1 smt=off kernel=6.12.116-amd64 \
              mem_kb=12345678 "pg=PostgreSQL 17.13" "configure='--prefix=/usr'" \
              "model=Other CPU" "os=Debian GNU/Linux 14" driver=acpi-cpufreq \
              hypervisor=yes; do
    rm -rf "$WORK/changed"
    make_machine "$WORK/changed" "$change"
    check "changing ${change%%=*} changes the id" changed_id "$WORK/changed"
done

echo
if [[ $failures -eq 0 ]]; then
    echo "bench_profile.sh: all $passes checks passed"
else
    echo "bench_profile.sh: $failures of $((passes + failures)) checks FAILED"
    exit 1
fi
