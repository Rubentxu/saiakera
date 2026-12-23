#!/usr/bin/env bash
# Gates de calidad de Saiakera (SAI-038): mecanismo reproducible por niveles.
#
# Uso:
#   ./scripts/gates.sh g0              Desarrollo: fmt --check, clippy -D warnings,
#                                      tests puros/rápidos --lib en debug.
#   ./scripts/gates.sh g1 [FILTRO...]  Tarea: suite release filtrada por los
#                                      nombres dados (sin filtro, completa).
#   ./scripts/gates.sh g2              Integración CPU: suite completa release
#                                      + regresión Puerto (incl. F72).
#   ./scripts/gates.sh g3              Multimedia: guide/sonido/film release con
#                                      verificación de artefactos (ffmpeg).
#   ./scripts/gates.sh all             g0 + g2 + g3 (g1 sin filtro repetiría g2).
#
# SAI-099 feature lanes (g0-g3 entrypoints above are preserved):
#   ./scripts/gates.sh lane default    Pure --lib subset (same filters as g0),
#                                      debug, no optional features.
#   ./scripts/gates.sh lane parry      --features parry-backend: motion::contact::
#   ./scripts/gates.sh lane rapier     --features rapier-backend: motion::physics::
#                                      + motion::bake:: + motion::transition::
#                                      + tests/sai169_evade_fall.rs simulated-mode
#                                      cases (SAI-204)
#   ./scripts/gates.sh lane vector     --features vector-render: vector:: unit
#                                      tests + tests/sai179_vector.rs integration
#                                      cases (SAI-204; SAI-179 headless
#                                      rasterizer); probes all four locked deps
#                                      offline (vello_cpu, kurbo, peniko, skrifa),
#                                      missing = NOT_RUN exit 3
#   ./scripts/gates.sh lane combined-backend
#                                      --features parry-backend,rapier-backend:
#                                      parry_backend_agrees_on_resting_contact
#                                      (SAI-118; the resting-contact contract
#                                      needs both backends in one build)
#   ./scripts/gates.sh lane mcp        --features mcp: mcp:: unit tests +
#                                      tests/mcp_stdio.rs stdio clients in
#                                      ONE grouped run (SAI-204), plus the
#                                      feature-bound inventories sai174_oracle
#                                      (mcp,opensandbox), sai180_overlay_journey
#                                      offline + live-labelled, sai157/sai158
#                                      opensandbox offline + live-labelled and
#                                      the mcp cases in sai064/sai144 (SAI-118
#                                      origin; always executes, never reuses —
#                                      the test targets are not in the reuse
#                                      key paths; live groups assert the
#                                      NOT_RUN diagnosis without an endpoint).
#                                      SAI-222: the eleven former list+run
#                                      pairs now execute as three grouped
#                                      runs (mcp/debug: lib + stdio +
#                                      sai064 + sai144; mcp,opensandbox/
#                                      debug: sai180 + sai157 + sai158;
#                                      sai174 stays release-separate) with
#                                      identical named inventories and
#                                      per-target minimums; sai157/sai158
#                                      moved from opensandbox-only to
#                                      mcp,opensandbox (their files gate on
#                                      opensandbox or on no feature and hold
#                                      no cfg(mcp) case), removing the third
#                                      debug lib build of this lane
#   ./scripts/gates.sh lane sdk        TypeScript SDK contracts (SAI-147):
#                                      generated-types regeneration + contract
#                                      check, compile fixtures, node:test suite
#                                      incl. clean consumer; NOT_RUN without
#                                      node/npm/tsc; always executes.
#   ./scripts/gates.sh lane direct     Release --lib direct contracts:
#                                      lab::tests:: + modules::tests:: +
#                                      diagnose::tests:: (camera.json) +
#                                      academy::tests:: (embedded manual)
#                                      (SAI-118; release because the debug
#                                      exec of these 71 tests measured
#                                      361.49 s vs 27.99 s release)
# SAI-105 GPU certification lanes (three separate guarantees; a PASS
# in one lane claims only its own guarantee — see the GUARANTEE-RESULT
# lines and the guarantee= field on GATE-RESULT):
#   ./scripts/gates.sh lane media              Guarantee "media": ffmpeg/
#                                      ffprobe encode + AV artifact checks
#                                      (the shared g3 body). No GPU claim.
#   ./scripts/gates.sh lane gpu-capability     Guarantee "gpu-capability":
#                                      hardware Vulkan device/driver probe.
#                                      No render executed, no media claim.
#   ./scripts/gates.sh lane gpu-render-parity  Guarantee "gpu-render-parity":
#                                      real Bevy spike `resolved` render on
#                                      this host + CPU comparison with
#                                      agreement metrics. No media claim.
#   ./scripts/gates.sh lane gpu-media          Compatibility alias (the
#                                      SAI-099 name): the union of `media`
#                                      and `gpu-capability` ONLY, with
#                                      separate GUARANTEE-RESULT lines. It
#                                      never executed Bevy and still does
#                                      not; render parity is certified
#                                      only by lane gpu-render-parity.
# Each lane declares its capability needs at its definition (lane_* below);
# a missing capability prints GATE-RESULT ... result=NOT_RUN and exits 3,
# never PASS. g0/lanes also fail (exit 1) when any filter selects zero
# tests (SELECTED lines; see assert_selected). SAI-118: g1 carries the
# same guard for caller-supplied filters (aggregate across all targets;
# a misspelled selector is named with count=0 and the gate FAILs), plus
# a post-run guard rejecting zero executed tests even when cargo exits
# 0. Individual binaries may be empty; the aggregate must match every
# requested selector. SAI-127 hardened that guard: a missing libtest
# summary is no longer a no-op — every mandatory target must produce
# execution evidence (a present summary per target with executed > 0)
# or the lane FAILs, and a run without such evidence never stores or
# hits a reuse PASS. Absent evidence and present-but-zero execution
# are reported distinctly (TARGET-EXECUTED-RESULT evidence=absent vs
# evidence=present executed=0), so passing library tests can no longer
# mask a skipped required target such as tests/mcp_stdio.rs.
#
# SAI-106 evidence reuse (gate-side, opt-out): the reusable lanes
# (g0, lane default, lane parry, lane rapier, lane media) may reuse a
# prior PASS record from $CARGO_TARGET_DIR/.gates-reuse/ when a key
# computed over the lane's exact inputs (revision, features/profile/
# filters, toolchain facts, the SAI-047 semantic-version constants, the
# lockfile digest and per-file digests of every input path) matches the
# stored record exactly. Only PASS is ever stored; FAIL/NOT_RUN always
# re-execute. SAI-113: a forced run with reuse off still computes its
# key, so its FAIL deletes the stored PASS for that key (never stores
# one); the embedded Academy manual (docs/MANUAL.es.md) is part of
# every reusable lane's key. Any key component unavailable (no git, no toolchain, a
# missing semantic constant, an unreadable input file) disables reuse
# and the lane executes normally (fail-closed). SAI-131: the key also
# binds the effective compiler and target context -- flags env
# (RUSTFLAGS, CARGO_ENCODED_RUSTFLAGS and their build-config forms),
# CARGO_BUILD_TARGET, the resolved compiler (RUSTC, its wrapper vars
# and build-config forms, RUSTC_BOOTSTRAP, RUSTUP_TOOLCHAIN) and the
# per-target rustflags/linker for the effective triple -- as
# per-variable SHA-256 digests, so raw values never enter keys, stored
# records or logs; unset and empty are equivalent, and a compiler
# version probe or toolchain/config digest that cannot be read
# disables reuse fail-closed. An unrelated environment variable is
# not part of the key and cannot invalidate a stable build. Releases never reuse:
# g1/g2/g3/all and the gpu-capability/gpu-render-parity/gpu-media
# lanes always execute (see docs/gates.md for the per-lane key table
# and the reasons). Disable with SAIAKERA_GATE_REUSE=0.
#
# SAI-106 impact routing, corrected in SAI-111:
#   ./scripts/gates.sh impact [--base REV]
#                                      Classify the changed paths vs REV
#                                      (default: SAIAKERA_IMPACT_BASE,
#                                      else origin/main, else HEAD^) as
#                                      camera-only / physics-engine /
#                                      motion-contract / render-resolution /
#                                      certification / packaging /
#                                      academy-manual / mcp-contract /
#                                      sandbox-contract / vector-contract
#                                      (SAI-204) / sdk-contract (SAI-147) /
#                                      native-schema-contract /
#                                      recipe-contract (SAI-175) /
#                                      docs-only / unknown.
#                                      Prints an IMPACT-RESULT line with
#                                      the routed lane set; never fails.
#   ./scripts/gates.sh routed [--base REV]
#                                      Run only the lanes the class
#                                      selects (unknown = full coverage
#                                      incl. g2). A routed PASS is an
#                                      impact-subset verdict, never a
#                                      release verdict: the release
#                                      pipelines always run g2 as-is.
#                                      SAI-111 correction: SAI-106 sent
#                                      every src/motion/** change to the
#                                      physics lanes only and every
#                                      pipelines/*.kts change to none.
#                                      Rig/bake/transition/clip/ik public
#                                      contracts feed pose resolution and
#                                      the SAI-091 spike parity subject,
#                                      so they now also route
#                                      gpu-render-parity, and the
#                                      certification pipeline / gate
#                                      definitions are a class of their
#                                      own, distinct from publication.
#                                      See impact_path_class below and
#                                      docs/gates.md (SAI-111 section).
#                                      SAI-118: known classes compose by
#                                      union (each lane runs once) and
#                                      inert docs-only/packaging
#                                      companions never escalate a known
#                                      change to the full lane set; any
#                                      unknown path or scan failure
#                                      stays conservative (full set).
#                                      SAI-132: every inventory scan
#                                      (diff, untracked ls-files, sort
#                                      merge) must succeed outright; a
#                                      failed or partial inventory is
#                                      unknown with reason=
#                                      untracked-scan-failed /
#                                      inventory-merge-failed / diff-
#                                      failed, never treated as empty.
#                                      Only a scan that succeeds with
#                                      zero untracked files counts as
#                                      confirmed-empty (cheap path).
#                                      SAI-141 fast gate regressions + one
#                                      plan per change:
#   ./scripts/gates.sh regressions [--serial|--jobs N]
#                                      Run the parity/reuse/routing shell
#                                      suites in isolated processes with
#                                      bounded parallelism (default: all
#                                      three at once; SAIAKERA_GATE_REGRESSION_JOBS
#                                      bounds it, --serial or
#                                      SAIAKERA_GATE_REGRESSION_SERIAL=1 forces
#                                      the serial fallback). Every suite's
#                                      output is retained and replayed in
#                                      canonical order; any child failure
#                                      propagates (FAIL dominates NOT_RUN).
#                                      The suites are evidence generators,
#                                      so they always execute (reused=0).
#                                      `routed`
#                                      runs this for the certification/unknown
#                                      classes (the gate-definition change
#                                      path; disable with
#                                      SAIAKERA_GATE_REGRESSIONS=0) and both
#                                      PipelineK pipelines run it as a stage.
#   ./scripts/gates.sh plan [--base REV]
#                                      Print the declared impact lanes and
#                                      the executed plan after collapsing
#                                      only equivalent duplicates: `default`
#                                      is subsumed by `g0` and `direct` by
#                                      `g2` when both are selected (same
#                                      revision, inputs, features, profile
#                                      and target, with execution evidence
#                                      of the same or stronger kind; the
#                                      superset lane additionally runs
#                                      fmt/clippy resp. the full release
#                                      suite). Collapses print as
#                                      PLAN-COLLAPSE lines with reused vs
#                                      executed counts; nothing else merges.
#   ./scripts/gates.sh plan-has <lane> [--base REV]
#                                      Exit 0 iff <lane> is in the executed
#                                      plan for the computed change set.
#                                      PipelineK lane stages consult it so
#                                      Bash and PipelineK execute the same
#                                      guarantees (explicit SAIAKERA_LANE_*=1
#                                      requests and the release pipeline's
#                                      physics-profile rapier request still
#                                      force their lane). SAI-175: a
#                                      plan-has exit >= 2 (selector
#                                      failure, not "not in plan") FAILs
#                                      the PipelineK lane stage instead
#                                      of reading as PLAN-SKIP, lane sdk
#                                      joins the certification/unknown
#                                      full sets and never collapses,
#                                      and its node suite carries an
#                                      executed-nonzero guard.
#                                      Direct contracts gained lanes:
#                                      academy-manual (embedded manual,
#                                      academy::tests:: via lane direct),
#                                      mcp-contract (lane mcp) and
#                                      combined-backend resting contact;
#                                      lab/modules/diagnose/academy direct
#                                      tests run in the release lane
#                                      direct (debug exec measured
#                                      361.49 s for those 71 tests vs
#                                      27.99 s in release, SAI-118).
#
# Cada paso y cada gate imprimen una línea STEP-RESULT / GATE-RESULT con
# cold=true|false (sin artefactos del perfil en $CARGO_TARGET_DIR antes de
# ejecutar = compilación fría de ese perfil; el perfil contrario no cuenta),
# duration_s medido con reloj (%s%N) y result=PASS|FAIL|NOT_RUN.
# Exit codes: 0 PASS, 1 FAIL, 3 NOT_RUN (no ffmpeg in g3; SAI-099/105:
# also lane capabilities — feature deps, GPU device, spike toolchain/deps).
# SAI-105 GPU lanes additionally print one GUARANTEE-RESULT line per
# guarantee in scope and carry a guarantee= field on GATE-RESULT, so a
# verdict line never claims more than the guarantee it names.
# SAI-050: cada paso `cargo test` emite además una línea TEST-RESULT por
# target (lib/bin/sai023_sdk/mcp_stdio/doc) con passed/failed/ignored/
# measured/filtered_out y exec_s (el "finished in" de cargo), para atribuir
# coste y cobertura por target sin releer el log completo. La salida de
# cargo se captura en $TMP (tee): conserva el flujo en vivo y el código de
# salida; sin color porque ya no es un tty.
#
# CARGO_TARGET_DIR se fija siempre a $PWD/target: un target global mezclado
# contamina la medición frío/caliente y puede servir binarios ajenos.
# Los artefactos temporales viven dentro del propio target y se borran al
# salir (nada en /tmp). Este script no mueve tests: la separación sale de
# los targets/perfiles de Cargo que el repo ya usa.
set -u
cd "$(dirname "$0")/.." || exit 1
export CARGO_TARGET_DIR="$PWD/target"
# cc escribe .s temporales en $TMPDIR: con /tmp lleno la compilación fría
# muere aunque el target tenga sitio. Todo temporal vive en el target.
mkdir -p "$CARGO_TARGET_DIR/.tmp"
export TMPDIR="$CARGO_TARGET_DIR/.tmp"
BIN="$CARGO_TARGET_DIR/release/saiakera"
TMP="$CARGO_TARGET_DIR/.gates-tmp-$$"
mkdir -p "$TMP"
trap 'rm -rf "$TMP"' EXIT

fallos=0
gate_fallo=0
# SAI-127: per-invocation sequence so a gate running several cargo test
# steps (lane mcp: lib + mcp_stdio) keeps one log per step instead of
# overwriting the previous target's evidence.
RUN_TEST_SEQ=0
# spike_run exit code (SAI-105 parity lane; set before every read).
SPIKE_RC=0

ahora_ns() { date +%s%N; }
segundos() { # ns_inicio ns_fin -> "12.34"
    awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f", (b - a) / 1000000000 }'
}
es_frio() { # perfil: true si no hay .fingerprint de ese perfil
    local fp="$CARGO_TARGET_DIR/$1/.fingerprint"
    if [ ! -d "$fp" ] || [ -z "$(find "$fp" -print -quit 2>/dev/null)" ]; then
        echo true
    else
        echo false
    fi
}
# run_step <gate> <perfil|-|nombre...> : ejecuta, cronometra y registra.
run_step() {
    local gate=$1 perfil=$2
    shift 2
    local frio=false
    case "$perfil" in
        debug | release) frio=$(es_frio "$perfil") ;;
    esac
    local t0 t1 rc
    t0=$(ahora_ns)
    echo "== [$gate] $*"
    "$@"
    rc=$?
    t1=$(ahora_ns)
    local resultado=PASS
    if [ "$rc" -ne 0 ]; then
        resultado=FAIL
        fallos=$((fallos + 1))
        gate_fallo=1
    fi
    echo "STEP-RESULT gate=$gate cold=$frio duration_s=$(segundos "$t0" "$t1") result=$resultado cmd=$1"
    return "$rc"
}
gate_result() { # gate resultado duracion [guarantee]
    if [ "$#" -ge 5 ]; then
        echo "GATE-RESULT gate=$1 cold=$2 duration_s=$3 result=$4 guarantee=$5"
    else
        echo "GATE-RESULT gate=$1 cold=$2 duration_s=$3 result=$4"
    fi
}
# guarantee_result <guarantee> <PASS|FAIL|NOT_RUN>: per-guarantee verdict
# line (SAI-105). The gpu-media alias prints one per guarantee it covers;
# the single-guarantee lanes print one matching their guarantee= field.
guarantee_result() {
    echo "GUARANTEE-RESULT guarantee=$1 result=$2"
}
# run_test_step <gate> <perfil> <args...>: como run_step, pero captura la
# salida con tee y, tras el STEP-RESULT, emite un TEST-RESULT por target
# parseando las líneas "Running ..."/"Doc-tests" y "test result:" de cargo
# (python3 ya es dependencia de este script en assert_json). Si cargo falla
# al compilar no hay líneas de tests y no se emite ningún TEST-RESULT: el
# STEP-RESULT FAIL es la evidencia. exec_s es el "finished in" de cargo
# (ejecución pura; la compilación queda en duration_s - exec_s).
run_test_step() {
    local gate=$1 perfil=$2
    shift 2
    RUN_TEST_SEQ=$((RUN_TEST_SEQ + 1))
    local frio=false log="$TMP/test-$gate-$$.$RUN_TEST_SEQ.log"
    echo "$log" >>"$TMP/test-$gate-$$.logs"
    case "$perfil" in
        debug | release) frio=$(es_frio "$perfil") ;;
    esac
    local t0 t1 rc
    t0=$(ahora_ns)
    echo "== [$gate] $*"
    "$@" 2>&1 | tee "$log"
    rc=${PIPESTATUS[0]}
    t1=$(ahora_ns)
    local resultado=PASS
    if [ "$rc" -ne 0 ]; then
        resultado=FAIL
        fallos=$((fallos + 1))
        gate_fallo=1
    fi
    echo "STEP-RESULT gate=$gate cold=$frio duration_s=$(segundos "$t0" "$t1") result=$resultado cmd=$1"
    python3 - "$gate" "$perfil" "$log" <<'PYEOF'
import re, sys

gate, perfil, ruta = sys.argv[1], sys.argv[2], sys.argv[3]
etiquetas = {"src/lib.rs": "lib", "src/main.rs": "bin"}
actual = None
for linea in open(ruta, errors="replace"):
    m = re.search(r"Running (?:unittests |tests/)(\S+) \(", linea)
    if m:
        ruta_src = m.group(1)
        actual = etiquetas.get(ruta_src)
        if actual is None:
            nombre = ruta_src.rsplit("/", 1)[-1]
            actual = nombre[:-3] if nombre.endswith(".rs") else nombre
        continue
    if linea.startswith("   Doc-tests"):
        actual = "doc"
        continue
    m = re.search(
        r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; "
        r"(\d+) measured; (\d+) filtered out; finished in ([\d.]+)s", linea)
    if m and actual:
        p, f, i, me, fo, ex = m.groups()
        print(f"TEST-RESULT gate={gate} profile={perfil} target={actual} "
              f"passed={p} failed={f} ignored={i} measured={me} "
              f"filtered_out={fo} exec_s={ex}")
        actual = None
PYEOF
    return "$rc"
}

# run_case <gate> <nombre> <codigo-esperado> <salida-stdout> <args...>
# Como run_case en repetir-sai020.sh, pero dentro de $TMP del target.
run_case() {
    local gate=$1 nombre=$2 esperado=$3 salida=$4
    shift 4
    local t0 t1 rc
    t0=$(ahora_ns)
    echo "== [$gate] $BIN $*"
    "$BIN" "$@" >"$salida" 2>"$TMP/$nombre.stderr"
    rc=$?
    t1=$(ahora_ns)
    local resultado=PASS
    if [ "$rc" -ne "$esperado" ]; then
        resultado=FAIL
        fallos=$((fallos + 1))
        gate_fallo=1
        echo "FALLO $nombre: salida $rc, esperaba $esperado (stderr en $TMP/$nombre.stderr)" >&2
        cat "$TMP/$nombre.stderr" >&2
    else
        echo "OK    $nombre (salida $rc)"
    fi
    echo "STEP-RESULT gate=$gate cold=false duration_s=$(segundos "$t0" "$t1") result=$resultado cmd=$nombre"
}
assert_json() { # gate nombre fragmento-python descripcion
    local gate=$1 nombre=$2 fragmento=$3 descripcion=$4
    if python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
$fragmento
" "$TMP/$nombre.json" 2>"$TMP/$nombre.checkerr"; then
        echo "OK    $nombre — $descripcion"
    else
        echo "FALLO $nombre — $descripcion" >&2
        cat "$TMP/$nombre.checkerr" >&2
        fallos=$((fallos + 1))
        gate_fallo=1
    fi
}
assert_file() { # gate descripcion ruta
    local gate=$1 descripcion=$2 ruta=$3
    if [ -s "$ruta" ]; then
        echo "OK    $descripcion ($ruta, $(stat -c %s "$ruta") bytes)"
    else
        echo "FALLO $descripcion: falta o vacío $ruta" >&2
        fallos=$((fallos + 1))
        gate_fallo=1
    fi
}

# --- SAI-099: selection guard, pure subset, feature lanes -----------------
# Pure debug --lib subset shared by g0 and lane default: historical modules
# plus pure motion/procedural/geometry additions. motion::physics:: is
# excluded on purpose (the Rapier seam; its default-build tests run in g2
# and the rapier lane). modules:: is narrowed to modules::transforms:: (the
# pure affine layer); the rehearsal/sweep modules stay in g2/g3.
# SAI-163 adds modules::meshview::: the bounded opaque indexed-mesh view
# is pure CPU rasterization over resolved affines (no device, no media),
# so its regression belongs to the pure subset like transforms, while
# the rehearsal sweep it samples through stays in g2/g3.
# SAI-171 adds finish::: the finish-visibility attribution unit tests
# are pure validation/comparison over synthetic frames (no raster);
# the real native fixture renders run in the release integration
# suite (tests/sai171_finish_visibility.rs via g1/g2).
# SAI-178 adds headless_encode::: the bounded-encode binding unit
# tests are pure profile/slot/reassembly logic over synthetic
# buffers (no device, no encoder process); the live Bevy session
# evidence is the spike `encode` mode, reported separately and
# never claimed by this subset.
# SAI-183 adds character2d::: the 2D character pose unit tests are
# pure planar forward kinematics and validation over typed data
# (no raster, no device); the vector-pipeline render smoke runs in
# the release integration suite (tests/sai183_character2d.rs via
# g1/g2) and the headless lane vector stays on vector::.
# SAI-185 adds parallax::: the four-layer landscape unit tests
# are pure seeded projection and validation over typed data
# (no raster, no device); the vector-pipeline render smoke runs
# in the release integration suite (tests/sai185_parallax.rs
# via g1/g2) and the headless lane vector stays on vector::.
# SAI-186 adds toon::: the cartoon-ink unit tests are pure
# validation and band/silhouette logic over synthetic frames
# (no raster beyond the fixture buffer, no device); the real
# bake/meshview integration runs in the release suite
# (tests/sai186_toon.rs via g1/g2) and the GPU evidence is
# the spike `toon` mode, reported separately.
# SAI-187 adds focus::: the face-focus preset unit tests are pure
# validation and sharpness/coverage measurement over synthetic
# frames; the device evidence is the spike `focus` mode (bloom,
# motion, seek and coverage measured PASS on GPU; the near/far
# focal reversal is BLOCKED there with probe evidence, see the
# SAI-187 close note and its follow-up).
# SAI-157 adds sandbox::: the OpenSandbox adapter unit tests are
# pure admission/config logic; the live sessions run in the
# release suite (tests/sai157_opensandbox.rs via g1/g2 when
# SAI157_OPENSANDBOX_ENDPOINT is configured, NOT_RUN otherwise).
G0_PURE_FILTERS=(scene:: film:: style:: sound:: render:: processing:: takes:: \
    motion::rig:: motion::ik:: motion::clip:: motion::contact:: \
    motion::bake:: motion::transition:: procedural:: geometry:: \
    modules::transforms:: modules::meshview:: finish:: character2d:: parallax:: \
    headless_encode:: quality_profile:: toon:: focus:: sandbox::)

# SAI-118 direct-contract subset (lane direct, release --lib): the unit
# tests that directly cover lab (src/lab.rs), the modules assembly
# (src/modules.rs), diagnose over examples/camera.json
# (diagnose::tests::valid_take_invents_no_failures reads that fixture)
# and the embedded Academy manual (academy::tests::). They deliberately
# stay OUT of G0_PURE_FILTERS: measured debug exec for these 71 tests
# was 361.49 s vs 27.99 s in release on this host, so the debug subset
# keeps its warm budget and routed runs pay release execution instead.
DIRECT_FILTERS=(lab::tests:: modules::tests:: diagnose::tests:: academy::tests::)

# assert_selected <gate> <cargo-test args...> -- <filter...>
# Lists the tests the cargo command would run (one -- --list compile) and
# fails the gate if any filter selects zero tests, replicating cargo's
# substring match over the listed full test paths. This guards against the
# SAI-050 failure mode, where wrong-language filters matched 0 tests and
# g0 passed with silently reduced coverage. Prints one SELECTED line per
# filter plus a SELECTED-RESULT timing line (the compile attribution for
# cold runs). On failure the caller must skip the test step: a zero-
# selected filter must never produce a vacuous PASS.
assert_selected() {
    local gate=$1
    shift
    local -a cargo_cmd=()
    while [ "$1" != "--" ]; do
        cargo_cmd+=("$1")
        shift
    done
    shift
    local -a filters=("$@")
    local list_log="$TMP/list-$gate.log" list_err="$TMP/list-$gate.err"
    local t0 t1
    t0=$(ahora_ns)
    echo "== [$gate] ${cargo_cmd[*]} -- --list (selection check: ${filters[*]})"
    if ! "${cargo_cmd[@]}" -- --list >"$list_log" 2>"$list_err"; then
        echo "FALLO $gate: cannot list tests for the selection check" >&2
        cat "$list_err" >&2
        fallos=$((fallos + 1))
        gate_fallo=1
        return 1
    fi
    t1=$(ahora_ns)
    echo "SELECTED-RESULT gate=$gate duration_s=$(segundos "$t0" "$t1")"
    if python3 - "$gate" "$list_log" "${filters[@]}" <<'PYEOF'
import sys

gate, ruta, filtros = sys.argv[1], sys.argv[2], sys.argv[3:]
nombres = []
for linea in open(ruta, errors="replace"):
    linea = linea.strip()
    if linea.endswith(": test"):
        nombres.append(linea[:-6].strip())
fallo = False
for filtro in filtros:
    cuenta = sum(1 for n in nombres if filtro in n)
    print(f"SELECTED gate={gate} filter={filtro} count={cuenta}")
    if cuenta == 0:
        fallo = True
print(f"SELECTED gate={gate} filter=<total> count={len(nombres)}")
sys.exit(1 if fallo or not nombres else 0)
PYEOF
    then
        return 0
    fi
    echo "FALLO $gate: at least one filter selected zero tests (see SELECTED lines above)" >&2
    fallos=$((fallos + 1))
    gate_fallo=1
    return 1
}

# assert_executed_nonzero <gate>: SAI-118 post-run guard, hardened by
# SAI-127. Parses every run_test_step log recorded for <gate> and
# fails when the aggregate passed+failed across every binary is zero
# (e.g. an unmatched filter: cargo exits 0 with 0 passed everywhere).
# Individual binaries may be empty; only the aggregate decides. A run
# with NO test-result summary at all is now also a FAIL (exit 2 from
# the parser, evidence=absent): before SAI-127 that case was a no-op
# and a filtered g1 whose cargo emitted no summary passed green.
# Callers invoke this only with gate_fallo still 0, so a compile
# failure (already FAIL via exit code) never reaches the absent case.
assert_executed_nonzero() {
    local gate=$1
    local registro="$TMP/test-$gate-$$.logs"
    local rc=0
    python3 - "$gate" "$registro" <<'PYEOF' || rc=$?
import os, re, sys

gate, registro = sys.argv[1], sys.argv[2]
rutas = []
if os.path.exists(registro):
    rutas = [l.strip() for l in open(registro) if l.strip()]
pasados = fallados = lineas = 0
for ruta in rutas:
    if not os.path.exists(ruta):
        continue
    for linea in open(ruta, errors="replace"):
        m = re.search(
            r"test result: \w+\. (\d+) passed; (\d+) failed;", linea)
        if m:
            lineas += 1
            pasados += int(m.group(1))
            fallados += int(m.group(2))
evidencia = "present" if lineas else "absent"
print(f"EXECUTED-RESULT gate={gate} passed={pasados} failed={fallados} "
      f"executed={pasados + fallados} targets={lineas} evidence={evidencia}")
sys.exit(2 if not lineas else (1 if pasados + fallados == 0 else 0))
PYEOF
    if [ "$rc" -eq 0 ]; then
        return 0
    fi
    if [ "$rc" -eq 2 ]; then
        echo "FALLO $gate: no test-result evidence (cargo exited 0 but emitted no libtest summary for any target; a missing summary never certifies)" >&2
    else
        echo "FALLO $gate: zero executed tests across all targets (requested selection matched nothing that ran)" >&2
    fi
    fallos=$((fallos + 1))
    gate_fallo=1
    return 1
}

# assert_targets_executed <gate> <target[=N]...>: SAI-127 per-target
# guard. Every named target is mandatory: it must produce its own
# libtest summary with executed (passed + failed) > 0 in one of the
# gate's run_test_step logs, or the gate FAILs. SAI-204: a target may
# carry =N, the minimum executed count for that target (the number of
# independently required cases the lane selected by name); executing
# fewer — a filtered, renamed or ignored required case — FAILs even
# when some cases ran. Prints one TARGET-EXECUTED-RESULT line per
# required target and distinguishes the two failure shapes:
# evidence=absent (no summary for that target at all) vs
# evidence=present executed below the requirement (every selected
# test was ignored or filtered out, or only part of the named
# inventory ran). Passing tests in another target never mask a
# missing mandatory one. Callers run this before deciding reuse, so
# a missing result forgets instead of storing a PASS (SAI-127 AC3).
assert_targets_executed() {
    local gate=$1
    shift
    local registro="$TMP/test-$gate-$$.logs"
    local rc=0
    python3 - "$gate" "$registro" "$@" <<'PYEOF' || rc=$?
import os, re, sys

gate, registro, requeridos = sys.argv[1], sys.argv[2], sys.argv[3:]
etiquetas = {"src/lib.rs": "lib", "src/main.rs": "bin"}
sumas = {}
rutas = []
if os.path.exists(registro):
    rutas = [l.strip() for l in open(registro) if l.strip()]
for ruta in rutas:
    if not os.path.exists(ruta):
        continue
    actual = None
    for linea in open(ruta, errors="replace"):
        m = re.search(r"Running (?:unittests |tests/)(\S+) \(", linea)
        if m:
            ruta_src = m.group(1)
            actual = etiquetas.get(ruta_src)
            if actual is None:
                nombre = ruta_src.rsplit("/", 1)[-1]
                actual = nombre[:-3] if nombre.endswith(".rs") else nombre
            continue
        if linea.startswith("   Doc-tests"):
            actual = "doc"
            continue
        m = re.search(
            r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; "
            r"(\d+) measured; (\d+) filtered out; finished in [\d.]+s", linea)
        if m and actual:
            p, f, i = (int(m.group(1)), int(m.group(2)), int(m.group(3)))
            s = sumas.setdefault(actual, [0, 0, 0])
            s[0] += p
            s[1] += f
            s[2] += i
            actual = None
fallo = False
for objetivo in requeridos:
    nombre, sep, minimo = objetivo.partition("=")
    requerido = int(minimo) if sep and minimo.isdigit() else 1
    if nombre in sumas:
        p, f, i = sumas[nombre]
        ejecutado = p + f
        resultado = "PASS" if ejecutado >= requerido else "FAIL"
        print(f"TARGET-EXECUTED-RESULT gate={gate} target={nombre} "
              f"passed={p} failed={f} ignored={i} executed={ejecutado} "
              f"evidence=present result={resultado} required={requerido}")
        if ejecutado < requerido:
            fallo = True
            print(f"FALLO {gate}: mandatory target {nombre} executed "
                  f"{ejecutado} tests, below required minimum "
                  f"{requerido} (evidence present; a selected case was "
                  f"ignored, filtered out or renamed)", file=sys.stderr)
    else:
        print(f"TARGET-EXECUTED-RESULT gate={gate} target={nombre} "
              f"passed=0 failed=0 ignored=0 executed=0 "
              f"evidence=absent result=FAIL required={requerido}")
        fallo = True
        print(f"FALLO {gate}: missing execution evidence for mandatory "
              f"target {nombre} (no libtest summary; never certifies)",
              file=sys.stderr)
sys.exit(1 if fallo else 0)
PYEOF
    if [ "$rc" -eq 0 ]; then
        return 0
    fi
    fallos=$((fallos + 1))
    gate_fallo=1
    return 1
}

# lane_dep_available <gate> <feature> <package>
# Capability probe for feature lanes: the locked tree for the feature must
# resolve offline and contain the package. Unavailable feature deps are a
# missing capability (NOT_RUN), not a code verdict (FAIL) and never PASS.
lane_dep_available() {
    local gate=$1 feature=$2 package_name=$3
    if cargo tree --locked --offline --features "$feature" --prefix none 2>/dev/null \
        | grep -q "^$package_name v"; then
        echo "CAPABILITY gate=$gate feature=$feature package=$package_name result=AVAILABLE"
        return 0
    fi
    echo "CAPABILITY gate=$gate feature=$feature package=$package_name result=NOT_RUN (locked $feature tree unavailable offline)"
    return 1
}

# --- SAI-106: evidence reuse over existing digests -------------------------
# Gate-side keying only: records live under the (gitignored) target dir
# and are deleted with it; no product evidence format is invented. The
# key reuses existing digests recorded by the project's own manifests:
# the git revision (the same build_revision that VERSION.json and the
# saiakera.certification-evidence.v1 manifests record), the Cargo.lock
# digest (the locked tree those manifests attest), the SAI-047 semantic
# version constants that build_provenance() reports, and per-file
# SHA-256 digests in the style of the bytes-manifest/certification
# artifact digests. build_provenance().source_fingerprint alone cannot
# key a lane: it covers only scene/planner/film.rs and is documented
# as traceability-only, so the gate hashes every enumerated input.
# The per-document SAI-047 fingerprints (document revision, geometry,
# evaluation, render) are runtime outputs of executing the binary;
# hashing the input documents' bytes gate-side is the conservative
# equivalent (any byte change misses; a canonical-equivalent reformat
# also misses, which is safe).
REUSE_DIR="$CARGO_TARGET_DIR/.gates-reuse"
REUSE_KEY=""
REUSE_MANIFEST_FILE=""
REUSE_EXTRA=""
# Input paths whose bytes can change a --lib lane outcome: the library
# sources, every file the library embeds or tests read at runtime
# (examples/*.json via include_str!, docs/examples/** and
# docs/MANUAL.es.md embedded by src/academy.rs, tests/fixtures embedded
# by src/budget.rs, fixtures/, standard/), plus the manifests hashed
# separately in reuse_compute. The manual is enumerated explicitly
# (SAI-113): it lives outside docs/examples, so a manual-only change
# used to leave the key unchanged and reuse a stale PASS.
# tests/*.rs are absent: --lib does not compile them. g0 adds them
# because clippy --all-targets and cargo fmt do cover them.
REUSE_LIB_PATHS=(src examples fixtures docs/examples docs/MANUAL.es.md standard tests/fixtures)
REUSE_G0_PATHS=(src tests examples fixtures docs/examples docs/MANUAL.es.md standard)

reuse_mode() { # echoes on|off|invalid from SAIAKERA_GATE_REUSE (default on)
    case "${SAIAKERA_GATE_REUSE:-1}" in
        1) echo on ;;
        0) echo off ;;
        *) echo invalid ;;
    esac
}

# reuse_compute <lane> <profile> <cmd-string> <path-prefix...>
# Builds the key manifest in $TMP and sets REUSE_KEY on success.
# Returns 1 (caller executes normally, never hits) when any component
# cannot be established. SAI-113: when reuse is off the key is still
# computed before returning 1, so a forced run that FAILs reaches
# reuse_forget with a key and deletes the stored PASS for it; an
# earlier success can then never be resurrected for the same key.
# reuse_store separately refuses to store while reuse is off.
reuse_compute() {
    local lane=$1 perfil=$2 cmd=$3
    shift 3
    REUSE_KEY=""
    REUSE_MANIFEST_FILE=""
    local mode
    mode=$(reuse_mode)
    local missing=""
    local tool
    for tool in git rustc cargo sha256sum; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            if [ -n "$missing" ]; then missing="$missing,$tool"; else missing="$tool"; fi
        fi
    done
    if [ -n "$missing" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=missing-tool:$missing (lane executes normally)"
        return 1
    fi
    local revision
    revision=$(git rev-parse HEAD 2>/dev/null || true)
    if [ -z "$revision" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=no-git-revision (lane executes normally)"
        return 1
    fi
    # SAI-047 semantic-version constants (the build_provenance fields).
    local sem_doc sem_eval sem_rend sem_meas
    sem_doc=$(grep -oE 'pub const DOCUMENT_REVISION_VERSION: u32 = [0-9]+' src/planner.rs 2>/dev/null | grep -oE '[0-9]+$' || true)
    sem_eval=$(grep -oE 'pub const EVALUATOR_SEMANTIC_VERSION: u32 = [0-9]+' src/planner.rs 2>/dev/null | grep -oE '[0-9]+$' || true)
    sem_rend=$(grep -oE 'pub const RENDERER_SEMANTIC_VERSION: u32 = [0-9]+' src/planner.rs 2>/dev/null | grep -oE '[0-9]+$' || true)
    sem_meas=$(grep -oE 'pub const MEASURER_SEMANTIC_VERSION: u32 = [0-9]+' src/planner/measure_cache.rs 2>/dev/null | grep -oE '[0-9]+$' || true)
    if [ -z "$sem_doc" ] || [ -z "$sem_eval" ] || [ -z "$sem_rend" ] || [ -z "$sem_meas" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=semantic-version-unavailable (lane executes normally)"
        return 1
    fi
    local lock_sha toml_sha build_sha gates_sha
    lock_sha=$(sha256sum Cargo.lock 2>/dev/null | cut -d' ' -f1)
    toml_sha=$(sha256sum Cargo.toml 2>/dev/null | cut -d' ' -f1)
    build_sha=$(sha256sum build.rs 2>/dev/null | cut -d' ' -f1)
    gates_sha=$(sha256sum scripts/gates.sh 2>/dev/null | cut -d' ' -f1)
    if [ -z "$lock_sha" ] || [ -z "$toml_sha" ] || [ -z "$build_sha" ] || [ -z "$gates_sha" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=manifest-unreadable (lane executes normally)"
        return 1
    fi
    # SAI-131: effective compiler and target context. Only per-variable
    # SHA-256 digests enter the manifest: raw values (which may carry
    # paths or site-local flags) never reach keys, stored records or
    # logs. Unset and empty are equivalent (cargo treats them alike).
    # An unreadable probe or digest fails closed (reuse unavailable).
    local rustc_vv cargo_ver
    rustc_vv=$(rustc -vV 2>/dev/null | tr '\n' ';')
    cargo_ver=$(cargo --version 2>/dev/null)
    if [ -z "$rustc_vv" ] || [ -z "$cargo_ver" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=compiler-version-unavailable (lane executes normally)"
        return 1
    fi
    local effective_target=""
    if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
        effective_target=$CARGO_BUILD_TARGET
    else
        effective_target=$(rustc -vV 2>/dev/null | sed -n 's/^host: //p' | head -n 1)
    fi
    local -a ctx_vars=(RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS \
        CARGO_BUILD_TARGET RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER \
        CARGO_BUILD_RUSTC CARGO_BUILD_RUSTC_WRAPPER \
        CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER RUSTC_BOOTSTRAP RUSTUP_TOOLCHAIN)
    if [ -n "$effective_target" ]; then
        local target_norm
        target_norm=$(printf '%s' "$effective_target" | tr '[:lower:]-' '[:upper:]_' | tr -cd 'A-Z0-9_')
        if [ -n "$target_norm" ]; then
            ctx_vars+=("CARGO_TARGET_${target_norm}_RUSTFLAGS" "CARGO_TARGET_${target_norm}_LINKER")
        fi
    fi
    local ctx_lines="" ctx_name ctx_val ctx_sha
    for ctx_name in "${ctx_vars[@]}"; do
        ctx_val=${!ctx_name:-}
        ctx_sha=$(printf '%s' "$ctx_val" | sha256sum 2>/dev/null | cut -d' ' -f1)
        if [ -z "$ctx_sha" ]; then
            echo "REUSE-RESULT gate=$lane state=unavailable reason=compiler-context-unavailable (lane executes normally)"
            return 1
        fi
        ctx_lines="${ctx_lines}compiler_context.${ctx_name}=${ctx_sha}
"
    done
    local tc_lines="" tc tc_sha
    for tc in rust-toolchain rust-toolchain.toml .cargo/config .cargo/config.toml; do
        if [ -f "$tc" ] || [ -L "$tc" ]; then
            tc_sha=$(sha256sum "$tc" 2>/dev/null | cut -d' ' -f1)
            if [ -z "$tc_sha" ]; then
                echo "REUSE-RESULT gate=$lane state=unavailable reason=toolchain-file-unreadable (lane executes normally)"
                return 1
            fi
            tc_lines="${tc_lines}toolchain_file=${tc}:${tc_sha}
"
        fi
    done
    local manifest="$TMP/reuse-$lane.manifest"
    {
        echo "schema=saiakera.gate-reuse-key.v1"
        echo "lane=$lane"
        echo "profile=$perfil"
        echo "cmd=$cmd"
        echo "revision=$revision"
        echo "rustc=$rustc_vv"
        echo "cargo=$cargo_ver"
        echo "uname=$(uname -srm 2>/dev/null)"
        echo "semantic_versions=document:$sem_doc,measurer:$sem_meas,evaluator:$sem_eval,renderer:$sem_rend"
        echo "cargo_lock_sha256=$lock_sha"
        echo "cargo_toml_sha256=$toml_sha"
        echo "build_rs_sha256=$build_sha"
        echo "gates_sh_sha256=$gates_sha"
        printf '%s' "$ctx_lines"
        printf '%s' "$tc_lines"
        if [ -n "$REUSE_EXTRA" ]; then
            printf '%s\n' "$REUSE_EXTRA"
        fi
        echo "-- files --"
    } >"$manifest" || return 1
    local list_file="$TMP/reuse-$lane.list"
    if ! git ls-files --cached --others --exclude-standard -z -- "$@" >"$list_file" 2>"$TMP/reuse-$lane.err"; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=input-list-failed (lane executes normally)"
        return 1
    fi
    if ! sort -z "$list_file" | xargs -0 sha256sum >>"$manifest" 2>"$TMP/reuse-$lane.err"; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=input-unreadable (lane executes normally)"
        cat "$TMP/reuse-$lane.err" >&2
        return 1
    fi
    REUSE_KEY=$(sha256sum "$manifest" 2>/dev/null | cut -d' ' -f1)
    if [ -z "$REUSE_KEY" ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=key-hash-failed (lane executes normally)"
        return 1
    fi
    REUSE_MANIFEST_FILE="$manifest"
    if [ "$mode" != on ]; then
        echo "REUSE-RESULT gate=$lane state=unavailable reason=reuse-$mode (SAIAKERA_GATE_REUSE=${SAIAKERA_GATE_REUSE:-1}; lane executes normally)"
        return 1
    fi
    return 0
}

# reuse_hit <lane>: 0 only when a stored record for this lane carries
# exactly the computed key and result=PASS. FAIL/NOT_RUN are never
# stored, so they can never hit.
reuse_hit() {
    local lane=$1 record="$REUSE_DIR/$1-$REUSE_KEY.record"
    [ -n "$REUSE_KEY" ] && [ -f "$record" ] || return 1
    grep -qx "lane=$lane" "$record" &&
        grep -qx "key=$REUSE_KEY" "$record" &&
        grep -qx "result=PASS" "$record"
}

# reuse_store <lane>: persist a PASS record (atomic rename) under the
# target dir. No-op when no key was computed or reuse is off (SAI-113:
# a forced PASS must not create a record the operator opted out of;
# only its FAIL invalidates).
reuse_store() {
    local lane=$1
    [ "$(reuse_mode)" = on ] || return 0
    [ -n "$REUSE_KEY" ] && [ -n "$REUSE_MANIFEST_FILE" ] && [ -f "$REUSE_MANIFEST_FILE" ] || return 0
    mkdir -p "$REUSE_DIR" || return 0
    local record="$REUSE_DIR/$lane-$REUSE_KEY.record"
    local tmp_record="$record.tmp.$$"
    if { echo "lane=$lane"; echo "key=$REUSE_KEY"; echo "result=PASS"; cat "$REUSE_MANIFEST_FILE"; } >"$tmp_record" 2>/dev/null \
        && mv "$tmp_record" "$record" 2>/dev/null; then
        echo "REUSE-STORED gate=$lane key=$REUSE_KEY"
    else
        rm -f "$tmp_record"
        echo "REUSE-RESULT gate=$lane state=store-failed (PASS verdict above stands; next run re-executes)"
    fi
}

# reuse_forget <lane>: drop any record for the computed key after a
# FAIL, so a flaky PASS can never mask a later failure on the same key.
reuse_forget() {
    [ -n "$REUSE_KEY" ] || return 0
    rm -f "$REUSE_DIR/$1-$REUSE_KEY.record"
}

# --- SAI-106: impact classification (map corrected in SAI-111) -----------
# Path-level classes; a change set is only the named class when EVERY
# changed path is eligible for it, otherwise unknown (full coverage).
# Eligibility is deliberately narrow: cargo manifests and embedded
# example trees are unknown, never guessed into a class (gate
# definitions are their own certification class, SAI-111).
# SAI-111 guarantees by construction (path-only classification):
# - physics-engine is only the solver backends behind contracts defined
#   elsewhere (Rapier stepping in physics/rapier_backend.rs, whose public
#   types live in physics/mod.rs; the Parry dispatcher in
#   contact/parry_backend.rs, which must answer the PairReport contract
#   defined in contact/mod.rs) plus their test modules. New files under
#   physics/ or contact/ fall to unknown, never into this class.
# - motion-contract is every public pose/track contract: rig FK, ik
#   solutions, clip sampling, the MotionTrack format/seal and digests
#   in bake, transition stitching through the bake seam, and the
#   physics/contact contract files (mod.rs: configs, descriptors,
#   collider/query types feeding bake input digests). The spike parity
#   subject consumes rig worlds, clip fixtures and bake ResolvedFrames
#   directly, so this class also routes gpu-render-parity; media is
#   excluded on purpose (see impact_lanes_for).
# - render-resolution is renderer-adjacent resolution (lab, render,
#   modules assembly/resolve) and the spike contract surface; it is
#   never lanes=none. The product modules owner (SAI-108) and the bake
#   owner (SAI-109) therefore land in routed classes by construction.
# - certification (certification pipeline, gate definitions in this
#   script, the academy gate script, the shared pipeline runner)
#   routes the full lane set: a definition change can invalidate the
#   meaning of any single lane, so no subset verdict is sound.
# - packaging is publication only (release pipeline, package/publish
#   scripts); the release pipeline still runs g2 unconditionally.
IMPACT_CLASS=unknown
IMPACT_BASE=""
IMPACT_LANES=""
IMPACT_DETAIL=""
IMPACT_PATHS_FILE=""

impact_path_class() { # path -> docs-only|camera-only|physics-engine|motion-contract|render-resolution|certification|packaging|academy-manual|mcp-contract|sandbox-contract|vector-contract|sdk-contract|native-schema-contract|recipe-contract|unknown
    case "$1" in
        # SAI-118: the Academy manual is embedded bytes (src/academy.rs
        # include_bytes!), not an inert note — it must route its direct
        # test (academy::tests:: via lane direct), never lanes=none.
        docs/MANUAL.es.md) echo academy-manual ;;
        # SAI-175: the SDK package README is an inert note; the
        # runnable consumer examples under sdk/typescript/examples/
        # still route sdk-contract below (they need the typed
        # consumer check, unlike prose).
        sdk/typescript/README.md) echo docs-only ;;
        # SAI-118: MCP surface (unit tests behind the mcp feature plus
        # the stdio integration target) routes lane mcp; neither the
        # default subset nor g2 (no mcp feature) ever runs them.
        # SAI-175: it also routes lane sdk (see impact_lanes_for).
        src/mcp.rs | src/mcp/* | tests/mcp_stdio.rs | tests/sai174_oracle.rs) echo mcp-contract ;;
        # SAI-204: OpenSandbox/codemode surface (adapter, broker core
        # and their integration inventories). Before SAI-204 these
        # paths fell to unknown/full while no lane enabled the
        # opensandbox feature for sai180/sai157/sai158 at all; lane
        # mcp now selects their named offline and live cases (the
        # live groups assert the NOT_RUN diagnosis without an
        # endpoint, never claimed as live evidence).
        src/sandbox.rs | src/codemode.rs | tests/sai180_overlay_journey.rs | tests/sai157_opensandbox.rs | tests/sai158_codemode.rs | tests/sai158_offline.rs) echo sandbox-contract ;;
        # SAI-204: headless vector rasterizer surface (planner,
        # vello_cpu render module and the sai179 integration suite
        # plus its reference recipe). Before SAI-204 these fell to
        # unknown/full and lane vector ran only vector:: unit tests.
        src/vector.rs | src/vector/* | tests/sai179_vector.rs | examples/orbita-vector.json) echo vector-contract ;;
        # SAI-147: TypeScript SDK package (generated types, transport,
        # fixtures, node tests, examples) routes lane sdk only.
        sdk/typescript/*) echo sdk-contract ;;
        # SAI-175: native schema-publication seam and schema-only type
        # modules (the src/discovery.rs schema_values() map: brief/
        # patch, diagnose, package, takes, request, budget,
        # authorization, processing, jobs (SAI-159), proposal,
        # timeline, context, composition/catalog and the procedural
        # RecipeDef). A change
        # here can alter the published schemas, limits vocabulary or
        # fingerprint, so the typed compatibility check must run.
        # Dual-role publishers keep their broader class instead:
        # src/modules.rs stays render-resolution (now with sdk),
        # src/film.rs and src/main.rs (binary note types over the
        # shared map) ride the conservative unknown fallback, whose
        # full set includes sdk since SAI-175.
        src/discovery.rs | src/planner.rs | src/diagnose.rs | src/package.rs | src/takes.rs | src/request.rs | src/budget.rs | src/authorization.rs | src/processing.rs | src/jobs.rs | src/style.rs | src/creative_proposal.rs | src/narrative_continuity.rs | src/cinematic_context.rs | src/cinematic_composition.rs | src/cinematic_catalog.rs | src/procedural.rs | src/storyboard.rs) echo native-schema-contract ;;
        examples/camera.json | docs/examples/action-cinema/procedural/catalog-folder/cameras/*.json) echo camera-only ;;
        # SAI-175: procedural catalog recipe/character/environment/
        # prop/vehicle data (every catalog-folder kind except
        # cameras, carved out above) is loaded by the academy tests;
        # it is executable input data, never inert docs.
        docs/examples/action-cinema/procedural/catalog-folder/*/*.json) echo recipe-contract ;;
        src/motion/physics/rapier_backend.rs | src/motion/physics/tests.rs | src/motion/contact/parry_backend.rs | src/motion/contact/tests.rs) echo physics-engine ;;
        src/motion/rig/* | src/motion/ik/* | src/motion/clip/* | src/motion/bake/* | src/motion/transition/* | src/motion/evade_fall/* | src/motion/physics/mod.rs | src/motion/contact/mod.rs | src/motion/mod.rs) echo motion-contract ;;
        # SAI-204: the evade-fall acceptance suite pairs with the
        # evade_fall module above; lane rapier now selects its
        # simulated-mode cases (the directed-fallback case is
        # cfg(not(rapier-backend)) and stays in the g2 default
        # builds). Before SAI-204 both paths fell to unknown/full.
        tests/sai169_evade_fall.rs) echo motion-contract ;;
        src/lab.rs | src/render.rs | src/modules.rs | src/modules/* | spike/src/* | spike/Cargo.toml) echo render-resolution ;;
        pipelines/certification.pipeline.kts | scripts/gates.sh | scripts/gates-reuse-regression.sh | scripts/gates-routing-regression.sh | scripts/gates-parity-regression.sh | scripts/verify-cinematic-academy.sh | scripts/release-pipeline.sh) echo certification ;;
        pipelines/release.pipeline.kts | scripts/package-release.sh | scripts/publish-release.sh | scripts/release-bytes-manifest.py) echo packaging ;;
        # SAI-175: prose stays inert wherever it lives — a Markdown
        # note under docs/examples/ is docs-only, while the lesson
        # JSON inputs beside it remain unknown (executable data).
        *.md | LICENSE | LICENSE-*) echo docs-only ;;
        docs/examples/*) echo unknown ;;
        docs/*) echo docs-only ;;
        *) echo unknown ;;
    esac
}

impact_lanes_for() { # class -> routed lane set (csv)
    # SAI-111 lane justification (see docs/gates.md): motion-contract
    # includes gpu-render-parity because the spike resolved subject is
    # built from rig FK worlds, clip sampling and bake replay frames,
    # and excludes media because the media fixture path (film/guide/
    # sonido over examples/two-views.json) imports no motion contract:
    # its artifacts cannot change with pose/track bytes, while the
    # release-binary compile it adds is already covered by the default
    # --lib build (lab included) and the spike build. gpu-capability
    # is not listed separately: the parity lane probes the device
    # itself before rendering. render-resolution always routes the
    # rendering lanes (media + parity), never none.
    # SAI-118: physics-engine/motion-contract also route
    # combined-backend (resting contact needs parry+rapier in one
    # build; neither single-feature lane runs it). academy-manual
    # routes lane direct only (its direct test is academy::tests::).
    # mcp-contract routes lane mcp only.
    # SAI-175: the SDK compatibility check (lane sdk: regenerated
    # types byte-compare, limits/describe vocabulary, typed
    # consumer) joins every class that can alter the published
    # contract surface: mcp-contract (describe cards and limits the
    # check pins are published over the MCP transport),
    # render-resolution (src/modules.rs publishes the Assembly
    # schema inside that class), native-schema-contract (the
    # schema seam/types themselves), and the certification/unknown
    # full sets (a gate-definition or unclassified change can
    # invalidate any single lane, sdk included — before SAI-175 a
    # schema change fell to unknown and ran nine lanes without the
    # compatibility check). native-schema-contract is g2+mcp+sdk:
    # g2 executes the full release suite (the module and discovery
    # tests, Puerto regression), mcp re-publishes the same schema
    # map over stdio, sdk proves typed compatibility; no media or
    # GPU lane reads schema bytes, so none is selected.
    # recipe-contract is lane direct only (academy::tests:: loads
    # the catalog folder; the media fixture never reads it).
    # camera-only deliberately excludes sdk: camera data changes
    # no published schema. Lane sdk never collapses (see
    # plan_collapse): no superset lane executes its checks.
    # SAI-204: sandbox-contract is lane mcp only (it now selects the
    # sai157/sai158/sai180 named inventories; no schema is published
    # by src/sandbox.rs or src/codemode.rs, so sdk is not selected).
    # vector-contract is lane vector only (vector:: unit tests plus
    # the sai179 integration inventory). Lane vector joins the
    # certification/unknown full sets for the same reason sdk did
    # in SAI-175: a gate-definition or unclassified change can
    # invalidate its meaning, and no superset lane is equivalent.
    case "$1" in
        docs-only | packaging) echo none ;;
        camera-only) echo default,direct,media ;;
        academy-manual) echo direct ;;
        mcp-contract) echo mcp,sdk ;;
        sandbox-contract) echo mcp ;;
        vector-contract) echo vector ;;
        sdk-contract) echo sdk ;;
        native-schema-contract) echo g2,mcp,sdk ;;
        recipe-contract) echo direct ;;
        physics-engine) echo default,parry,rapier,combined-backend ;;
        motion-contract) echo default,parry,rapier,combined-backend,gpu-render-parity ;;
        render-resolution) echo default,direct,media,gpu-render-parity,sdk ;;
        certification) echo g0,g2,parry,rapier,combined-backend,mcp,media,gpu-capability,gpu-render-parity,sdk,vector ;;
        *) echo g0,g2,parry,rapier,combined-backend,mcp,media,gpu-capability,gpu-render-parity,sdk,vector ;;
    esac
}

# impact_lanes_union <class...>: SAI-118 union of the lane sets of
# known classes, deduplicated, in canonical lane order. Each lane
# runs once in a routed run no matter how many classes select it.
impact_lanes_union() {
    local lane canon="" conocidas=""
    for clase in "$@"; do
        conocidas="$conocidas,$(impact_lanes_for "$clase")"
    done
    for lane in g0 g2 default parry rapier combined-backend mcp direct media gpu-capability gpu-render-parity sdk vector; do
        case ",$conocidas," in
            *",$lane,"*)
                if [ -z "$canon" ]; then canon=$lane; else canon="$canon,$lane"; fi
                ;;
        esac
    done
    echo "${canon:-none}"
}

# --- SAI-141: one executed plan per change ---------------------------------
# IMPACT_LANES is the declared guarantee selection. The executed plan
# collapses only lanes whose execution is equivalent to a superset lane
# already in the same selection, on every equivalence axis (revision,
# inputs, features, profile, target, execution evidence):
#   default -> g0: identical debug --lib filters (G0_PURE_FILTERS), no
#     features either way; g0 adds fmt/clippy and carries the same
#     SAI-127 lib execution evidence (assert_targets_executed lib).
#   direct -> g2: g2 executes the full unfiltered release suite, which
#     includes every DIRECT_FILTERS lib test with the same features
#     (none), profile (release) and target (lib); a direct-test failure
#     fails g2. Different-profile pairs (g0 vs g2, default vs direct)
#     never collapse.
# Collapsed lanes are reported (PLAN-COLLAPSE) and counted as reused;
# the superset lane still executes exactly once. SAI-175: lane sdk
# never collapses — g2 executes no node/tsc/contract check, so no
# selected superset is equivalent to it on the evidence axis.
PLAN_EXECUTED=""
PLAN_COLLAPSED=""
plan_collapse() { # lanes-csv -> sets PLAN_EXECUTED / PLAN_COLLAPSED (lane>by,...)
    local lanes=${1:-}
    PLAN_EXECUTED=""
    PLAN_COLLAPSED=""
    [ -n "$lanes" ] && [ "$lanes" != none ] || return 0
    local has_g0=false has_g2=false has_default=false has_direct=false
    case ",$lanes," in *,g0,*) has_g0=true ;; esac
    case ",$lanes," in *,g2,*) has_g2=true ;; esac
    case ",$lanes," in *,default,*) has_default=true ;; esac
    case ",$lanes," in *,direct,*) has_direct=true ;; esac
    local -a kept=()
    local lane
    local -a all=()
    IFS=',' read -ra all <<<"$lanes"
    for lane in "${all[@]}"; do
        if [ "$lane" = default ] && [ "$has_g0" = true ]; then
            if [ -z "$PLAN_COLLAPSED" ]; then PLAN_COLLAPSED="default>g0"; else PLAN_COLLAPSED="$PLAN_COLLAPSED,default>g0"; fi
            continue
        fi
        if [ "$lane" = direct ] && [ "$has_g2" = true ]; then
            if [ -z "$PLAN_COLLAPSED" ]; then PLAN_COLLAPSED="direct>g2"; else PLAN_COLLAPSED="$PLAN_COLLAPSED,direct>g2"; fi
            continue
        fi
        kept+=("$lane")
    done
    local k
    for k in "${kept[@]}"; do
        if [ -z "$PLAN_EXECUTED" ]; then PLAN_EXECUTED=$k; else PLAN_EXECUTED="$PLAN_EXECUTED,$k"; fi
    done
    return 0
}

plan_print() {
    local pair executed_count=0 reused_count=0
    if [ -n "$PLAN_EXECUTED" ]; then
        executed_count=$(printf '%s' "$PLAN_EXECUTED" | awk -F, '{print NF}')
    fi
    if [ -n "$PLAN_COLLAPSED" ]; then
        reused_count=$(printf '%s' "$PLAN_COLLAPSED" | awk -F, '{print NF}')
        local -a pairs=()
        IFS=',' read -ra pairs <<<"$PLAN_COLLAPSED"
        for pair in "${pairs[@]}"; do
            echo "PLAN-COLLAPSE lane=${pair%%>*} replaced_by=${pair#*>} class=$IMPACT_CLASS reason=equivalent-execution-superset (same revision/inputs/features/profile/target/evidence; superset lane executes once)"
        done
    fi
    echo "PLAN-RESULT class=$IMPACT_CLASS lanes=${IMPACT_LANES:-none} executed=${PLAN_EXECUTED:-none} collapsed=${PLAN_COLLAPSED:-none} executed_count=$executed_count reused_count=$reused_count"
}

plan_compute() { # [explicit-base]: impact_compute + collapse
    impact_compute "${1:-}"
    plan_collapse "$IMPACT_LANES"
}

# plan [--base REV]: declared lanes vs the one executed plan (never fails).
cmd_plan() {
    local base=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --base)
                [ "$#" -ge 2 ] || { echo "FALLO plan: --base needs a revision" >&2; return 2; }
                base=$2
                shift 2
                ;;
            *) echo "FALLO plan: unknown argument $1" >&2; return 2 ;;
        esac
    done
    plan_compute "$base"
    impact_print
    plan_print
    return 0
}

# plan-has <lane> [--base REV]: 0 iff the lane is in the executed plan,
# 1 iff it is not (or the plan is none), 2 on usage errors. Used by the
# PipelineK lane stages so both executors select the same guarantees.
cmd_plan_has() {
    local lane=${1:-}
    case "$lane" in
        g0 | g2 | default | parry | rapier | combined-backend | mcp | sdk | vector | direct | media | gpu-capability | gpu-render-parity) ;;
        *) echo "FALLO plan-has: unknown lane '${lane}' (g0|g2|default|parry|rapier|combined-backend|mcp|sdk|vector|direct|media|gpu-capability|gpu-render-parity)" >&2; return 2 ;;
    esac
    shift
    local base=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --base)
                [ "$#" -ge 2 ] || { echo "FALLO plan-has: --base needs a revision" >&2; return 2; }
                base=$2
                shift 2
                ;;
            *) echo "FALLO plan-has: unknown argument $1" >&2; return 2 ;;
        esac
    done
    plan_compute "$base"
    case ",$PLAN_EXECUTED," in
        *",$lane,"*)
            echo "PLAN-HAS lane=$lane result=in-plan class=$IMPACT_CLASS executed=${PLAN_EXECUTED:-none}"
            return 0
            ;;
    esac
    echo "PLAN-HAS lane=$lane result=not-in-plan class=$IMPACT_CLASS executed=${PLAN_EXECUTED:-none}"
    return 1
}

impact_resolve_base() { # explicit -> prints rev or empty
    local base=${1:-${SAIAKERA_IMPACT_BASE:-}}
    if [ -n "$base" ]; then
        if git rev-parse --verify --quiet "$base^{commit}" >/dev/null 2>&1; then
            git rev-parse --verify --quiet "$base^{commit}"
            return 0
        fi
        return 0
    fi
    if git rev-parse --verify --quiet "origin/main^{commit}" >/dev/null 2>&1; then
        git rev-parse --verify --quiet "origin/main^{commit}"
    elif git rev-parse --verify --quiet 'HEAD^' >/dev/null 2>&1; then
        git rev-parse --verify --quiet 'HEAD^'
    fi
}

# impact_compute [explicit-base]: sets IMPACT_* globals and writes the
# changed-path list to $TMP/impact-paths.txt. Always succeeds; any
# doubt resolves to class=unknown (conservative full coverage).
impact_compute() {
    IMPACT_CLASS=unknown
    IMPACT_LANES=$(impact_lanes_for unknown)
    IMPACT_DETAIL="unknown"
    IMPACT_BASE=""
    IMPACT_PATHS_FILE="$TMP/impact-paths.txt"
    : >"$IMPACT_PATHS_FILE" || true
    if ! command -v git >/dev/null 2>&1; then
        IMPACT_DETAIL="git-unavailable"
        return 0
    fi
    IMPACT_BASE=$(impact_resolve_base "${1:-}")
    if [ -z "$IMPACT_BASE" ]; then
        IMPACT_DETAIL="base-unavailable"
        return 0
    fi
    local diff_file="$TMP/impact-diff.txt" untracked_file="$TMP/impact-untracked.txt"
    if ! git diff --name-only --no-renames "$IMPACT_BASE" -- . >"$diff_file" 2>/dev/null; then
        IMPACT_DETAIL="diff-failed"
        IMPACT_BASE=""
        return 0
    fi
    # SAI-132: a failed or partial inventory is unknown, never empty.
    # Swallowing the untracked-scan or merge failure here used to
    # shrink the inventory to the diff alone, so a README change
    # beside an unscannable untracked Rust file routed docs-only
    # (lanes=none) and executed nothing. Both scans must succeed
    # outright; the merge lands through a staging file so partial
    # sort output can never become the inventory either. Any
    # failure returns the conservative unknown plan (full lane set
    # incl. g2) with the reason in IMPACT_DETAIL. A scan that
    # succeeds (even with zero untracked files) is confirmed-empty
    # and keeps the cheap paths below.
    if ! git ls-files --others --exclude-standard >"$untracked_file" 2>/dev/null; then
        IMPACT_DETAIL="untracked-scan-failed"
        IMPACT_BASE=""
        return 0
    fi
    local merged_file="$TMP/impact-paths-merged.txt"
    if ! sort -u "$diff_file" "$untracked_file" >"$merged_file" 2>/dev/null; then
        IMPACT_DETAIL="inventory-merge-failed"
        IMPACT_BASE=""
        return 0
    fi
    if ! mv "$merged_file" "$IMPACT_PATHS_FILE"; then
        IMPACT_DETAIL="inventory-merge-failed"
        IMPACT_BASE=""
        return 0
    fi
    # SAI-118 composition: inert docs-only/packaging companions are
    # set aside (they never escalate a known change); the remaining
    # known classes compose by union, each lane once, under
    # class=mixed. Any unknown path — or any scan failure above —
    # stays conservative: class=unknown with the full lane set. An
    # empty diff is a scan ambiguity, not inert input: unknown.
    local count p pc
    count=$(grep -c . "$IMPACT_PATHS_FILE" || true)
    if [ -z "$count" ] || [ "$count" = "0" ]; then
        IMPACT_DETAIL="no-changes"
        return 0
    fi
    local -a known_classes=()
    local inert_docs=false inert_packaging=false unknown_path=""
    while IFS= read -r p; do
        [ -n "$p" ] || continue
        pc=$(impact_path_class "$p")
        case "$pc" in
            docs-only) inert_docs=true ;;
            packaging) inert_packaging=true ;;
            unknown)
                if [ -z "$unknown_path" ]; then unknown_path="$p"; fi
                ;;
            *)
                case " ${known_classes[*]} " in
                    *" $pc "*) ;;
                    *) known_classes+=("$pc") ;;
                esac
                ;;
        esac
    done <"$IMPACT_PATHS_FILE"
    if [ -n "$unknown_path" ]; then
        IMPACT_DETAIL="unclassified-paths:$unknown_path"
        return 0
    fi
    if [ "${#known_classes[@]}" -eq 0 ]; then
        IMPACT_LANES=none
        if [ "$inert_docs" = true ] && [ "$inert_packaging" = true ]; then
            IMPACT_CLASS=mixed
            IMPACT_DETAIL="all-paths-inert-mixed"
        elif [ "$inert_docs" = true ]; then
            IMPACT_CLASS=docs-only
            IMPACT_DETAIL="all-paths-docs-only"
        else
            IMPACT_CLASS=packaging
            IMPACT_DETAIL="all-paths-packaging"
        fi
        return 0
    fi
    if [ "${#known_classes[@]}" -eq 1 ]; then
        IMPACT_CLASS=${known_classes[0]}
        IMPACT_LANES=$(impact_lanes_for "$IMPACT_CLASS")
        IMPACT_DETAIL="all-paths-"$IMPACT_CLASS
        return 0
    fi
    IMPACT_CLASS=mixed
    IMPACT_LANES=$(impact_lanes_union "${known_classes[@]}")
    local conocidas_csv=""
    local clase_conocida
    for clase_conocida in "${known_classes[@]}"; do
        if [ -z "$conocidas_csv" ]; then
            conocidas_csv=$clase_conocida
        else
            conocidas_csv="$conocidas_csv,$clase_conocida"
        fi
    done
    IMPACT_DETAIL="union-of-known:$conocidas_csv"
    return 0
}

impact_print() {
    local printed=0 p
    while IFS= read -r p; do
        [ -n "$p" ] || continue
        printed=$((printed + 1))
        if [ "$printed" -le 200 ]; then
            echo "IMPACT-PATH $p class=$(impact_path_class "$p")"
        fi
    done <"$IMPACT_PATHS_FILE"
    if [ "$printed" -gt 200 ]; then
        echo "IMPACT-PATH-TRUNCATED shown=200 total=$printed"
    fi
    echo "IMPACT-RESULT class=$IMPACT_CLASS reason=$IMPACT_DETAIL base=${IMPACT_BASE:-unavailable} paths=$printed lanes=$IMPACT_LANES"
}

# impact [--base REV]: print the classification and routed lane set.
cmd_impact() {
    local base=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --base)
                [ "$#" -ge 2 ] || { echo "FALLO impact: --base needs a revision" >&2; return 2; }
                base=$2
                shift 2
                ;;
            *) echo "FALLO impact: unknown argument $1" >&2; return 2 ;;
        esac
    done
    impact_compute "$base"
    impact_print
    return 0
}

# impact-check <declared-class> [--base REV]: PipelineK cross-check.
# Exit 1 when the declared class is invalid or differs from the
# computed class, so a plan-time lane pre-selection can never silently
# under-select relative to the actual change set. An empty declared
# class only prints the classification (diagnostic mode).
cmd_impact_check() {
    local declared=${1:-}
    case "$declared" in
        "" | camera-only | physics-engine | motion-contract | render-resolution | certification | docs-only | packaging | academy-manual | mcp-contract | sandbox-contract | vector-contract | sdk-contract | native-schema-contract | recipe-contract | mixed | unknown) ;;
        *)
            echo "FALLO impact-check: invalid declared class '$declared' (camera-only|physics-engine|motion-contract|render-resolution|certification|docs-only|packaging|academy-manual|mcp-contract|sandbox-contract|vector-contract|sdk-contract|native-schema-contract|recipe-contract|mixed|unknown)" >&2
            return 1
            ;;
    esac
    if [ "$#" -gt 0 ]; then shift; fi
    local base=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --base)
                [ "$#" -ge 2 ] || { echo "FALLO impact-check: --base needs a revision" >&2; return 2; }
                base=$2
                shift 2
                ;;
            *) echo "FALLO impact-check: unknown argument $1" >&2; return 2 ;;
        esac
    done
    impact_compute "$base"
    impact_print
    if [ -n "$declared" ] && [ "$declared" != "$IMPACT_CLASS" ]; then
        echo "FALLO impact-check: declared class=$declared computed class=$IMPACT_CLASS (refusing plan-time pre-selection that disagrees with the change set)" >&2
        return 1
    fi
    return 0
}

# routed_run_lane <name>: dispatch one routed lane name to its function.
routed_run_lane() {
    case "$1" in
        g0) g0 ;;
        g2) g2 ;;
        default) lane_default ;;
        parry) lane_parry ;;
        rapier) lane_rapier ;;
        vector) lane_vector ;;
        combined-backend) lane_combined_backend ;;
        mcp) lane_mcp ;;
        sdk) lane_sdk ;;
        media) lane_media ;;
        gpu-capability) lane_gpu_capability ;;
        gpu-render-parity) lane_gpu_render_parity ;;
        direct) lane_direct ;;
        *) echo "FALLO routed: unknown lane '$1'" >&2; return 1 ;;
    esac
}

# routed [--base REV]: run only the lanes the impact class selects.
# unknown runs the full set incl. g2 (the release authority still runs
# unconditionally inside the release pipelines; a routed PASS is an
# impact-subset verdict). All selected lanes run even after a FAIL so
# every verdict stays visible; FAIL (1) dominates NOT_RUN (3).
# SAI-118: dispatch iterates IMPACT_LANES (already the union of the
# known classes, inert companions excluded), so each lane runs once.
# SAI-141: dispatch iterates the executed plan (PLAN_EXECUTED after
# plan_collapse), so default/direct never re-execute work a selected
# g0/g2 already executes; collapses are reported before any lane runs.
# The certification/unknown classes (gate-definition changes, or a
# change set that could not be classified narrowly) also run the fast
# regressions first, failure included in the routed verdict; other
# classes skip them as not relevant (SAIAKERA_GATE_REGRESSIONS=0 opts
# out of the routed wiring only, never of the pipelines' stages).
cmd_routed() {
    local base=""
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --base)
                [ "$#" -ge 2 ] || { echo "FALLO routed: --base needs a revision" >&2; return 2; }
                base=$2
                shift 2
                ;;
            *) echo "FALLO routed: unknown argument $1" >&2; return 2 ;;
        esac
    done
    impact_compute "$base"
    impact_print
    plan_collapse "$IMPACT_LANES"
    plan_print
    local t0 t1 rc_final=0 rc_one=0 release_gate=not-executed-subset regressions_state=skipped-not-relevant
    local -a lane_list=()
    local lane_name
    t0=$(ahora_ns)
    if [ "$IMPACT_LANES" = none ]; then
        echo "ROUTED-SKIP class=$IMPACT_CLASS lanes=none reason=$IMPACT_DETAIL (no gate lane outcome depends on these paths; the release gate g2 remains mandatory and separate)"
    else
        case "$IMPACT_CLASS" in
            certification | unknown) regressions_state=executed ;;
        esac
        if [ "$regressions_state" = executed ] && [ "${SAIAKERA_GATE_REGRESSIONS:-1}" != 0 ]; then
            echo "== [routed] fast gate regressions (SAI-141, class=$IMPACT_CLASS)"
            rc_one=0
            cmd_regressions || rc_one=$?
            [ "$rc_one" -eq 1 ] && rc_final=1
            [ "$rc_one" -eq 2 ] && rc_final=1
            [ "$rc_one" -eq 3 ] && [ "$rc_final" -eq 0 ] && rc_final=3
        elif [ "$regressions_state" = executed ]; then
            regressions_state=skipped-opt-out
        fi
        case ",$PLAN_EXECUTED," in
            *,g2,*) release_gate=executed ;;
        esac
        IFS=',' read -ra lane_list <<<"$PLAN_EXECUTED"
        for lane_name in "${lane_list[@]}"; do
            rc_one=0
            routed_run_lane "$lane_name" || rc_one=$?
            [ "$rc_one" -eq 1 ] && rc_final=1
            [ "$rc_one" -eq 3 ] && [ "$rc_final" -eq 0 ] && rc_final=3
        done
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$rc_final" -eq 1 ] && resultado=FAIL
    [ "$rc_final" -eq 3 ] && resultado=NOT_RUN
    echo "ROUTED-RESULT class=$IMPACT_CLASS duration_s=$(segundos "$t0" "$t1") result=$resultado scope=impact-subset lanes=$IMPACT_LANES release_gate=$release_gate executed_lanes=${PLAN_EXECUTED:-none} collapsed=${PLAN_COLLAPSED:-none} regressions=$regressions_state"
    return "$rc_final"
}

# regressions [--serial|--jobs N]: the three fast shell suites together
# (SAI-141). Each suite runs in its own isolated process (own tmp fixture
# via mktemp, only its log under this invocation's $TMP); parallelism is
# bounded by --jobs / SAIAKERA_GATE_REGRESSION_JOBS (default and cap: the
# suite count, 3) and the serial fallback (--serial,
# SAIAKERA_GATE_REGRESSION_SERIAL=1, jobs=1, or a nested invocation)
# runs the identical suites one by one. All outputs are retained under
# $TMP and replayed in canonical order after every child finishes, so a
# failing suite never hides another suite's result; any child failure
# propagates (FAIL dominates NOT_RUN). Suites always execute
# (reused=0): they are the evidence generators for the reuse contract
# itself, so collapsing them would void the guarantee; the reuse
# suite's own hit/miss assertions stay inside its retained output.
# SAIAKERA_GATE_REGRESSIONS_DIR
# overrides the suite directory (used by the routing regression's stub
# tests; production default is $PWD/scripts).
cmd_regressions() {
    local jobs=${SAIAKERA_GATE_REGRESSION_JOBS:-3}
    local serial=false
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --serial) serial=true; shift ;;
            --jobs)
                [ "$#" -ge 2 ] || { echo "FALLO regressions: --jobs needs a number" >&2; return 2; }
                jobs=$2
                shift 2
                ;;
            *) echo "FALLO regressions: unknown argument $1" >&2; return 2 ;;
        esac
    done
    case "$jobs" in
        *[!0-9]* | "")
            echo "FALLO regressions: invalid jobs '$jobs' (expected a positive integer; parallelism stays bounded by the suite count)" >&2
            return 2
            ;;
    esac
    if [ "$jobs" -lt 1 ]; then
        echo "FALLO regressions: invalid jobs '$jobs' (expected a positive integer)" >&2
        return 2
    fi
    if [ "${SAIAKERA_GATE_REGRESSION_SERIAL:-0}" = 1 ]; then serial=true; fi
    if [ -n "${SAIAKERA_GATE_REGRESSIONS_ACTIVE:-}" ]; then serial=true; fi
    local -a names=(parity reuse routing)
    local -a files=(gates-parity-regression.sh gates-reuse-regression.sh gates-routing-regression.sh)
    local effective=$jobs mode=parallel
    if [ "$serial" = true ] || [ "$jobs" -eq 1 ]; then
        effective=1
        mode=serial
    elif [ "$effective" -gt 3 ]; then
        effective=3
    fi
    local dir=${SAIAKERA_GATE_REGRESSIONS_DIR:-"$PWD/scripts"}
    echo "== [regressions] suites=${names[*]} jobs=$effective mode=$mode dir=$dir"
    local t_all0 t_all1
    t_all0=$(ahora_ns)
    local -a starts=(0 0 0) ends=(0 0 0) rcs=(1 1 1) pids=(0 0 0)
    local next=0 i
    while [ "$next" -lt 3 ]; do
        local -a batch_idx=()
        local launched=0 launched_i
        while [ "$launched" -lt "$effective" ] && [ "$next" -lt 3 ]; do
            i=$next
            next=$((next + 1))
            launched=$((launched + 1))
            batch_idx+=("$i")
            starts[i]=$(ahora_ns)
            if [ ! -f "$dir/${files[i]}" ]; then
                echo "FALLO regressions: suite not found: $dir/${files[i]} (no retained output beyond this line)" >"$TMP/reg-${names[i]}.log"
                rcs[i]=1
                ends[i]=$(ahora_ns)
            elif [ "$effective" -eq 1 ]; then
                SAIAKERA_GATE_REGRESSIONS_ACTIVE=1 bash "$dir/${files[i]}" >"$TMP/reg-${names[i]}.log" 2>&1
                rcs[i]=$?
                ends[i]=$(ahora_ns)
            else
                ( SAIAKERA_GATE_REGRESSIONS_ACTIVE=1 bash "$dir/${files[i]}"; echo $? >"$TMP/reg-${names[i]}.rc" ) >"$TMP/reg-${names[i]}.log" 2>&1 &
                pids[i]=$!
            fi
        done
        for launched_i in "${batch_idx[@]}"; do
            if [ "${pids[launched_i]}" -ne 0 ]; then
                wait "${pids[launched_i]}" 2>/dev/null || true
                rcs[launched_i]=$(cat "$TMP/reg-${names[launched_i]}.rc" 2>/dev/null || echo 1)
                ends[launched_i]=$(ahora_ns)
            fi
        done
    done
    t_all1=$(ahora_ns)
    local rc_final=0 rres
    for i in 0 1 2; do
        cat "$TMP/reg-${names[i]}.log" 2>/dev/null || echo "FALLO regressions: no retained output for suite ${names[i]}"
        case "${rcs[i]}" in
            0) rres=PASS ;;
            3) rres=NOT_RUN ;;
            *) rres=FAIL ;;
        esac
        echo "SUITE-RESULT gate=regressions suite=${names[i]} result=$rres rc=${rcs[i]} duration_s=$(segundos "${starts[i]}" "${ends[i]}")"
        [ "$rres" = FAIL ] && rc_final=1
        [ "$rres" = NOT_RUN ] && [ "$rc_final" -eq 0 ] && rc_final=3
    done
    local resultado=PASS
    [ "$rc_final" -eq 1 ] && resultado=FAIL
    [ "$rc_final" -eq 3 ] && resultado=NOT_RUN
    echo "REGRESSIONS-RESULT result=$resultado suites=3 executed=3 reused=0 jobs=$effective mode=$mode duration_s=$(segundos "$t_all0" "$t_all1")"
    return "$rc_final"
}

g0() {
    local frio t0 t1
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
    # SAI-106 reuse: a stored PASS for the exact g0 key (fmt + clippy +
    # pure subset over REUSE_G0_PATHS, rustfmt/clippy versions included)
    # stands in for re-execution; the selection guard passed when that
    # PASS was earned on identical inputs. A miss executes below.
    REUSE_EXTRA="rustfmt=$(rustfmt --version 2>/dev/null);clippy=$(cargo clippy --version 2>/dev/null)"
    if reuse_compute g0 debug "cargo fmt -- --check; cargo clippy --locked --all-targets -- -D warnings; cargo test --locked --lib -- ${G0_PURE_FILTERS[*]}" "${REUSE_G0_PATHS[@]}"; then
        if reuse_hit g0; then
            echo "REUSE-RESULT gate=g0 state=hit key=$REUSE_KEY (prior PASS reused; fmt/clippy/tests not executed)"
            t1=$(ahora_ns)
            gate_result g0 "$frio" "$(segundos "$t0" "$t1")" PASS
            REUSE_EXTRA=""
            return 0
        fi
        echo "REUSE-RESULT gate=g0 state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    REUSE_EXTRA=""
    # SAI-099: the prongs are independent. A failing prong still fails the
    # gate, but no longer short-circuits the later prongs, so their verdicts
    # stay visible. At base 6a57900 the fmt prong fails on pre-existing
    # drift (src/cinematic_project.rs, src/main.rs:3747): previously that
    # hid clippy/test state behind the fmt FAIL (SAI-084/095 had to re-run
    # those steps directly); now g0 reports FAIL with every prong's own
    # STEP-RESULT, honestly and without hiding anything.
    run_step g0 - cargo fmt -- --check || true
    run_step g0 debug cargo clippy --locked --all-targets -- -D warnings || true
    # Pure/fast subset by selection, no test moved (full history in
    # docs/gates.md): historical modules plus the SAI-099 pure additions.
    # In this default build the rapier/parry-gated tests inside contact/
    # bake/transition are cfg'd out, so the selection stays the cheap pure
    # subset (FK/IK/clip/contact-direct/bake-direct/transition-kinematic,
    # procedural recipes, geometry budgets, modules::transforms affines,
    # modules::meshview indexed-mesh stills).
    # assert_selected fails the gate if any filter matches 0 tests, so the
    # SAI-050 silent-zero failure mode cannot pass again. Still out on
    # purpose: media-generating/sweep modules (guide/package/received and
    # the modules:: rehearsal sweep; g2/g3), binary tests and the planner
    # sweep in src/tests.rs (g1/g2 release), and the debug-ignored
    # release-only tests (cfg_attr in film/planner/takes). The full debug
    # suite is not fast (SAI-038 cold: 339.65 s) and is not g0.
    if assert_selected g0 cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}"; then
        run_test_step g0 debug cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}" || true
    fi
    # SAI-127: the lib target must show executed tests, not just exit 0.
    if [ "$gate_fallo" -eq 0 ]; then
        assert_targets_executed g0 lib || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result g0 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    if [ "$resultado" = PASS ]; then
        reuse_store g0
    else
        reuse_forget g0
    fi
    return "$gate_fallo"
}

# SAI-106: g1 never reuses (caller-supplied filters are the task
# surface; unfiltered g1 repeats g2, which always executes).
# SAI-118: a requested selection is guarded twice — the --list check
# fails before running when any filter matches zero tests in the
# aggregate across all targets (the SELECTED lines name the missing
# selector), and the post-run check fails when cargo exits 0 but zero
# tests executed in total. Unfiltered g1 keeps only the post-run check.
g1() {
    local frio t0 t1
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    if [ "$#" -gt 0 ]; then
        if assert_selected g1 cargo test --release --locked -- "$@"; then
            run_test_step g1 release cargo test --release --locked -- "$@" || true
        fi
    else
        run_test_step g1 release cargo test --release --locked -- "$@" || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        assert_executed_nonzero g1 || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result g1 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

# Regresión Puerto (AC3/F72): códigos del contrato CLI de PUERTO.md.
# inspect=2 (la toma original falla por diseño), plan=0 (hay parche),
# diagnose puerto+near=2 (primer fallo en F72), film two-views=0.
puerto_regression() {
    local gate=$1
    run_case "$gate" inspect 2 "$TMP/inspect.json" inspect examples/puerto.json
    run_case "$gate" plan 0 "$TMP/plan.json" plan examples/puerto.json
    assert_json "$gate" plan "assert d['patch'] is not None" \
        "plan de Puerto emite parche (500/506/550 cm)"
    run_case "$gate" diagnose 2 "$TMP/diagnose.json" \
        diagnose examples/puerto.json examples/near.json
    assert_json "$gate" diagnose \
        "assert d['first_failure'] is not None and d['first_failure']['frame']==72" \
        "el primer fallo de Puerto+near sigue en F72"
    run_case "$gate" diagnose-f72 2 "$TMP/diagnose-f72.json" \
        diagnose examples/puerto.json examples/near.json 72
    assert_json "$gate" diagnose-f72 \
        "assert d['frame'] is not None and d['frame']['frame']==72" \
        "diagnose por fotograma devuelve F72"
    run_case "$gate" film 0 "$TMP/film.json" film examples/two-views.json
    run_case "$gate" frame59 0 "$TMP/frame59.json" frame examples/two-views.json 59
    run_case "$gate" frame60 0 "$TMP/frame60.json" frame examples/two-views.json 60
    # still F72 con la alternativa que falla: JPEG legible, no vacío.
    run_case "$gate" still-f72 0 "$TMP/still-f72.jpg" \
        still examples/puerto.json 72 examples/near.json
    if python3 -c "
import sys
data = open(sys.argv[1], 'rb').read()
assert len(data) > 100 and data[:2] == b'\xff\xd8', 'no es JPEG'
" "$TMP/still-f72.jpg" 2>"$TMP/still-f72.checkerr"; then
        echo "OK    still-f72 — JPEG de F72 con near.json"
    else
        echo "FALLO still-f72 — JPEG de F72 con near.json" >&2
        cat "$TMP/still-f72.checkerr" >&2
        fallos=$((fallos + 1))
        gate_fallo=1
    fi
}

# SAI-106: g2 never reuses. It is the release authority (SAI-099
# g2-equivalent): every release/certification invocation executes the
# full suite + Puerto regression, routed or not.
g2() {
    local frio t0 t1
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    run_test_step g2 release cargo test --release --locked || true
    # SAI-118: the full-suite selection must also execute something;
    # a vacuous 0-test release run is FAIL, never PASS.
    if [ "$gate_fallo" -eq 0 ]; then
        assert_executed_nonzero g2 || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        run_step g2 release cargo build --release --locked || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        puerto_regression g2 || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result g2 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

# run_media_checks <gate>: the g3 multimedia body (release build +
# film/guide/sound with artifact verification), shared by g3,
# lane media and the gpu-media alias. Returns 0 PASS, 1 FAIL,
# 3 NOT_RUN (no ffmpeg/ffprobe). The guarantee callers may claim from
# it is media encode + AV artifacts only — no GPU device, no render.
run_media_checks() {
    local gate=$1
    gate_fallo=0
    if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
        echo "NOT_RUN $gate: ffmpeg/ffprobe not on PATH"
        return 3
    fi
    run_step "$gate" release cargo build --release --locked || true
    if [ "$gate_fallo" -eq 0 ]; then
        run_case "$gate" film 0 "$TMP/film.json" film examples/two-views.json
        run_case "$gate" guia 0 "$TMP/guia.json" \
            guide examples/two-views.json "$TMP/guia.mp4" --sonido
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        assert_file "$gate" "guide escribe el MP4" "$TMP/guia.mp4"
        assert_file "$gate" "guide --sonido escribe la pista hermana" "$TMP/guia.sound.wav"
        run_case "$gate" sonido 0 "$TMP/sonido.json" \
            sonido examples/two-views.json "$TMP/pista.wav"
        assert_file "$gate" "sonido escribe el WAV" "$TMP/pista.wav"
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        local frames duracion
        frames=$(ffprobe -v error -count_frames -select_streams v:0 \
            -show_entries stream=nb_read_frames -of csv=p=0 "$TMP/guia.mp4" 2>/dev/null)
        duracion=$(ffprobe -v error -show_entries format=duration \
            -of csv=p=0 "$TMP/guia.mp4" 2>/dev/null)
        if [ -n "$frames" ] && [ "$frames" -gt 0 ] 2>/dev/null \
            && awk -v d="$duracion" 'BEGIN { exit !(d > 0) }'; then
            echo "OK    ffprobe guia.mp4: $frames fotogramas, ${duracion}s"
        else
            echo "FALLO ffprobe guia.mp4: frames=$frames duracion=$duracion" >&2
            fallos=$((fallos + 1))
            gate_fallo=1
        fi
        if python3 -c "
import sys, wave
w = wave.open(sys.argv[1])
assert w.getnchannels() == 2 and w.getframerate() == 48000 and w.getsampwidth() == 2
assert w.getnframes() > 0, 'WAV vacío'
frames = w.getnframes()
w.close()
print(frames)
" "$TMP/pista.wav" >"$TMP/sonido.frames" 2>"$TMP/sonido.checkerr"; then
            echo "OK    pista.wav: PCM s16le 48 kHz estéreo, $(cat "$TMP/sonido.frames") muestras"
        else
            echo "FALLO pista.wav: formato inesperado" >&2
            cat "$TMP/sonido.checkerr" >&2
            fallos=$((fallos + 1))
            gate_fallo=1
        fi
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        # SAI-211: doctor --for/--verify through the same
        # media selector: the exact encoder listing plus a
        # real synthetic encode inspected by ffprobe, with
        # the synthetic file removed from TMPDIR afterwards.
        run_case "$gate" doctor-guide-verify 0 "$TMP/doctor-guide.json" \
            doctor --for guide.mp4 --json --verify
        assert_json "$gate" doctor-guide "assert d['schema'] == 'saiakera.doctor.v1', d.get('schema')" "doctor v1 schema preserved"
        assert_json "$gate" doctor-guide "c = {x['code']: x for x in d['checks']}; assert c['guide_encoder']['status'] == 'pass', c['guide_encoder']" "guide_encoder pass"
        assert_json "$gate" doctor-guide "c = {x['code']: x for x in d['checks']}; assert c['guide_verification']['status'] == 'pass', c['guide_verification']" "guide_verification pass"
        assert_json "$gate" doctor-guide "c = {x['code']: x for x in d['checks']}; assert c['guide_verification']['frames_decoded'] == 12 and c['guide_verification']['pixel_format'] == 'yuv420p' and c['guide_verification']['independent'] is True, c['guide_verification']" "synthetic inspected by ffprobe: 12 frames, yuv420p, independent"
        assert_json "$gate" doctor-guide "assert d['guide']['muxed_track'] is False and d['guide']['sibling_wav']['muxed'] is False, d['guide']" "sibling WAV not muxed"
        if [ -z "$(find "$TMPDIR" -maxdepth 1 -name 'saiakera-doctor-verify-*' -print -quit 2>/dev/null)" ]; then
            echo "OK    doctor --verify removed its synthetic guide from TMPDIR"
        else
            echo "FALLO doctor --verify left synthetic storage in TMPDIR" >&2
            fallos=$((fallos + 1))
            gate_fallo=1
        fi
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        return 0
    fi
    return 1
}

# SAI-106: g3 never reuses (release multimedia variant of the media
# body; lane media is the reusable task-level form of the same body).
g3() {
    local frio t0 t1 rc
    frio=$(es_frio release)
    t0=$(ahora_ns)
    run_media_checks g3
    rc=$?
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$rc" -eq 1 ] && resultado=FAIL
    [ "$rc" -eq 3 ] && resultado=NOT_RUN
    gate_result g3 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$rc"
}

# --- SAI-099 lanes ---------------------------------------------------------
# lane default: capability needs = locked default build only (no optional
# feature deps, no media tools, no GPU). Runs the g0 pure subset in debug
# without the fmt/clippy prongs; the zero-selection guard applies.
lane_default() {
    local frio t0 t1
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
    # SAI-106 reuse over REUSE_LIB_PATHS (see g0): exact-key PASS only.
    if reuse_compute lane-default debug "cargo test --locked --lib -- ${G0_PURE_FILTERS[*]}" "${REUSE_LIB_PATHS[@]}"; then
        if reuse_hit lane-default; then
            echo "REUSE-RESULT gate=lane-default state=hit key=$REUSE_KEY (prior PASS reused; tests not executed)"
            t1=$(ahora_ns)
            gate_result lane-default "$frio" "$(segundos "$t0" "$t1")" PASS
            return 0
        fi
        echo "REUSE-RESULT gate=lane-default state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    if assert_selected lane-default cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}"; then
        run_test_step lane-default debug cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}" || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        assert_targets_executed lane-default lib || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result lane-default "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    if [ "$resultado" = PASS ]; then
        reuse_store lane-default
    else
        reuse_forget lane-default
    fi
    return "$gate_fallo"
}

# run_feature_lane <gate> <feature> <package> <profile> <run-filter...> -- <marker-filter...>
# Capability needs = the feature's locked deps available offline (probe;
# missing = NOT_RUN exit 3). Marker filters name feature-gated tests, so a
# lane whose feature silently compiled out its gated tests fails the
# selection guard instead of passing on the pure subset alone.
run_feature_lane() {
    local gate=$1 feature=$2 package_name=$3 perfil=$4
    shift 4
    local -a run_filters=()
    while [ "$1" != "--" ]; do
        run_filters+=("$1")
        shift
    done
    shift
    local -a marker_filters=("$@")
    local frio t0 t1
    frio=$(es_frio "$perfil")
    t0=$(ahora_ns)
    gate_fallo=0
    echo "CAPABILITY gate=$gate needs=locked '$feature' deps offline (package $package_name)"
    if ! lane_dep_available "$gate" "$feature" "$package_name"; then
        echo "NOT_RUN $gate: feature capability unavailable (feature=$feature package=$package_name)"
        gate_result "$gate" "$frio" "$(segundos "$t0" "$(ahora_ns)")" NOT_RUN
        return 3
    fi
    local -a union_filters=("${run_filters[@]}" "${marker_filters[@]}")
    # SAI-106 reuse: the capability probe above always runs first, so a
    # now-missing feature dependency still reports NOT_RUN instead of
    # reusing an old PASS. The key carries the feature in the cmd line.
    if reuse_compute "$gate" "$perfil" "cargo test --locked --features $feature --lib -- ${union_filters[*]}" "${REUSE_LIB_PATHS[@]}"; then
        if reuse_hit "$gate"; then
            echo "REUSE-RESULT gate=$gate state=hit key=$REUSE_KEY (prior PASS reused; tests not executed)"
            t1=$(ahora_ns)
            gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" PASS
            return 0
        fi
        echo "REUSE-RESULT gate=$gate state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    if assert_selected "$gate" cargo test --locked --features "$feature" --lib -- "${union_filters[@]}"; then
        run_test_step "$gate" "$perfil" cargo test --locked --features "$feature" --lib -- "${run_filters[@]}" || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        assert_targets_executed "$gate" lib || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    if [ "$resultado" = PASS ]; then
        reuse_store "$gate"
    else
        reuse_forget "$gate"
    fi
    return "$gate_fallo"
}

lane_parry() {
    run_feature_lane lane-parry parry-backend parry3d debug \
        'motion::contact::' -- 'parry_backend_agrees_with_analytic'
}

# SAI-204: the sai169 simulated-mode inventory. Every case in
# tests/sai169_evade_fall.rs except the directed-fallback case
# (cfg(not(feature = "rapier-backend")), exercised by the default
# builds inside g2), selected by full name so a rename, a filtered
# case or an ignored run fails closed instead of passing on the
# --lib subset alone. Before SAI-204 no lane enabled rapier-backend
# for this target, so sai169_ac3_ac4_simulated_transfer_once never
# executed anywhere (g2 builds without the feature).
SAI169_RAPIER_FILTERS=(sai169_ac1_brief_descriptor_and_standard_clip \
    sai169_ac3_ac4_simulated_transfer_once \
    sai169_ac2_ac8_five_constraints_and_beats \
    sai169_ac7_clock_pairs_hold_impact_projectile \
    sai169_ac3_camera_only_zero_steps_impact_invalidates \
    sai169_ac5_native_replay_two_angles_and_refusals \
    sai169_ac6_composition_registration_and_film_root \
    sai169_ac8_independent_controls \
    sai169_ac9_anchors_three_cameras_planar_absent)

lane_rapier() {
    local rc=0
    run_feature_lane lane-rapier rapier-backend rapier3d debug \
        'motion::physics::' 'motion::bake::' 'motion::transition::' -- \
        'reproducibility_bit_identical' 'physics_bake_replay_matches_direct_simulation' || rc=$?
    if [ "$rc" -ne 0 ]; then
        return "$rc"
    fi
    # SAI-204: the sai169 integration target under the same feature.
    # The --lib part above may reuse (its key covers the library
    # inputs); this integration case always executes, like lane mcp,
    # because the reuse key does not cover tests/*.rs. A missing
    # capability already returned NOT_RUN above, so reaching here
    # means the rapier tree resolved offline.
    local gate=lane-rapier
    echo "EVIDENCE-KIND gate=$gate target=sai169_evade_fall kind=rapier-simulation features=rapier-backend"
    if assert_selected "$gate" cargo test --locked --features rapier-backend --test sai169_evade_fall -- "${SAI169_RAPIER_FILTERS[@]}"; then
        run_test_step "$gate" debug cargo test --locked --features rapier-backend --test sai169_evade_fall -- "${SAI169_RAPIER_FILTERS[@]}" || true
    fi
    assert_targets_executed "$gate" sai169_evade_fall=${#SAI169_RAPIER_FILTERS[@]} || true
    return "$gate_fallo"
}

# lane combined-backend (SAI-118): the resting-contact contract
# (parry_backend_agrees_on_resting_contact, physics tests) cross-checks
# the Rapier-stepped resting snapshot through the Parry backend, so it
# only exists in a build with BOTH features; neither single-feature
# lane above ever runs it. Capability needs = both features' locked
# deps resolvable offline (probe each; missing = NOT_RUN exit 3, the
# portable default build stays independent). The marker is also the
# selection guard: if the combined build silently compiles the test
# out, assert_selected FAILs instead of passing vacuously. Reuse
# mirrors run_feature_lane (exact key over REUSE_LIB_PATHS, which
# includes src/motion/physics/tests.rs).
# lane vector (SAI-179): the optional headless vector rasterizer
# behind `vector-render`. Capability needs = all four locked deps
# resolvable offline (probe each; missing = NOT_RUN exit 3, the
# portable default build stays independent of graphical deps).
# The marker is the selection guard: if the feature build silently
# compiles the render tests out, assert_selected FAILs.
lane_vector() {
    local gate=lane-vector
    local frio t0 t1
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    echo "CAPABILITY gate=$gate needs=locked 'vector-render' deps offline (packages vello_cpu, kurbo, peniko, skrifa)"
    local pkg
    for pkg in vello_cpu kurbo peniko skrifa; do
        if ! lane_dep_available "$gate" vector-render "$pkg"; then
            echo "NOT_RUN $gate: vector capability unavailable (feature=vector-render package=$pkg)"
            t1=$(ahora_ns)
            gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" NOT_RUN
            return 3
        fi
    done
    local rc=0
    run_feature_lane lane-vector vector-render vello_cpu debug \
        'vector::' -- 'vector_probe_declares_cpu_device' || rc=$?
    if [ "$rc" -ne 0 ]; then
        return "$rc"
    fi
    # SAI-204: the sai179 integration inventory (SAI-179) under the
    # same feature. Before SAI-204 this lane ran only the vector::
    # unit subset; the six integration cases ran solely inside the
    # unfiltered g2 suite (via the dev-dependency feature), so a
    # routed vector change never selected the lane that exercises
    # the rasterizer end to end. Always executes (the reuse key
    # above covers --lib inputs, not tests/*.rs).
    echo "EVIDENCE-KIND gate=$gate target=sai179_vector kind=offline features=vector-render"
    if assert_selected "$gate" cargo test --locked --features vector-render --test sai179_vector -- "${SAI179_FILTERS[@]}"; then
        run_test_step "$gate" debug cargo test --locked --features vector-render --test sai179_vector -- "${SAI179_FILTERS[@]}" || true
    fi
    assert_targets_executed "$gate" sai179_vector=${#SAI179_FILTERS[@]} || true
    return "$gate_fallo"
}

# SAI-204: the sai179 integration inventory, selected by full name.
SAI179_FILTERS=(sai179_plan_composes_transforms_bounds_baselines_clock_and_cost \
    sai179_first_check_samples_f0_f23_f47_in_both_directions \
    sai179_render_48_frames_anchor_clipping_order_glyphs_and_alpha \
    sai179_rejections_name_the_field_preserve_previous_and_allocate_nothing \
    sai179_caption_window_reuse_missing_device_and_portable_plan \
    sai179_dependency_receipt_and_shared_descriptor)

lane_combined_backend() {
    local gate=lane-combined-backend
    local frio t0 t1 resultado
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
    echo "CAPABILITY gate=$gate needs=locked 'parry-backend,rapier-backend' deps offline (packages parry3d, rapier3d)"
    if ! lane_dep_available "$gate" parry-backend parry3d || ! lane_dep_available "$gate" rapier-backend rapier3d; then
        echo "NOT_RUN $gate: combined-backend capability unavailable (features=parry-backend,rapier-backend packages=parry3d,rapier3d)"
        t1=$(ahora_ns)
        gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" NOT_RUN
        return 3
    fi
    if reuse_compute "$gate" debug "cargo test --locked --features parry-backend,rapier-backend --lib -- parry_backend_agrees_on_resting_contact" "${REUSE_LIB_PATHS[@]}"; then
        if reuse_hit "$gate"; then
            echo "REUSE-RESULT gate=$gate state=hit key=$REUSE_KEY (prior PASS reused; tests not executed)"
            t1=$(ahora_ns)
            gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" PASS
            return 0
        fi
        echo "REUSE-RESULT gate=$gate state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    if assert_selected "$gate" cargo test --locked --features parry-backend,rapier-backend --lib -- 'parry_backend_agrees_on_resting_contact'; then
        run_test_step "$gate" debug cargo test --locked --features parry-backend,rapier-backend --lib -- 'parry_backend_agrees_on_resting_contact' || true
    fi
    # SAI-127: the single resting-contact test must actually execute;
    # an ignored-only run (cargo exit 0) FAILs and never reaches reuse.
    if [ "$gate_fallo" -eq 0 ]; then
        assert_targets_executed "$gate" lib || true
    fi
    t1=$(ahora_ns)
    resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    if [ "$resultado" = PASS ]; then
        reuse_store "$gate"
    else
        reuse_forget "$gate"
    fi
    return "$gate_fallo"
}

# SAI-204 required-case inventories for lane mcp, selected by full
# name. Each array is one target's named guarantee: assert_selected
# fails when any name selects zero tests (renamed/removed/filtered),
# and assert_targets_executed fails when the grouped run executes
# fewer than the array length (ignored or partial runs). Live groups
# run the real service only with their endpoint env configured;
# without it the cases assert the precise NOT_RUN diagnosis, which
# is an offline check and is never reported as live evidence.
# tests/mcp_stdio.rs clients: discovery/negotiation (SAI-118), the
# clock-range read with no image drawn (SAI-143), the opt-in jobs
# endpoint (SAI-159) and the reviewed-recipe invocation (SAI-156).
MCP_STDIO_FILTERS=(cliente_real_negocia_diagnostica_y_cancela \
    cliente_real_lee_el_rango_de_reloj_sin_dibujar \
    cliente_real_usa_el_endpoint_opt_in_de_trabajos \
    cliente_real_corre_receta_revisada_e_inspecciona_sin_redibujar)
# tests/sai174_oracle.rs (SAI-174): cfg(all(mcp, opensandbox)), so no
# pre-SAI-204 lane ever compiled it (lane mcp enabled only mcp).
SAI174_FILTERS=(sai174_clock_brief_over_stdio_full_discovery_then_read \
    sai174_orbe_brief_recipe_outcome_and_counters \
    sai174_ac6_offline_six_plus_two_parity_bake_and_face_hands \
    sai174_driver_attempt_id_and_tool_error_separation)
# tests/sai180_overlay_journey.rs (SAI-180): cfg(opensandbox) file;
# the offline group runs without any endpoint, the MCP case needs
# mcp too, and the live guest case is separated below.
SAI180_OFFLINE_FILTERS=(sai180_ac1_fixed_wire_plan_matches_typed_sdk \
    sai180_ac2_core_strategy_reserve_gates_and_expiry \
    sai200_overlay_order_independence_and_reserve_gate \
    sai180_ac3_job_grant_replay_and_expiry_stops \
    sai180_ac4_trusted_choice_recomposites_one_sample \
    sai180_ac1_mcp_stdio_board_matches_typed_board)
SAI180_LIVE_FILTERS=(sai180_ac2_live_guest_strategy_real_sandbox)
# tests/sai157_opensandbox.rs (SAI-157): offline admission gates plus
# the live pinned-session cases (endpoint-gated, NOT_RUN-diagnosis
# offline).
SAI157_OFFLINE_FILTERS=(sai157_offline_admission_and_not_run \
    sai157_mutated_digest_never_runs)
SAI157_LIVE_FILTERS=(sai157_real_pinned_run_and_cleanup \
    sai157_network_denial_and_cancel \
    sai157_expiry_cleanup_confirmed \
    sai157_storage_quota_outcome_is_clean)
# tests/sai158_offline.rs (SAI-158): host-core broker, no endpoint.
SAI158_OFFLINE_FILTERS=(discover_projects_only_the_granted_subset \
    first_success_batch_blocks_the_reserve_batch \
    complete_no_match_allows_one_reserve_batch_then_quota_ends \
    partial_first_batch_never_unlocks_reserve \
    incomplete_coverage_never_unlocks_reserve \
    replay_stale_and_wrong_generation_are_rejected \
    missing_grant_unknown_function_and_persist_attempts \
    fabricated_handles_and_verdict_claims_are_rejected \
    cancellation_and_deadline_charge_nothing \
    projection_comes_from_the_same_grant_object)
# tests/sai158_codemode.rs (SAI-158): live guest cases, endpoint-gated.
SAI158_LIVE_FILTERS=(sai158_ac7_miss_path_two_batches_shared_allowance \
    sai158_ac8_first_success_six_visits_no_second_batch \
    sai158_ac8_incomplete_never_second_batch \
    sai158_ac3_nonterminating_ends_cleanup_before_reuse \
    sai158_ac3_negative_gauntlet_in_guest \
    sai158_ac8_transport_failure_never_second_batch \
    sai158_ac8_cancellation_interrupts_guest)

# run_mandatory_target <gate> <features> <target> <kind> <profile> <filter...>
# SAI-204: one selection list and one grouped cargo run for the
# target's whole named inventory (libtest ORs the filters), labelled
# by evidence kind so a live endpoint case is never read as offline
# evidence or vice versa. Failures land in gate_fallo; the caller
# validates every target independently at the end. Profile is
# per-target: sai174 runs release because its AC6 bake parity
# exceeds its internal 600 s allowance in debug on this host
# (observed FAIL at 712 s, SAI-204) and its harness documents the
# release invocation (docs/sai174-measurement.md).
run_mandatory_target() {
    local gate=$1 features=$2 target=$3 kind=$4 perfil=$5
    shift 5
    local release_flag=""
    if [ "$perfil" = release ]; then
        release_flag=" --release"
    fi
    echo "EVIDENCE-KIND gate=$gate target=$target kind=$kind features=$features profile=$perfil"
    if [ "$kind" = live ]; then
        echo "EVIDENCE-NOTE gate=$gate target=$target note=live-cases-exercise-the-real-service-only-with-endpoint-env-set; without it they assert the NOT_RUN diagnosis (offline check, not live evidence)"
    fi
    if assert_selected "$gate" cargo test --locked$release_flag --features "$features" --test "$target" -- "$@"; then
        run_test_step "$gate" "$perfil" cargo test --locked$release_flag --features "$features" --test "$target" -- "$@" || true
    fi
}

# run_mandatory_group <gate> <features> <profile> <kind:target...> -- <filter...>
# SAI-222: ONE selection list and ONE grouped cargo run for several
# targets sharing gate/features/profile (libtest ORs the filters per
# binary, so each binary runs only its own named cases). One
# EVIDENCE-KIND line per kind:target spec prints before the run, so
# offline and live-labelled cases keep their own evidence labels
# while sharing the invocation. Guards are the same fail-closed pair
# as run_mandatory_target (named-filter selection list first; the
# caller validates per-target executed minimums afterwards).
run_mandatory_group() {
    local gate=$1 features=$2 perfil=$3
    shift 3
    local -a specs=() test_args=()
    while [ "$1" != "--" ]; do
        specs+=("$1")
        shift
    done
    shift
    local release_flag=""
    if [ "$perfil" = release ]; then
        release_flag=" --release"
    fi
    local spec kind target has_live=false targets_csv=""
    for spec in "${specs[@]}"; do
        kind=${spec%%:*}
        target=${spec#*:}
        # One --test per target even when several kinds name it
        # (offline+live specs for the same target below).
        case " ${test_args[*]} " in
            *" --test $target "*) ;;
            *)
                test_args+=(--test "$target")
                if [ -z "$targets_csv" ]; then targets_csv=$target; else targets_csv="$targets_csv,$target"; fi
                ;;
        esac
        echo "EVIDENCE-KIND gate=$gate target=$target kind=$kind features=$features profile=$perfil"
        if [ "$kind" = live ]; then
            has_live=true
        fi
    done
    if [ "$has_live" = true ]; then
        echo "EVIDENCE-NOTE gate=$gate targets=$targets_csv note=live-cases-exercise-the-real-service-only-with-endpoint-env-set; without it they assert the NOT_RUN diagnosis (offline check, not live evidence)"
    fi
    if assert_selected "$gate" cargo test --locked$release_flag --features "$features" "${test_args[@]}" -- "$@"; then
        run_test_step "$gate" "$perfil" cargo test --locked$release_flag --features "$features" "${test_args[@]}" -- "$@" || true
    fi
}

# lane mcp (SAI-118; inventories completed in SAI-204): the direct
# MCP contract — src/mcp.rs unit tests (mcp::), the stdio clients in
# tests/mcp_stdio.rs (one grouped run, SAI-204; grouped further with
# lib/sai064/sai144 in SAI-222), the feature-bound
# integration inventories that no lane enabled before (sai174 oracle
# over mcp+opensandbox, the sai180 overlay journey incl. its MCP
# stdio case, sai157/sai158 opensandbox offline + endpoint-gated
# live cases, and the single mcp cases inside sai064/sai144).
# Capability needs = the locked mcp tree resolvable offline (neither
# mcp nor opensandbox adds a dependency; serde_json probes tree
# resolution). Missing capability = NOT_RUN exit 3. Always executes:
# the integration targets are not in REUSE_LIB_PATHS, so no reuse key
# could cover them soundly. Every target is selection-guarded by
# name and execution-validated with its required minimum.
lane_mcp() {
    local gate=lane-mcp
    local frio t0 t1 resultado
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
    echo "CAPABILITY gate=$gate needs=locked 'mcp' deps offline (package serde_json)"
    if ! lane_dep_available "$gate" mcp serde_json; then
        echo "NOT_RUN $gate: mcp capability unavailable (feature=mcp package=serde_json)"
        t1=$(ahora_ns)
        gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" NOT_RUN
        return 3
    fi
    # SAI-222: three grouped runs instead of the former eleven
    # list+run pairs (measurements and rejected alternatives in
    # docs/gates.md, SAI-222 section). Group A (mcp, debug): lib
    # mcp:: + mcp_stdio + sai064 + sai144 in ONE invocation; libtest
    # ORs the filters per binary, so each binary still runs only its
    # own named cases and the per-target minimums below are unchanged.
    # sai174 stays separate: release profile, unlike every other
    # group here. Group B (mcp,opensandbox, debug): sai180 + sai157 +
    # sai158_offline + sai158_codemode, offline and live-labelled
    # inventories sharing one invocation under their own
    # EVIDENCE-KIND lines. sai157/sai158 moved from opensandbox-only
    # to mcp,opensandbox: sai158 gates on opensandbox alone and
    # sai157 on no feature, neither file holds a cfg(mcp) case, so
    # their selected inventories are unchanged — and the lane no
    # longer pays a third debug lib build for the opensandbox-only
    # feature set (the test profile already unifies opensandbox via
    # the dev-dependency, so group B reuses the group-A lib).
    echo "EVIDENCE-KIND gate=$gate target=mcp_stdio kind=stdio features=mcp profile=debug"
    echo "EVIDENCE-KIND gate=$gate target=sai064_surfaces kind=stdio features=mcp profile=debug"
    echo "EVIDENCE-KIND gate=$gate target=sai144_discovery kind=stdio features=mcp profile=debug"
    if assert_selected "$gate" cargo test --locked --features mcp --lib --test mcp_stdio --test sai064_surfaces --test sai144_discovery -- 'mcp::' "${MCP_STDIO_FILTERS[@]}" 'mcp_cinematic_tools_agree_with_cli_and_mutate_nothing' 'stdio_topic_describe_signatures_and_revision_rules'; then
        run_test_step "$gate" debug cargo test --locked --features mcp --lib --test mcp_stdio --test sai064_surfaces --test sai144_discovery -- 'mcp::' "${MCP_STDIO_FILTERS[@]}" 'mcp_cinematic_tools_agree_with_cli_and_mutate_nothing' 'stdio_topic_describe_signatures_and_revision_rules' || true
    fi
    run_mandatory_target "$gate" mcp,opensandbox sai174_oracle offline release "${SAI174_FILTERS[@]}"
    run_mandatory_group "$gate" mcp,opensandbox debug \
        offline:sai180_overlay_journey live:sai180_overlay_journey \
        offline:sai157_opensandbox live:sai157_opensandbox \
        offline:sai158_offline live:sai158_codemode \
        -- "${SAI180_OFFLINE_FILTERS[@]}" "${SAI180_LIVE_FILTERS[@]}" \
        "${SAI157_OFFLINE_FILTERS[@]}" "${SAI157_LIVE_FILTERS[@]}" \
        "${SAI158_OFFLINE_FILTERS[@]}" "${SAI158_LIVE_FILTERS[@]}"
    # SAI-127 + SAI-204: every target is mandatory and checked
    # independently with its required minimum, so passing mcp:: lib
    # tests can no longer mask a zero-execution, absent or partial
    # integration summary. Runs even when a step already failed, so
    # every missing guarantee is reported by name.
    assert_targets_executed "$gate" lib \
        mcp_stdio=${#MCP_STDIO_FILTERS[@]} \
        sai174_oracle=${#SAI174_FILTERS[@]} \
        sai180_overlay_journey=$((${#SAI180_OFFLINE_FILTERS[@]} + ${#SAI180_LIVE_FILTERS[@]})) \
        sai157_opensandbox=$((${#SAI157_OFFLINE_FILTERS[@]} + ${#SAI157_LIVE_FILTERS[@]})) \
        sai158_offline=${#SAI158_OFFLINE_FILTERS[@]} \
        sai158_codemode=${#SAI158_LIVE_FILTERS[@]} \
        sai064_surfaces=1 sai144_discovery=1 || true
    t1=$(ahora_ns)
    resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

# lane sdk (SAI-147): TypeScript SDK contracts — schema->types
# regeneration check, compile fixtures (positive + negative
# brands), contract check with intentional-change self-test, and
# the node:test suite (injected transport, real binary, clean
# consumer). Always executes (no reuse, like lane mcp).
# Capability needs: node + npm + cargo (binary build) and a
# resolvable tsc (SAIAKERA_TSC, PATH, or an asdf nodejs install;
# the host shim needs a pinned version). The SDK has zero npm
# dependencies, so nothing is fetched. Missing capability =
# NOT_RUN exit 3, never PASS. Impact routing (SAI-175):
# sdk-contract -> lane sdk; the certification/unknown full sets
# and the mcp/render-resolution/native-schema classes include it
# where the published contract can change (see impact_lanes_for);
# it never collapses into g2 and its node suite must execute a
# non-zero number of tests (SDK-EXECUTED-RESULT guard below).
lane_sdk() {
    local gate=lane-sdk
    local frio t0 t1 resultado
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    echo "CAPABILITY gate=$gate needs=node,npm,cargo binary build,tsc (offline; SDK has zero deps)"
    local tsc_bin=""
    if [ -n "${SAIAKERA_TSC:-}" ] && [ -x "$SAIAKERA_TSC" ]; then
        tsc_bin=$SAIAKERA_TSC
    elif command -v tsc >/dev/null 2>&1 && tsc --version >/dev/null 2>&1; then
        tsc_bin=$(command -v tsc)
    else
        local cand
        for cand in "$HOME"/.asdf/installs/nodejs/*/bin/tsc; do
            if [ -x "$cand" ] && "$cand" --version >/dev/null 2>&1; then
                tsc_bin=$cand
                break
            fi
        done
    fi
    if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1 || [ -z "$tsc_bin" ]; then
        echo "NOT_RUN $gate: node/npm/tsc unavailable (node=$(command -v node || echo missing) npm=$(command -v npm || echo missing) tsc=${tsc_bin:-missing}; set SAIKERA_TSC)"
        t1=$(ahora_ns)
        gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" NOT_RUN
        return 3
    fi
    echo "CAPABILITY gate=$gate result=AVAILABLE node=$(node --version) tsc=$("$tsc_bin" --version)"
    run_step "$gate" release cargo build --release --locked || true
    local bin=""
    if [ "$gate_fallo" -eq 0 ]; then
        bin=$(python3 -c 'import json,os,subprocess; m=json.loads(subprocess.run(["cargo","metadata","--format-version","1","--no-deps"],capture_output=True,text=True,check=True).stdout); print(os.path.join(m["target_directory"],"release","saiakera"))' 2>/dev/null || true)
        if [ -z "$bin" ] || [ ! -x "$bin" ]; then
            echo "FALLO $gate: release binary not found at '${bin:-unknown}' after a passing build"
            gate_fallo=1
        fi
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        pushd sdk/typescript >/dev/null
        run_step "$gate" - "$tsc_bin" -p tsconfig.json || true
        if [ "$gate_fallo" -eq 0 ]; then
            run_step "$gate" - "$tsc_bin" -p tsconfig.check.json || true
        fi
        popd >/dev/null
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        run_step "$gate" - node sdk/typescript/scripts/check-contracts.mjs --binary "$bin" --self-test || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        export SAIKERA_BIN="$bin"
        export SAIKERA_TSC="$tsc_bin"
        run_test_step "$gate" - node --test sdk/typescript/test/sdk.test.mjs || true
    fi
    # SAI-175 empty-selection guard (the node analogue of the cargo
    # SELECTED/executed guards): node --test exits 0 over an empty
    # suite — and counts the bare test FILE as one passing "test",
    # so the summary alone cannot prove execution. The guard
    # therefore also requires named per-test pass lines (spec
    # "✔ <name>" or TAP "ok N - <name>") beyond the file-level
    # entry; a zero-test or summary-less run FAILs instead of
    # passing vacuously. Accepts both summary spellings
    # ("ℹ tests N" on current node, "# tests N" TAP on older).
    if [ "$gate_fallo" -eq 0 ]; then
        local sdk_log=""
        sdk_log=$(tail -n 1 "$TMP/test-$gate-$$.logs" 2>/dev/null || true)
        if [ -z "$sdk_log" ] || [ ! -s "$sdk_log" ] || \
            ! python3 - "$gate" "$sdk_log" <<'PYEOF'
import re, sys

gate, ruta = sys.argv[1], sys.argv[2]
counts = {}
named_pass = 0
for linea in open(ruta, errors="replace"):
    text = linea.strip()
    m = re.match(r"(?:ℹ|#) (tests|pass|fail) (\d+)$", text)
    if m:
        counts[m.group(1)] = int(m.group(2))
        continue
    # Per-test pass lines, excluding the file-level entry whose
    # "name" is the test file path itself (empty-suite point,
    # printed as "✔ <path> (<ms>)").
    if re.match(r"✔ \S*sdk\.test\.mjs\b", text) or re.match(r"ok \d+ - \S*sdk\.test\.mjs\b", text):
        continue
    if text.startswith("✔ ") or re.match(r"ok \d+ - ", text):
        named_pass += 1
tests = counts.get("tests", 0)
passed = counts.get("pass", 0)
failed = counts.get("fail", 0)
if "tests" not in counts:
    print(f"SDK-EXECUTED-RESULT gate={gate} tests=0 pass=0 fail=0 named_pass=0 evidence=absent")
    sys.exit(1)
print(f"SDK-EXECUTED-RESULT gate={gate} tests={tests} pass={passed} fail={failed} named_pass={named_pass} evidence=present")
sys.exit(0 if tests > 0 and passed > 0 and named_pass > 0 else 1)
PYEOF
        then
            echo "FALLO $gate: node suite executed zero tests or left no summary (see SDK-EXECUTED-RESULT above)" >&2
            gate_fallo=1
        fi
    fi
    t1=$(ahora_ns)
    resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

# lane direct (SAI-118): release --lib run of DIRECT_FILTERS, the
# direct unit contracts for lab/modules/camera.json/embedded manual
# that the debug pure subset never selected (0 of their tests) and
# that only the full g2 suite executed — so routed subsets skipping
# g2 missed them entirely. Release profile by measurement (see
# DIRECT_FILTERS). Capability needs = locked default tree resolvable
# offline; missing = NOT_RUN exit 3. Reuse mirrors lane media
# (exact key over REUSE_LIB_PATHS, release profile).
lane_direct() {
    local gate=lane-direct
    local frio t0 t1 resultado
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    echo "CAPABILITY gate=$gate needs=locked default deps offline (package serde_json)"
    if ! cargo tree --locked --offline --prefix none 2>/dev/null | grep -q '^serde_json v'; then
        echo "NOT_RUN $gate: locked default tree unavailable offline (package=serde_json)"
        t1=$(ahora_ns)
        gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" NOT_RUN
        return 3
    fi
    echo "CAPABILITY gate=$gate feature=default package=serde_json result=AVAILABLE"
    if reuse_compute "$gate" release "cargo test --release --locked --lib -- ${DIRECT_FILTERS[*]}" "${REUSE_LIB_PATHS[@]}"; then
        if reuse_hit "$gate"; then
            echo "REUSE-RESULT gate=$gate state=hit key=$REUSE_KEY (prior PASS reused; tests not executed)"
            t1=$(ahora_ns)
            gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" PASS
            return 0
        fi
        echo "REUSE-RESULT gate=$gate state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    if assert_selected "$gate" cargo test --release --locked --lib -- "${DIRECT_FILTERS[@]}"; then
        run_test_step "$gate" release cargo test --release --locked --lib -- "${DIRECT_FILTERS[@]}" || true
    fi
    # SAI-127: an ignored-only direct run FAILs here and never stores.
    if [ "$gate_fallo" -eq 0 ]; then
        assert_targets_executed "$gate" lib || true
    fi
    t1=$(ahora_ns)
    resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    if [ "$resultado" = PASS ]; then
        reuse_store "$gate"
    else
        reuse_forget "$gate"
    fi
    return "$gate_fallo"
}

# gpu_device_available: hardware Vulkan device probe (SAI-099; enriched
# in SAI-105). PASS requires a /dev/dri render node AND vulkaninfo
# reporting a discrete, integrated or virtual GPU; a CPU/software device
# (llvmpipe) does not count, and a missing vulkaninfo means the device
# cannot be proven, so the probe reports NOT_RUN rather than guessing.
# Prints one GPU-PROBE line with device name, driver, API version and
# device type. Returns 0 available, 1 not provable. This probe proves
# capability only: it executes no render and runs no media check.
gpu_device_available() {
    local probe fields dev_name dev_driver dev_api dev_type
    if ! compgen -G "/dev/dri/render*" >/dev/null 2>&1; then
        echo "GPU-PROBE result=NOT_RUN reason=no /dev/dri/render* node"
        return 1
    fi
    if ! command -v vulkaninfo >/dev/null 2>&1; then
        echo "GPU-PROBE result=NOT_RUN reason=vulkaninfo not on PATH (cannot prove a hardware Vulkan device)"
        return 1
    fi
    probe=$(vulkaninfo --summary 2>/dev/null) || probe=""
    # Parse per-GPU blocks (GPU0:, GPU1:, ...): apiVersion/driverVersion
    # precede deviceType while deviceName/driverInfo follow it, so fields
    # are collected per block and the first hardware-GPU block wins.
    fields=$(printf '%s\n' "$probe" | awk '
        /^GPU[0-9]+:/ { blk++ }
        $1 == "deviceType" { typ[blk] = $3 }
        $1 == "deviceName" { name[blk] = substr($0, index($0, "=") + 2) }
        $1 == "driverInfo" { drv[blk] = substr($0, index($0, "=") + 2) }
        $1 == "driverVersion" && drv[blk] == "" { drv[blk] = $3 }
        $1 == "apiVersion" { api[blk] = $3 }
        END {
            for (i = 0; i <= blk; i++) {
                if (typ[i] ~ /PHYSICAL_DEVICE_TYPE_(DISCRETE|INTEGRATED|VIRTUAL)_GPU/) {
                    printf "%s\t%s\t%s\t%s\n", name[i], drv[i], api[i], typ[i]
                    exit
                }
            }
        }')
    dev_name=${fields%%$'\t'*}
    if [ -n "$dev_name" ] && [ "$dev_name" != "$fields" ]; then
        dev_driver=$(printf '%s\n' "$fields" | cut -f2)
        dev_api=$(printf '%s\n' "$fields" | cut -f3)
        dev_type=$(printf '%s\n' "$fields" | cut -f4)
        echo "GPU-PROBE result=AVAILABLE device=\"$dev_name\" driver=\"$dev_driver\" api=\"$dev_api\" type=$dev_type"
        return 0
    fi
    echo "GPU-PROBE result=NOT_RUN reason=vulkaninfo reports no discrete/integrated/virtual GPU (CPU/software devices do not count)"
    return 1
}

# lane media (SAI-105): guarantee "media" — encode + AV artifacts.
# Capability needs: ffmpeg + ffprobe on PATH (the shared g3 body
# checks first). PASS claims only that the media artifacts were
# produced and verified; it says nothing about any GPU device or
# render. Missing ffmpeg/ffprobe = NOT_RUN exit 3.
lane_media() {
    local frio t0 t1 rc resultado
    frio=$(es_frio release)
    t0=$(ahora_ns)
    echo "CAPABILITY gate=lane-media needs=ffmpeg,ffprobe guarantee=media"
    # SAI-106 reuse: only attempted when ffmpeg/ffprobe are present
    # (their version lines join the key), so a missing capability still
    # reaches run_media_checks and reports NOT_RUN. The key covers the
    # binary inputs (REUSE_LIB_PATHS: the release binary embeds
    # docs/examples and reads examples/*.json) plus the encoder tools.
    REUSE_EXTRA=""
    if command -v ffmpeg >/dev/null 2>&1 && command -v ffprobe >/dev/null 2>&1; then
        REUSE_EXTRA="ffmpeg=$(ffmpeg -version 2>/dev/null | head -n 1);ffprobe=$(ffprobe -version 2>/dev/null | head -n 1)"
    fi
    if reuse_compute lane-media release "cargo build --release --locked; saiakera film examples/two-views.json; saiakera guide examples/two-views.json --sonido; saiakera sonido examples/two-views.json" "${REUSE_LIB_PATHS[@]}"; then
        if reuse_hit lane-media; then
            echo "REUSE-RESULT gate=lane-media state=hit key=$REUSE_KEY (prior PASS reused; media checks not executed)"
            REUSE_EXTRA=""
            t1=$(ahora_ns)
            guarantee_result media PASS
            gate_result lane-media "$frio" "$(segundos "$t0" "$t1")" PASS media
            return 0
        fi
        echo "REUSE-RESULT gate=lane-media state=miss key=$REUSE_KEY (no stored PASS for this key; executing)"
    fi
    REUSE_EXTRA=""
    run_media_checks lane-media
    rc=$?
    t1=$(ahora_ns)
    resultado=PASS
    [ "$rc" -eq 1 ] && resultado=FAIL
    [ "$rc" -eq 3 ] && resultado=NOT_RUN
    guarantee_result media "$resultado"
    gate_result lane-media "$frio" "$(segundos "$t0" "$t1")" "$resultado" media
    if [ "$resultado" = PASS ]; then
        reuse_store lane-media
    else
        reuse_forget lane-media
    fi
    return "$rc"
}

# lane gpu-capability (SAI-105): guarantee "gpu-capability" —
# device/driver/Vulkan probe only (gpu_device_available above).
# No render is executed and no media artifact is produced, so PASS
# claims only that a hardware Vulkan device was probed present on
# this host at this revision. Unprovable device = NOT_RUN exit 3.
# SAI-106: gpu-capability never reuses. The probe IS the lane
# (~1 s); a stored PASS would claim a device present without probing.
lane_gpu_capability() {
    local frio=false t0 t1 rc resultado revision
    t0=$(ahora_ns)
    revision=$(git rev-parse HEAD 2>/dev/null || echo unknown)
    echo "CAPABILITY gate=lane-gpu-capability needs=vulkan-hardware-device guarantee=gpu-capability revision=$revision"
    gpu_device_available
    rc=$?
    echo "GPU-EVIDENCE revision=$revision"
    t1=$(ahora_ns)
    resultado=PASS
    if [ "$rc" -ne 0 ]; then
        resultado=NOT_RUN
    fi
    guarantee_result gpu-capability "$resultado"
    gate_result lane-gpu-capability "$frio" "$(segundos "$t0" "$t1")" "$resultado" gpu-capability
    if [ "$resultado" = NOT_RUN ]; then
        return 3
    fi
    return 0
}

# spike_run <label> <logfile> <cmd...>: runs one spike mode, captures
# stdout to <logfile> (stderr beside it), times it and prints a
# STEP-RESULT. Sets SPIKE_RC for the caller; a device_absent exit 2
# reads NOT_RUN at step level (capability), any other nonzero FAIL.
# The lane verdict is decided by the caller, never by this helper.
spike_run() {
    local label=$1 log=$2
    shift 2
    local t0 t1 resultado
    t0=$(ahora_ns)
    echo "== [lane-gpu-render-parity] $*"
    "$@" >"$log" 2>"$TMP/parity-$label.err"
    SPIKE_RC=$?
    t1=$(ahora_ns)
    resultado=PASS
    if [ "$SPIKE_RC" -eq 2 ] && grep -q '"kind":"device_absent"' "$log" 2>/dev/null; then
        resultado=NOT_RUN
    elif [ "$SPIKE_RC" -ne 0 ]; then
        resultado=FAIL
    fi
    echo "STEP-RESULT gate=lane-gpu-render-parity cold=false duration_s=$(segundos "$t0" "$t1") result=$resultado cmd=$label"
}

# parity_verdict <gpu-log> <cpu-log> <revision> <forced_ok>:
# parses the captured JSONL evidence with python3 and prints one
# PARITY-RESULT line with the agreement metrics plus device, driver
# and revision from the GPU run's startup row. Returns 0 only when
# the evidence is bound to the actual renderer and is internally
# consistent (SAI-119): the GPU startup adapter names a hardware
# Vulkan device (Discrete/Integrated/Virtual GPU, never Cpu or
# Other) with a non-empty name and driver, every GPU row is from
# the `resolved` run and the CPU summary from `resolved-cpu`, no
# required row is duplicated, every required count is a present
# JSON integer (null, string, float, bool and negative counts are
# invalid evidence, not numbers), totals equal their parts and
# are non-zero, every ratio is a finite number in 0..=1 matching
# its counts within the spike's {:.6} print rounding (1e-6), and
# skin counts are non-empty with delta == gpu - cpu, the mask
# agree+disagree total equals the ID frame total, hero/pier
# deltas equal their count differences and are exact, a present
# skin union satisfies max(cpu,gpu) <= union <= min(frame,
# cpu+gpu) with mismatch == 2*union-cpu-gpu (the produced
# intersection/disagreement identity), present skin whole-buffer
# counts sum to the frame with zero disagreement and zero GPU
# unknowns, and a present skin_gate row is resolved-mode with
# gate_ok true (a present rgb row is likewise resolved-mode).
# On top of that consistency, every CPU/GPU agreement metric must be exact
# on this fixture (ID disagree 0, unknowns 0, mask disagree 0,
# skin delta and union mismatch 0), both summaries must pass and
# the forced-no-device probe must have held. Any missing,
# mistyped or contradictory evidence is FAIL here; the caller
# classifies a device_absent GPU run as NOT_RUN before this
# parser is reached, so an unavailable GPU stays NOT_RUN and is
# never confused with an invalid measurement.
parity_verdict() {
    local gpu_log=$1 cpu_log=$2 revision=$3 forced_ok=$4
    python3 - "$gpu_log" "$cpu_log" "$revision" "$forced_ok" <<'PYEOF'
import json, math, sys

gpu_path, cpu_path, revision, forced_ok = sys.argv[1:5]
problems = []
REQUIRED_ROWS = {"startup", "cpu_gpu_id_parity", "actor_mask_agreement",
                 "skin_cpu_gpu_parity", "summary"}
# Producer rows checked when present, never required: the
# probe-minimal valid shape carries neither (SAI-133).
OPTIONAL_ROWS = {"skin_gate", "rgb"}
# The spike prints ratios with {:.6}; printed rounding is at most
# half a unit in the last place, so 1e-6 accepts every genuine
# producer row and rejects any arithmetically contradictory one.
RATIO_TOL = 1e-6
HARDWARE_DEVICE_TYPES = {"DiscreteGpu", "IntegratedGpu", "VirtualGpu"}

def load(path):
    rows = {}
    for line in open(path, errors="replace"):
        line = line.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
        except ValueError:
            continue
        if isinstance(obj, dict) and "row" in obj:
            name = obj["row"]
            if (name in REQUIRED_ROWS or name in OPTIONAL_ROWS) and name in rows:
                problems.append("duplicate_row:" + str(name))
            rows[name] = obj
    return rows

gpu = load(gpu_path)
cpu = load(cpu_path)
def need(rows, name, label):
    if name not in rows:
        problems.append("missing_row:" + label)
        return {}
    return rows[name]

startup = need(gpu, "startup", "gpu.startup")
adapter = startup.get("adapter", {}) if isinstance(startup, dict) else {}
if not isinstance(adapter, dict):
    problems.append("missing_adapter:gpu.adapter")
    adapter = {}
idp = need(gpu, "cpu_gpu_id_parity", "gpu.cpu_gpu_id_parity")
mask = need(gpu, "actor_mask_agreement", "gpu.actor_mask_agreement")
skin = need(gpu, "skin_cpu_gpu_parity", "gpu.skin_cpu_gpu_parity")
gsum = need(gpu, "summary", "gpu.summary")
csum = need(cpu, "summary", "cpu.summary")

# Bind the evidence to the actual renderer run (SAI-119): the
# adapter must identify a hardware Vulkan device, and every row
# must come from its own run mode. Host capability proven by the
# lane probe alone does not attribute this render.
adapter_name = adapter.get("name")
if not isinstance(adapter_name, str) or not adapter_name.strip():
    problems.append("missing_adapter_name:gpu.adapter.name")
adapter_driver = adapter.get("driver_info") or adapter.get("driver")
if not isinstance(adapter_driver, str) or not adapter_driver.strip():
    problems.append("missing_adapter_driver:gpu.adapter.driver")
if adapter.get("backend") != "Vulkan":
    problems.append("adapter_backend_not_vulkan:gpu.adapter.backend")
if adapter.get("device_type") not in HARDWARE_DEVICE_TYPES:
    problems.append("adapter_device_type_not_hardware:gpu.adapter.device_type")

def run_mode(row, expected, label):
    if not isinstance(row, dict) or row.get("mode") != expected:
        problems.append("run_mode_mismatch:" + label)

run_mode(startup, "resolved", "gpu.startup")
run_mode(idp, "resolved", "gpu.cpu_gpu_id_parity")
run_mode(mask, "resolved", "gpu.actor_mask_agreement")
run_mode(skin, "resolved", "gpu.skin_cpu_gpu_parity")
run_mode(gsum, "resolved", "gpu.summary")
run_mode(csum, "resolved-cpu", "cpu.summary")

# Skin gate and rgb rows, validated when present (SAI-133):
# the producer emits both in resolved mode and folds gate_ok
# into its summary pass, so a false or mistyped gate can never
# hide behind a pass summary. Absence stays tolerated (the
# probe-minimal shape), presence is binding.
skin_gate = gpu.get("skin_gate")
if isinstance(skin_gate, dict):
    run_mode(skin_gate, "resolved", "gpu.skin_gate")
    if skin_gate.get("gate_ok") is not True:
        problems.append("skin_gate_not_ok:skin_gate.gate_ok")
rgb = gpu.get("rgb")
if isinstance(rgb, dict):
    run_mode(rgb, "resolved", "gpu.rgb")

def count_field(obj, key, label, minimum=0):
    if not isinstance(obj, dict) or key not in obj:
        problems.append("missing_field:" + label)
        return None
    val = obj[key]
    if type(val) is not int or (minimum is not None and val < minimum):
        problems.append("invalid_count:" + label)
        return None
    return val

def ratio_field(obj, key, label):
    if not isinstance(obj, dict) or key not in obj:
        problems.append("missing_field:" + label)
        return None
    val = obj[key]
    if type(val) not in (int, float):
        problems.append("invalid_ratio:" + label)
        return None
    val = float(val)
    if not math.isfinite(val):
        problems.append("nonfinite_ratio:" + label)
        return None
    if not 0.0 <= val <= 1.0:
        problems.append("invalid_ratio:" + label)
        return None
    return val

def actor_mask_parts(obj, actor):
    # Hero/pier comparable masks, validated when present
    # (SAI-133): counts are typed integers, each delta is the
    # gpu-cpu difference, and every delta is exact on this
    # fixture like the other agreement metrics.
    if not isinstance(obj, dict) or actor not in obj:
        return
    sub = obj[actor]
    if not isinstance(sub, dict):
        problems.append("invalid_actor_mask:mask." + actor)
        return
    for kind in ("isolated", "visible"):
        cpu_v = count_field(sub, f"cpu_{kind}_px", f"mask.{actor}.cpu_{kind}_px")
        gpu_v = count_field(sub, f"gpu_{kind}_px", f"mask.{actor}.gpu_{kind}_px")
        delta_v = count_field(sub, f"delta_{kind}_px",
                              f"mask.{actor}.delta_{kind}_px", minimum=None)
        if None not in (cpu_v, gpu_v, delta_v):
            if delta_v != gpu_v - cpu_v:
                problems.append(
                    f"{actor}_{kind}_delta_inconsistent:mask.{actor}.delta_{kind}_px")
            elif delta_v != 0:
                problems.append(f"{actor}_{kind}_delta_nonzero")

id_agree = count_field(idp, "agree_px", "id.agree_px")
id_dis = count_field(idp, "disagree_px", "id.disagree_px")
id_total = count_field(idp, "total_px", "id.total_px")
id_ratio = ratio_field(idp, "agreement_ratio", "id.agreement_ratio")
id_uc = count_field(idp, "cpu_unknown_px", "id.cpu_unknown_px")
id_ug = count_field(idp, "gpu_unknown_px", "id.gpu_unknown_px")
mask_dis = count_field(mask, "disagree_px", "mask.disagree_px")
# Producer-emitted mask counters, validated when present (the
# audit probe's minimal valid log carries neither).
mask_agree = None
mask_ratio = None
if isinstance(mask, dict) and ("cpu_agree_px" in mask or "agreement_ratio" in mask):
    mask_agree = count_field(mask, "cpu_agree_px", "mask.cpu_agree_px")
    mask_ratio = ratio_field(mask, "agreement_ratio", "mask.agreement_ratio")
actor_mask_parts(mask, "hero")
actor_mask_parts(mask, "pier")
skin_cpu = count_field(skin, "cpu_skin_px", "skin.cpu_skin_px")
skin_gpu = count_field(skin, "gpu_skin_px", "skin.gpu_skin_px")
skin_delta = count_field(skin, "delta_px", "skin.delta_px", minimum=None)
skin_union = count_field(skin, "union_mismatch_px", "skin.union_mismatch_px")
skin_ratio = ratio_field(skin, "union_mismatch_ratio", "skin.union_mismatch_ratio")
skin_union_px = None
if isinstance(skin, dict) and "union_px" in skin:
    skin_union_px = count_field(skin, "union_px", "skin.union_px")
# Producer skin counters validated when present (SAI-133):
# the probe-minimal shape carries none of them.
skin_gpu_unknown = None
skin_whole_agree = None
skin_whole_disagree = None
if isinstance(skin, dict):
    if "gpu_unknown_px" in skin:
        skin_gpu_unknown = count_field(skin, "gpu_unknown_px", "skin.gpu_unknown_px")
    if "whole_agree_px" in skin:
        skin_whole_agree = count_field(skin, "whole_agree_px", "skin.whole_agree_px")
    if "whole_disagree_px" in skin:
        skin_whole_disagree = count_field(
            skin, "whole_disagree_px", "skin.whole_disagree_px")

if gsum.get("status") != "pass":
    problems.append("gpu_summary_not_pass")
if csum.get("status") != "pass":
    problems.append("cpu_summary_not_pass")
if forced_ok != "true":
    problems.append("forced_no_device_probe_failed")
for label, val in [("id_disagree", id_dis), ("id_unknown_cpu", id_uc),
                   ("id_unknown_gpu", id_ug), ("mask_disagree", mask_dis),
                   ("skin_delta", skin_delta), ("skin_union_mismatch", skin_union)]:
    if val is not None and val != 0:
        problems.append(label + "_nonzero")
if None not in (skin_cpu, skin_gpu) and skin_cpu != skin_gpu:
    problems.append("skin_count_mismatch")

# Arithmetic consistency (SAI-119): totals must equal their
# parts and be non-zero, ratios must match their counts within
# the producer print rounding, and the skin delta must be the
# difference of the skin counts it claims to compare.
if id_total is not None:
    if id_total == 0:
        problems.append("invalid_total:id.total_px")
    elif None not in (id_agree, id_dis) and id_agree + id_dis != id_total:
        problems.append("invalid_total:id.total_px")
if None not in (id_agree, id_total, id_ratio) and id_total > 0:
    if abs(id_ratio - id_agree / id_total) > RATIO_TOL:
        problems.append("agreement_ratio_inconsistent:id.agreement_ratio")
if None not in (mask_agree, mask_dis):
    mask_total = mask_agree + mask_dis
    if mask_total == 0:
        problems.append("invalid_total:mask.total_px")
    elif mask_ratio is not None and abs(mask_ratio - mask_agree / mask_total) > RATIO_TOL:
        problems.append("agreement_ratio_inconsistent:mask.agreement_ratio")
# The collapsed actor buffers span the same frame as the ID
# buffers, so the mask total must equal the ID frame total
# whenever both were produced (SAI-133).
if id_total is not None and id_total > 0 and None not in (mask_agree, mask_dis):
    if mask_agree + mask_dis != id_total:
        problems.append("invalid_total:mask.total_px")
if None not in (skin_cpu, skin_gpu) and (skin_cpu == 0 or skin_gpu == 0):
    problems.append("skin_counts_empty:skin")
if None not in (skin_delta, skin_cpu, skin_gpu) and skin_delta != skin_gpu - skin_cpu:
    problems.append("skin_delta_inconsistent:skin.delta_px")
if skin_union_px is not None:
    if skin_union_px == 0:
        problems.append("invalid_total:skin.union_px")
    elif skin_union is not None and skin_union > skin_union_px:
        problems.append("invalid_total:skin.union_mismatch_px")
    elif None not in (skin_union, skin_ratio) and abs(
            skin_ratio - skin_union / skin_union_px) > RATIO_TOL:
        problems.append("agreement_ratio_inconsistent:skin.union_mismatch_ratio")
elif isinstance(skin, dict) and "union_px" not in skin:
    # No denominator evidence: a zero mismatch can only carry a
    # zero ratio (the probe-minimal log shape).
    if None not in (skin_union, skin_ratio) and skin_union == 0 and abs(skin_ratio) > RATIO_TOL:
        problems.append("agreement_ratio_inconsistent:skin.union_mismatch_ratio")

# Mask feasibility against the producer contract (SAI-133):
# with A=cpu_skin_px, B=gpu_skin_px, U=union_px and the
# produced intersection I=A+B-U, every union pixel outside
# the intersection disagrees on exactly one side, so the
# produced mismatch must equal (A-I)+(B-I) == 2U-A-B, and U
# must lie between the larger mask and the frame-capped sum.
# A one-pixel union of two 2032-pixel masks violates both.
if None not in (skin_cpu, skin_gpu, skin_union_px):
    union_hi = skin_cpu + skin_gpu
    if id_total is not None and id_total > 0:
        union_hi = min(id_total, union_hi)
    if not max(skin_cpu, skin_gpu) <= skin_union_px <= union_hi:
        problems.append("impossible_union:skin.union_px")
    if skin_union is not None and skin_union != 2 * skin_union_px - skin_cpu - skin_gpu:
        problems.append("union_mismatch_inconsistent:skin.union_mismatch_px")
if skin_gpu_unknown is not None and skin_gpu_unknown != 0:
    problems.append("skin_gpu_unknown_nonzero:skin.gpu_unknown_px")
if None not in (skin_whole_agree, skin_whole_disagree):
    if (id_total is not None and id_total > 0
            and skin_whole_agree + skin_whole_disagree != id_total):
        problems.append("invalid_total:skin.whole_total_px")
    if skin_union is not None and skin_whole_disagree < skin_union:
        problems.append("whole_disagree_inconsistent:skin.whole_disagree_px")
    if skin_whole_disagree != 0:
        problems.append("skin_whole_disagree_nonzero:skin.whole_disagree_px")

verdict = "PASS" if not problems else "FAIL"
dev = str(adapter.get("name", "unknown")).replace('"', "'").replace("\n", " ").replace("\r", " ")
drv = str(adapter.get("driver_info") or adapter.get("driver", "unknown")).replace('"', "'").replace("\n", " ").replace("\r", " ")
backend = str(adapter.get("backend", "unknown"))
dtype = str(adapter.get("device_type", "unknown"))
print(
    f"PARITY-RESULT guarantee=gpu-render-parity result={verdict} "
    f"id_agree={id_agree} id_disagree={id_dis} id_total={id_total} "
    f"id_ratio={id_ratio} id_unknown_cpu={id_uc} id_unknown_gpu={id_ug} "
    f"mask_disagree={mask_dis} skin_cpu={skin_cpu} skin_gpu={skin_gpu} "
    f"skin_delta={skin_delta} skin_union_mismatch={skin_union} "
    f"skin_ratio={skin_ratio} device=\"{dev}\" driver=\"{drv}\" "
    f"backend={backend} device_type={dtype} revision={revision} "
    f"problems={','.join(problems) if problems else 'none'}"
)
sys.exit(0 if verdict == "PASS" else 1)
PYEOF
}

# lane gpu-render-parity (SAI-105): guarantee "gpu-render-parity" —
# real Bevy execution, not a probe. Capability needs: a provable
# hardware Vulkan device (gpu_device_available), the cargo
# toolchain, and the spike's locked deps resolvable offline. Any
# missing capability is NOT_RUN (exit 3), never PASS and never
# FAIL-by-ambiguity: a device_absent exit 2 from the GPU run is
# NOT_RUN even if the probe passed moments earlier. PASS requires
# all of: the spike builds offline; `resolved` (real Bevy render
# on this device) exits 0; `resolved-cpu` exits 0; the
# forced-no-device probe (SAI091_FORCE_NO_DEVICE=1) still exits 2
# with a device_absent limitation row, so no CPU result is ever
# substituted for a GPU verdict; and every CPU/GPU agreement
# metric parsed from the runs is exact (see parity_verdict).
# Evidence is captured under $TMP and reported as PARITY-RESULT
# metrics; tracked files under spike/evidence/ are never rewritten
# here, and spike/ logic is executed as-is, never edited. This
# lane claims no media/encode guarantee (that is `media`).
# SAI-106: gpu-render-parity never reuses. Live-device execution is
# the guarantee; probe facts cannot exhaustively key live driver/
# kernel state, and the warm lane is already ~2 s (SAI-105).
lane_gpu_render_parity() {
    local frio=false t0 t1 ft0 ft1 revision spike_bin spike_manifest
    local rc_gpu rc_cpu rc_forced resultado forced_ok=false
    t0=$(ahora_ns)
    gate_fallo=0
    spike_manifest="spike/Cargo.toml"
    spike_bin="$CARGO_TARGET_DIR/release/sai024-bevy-spike"
    revision=$(git rev-parse HEAD 2>/dev/null || echo unknown)
    echo "CAPABILITY gate=lane-gpu-render-parity needs=vulkan-hardware-device,cargo,locked-spike-deps guarantee=gpu-render-parity revision=$revision"
    if ! gpu_device_available; then
        echo "NOT_RUN lane-gpu-render-parity: no provable hardware Vulkan device (see GPU-PROBE above)"
        t1=$(ahora_ns)
        guarantee_result gpu-render-parity NOT_RUN
        gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" NOT_RUN gpu-render-parity
        return 3
    fi
    if ! command -v cargo >/dev/null 2>&1 || [ ! -f "$spike_manifest" ]; then
        echo "NOT_RUN lane-gpu-render-parity: cargo toolchain or $spike_manifest missing"
        t1=$(ahora_ns)
        guarantee_result gpu-render-parity NOT_RUN
        gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" NOT_RUN gpu-render-parity
        return 3
    fi
    if ! cargo tree --locked --offline --manifest-path "$spike_manifest" --prefix none >/dev/null 2>&1; then
        echo "NOT_RUN lane-gpu-render-parity: locked spike deps unavailable offline"
        t1=$(ahora_ns)
        guarantee_result gpu-render-parity NOT_RUN
        gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" NOT_RUN gpu-render-parity
        return 3
    fi
    if [ -x "$spike_bin" ]; then
        echo "SPIKE-BUILD cold=false binary=$spike_bin"
    else
        echo "SPIKE-BUILD cold=true binary=$spike_bin"
    fi
    run_step lane-gpu-render-parity - cargo build --release --offline --manifest-path "$spike_manifest" || true
    if [ "$gate_fallo" -ne 0 ] || [ ! -x "$spike_bin" ]; then
        echo "FALLO lane-gpu-render-parity: spike build failed (see STEP-RESULT above)" >&2
        t1=$(ahora_ns)
        guarantee_result gpu-render-parity FAIL
        gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" FAIL gpu-render-parity
        return 1
    fi
    gate_fallo=0
    spike_run resolved "$TMP/parity-gpu.jsonl" "$spike_bin" resolved
    rc_gpu=$SPIKE_RC
    spike_run resolved-cpu "$TMP/parity-cpu.jsonl" "$spike_bin" resolved-cpu
    rc_cpu=$SPIKE_RC
    # Forced-no-device honesty probe: exits before device creation
    # with a device_absent limitation row; anything else (exit 0, a
    # substituted image, a missing row) breaks the contract.
    ft0=$(ahora_ns)
    echo "== [lane-gpu-render-parity] SAI091_FORCE_NO_DEVICE=1 $spike_bin resolved"
    SAI091_FORCE_NO_DEVICE=1 "$spike_bin" resolved >"$TMP/parity-forced.jsonl" 2>"$TMP/parity-forced.err"
    rc_forced=$?
    ft1=$(ahora_ns)
    if [ "$rc_forced" -eq 2 ] && grep -q '"kind":"device_absent"' "$TMP/parity-forced.jsonl" 2>/dev/null; then
        forced_ok=true
    fi
    echo "PARITY-LIMITATION forced_no_device_rc=$rc_forced kind=device_absent confirmed=$forced_ok duration_s=$(segundos "$ft0" "$ft1")"
    # A device_absent GPU run is a missing capability (NOT_RUN),
    # decided before metric parsing, even if the probe passed.
    if [ "$rc_gpu" -eq 2 ] && grep -q '"kind":"device_absent"' "$TMP/parity-gpu.jsonl" 2>/dev/null; then
        echo "NOT_RUN lane-gpu-render-parity: GPU run reported device_absent (see STEP-RESULT above); capability lost between probe and render"
        t1=$(ahora_ns)
        guarantee_result gpu-render-parity NOT_RUN
        gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" NOT_RUN gpu-render-parity
        return 3
    fi
    resultado=PASS
    if ! parity_verdict "$TMP/parity-gpu.jsonl" "$TMP/parity-cpu.jsonl" "$revision" "$forced_ok"; then
        resultado=FAIL
    fi
    if [ "$rc_gpu" -ne 0 ] || [ "$rc_cpu" -ne 0 ]; then
        resultado=FAIL
        echo "FALLO lane-gpu-render-parity: gpu_rc=$rc_gpu cpu_rc=$rc_cpu (limitation rows, if any:)" >&2
        grep -h '"row":"limitation"' "$TMP/parity-gpu.jsonl" "$TMP/parity-cpu.jsonl" "$TMP/parity-forced.jsonl" 2>/dev/null >&2 || true
    fi
    t1=$(ahora_ns)
    guarantee_result gpu-render-parity "$resultado"
    gate_result lane-gpu-render-parity "$frio" "$(segundos "$t0" "$t1")" "$resultado" gpu-render-parity
    if [ "$resultado" = PASS ]; then
        return 0
    fi
    return 1
}

# lane gpu-media (SAI-105 compatibility alias for the SAI-099 name):
# the union of lane media and lane gpu-capability ONLY, each with
# its own GUARANTEE-RESULT line. Verdict precedence is unchanged
# from SAI-099: FAIL (a media check failed) dominates NOT_RUN (a
# capability is missing). The alias never executed the Bevy spike
# and still does not: render parity is certified only by
# lane gpu-render-parity, whose verdict this alias never implies.
# SAI-106: gpu-media alias never reuses. It is the union of the
# media body and the capability probe; reusing it would need both
# sub-keys and would still skip the probe that is its second half.
lane_gpu_media() {
    local frio t0 t1 rc_media rc_gpu rc_final resultado media_resultado gpu_resultado
    frio=$(es_frio release)
    t0=$(ahora_ns)
    echo "CAPABILITY gate=lane-gpu-media needs=ffmpeg,ffprobe,vulkan-hardware-device guarantee=media+gpu-capability (alias; parity is separate)"
    run_media_checks lane-gpu-media
    rc_media=$?
    gpu_device_available
    rc_gpu=$?
    t1=$(ahora_ns)
    media_resultado=PASS
    [ "$rc_media" -eq 1 ] && media_resultado=FAIL
    [ "$rc_media" -eq 3 ] && media_resultado=NOT_RUN
    gpu_resultado=PASS
    [ "$rc_gpu" -ne 0 ] && gpu_resultado=NOT_RUN
    guarantee_result media "$media_resultado"
    guarantee_result gpu-capability "$gpu_resultado"
    resultado=PASS
    rc_final=0
    if [ "$rc_media" -eq 1 ]; then
        resultado=FAIL
        rc_final=1
    elif [ "$rc_media" -eq 3 ] || [ "$rc_gpu" -ne 0 ]; then
        resultado=NOT_RUN
        rc_final=3
        echo "NOT_RUN lane-gpu-media: missing capability (media_rc=$rc_media gpu_rc=$rc_gpu); per-guarantee verdicts above stay separate, overall NOT_RUN never PASS; gpu-render-parity is not part of this alias"
    fi
    gate_result lane-gpu-media "$frio" "$(segundos "$t0" "$t1")" "$resultado" "media+gpu-capability"
    return "$rc_final"
}

lane() {
    local nombre=${1:-}
    case "$nombre" in
        default) lane_default ;;
        parry) lane_parry ;;
        rapier) lane_rapier ;;
        vector) lane_vector ;;
        media) lane_media ;;
        gpu-capability) lane_gpu_capability ;;
        gpu-render-parity) lane_gpu_render_parity ;;
        gpu-media) lane_gpu_media ;;
        combined-backend) lane_combined_backend ;;
        mcp) lane_mcp ;;
        sdk) lane_sdk ;;
        direct) lane_direct ;;
        *) uso >&2; return 2 ;;
    esac
}

uso() {
    echo "Uso: $0 g0 | g1 [FILTRO...] | g2 | g3 | all | lane <default|parry|rapier|vector|combined-backend|mcp|sdk|direct|media|gpu-capability|gpu-render-parity|gpu-media> | impact [--base REV] | impact-check <class> [--base REV] | routed [--base REV] | plan [--base REV] | plan-has <lane> [--base REV] | regressions [--serial|--jobs N]"
    echo "  g0  fmt --check + clippy -D warnings + suite debug (rápida)"
    echo "  g1  suite release filtrada (sin filtro: completa; empty selection FAILs, SAI-118)"
    echo "  g2  suite release completa + regresión Puerto/F72"
    echo "  g3  guide/sonido/film con verificación de artefactos (NOT_RUN sin ffmpeg)"
    echo "  all g0 + g2 + g3"
    echo "  lane default|parry|rapier|vector  SAI-099 feature lanes (exit 3 NOT_RUN when capability missing)"
    echo "  lane combined-backend|mcp|direct  SAI-118 direct-contract lanes (both physics features / mcp stdio / release lab+modules+diagnose+academy)"
    echo "  lane sdk  SAI-147 TypeScript SDK contracts (generated types + compile fixtures + contract check + node tests; NOT_RUN without node/npm/tsc)"
    echo "  lane media|gpu-capability|gpu-render-parity  SAI-105 GPU guarantees (separate GUARANTEE-RESULT verdicts)"
    echo "  lane gpu-media  SAI-105 alias: media + gpu-capability only (never Bevy parity)"
    echo "  impact|routed  SAI-106/111/118 impact class + routed lane selection (unknown = full coverage incl. g2)"
    echo "  plan|plan-has  SAI-141 one executed plan per change (default>g0 / direct>g2 equivalence collapse; plan-has exits 0 iff lane is in the executed plan)"
    echo "  regressions  SAI-141 fast parity+reuse+routing suites together (isolated processes, bounded parallel by default, --serial fallback; any child failure FAILs)"
    echo "  reuse  SAI-106 exact-key PASS reuse on g0/lane default|parry|rapier|media (SAIAKERA_GATE_REUSE=0 disables)"
}

main() {
    local comando=${1:-}
    case "$comando" in
        g0) shift; g0 "$@" ;;
        g1) shift; g1 "$@" ;;
        g2) shift; g2 "$@" ;;
        g3) shift; g3 "$@" ;;
        lane) shift; lane "$@" ;;
        impact) shift; cmd_impact "$@" ;;
        impact-check) shift; cmd_impact_check "$@" ;;
        routed) shift; cmd_routed "$@" ;;
        plan) shift; cmd_plan "$@" ;;
        plan-has) shift; cmd_plan_has "$@" ;;
        regressions) shift; cmd_regressions "$@" ;;
        all)
            local rc=0
            g0 || rc=1
            g2 || rc=1
            local rc3=0
            g3 || rc3=$?
            if [ "$rc3" -ne 0 ] && [ "$rc" -eq 0 ]; then rc=$rc3; fi
            return "$rc"
            ;;
        -h | --help | help) uso ;;
        *) uso >&2; return 2 ;;
    esac
}

main "$@"


