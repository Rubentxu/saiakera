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
#   ./scripts/gates.sh lane gpu-media  g3 media checks + Vulkan GPU device probe.
# Each lane declares its capability needs at its definition (lane_* below);
# a missing capability prints GATE-RESULT ... result=NOT_RUN and exits 3,
# never PASS. g0/lanes also fail (exit 1) when any filter selects zero
# tests (SELECTED lines; see assert_selected). No gate result is ever
# reused from a cache file: every invocation runs its commands (cargo's
# own fingerprint freshness may skip recompiling unchanged inputs; script
# verdicts are never read back).
#
# Cada paso y cada gate imprimen una línea STEP-RESULT / GATE-RESULT con
# cold=true|false (sin artefactos del perfil en $CARGO_TARGET_DIR antes de
# ejecutar = compilación fría de ese perfil; el perfil contrario no cuenta),
# duration_s medido con reloj (%s%N) y result=PASS|FAIL|NOT_RUN.
# Códigos de salida del script: 0 PASS, 1 FAIL, 3 NOT_RUN (sin ffmpeg en g3;
# SAI-099: also lane capabilities — feature deps, GPU device).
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
gate_result() { # gate resultado duracion
    echo "GATE-RESULT gate=$1 cold=$2 duration_s=$3 result=$4"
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
    local frio=false log="$TMP/test-$gate-$$.log"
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
G0_PURE_FILTERS=(scene:: film:: style:: sound:: render:: processing:: takes:: \
    motion::rig:: motion::ik:: motion::clip:: motion::contact:: \
    motion::bake:: motion::transition:: procedural:: geometry:: \
    modules::transforms::)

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

g0() {
    local frio t0 t1
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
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
    # procedural recipes, geometry budgets, modules::transforms affines).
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
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result g0 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

g1() {
    local frio t0 t1
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    run_test_step g1 release cargo test --release --locked -- "$@" || true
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

g2() {
    local frio t0 t1
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    run_test_step g2 release cargo test --release --locked || true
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
# film/guide/sound with artifact verification), shared by g3 and the
# gpu-media lane. Returns 0 PASS, 1 FAIL, 3 NOT_RUN (no ffmpeg/ffprobe).
run_media_checks() {
    local gate=$1
    gate_fallo=0
    if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
        echo "NOT_RUN $gate: falta ffmpeg/ffprobe en PATH"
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
        return 0
    fi
    return 1
}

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
    if assert_selected lane-default cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}"; then
        run_test_step lane-default debug cargo test --locked --lib -- "${G0_PURE_FILTERS[@]}" || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result lane-default "$frio" "$(segundos "$t0" "$t1")" "$resultado"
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
    if assert_selected "$gate" cargo test --locked --features "$feature" --lib -- "${union_filters[@]}"; then
        run_test_step "$gate" "$perfil" cargo test --locked --features "$feature" --lib -- "${run_filters[@]}" || true
    fi
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result "$gate" "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

lane_parry() {
    run_feature_lane lane-parry parry-backend parry3d debug \
        'motion::contact::' -- 'parry_backend_agrees_with_analytic'
}

lane_rapier() {
    run_feature_lane lane-rapier rapier-backend rapier3d debug \
        'motion::physics::' 'motion::bake::' 'motion::transition::' -- \
        'reproducibility_bit_identical' 'physics_bake_replay_matches_direct_simulation'
}

# gpu_device_available: hardware Vulkan device probe for lane gpu-media.
# PASS requires a /dev/dri render node AND vulkaninfo reporting a discrete,
# integrated or virtual GPU; a CPU/software device (llvmpipe) does not
# count, and a missing vulkaninfo means the device cannot be proven, so
# the probe reports NOT_RUN rather than guessing. Prints one GPU-PROBE line.
gpu_device_available() {
    local probe device
    if ! compgen -G "/dev/dri/render*" >/dev/null 2>&1; then
        echo "GPU-PROBE result=NOT_RUN reason=no /dev/dri/render* node"
        return 1
    fi
    if ! command -v vulkaninfo >/dev/null 2>&1; then
        echo "GPU-PROBE result=NOT_RUN reason=vulkaninfo not on PATH (cannot prove a hardware Vulkan device)"
        return 1
    fi
    probe=$(vulkaninfo --summary 2>/dev/null) || probe=""
    device=$(printf '%s\n' "$probe" \
        | grep -A1 -E "PHYSICAL_DEVICE_TYPE_(DISCRETE|INTEGRATED|VIRTUAL)_GPU" \
        | grep -m1 "deviceName" || true)
    if [ -n "$device" ]; then
        echo "GPU-PROBE result=AVAILABLE ${device#*=}"
        return 0
    fi
    echo "GPU-PROBE result=NOT_RUN reason=vulkaninfo reports no discrete/integrated/virtual GPU (CPU/software devices do not count)"
    return 1
}

# lane gpu-media: capability needs = ffmpeg + ffprobe (media checks, the
# shared g3 body) AND a hardware Vulkan device (probe above). Verdict
# precedence: FAIL (a media check failed) dominates NOT_RUN (a capability
# is missing); PASS means the media checks ran green and a hardware GPU
# device was probed present. It does NOT claim a Bevy spike render: the
# spike (spike/, own lockfile) is separate evidence (spike/RESULTADO-091.md)
# and is never re-run or substituted here, mirroring the GPU-companion
# declaration (docs/DISTRIBUTION.md). Missing capability = NOT_RUN exit 3.
lane_gpu_media() {
    local frio t0 t1 rc_media rc_gpu rc_final resultado
    frio=$(es_frio release)
    t0=$(ahora_ns)
    echo "CAPABILITY gate=lane-gpu-media needs=ffmpeg,ffprobe,vulkan-hardware-device"
    run_media_checks lane-gpu-media
    rc_media=$?
    gpu_device_available
    rc_gpu=$?
    t1=$(ahora_ns)
    resultado=PASS
    rc_final=0
    if [ "$rc_media" -eq 1 ]; then
        resultado=FAIL
        rc_final=1
    elif [ "$rc_media" -eq 3 ] || [ "$rc_gpu" -ne 0 ]; then
        resultado=NOT_RUN
        rc_final=3
        echo "NOT_RUN lane-gpu-media: missing capability (media_rc=$rc_media gpu_rc=$rc_gpu); media verdict above is kept separate, overall NOT_RUN never PASS"
    fi
    gate_result lane-gpu-media "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$rc_final"
}

lane() {
    local nombre=${1:-}
    case "$nombre" in
        default) lane_default ;;
        parry) lane_parry ;;
        rapier) lane_rapier ;;
        gpu-media) lane_gpu_media ;;
        *) uso >&2; return 2 ;;
    esac
}

uso() {
    echo "Uso: $0 g0 | g1 [FILTRO...] | g2 | g3 | all | lane <default|parry|rapier|gpu-media>"
    echo "  g0  fmt --check + clippy -D warnings + suite debug (rápida)"
    echo "  g1  suite release filtrada (sin filtro: completa)"
    echo "  g2  suite release completa + regresión Puerto/F72"
    echo "  g3  guide/sonido/film con verificación de artefactos (NOT_RUN sin ffmpeg)"
    echo "  all g0 + g2 + g3"
    echo "  lane default|parry|rapier|gpu-media  SAI-099 feature lanes (exit 3 NOT_RUN when capability missing)"
}

main() {
    local comando=${1:-}
    case "$comando" in
        g0) shift; g0 "$@" ;;
        g1) shift; g1 "$@" ;;
        g2) shift; g2 "$@" ;;
        g3) shift; g3 "$@" ;;
        lane) shift; lane "$@" ;;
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


