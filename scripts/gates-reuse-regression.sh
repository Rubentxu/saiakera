#!/usr/bin/env bash
# SAI-113 regression for the SAI-106 evidence reuse in scripts/gates.sh.
#
# Isolated: builds a synthetic git fixture with mock rustc/cargo and
# drives the real lane_default + reuse_compute (scripts/gates.sh with
# its main entry stripped, exactly like the audit probes). Asserts:
#   1. A stored PASS, a forced FAIL with reuse off, and a normal rerun
#      execute three times: the rerun cannot resurrect the first PASS
#      for the same key, while a different key's record is preserved.
#      A plain warm rerun still hits without executing (legit reuse).
#   2. The embedded Academy manual (docs/MANUAL.es.md) participates in
#      both reuse keys: changing it changes the key, removing it
#      disables reuse, an unrelated non-embedded note still hits, and
#      an unreadable input cannot yield a key.
#   3. (SAI-127) A run whose mandatory lib target emits no summary, or
#      only ignored tests, FAILs twice on the same key without ever
#      storing or hitting a PASS; a valid run afterwards still stores
#      and hits.
#   4. (SAI-131) The key binds the effective compiler and target
#      context: one-variable changes to RUSTFLAGS, the encoded flags,
#      CARGO_BUILD_TARGET (plus its per-target rustflags), the resolved
#      compiler (RUSTC, RUSTC_WRAPPER, RUSTUP_TOOLCHAIN) or project
#      Cargo configuration (.cargo/config.toml) miss and execute, the
#      unchanged context hits, an unrelated variable and an empty
#      RUSTFLAGS still hit, raw flag values never reach output or
#      stored records, and an unreadable config cannot hit.
#
# Usage: bash scripts/gates-reuse-regression.sh [path-to-gates.sh]
# Exit: 0 when every assertion holds, 1 otherwise.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script=${1:-"$root/scripts/gates.sh"}
[ -f "$script" ] || { echo "FAIL setup: gates.sh not found at $script" >&2; exit 1; }

workdir=$(mktemp -d "${TMPDIR:-/tmp}/sai113-reuse.XXXXXX")
trap 'chmod -R u+rwX "$workdir" 2>/dev/null; rm -rf "$workdir"' EXIT
mkdir -p "$workdir/scripts" "$workdir/src/planner" "$workdir/docs"
cp "$script" "$workdir/scripts/gates.sh"
sed '/^main "\$@"/,$d' "$script" >"$workdir/scripts/testlib.sh"
printf '%s\n' target/ >"$workdir/.gitignore"
printf 'initial\n' >"$workdir/Cargo.toml"
printf 'initial\n' >"$workdir/Cargo.lock"
printf 'initial\n' >"$workdir/build.rs"
printf 'initial\n' >"$workdir/README.md"
printf 'initial\n' >"$workdir/docs/MANUAL.es.md"
printf 'pub const DOCUMENT_REVISION_VERSION: u32 = 1;\npub const EVALUATOR_SEMANTIC_VERSION: u32 = 1;\npub const RENDERER_SEMANTIC_VERSION: u32 = 1;\n' >"$workdir/src/planner.rs"
printf 'pub const MEASURER_SEMANTIC_VERSION: u32 = 1;\n' >"$workdir/src/planner/measure_cache.rs"
printf 'initial\n' >"$workdir/src/lab.rs"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git -C "$workdir" init -q
git -C "$workdir" add .
git -C "$workdir" -c user.name=Review -c user.email=review@example.invalid commit -qm 'Synthetic fixture'

failures=0
ok() { echo "OK    $1"; }
bad() { echo "FAIL  $1" >&2; failures=$((failures + 1)); }
expect_contains() { # label haystack needle
    case "$2" in *"$3"*) ok "$1" ;; *) bad "$1 (missing: $3)" ;; esac
}
expect_not_contains() { # label haystack needle
    case "$2" in *"$3"*) bad "$1 (unexpected: $3)" ;; *) ok "$1" ;; esac
}
expect_rc() { # label actual expected
    if [ "$2" -eq "$3" ]; then ok "$1"; else bad "$1 (exit $2, expected $3)"; fi
}
duration_of() { # haystack -> GATE-RESULT duration_s or none
    printf '%s\n' "$1" | grep -oE 'GATE-RESULT .*duration_s=[0-9.]+' | grep -oE '[0-9.]+$' | head -n 1
}

# run_lane <SAIAKERA_GATE_REUSE> <mock cargo test rc> [mode] [VAR=value...]:
# drives the real lane_default in a fresh shell inside the fixture;
# echoes output. Extra VAR=value words are exported for that invocation
# only (SAI-131 one-variable context mutations). mode (SAI-127): valid
# emits a libtest summary with executed tests, absent exits 0 with no
# summary, ignored exits 0 with only ignored tests; a nonzero rc emits
# no summary (compile-failure shape).
run_lane() {
    (cd "$workdir" && SAIAKERA_GATE_REUSE=$1 MOCK_STATUS=$2 MOCK_MODE=${3:-valid} env ${4+"${@:4}"} bash -c '
source scripts/testlib.sh
rustc() { echo mock-rustc; }
cargo() {
    case "$*" in
        --version) echo mock-cargo ;;
        *--list) for name in "${G0_PURE_FILTERS[@]}"; do echo "${name}sample: test"; done ;;
        *)
            echo "SIMULATED-CARGO test rc=$MOCK_STATUS"
            if [ "$MOCK_STATUS" -eq 0 ]; then
                echo "     Running unittests src/lib.rs (target/debug/deps/saiakera-123)"
                case "$MOCK_MODE" in
                    absent) ;;
                    ignored) echo "test result: ok. 0 passed; 0 failed; ${#G0_PURE_FILTERS[@]} ignored; 0 measured; 0 filtered out; finished in 0.00s" ;;
                    *) echo "test result: ok. ${#G0_PURE_FILTERS[@]} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s" ;;
                esac
            fi
            return "$MOCK_STATUS"
            ;;
    esac
}
lane_default
echo "EXIT_STATUS=$?"
' scripts/gates.sh 2>&1)
}

echo "== SAI-113 part 1: forced FAIL invalidates the stored PASS (same key)"
out=$(run_lane 1 0); rc_lane=$?
# run_lane output carries EXIT_STATUS; lane rc is its last line's value.
lane_rc=$(printf '%s\n' "$out" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2)
expect_rc "1.1 first run passes" "${lane_rc:-9}" 0
expect_contains "1.1 first run is a miss" "$out" "state=miss"
expect_contains "1.1 first run executes" "$out" "SIMULATED-CARGO"
expect_contains "1.1 first run stores PASS" "$out" "REUSE-STORED"
dur_exec_1=$(duration_of "$out")

out=$(run_lane 1 0)
lane_rc=$(printf '%s\n' "$out" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2)
expect_rc "1.2 warm rerun passes" "${lane_rc:-9}" 0
expect_contains "1.2 warm rerun hits legit reuse" "$out" "state=hit"
expect_not_contains "1.2 warm rerun does not execute" "$out" "SIMULATED-CARGO"
dur_reused=$(duration_of "$out")

out=$(run_lane 0 1)
lane_rc=$(printf '%s\n' "$out" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2)
expect_rc "1.3 forced run fails" "${lane_rc:-9}" 1
expect_contains "1.3 forced run reports reuse-off" "$out" "state=unavailable reason=reuse-off"
expect_contains "1.3 forced run executes" "$out" "SIMULATED-CARGO"
expect_contains "1.3 forced run verdict FAIL" "$out" "result=FAIL"

out=$(run_lane 1 1)
lane_rc=$(printf '%s\n' "$out" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2)
expect_rc "1.4 rerun after forced FAIL still fails" "${lane_rc:-9}" 1
expect_contains "1.4 rerun is a miss, not a resurrected hit" "$out" "state=miss"
expect_not_contains "1.4 rerun must not hit" "$out" "state=hit"
expect_contains "1.4 rerun executes" "$out" "SIMULATED-CARGO"
expect_contains "1.4 rerun verdict FAIL" "$out" "result=FAIL"
dur_exec_4=$(duration_of "$out")

out=$(run_lane 1 0)
lane_rc=$(printf '%s\n' "$out" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2)
expect_rc "1.5 passing rerun re-executes and passes" "${lane_rc:-9}" 0
expect_contains "1.5 passing rerun is a miss" "$out" "state=miss"
expect_contains "1.5 passing rerun executes" "$out" "SIMULATED-CARGO"

out=$(run_lane 1 0)
expect_contains "1.6 fresh PASS hits again" "$out" "state=hit"
expect_not_contains "1.6 fresh hit does not execute" "$out" "SIMULATED-CARGO"

echo "== SAI-113 part 1b: invalidation is scoped to its own key"
printf 'changed\n' >>"$workdir/src/lab.rs"
out=$(run_lane 1 0)
expect_contains "1.7 different-key run is a miss" "$out" "state=miss"
expect_contains "1.7 different-key run stores its PASS" "$out" "REUSE-STORED"
printf 'initial\n' >"$workdir/src/lab.rs"
out=$(run_lane 0 1)
expect_contains "1.8 forced FAIL at the original key" "$out" "result=FAIL"
out=$(run_lane 1 0)
expect_contains "1.9 original-key record was invalidated (miss)" "$out" "state=miss"
printf 'changed\n' >>"$workdir/src/lab.rs"
out=$(run_lane 1 0)
expect_contains "1.10 different valid key is preserved (hit)" "$out" "state=hit"
expect_not_contains "1.10 preserved-key hit does not execute" "$out" "SIMULATED-CARGO"
printf 'initial\n' >"$workdir/src/lab.rs"
echo "INFO  executed wall times: first=${dur_exec_1:-?}s after-invalidation=${dur_exec_4:-?}s; reused wall time: ${dur_reused:-?}s"

echo "== SAI-113 part 2: embedded manual participates in both reuse keys"
get_key() { # paths-var-name -> KEY=<sha|UNAVAILABLE>
    (cd "$workdir" && bash -c '
source scripts/testlib.sh
rustc() { echo mock-rustc; }
cargo() { echo mock-cargo; }
declare -n inputs="$1"
if reuse_compute probe debug same-command "${inputs[@]}"; then
    echo "KEY=$REUSE_KEY"
else
    echo "KEY=UNAVAILABLE"
fi
' scripts/gates.sh "$1" 2>&1 | grep '^KEY=' | tail -n 1 | cut -d= -f2)
}
for paths_var in REUSE_LIB_PATHS REUSE_G0_PATHS; do
    k0=$(get_key "$paths_var")
    printf 'manual changed\n' >>"$workdir/docs/MANUAL.es.md"
    k_changed=$(get_key "$paths_var")
    printf 'initial\n' >"$workdir/docs/MANUAL.es.md"
    if [ -n "$k0" ] && [ "$k0" != UNAVAILABLE ] && [ "$k_changed" != "$k0" ]; then
        ok "2.$paths_var manual change changes the key"
    else
        bad "2.$paths_var manual change changes the key (k0=$k0 changed=$k_changed)"
    fi
    mv "$workdir/docs/MANUAL.es.md" "$workdir/target/manual.copy"
    k_removed=$(get_key "$paths_var")
    mv "$workdir/target/manual.copy" "$workdir/docs/MANUAL.es.md"
    if [ "$k_removed" = UNAVAILABLE ] || { [ -n "$k_removed" ] && [ "$k_removed" != "$k0" ]; }; then
        ok "2.$paths_var manual removal changes key or disables reuse"
    else
        bad "2.$paths_var manual removal changes key or disables reuse (k0=$k0 removed=$k_removed)"
    fi
    printf 'unrelated note\n' >>"$workdir/README.md"
    k_note=$(get_key "$paths_var")
    printf 'initial\n' >"$workdir/README.md"
    if [ -n "$k0" ] && [ "$k_note" = "$k0" ]; then
        ok "2.$paths_var unrelated non-embedded note still permits a hit"
    else
        bad "2.$paths_var unrelated non-embedded note still permits a hit (k0=$k0 note=$k_note)"
    fi
done
if [ "$(id -u)" -ne 0 ]; then
    chmod 000 "$workdir/src/lab.rs"
    k_unreadable=$(get_key REUSE_LIB_PATHS)
    chmod 644 "$workdir/src/lab.rs"
    if [ "$k_unreadable" = UNAVAILABLE ]; then
        ok "2.9 unreadable input cannot yield a hit"
    else
        bad "2.9 unreadable input cannot yield a hit (key=$k_unreadable)"
    fi
else
    echo "SKIP  2.9 unreadable input check (running as root)"
fi

echo "== SAI-127 part 3: missing execution evidence never stores or hits"
lane_rc_of() { printf '%s\n' "$1" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2; }

# Drop the PASS stored for this key in part 1b so part 3 starts on a miss.
out=$(run_lane 0 1)
expect_contains "3.0 forced FAIL clears the stored PASS" "$out" "result=FAIL"

out=$(run_lane 1 0 absent)
expect_rc "3.1 absent-evidence run fails" "$(lane_rc_of "$out")" 1
expect_contains "3.1 absent evidence named" "$out" \
    "target=lib passed=0 failed=0 ignored=0 executed=0 evidence=absent result=FAIL"
expect_contains "3.1 verdict FAIL" "$out" "result=FAIL"
expect_not_contains "3.1 absent run stores nothing" "$out" "REUSE-STORED"

out=$(run_lane 1 0 absent)
expect_rc "3.2 absent-evidence rerun fails" "$(lane_rc_of "$out")" 1
expect_contains "3.2 rerun is a miss, not a hit" "$out" "state=miss"
expect_not_contains "3.2 rerun must not hit" "$out" "state=hit"
expect_contains "3.2 rerun executes again" "$out" "SIMULATED-CARGO"
expect_not_contains "3.2 rerun stores nothing" "$out" "REUSE-STORED"

out=$(run_lane 1 0 ignored)
expect_rc "3.3 ignored-only run fails" "$(lane_rc_of "$out")" 1
expect_contains "3.3 zero execution with evidence present" "$out" \
    "target=lib passed=0 failed=0"
expect_contains "3.3 evidence present but executed=0" "$out" "executed=0 evidence=present result=FAIL"
expect_not_contains "3.3 ignored run stores nothing" "$out" "REUSE-STORED"

out=$(run_lane 1 0 ignored)
expect_rc "3.4 ignored-only rerun fails" "$(lane_rc_of "$out")" 1
expect_contains "3.4 rerun is a miss, not a hit" "$out" "state=miss"
expect_not_contains "3.4 rerun must not hit" "$out" "state=hit"
expect_not_contains "3.4 rerun stores nothing" "$out" "REUSE-STORED"

out=$(run_lane 1 0 valid)
expect_rc "3.5 valid run passes after missing-evidence runs" "$(lane_rc_of "$out")" 0
expect_contains "3.5 valid run is a miss" "$out" "state=miss"
expect_contains "3.5 valid run stores PASS" "$out" "REUSE-STORED"

out=$(run_lane 1 0 valid)
expect_rc "3.6 valid rerun passes" "$(lane_rc_of "$out")" 0
expect_contains "3.6 valid run remains reusable (hit)" "$out" "state=hit"
expect_not_contains "3.6 hit does not execute" "$out" "SIMULATED-CARGO"

echo "== SAI-131 part 4: reuse key binds the effective compiler/target context"
expect_miss_stored() { # label out
    expect_rc "$1 rc" "$(lane_rc_of "$2")" 0
    expect_contains "$1 is a miss" "$2" "state=miss"
    expect_not_contains "$1 does not hit" "$2" "state=hit"
    expect_contains "$1 executes" "$2" "SIMULATED-CARGO"
    expect_contains "$1 stores PASS" "$2" "REUSE-STORED"
}
expect_hit() { # label out
    expect_rc "$1 rc" "$(lane_rc_of "$2")" 0
    expect_contains "$1 hits" "$2" "state=hit"
    expect_not_contains "$1 does not execute" "$2" "SIMULATED-CARGO"
}

out=$(run_lane 1 0 valid)
expect_hit "4.0 unchanged context" "$out"

out=$(run_lane 1 0 valid "RUSTFLAGS=-C target-cpu=sai131ctx")
expect_miss_stored "4.1 RUSTFLAGS change" "$out"
out=$(run_lane 1 0 valid "RUSTFLAGS=-C target-cpu=sai131ctx")
expect_hit "4.1b same RUSTFLAGS" "$out"

enc_flags=$'-C\x1fsai131enc=1'
out=$(run_lane 1 0 valid "CARGO_ENCODED_RUSTFLAGS=$enc_flags")
expect_miss_stored "4.2 encoded flags change" "$out"
out=$(run_lane 1 0 valid "CARGO_ENCODED_RUSTFLAGS=$enc_flags")
expect_hit "4.2b same encoded flags" "$out"

out=$(run_lane 1 0 valid "CARGO_BUILD_TARGET=x86_64-unknown-linux-musl")
expect_miss_stored "4.3 CARGO_BUILD_TARGET change" "$out"
out=$(run_lane 1 0 valid "CARGO_BUILD_TARGET=x86_64-unknown-linux-musl" \
    "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS=-C sai131pertarget=1")
expect_miss_stored "4.3b per-target rustflags change" "$out"
out=$(run_lane 1 0 valid "CARGO_BUILD_TARGET=x86_64-unknown-linux-musl" \
    "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS=-C sai131pertarget=1")
expect_hit "4.3c same target context" "$out"
out=$(run_lane 1 0 valid "CARGO_BUILD_TARGET=x86_64-unknown-linux-musl")
expect_hit "4.3d target-only record preserved" "$out"

out=$(run_lane 1 0 valid "RUSTC=/opt/sai131ctx/bin/rustc")
expect_miss_stored "4.4 resolved compiler change" "$out"

out=$(run_lane 1 0 valid "RUSTC_WRAPPER=sccache")
expect_miss_stored "4.5 wrapper change" "$out"

out=$(run_lane 1 0 valid "RUSTUP_TOOLCHAIN=1.91.0-x86_64-unknown-linux-gnu")
expect_miss_stored "4.6 toolchain selection change" "$out"

out=$(run_lane 1 0 valid "SAI131_UNRELATED_CONTEXT=changed")
expect_hit "4.7 unrelated variable" "$out"

out=$(run_lane 1 0 valid "RUSTFLAGS=")
expect_hit "4.8 empty RUSTFLAGS equals unset" "$out"

out=$(run_lane 1 0 valid "RUSTFLAGS=-C sai131rawtoken=secretvalue")
expect_miss_stored "4.9 flagged context" "$out"
expect_not_contains "4.9 raw flag value absent from output" "$out" "sai131rawtoken"
expect_not_contains "4.9 raw flag payload absent from output" "$out" "secretvalue"
if grep -rq 'sai131rawtoken' "$workdir/target/.gates-reuse" 2>/dev/null; then
    bad "4.9 raw flag value absent from stored records"
else
    ok "4.9 raw flag value absent from stored records"
fi

mkdir -p "$workdir/.cargo"
printf '[build]\njobs = 1\n' >"$workdir/.cargo/config.toml"
out=$(run_lane 1 0 valid)
expect_miss_stored "4.10 project cargo config added" "$out"
printf '[build]\njobs = 2\n' >"$workdir/.cargo/config.toml"
out=$(run_lane 1 0 valid)
expect_miss_stored "4.10b project cargo config changed" "$out"
printf '[build]\njobs = 1\n' >"$workdir/.cargo/config.toml"
out=$(run_lane 1 0 valid)
expect_hit "4.10c same project cargo config" "$out"

if [ "$(id -u)" -ne 0 ]; then
    chmod 000 "$workdir/.cargo/config.toml"
    out=$(run_lane 1 0 valid)
    expect_rc "4.11 unreadable config rc" "$(lane_rc_of "$out")" 0
    expect_contains "4.11 unreadable config disables reuse" "$out" "state=unavailable"
    expect_not_contains "4.11 unreadable config cannot hit" "$out" "state=hit"
    expect_contains "4.11 unreadable config executes" "$out" "SIMULATED-CARGO"
    chmod 644 "$workdir/.cargo/config.toml"
else
    echo "SKIP  4.11 unreadable config check (running as root)"
fi
rm -rf "$workdir/.cargo"
out=$(run_lane 1 0 valid)
expect_hit "4.12 baseline context intact after config removal" "$out"

if [ "$failures" -ne 0 ]; then
    echo "GATES-REUSE-REGRESSION result=FAIL failures=$failures" >&2
    exit 1
fi
echo "GATES-REUSE-REGRESSION result=PASS"
exit 0
