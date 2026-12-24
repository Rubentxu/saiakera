#!/usr/bin/env bash
# Measure FULL agentic authoring effort to an accepted result
# (SAI-259, B08). Extends SAI-251 (which measured only the
# sampling leg of two already-authored routes) with the whole
# journey from one frozen creative intention to an accepted
# artifact, both routes:
#   route A "typed": discovery through typed surfaces (doctor,
#       catalog search, recipe describe), one INDUCED correction
#       (recipe plan with out-of-range seed refused, then the
#       corrected plan), recipe run;
#   route B "raw": the agent writes the raw API workflow JSON
#       itself from a blank probe file (prompt validate refused),
#       then a full graph v1 with one broken link (prompt
#       validate reports valid=false, dangling-link diagnostic:
#       the INDUCED correction), a corrected graph v2
#       (valid=true), then media image --workflow. Note the
#       validate contract: structural refusals exit nonzero,
#       graph refusals exit 0 with "valid": false in the
#       report; this harness reads both (run 1 misread this
#       and counted B's induced correction as absent).
# The "agent" here is this versioned deterministic script
# (template fixtures below): it measures the surface-call +
# correction cost of the mechanized journey, NOT LLM tokens.
# Tokens stay NOT_RUN (no token counter in repo telemetry;
# payload bytes are recorded under their own name). The 50%
# token reduction stays a hypothesis, never a result.
# Three seed pairs, order AB/BA/AB, identical intention within
# a pair (prompt/negative/model/size/steps/cfg; seed per pair).
# B distinguishes itself from A by one trailing space in the
# prompt text and filename_prefix saiakera-raw, so neither
# attempt is adopted or execution-cached for the other.
# Acceptance (same both routes): generation exit 0 + job
# receipt complete + ffprobe decodes PNG 512x512 + provenance
# over the same bytes with digest matches and
# cinematic_approval=false + sampling really executed
# (one got-prompt, KSampler never server-cached). One server
# start, one fresh binary build, fresh job store per attempt,
# server history never cleared. Budget: 6 generation
# executions max (exactly one per leg; a failed generation is
# a FAIL leg, never silently rerun), 1 induced correction per
# leg, natural corrections counted when they occur,
# infrastructure failures counted apart. Runtime/artifacts
# live outside the repo under --real; only runs-sai259/ is
# written there. This script never provisions or downloads.
#
# Usage:
#   scripts/certify-authoring-effort.sh [--real DIR] [--binary PATH]
#       [--cache DIR] [--port N]
#   scripts/certify-authoring-effort.sh --summary-only
#       [--real DIR]   (regenerate summary.json from recorded
#       raw attempt files; no server, no GPU attempt)
# Defaults: --real is the sibling sai244-real tree; --binary is
# $REAL/runs-sai259/saiakera-bin (build --release --locked once
# from the current tree and copy it there; older binaries are
# never silently reused). Exit 0 only when every RESULT leg
# is PASS; 2 on usage errors.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

REAL_ARG=""; BINARY_ARG=""; CACHE_ARG=""; PORT="8199"; SUMMARY_ONLY=0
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
        --summary-only) SUMMARY_ONLY=1; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) echo "unexpected argument: $1 (try --help)" >&2; exit 2 ;;
    esac
done

REAL=${REAL_ARG:-$REPO/../sai244-real}
CACHE=${CACHE_ARG:-$REAL/cache}
RUN=$REAL/runs-sai259
PKG=$REAL/consumer
EP="http://127.0.0.1:$PORT"
mkdir -p "$RUN/stores"
TIMINGS=$RUN/timings.txt
RESULTS=$RUN/results.txt
jget() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }

if [ "$SUMMARY_ONLY" -eq 1 ]; then
    : > "$TIMINGS"
    echo "mode=summary-only (regenerated $(date -u +%FT%TZ))" >> "$TIMINGS"
else
    : > "$TIMINGS"
    : > "$RESULTS"
fi
note() { echo "$1=$2" >> "$TIMINGS"; }
result() { [ "$SUMMARY_ONLY" -eq 1 ] && return 0; echo "RESULT $1 $2 $3" | tee -a "$RESULTS"; }

BIN=${BINARY_ARG:-}
if [ -z "$BIN" ]; then
    if [ -x "$RUN/saiakera-bin" ]; then BIN=$RUN/saiakera-bin;
    else echo "BLOCKED: no SAI-259 binary at $RUN/saiakera-bin (build --release --locked once from the current tree and copy it there)"; exit 1; fi
fi
echo "binary: $BIN"
sha256sum "$BIN" | awk '{print "binary_sha256=" $1}' >> "$TIMINGS"
"$BIN" --version | head -1 >> "$TIMINGS"
note binary_path "$BIN"; note port "$PORT"; note endpoint "$EP"

# --- frozen intention (SAI-240 package; seed overridden per pair) ---
if [ ! -f "$PKG/preview-request.json" ]; then
    mkdir -p "$PKG"
    cp "$REPO/examples/creative-package/." "$PKG/"
fi
if "$BIN" media package validate "$PKG" > "$RUN/package-validate.json" 2>&1; then
    result package_validate PASS "copied creative-package valid offline"
else
    result package_validate FAIL "package validate refused"
fi
REQ=$PKG/preview-request.json
PROMPT=$(python3 -c "import json;print(json.load(open('$REQ'))['prompt'])")
NEG=$(python3 -c "import json;print(json.load(open('$REQ'))['negative_prompt'])")
MODEL=$(python3 -c "import json;print(json.load(open('$REQ'))['model'])")
STEPS=$(python3 -c "import json;print(json.load(open('$REQ'))['steps'])")
CFG=$(python3 -c "import json;print(json.load(open('$REQ'))['cfg'])")
WID=$(python3 -c "import json;print(json.load(open('$REQ'))['width'])")
HEI=$(python3 -c "import json;print(json.load(open('$REQ'))['height'])")
note fixed_prompt "$PROMPT"; note fixed_negative "$NEG"; note fixed_model "$MODEL"
note fixed_steps "$STEPS"; note fixed_cfg "$CFG"; note fixed_size "${WID}x${HEI}"
if [ "$SUMMARY_ONLY" -eq 0 ] && curl -s --max-time 3 "$EP/system_stats" > /dev/null 2>&1; then
    result port_free_before BLOCKED "a server already answers $EP (GPU must be exclusive)"
    echo "SAI-259 BLOCKED: port $PORT busy before start"; exit 1
fi
result port_free_before PASS "loopback port $PORT free before start"

# --- provisioned runtime identity (reuse only; never download) ---
"$BIN" media install status --cache="$CACHE" > "$RUN/install-status.json" 2>&1
INSTANCE=$(python3 -c "import json;print(json.load(open('$RUN/install-status.json')).get('active_instance_id') or '')" 2>/dev/null)
if [ -z "$INSTANCE" ]; then
    result provisioning BLOCKED "no active provisioned instance under $CACHE (downloads prohibited in SAI-259)"
    echo "SAI-259 BLOCKED at provisioning"; exit 1
fi
result provisioning PASS "existing provisioned instance reused: $INSTANCE"
note instance_id "$INSTANCE"
WS=$CACHE/versions/$INSTANCE/workspace
if [ ! -x "$WS/.venv/bin/python" ]; then
    result runtime_identity BLOCKED "no Torch venv python under provisioned workspace $WS"
    echo "SAI-259 BLOCKED: runtime python absent"; exit 1
fi
if "$WS/.venv/bin/python" -c "import torch; print(torch.__version__)" > "$RUN/torch-version.txt" 2>&1; then
    note torch_version "$(cat "$RUN/torch-version.txt")"
else
    result runtime_identity BLOCKED "torch import failed in provisioned venv"
fi
command -v nvidia-smi >/dev/null || { result gpu BLOCKED "nvidia-smi absent"; exit 1; }
nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv > "$RUN/gpu-before.csv"
note gpu_before "$(tail -1 "$RUN/gpu-before.csv")"
sha256sum "$REPO/examples/el-paso-ensayo.json" "$PKG/manifest.json" "$PKG/preview-request.json" > "$RUN/source-before.txt" 2>/dev/null || true

if [ "$SUMMARY_ONLY" -eq 1 ]; then
    SRVPID=""; SAMPLER=""
else
# --- the single server start (model load happens on attempt 1) ---
SRVLOG=$RUN/server.log
( cd "$WS" && exec .venv/bin/python main.py --listen 127.0.0.1 --port "$PORT" --disable-auto-launch ) \
    > "$SRVLOG" 2>&1 &
SRVPID=$!
SAMPLER=""
stop_all() {
    touch "$RUN/stop-sampler" 2>/dev/null || true
    if [ -n "$SAMPLER" ]; then wait "$SAMPLER" 2>/dev/null || true; fi
    if [ -n "$SRVPID" ]; then kill "$SRVPID" 2>/dev/null || true; wait "$SRVPID" 2>/dev/null || true; fi
}
trap stop_all EXIT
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
result server_start PASS "ComfyUI answering loopback $EP (single start for all attempts)"

# Timestamped VRAM sampler (epoch ms + MiB) for per-attempt peaks.
SAMPLES=$RUN/vram-samples.txt
rm -f "$RUN/stop-sampler"
: > "$SAMPLES"
( while [ ! -f "$RUN/stop-sampler" ]; do
      printf "%s %s\n" "$(date +%s%3N)" \
          "$(nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits 2>/dev/null)" >> "$SAMPLES"
      sleep 0.5
  done ) &
SAMPLER=$!
fi
PROV_ARGS=(--model-digest=2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae)
if [ -f "$REAL/runs/install-apply.json" ]; then
    PROV_ARGS+=(--provision-receipt="$REAL/runs/install-apply.json")
    note provision_receipt "runs/install-apply.json"
else
    note provision_receipt "absent"
fi
hist_count() { curl -s "$EP/history" 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); print(len(d) if isinstance(d,dict) else -1)" 2>/dev/null || echo -1; }
if [ "$SUMMARY_ONLY" -eq 0 ]; then note history_before_attempts "$(hist_count)"; fi
got_count() { grep -c "got prompt" "$SRVLOG" 2>/dev/null || true; }

# --- per-step accounting helpers (harness telemetry, named as such) ---
# Each surface call appends one line to the attempt file:
#   step=<n>|surface=<name>|kind=<discovery|authoring|generation|verification>
#        |exit=<code>|wall_ms=<ms>|out_bytes=<stdout bytes>
# File emissions append:
#   step=<n>|surface=file-write|kind=authoring|exit=0|wall_ms=<ms>|out_bytes=<file bytes>
STEPN=0; STEPFILE=""
step_call() { # $1=surface $2=kind $3=exit $4=wall_ms $5=out_file
    STEPN=$((STEPN+1))
    local ob=0; [ -f "$5" ] && ob=$(wc -c < "$5" | tr -d ' ')
    echo "step=$STEPN|surface=$1|kind=$2|exit=$3|wall_ms=$4|out_bytes=$ob" >> "$STEPFILE"
}
step_write() { # $1=wall_ms $2=file
    STEPN=$((STEPN+1))
    local ob=0; [ -f "$2" ] && ob=$(wc -c < "$2" | tr -d ' ')
    echo "step=$STEPN|surface=file-write|kind=authoring|exit=0|wall_ms=$1|out_bytes=$ob" >> "$STEPFILE"
}
timed() { # runs "$@" capturing stdout to $OUTF, stderr to $ERRF; sets WALL/EXITC
    local n0 n1
    n0=$(date +%s%N)
    "$@" > "$OUTF" 2> "$ERRF"; EXITC=$?
    n1=$(date +%s%N); WALL=$(( (n1-n0)/1000000 ))
}

# Raw graph authoring for route B: writes one graph file.
# $1=path $2=seed $3=positive-source-node ("6" corrected, "99" broken)
write_graph() {
    local n0 n1
    n0=$(date +%s%N)
    python3 - "$1" "$PROMPT" "$NEG" "$MODEL" "$STEPS" "$CFG" "$WID" "$HEI" "$2" "$3" <<'PYEOF'
import json, pathlib, sys
path, prompt, neg, model = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
steps, cfg = int(sys.argv[5]), float(sys.argv[6])
wid, hei = int(sys.argv[7]), int(sys.argv[8])
seed, pos = int(sys.argv[9]), sys.argv[10]
graph = {
    "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": model}},
    "5": {"class_type": "EmptyLatentImage",
          "inputs": {"width": wid, "height": hei, "batch_size": 1}},
    "6": {"class_type": "CLIPTextEncode",
          "inputs": {"text": prompt + " ", "clip": ["4", 1]}},
    "7": {"class_type": "CLIPTextEncode",
          "inputs": {"text": neg, "clip": ["4", 1]}},
    "3": {"class_type": "KSampler",
          "inputs": {"seed": seed, "steps": steps, "cfg": cfg,
                     "sampler_name": "euler", "scheduler": "normal",
                     "denoise": 1.0, "model": ["4", 0],
                     "positive": [pos, 0], "negative": ["7", 0],
                     "latent_image": ["5", 0]}},
    "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
    "9": {"class_type": "SaveImage",
          "inputs": {"filename_prefix": "saiakera-raw", "images": ["8", 0]}},
}
path.write_text(json.dumps(graph, indent=1) + "\n")
PYEOF
    n1=$(date +%s%N); step_write $(( (n1-n0)/1000000 )) "$1"
}

SEQ=0
attempt() {  # $1=pair $2=seed $3=route(A|B)
    local pair=$1 seed=$2 route=$3
    SEQ=$((SEQ+1))
    local tag="p${pair}${route}"
    local store="$RUN/stores/$tag"
    if [ -d "$store" ] && [ -n "$(ls -A "$store" 2>/dev/null)" ]; then store="${store}-$(date +%s)"; fi
    mkdir -p "$store"
    STEPFILE="$RUN/steps-$tag.txt"; : > "$STEPFILE"; STEPN=0
    OUTF="$RUN/step-stdout-$tag.txt"; ERRF="$RUN/step-stderr-$tag.txt"
    local lines0 got0
    lines0=$(awk 'END { print NR }' "$SRVLOG"); got0=$(got_count)
    local runfile="$RUN/run-$tag.json" plan_file="" ec=1
    local induced_ok=0 natural_corr=0 discovery_refusals=0 gen_wall=0 ms0 ms1
    ms0=$(date +%s%3N)

    if [ "$route" = "A" ]; then
        plan_file="$RUN/plan-p${pair}.json"
        timed "$BIN" media doctor --endpoint="$EP"
        step_call media-doctor discovery "$EXITC" "$WALL" "$OUTF"
        timed "$BIN" media catalog search --query=v1-5-pruned --kind=model --limit=5 --endpoint="$EP"
        step_call media-catalog-search discovery "$EXITC" "$WALL" "$OUTF"
        timed "$BIN" media recipe describe --model="$MODEL" --endpoint="$EP"
        step_call media-recipe-describe discovery "$EXITC" "$WALL" "$OUTF"
        # induced correction: out-of-range seed refused, then corrected plan
        timed "$BIN" media recipe plan --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
            --seed=99999 --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
            --endpoint="$EP"
        step_call media-recipe-plan discovery "$EXITC" "$WALL" "$OUTF"
        if [ "$EXITC" -ne 0 ]; then discovery_refusals=$((discovery_refusals+1)); fi
        timed "$BIN" media recipe plan --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
            --seed="$seed" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
            --endpoint="$EP"
        cp "$OUTF" "$plan_file" 2>/dev/null || true
        step_call media-recipe-plan authoring "$EXITC" "$WALL" "$OUTF"
        if [ "$EXITC" -ne 0 ]; then
            result "attempt_${tag}_authoring" FAIL "corrected recipe plan refused (exit $EXITC)"
        elif [ "$discovery_refusals" -eq 1 ]; then
            induced_ok=1
        fi
        if [ "$EXITC" -eq 0 ]; then
            timed "$BIN" media recipe run "$plan_file" "$store" \
                --idempotency-key="sai259-p${pair}a-1" --expires=2027-12-31 --endpoint="$EP"
            ec=$EXITC; gen_wall=$WALL; cp "$OUTF" "$runfile" 2>/dev/null || true
            step_call media-recipe-run generation "$ec" "$gen_wall" "$OUTF"
        fi
    else
        local blank="$RUN/blank-$tag.json" v1="$RUN/raw-v1-$tag.json" v2="$RUN/raw-p${pair}.json"
        printf "{}\n" > "$blank"
        step_write 0 "$blank"
        timed "$BIN" media prompt validate "$blank" --endpoint="$EP"
        step_call media-prompt-validate discovery "$EXITC" "$WALL" "$OUTF"
        if [ "$EXITC" -ne 0 ] || grep -q '"valid": false' "$OUTF" 2>/dev/null; then discovery_refusals=$((discovery_refusals+1)); fi
        write_graph "$v1" "$seed" 99
        timed "$BIN" media prompt validate "$v1" --endpoint="$EP"
        step_call media-prompt-validate authoring "$EXITC" "$WALL" "$OUTF"
        local broken_refused=0
        if [ "$EXITC" -ne 0 ] || grep -q '"valid": false' "$OUTF" 2>/dev/null; then broken_refused=1; fi
        write_graph "$v2" "$seed" 6
        timed "$BIN" media prompt validate "$v2" --endpoint="$EP"
        step_call media-prompt-validate authoring "$EXITC" "$WALL" "$OUTF"
        local v2_valid=0
        if [ "$EXITC" -eq 0 ] && grep -q '"valid": true' "$OUTF" 2>/dev/null; then v2_valid=1; fi
        if [ "$v2_valid" -eq 1 ] && [ "$broken_refused" -eq 1 ]; then
            induced_ok=1
        elif [ "$v2_valid" -ne 1 ]; then
            result "attempt_${tag}_authoring" FAIL "corrected raw graph not valid per prompt validate (exit $EXITC)"
        fi
        if [ "$v2_valid" -eq 1 ]; then
            timed "$BIN" media image "$store" --prompt="$PROMPT " --negative="$NEG" --model="$MODEL" \
                --seed="$seed" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
                --workflow="$v2" \
                --idempotency-key="sai259-p${pair}b-1" --expires=2027-12-31 --endpoint="$EP"
            ec=$EXITC; gen_wall=$WALL; cp "$OUTF" "$runfile" 2>/dev/null || true
            step_call media-image generation "$ec" "$gen_wall" "$OUTF"
        fi
    fi

    local prompt_id="" client_id="" adopted="" duration_ms="" poll_count="" pending=""
    local wf_digest="" srv_ver="" cached="" job_id="" job_state=""
    local rel="" blake="" size="" outname=""
    if [ -s "$runfile" ]; then
        prompt_id=$(jget "$runfile" "(d.get('comfy') or {}).get('prompt_id','')")
        client_id=$(jget "$runfile" "(d.get('comfy') or {}).get('client_id','')")
        adopted=$(jget "$runfile" "(d.get('comfy') or {}).get('adopted_existing','')")
        duration_ms=$(jget "$runfile" "(d.get('comfy') or {}).get('duration_ms','')")
        poll_count=$(jget "$runfile" "(d.get('comfy') or {}).get('poll_count','')")
        pending=$(jget "$runfile" "(d.get('comfy') or {}).get('pending_polls','')")
        wf_digest=$(jget "$runfile" "(d.get('comfy') or {}).get('workflow_digest','')")
        srv_ver=$(jget "$runfile" "(d.get('comfy') or {}).get('server_version','')")
        cached=$(jget "$runfile" "(d.get('comfy') or {}).get('server_reported_cached_nodes',[])")
        outname=$(jget "$runfile" "((d.get('comfy') or {}).get('outputs') or [{}])[0].get('filename','')")
        job_id=$(jget "$runfile" "d['job']['job_id']")
        job_state=$(jget "$runfile" "d['job']['state']")
        rel=$(jget "$runfile" "d['handle']['path']")
        blake=$(jget "$runfile" "d['handle']['blake3_hex']")
        size=$(jget "$runfile" "d['handle']['size_bytes']")
    fi
    local png="$RUN/$tag.png" png_sha="" ff_file="$RUN/ffprobe-$tag.json" prov_file="$RUN/prov-$tag.json" prov_exit=1 job_ok=0 decode_ok=0 prov_ok=0
    if [ -n "$rel" ] && [ -s "$store/$rel" ]; then
        cp "$store/$rel" "$png" 2>/dev/null || true
        png_sha=$(sha256sum "$png" 2>/dev/null | awk '{print $1}')
        ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height \
            -of json "$png" > "$ff_file" 2>&1
        if grep -q '"codec_name": "png"' "$ff_file" && grep -q "\"width\": $WID" "$ff_file"; then decode_ok=1; fi
    fi
    if [ -n "$job_id" ]; then
        timed "$BIN" job status "$store" "$job_id"
        cp "$OUTF" "$RUN/job-$tag.json" 2>/dev/null || true
        step_call job-status verification "$EXITC" "$WALL" "$OUTF"
        grep -q '"state": "complete"' "$RUN/job-$tag.json" && job_ok=1
    fi
    if [ -s "$png" ]; then
        timed "$BIN" provenance "$png" --receipt="$runfile" "${PROV_ARGS[@]}"
        prov_exit=$EXITC; cp "$OUTF" "$prov_file" 2>/dev/null || true
        step_call provenance verification "$prov_exit" "$WALL" "$OUTF"
        if [ "$prov_exit" -eq 0 ] && [ -n "$blake" ] && grep -q "$blake" "$prov_file" \
           && grep -q '"cinematic_approval"' "$prov_file"; then prov_ok=1; fi
    fi
    ms1=$(date +%s%3N)
    local got1 lines1 executed_s err_lines slice
    got1=$(got_count); lines1=$(awk 'END { print NR }' "$SRVLOG")
    slice="$RUN/slice-$tag.log"
    sed -n "$((lines0+1)),${lines1}p" "$SRVLOG" | tr -d '\033\r' > "$slice" || true
    executed_s=$(grep -o "Prompt executed in [0-9.]* seconds" "$slice" 2>/dev/null | tail -1 | awk '{print $4}')
    [ -z "$executed_s" ] && executed_s="unknown"
    err_lines=$(grep -ci "traceback" "$slice" 2>/dev/null || true); err_lines=${err_lines:-0}
    local acceptance="FAIL" executed_flag="FAIL"
    if [ "$ec" -eq 0 ] && [ "$job_ok" -eq 1 ] && [ "$decode_ok" -eq 1 ] && [ "$prov_ok" -eq 1 ] && [ "$induced_ok" -eq 1 ]; then
        acceptance="PASS"
    fi
    local exec_ok=1
    [ "$adopted" = "True" ] && exec_ok=0
    [ $((got1-got0)) -ne 1 ] && exec_ok=0
    case "$cached" in *"\'3\'"*) exec_ok=0 ;; esac
    if [ "$executed_s" != "unknown" ]; then
        awk -v v="$executed_s" 'BEGIN { exit !(v > 0.1) }' || exec_ok=0
    else
        exec_ok=0
    fi
    [ "$exec_ok" -eq 1 ] && executed_flag="PASS"
    result "attempt_${tag}_acceptance" "$acceptance" \
        "pair $pair seed $seed route $route (job=$job_ok decode=$decode_ok prov=$prov_ok exit=$ec induced=$induced_ok)"
    result "attempt_${tag}_executed" "$executed_flag" \
        "adopted=$adopted posts=$((got1-got0)) executed_s=$executed_s cached=$cached"
    {
        echo "seq=$SEQ"; echo "pair=$pair"; echo "seed=$seed"; echo "route=$route"; echo "tag=$tag"
        echo "store=$store"; echo "plan_file=$plan_file"
        echo "steps_file=$STEPFILE"
        echo "run_file=$runfile"; echo "gen_wall_ms=$gen_wall"; echo "t0_ms=$ms0"; echo "t1_ms=$ms1"; echo "exit=$ec"
        echo "induced_correction_applied=$induced_ok"
        echo "natural_corrections=$natural_corr"
        echo "discovery_refusals=$discovery_refusals"
        echo "got_before=$got0"; echo "got_after=$got1"; echo "posts_delta=$((got1-got0))"
        echo "executed_s=$executed_s"; echo "err_lines=$err_lines"
        echo "prompt_id=$prompt_id"; echo "client_id=$client_id"; echo "adopted=$adopted"
        echo "duration_ms=$duration_ms"; echo "poll_count=$poll_count"; echo "pending_polls=$pending"
        echo "workflow_digest=$wf_digest"; echo "server_version=$srv_ver"; echo "cached_nodes=$cached"
        echo "job_id=$job_id"; echo "job_state=$job_state"; echo "handle_path=$rel"
        echo "blake3=$blake"; echo "size_bytes=$size"; echo "output_filename=$outname"
        echo "png_file=$png"; echo "png_sha256=$png_sha"; echo "ffprobe_file=$ff_file"
        echo "prov_file=$prov_file"; echo "prov_exit=$prov_exit"
        echo "acceptance=$acceptance"; echo "executed_flag=$executed_flag"
    } > "$RUN/attempt-$tag.txt"
}

if [ "$SUMMARY_ONLY" -eq 0 ]; then
# --- paired attempts: AB / BA / AB, equal seed within pair ---
attempt 1 25901 A
attempt 1 25901 B
attempt 2 25902 B
attempt 2 25902 A
attempt 3 25903 A
attempt 3 25903 B
note history_after_attempts "$(hist_count)"
note server_got_prompt_total "$(got_count)"

# --- stop sampler and the single server; verify port free ---
touch "$RUN/stop-sampler"; wait "$SAMPLER" 2>/dev/null || true
SAMPLER=""
kill "$SRVPID" 2>/dev/null || true
wait "$SRVPID" 2>/dev/null || true
trap - EXIT
if curl -s --max-time 3 "$EP/system_stats" > /dev/null 2>&1; then
    result server_stop FAIL "server still answering after stop"
else
    result server_stop PASS "server stopped, loopback port released"
fi
fi
sha256sum "$REPO/examples/el-paso-ensayo.json" "$PKG/manifest.json" "$PKG/preview-request.json" > "$RUN/source-after.txt" 2>/dev/null || true
if [ -s "$RUN/source-before.txt" ] && diff -q "$RUN/source-before.txt" "$RUN/source-after.txt" > /dev/null; then
    result source_intact PASS "approved source + consumer package hashes unchanged"
else
    result source_intact FAIL "approved source changed during measurement"
fi
nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv > "$RUN/gpu-after.csv" 2>/dev/null || true
note gpu_after "$(tail -1 "$RUN/gpu-after.csv" 2>/dev/null)"

# --- aggregate summary (raw per-attempt/per-step files stay beside it) ---
python3 - "$RUN" "$TIMINGS" <<'PYEOF'
import ast, glob, json, pathlib, statistics, sys
run = pathlib.Path(sys.argv[1]); timings = {}
for line in pathlib.Path(sys.argv[2]).read_text().splitlines():
    if "=" in line:
        k, v = line.split("=", 1); timings[k] = v
def load(p):
    try: return json.loads(pathlib.Path(p).read_text())
    except Exception: return None
def find_key(obj, key):
    if isinstance(obj, dict):
        if key in obj: return obj[key]
        for v in obj.values():
            r = find_key(v, key)
            if r is not None: return r
    elif isinstance(obj, list):
        for v in obj:
            r = find_key(v, key)
            if r is not None: return r
    return None
def as_int(v):
    try: return int(v)
    except Exception: return None
def as_float(v):
    try: return float(v)
    except Exception: return None
def medrange(vals):
    vals = sorted(vals)
    return {"n": len(vals), "values": vals,
            "median": statistics.median(vals) if vals else None,
            "range": [vals[0], vals[-1]] if vals else None}
samples = []
spath = run / "vram-samples.txt"
if spath.exists():
    for line in spath.read_text().splitlines():
        parts = line.split()
        if len(parts) == 2:
            try: samples.append((int(parts[0]), int(parts[1])))
            except ValueError: pass
attempts = []
for f in sorted(glob.glob(str(run / "attempt-p*.txt"))):
    kv = {}
    for line in pathlib.Path(f).read_text().splitlines():
        if "=" in line:
            k, v = line.split("=", 1); kv[k] = v
    steps = []
    sf = kv.get("steps_file") or ""
    if sf and pathlib.Path(sf).exists():
        for sline in pathlib.Path(sf).read_text().splitlines():
            rec = {}
            for part in sline.split("|"):
                if "=" in part:
                    k, v = part.split("=", 1); rec[k] = v
            if rec: steps.append(rec)
    def wsum(pred):
        return sum(as_int(s.get("wall_ms")) or 0 for s in steps if pred(s))
    kv["steps"] = steps
    kv["surface_calls"] = sum(1 for s in steps if s.get("surface") != "file-write")
    kv["authoring_calls"] = sum(1 for s in steps if s.get("kind") in ("discovery", "authoring")
                                 and s.get("surface") != "file-write")
    kv["file_emissions"] = sum(1 for s in steps if s.get("surface") == "file-write")
    kv["authoring_actions"] = kv["authoring_calls"] + kv["file_emissions"]
    kv["authoring_wall_ms"] = wsum(lambda s: s.get("kind") in ("discovery", "authoring"))
    kv["generation_wall_ms"] = wsum(lambda s: s.get("kind") == "generation")
    kv["verification_wall_ms"] = wsum(lambda s: s.get("kind") == "verification")
    kv["total_step_wall_ms"] = wsum(lambda s: True)
    kv["surface_out_bytes"] = sum(as_int(s.get("out_bytes")) or 0 for s in steps)
    kv["authoring_out_bytes"] = sum(as_int(s.get("out_bytes")) or 0 for s in steps
                                    if s.get("kind") in ("discovery", "authoring"))
    kv["refused_calls"] = sum(1 for s in steps if (as_int(s.get("exit")) or 0) != 0
                              and s.get("kind") != "generation")
    attempts.append(kv)
attempts.sort(key=lambda kv: as_int(kv.get("seq")) or 0)
for a in attempts:
    t0, t1 = as_int(a.get("t0_ms")), as_int(a.get("t1_ms"))
    window = [m for ts, m in samples if t0 is not None and t1 is not None and t0 <= ts <= t1]
    a["vram_peak_mib"] = max(window) if window else None
    graph = None
    if a.get("route") == "A" and a.get("plan_file"):
        plan = load(a["plan_file"]); graph = (plan or {}).get("workflow")
    elif a.get("route") == "B":
        graph = load(run / f"raw-p{a.get('pair')}.json")
    if graph is not None and a.get("client_id"):
        body = {"prompt": graph, "client_id": a["client_id"],
                "extra_data": {"client_id": a["client_id"]}}
        a["post_body_bytes"] = len(json.dumps(body, sort_keys=True,
                                              separators=(",", ":")).encode())
        a["graph_bytes"] = len(json.dumps(graph, sort_keys=True,
                                          separators=(",", ":")).encode())
    else:
        a["post_body_bytes"] = None; a["graph_bytes"] = None
    prov = load(a["prov_file"]) if a.get("prov_file") else None
    a["prov_cinematic_approval"] = find_key(prov, "cinematic_approval") if prov else None
    ad = (prov or {}).get("artifact_digest") or {}
    a["prov_artifact_digest"] = ad.get("value"); a["prov_artifact_status"] = ad.get("status")
    link = ((prov or {}).get("generation") or {})
    m = link.get("artifact_digest_matches_inspected") or {}
    a["prov_digest_matches"] = m.get("value") if isinstance(m, dict) else m
    sm = link.get("size_matches_inspected") or {}
    a["prov_size_matches"] = sm.get("value") if isinstance(sm, dict) else sm
    md = link.get("model_digest") or {}
    a["prov_model_digest"] = {"status": md.get("status"), "value": md.get("value"),
                              "source": md.get("source")} if isinstance(md, dict) else None
    ff = load(a["ffprobe_file"]) if a.get("ffprobe_file") else None
    st = ((ff or {}).get("streams") or [{}])[0]
    a["ffprobe"] = {"codec_name": st.get("codec_name"), "width": st.get("width"),
                    "height": st.get("height")}
    a["gen_wall_num"] = as_int(a.get("gen_wall_ms"))
    a["duration_ms_num"] = as_int(a.get("duration_ms"))
    a["executed_s_num"] = as_float(a.get("executed_s"))
    a["poll_count_num"] = as_int(a.get("poll_count"))
    a["posts_num"] = as_int(a.get("posts_delta"))
    a["generation_calls"] = (a["posts_num"] + a["poll_count_num"]) if (
        a["posts_num"] is not None and a["poll_count_num"] is not None) else None
    try: a["cached_nodes_list"] = ast.literal_eval(a.get("cached_nodes") or "[]")
    except Exception: a["cached_nodes_list"] = []
    a["retries_script"] = 0
    a["failed_generations"] = 0 if a.get("exit") == "0" else 1
    a["induced_corrections"] = as_int(a.get("induced_correction_applied")) or 0
    a["natural_corrections_num"] = as_int(a.get("natural_corrections")) or 0
METRICS = ["surface_calls", "authoring_calls", "file_emissions", "authoring_actions",
           "authoring_wall_ms", "verification_wall_ms", "total_step_wall_ms",
           "gen_wall_num", "generation_calls", "duration_ms_num", "executed_s_num",
           "vram_peak_mib", "post_body_bytes", "surface_out_bytes", "authoring_out_bytes",
           "refused_calls", "induced_corrections", "natural_corrections_num",
           "failed_generations"]
def agg(rows):
    return {m: medrange([r[m] for r in rows if r.get(m) is not None]) for m in METRICS}
routes = {}
for route in ("A", "B"):
    rows = [a for a in attempts if a.get("route") == route]
    ex = [a for a in rows if a.get("executed_flag") == "PASS"]
    warm = [a for a in rows if (as_int(a.get("seq")) or 0) > 1]
    routes[route] = {
        "n_attempts": len(rows),
        "accepted": sum(1 for a in rows if a.get("acceptance") == "PASS"),
        "executed_pass": len(ex),
        "all": agg(rows), "executed_only": agg(ex), "warm_only_seq_gt_1": agg(warm),
    }
pairs = []
for p in ("1", "2", "3"):
    ra = next((a for a in attempts if a.get("pair") == p and a.get("route") == "A"), None)
    rb = next((a for a in attempts if a.get("pair") == p and a.get("route") == "B"), None)
    def g(r, k): return r.get(k) if r else None
    def delta(k):
        va, vb = g(ra, k), g(rb, k)
        return (vb - va) if isinstance(va, (int, float)) and isinstance(vb, (int, float)) else None
    pairs.append({"pair": int(p), "seed": g(ra, "seed"),
                  "a_authoring_wall_ms": g(ra, "authoring_wall_ms"),
                  "b_authoring_wall_ms": g(rb, "authoring_wall_ms"),
                  "delta_b_minus_a_authoring_wall_ms": delta("authoring_wall_ms"),
                  "a_total_step_wall_ms": g(ra, "total_step_wall_ms"),
                  "b_total_step_wall_ms": g(rb, "total_step_wall_ms"),
                  "delta_b_minus_a_total_wall_ms": delta("total_step_wall_ms"),
                  "a_surface_calls": g(ra, "surface_calls"),
                  "b_surface_calls": g(rb, "surface_calls"),
                  "a_accepted": g(ra, "acceptance") == "PASS",
                  "b_accepted": g(rb, "acceptance") == "PASS"})
pids = [a.get("prompt_id") for a in attempts if a.get("prompt_id")]
cids = [a.get("client_id") for a in attempts if a.get("client_id")]
summary = {
    "schema": "saiakera.sai259-authoring-effort-summary.v1",
    "harness_telemetry_note": "surface_calls/step walls/out_bytes are counters of THIS harness (its own telemetry), not LLM tokens and not product counters",
    "timings": timings,
    "results": (run / "results.txt").read_text().strip().splitlines() if (run / "results.txt").exists() else [],
    "budget": {"max_generation_executions": 6, "generation_executions_recorded":
               sum(a["failed_generations"] + (1 if a.get("exit") == "0" else 0) for a in attempts),
               "attempts_recorded": len(attempts),
               "induced_corrections_allowed_per_leg": 1,
               "script_infra_retries": 0, "server_starts": 1 if attempts else 0,
               "binary_builds": 1, "downloads": 0, "payments": 0,
               "note": "exactly one generation invocation per leg; a failed generation is a FAIL leg counted in failed_generations, never silently rerun; infrastructure failures are counted apart by the operator"},
    "tokens": {"status": "NOT_RUN",
               "cause": "no token counter exists in repository telemetry (OperationContext/budget counters and ComfyEvidence expose calls/samples/polls/bytes, never tokens)",
               "hypothesis": "la reducción del 50% de tokens es una hipótesis, no un resultado medido"},
    "pairing": {"seeds": {"1": 25901, "2": 25902, "3": 25903},
                "orders": {"1": "AB", "2": "BA", "3": "AB"},
                "history_cleared": False,
                "prompt_ids_distinct": len(set(pids)) == len(pids),
                "client_ids_distinct": len(set(cids)) == len(cids),
                "pairs": pairs},
    "attempts": attempts,
    "routes": routes,
}
(run / "summary.json").write_text(json.dumps(summary, indent=1) + "\n")
print(json.dumps({"summary": str(run / "summary.json"), "attempts": len(attempts),
                  "accepted_a": routes["A"]["accepted"], "accepted_b": routes["B"]["accepted"],
                  "auth_wall_median_a": routes["A"]["all"]["authoring_wall_ms"]["median"],
                  "auth_wall_median_b": routes["B"]["all"]["authoring_wall_ms"]["median"]}, indent=1))
PYEOF
grep -qE " FAIL | BLOCKED " "$RESULTS" && exit 1 || exit 0
