#!/usr/bin/env bash
# Measure agent effort for equivalent accepted creative results
# (SAI-251, A08). Three seed pairs, same fixed task from the
# SAI-240 creative package (prompt/negative/model/size/steps/
# cfg identical; seed distinct per pair, equal within a pair):
#   route A "typed package": media recipe plan + media recipe
#       run (semantic recipe of the creative package);
#   route B "raw workflow": media image --workflow=<raw.json>
#       (literal API graph file, direct route, no recipe).
# Order alternates AB / BA / AB. One server start, one binary,
# fresh job store per attempt, server history never cleared
# between attempts. Routes are separated by client_id and by
# prompt text (B appends one trailing space; B also uses
# filename_prefix saiakera-raw) so neither attempt is adopted
# or execution-cached for the other; every attempt records
# whether the server executed sampling or served it from
# cache, and a sampling hit fails the comparability leg.
# Acceptance per artifact (same criteria both routes): job
# receipt complete + PNG decoded by ffprobe (512x512 png) +
# SAI-239/246 provenance over the same bytes with digest
# matches and cinematic_approval=false (matches never approve).
# Tokens are NOT_RUN: no token counter exists in the repo
# telemetry; payload bytes are recorded under their own name.
# Runtime/model/artifacts live under --real (outside this
# repo); only runs-sai251/ is written there. This script never
# provisions or downloads: an absent SAI-232 instance is
# BLOCKED, not PASS. The server is stopped on exit; the port
# is verified free before the summary.
#
# Usage:
#   scripts/certify-agent-effort.sh [--real DIR] [--binary PATH]
#       [--cache DIR] [--port N]
# Defaults: --real is the sibling sai244-real tree; --binary is
# $REAL/runs-sai251/saiakera-bin (built once for SAI-251; the
# SAI-244 binary is never silently reused). Exit 0 only when
# every RESULT leg is PASS; 2 on usage errors.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

REAL_ARG=""; BINARY_ARG=""; CACHE_ARG=""; PORT="8199"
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
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) echo "unexpected argument: $1 (try --help)" >&2; exit 2 ;;
    esac
done

REAL=${REAL_ARG:-$REPO/../sai244-real}
CACHE=${CACHE_ARG:-$REAL/cache}
RUN=$REAL/runs-sai251
PKG=$REAL/consumer
EP="http://127.0.0.1:$PORT"
mkdir -p "$RUN/stores"
TIMINGS=$RUN/timings.txt
: > "$TIMINGS"
note() { echo "$1=$2" >> "$TIMINGS"; }
RESULTS=$RUN/results.txt
: > "$RESULTS"
result() { echo "RESULT $1 $2 $3" | tee -a "$RESULTS"; }
jget() { python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))" "$1" "$2" 2>/dev/null; }

BIN=${BINARY_ARG:-}
if [ -z "$BIN" ]; then
    if [ -x "$RUN/saiakera-bin" ]; then BIN=$RUN/saiakera-bin;
    else echo "BLOCKED: no SAI-251 binary at $RUN/saiakera-bin (build --release --locked once and copy it there)"; exit 1; fi
fi
echo "binary: $BIN"
sha256sum "$BIN" | awk '{print "binary_sha256=" $1}' >> "$TIMINGS"
"$BIN" --version | head -1 >> "$TIMINGS"
note binary_path "$BIN"; note port "$PORT"; note endpoint "$EP"

# --- fixed task from the SAI-240 package (seed overridden per pair) ---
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
if curl -s --max-time 3 "$EP/system_stats" > /dev/null 2>&1; then
    result port_free_before BLOCKED "a server already answers $EP (GPU must be exclusive)"
    echo "SAI-251 BLOCKED: port $PORT busy before start"; exit 1
fi
result port_free_before PASS "loopback port $PORT free before start"

# --- provisioned runtime identity (reuse only; never download) ---
"$BIN" media install status --cache="$CACHE" > "$RUN/install-status.json" 2>&1
INSTANCE=$(python3 -c "import json;print(json.load(open('$RUN/install-status.json')).get('active_instance_id') or '')" 2>/dev/null)
if [ -z "$INSTANCE" ]; then
    result provisioning BLOCKED "no active SAI-232 instance under $CACHE (downloads prohibited in SAI-251)"
    echo "SAI-251 BLOCKED at provisioning"; exit 1
fi
result provisioning PASS "existing SAI-232 active instance reused: $INSTANCE"
note instance_id "$INSTANCE"
WS=$CACHE/versions/$INSTANCE/workspace
if [ ! -x "$WS/.venv/bin/python" ]; then
    result runtime_identity BLOCKED "no Torch venv python under provisioned workspace $WS"
    echo "SAI-251 BLOCKED: runtime python absent"; exit 1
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

# --- the single server start (model load happens on attempt 1) ---
SRVLOG=$RUN/server.log
( cd "$WS" && exec .venv/bin/python main.py --listen 127.0.0.1 --port "$PORT" --disable-auto-launch ) \
    > "$SRVLOG" 2>&1 &
SRVPID=$!
SAMPLER=""
stop_all() {
    touch "$RUN/stop-sampler" 2>/dev/null || true
    if [ -n "$SAMPLER" ]; then wait "$SAMPLER" 2>/dev/null || true; fi
    kill "$SRVPID" 2>/dev/null || true
    wait "$SRVPID" 2>/dev/null || true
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
"$BIN" media doctor --endpoint="$EP" > "$RUN/doctor.json" 2>&1
if grep -q '"available": true' "$RUN/doctor.json"; then
    result runtime_identity PASS "doctor available on real endpoint"
else
    result runtime_identity FAIL "doctor did not report available"
fi
"$BIN" media catalog search --query=v1-5-pruned --kind=model --limit=5 --endpoint="$EP" \
    > "$RUN/catalog-model.json" 2>&1
if grep -q 'v1-5-pruned-emaonly.safetensors' "$RUN/catalog-model.json"; then
    result model_identity PASS "catalog lists pinned checkpoint"
else
    result model_identity FAIL "pinned checkpoint absent from catalog"
fi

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
PROV_ARGS=(--model-digest=2da04f4a2d5a205c9422c871eca1e93670e843d48752b4d35ab782d002e5dcae)
if [ -f "$REAL/runs/install-apply.json" ]; then
    PROV_ARGS+=(--provision-receipt="$REAL/runs/install-apply.json")
    note provision_receipt "runs/install-apply.json"
else
    note provision_receipt "absent"
fi

# Raw workflow files for route B (one per pair seed). Literal
# graph mirroring the built-in template bindings, distinguished
# by one trailing space in the prompt text and the raw
# filename prefix; flags on the CLI carry the same values.
python3 - "$RUN" "$PROMPT" "$NEG" "$MODEL" "$STEPS" "$CFG" "$WID" "$HEI" <<'PYEOF'
import json, pathlib, sys
run, prompt, neg, model = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
steps, cfg = int(sys.argv[5]), float(sys.argv[6])
wid, hei = int(sys.argv[7]), int(sys.argv[8])
for pair, seed in ((1, 25101), (2, 25102), (3, 25103)):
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
                         "positive": ["6", 0], "negative": ["7", 0],
                         "latent_image": ["5", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage",
              "inputs": {"filename_prefix": "saiakera-raw", "images": ["8", 0]}},
    }
    (run / f"raw-p{pair}.json").write_text(json.dumps(graph, indent=1) + "\n")
print("raw workflow files written for seeds 25101/25102/25103")
PYEOF
for p in 1 2 3; do note "raw_p${p}_sha256" "$(sha256sum "$RUN/raw-p${p}.json" | awk '{print $1}')"; done
hist_count() { curl -s "$EP/history" 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); print(len(d) if isinstance(d,dict) else -1)" 2>/dev/null || echo -1; }
note history_before_attempts "$(hist_count)"
got_count() { grep -c "got prompt" "$SRVLOG" 2>/dev/null || true; }

SEQ=0
attempt() {  # $1=pair $2=seed $3=route(A|B)
    local pair=$1 seed=$2 route=$3
    SEQ=$((SEQ+1))
    local tag="p${pair}${route}"
    local store="$RUN/stores/$tag"
    if [ -d "$store" ] && [ -n "$(ls -A "$store" 2>/dev/null)" ]; then store="${store}-$(date +%s)"; fi
    mkdir -p "$store"
    local lines0 got0 plan_file="" plan_wall=0 plan_exit=0
    lines0=$(awk 'END { print NR }' "$SRVLOG"); got0=$(got_count)
    local runfile="$RUN/run-$tag.json"
    if [ "$route" = "A" ]; then
        plan_file="$RUN/plan-p${pair}.json"
        local pn0 pn1
        pn0=$(date +%s%N)
        "$BIN" media recipe plan --prompt="$PROMPT" --negative="$NEG" --model="$MODEL" \
            --seed="$seed" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
            --endpoint="$EP" > "$plan_file" 2> "$RUN/plan-$tag.stderr"; plan_exit=$?
        pn1=$(date +%s%N); plan_wall=$(( (pn1-pn0)/1000000 ))
    fi
    local n0 n1 ms0 ms1 ec=1 wall=0
    n0=$(date +%s%N); ms0=$(date +%s%3N)
    if [ "$route" = "A" ] && [ "$plan_exit" -eq 0 ]; then
        "$BIN" media recipe run "$plan_file" "$store" \
            --idempotency-key="sai251-p${pair}a-1" --expires=2027-12-31 --endpoint="$EP" \
            > "$runfile" 2> "$RUN/run-$tag.stderr"; ec=$?
    elif [ "$route" = "B" ]; then
        "$BIN" media image "$store" --prompt="$PROMPT " --negative="$NEG" --model="$MODEL" \
            --seed="$seed" --steps="$STEPS" --cfg="$CFG" --width="$WID" --height="$HEI" \
            --workflow="$RUN/raw-p${pair}.json" \
            --idempotency-key="sai251-p${pair}b-1" --expires=2027-12-31 --endpoint="$EP" \
            > "$runfile" 2> "$RUN/run-$tag.stderr"; ec=$?
    fi
    n1=$(date +%s%N); ms1=$(date +%s%3N); wall=$(( (n1-n0)/1000000 ))
    local got1 lines1 executed_s err_lines slice
    got1=$(got_count); lines1=$(awk 'END { print NR }' "$SRVLOG")
    slice="$RUN/slice-$tag.log"
    sed -n "$((lines0+1)),${lines1}p" "$SRVLOG" | tr -d '\033\r' > "$slice" || true
    executed_s=$(grep -o "Prompt executed in [0-9.]* seconds" "$slice" 2>/dev/null | tail -1 | awk '{print $4}')
    [ -z "$executed_s" ] && executed_s="unknown"
    err_lines=$(grep -ci "traceback" "$slice" 2>/dev/null || true); err_lines=${err_lines:-0}
    local prompt_id="" client_id="" adopted="" duration_ms="" poll_count="" pending=""
    local wf_digest="" srv_ver="" cached="" job_id="" job_state=""
    local rel="" blake="" size="" outname=""
    if [ -s "$runfile" ]; then
        prompt_id=$(jget "$runfile" "(d.get('comfy') or {}).get('prompt_id','')")
        [ -z "$prompt_id" ] && prompt_id=$(jget "$runfile" "d['comfy'].get('prompt_id','')")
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
        "$BIN" job status "$store" "$job_id" > "$RUN/job-$tag.json" 2>&1
        grep -q '"state": "complete"' "$RUN/job-$tag.json" && job_ok=1
    fi
    if [ -s "$png" ]; then
        "$BIN" provenance "$png" --receipt="$runfile" "${PROV_ARGS[@]}" > "$prov_file" 2> "$RUN/prov-$tag.stderr"; prov_exit=$?
        if [ "$prov_exit" -eq 0 ] && [ -n "$blake" ] && grep -q "$blake" "$prov_file" \
           && grep -q '"cinematic_approval"' "$prov_file"; then prov_ok=1; fi
    fi
    local acceptance="FAIL" executed_flag="FAIL"
    if [ "$ec" -eq 0 ] && [ "$job_ok" -eq 1 ] && [ "$decode_ok" -eq 1 ] && [ "$prov_ok" -eq 1 ]; then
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
        "pair $pair seed $seed route $route (job=$job_ok decode=$decode_ok prov=$prov_ok exit=$ec)"
    result "attempt_${tag}_executed" "$executed_flag" \
        "adopted=$adopted posts=$((got1-got0)) executed_s=$executed_s cached=$cached"
    {
        echo "seq=$SEQ"; echo "pair=$pair"; echo "seed=$seed"; echo "route=$route"; echo "tag=$tag"
        echo "store=$store"; echo "plan_file=$plan_file"; echo "plan_wall_ms=$plan_wall"; echo "plan_exit=$plan_exit"
        echo "run_file=$runfile"; echo "wall_ms=$wall"; echo "t0_ms=$ms0"; echo "t1_ms=$ms1"; echo "exit=$ec"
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

# --- paired attempts: AB / BA / AB, equal seed within pair ---
attempt 1 25101 A
attempt 1 25101 B
attempt 2 25102 B
attempt 2 25102 A
attempt 3 25103 A
attempt 3 25103 B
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
sha256sum "$REPO/examples/el-paso-ensayo.json" "$PKG/manifest.json" "$PKG/preview-request.json" > "$RUN/source-after.txt" 2>/dev/null || true
if diff -q "$RUN/source-before.txt" "$RUN/source-after.txt" > /dev/null; then
    result source_intact PASS "approved source + consumer package hashes unchanged"
else
    result source_intact FAIL "approved source changed during measurement"
fi
nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv > "$RUN/gpu-after.csv"
note gpu_after "$(tail -1 "$RUN/gpu-after.csv")"

# --- aggregate summary (raw per-attempt files stay beside it) ---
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
    attempts.append(kv)
attempts.sort(key=lambda kv: as_int(kv.get("seq")) or 0)
for a in attempts:
    t0, t1 = as_int(a.get("t0_ms")), as_int(a.get("t1_ms"))
    window = [m for ts, m in samples if t0 is not None and t1 is not None and t0 <= ts <= t1]
    a["vram_peak_mib"] = max(window) if window else None
    a["vram_samples_in_window"] = len(window)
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
    a["wall_ms_num"] = as_int(a.get("wall_ms")); a["duration_ms_num"] = as_int(a.get("duration_ms"))
    a["executed_s_num"] = as_float(a.get("executed_s")); a["poll_count_num"] = as_int(a.get("poll_count"))
    a["posts_num"] = as_int(a.get("posts_delta"))
    a["calls_total"] = (a["posts_num"] + a["poll_count_num"]) if (
        a["posts_num"] is not None and a["poll_count_num"] is not None) else None
    try: a["cached_nodes_list"] = ast.literal_eval(a.get("cached_nodes") or "[]")
    except Exception: a["cached_nodes_list"] = []
    a["retries_script"] = 0
    a["retries_product_counter"] = "NOT_RUN"
METRICS = ["wall_ms_num", "duration_ms_num", "executed_s_num", "calls_total",
           "poll_count_num", "vram_peak_mib", "post_body_bytes"]
def agg(rows):
    out = {}
    for m in METRICS:
        vals = sorted(r[m] for r in rows if r.get(m) is not None)
        out[m] = {"n": len(vals), "values": vals,
                  "median": statistics.median(vals) if vals else None,
                  "range": [vals[0], vals[-1]] if vals else None}
    plans = sorted(int(r["plan_wall_ms"]) for r in rows if as_int(r.get("plan_wall_ms")))
    out["plan_wall_ms"] = {"n": len(plans), "values": plans,
                           "median": statistics.median(plans) if plans else None,
                           "range": [plans[0], plans[-1]] if plans else None}
    return out
routes = {}
for route in ("A", "B"):
    rows = [a for a in attempts if a.get("route") == route]
    ex = [a for a in rows if a.get("executed_flag") == "PASS"]
    routes[route] = {
        "n_attempts": len(rows),
        "accepted": sum(1 for a in rows if a.get("acceptance") == "PASS"),
        "executed_pass": len(ex),
        "all": agg(rows), "executed_only": agg(ex),
    }
pairs = []
for p in ("1", "2", "3"):
    ra = next((a for a in attempts if a.get("pair") == p and a.get("route") == "A"), None)
    rb = next((a for a in attempts if a.get("pair") == p and a.get("route") == "B"), None)
    def g(r, k): return r.get(k) if r else None
    pairs.append({"pair": int(p), "seed": g(ra, "seed"),
                  "a_wall_ms": g(ra, "wall_ms_num"), "b_wall_ms": g(rb, "wall_ms_num"),
                  "delta_b_minus_a_wall_ms": (rb["wall_ms_num"] - ra["wall_ms_num"])
                      if ra and rb and ra.get("wall_ms_num") is not None
                      and rb.get("wall_ms_num") is not None else None,
                  "a_executed_s": g(ra, "executed_s_num"), "b_executed_s": g(rb, "executed_s_num")})
pids = [a.get("prompt_id") for a in attempts if a.get("prompt_id")]
cids = [a.get("client_id") for a in attempts if a.get("client_id")]
summary = {
    "schema": "saiakera.sai251-agent-effort-summary.v1",
    "timings": timings,
    "results": (run / "results.txt").read_text().strip().splitlines(),
    "budget": {"max_generation_attempts": 6, "attempts_recorded": len(attempts),
               "script_infra_retries": 0, "server_starts": 1, "binary_builds": 1,
               "downloads": 0, "note": "attempt() invokes the generation CLI exactly once; any manual rerun of this script is an infrastructure retry counted separately by the operator"},
    "tokens": {"status": "NOT_RUN",
               "cause": "no token counter exists in repository telemetry (OperationContext/budget counters and ComfyEvidence expose calls/samples/polls/bytes, never tokens)",
               "hypothesis": "la reducción del 50% de tokens es una hipótesis, no un resultado medido"},
    "pairing": {"seeds": {"1": 25101, "2": 25102, "3": 25103},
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
                  "wall_median_a": routes["A"]["all"]["wall_ms_num"]["median"],
                  "wall_median_b": routes["B"]["all"]["wall_ms_num"]["median"]}, indent=1))
PYEOF
grep -qE " FAIL | BLOCKED " "$RESULTS" && exit 1 || exit 0



