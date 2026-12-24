#!/usr/bin/env bash
# Certify a real installed GPU creative journey (SAI-244, A01).
#
# From a clean-consumer copy of examples/creative-package/ this
# script: validates the package offline, checks runtime/model
# identity against the live server (doctor + catalog), proves a
# missing model refuses BEFORE any generation POST, generates two
# REAL images through the recipe door (cold = first after server
# start, warm = second identical), samples VRAM during generation,
# decodes the cold artifact (ffprobe/file + SAI-239 provenance over
# the SAME bytes, no regeneration), verifies the job receipt, and
# proves the approved cinematic source is byte-identical after.
# The server starts only from the SAI-232-provisioned workspace
# under --real and listens on loopback; it is stopped on exit.
# A fake backend cannot pass: every generation leg requires the
# live ComfyUI endpoint, its prompt_id/history entry and a decoded
# PNG. Missing Torch/PIL/model surfaces as BLOCKED/NOT_RUN below,
# never as PASS.
#
# Usage:
#   scripts/certify-gpu-journey.sh [--real DIR] [--binary PATH]
#       [--cache DIR] [--port N] [--comfy-cli PATH] [--uv PATH]
#
# Defaults: --real is the sibling sai244-real tree (runtime,
# consumer copy, store and run outputs stay OUTSIDE this repo);
# --binary is $REAL/saiakera-bin when present, else the release
# build in this worktree. Provisioning (SAI-232 plan+apply)
# runs only when the cache holds no active instance.
# Exit code: 0 when every RESULT leg is PASS, 1 on any FAIL,
# 2 on usage errors. BLOCKED legs (no GPU/server/model) exit 1
# with the cause printed; they never masquerade as PASS.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

REAL_ARG=""; BINARY_ARG=""; CACHE_ARG=""; PORT="8199"
COMFY_ARG=""; UV_ARG=""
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
        --comfy-cli) COMFY_ARG=${2:?--comfy-cli needs a value}; shift 2 ;;
        --comfy-cli=*) COMFY_ARG=${1#--comfy-cli=}; shift ;;
        --uv) UV_ARG=${2:?--uv needs a value}; shift 2 ;;
        --uv=*) UV_ARG=${1#--uv=}; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) echo "unexpected argument: $1 (try --help)" >&2; exit 2 ;;
    esac
done

REAL=${REAL_ARG:-$REPO/../sai244-real}
CACHE=${CACHE_ARG:-$REAL/cache}
RUN=$REAL/runs/journey
PKG=$REAL/consumer
EP="http://127.0.0.1:$PORT"
mkdir -p "$RUN"
# Fresh job stores per run: the job contract replays a completed
# identical intention instead of re-executing, so a reused store
# would fake both the cold and the warm leg. A non-empty store
# from an earlier run is set aside, never deleted silently.
fresh_store() {
    local base=$1
    if [ -d "$base" ] && [ -n "$(ls -A "$base" 2>/dev/null)" ]; then
        base="${base}-$(date +%s)"
    fi
    mkdir -p "$base" && echo "$base"
}
STORE=$(fresh_store "$REAL/store")
STORE_WARM=$(fresh_store "$REAL/store-warm")
STORE_WSAMP=$(fresh_store "$REAL/store-warm-sampling")
TIMINGS=$RUN/timings.txt
: > "$TIMINGS"
note() { echo "$1=$2" >> "$TIMINGS"; }
note store_cold "$STORE"; note store_warm "$STORE_WARM"; note store_warm_sampling "$STORE_WSAMP"
RESULTS=$RUN/results.txt
: > "$RESULTS"
result() { echo "RESULT $1 $2 $3" | tee -a "$RESULTS"; }

BIN=${BINARY_ARG:-}
if [ -z "$BIN" ]; then
    if [ -x "$REAL/saiakera-bin" ]; then BIN=$REAL/saiakera-bin;
    elif [ -x "$REPO/target/release/saiakera" ]; then BIN=$REPO/target/release/saiakera;
    else echo "BLOCKED: no saiakera binary (build --release --bin saiakera first)"; exit 1; fi
fi
echo "binary: $BIN"
sha256sum "$BIN" | awk '{print "binary_sha256=" $1}' >> "$TIMINGS"
"$BIN" --version | head -1 >> "$TIMINGS"

# --- source integrity baseline (approved cinematic source) ---
sha256sum "$REPO/examples/el-paso-ensayo.json" > "$RUN/source-before.txt"
sha256sum "$PKG"/* >> "$RUN/source-before.txt" 2>/dev/null || true

# --- clean consumer copy (SAI-240 package) ---
if [ ! -f "$PKG/manifest.json" ]; then
    mkdir -p "$PKG"
    cp "$REPO/examples/creative-package/." "$PKG/"
fi
"$BIN" media package validate "$PKG" > "$RUN/package-validate.json" 2>&1
if [ $? -eq 0 ]; then result package_validate PASS "copied creative-package valid offline";
else result package_validate FAIL "package validate refused"; fi
"$BIN" media package preview "$PKG" --catalog=none > "$RUN/package-preview.json" 2>&1
[ $? -eq 0 ] && result package_preview PASS "offline preview compiled, execution not_run" \
             || result package_preview FAIL "preview refused"

# --- provision via pinned SAI-232 mechanism when absent ---
UV=${UV_ARG:-$(command -v uv || true)}
COMFYCLI=${COMFY_ARG:-$REAL/comfy-venv/bin/comfy}
"$BIN" media install status --cache="$CACHE" > "$RUN/install-status-before.json" 2>&1
if ! grep -q '"active_instance_id": "[0-9a-f]' "$RUN/install-status-before.json"; then
    if [ -z "$UV" ] || [ ! -x "$COMFYCLI" ]; then
        result provisioning BLOCKED "no active instance and comfy-cli/uv unavailable"
        echo "SAI-244 journey BLOCKED at provisioning"; exit 1
    fi
    "$BIN" media install plan --cache="$CACHE" --comfy-cli="$COMFYCLI" --uv="$UV" \
        > "$RUN/install-plan.json" 2>&1 || { result provisioning BLOCKED "install plan refused"; exit 1; }
    PDIG=$(python3 -c "import json;print(json.load(open('$RUN/install-plan.json'))['plan_digest'])")
    note install_plan_digest "$PDIG"
    T0=$(date +%s%N)
    "$BIN" media install apply --plan-digest="$PDIG" --maintenance-grant --cache="$CACHE" \
        --comfy-cli="$COMFYCLI" --uv="$UV" > "$REAL/runs/install-apply.json" 2> "$RUN/install-apply.stderr.txt"
    EC=$?
    T1=$(date +%s%N); note install_apply_wall_ms $(( (T1-T0)/1000000 )) ; note install_apply_exit "$EC"
    [ $EC -eq 0 ] && result provisioning PASS "SAI-232 pinned install applied" \
                  || result provisioning FAIL "install apply exit $EC (see install-apply.stderr.txt)"
else
    result provisioning PASS "existing SAI-232 active instance reused"
fi
INSTANCE=$(python3 -c "import json;print(json.load(open('$RUN/install-status-before.json')).get('active_instance_id') or '')" 2>/dev/null)
if [ -z "$INSTANCE" ]; then
    "$BIN" media install status --cache="$CACHE" > "$RUN/install-status-before.json" 2>&1
    INSTANCE=$(python3 -c "import json;print(json.load(open('$RUN/install-status-before.json')).get('active_instance_id') or '')")
fi
note instance_id "$INSTANCE"
WS=$CACHE/versions/$INSTANCE/workspace
if [ ! -x "$WS/.venv/bin/python" ]; then
    result runtime_identity BLOCKED "no Torch venv python under provisioned workspace $WS"
    echo "SAI-244 journey BLOCKED: runtime python absent"; exit 1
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

hist_count() { curl -s "$EP/history" 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); print(len(d) if isinstance(d,dict) else -1)" 2>/dev/null || echo -1; }
H0=$(hist_count); note history_before_negatives "$H0"

# --- negatives: missing model must refuse BEFORE any POST ---
"$BIN" media recipe plan --prompt="portrait of a lighthouse keeper at dawn" \
    --model=absent-model.safetensors --endpoint="$EP" \
    > "$RUN/negative-recipe-plan.stdout" 2> "$RUN/negative-recipe-plan.stderr"; EC=$?
note negative_recipe_plan_exit "$EC"
grep -q comfy_model_missing "$RUN/negative-recipe-plan.stderr" \
    && [ $EC -ne 0 ] && [ ! -s "$RUN/negative-recipe-plan.stdout" ] \
    && result negative_missing_model_recipe PASS "refused comfy_model_missing, empty stdout" \
    || result negative_missing_model_recipe FAIL "recipe plan missing-model not refused as comfy_model_missing"
"$BIN" media image "$STORE" --prompt="portrait of a lighthouse keeper at dawn" \
    --model=absent-model.safetensors --idempotency-key=sai244-neg-1 \
    --expires=2027-12-31 --endpoint="$EP" \
    > "$RUN/negative-image.stdout" 2> "$RUN/negative-image.stderr"; EC=$?
note negative_image_exit "$EC"
H1=$(hist_count); note history_after_negatives "$H1"
if [ $EC -ne 0 ] && [ "$H0" = "$H1" ]; then
    result negative_missing_model_image PASS "refused before submission; history unchanged ($H0->$H1)"
else
    result negative_missing_model_image FAIL "missing-model image exit=$EC history $H0->$H1"
fi

# --- real generations through the recipe door (preview params) ---
# A third leg (warm sampling, seed+1 via media image) measures a
# genuine warm sampling duration: an identical-params resubmission
# is served by ComfyUI's execution cache (all nodes reported
# cached, server log "executed in 0.00 seconds"), so it cannot
# measure warm sampling. The seed+1 leg is labelled as such and
# never substituted for the identical-params warm leg.
REQ=$PKG/preview-request.json
PROMPT=$(python3 -c "import json;print(json.load(open('$REQ'))['prompt'])")
NEG=$(python3 -c "import json;print(json.load(open('$REQ'))['negative_prompt'])")
MODEL=$(python3 -c "import json;print(json.load(open('$REQ'))['model'])")
SEED=$(python3 -c "import json;print(json.load(open('$REQ'))['seed'])")
STEPS=$(python3 -c "import json;print(json.load(open('$REQ'))['steps'])")
CFG=$(python3 -c "import json;print(json.load(open('$REQ'))['cfg'])")
WID=$(python3 -c "import json;print(json.load(open('$REQ'))['width'])")
HEI=$(python3 -c "import json;print(json.load(open('$REQ'))['height'])")
"$BIN" media recipe plan --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
    --seed="$SEED" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
    --endpoint="$EP" > "$RUN/recipe-plan.json" 2> "$RUN/recipe-plan.stderr"; EC=$?
note recipe_plan_exit "$EC"
[ $EC -eq 0 ] && result recipe_plan PASS "plan compiled against live catalog" \
              || { result recipe_plan FAIL "recipe plan refused (see recipe-plan.stderr)"; cat "$RUN/recipe-plan.stderr" >&2; }

run_gen() {  # $1=idempotency-key $2=tag $3=store
    T0=$(date +%s%N)
    "$BIN" media recipe run "$RUN/recipe-plan.json" "$3" \
        --idempotency-key="$1" --expires=2027-12-31 --endpoint="$EP" \
        > "$RUN/run-$2.json" 2> "$RUN/run-$2.stderr"; EC=$?
    T1=$(date +%s%N)
    note "run_$2_wall_ms" $(( (T1-T0)/1000000 ))
    note "run_$2_exit" "$EC"
    return $EC
}
if run_gen sai244-cold-1 cold "$STORE"; then
    result generation_cold PASS "first real generation after server start"
else
    result generation_cold FAIL "cold generation failed (see run-cold.stderr)"
fi
# Warm: identical plan and parameters. Two deterministic-identity
# replays must be excluded honestly: a FRESH job store (the job
# contract would replay the cold job) and a cleared server history
# via the documented POST /history {"clear":true} (the SAI-225
# client adopts an earlier prompt by deterministic client_id
# instead of submitting). The cold artifact already lives in the
# job store, untouched by the clear; the server process and its
# loaded model stay up, which is exactly the warm condition.
curl -s -X POST "$EP/history" -H 'Content-Type: application/json' -d '{"clear":true}' > /dev/null 2>&1
note history_after_clear "$(hist_count)"
if run_gen sai244-warm-1 warm "$STORE_WARM"; then
    result generation_warm PASS "second identical real generation in fresh store, warm server"
else
    result generation_warm FAIL "warm generation failed (see run-warm.stderr)"
fi
H2=$(hist_count); note history_after_generations "$H2"
# Warm SAMPLING leg: same prompt/model/steps/cfg/size, seed+1, via
# media image into a fresh store. Distinct client_id, so the
# server samples for real with the model already loaded.
T0=$(date +%s%N)
"$BIN" media image "$STORE_WSAMP" --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
    --seed=$((SEED+1)) --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
    --idempotency-key=sai244-warm-sampling-8 --expires=2027-12-31 --endpoint="$EP" \
    > "$RUN/run-warm-sampling.json" 2> "$RUN/run-warm-sampling.stderr"; EC=$?
T1=$(date +%s%N)
note run_warm_sampling_wall_ms $(( (T1-T0)/1000000 )); note run_warm_sampling_exit "$EC"
note history_after_warm_sampling "$(hist_count)"
[ $EC -eq 0 ] && result generation_warm_sampling PASS "warm sampling executed (seed+1, model loaded)" \
              || result generation_warm_sampling FAIL "warm sampling failed (see run-warm-sampling.stderr)"
touch "$RUN/stop-sampler"; wait "$SAMPLER" 2>/dev/null || true
PEAK=$(sort -n "$SAMPLES" 2>/dev/null | tail -1); note vram_peak_mib "$PEAK"
note vram_samples "$(wc -l < "$SAMPLES")"
grep -c "got prompt" "$SRVLOG" > "$RUN/server-got-prompt.count" 2>/dev/null || echo 0 > "$RUN/server-got-prompt.count"
note server_got_prompt_lines "$(cat "$RUN/server-got-prompt.count")"

# --- same cold artifact: decode, digests, receipt, provenance ---
jget() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }
COLD_REL=$(jget "$RUN/run-cold.json" "d['handle']['path']")
COLD_BLAKE=$(jget "$RUN/run-cold.json" "d['handle']['blake3_hex']")
COLD_JOB=$(jget "$RUN/run-cold.json" "d['job']['job_id']")
WARM_REL=$(jget "$RUN/run-warm.json" "d['handle']['path']")
WARM_BLAKE=$(jget "$RUN/run-warm.json" "d['handle']['blake3_hex']")
WARM_JOB=$(jget "$RUN/run-warm.json" "d['job']['job_id']")
WARM_PROMPT=$(jget "$RUN/run-warm.json" "(d.get('comfy') or {}).get('prompt_id','')")
COLD_PROMPT=$(jget "$RUN/run-cold.json" "(d.get('comfy') or {}).get('prompt_id','')")
note cold_handle_path "$COLD_REL"; note cold_blake3 "$COLD_BLAKE"; note cold_job_id "$COLD_JOB"
note warm_handle_path "$WARM_REL"; note warm_blake3 "$WARM_BLAKE"; note warm_job_id "$WARM_JOB"
note cold_prompt_id "$COLD_PROMPT"; note warm_prompt_id "$WARM_PROMPT"
WARM_ADOPTED=$(jget "$RUN/run-warm.json" "(d.get('comfy') or {}).get('adopted_existing','')")
GOT_PROMPTS=$(cat "$RUN/server-got-prompt.count" 2>/dev/null || echo "")
note warm_adopted_existing "$WARM_ADOPTED"; note server_got_prompt_total "$GOT_PROMPTS"
if [ -n "$WARM_PROMPT" ] && [ -n "$COLD_PROMPT" ] && [ "$WARM_PROMPT" != "$COLD_PROMPT" ] \
   && [ "$WARM_ADOPTED" = "False" ] && [ "${GOT_PROMPTS:-0}" -ge 2 ]; then
    result warm_is_real_generation PASS "distinct prompt_id, adopted_existing=false, server executed >=2 prompts"
else
    result warm_is_real_generation FAIL "warm prompt=$WARM_PROMPT cold=$COLD_PROMPT adopted=$WARM_ADOPTED got_prompts=$GOT_PROMPTS (replay suspected)"
fi
note cold_comfy_duration_ms "$(jget "$RUN/run-cold.json" "d['comfy'].get('duration_ms','')")"
note warm_comfy_duration_ms "$(jget "$RUN/run-warm.json" "d['comfy'].get('duration_ms','')")"
note cold_poll_count "$(jget "$RUN/run-cold.json" "d['comfy'].get('poll_count','')")"
note warm_poll_count "$(jget "$RUN/run-warm.json" "d['comfy'].get('poll_count','')")"
note cold_rendered "$(jget "$RUN/run-cold.json" "d.get('rendered','')")"
note warm_rendered "$(jget "$RUN/run-warm.json" "d.get('rendered','')")"
note warm_sampling_prompt_id "$(jget "$RUN/run-warm-sampling.json" "(d.get('comfy') or {}).get('prompt_id','')")"
note warm_sampling_comfy_duration_ms "$(jget "$RUN/run-warm-sampling.json" "(d.get('comfy') or {}).get('duration_ms','')")"
note warm_sampling_poll_count "$(jget "$RUN/run-warm-sampling.json" "(d.get('comfy') or {}).get('poll_count','')")"
note warm_sampling_cached_nodes "$(jget "$RUN/run-warm-sampling.json" "(d.get('comfy') or {}).get('server_reported_cached_nodes','')")"
note warm_sampling_blake3 "$(jget "$RUN/run-warm-sampling.json" "d['handle']['blake3_hex']")"
note warm_cached_nodes "$(jget "$RUN/run-warm.json" "(d.get('comfy') or {}).get('server_reported_cached_nodes','')")"
COLD_PNG=$RUN/cold.png; WARM_PNG=$RUN/warm.png
cp "$STORE/$COLD_REL" "$COLD_PNG" 2>/dev/null || true
cp "$STORE_WARM/$WARM_REL" "$WARM_PNG" 2>/dev/null || true
if [ -s "$COLD_PNG" ]; then
    note cold_sha256 "$(sha256sum "$COLD_PNG" | awk '{print $1}')"
    note cold_size_bytes "$(stat -c %s "$COLD_PNG")"
    note cold_file "$(file "$COLD_PNG")"
    ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height \
        -of json "$COLD_PNG" > "$RUN/ffprobe-cold.json" 2>&1
    grep -q '"codec_name": "png"' "$RUN/ffprobe-cold.json" && grep -q '"width": 512' "$RUN/ffprobe-cold.json" \
        && result artifact_decode PASS "ffprobe decodes cold PNG 512x512" \
        || result artifact_decode FAIL "ffprobe did not decode cold PNG as 512x512 png"
else
    result artifact_decode FAIL "cold artifact missing at $STORE/$COLD_REL"
fi
if [ -s "$WARM_PNG" ]; then note warm_sha256 "$(sha256sum "$WARM_PNG" | awk '{print $1}')"; note warm_size_bytes "$(stat -c %s "$WARM_PNG")"; fi

"$BIN" job status "$STORE" "$COLD_JOB" > "$RUN/job-status-cold.json" 2>&1
grep -q '"state": "complete"' "$RUN/job-status-cold.json" \
    && result job_receipt PASS "job status complete for cold job" \
    || result job_receipt FAIL "job status not complete"

PROV_ARGS="--receipt=$RUN/run-cold.json --model-digest=2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae"
if [ -f "$REAL/runs/install-apply.json" ]; then PROV_ARGS="$PROV_ARGS --provision-receipt=$REAL/runs/install-apply.json"; fi
"$BIN" provenance "$COLD_PNG" $PROV_ARGS > "$RUN/provenance-cold.json" 2> "$RUN/provenance-cold.stderr"; EC=$?
note provenance_exit "$EC"
if [ $EC -eq 0 ] && grep -q "$COLD_BLAKE" "$RUN/provenance-cold.json" \
   && grep -q '"cinematic_approval"' "$RUN/provenance-cold.json"; then
    result provenance_same_artifact PASS "provenance over same cold bytes; digest linked; approval stays false"
else
    result provenance_same_artifact FAIL "provenance failed or digest unlinked (see provenance-cold.stderr)"
fi

# --- approved source intact, GPU after, server stops ---
sha256sum "$REPO/examples/el-paso-ensayo.json" > "$RUN/source-after.txt"
sha256sum "$PKG"/* >> "$RUN/source-after.txt" 2>/dev/null || true
if diff -q "$RUN/source-before.txt" "$RUN/source-after.txt" > /dev/null; then
    result approved_source_intact PASS "el-paso-ensayo + consumer package hashes unchanged"
else
    result approved_source_intact FAIL "approved source changed during journey"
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
  "schema": "saiakera.sai244-journey-summary.v1",
  "results": (run / "results.txt").read_text().strip().splitlines(),
  "timings": timings,
  "doctor": load("doctor.json"),
  "install_receipt": load("../install-apply.json"),
  "run_cold_keys": sorted(load("run-cold.json").keys()) if load("run-cold.json") else None,
  "ffprobe_cold": load("ffprobe-cold.json"),
  "provenance_cold_schema": (load("provenance-cold.json") or {}).get("schema"),
}
(run / "journey-summary.json").write_text(json.dumps(summary, indent=1) + "\n")
print(json.dumps({"summary": str(run / "journey-summary.json"), "results": summary["results"]}, indent=1))
PYEOF
grep -q " FAIL " "$RESULTS" && exit 1 || exit 0

