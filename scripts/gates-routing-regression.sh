#!/usr/bin/env bash
# SAI-118 regression for scripts/gates.sh selection guards and impact
# routing composition.
#
# Isolated: builds a synthetic git fixture with mock cargo and drives
# the real g1 (+ assert_selected/assert_executed_nonzero) and impact
# classification (scripts/gates.sh with its main entry stripped,
# exactly like the reuse regression / audit probes). Asserts:
#   1. g1 rejects empty selections loudly: an unmatched filter FAILs
#      naming the selector (count=0) without running; a mixed
#      valid+misspelled list FAILs naming the missing selector; a
#      selection that lists tests but executes zero FAILs even though
#      cargo exits 0. A matched filter PASSes when the aggregate
#      across binaries executes tests (individual empty binaries are
#      permitted). SAI-127 adds: a filtered g1 with no libtest summary
#      at all FAILs with evidence=absent, and the mandatory-target
#      lanes (mcp lib + mcp_stdio, combined-backend, direct) FAIL
#      when their target is absent or ignored-only, without storing
#      a reuse PASS. SAI-195 adds: the mock list names all four
#      explicitly selected stdio clients (cases 1.8-1.10 sum over
#      four executed steps, not two), a missing required name and
#      an empty list FAIL even behind green targets (1.10b/1.10c),
#      and a real failing stdio test blocks with failures retained
#      per test (1.10d).
#   2. Impact routing composes the union of known classes once, inert
#      docs-only/packaging companions never escalate a known change,
#      direct contracts route (academy-manual, mcp-contract,
#      combined-backend resting contact), and unknown/empty input
#      stays conservative (full lane set). SAI-132 adds: a failed
#      untracked scan (hard failure or partial output) and a failed
#      sort merge beside a README change route unknown with the
#      failure reason and the full lane set, never docs-only; a
#      scan that succeeds with zero untracked files keeps the cheap
#      docs-only path (confirmed-empty, not unknown).
#   3. (SAI-141) One executed plan per change: manual+MCP, render+
#      physics and uncertain Git state select the exact executed lanes;
#      a certification+render mix collapses only the equivalent
#      duplicates (default>g0, direct>g2) with PLAN-COLLAPSE reporting;
#      plan-has agrees (collapsed lane not in plan, alias lane invalid);
#      and the regressions runner executes the three suites in
#      isolated stub processes, serial and bounded-parallel with
#      identical retained results, propagates a child failure while
#      retaining every suite's output, and rejects invalid jobs.
#   4. (SAI-175) SDK/native-schema/recipe boundaries: an SDK binding
#      change routes lane sdk only; a Rust schema-seam/type change
#      routes g2+mcp+sdk (never unknown-full without the typed
#      compatibility check); mcp and modules (render-resolution)
#      changes also route sdk; a mixed SDK+schema change unions
#      once with sdk never collapsed; certification includes sdk;
#      recipe data routes lane direct only; the SDK README and
#      examples prose are inert docs-only, a routed docs-only run
#      executes no step at all, and impact-check accepts and
#      cross-checks the three new declared classes.
#
# Usage: bash scripts/gates-routing-regression.sh [path-to-gates.sh]
# Exit: 0 when every assertion holds, 1 otherwise.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script=${1:-"$root/scripts/gates.sh"}
[ -f "$script" ] || { echo "FAIL setup: gates.sh not found at $script" >&2; exit 1; }

workdir=$(mktemp -d "${TMPDIR:-/tmp}/sai118-routing.XXXXXX")
trap 'chmod -R u+rwX "$workdir" 2>/dev/null; rm -rf "$workdir"' EXIT
mkdir -p "$workdir/scripts" "$workdir/src/planner" \
    "$workdir/src/motion/physics" "$workdir/src/motion/contact" \
    "$workdir/docs" "$workdir/fixtures" "$workdir/pipelines" \
    "$workdir/examples" "$workdir/tests" \
    "$workdir/sdk/typescript/src" "$workdir/sdk/typescript/examples" \
    "$workdir/docs/examples/action-cinema/procedural/catalog-folder/recipes" \
    "$workdir/docs/examples/action-cinema/procedural/catalog-folder/cameras"
cp "$script" "$workdir/scripts/gates.sh"
sed '/^main "\$@"/,$d' "$script" >"$workdir/scripts/testlib.sh"
printf '%s\n' target/ >"$workdir/.gitignore"
printf 'pub const DOCUMENT_REVISION_VERSION: u32 = 1;\npub const EVALUATOR_SEMANTIC_VERSION: u32 = 1;\npub const RENDERER_SEMANTIC_VERSION: u32 = 1;\n' >"$workdir/src/planner.rs"
printf 'pub const MEASURER_SEMANTIC_VERSION: u32 = 1;\n' >"$workdir/src/planner/measure_cache.rs"
printf 'initial\n' >"$workdir/src/academy.rs"
fixture_files=(
    docs/MANUAL.es.md src/lab.rs src/modules.rs
    src/motion/physics/tests.rs src/motion/contact/parry_backend.rs
    src/mcp.rs tests/mcp_stdio.rs pipelines/release.pipeline.kts
    pipelines/certification.pipeline.kts examples/camera.json
    Cargo.toml Cargo.lock build.rs README.md
    scripts/gates-reuse-regression.sh scripts/gates-routing-regression.sh
    scripts/gates-parity-regression.sh
    src/discovery.rs src/planner.rs src/academy.rs
    sdk/typescript/src/transport.ts sdk/typescript/src/generated.ts
    sdk/typescript/examples/minimal-consumer.mjs sdk/typescript/README.md
    docs/examples/action-cinema/procedural/catalog-folder/recipes/boat.json
    docs/examples/action-cinema/procedural/catalog-folder/cameras/harbor-wide.json
    docs/examples/action-cinema/local-note.md
)
for f in "${fixture_files[@]}"; do printf 'initial\n' >"$workdir/$f"; done
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git -C "$workdir" init -q
git -C "$workdir" add .
git -C "$workdir" -c user.name=Review -c user.email=review@example.invalid commit -qm 'Synthetic fixture'
mkdir -p "$workdir/target"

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

# ---- part 1: g1 selection guards (mock cargo) -------------------------
run_g1() { # filters... ; uses $MOCK_LIST / $MOCK_RUN files, echoes output
    (cd "$workdir" && MOCK_LIST="$workdir/target/mock-list.txt" \
        MOCK_RUN="$workdir/target/mock-run.txt" \
        MOCK_RUN_STDIO="$workdir/target/mock-run-stdio.txt" \
        MOCK_STDIO_RC=${MOCK_STDIO_RC:-0} \
        MOCK_LANE=${MOCK_LANE:-g1} bash -c '
source scripts/testlib.sh
cargo() {
    case "$*" in
        *tree*) printf "%s\n" "serde_json v1" "parry3d v1" "rapier3d v1" ;;
        --version) echo mock-cargo ;;
        *--list*) cat "$MOCK_LIST" ;;
        *"--test mcp_stdio"*) cat "$MOCK_RUN_STDIO"; return "$MOCK_STDIO_RC" ;;
        *) cat "$MOCK_RUN" ;;
    esac
}
if [ "$MOCK_LANE" = g1 ]; then g1 "$@"; else "${MOCK_LANE}" "$@"; fi
echo "EXIT_STATUS=$?"
' scripts/gates.sh "$@" 2>&1)
}
g1_rc() { printf '%s\n' "$1" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2; }

printf '%s\n' 'scene::alpha: test' 'other::beta: test' >"$workdir/target/mock-list.txt"
cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/release/deps/saiakera-123)
running 1 test
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s
     Running unittests src/main.rs (target/release/deps/saiakera-456)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s
EOF

echo "== SAI-118 part 1: g1 rejects empty selections"
out=$(run_g1 cadena_inexistente)
expect_rc "1.1 unmatched filter fails" "$(g1_rc "$out")" 1
expect_contains "1.1 missing selector named" "$out" \
    "SELECTED gate=g1 filter=cadena_inexistente count=0"
expect_contains "1.1 verdict FAIL" "$out" "gate=g1" 
expect_contains "1.1 gate result FAIL" "$out" "GATE-RESULT gate=g1"
expect_not_contains "1.1 test step skipped" "$out" "test result: ok. 1 passed"

out=$(run_g1 scene::)
expect_rc "1.2 matched filter passes (empty binary permitted)" "$(g1_rc "$out")" 0
expect_contains "1.2 selector count" "$out" "SELECTED gate=g1 filter=scene:: count=1"
expect_contains "1.2 aggregate executed" "$out" "EXECUTED-RESULT gate=g1 passed=1 failed=0 executed=1"

out=$(run_g1 scene:: fantasma::)
expect_rc "1.3 mixed valid+misspelled fails" "$(g1_rc "$out")" 1
expect_contains "1.3 valid selector counted" "$out" \
    "SELECTED gate=g1 filter=scene:: count=1"
expect_contains "1.3 missing selector named" "$out" \
    "SELECTED gate=g1 filter=fantasma:: count=0"

cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/release/deps/saiakera-123)
running 0 tests
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 8 filtered out; finished in 0.00s
EOF
out=$(run_g1 scene::)
expect_rc "1.4 zero executed fails despite cargo exit 0" "$(g1_rc "$out")" 1
expect_contains "1.4 executed guard fires" "$out" \
    "EXECUTED-RESULT gate=g1 passed=0 failed=0 executed=0"
expect_contains "1.4 zero-executed message" "$out" "zero executed tests"

out=$(run_g1)
expect_rc "1.5 unfiltered zero-executed fails" "$(g1_rc "$out")" 1
expect_contains "1.5 executed guard fires" "$out" "executed=0"

echo "== SAI-127 part 1b: g1 requires summary evidence; lanes require their targets"
cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/release/deps/saiakera-123)
running 2 tests
EOF
out=$(run_g1 scene::)
expect_rc "1.6 filtered g1 with no summary fails" "$(g1_rc "$out")" 1
expect_contains "1.6 absent evidence reported" "$out" \
    "EXECUTED-RESULT gate=g1 passed=0 failed=0 executed=0 targets=0 evidence=absent"
expect_contains "1.6 no-evidence message" "$out" "no test-result evidence"

cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/release/deps/saiakera-123)
running 1 test
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s
     Running unittests src/main.rs (target/release/deps/saiakera-456)
running 0 tests
EOF
out=$(run_g1 scene::)
expect_rc "1.7 valid selection with unrelated summary-less target passes" "$(g1_rc "$out")" 0
expect_contains "1.7 aggregate evidence from lib" "$out" \
    "EXECUTED-RESULT gate=g1 passed=1 failed=0 executed=1 targets=1 evidence=present"

# SAI-195: the mock list must name every stdio client gates.sh lane_mcp
# selects explicitly — all four real tests in tests/mcp_stdio.rs.
# Listing only two made assert_selected fail the other two filters, so
# the passing case (1.10) could never pass and a renamed/removed test
# would hide behind a green fixture.
printf '%s\n' 'mcp::tests::sample: test' \
    'cliente_real_negocia_diagnostica_y_cancela: test' \
    'cliente_real_lee_el_rango_de_reloj_sin_dibujar: test' \
    'cliente_real_usa_el_endpoint_opt_in_de_trabajos: test' \
    'cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar: test' \
    >"$workdir/target/mock-list.txt"
cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/debug/deps/saiakera-123)
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
EOF
cat >"$workdir/target/mock-run-stdio.txt" <<'EOF'
     Running tests/mcp_stdio.rs (target/debug/deps/mcp_stdio-123)
test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
EOF
MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.8 passing lib cannot mask ignored mcp_stdio" "$(g1_rc "$out")" 1
expect_contains "1.8 lib executed" "$out" \
    "TARGET-EXECUTED-RESULT gate=lane-mcp target=lib passed=1 failed=0 ignored=0 executed=1 evidence=present result=PASS"
expect_contains "1.8 mcp_stdio zero-execution named" "$out" \
    "TARGET-EXECUTED-RESULT gate=lane-mcp target=mcp_stdio passed=0 failed=0 ignored=4 executed=0 evidence=present result=FAIL"
expect_contains "1.8 gate result FAIL" "$out" "GATE-RESULT gate=lane-mcp"

cat >"$workdir/target/mock-run-stdio.txt" <<'EOF'
     Running tests/mcp_stdio.rs (target/debug/deps/mcp_stdio-123)
running 1 test
EOF
MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.9 absent mcp_stdio evidence fails" "$(g1_rc "$out")" 1
expect_contains "1.9 mcp_stdio evidence absent distinguished" "$out" \
    "target=mcp_stdio passed=0 failed=0 ignored=0 executed=0 evidence=absent result=FAIL"
expect_contains "1.9 lib still reported" "$out" "target=lib passed=1"

cat >"$workdir/target/mock-run-stdio.txt" <<'EOF'
     Running tests/mcp_stdio.rs (target/debug/deps/mcp_stdio-123)
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
EOF
MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.10 both mcp targets executed passes" "$(g1_rc "$out")" 0
expect_contains "1.10 mcp_stdio executed" "$out" \
    "target=mcp_stdio passed=4 failed=0 ignored=0 executed=4 evidence=present result=PASS"
expect_contains "1.10 fourth stdio selector counted" "$out" \
    "SELECTED gate=lane-mcp filter=cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar count=1"

# SAI-195: every blocking shape for the four named stdio contracts.
# Missing one required name fails even when the executed targets are
# green; an empty list fails every selector; a real failing test
# (cargo exits nonzero, summary carries failed>0) blocks the gate
# while the per-test failure stays retained in the target line.
printf '%s\n' 'mcp::tests::sample: test' \
    'cliente_real_negocia_diagnostica_y_cancela: test' \
    'cliente_real_lee_el_rango_de_reloj_sin_dibujar: test' \
    'cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar: test' \
    >"$workdir/target/mock-list.txt"
MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.10b missing required stdio name fails" "$(g1_rc "$out")" 1
expect_contains "1.10b missing selector named" "$out" \
    "SELECTED gate=lane-mcp filter=cliente_real_usa_el_endpoint_opt_in_de_trabajos count=0"
expect_contains "1.10b green targets cannot mask missing name" "$out" \
    "target=mcp_stdio passed=3 failed=0 ignored=0 executed=3 evidence=present result=PASS"

: >"$workdir/target/mock-list.txt"
MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.10c empty selection list fails" "$(g1_rc "$out")" 1
expect_contains "1.10c empty list names missing selector" "$out" \
    "SELECTED gate=lane-mcp filter=cliente_real_negocia_diagnostica_y_cancela count=0"
expect_contains "1.10c mcp_stdio evidence absent" "$out" \
    "target=mcp_stdio passed=0 failed=0 ignored=0 executed=0 evidence=absent result=FAIL"

printf '%s\n' 'mcp::tests::sample: test' \
    'cliente_real_negocia_diagnostica_y_cancela: test' \
    'cliente_real_lee_el_rango_de_reloj_sin_dibujar: test' \
    'cliente_real_usa_el_endpoint_opt_in_de_trabajos: test' \
    'cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar: test' \
    >"$workdir/target/mock-list.txt"
cat >"$workdir/target/mock-run-stdio.txt" <<'EOF'
     Running tests/mcp_stdio.rs (target/debug/deps/mcp_stdio-123)
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.00s
EOF
MOCK_STDIO_RC=101 MOCK_LANE=lane_mcp out=$(run_g1)
expect_rc "1.10d real failing stdio test blocks" "$(g1_rc "$out")" 1
expect_contains "1.10d failing step retained" "$out" "result=FAIL cmd=cargo"
expect_contains "1.10d per-test failures retained" "$out" \
    "target=mcp_stdio passed=0 failed=4 ignored=0 executed=4 evidence=present result=PASS"
expect_contains "1.10d gate result FAIL" "$out" "GATE-RESULT gate=lane-mcp"
MOCK_STDIO_RC=0

printf '%s\n' 'motion::physics::tests::sim::parry_backend_agrees_on_resting_contact: test' \
    >"$workdir/target/mock-list.txt"
cat >"$workdir/target/mock-run.txt" <<'EOF'
     Running unittests src/lib.rs (target/debug/deps/saiakera-123)
test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
EOF
MOCK_LANE=lane_combined_backend out=$(run_g1)
expect_rc "1.11 ignored-only combined-backend fails" "$(g1_rc "$out")" 1
expect_contains "1.11 combined zero execution named" "$out" \
    "TARGET-EXECUTED-RESULT gate=lane-combined-backend target=lib passed=0 failed=0 ignored=1 executed=0 evidence=present result=FAIL"
expect_not_contains "1.11 ignored run stores no PASS" "$out" "REUSE-STORED"

printf '%s\n' 'lab::tests::a: test' 'modules::tests::b: test' \
    'diagnose::tests::c: test' 'academy::tests::d: test' \
    >"$workdir/target/mock-list.txt"
MOCK_LANE=lane_direct out=$(run_g1)
expect_rc "1.12 ignored-only direct fails" "$(g1_rc "$out")" 1
expect_contains "1.12 direct zero execution named" "$out" \
    "TARGET-EXECUTED-RESULT gate=lane-direct target=lib"
expect_not_contains "1.12 ignored direct stores no PASS" "$out" "REUSE-STORED"
MOCK_LANE=g1

# ---- part 2: impact composition ---------------------------------------
impact_of() { # paths... -> IMPACT-RESULT line (files restored after)
    local p out
    for p in "$@"; do printf 'changed\n' >"$workdir/$p"; done
    out=$(cd "$workdir" && bash scripts/gates.sh impact --base HEAD 2>&1 \
        | grep '^IMPACT-RESULT')
    for p in "$@"; do printf 'initial\n' >"$workdir/$p"; done
    printf '%s' "$out"
}

echo "== SAI-118 part 2: impact routing (union, inert companions, direct contracts)"
line=$(impact_of src/lab.rs)
expect_contains "2.1 lab alone" "$line" \
    "class=render-resolution"
expect_contains "2.1 lab lanes" "$line" \
    "lanes=default,direct,media,gpu-render-parity,sdk"

line=$(impact_of README.md src/lab.rs)
expect_contains "2.2 inert note does not escalate lab" "$line" \
    "class=render-resolution"
expect_contains "2.2 inert note keeps lab lanes" "$line" \
    "lanes=default,direct,media,gpu-render-parity,sdk"

line=$(impact_of src/modules.rs)
expect_contains "2.3 modules render-resolution" "$line" \
    "class=render-resolution"

line=$(impact_of examples/camera.json)
expect_contains "2.4 camera-only" "$line" \
    "class=camera-only"
expect_contains "2.4 camera lanes" "$line" "lanes=default,direct,media"

line=$(impact_of docs/MANUAL.es.md)
expect_contains "2.5 embedded manual is not docs-only" "$line" \
    "class=academy-manual"
expect_contains "2.5 manual lanes" "$line" "lanes=direct"
expect_not_contains "2.5 manual lanes exact" "$line" "lanes=direct,"

line=$(impact_of src/mcp.rs)
expect_contains "2.6 mcp source contract" "$line" \
    "class=mcp-contract"
expect_contains "2.6 mcp lanes" "$line" "lanes=mcp,sdk"

line=$(impact_of tests/mcp_stdio.rs)
expect_contains "2.7 mcp stdio contract" "$line" \
    "class=mcp-contract"

line=$(impact_of src/motion/physics/tests.rs)
expect_contains "2.8 physics-engine" "$line" "class=physics-engine"
expect_contains "2.8 resting contact routed combined" "$line" \
    "combined-backend"

line=$(impact_of src/lab.rs src/motion/physics/tests.rs)
expect_contains "2.9 known union class" "$line" "class=mixed"
expect_contains "2.9 union lanes once each" "$line" \
    "lanes=default,parry,rapier,combined-backend,direct,media,gpu-render-parity,sdk"

line=$(impact_of README.md src/mcp.rs)
expect_contains "2.10 inert note does not escalate mcp" "$line" \
    "class=mcp-contract"
expect_contains "2.10 mcp lanes unchanged" "$line" "lanes=mcp,sdk"

line=$(impact_of README.md pipelines/release.pipeline.kts)
expect_contains "2.11 inert-only lanes none" "$line" "lanes=none"

line=$(impact_of Cargo.toml)
expect_contains "2.12 unknown stays conservative" "$line" "class=unknown"
expect_contains "2.12 unknown full lanes incl g2" "$line" "g2,"
expect_contains "2.12 unknown includes combined+mcp" "$line" \
    "combined-backend,mcp"

line=$(impact_of scripts/gates-routing-regression.sh)
expect_contains "2.14 routing regression is certification" "$line" \
    "class=certification"

line=$(impact_of)
expect_contains "2.13 empty diff unknown" "$line" "class=unknown"
expect_contains "2.13 empty diff no-changes" "$line" "reason=no-changes"

echo "== SAI-132 part 2b: failed Git inventory never shrinks to docs-only"
# Shims live under target/ (gitignored in the fixture) so they never
# appear in the inventory they corrupt. The git shim is injected via
# BASH_ENV (non-interactive bash sources it before gates.sh runs);
# `command git` inside it bypasses the function and reaches the PATH.
mkdir -p "$workdir/target/shims/badsort"
printf '#!/usr/bin/env bash\nprintf "README.md\\n"\nexit 1\n' \
    >"$workdir/target/shims/badsort/sort"
chmod +x "$workdir/target/shims/badsort/sort"
cat >"$workdir/target/shims/fail-lsfiles.sh" <<'EOF'
git() {
    if [ "${1:-} ${2:-}" = "ls-files --others" ]; then return 128; fi
    command git "$@"
}
EOF
cat >"$workdir/target/shims/partial-lsfiles.sh" <<'EOF'
git() {
    if [ "${1:-} ${2:-}" = "ls-files --others" ]; then printf 'README.md\n'; return 128; fi
    command git "$@"
}
EOF
impact_with_env() { # VAR=val... -> IMPACT-RESULT line (README change + untracked Rust file active)
    (cd "$workdir" && env "$@" bash scripts/gates.sh impact --base HEAD 2>&1 \
        | grep '^IMPACT-RESULT')
}
printf 'changed\n' >"$workdir/README.md"
printf '// untracked\n' >"$workdir/src/unclassified.rs"

line=$(impact_with_env BASH_ENV="$workdir/target/shims/fail-lsfiles.sh")
expect_contains "2.15 failed untracked scan is unknown" "$line" "class=unknown"
expect_contains "2.15 failed untracked scan reason" "$line" \
    "reason=untracked-scan-failed"
expect_contains "2.15 failed untracked scan full lanes" "$line" "lanes=g0,g2,"
expect_not_contains "2.15 failed untracked scan never docs-only" "$line" \
    "class=docs-only"

line=$(impact_with_env BASH_ENV="$workdir/target/shims/partial-lsfiles.sh")
expect_contains "2.16 partial untracked output is unknown" "$line" "class=unknown"
expect_contains "2.16 partial untracked output reason" "$line" \
    "reason=untracked-scan-failed"
expect_contains "2.16 partial untracked output full lanes" "$line" "lanes=g0,g2,"
expect_not_contains "2.16 partial untracked output never docs-only" "$line" \
    "class=docs-only"

line=$(impact_with_env PATH="$workdir/target/shims/badsort:$PATH")
expect_contains "2.17 failed sort merge is unknown" "$line" "class=unknown"
expect_contains "2.17 failed sort merge reason" "$line" \
    "reason=inventory-merge-failed"
expect_contains "2.17 failed sort merge full lanes" "$line" "lanes=g0,g2,"
expect_not_contains "2.17 failed sort merge never docs-only" "$line" \
    "class=docs-only"

rm -f "$workdir/src/unclassified.rs"
line=$(impact_of README.md)
expect_contains "2.18 confirmed-empty scan keeps docs-only" "$line" \
    "class=docs-only"
expect_contains "2.18 confirmed docs-only reason" "$line" \
    "reason=all-paths-docs-only"
expect_contains "2.18 confirmed docs-only lanes none" "$line" "lanes=none"
printf 'initial\n' >"$workdir/README.md"

echo "== SAI-141 part 3: one executed plan per change (plan / plan-has)"
plan_of() { # paths... -> PLAN-RESULT/PLAN-COLLAPSE lines (files restored after)
    local p out
    for p in "$@"; do printf 'changed\n' >"$workdir/$p"; done
    out=$(cd "$workdir" && bash scripts/gates.sh plan --base HEAD 2>&1 \
        | grep -E '^(PLAN-RESULT|PLAN-COLLAPSE)')
    for p in "$@"; do printf 'initial\n' >"$workdir/$p"; done
    printf '%s' "$out"
}
plan_has_rc() { # lane paths... -> plan-has exit code (files restored after)
    local lane=$1
    shift
    local p rc
    for p in "$@"; do printf 'changed\n' >"$workdir/$p"; done
    (cd "$workdir" && bash scripts/gates.sh plan-has "$lane" --base HEAD >/dev/null 2>&1)
    rc=$?
    for p in "$@"; do printf 'initial\n' >"$workdir/$p"; done
    printf '%s' "$rc"
}

line=$(plan_of docs/MANUAL.es.md src/mcp.rs)
expect_contains "3.1 manual+mcp class" "$line" "class=mixed"
expect_contains "3.1 manual+mcp declared lanes" "$line" "lanes=mcp,direct,sdk"
expect_contains "3.1 manual+mcp executed lanes" "$line" "executed=mcp,direct,sdk"
expect_contains "3.1 manual+mcp nothing collapsed" "$line" "collapsed=none"
expect_contains "3.1 manual+mcp counts" "$line" "executed_count=3 reused_count=0"

line=$(plan_of src/lab.rs src/motion/physics/tests.rs)
expect_contains "3.2 render+physics executed" "$line" \
    "executed=default,parry,rapier,combined-backend,direct,media,gpu-render-parity,sdk"
expect_contains "3.2 render+physics nothing collapsed" "$line" "collapsed=none"

line=$(plan_of Cargo.toml)
expect_contains "3.3 uncertain class" "$line" "class=unknown"
expect_contains "3.3 uncertain executed keeps g2" "$line" \
    "executed=g0,g2,parry,rapier,combined-backend,mcp,media,gpu-capability,gpu-render-parity,sdk"
expect_contains "3.3 uncertain nothing collapsed" "$line" "collapsed=none"

line=$(plan_of scripts/gates-routing-regression.sh src/lab.rs)
expect_contains "3.4 certification+render class" "$line" "class=mixed"
expect_contains "3.4 default collapsed into g0" "$line" \
    "PLAN-COLLAPSE lane=default replaced_by=g0"
expect_contains "3.4 direct collapsed into g2" "$line" \
    "PLAN-COLLAPSE lane=direct replaced_by=g2"
expect_contains "3.4 executed after collapse" "$line" \
    "executed=g0,g2,parry,rapier,combined-backend,mcp,media,gpu-capability,gpu-render-parity,sdk"
expect_contains "3.4 reused vs executed counts" "$line" \
    "executed_count=10 reused_count=2"

expect_rc "3.5 plan-has mcp in manual+mcp" \
    "$(plan_has_rc mcp docs/MANUAL.es.md src/mcp.rs)" 0
expect_rc "3.5 plan-has direct collapsed in certification+render" \
    "$(plan_has_rc direct scripts/gates-routing-regression.sh src/lab.rs)" 1
expect_rc "3.5 plan-has gpu-render-parity in uncertain" \
    "$(plan_has_rc gpu-render-parity Cargo.toml)" 0
expect_rc "3.5 plan-has alias lane invalid" \
    "$(plan_has_rc gpu-media)" 2

echo "== SAI-141 part 3b: regressions runner over stub suites (serial, parallel, failure)"
# The runner marks its children ACTIVE (nested runs go serial); these
# stub invocations test the runner's own modes, so clear the mark.
unset SAIAKERA_GATE_REGRESSIONS_ACTIVE
stubdir="$workdir/target/reg-stubs"
mkdir -p "$stubdir"
cat >"$stubdir/gates-parity-regression.sh" <<'EOF'
#!/usr/bin/env bash
echo "stub-parity-ok"
echo "GATES-PARITY-REGRESSION result=PASS"
EOF
cat >"$stubdir/gates-reuse-regression.sh" <<'EOF'
#!/usr/bin/env bash
echo "stub-reuse-ok"
echo "REUSE-RESULT gate=lane-x state=hit key=abc"
echo "REUSE-RESULT gate=lane-y state=hit key=def"
echo "REUSE-RESULT gate=lane-z state=miss key=ghi"
echo "GATES-REUSE-REGRESSION result=PASS"
EOF
cat >"$stubdir/gates-routing-regression.sh" <<'EOF'
#!/usr/bin/env bash
echo "stub-routing-ok"
echo "GATES-ROUTING-REGRESSION result=PASS"
EOF

out=$(cd "$workdir" && SAIAKERA_GATE_REGRESSIONS_DIR="$stubdir" bash scripts/gates.sh regressions --jobs 3 2>&1); rc_run=$?
expect_rc "3.6 parallel stubs pass" "$rc_run" 0
expect_contains "3.6 parity output retained" "$out" "stub-parity-ok"
expect_contains "3.6 reuse output retained" "$out" "stub-reuse-ok"
expect_contains "3.6 routing output retained" "$out" "stub-routing-ok"
expect_contains "3.6 parallel overall pass" "$out" "REGRESSIONS-RESULT result=PASS"
expect_contains "3.6 parallel mode" "$out" "mode=parallel"
expect_contains "3.6 suites always execute" "$out" "suites=3 executed=3 reused=0"
expect_contains "3.6 per-suite result line" "$out" \
    "SUITE-RESULT gate=regressions suite=reuse result=PASS"

out=$(cd "$workdir" && SAIAKERA_GATE_REGRESSIONS_DIR="$stubdir" bash scripts/gates.sh regressions --serial 2>&1); rc_run=$?
expect_rc "3.7 serial stubs pass" "$rc_run" 0
expect_contains "3.7 serial mode" "$out" "mode=serial"
expect_contains "3.7 serial retains all suites" "$out" "stub-routing-ok"

out=$(cd "$workdir" && SAIAKERA_GATE_REGRESSION_SERIAL=1 SAIAKERA_GATE_REGRESSIONS_DIR="$stubdir" bash scripts/gates.sh regressions 2>&1); rc_run=$?
expect_rc "3.8 env serial fallback passes" "$rc_run" 0
expect_contains "3.8 env serial fallback mode" "$out" "mode=serial"

printf '#!/usr/bin/env bash\necho "stub-routing-failing-marker"\nexit 1\n' \
    >"$stubdir/gates-routing-regression.sh"
out=$(cd "$workdir" && SAIAKERA_GATE_REGRESSIONS_DIR="$stubdir" bash scripts/gates.sh regressions --jobs 3 2>&1); rc_run=$?
expect_rc "3.9 child failure propagates" "$rc_run" 1
expect_contains "3.9 failing suite output retained" "$out" "stub-routing-failing-marker"
expect_contains "3.9 passing suites still retained" "$out" "stub-parity-ok"
expect_contains "3.9 overall FAIL" "$out" "REGRESSIONS-RESULT result=FAIL"
expect_contains "3.9 suite FAIL line" "$out" \
    "SUITE-RESULT gate=regressions suite=routing result=FAIL rc=1"

out=$(cd "$workdir" && SAIAKERA_GATE_REGRESSIONS_DIR="$stubdir" bash scripts/gates.sh regressions --jobs 0 2>&1); rc_run=$?
expect_rc "3.10 zero jobs rejected" "$rc_run" 2
expect_contains "3.10 zero jobs named" "$out" "invalid jobs '0'"
out=$(cd "$workdir" && bash scripts/gates.sh regressions --bogus 2>&1); rc_run=$?
expect_rc "3.10 unknown argument rejected" "$rc_run" 2

echo "== SAI-175 part 4: SDK, native-schema and recipe boundaries (one executed plan)"
line=$(plan_of sdk/typescript/src/transport.ts)
expect_contains "4.1 sdk binding class" "$line" "class=sdk-contract"
expect_contains "4.1 sdk binding lanes" "$line" "lanes=sdk"
expect_contains "4.1 sdk binding executed" "$line" "executed=sdk"
expect_contains "4.1 sdk binding never collapsed" "$line" "collapsed=none"

line=$(plan_of src/discovery.rs)
expect_contains "4.2 schema seam class" "$line" "class=native-schema-contract"
expect_contains "4.2 schema seam lanes" "$line" "lanes=g2,mcp,sdk"
expect_contains "4.2 schema seam executed" "$line" "executed=g2,mcp,sdk"

line=$(plan_of src/planner.rs)
expect_contains "4.3 schema type class" "$line" "class=native-schema-contract"
expect_not_contains "4.3 schema type never unknown-full" "$line" "class=unknown"

line=$(plan_of sdk/typescript/src/transport.ts src/discovery.rs)
expect_contains "4.4 sdk+schema mixed class" "$line" "class=mixed"
expect_contains "4.4 sdk+schema union once" "$line" "executed=g2,mcp,sdk"
expect_contains "4.4 sdk+schema nothing collapsed" "$line" "collapsed=none"

line=$(plan_of docs/examples/action-cinema/procedural/catalog-folder/recipes/boat.json)
expect_contains "4.5 recipe class" "$line" "class=recipe-contract"
expect_contains "4.5 recipe lanes direct only" "$line" "lanes=direct"
expect_contains "4.5 recipe executed" "$line" "executed=direct"

line=$(plan_of sdk/typescript/README.md)
expect_contains "4.6 sdk readme inert" "$line" "class=docs-only"
expect_contains "4.6 sdk readme lanes none" "$line" "lanes=none"

line=$(plan_of docs/examples/action-cinema/local-note.md)
expect_contains "4.7 examples prose inert" "$line" "class=docs-only"

line=$(impact_of src/modules.rs)
expect_contains "4.8 modules schema rides render+sdk" "$line" \
    "lanes=default,direct,media,gpu-render-parity,sdk"

line=$(plan_of src/mcp.rs src/lab.rs)
expect_contains "4.9 mcp+render union includes sdk once" "$line" \
    "executed=default,mcp,direct,media,gpu-render-parity,sdk"

expect_rc "4.10 plan-has sdk in sdk change" \
    "$(plan_has_rc sdk sdk/typescript/src/transport.ts)" 0
expect_rc "4.10 plan-has sdk absent in docs-only" \
    "$(plan_has_rc sdk README.md)" 1
expect_rc "4.10 plan-has sdk in schema change" \
    "$(plan_has_rc sdk src/discovery.rs)" 0

line=$(plan_of pipelines/certification.pipeline.kts)
expect_contains "4.11 certification includes sdk" "$line" \
    "executed=g0,g2,parry,rapier,combined-backend,mcp,media,gpu-capability,gpu-render-parity,sdk"
expect_not_contains "4.11 sdk never collapsed" "$line" "PLAN-COLLAPSE lane=sdk"

# impact-check accepts the new declared classes and cross-checks them.
impact_check_rc() { # declared paths... -> rc (files restored after)
    local declared=$1
    shift
    local p rc
    for p in "$@"; do printf 'changed\n' >"$workdir/$p"; done
    (cd "$workdir" && bash scripts/gates.sh impact-check "$declared" --base HEAD >/dev/null 2>&1)
    rc=$?
    for p in "$@"; do printf 'initial\n' >"$workdir/$p"; done
    printf '%s' "$rc"
}
expect_rc "4.12 impact-check sdk-contract matches" \
    "$(impact_check_rc sdk-contract sdk/typescript/src/transport.ts)" 0
expect_rc "4.12 impact-check native-schema matches" \
    "$(impact_check_rc native-schema-contract src/discovery.rs)" 0
expect_rc "4.12 impact-check recipe matches" \
    "$(impact_check_rc recipe-contract docs/examples/action-cinema/procedural/catalog-folder/recipes/boat.json)" 0
expect_rc "4.12 impact-check mismatch refused" \
    "$(impact_check_rc docs-only sdk/typescript/src/transport.ts)" 1
expect_rc "4.12 impact-check bogus class refused" \
    "$(impact_check_rc bogus-contract sdk/typescript/src/transport.ts)" 1

# Routed docs-only executes nothing at all: no step, no gate, hence
# no sandbox or GPU process can start on a prose-only change.
routed_docs_out=$(cd "$workdir" && bash -c '
printf "changed\n" >README.md
source scripts/testlib.sh
cmd_routed --base HEAD
echo "EXIT_STATUS=$?"
printf "initial\n" >README.md
' scripts/gates.sh 2>&1)
expect_contains "4.13 routed docs-only skips" "$routed_docs_out" \
    "ROUTED-SKIP class=docs-only lanes=none"
expect_contains "4.13 routed docs-only passes" "$routed_docs_out" \
    "ROUTED-RESULT class=docs-only"
expect_not_contains "4.13 routed docs-only runs no step" "$routed_docs_out" \
    "STEP-RESULT"
expect_not_contains "4.13 routed docs-only runs no gate" "$routed_docs_out" \
    "GATE-RESULT"

if [ "$failures" -ne 0 ]; then
    echo "GATES-ROUTING-REGRESSION result=FAIL failures=$failures" >&2
    exit 1
fi
echo "GATES-ROUTING-REGRESSION result=PASS"
exit 0
