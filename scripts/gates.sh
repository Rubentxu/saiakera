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
# Cada paso y cada gate imprimen una línea STEP-RESULT / GATE-RESULT con
# cold=true|false (sin artefactos del perfil en $CARGO_TARGET_DIR antes de
# ejecutar = compilación fría de ese perfil; el perfil contrario no cuenta),
# duration_s medido con reloj (%s%N) y result=PASS|FAIL|NOT_RUN.
# Códigos de salida del script: 0 PASS, 1 FAIL, 3 NOT_RUN (sin ffmpeg en g3).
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

g0() {
    local frio t0 t1
    frio=$(es_frio debug)
    t0=$(ahora_ns)
    gate_fallo=0
    run_step g0 - cargo fmt -- --check || true
    if [ "$gate_fallo" -eq 0 ]; then
        run_step g0 debug cargo clippy --locked --all-targets -- -D warnings || true
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        # Tests puros/rápidos por selección, sin mover ninguno: subconjunto
        # --lib con los nombres de módulo reales (scene/film/style/sound/
        # render/processing/takes). Hasta SAI-050 los filtros iban en
        # español (estilo/sonido/tramite/tomas) y casaban 0 tests: g0
        # ejecutaba solo scene+film+render (60 passed). Medido el
        # 2026-12-18 (SAI-050, en caliente, por módulo): scene 26 en
        # 0.01 s, film 27+10 ignorados en 5.50 s, style 4 en 0.80 s,
        # sound 7 en 1.33 s, render 7 en 1.67 s, processing 10 en 5.13 s
        # y takes 1+4 ignorados en 0.06 s: 82 passed / 14 ignored.
        # Quedan fuera, a propósito: guide/package/modulos/recibida
        # (generan media; en debug suman >190 s: van a g2/g3), los tests
        # del binario y el barrido de planner en src/tests.rs (van a
        # g1/g2 en release), y los release-only ignorados en debug
        # (cfg_attr en film/planner/takes). La suite debug completa NO
        # es rápida: medida en frío (SAI-038), 339.65 s.
        run_test_step g0 debug cargo test --locked --lib -- \
            scene:: film:: style:: sound:: render:: processing:: takes:: || true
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

g3() {
    local frio t0 t1
    frio=$(es_frio release)
    t0=$(ahora_ns)
    gate_fallo=0
    if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
        echo "NOT_RUN g3: falta ffmpeg/ffprobe en PATH"
        gate_result g3 "$frio" "$(segundos "$t0" "$(ahora_ns)")" NOT_RUN
        return 3
    fi
    run_step g3 release cargo build --release --locked || true
    if [ "$gate_fallo" -eq 0 ]; then
        run_case g3 film 0 "$TMP/film.json" film examples/two-views.json
        run_case g3 guia 0 "$TMP/guia.json" \
            guide examples/two-views.json "$TMP/guia.mp4" --sonido
    fi
    if [ "$gate_fallo" -eq 0 ]; then
        assert_file g3 "guide escribe el MP4" "$TMP/guia.mp4"
        assert_file g3 "guide --sonido escribe la pista hermana" "$TMP/guia.sound.wav"
        run_case g3 sonido 0 "$TMP/sonido.json" \
            sonido examples/two-views.json "$TMP/pista.wav"
        assert_file g3 "sonido escribe el WAV" "$TMP/pista.wav"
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
    t1=$(ahora_ns)
    local resultado=PASS
    [ "$gate_fallo" -ne 0 ] && resultado=FAIL
    gate_result g3 "$frio" "$(segundos "$t0" "$t1")" "$resultado"
    return "$gate_fallo"
}

uso() {
    echo "Uso: $0 g0 | g1 [FILTRO...] | g2 | g3 | all"
    echo "  g0  fmt --check + clippy -D warnings + suite debug (rápida)"
    echo "  g1  suite release filtrada (sin filtro: completa)"
    echo "  g2  suite release completa + regresión Puerto/F72"
    echo "  g3  guide/sonido/film con verificación de artefactos (NOT_RUN sin ffmpeg)"
    echo "  all g0 + g2 + g3"
}

main() {
    local comando=${1:-}
    case "$comando" in
        g0) shift; g0 "$@" ;;
        g1) shift; g1 "$@" ;;
        g2) shift; g2 "$@" ;;
        g3) shift; g3 "$@" ;;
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


