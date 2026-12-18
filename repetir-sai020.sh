#!/usr/bin/env bash
# Repetición local sin red de los caminos de SAI-020 (receta-agente.md).
#
# No invoca agentes, modelos ni servicios: consume las propuestas
# registradas en examples/respuestas-*.json (fixtures locales) y
# comprueba cada salida del comando `note`. Reproducir así no es
# comprender: los veredictos los calcula el motor sobre la revisión.
#
# Uso: ./repetir-sai020.sh
#   SAIAKERA_BIN=/ruta/al/binario ./repetir-sai020.sh  (binario ya construido)
# Sin SAIAKERA_BIN usa target/release/saiakera si existe y, si no,
# `cargo run --release --locked` (construye en el target configurado).
set -u
cd "$(dirname "$0")"

if [ -n "${SAIAKERA_BIN:-}" ]; then
    BIN=("$SAIAKERA_BIN")
elif [ -x target/release/saiakera ]; then
    BIN=(target/release/saiakera)
else
    BIN=(cargo run --release --locked --quiet --)
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
fallos=0

ok() { echo "OK    $1"; }
ko() { echo "FALLO $1"; fallos=$((fallos + 1)); }

run_case() { # nombre, codigo-esperado, args...
    local nombre=$1 esperado=$2
    shift 2
    "${BIN[@]}" "$@" >"$TMP/$nombre.json" 2>"$TMP/$nombre.stderr"
    local codigo=$?
    if [ "$codigo" -eq "$esperado" ]; then
        ok "$nombre (salida $codigo)"
    else
        ko "$nombre: salida $codigo, esperaba $esperado"
    fi
}

assert_json() { # nombre, fragmento-python (variable d), descripcion
    if python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
$2
" "$TMP/$1.json" 2>"$TMP/$1.checkerr"; then
        ok "$1 — $3"
    else
        ko "$1 — $3"
    fi
}

run_case schema 0 schema
assert_json schema "assert {'director_note','note_report','recorded_proposals'} <= set(d)" \
    "schema descubre los tipos de la nota"

run_case libre 0 note examples/film-repara-libre.json examples/nota-descubre-b.json
assert_json libre "assert d['outcome']=='options_ready' and [(o['role'],o['end_cm']) for o in d['options']]==[('minimal_change',500),('max_visibility_margin',900)] and all(o['check']['passed'] for o in d['options'])" \
    "dos opciones verificadas sobre B (500 y 900 cm)"
assert_json libre "assert d['consulted_instants']==[59,60,102]" \
    "consulta acotada al corte (59, 60) y al primer fallo (102)"

run_case repara 2 note examples/film-repara.json examples/nota-descubre-b.json
assert_json repara "assert d['outcome']=='no_options' and d['options']==[] and 'direction_not_certified' in d['outcome_detail']" \
    "con dirección exigida no hay opciones: motivo, sin parche"

run_case f72 2 note examples/film-repara.json examples/nota-f72-fuera.json
assert_json f72 "assert d['outcome']=='editorial_decision_required' and d['editorial_decision']['requested_frame']==71 and d['editorial_decision']['held_frame']==72 and d['options']==[] and d['attempts']==[]" \
    "mover F72 pide decisión editorial y no emite nada"

run_case rec-libre 0 note examples/film-repara-libre.json examples/nota-descubre-b.json \
    --recorded=examples/respuestas-b-libre.json
assert_json rec-libre "assert d['outcome']=='candidate_verified' and d['attempts'][1]['check_passed'] is True" \
    "propuesta registrada verificada en el segundo intento"

run_case rec-rep 2 note examples/film-repara-libre.json examples/nota-descubre-b.json \
    --recorded=examples/respuestas-repetidas.json
assert_json rec-rep "assert d['outcome']=='repeated_proposal' and d['attempts'][1]['repeated'] and not d['attempts'][1]['improved']" \
    "propuesta repetida sin mejora: terminación explicable"

run_case rec-agot 2 note examples/film-repara.json examples/nota-descubre-b.json \
    --recorded=examples/respuestas-agotada.json --budget=2
assert_json rec-agot "assert d['outcome']=='budget_exhausted' and len(d['attempts'])==2 and d['options']==[]" \
    "presupuesto agotado con dirección exigida: sin candidata"

# La revisión que cita `note` es la misma que calcula `repair`.
"${BIN[@]}" repair examples/film-repara-libre.json B 400,500,550,900 >"$TMP/repair-libre.json" 2>/dev/null
if python3 -c "
import json, sys
note = json.load(open(sys.argv[1]))
repair = json.load(open(sys.argv[2]))
assert note['base_revision'] == repair['base_revision'] and len(note['base_revision']) == 64
" "$TMP/libre.json" "$TMP/repair-libre.json" 2>/dev/null; then
    ok "la nota parte de la revisión real de repair"
else
    ko "la nota parte de la revisión real de repair"
fi

if [ "$fallos" -gt 0 ]; then
    echo "$fallos comprobación(es) fallaron."
    exit 1
fi
echo "Todos los caminos de SAI-020 se reproducen en local, sin red."
