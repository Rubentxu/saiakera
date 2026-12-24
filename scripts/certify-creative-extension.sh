#!/usr/bin/env bash
# Certify a third-party-style creative extension consumed
# with zero engine changes (SAI-257).
#
# The extension under test is examples/creative-extension-
# night-portrait/ (package night-portrait-sd15 v1, recipe
# night-portrait v1): authored only from existing
# contracts (SAI-231 recipe, SAI-229 blueprint of the
# approved built-in workflow, SAI-235 model lock, SAI-231
# preview request). This script is a CONSUMER only: it
# copies the package to a clean directory outside the
# repo (the install), then from that copy alone:
#   - reports the absent runtime honestly (doctor before
#     the server starts; no silent fallback),
#   - validates and previews offline (no network),
#   - refuses tampered copies (digest mismatch / broken
#     manifest) before anything runs,
#   - reuses the SAI-232-provisioned ComfyUI runtime
#     under --real (never provisions implicitly; absent
#     instance is BLOCKED with the remedy printed),
#   - attempts the extension's own recipe id through the
#     CLI and records the refusal as finding F1
#     (comfy_recipe_unknown: the shipped registry holds
#     only character-portrait) -- expected REFUSED, never
#     patched around in the engine,
#   - executes for real on GPU through existing doors:
#     media recipe run over the shipped recipe with the
#     extension's preview parameters (identical workflow
#     template digest, asserted), and media image over
#     the extension's own recipe.json workflow template,
#   - decodes the artifact (ffprobe), verifies the job
#     receipt complete, inspects provenance (full +
#     SAI-247 summary, digest pinned) over the same bytes,
#   - proves the committed package source is unchanged.
# The server starts only from the provisioned workspace
# under --real, listens on loopback, and is stopped on
# exit. VRAM is sampled every 0.5s across the run.
#
# Usage:
#   scripts/certify-creative-extension.sh [--real DIR]
#       [--binary PATH] [--cache DIR] [--port N]
#       [--consumer DIR] [--run-dir DIR]
#
# Defaults: --real is the sibling sai244-real tree
# (consumer copy, stores and run outputs stay OUTSIDE
# this repo); --binary is $RUN/saiakera-bin, else
# $REAL/saiakera-bin, else target/release/saiakera.
# Exit code: 0 when every RESULT leg is PASS (the two
# F1 refusal legs PASS when the refusal is exactly the
# recorded comfy_recipe_unknown), 1 on any FAIL/BLOCKED,
# 2 on usage errors.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

REAL_ARG=""; BINARY_ARG=""; CACHE_ARG=""; PORT="8199"
CONSUMER_ARG=""; RUN_ARG=""
while [ $# -gt 0 ]; do
    case "$1" in
        --real) REAL_ARG=${2:?--real needs a value}; shift 2 ;;
        --real=*) REAL_ARG=${1#--real=}; shift ;;
        --binary) BINARY_ARG=${2:?--binary needs a value}; shift 2 ;;
        --binary=*) BINARY_ARG=${1#--binary=}; shift ;;
        --cache) CACHE_ARG=${2:?--cache needs a value}; shift 2 ;;
        --cache=*) CACHE_ARG=${1#--cache=}; shift ;;
        --port) PORT=${2:?--port needs a value}; shift 2 ;;
        --port=*) PORT=${1#--port=}; shift ;;
        --consumer) CONSUMER_ARG=${2:?--consumer needs a value}; shift 2 ;;
        --consumer=*) CONSUMER_ARG=${1#--consumer=}; shift ;;
        --run-dir) RUN_ARG=${2:?--run-dir needs a value}; shift 2 ;;
        --run-dir=*) RUN_ARG=${1#--run-dir=}; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) echo "unexpected argument: $1 (try --help)" >&2; exit 2 ;;
    esac
done

REAL=${REAL_ARG:-$REPO/../sai244-real}
CACHE=${CACHE_ARG:-$REAL/cache}
RUN=${RUN_ARG:-$REAL/runs-sai257}
PKG_SRC=$REPO/examples/creative-extension-night-portrait
PKG=$CONSUMER_ARG
[ -n "$PKG" ] || PKG=$REAL/consumer-sai257
EP="http://127.0.0.1:$PORT"
mkdir -p "$RUN"
# A previous consumer copy is set aside, never deleted
# silently: the install must start from a clean copy.
if [ -d "$PKG" ] && [ -n "$(ls -A "$PKG" 2>/dev/null)" ]; then
    PKG="${PKG}-$(date +%s)"
fi
mkdir -p "$PKG"
fresh_store() {
    local base=$1
    if [ -d "$base" ] && [ -n "$(ls -A "$base" 2>/dev/null)" ]; then
        base="${base}-$(date +%s)"
    fi
    mkdir -p "$base" && echo "$base"
}
STORE=$(fresh_store "$RUN/store-recipe")
STORE_IMG=$(fresh_store "$RUN/store-image")
STORE_EXT=$(fresh_store "$RUN/store-extension-attempt")
TIMINGS=$RUN/timings.txt
: > "$TIMINGS"
note() { echo "$1=$2" >> "$TIMINGS"; }
note store_recipe "$STORE"; note store_image "$STORE_IMG"
note store_extension_attempt "$STORE_EXT"; note consumer "$PKG"
RESULTS=$RUN/results.txt
: > "$RESULTS"
result() { echo "RESULT $1 $2 $3" | tee -a "$RESULTS"; }

BIN=${BINARY_ARG:-}
if [ -z "$BIN" ]; then
    if [ -x "$RUN/saiakera-bin" ]; then BIN=$RUN/saiakera-bin;
    elif [ -x "$REAL/saiakera-bin" ]; then BIN=$REAL/saiakera-bin;
    elif [ -x "$REPO/target/release/saiakera" ]; then BIN=$REPO/target/release/saiakera;
    else echo "BLOCKED: no saiakera binary (build --release --bin saiakera first)"; exit 1; fi
fi
echo "binary: $BIN"
sha256sum "$BIN" | awk '{print "binary_sha256=" $1}' >> "$TIMINGS"
"$BIN" --version | head -1 >> "$TIMINGS"

# --- source integrity baseline (committed package) ---
sha256sum "$PKG_SRC"/* > "$RUN/source-before.txt" 2>/dev/null || true

# --- clean install: copy the extension outside the repo ---
cp -R "$PKG_SRC/." "$PKG/"
if diff -r "$PKG_SRC" "$PKG" > "$RUN/install-diff.txt" 2>&1; then
    result clean_install PASS "consumer copy identical to committed package, outside repo"
else
    result clean_install FAIL "consumer copy differs from committed package (see install-diff.txt)"
fi
sha256sum "$PKG"/* > "$RUN/consumer-before.txt" 2>/dev/null || true
ls "$PKG" > "$RUN/consumer-files.txt" 2>/dev/null || true
note consumer_files "$(paste -sd, "$RUN/consumer-files.txt" 2>/dev/null)"

# --- negative: runtime absent is reported honestly ---
if curl -s --max-time 3 "$EP/system_stats" > /dev/null 2>&1; then
    result negative_runtime_absent FAIL "a server already answers $EP before this run; absence leg not isolable"
else
    "$BIN" media doctor --endpoint="$EP" --timeout-ms=500 > "$RUN/doctor-absent.json" 2>&1
    if grep -q '"available": false' "$RUN/doctor-absent.json" \
       && grep -q 'comfy_backend_unavailable' "$RUN/doctor-absent.json"; then
        result negative_runtime_absent PASS "doctor reports unavailable/comfy_backend_unavailable with server off; no fallback claimed"
    else
        result negative_runtime_absent FAIL "doctor with server off did not report honest unavailability"
    fi
fi

# --- offline validate + preview from the clean copy ---
"$BIN" media package validate "$PKG" > "$RUN/package-validate.json" 2>&1
EC=$?
note package_validate_exit "$EC"
if [ $EC -eq 0 ] && grep -q '"status": "valid"' "$RUN/package-validate.json"; then
    result package_validate PASS "installed extension validates offline (no network, no install)"
else
    result package_validate FAIL "package validate refused (see package-validate.json)"
fi
"$BIN" media package preview "$PKG" --catalog=none > "$RUN/package-preview.json" 2>&1
EC=$?
note package_preview_exit "$EC"
if [ $EC -eq 0 ] \
   && grep -q '"execution": "not_run"' "$RUN/package-preview.json" \
   && grep -q '"recipe_id": "night-portrait"' "$RUN/package-preview.json"; then
    result package_preview_offline PASS "offline preview compiles extension recipe night-portrait v1, execution not_run"
else
    result package_preview_offline FAIL "offline preview refused or not bound to night-portrait"
fi
python3 - "$RUN/package-preview.json" "$RUN/package-validate.json" >> "$TIMINGS" <<'PYEOF'
import json, sys
prev = json.load(open(sys.argv[1])); val = json.load(open(sys.argv[2]))
print("manifest_digest=" + val.get("manifest_digest", ""))
print("preview_plan_digest=" + prev["plan"].get("plan_digest", ""))
print("preview_template_digest=" + prev["plan"].get("template_digest", ""))
print("preview_readiness=" + prev.get("readiness", {}).get("status", ""))
print("preview_workflow_digest=" + prev["plan"].get("workflow_digest", ""))
PYEOF

# --- negatives: tampered copies refuse before anything runs ---
TAMP1=$RUN/tampered-guide
rm -rf "$TAMP1"; mkdir -p "$TAMP1"; cp -R "$PKG/." "$TAMP1/"
printf 'x' >> "$TAMP1/GUIDE.md"
"$BIN" media package validate "$TAMP1" > "$RUN/tampered-guide.stdout" 2> "$RUN/tampered-guide.stderr"; EC=$?
note tampered_guide_exit "$EC"
if [ $EC -ne 0 ] && grep -q 'comfy_package_digest_mismatch' "$RUN/tampered-guide.stderr"; then
    result negative_tampered_guide PASS "one appended byte refused as comfy_package_digest_mismatch"
else
    result negative_tampered_guide FAIL "tampered GUIDE.md not refused as digest mismatch (exit $EC)"
fi
TAMP2=$RUN/tampered-manifest
rm -rf "$TAMP2"; mkdir -p "$TAMP2"; cp -R "$PKG/." "$TAMP2/"
printf '{broken' > "$TAMP2/manifest.json"
"$BIN" media package validate "$TAMP2" > "$RUN/tampered-manifest.stdout" 2> "$RUN/tampered-manifest.stderr"; EC=$?
note tampered_manifest_exit "$EC"
if [ $EC -ne 0 ] && grep -q '"code"' "$RUN/tampered-manifest.stderr"; then
    result negative_broken_manifest PASS "broken manifest refused with structured code before parse"
else
    result negative_broken_manifest FAIL "broken manifest not refused with structured code (exit $EC)"
fi
rm -rf "$TAMP1" "$TAMP2"

# --- provisioned runtime: reuse only, never implicit install ---
"$BIN" media install status --cache="$CACHE" > "$RUN/install-status.json" 2>&1
INSTANCE=$(python3 -c "import json;print(json.load(open('$RUN/install-status.json')).get('active_instance_id') or '')" 2>/dev/null)
if [ -z "$INSTANCE" ]; then
    result provisioning BLOCKED "no active SAI-232 instance under $CACHE; provision first (scripts/certify-gpu-journey.sh) then rerun"
    echo "SAI-257 certification BLOCKED at provisioning"; exit 1
fi
result provisioning PASS "existing SAI-232 active instance reused ($INSTANCE)"
note instance_id "$INSTANCE"
WS=$CACHE/versions/$INSTANCE/workspace
if [ ! -x "$WS/.venv/bin/python" ]; then
    result runtime_identity BLOCKED "no Torch venv python under provisioned workspace $WS"
    echo "SAI-257 certification BLOCKED: runtime python absent"; exit 1
fi
note workspace_python "$("$WS/.venv/bin/python" --version 2>&1)"
"$WS/.venv/bin/python" -c "import torch; print(torch.__version__)" > "$RUN/torch-version.txt" 2>&1 \
    && note torch_version "$(cat "$RUN/torch-version.txt")" \
    || result runtime_identity BLOCKED "torch import failed in provisioned venv"

# --- GPU baseline ---
command -v nvidia-smi >/dev/null || { result gpu BLOCKED "nvidia-smi absent"; exit 1; }
nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv \
    > "$RUN/gpu-before.csv"
note gpu_before "$(tail -1 "$RUN/gpu-before.csv")"

# --- start the real server from the provisioned workspace only ---
SRVLOG=$RUN/server.log
( cd "$WS" && exec .venv/bin/python main.py --listen 127.0.0.1 --port "$PORT" --disable-auto-launch ) \
    > "$SRVLOG" 2>&1 &
SRVPID=$!
stop_server() {
    kill "$SRVPID" 2>/dev/null || true
    wait "$SRVPID" 2>/dev/null || true
}
trap stop_server EXIT
READY=0
for _ in $(seq 1 90); do
    if curl -s "$EP/system_stats" > "$RUN/system-stats.json" 2>/dev/null && [ -s "$RUN/system-stats.json" ]; then
        READY=1; break
    fi
    sleep 2
done
if [ $READY -ne 1 ]; then
    result server_start BLOCKED "ComfyUI did not answer $EP/system_stats within 180s"
    tail -n 20 "$SRVLOG" >&2
    exit 1
fi
result server_start PASS "ComfyUI answering loopback $EP"
note system_stats "$(head -c 400 "$RUN/system-stats.json")"

# VRAM sampler for the whole generation window.
SAMPLES=$RUN/vram-samples-mib.txt
rm -f "$RUN/stop-sampler"
: > "$SAMPLES"
( while [ ! -f "$RUN/stop-sampler" ]; do
      nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits 2>/dev/null >> "$SAMPLES"
      sleep 0.5
  done ) &
SAMPLER=$!

"$BIN" media doctor --endpoint="$EP" > "$RUN/doctor.json" 2>&1
grep -q '"available": true' "$RUN/doctor.json" \
    && result runtime_identity PASS "doctor available on real endpoint" \
    || result runtime_identity FAIL "doctor did not report available"
"$BIN" media catalog search --query=v1-5-pruned --kind=model --limit=5 --endpoint="$EP" \
    > "$RUN/catalog-model.json" 2>&1
grep -q 'v1-5-pruned-emaonly.safetensors' "$RUN/catalog-model.json" \
    && result model_identity PASS "catalog lists pinned checkpoint" \
    || result model_identity FAIL "pinned checkpoint absent from catalog"

# Live-catalog preview: capture the served /object_info and
# judge the extension's own recipe readiness against it.
curl -s "$EP/object_info" > "$RUN/object-info.json" 2>/dev/null
note object_info_bytes "$(stat -c %s "$RUN/object-info.json" 2>/dev/null || echo 0)"
"$BIN" media package preview "$PKG" --catalog="$RUN/object-info.json" \
    > "$RUN/package-preview-live.json" 2> "$RUN/package-preview-live.stderr"; EC=$?
note package_preview_live_exit "$EC"
if [ $EC -eq 0 ] && grep -q '"status": "ready"' "$RUN/package-preview-live.json"; then
    result package_preview_live_catalog PASS "extension recipe ready against live catalog snapshot"
else
    result package_preview_live_catalog FAIL "live-catalog preview not ready (see package-preview-live.stderr)"
fi

hist_count() { curl -s "$EP/history" 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); print(len(d) if isinstance(d,dict) else -1)" 2>/dev/null || echo -1; }
H0=$(hist_count); note history_before_generations "$H0"

# Typed parameters come from the INSTALLED extension copy.
REQ=$PKG/preview-request.json
PROMPT=$(python3 -c "import json;print(json.load(open('$REQ'))['prompt'])")
NEG=$(python3 -c "import json;print(json.load(open('$REQ'))['negative_prompt'])")
MODEL=$(python3 -c "import json;print(json.load(open('$REQ'))['model'])")
SEED=$(python3 -c "import json;print(json.load(open('$REQ'))['seed'])")
STEPS=$(python3 -c "import json;print(json.load(open('$REQ'))['steps'])")
CFG=$(python3 -c "import json;print(json.load(open('$REQ'))['cfg'])")
WID=$(python3 -c "import json;print(json.load(open('$REQ'))['width'])")
HEI=$(python3 -c "import json;print(json.load(open('$REQ'))['height'])")
EXT_TEMPLATE_DIGEST=$(python3 -c "import json;print(json.load(open('$PKG/manifest.json'))['recipe_workflow_digest'])")
note extension_template_digest "$EXT_TEMPLATE_DIGEST"
note extension_seed "$SEED"; note extension_steps "$STEPS"; note extension_cfg "$CFG"
note extension_size "${WID}x${HEI}"; note extension_model "$MODEL"

# --- finding F1 attempts: the extension's own recipe id ---
"$BIN" media recipe plan --recipe=night-portrait --prompt="$PROMPT" \
    --negative="$NEG" --model="$MODEL" --seed="$SEED" --steps="$STEPS" \
    --cfg="$CFG" --width="$WID" --height="$HEI" --endpoint="$EP" \
    > "$RUN/f1-recipe-plan.stdout" 2> "$RUN/f1-recipe-plan.stderr"; EC=$?
note f1_recipe_plan_exit "$EC"
if [ $EC -ne 0 ] && grep -q 'comfy_recipe_unknown' "$RUN/f1-recipe-plan.stderr"; then
    result finding_f1_recipe_plan_refused PASS "extension recipe id refused at plan: comfy_recipe_unknown (registry ships character-portrait only)"
else
    result finding_f1_recipe_plan_refused FAIL "extension recipe plan not refused as comfy_recipe_unknown (exit $EC)"
fi
# The plan this package's own preview compiled, extracted verbatim.
python3 -c "import json; d=json.load(open('$RUN/package-preview.json')); json.dump(d['plan'], open('$RUN/night-portrait-plan.json','w'), indent=2)"
"$BIN" media recipe run "$RUN/night-portrait-plan.json" "$STORE_EXT" \
    --idempotency-key=sai257-ext-1 --expires=2027-12-31 --endpoint="$EP" \
    > "$RUN/f1-recipe-run.stdout" 2> "$RUN/f1-recipe-run.stderr"; EC=$?
note f1_recipe_run_exit "$EC"
H1=$(hist_count); note history_after_f1_attempts "$H1"
if [ $EC -ne 0 ] && grep -q 'comfy_recipe_unknown' "$RUN/f1-recipe-run.stderr" \
   && [ ! -s "$RUN/f1-recipe-run.stdout" ] \
   && [ -z "$(ls -A "$STORE_EXT" 2>/dev/null)" ] && [ "$H0" = "$H1" ]; then
    result finding_f1_recipe_run_refused PASS "extension plan refused at run before any store/submission; history unchanged ($H0->$H1)"
else
    result finding_f1_recipe_run_refused FAIL "extension recipe run not refused cleanly (exit $EC, history $H0->$H1)"
fi

# --- real generation 1: recipe door, extension parameters ---
"$BIN" media recipe plan --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
    --seed="$SEED" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
    --endpoint="$EP" > "$RUN/recipe-plan.json" 2> "$RUN/recipe-plan.stderr"; EC=$?
note recipe_plan_exit "$EC"
PLAN_TEMPLATE=$(python3 -c "import json;print(json.load(open('$RUN/recipe-plan.json')).get('template_digest',''))" 2>/dev/null)
PLAN_RECIPE=$(python3 -c "import json;print(json.load(open('$RUN/recipe-plan.json')).get('recipe_id',''))" 2>/dev/null)
note builtin_plan_template_digest "$PLAN_TEMPLATE"; note builtin_plan_recipe "$PLAN_RECIPE"
if [ $EC -eq 0 ] && [ "$PLAN_TEMPLATE" = "$EXT_TEMPLATE_DIGEST" ]; then
    result recipe_plan_extension_params PASS "plan over shipped recipe binds the extension template digest identically"
else
    result recipe_plan_extension_params FAIL "builtin-door plan does not bind extension template (exit $EC)"
fi
T0=$(date +%s%N)
"$BIN" media recipe run "$RUN/recipe-plan.json" "$STORE" \
    --idempotency-key=sai257-night-1 --expires=2027-12-31 --endpoint="$EP" \
    > "$RUN/run-recipe.json" 2> "$RUN/run-recipe.stderr"; EC=$?
T1=$(date +%s%N)
note run_recipe_wall_ms $(( (T1-T0)/1000000 )); note run_recipe_exit "$EC"
[ $EC -eq 0 ] && result generation_recipe_run PASS "real generation through recipe run (comfyui backend), extension parameters" \
              || result generation_recipe_run FAIL "recipe run generation failed (see run-recipe.stderr)"

# --- real generation 2: extension's own workflow template ---
curl -s -X POST "$EP/history" -H 'Content-Type: application/json' -d '{"clear":true}' > /dev/null 2>&1
note history_after_clear "$(hist_count)"
python3 -c "import json; d=json.load(open('$PKG/recipe.json')); json.dump(d['workflow'], open('$RUN/extension-template.json','w'), indent=2)"
T0=$(date +%s%N)
"$BIN" media image "$STORE_IMG" --workflow="$RUN/extension-template.json" \
    --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
    --seed="$SEED" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
    --idempotency-key=sai257-night-img-1 --expires=2027-12-31 --endpoint="$EP" \
    > "$RUN/run-image.json" 2> "$RUN/run-image.stderr"; EC=$?
T1=$(date +%s%N)
note run_image_wall_ms $(( (T1-T0)/1000000 )); note run_image_exit "$EC"
note history_after_generations "$(hist_count)"
[ $EC -eq 0 ] && result generation_extension_template PASS "real generation through media image over the extension recipe.json template" \
              || result generation_extension_template FAIL "extension-template generation failed (see run-image.stderr)"
touch "$RUN/stop-sampler"; wait "$SAMPLER" 2>/dev/null || true
PEAK=$(sort -n "$SAMPLES" 2>/dev/null | tail -1); note vram_peak_mib "$PEAK"
note vram_samples "$(wc -l < "$SAMPLES")"
grep -c "got prompt" "$SRVLOG" > "$RUN/server-got-prompt.count" 2>/dev/null || echo 0 > "$RUN/server-got-prompt.count"
note server_got_prompt_lines "$(cat "$RUN/server-got-prompt.count")"

# --- same recipe-run artifact: decode, digests, receipt, provenance ---
jget() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }
REL=$(jget "$RUN/run-recipe.json" "d['handle']['path']")
BLAKE=$(jget "$RUN/run-recipe.json" "d['handle']['blake3_hex']")
JOB=$(jget "$RUN/run-recipe.json" "d['job']['job_id']")
PROMPT_ID=$(jget "$RUN/run-recipe.json" "(d.get('comfy') or {}).get('prompt_id','')")
IMG_PROMPT_ID=$(jget "$RUN/run-image.json" "(d.get('comfy') or {}).get('prompt_id','')")
IMG_BLAKE=$(jget "$RUN/run-image.json" "d['handle']['blake3_hex']")
note recipe_handle_path "$REL"; note recipe_blake3 "$BLAKE"; note recipe_job_id "$JOB"
note recipe_prompt_id "$PROMPT_ID"; note image_prompt_id "$IMG_PROMPT_ID"; note image_blake3 "$IMG_BLAKE"
note recipe_comfy_duration_ms "$(jget "$RUN/run-recipe.json" "d['comfy'].get('duration_ms','')")"
note image_comfy_duration_ms "$(jget "$RUN/run-image.json" "d['comfy'].get('duration_ms','')")"
note recipe_poll_count "$(jget "$RUN/run-recipe.json" "d['comfy'].get('poll_count','')")"
note image_poll_count "$(jget "$RUN/run-image.json" "d['comfy'].get('poll_count','')")"
note recipe_workflow_digest "$(jget "$RUN/run-recipe.json" "d['comfy'].get('workflow_digest','')")"
note image_workflow_digest "$(jget "$RUN/run-image.json" "d['comfy'].get('workflow_digest','')")"
ART=$RUN/night-portrait.png
cp "$STORE/$REL" "$ART" 2>/dev/null || true
if [ -s "$ART" ]; then
    note artifact_sha256 "$(sha256sum "$ART" | awk '{print $1}')"
    note artifact_size_bytes "$(stat -c %s "$ART")"
    note artifact_file "$(file "$ART")"
    INDEP_BLAKE=$("$WS/.venv/bin/python" -c "import sys,blake3; print(blake3.blake3(open(sys.argv[1],'rb').read()).hexdigest())" "$ART" 2>/dev/null)
    note artifact_blake3_independent "$INDEP_BLAKE"
    ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height \
        -of json "$ART" > "$RUN/ffprobe-artifact.json" 2>&1
    if grep -q '"codec_name": "png"' "$RUN/ffprobe-artifact.json" \
       && grep -q '"width": 512' "$RUN/ffprobe-artifact.json" \
       && [ "$INDEP_BLAKE" = "$BLAKE" ]; then
        result artifact_decode PASS "ffprobe decodes PNG 512x512; independent blake3 equals job handle"
    else
        result artifact_decode FAIL "ffprobe/blake3 agreement failed for the recipe-run artifact"
    fi
else
    result artifact_decode FAIL "recipe-run artifact missing at $STORE/$REL"
fi

"$BIN" job status "$STORE" "$JOB" > "$RUN/job-status.json" 2>&1
grep -q '"state": "complete"' "$RUN/job-status.json" \
    && result job_receipt PASS "job status complete for the recipe-run job" \
    || result job_receipt FAIL "job status not complete"

PROV_ARGS=(--receipt="$RUN/run-recipe.json" --model-digest=2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae)
if [ -f "$REAL/runs/install-apply.json" ]; then PROV_ARGS+=(--provision-receipt="$REAL/runs/install-apply.json"); fi
"$BIN" provenance "$ART" "${PROV_ARGS[@]}" > "$RUN/provenance.json" 2> "$RUN/provenance.stderr"; EC=$?
note provenance_exit "$EC"
"$BIN" provenance "$ART" --summary "${PROV_ARGS[@]}" > "$RUN/provenance-summary.json" 2> "$RUN/provenance-summary.stderr"; EC2=$?
note provenance_summary_exit "$EC2"
SUMSHA=$(python3 -c "
import hashlib, json
d = json.load(open('$RUN/provenance-summary.json'))
c = json.dumps(d, sort_keys=True, separators=(',', ':'), ensure_ascii=False)
print(hashlib.sha256(c.encode()).hexdigest())" 2>/dev/null)
note provenance_summary_sha256 "$SUMSHA"
note provenance_summary_bytes "$(stat -c %s "$RUN/provenance-summary.json" 2>/dev/null || echo 0)"
if [ $EC -eq 0 ] && [ $EC2 -eq 0 ] && grep -q "$BLAKE" "$RUN/provenance.json" \
   && grep -q "$BLAKE" "$RUN/provenance-summary.json" \
   && grep -Eq '"cinematic_approval": ?false' "$RUN/provenance-summary.json"; then
    result provenance_same_artifact PASS "provenance (full + SAI-247 summary pinned $SUMSHA) over same bytes; approval stays false"
else
    result provenance_same_artifact FAIL "provenance failed or digest unlinked (see provenance.stderr)"
fi

# --- committed source intact, server stops, GPU after ---
sha256sum "$PKG_SRC"/* > "$RUN/source-after.txt" 2>/dev/null || true
sha256sum "$PKG"/* > "$RUN/consumer-after.txt" 2>/dev/null || true
if diff -q "$RUN/source-before.txt" "$RUN/source-after.txt" > /dev/null \
   && diff -q "$RUN/consumer-before.txt" "$RUN/consumer-after.txt" > /dev/null; then
    result source_intact PASS "committed extension package and installed copy hashes unchanged"
else
    result source_intact FAIL "package source or installed copy changed during certification"
fi
stop_server
trap - EXIT
if curl -s --max-time 3 "$EP/system_stats" > /dev/null 2>&1; then
    result server_stop FAIL "server still answering after stop"
else
    result server_stop PASS "server stopped, loopback port released"
fi
nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv \
    > "$RUN/gpu-after.csv"
note gpu_after "$(tail -1 "$RUN/gpu-after.csv")"

# --- summary JSON (raw outputs stay beside this run) ---
python3 - "$RUN" "$TIMINGS" <<'PYEOF'
import json, sys, pathlib
run = pathlib.Path(sys.argv[1]); timings = {}
for line in pathlib.Path(sys.argv[2]).read_text().splitlines():
    if "=" in line:
        k, v = line.split("=", 1); timings[k] = v
def load(name):
    p = run / name
    try: return json.loads(p.read_text())
    except Exception: return None
summary = {
  "schema": "saiakera.sai257-extension-summary.v1",
  "results": (run / "results.txt").read_text().strip().splitlines(),
  "timings": timings,
  "doctor": load("doctor.json"),
  "doctor_absent": load("doctor-absent.json"),
  "ffprobe_artifact": load("ffprobe-artifact.json"),
  "provenance_summary_keys": sorted(load("provenance-summary.json").keys()) if load("provenance-summary.json") else None,
}
(run / "certify-summary.json").write_text(json.dumps(summary, indent=1) + "\n")
print(json.dumps({"summary": str(run / "certify-summary.json"), "results": summary["results"]}, indent=1))
PYEOF
grep -q " FAIL " "$RESULTS" && exit 1 || exit 0
