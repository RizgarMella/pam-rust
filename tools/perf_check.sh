#!/usr/bin/env bash
# Guard against memory and speed regressions.
#
# Generates a population, runs the main commands, and fails if any uses more
# memory or time than its limit. The limits are several times what the
# commands need today, so only a real regression trips them: streaming
# commands use about 10 MB whatever the size of the population, so a command
# that starts holding the population in memory will fail here.
#
#   cargo build --release --features all-formats --bins --examples
#   tools/perf_check.sh [HOUSEHOLDS]
set -euo pipefail

HOUSEHOLDS="${1:-20000}"
TARGET="${CARGO_TARGET_DIR:-target}/release"
PAM="$TARGET/pam"
MAKE="$TARGET/examples/make_population"
MEASURE="$TARGET/examples/measure"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

"$MAKE" "$WORK/plans.xml" --households "$HOUSEHOLDS" --routes --unselected 1 \
    --boundary "$WORK/boundary.geojson" --network "$WORK/network.geojson"
"$MAKE" "$WORK/scattered.xml" --households "$HOUSEHOLDS" --routes --scatter

failed=0
# check NAME MEMORY_LIMIT_MB TIME_LIMIT_S COMMAND...
check() {
    local name="$1" memory_limit="$2" time_limit="$3"
    shift 3
    local line
    line="$("$MEASURE" "$@" 2>&1 >/dev/null | grep '^MEASURE' || true)"
    local seconds="${line#*seconds=}"; seconds="${seconds%% *}"
    local peak="${line#*peak_mb=}"; peak="${peak%% *}"
    local code="${line#*exit=}"
    local verdict="ok"
    if [ -z "$line" ] || [ "$code" != "0" ]; then
        verdict="FAILED TO RUN"
    elif awk "BEGIN{exit !($peak > $memory_limit)}"; then
        verdict="TOO MUCH MEMORY (limit $memory_limit MB)"
    elif awk "BEGIN{exit !($seconds > $time_limit)}"; then
        verdict="TOO SLOW (limit $time_limit s)"
    fi
    printf '%-28s %7s s %8s MB   %s\n' "$name" "${seconds:-?}" "${peak:-?}" "$verdict"
    [ "$verdict" = "ok" ] || failed=1
}

P="$WORK/plans.xml"
check "summary"               60  120 "$PAM" report summary "$P" --text -h hid
check "summary, 1 thread"     40  120 "$PAM" --threads 1 report summary "$P" --text -h hid
check "benchmarks"            60  120 "$PAM" report benchmarks "$P" "$WORK/bm"
check "check"                 60  120 "$PAM" check "$P"
check "sample"                60  120 "$PAM" sample "$P" "$WORK/sample" -s 0.5 --seed 1 -h hid
check "combine"               60  120 "$PAM" combine "$P" -o "$WORK/combined.xml" -f -h hid
check "crop"                  60  120 "$PAM" crop "$P" "$WORK/boundary.geojson" "$WORK/crop" -h hid
check "wipe links"            60  120 "$PAM" wipe-all-links "$P" "$WORK/wiped.xml"
check "snap"                  80  120 "$PAM" snap-facilities "$P" "$WORK/snapped.xml" "$WORK/network.geojson"
check "chain"                 60  120 "$PAM" chain "$P" "$WORK/chain.xml" --crop_to "$WORK/boundary.geojson" -s 0.5 --seed 1 --wipe_links
check "convert to saved"      60  120 "$PAM" convert "$P" "$WORK/saved.jsonl.gz"
check "convert to parquet"   160  120 "$PAM" convert "$P" "$WORK/tables.parquet"
# scattered households are regrouped on disk in chunks: memory follows the chunk size, not the population
check "scattered, 8 MB chunks" 60 240 "$PAM" report summary "$WORK/scattered.xml" --text -h hid --regroup_chunk_mb 8

if [ "$failed" = "1" ]; then
    echo "Performance check failed."
    exit 1
fi
echo "Performance check passed."
