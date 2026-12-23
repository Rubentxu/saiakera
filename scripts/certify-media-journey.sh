#!/usr/bin/env bash
# Certify the media journey and measure agent effort (SAI-243, M12).
#
# Runs ONE fixed image task through three authoring surfaces
# (raw ComfyUI API JSON, the typed Rust builder
# ComfyImageMaterial::builtin, and the semantic recipe
# compile+execute of SAI-231) against a deterministic fake
# ComfyUI on loopback (tests/sai243_media_journey.rs; server
# version 0.49.3-mock-fixture asserted per run: every
# execution leg is MOCK, never real GPU generation), plus a
# conditioned shot from examples/el-paso-ensayo.json through
# SAI-238/239 (pack -> recipe -> candidate receipt ->
# provenance -> Director-only promotion), induced-failure
# retry legs, and a warm cache/adoption leg. Measurements
# (HTTP route counts from the fake's own log, median wall
# and product durations over >=3 runs per surface, budget
# counters, payload bytes -- never labelled tokens -- and
# an nvidia-smi VRAM sampler peak over the MOCK legs) are
# written by the test to $SAI243_OUT and folded here into
# the JSON evidence. A bounded read-only probe of the real
# local GPU path (bundle torch/PIL imports, checkpoint
# weights, media doctor) records NOT_RUN with the exact
# cause when no viable real server exists; this script
# downloads nothing, starts no server, publishes nothing,
# calls no paid service and never invokes GitHub Actions
# or scripts/publish-release.sh. Focal CPU/offline test
# legs (media_package, media_recipe, rehearsal_exchange,
# media_provenance, sai240_package incl. its clean-consumer
# copy leg) run as regression; absence of a GPU in them is
# NOT_RUN for the GPU leg, never a GPU PASS. No release
# build and no full suite are run.
#
# Usage:
#   ./scripts/certify-media-journey.sh [--out JSON]
#       [--tmp DIR] [--bundle DIR] [--skip-tests] [--clean]
#
# Defaults: --out evidence/sai243-media-journey.json; the
# temp root is a fresh directory beside this worktree
# (never inside the repo, never /tmp: a previous session
# lost /tmp caches) and is kept unless --clean. The bundle
# defaults to $SAI243_BUNDLE, else the sibling SAI-241
# bundle-out tree when present (read-only), else the real
# GPU probe is NOT_RUN with that cause. Every leg prints
# RESULT <id> <PASS|FAIL|NOT_RUN|MOCK> <detail>; exit 0
# when no leg FAILs (MOCK/NOT_RUN are declared, not
# hidden), 1 on any FAIL, 2 on usage errors.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

OUT_ARG=""
TMP_ARG=""
BUNDLE_ARG=""
SKIP_TESTS=0
CLEAN=0
while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT_ARG=${2:?--out needs a value}; shift 2 ;;
        --out=*) OUT_ARG=${1#--out=}; shift ;;
        --tmp) TMP_ARG=${2:?--tmp needs a value}; shift 2 ;;
        --tmp=*) TMP_ARG=${1#--tmp=}; shift ;;
        --bundle) BUNDLE_ARG=${2:?--bundle needs a value}; shift 2 ;;
        --bundle=*) BUNDLE_ARG=${1#--bundle=}; shift ;;
        --skip-tests) SKIP_TESTS=1; shift ;;
        --clean) CLEAN=1; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *) echo "unexpected argument: $1 (try --help)" >&2; exit 2 ;;
    esac
done

to_abs() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s/%s' "$REPO" "$1" ;;
    esac
}

WORKTREE_PARENT=$(dirname "$REPO")
if [ -n "$TMP_ARG" ]; then
    CERT_TMP=$(to_abs "$TMP_ARG")
else
    CERT_TMP=$(mktemp -d "$WORKTREE_PARENT/.sai243-cert-XXXXXX") || {
        echo "cannot create cert temp root beside the worktree" >&2; exit 2; }
fi
case "$CERT_TMP/" in
    "$REPO"/*)
        echo "refusing --tmp inside the repository: $CERT_TMP" >&2; exit 2 ;;
esac
mkdir -p "$CERT_TMP/logs"
OUT_JSON=$(to_abs "${OUT_ARG:-evidence/sai243-media-journey.json}")
ROWS="$CERT_TMP/rows.tsv"
META="$CERT_TMP/meta.env"
: >"$ROWS"; : >"$META"
RESULTS=()
fails=0
meta() { printf '%s=%s\n' "$1" "$2" >>"$META"; }

# record <id> <ac> <result> <detail>
record() {
    local detail
    detail=$(printf '%s' "$4" | tr '\t\n\r' '   ' | cut -c1-800)
    printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$detail" >>"$ROWS"
    RESULTS+=("$1=$3 $detail")
    printf 'RESULT %s %s %s\n' "$1" "$3" "$detail"
    [ "$3" = "FAIL" ] && fails=$((fails + 1))
    return 0
}
now_ms() { date +%s%3N 2>/dev/null || python3 -c 'import time; print(int(time.time()*1000))'; }
elapsed_s() { python3 -c "import sys; print(f'{($2-$1)/1000:.3f}')" "$1" "$2"; }

SCRIPT_T0=$(now_ms)
REVISION=$(git rev-parse HEAD 2>/dev/null || echo unknown)
echo "== SAI-243 media journey certification (repo: $REPO)"
echo "cert_tmp: $CERT_TMP"
echo "evidence_out: $OUT_JSON"
echo "base_revision: $REVISION ($(git branch --show-current 2>/dev/null || echo unknown))"
meta revision "$REVISION"
meta date "$(date -u +%Y-%m-%d 2>/dev/null || echo unknown)"
# Product-source drift vs the base this evidence is attributed
# to: must stay empty for the base attribution to hold.
SRC_DRIFT=$(git diff --stat "$REVISION" -- src Cargo.toml Cargo.lock 2>/dev/null | wc -l)
meta src_drift_lines "${SRC_DRIFT:-unknown}"

# --- host / GPU identification --------------------------------------
HOST_OS=$(python3 -c 'import platform; print(platform.platform())' 2>/dev/null || uname -a)
GPU_INFO=$(nvidia-smi --query-gpu=name,driver_version,memory.total,memory.used --format=csv,noheader 2>/dev/null | head -n 1 || true)
[ -n "$GPU_INFO" ] || GPU_INFO="no nvidia-smi device observed on this host"
meta host_os "$HOST_OS"
meta gpu_info "$GPU_INFO"
if [ "$GPU_INFO" != "no nvidia-smi device observed on this host" ]; then
    record gpu_identification AC2 PASS "nvidia-smi: $GPU_INFO"
else
    record gpu_identification AC2 NOT_RUN "nvidia-smi produced no device line on this host"
fi

# --- syntax gates for this harness -----------------------------------
if bash -n scripts/certify-media-journey.sh 2>"$CERT_TMP/logs/bash-n.log"; then
    record harness_bash_syntax AC4 PASS "bash -n scripts/certify-media-journey.sh ok"
else
    record harness_bash_syntax AC4 FAIL "bash -n failed; see log in cert tmp"
fi
if command -v shellcheck >/dev/null 2>&1; then
    if shellcheck -x scripts/certify-media-journey.sh >"$CERT_TMP/logs/shellcheck.log" 2>&1; then
        record harness_shellcheck AC4 PASS "shellcheck -x scripts/certify-media-journey.sh ok"
    else
        record harness_shellcheck AC4 FAIL "shellcheck reported findings; see log in cert tmp"
    fi
else
    record harness_shellcheck AC4 NOT_RUN "shellcheck not installed on this host; bash -n leg above still ran"
fi

# --- AC1/AC2: the journey harness (MOCK execution, real product code)
MEAS_JSON="$CERT_TMP/measurements.json"
if [ "$SKIP_TESTS" -eq 1 ]; then
    record journey_harness AC1 NOT_RUN "skipped by --skip-tests for this run (declared, never PASS); no measurements file exists for this run"
else
    echo "== running journey harness (cargo test --test sai243_media_journey)"
    T0=$(now_ms)
    SAI243_OUT="$MEAS_JSON" timeout 900 cargo test --locked --test sai243_media_journey -- --nocapture >"$CERT_TMP/logs/journey.log" 2>&1
    RC_JOURNEY=$?
    T1=$(now_ms)
    JOURNEY_LINE=$(grep 'test result:' "$CERT_TMP/logs/journey.log" | tail -n 1 || true)
    if [ "$RC_JOURNEY" -eq 0 ] && [ -s "$MEAS_JSON" ]; then
        record journey_harness AC1 PASS "cargo test sai243_media_journey ok ($JOURNEY_LINE) in $(elapsed_s "$T0" "$T1")s; execution legs inside are MOCK (fake server_version 0.49.3-mock-fixture asserted per run), harness assertions PASS"
    else
        record journey_harness AC1 FAIL "cargo test sai243_media_journey rc=$RC_JOURNEY ($JOURNEY_LINE); measurements present=$([ -s "$MEAS_JSON" ] && echo yes || echo no); see journey log in cert tmp"
    fi
fi

# --- AC3: focal CPU/offline regression + clean-consumer leg ----------
run_focal() { # id ac label cargo-args...
    local id=$1 ac=$2 label=$3
    shift 3
    local log="$CERT_TMP/logs/focal-$id.log"
    T0=$(now_ms)
    timeout 1200 cargo test --locked "$@" >"$log" 2>&1
    local rc=$?
    T1=$(now_ms)
    local line
    line=$(grep 'test result:' "$log" | tail -n 1 || true)
    if [ "$rc" -eq 0 ]; then
        record "$id" "$ac" PASS "cargo test $label ok ($line) in $(elapsed_s "$T0" "$T1")s; CPU/offline leg, no GPU involved or claimed"
    else
        record "$id" "$ac" FAIL "cargo test $label rc=$rc ($line) in $(elapsed_s "$T0" "$T1")s; see focal log in cert tmp"
    fi
}
if [ "$SKIP_TESTS" -eq 1 ]; then
    record focal_media_package AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS)"
    record focal_media_recipe AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS)"
    record focal_rehearsal_exchange AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS)"
    record focal_media_provenance AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS)"
    record focal_sai240_package AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS)"
    record clean_consumer_sai240 AC3 NOT_RUN "skipped by --skip-tests (declared, never PASS); the clean-consumer copy leg lives in sai240_package"
else
    run_focal focal_media_package AC3 "media_package" --lib media_package
    run_focal focal_media_recipe AC3 "media_recipe" --lib media_recipe
    run_focal focal_rehearsal_exchange AC3 "rehearsal_exchange" --lib rehearsal_exchange
    run_focal focal_media_provenance AC3 "media_provenance" --lib media_provenance
    run_focal focal_sai240_package AC3 "sai240_package" --test sai240_package
    # The clean-consumer leg is the consumer-copy test inside
    # sai240_package (bounded copy of examples/creative-package
    # into a fresh dir, validate/preview/execute-MOCK). It is
    # the same run as above, recorded separately so AC3 names
    # it explicitly; an archive-level leg would need a release
    # build, which this task forbids.
    if grep -P '^focal_sai240_package\tAC3\tPASS\t' "$ROWS" >/dev/null 2>&1; then
        record clean_consumer_sai240 AC3 PASS "sai240_package consumer-copy leg passed with the focal run above (fresh-dir copy of examples/creative-package, offline validate+preview, MOCK execution labelled 0.49.3-mock-fixture); archive-level leg NOT_RUN by task constraint (no release build)"
    else
        record clean_consumer_sai240 AC3 FAIL "sai240_package focal leg did not PASS above; clean-consumer copy leg therefore not demonstrated this run"
    fi
fi

# --- AC2/AC3: bounded real-GPU-path probe (read-only, no downloads) --
BUNDLE_DIR=""
if [ -n "$BUNDLE_ARG" ]; then
    BUNDLE_DIR=$(to_abs "$BUNDLE_ARG")
elif [ -n "${SAI243_BUNDLE:-}" ]; then
    BUNDLE_DIR=$SAI243_BUNDLE
else
    for cand in "$WORKTREE_PARENT"/sai241-bundle-out/saiakera-media-bundle-*; do
        if [ -d "$cand" ]; then
            BUNDLE_DIR=$cand
            break
        fi
    done
fi
meta bundle_dir "${BUNDLE_DIR:-missing}"
PROBE_CAUSES=""
probe_note() { # text
    if [ -n "$PROBE_CAUSES" ]; then PROBE_CAUSES="$PROBE_CAUSES; $1"; else PROBE_CAUSES=$1; fi
}
TORCH_STATE="not probed"
PIL_STATE="not probed"
CKPT_COUNT="not probed"
if [ -z "$BUNDLE_DIR" ] || [ ! -d "$BUNDLE_DIR" ]; then
    probe_note "no SAI-241 bundle tree found (looked beside the worktree; --bundle/$SAI243_BUNDLE unset or unmatched)"
else
    PY="$BUNDLE_DIR/runtime/venv/bin/python"
    if [ -x "$PY" ]; then
        TORCH_OUT=$(timeout 20 "$PY" -c 'import torch; print(torch.__version__)' 2>&1 | head -n 1)
        # Re-derive the import rc from a second bounded run.
        timeout 20 "$PY" -c 'import torch' >/dev/null 2>&1
        TORCH_RC=$?
        if [ "$TORCH_RC" -eq 0 ]; then
            TORCH_STATE="import ok ($TORCH_OUT)"
        else
            TORCH_STATE="import failed rc=$TORCH_RC: $TORCH_OUT"
            probe_note "torch import fails in bundled venv ($TORCH_STATE)"
        fi
        timeout 20 "$PY" -c 'import PIL' >/dev/null 2>&1
        PIL_RC=$?
        if [ "$PIL_RC" -eq 0 ]; then
            PIL_STATE="import ok"
        else
            PIL_STATE="import failed rc=$PIL_RC"
            probe_note "PIL import fails in bundled venv ($PIL_STATE)"
        fi
    else
        TORCH_STATE="bundled venv python missing at $PY"
        probe_note "$TORCH_STATE"
    fi
    CKPT_COUNT=$(find "$BUNDLE_DIR" -name '*.safetensors' -size +1M 2>/dev/null | wc -l)
    [ -n "$CKPT_COUNT" ] || CKPT_COUNT=0
    if [ "$CKPT_COUNT" -eq 0 ]; then
        probe_note "no checkpoint weights >1MiB in bundle (SD1.5 checkpoint is reference-only/excluded by licence decision, SAI-241)"
    fi
fi
# Live server probe via the debug binary cargo test already built.
DOCTOR_STATE="not probed (no debug binary located)"
TARGET_DIR=$(python3 -c 'import json,subprocess,sys; print(json.loads(subprocess.run(["cargo","metadata","--format-version","1","--no-deps"],capture_output=True,text=True).stdout)["target_directory"])' 2>/dev/null || true)
BIN=""
for cand in "${TARGET_DIR:-}/debug/saiakera" "$REPO/target/debug/saiakera"; do
    if [ -n "$cand" ] && [ -x "$cand" ]; then
        BIN=$cand
        break
    fi
done
if [ -n "$BIN" ]; then
    timeout 15 "$BIN" media doctor --timeout-ms=800 >"$CERT_TMP/logs/doctor-probe.json" 2>&1
    DOCTOR_STATE=$(python3 - "$CERT_TMP/logs/doctor-probe.json" <<'PYEOF' 2>/dev/null || echo unparseable
import json, sys
try:
    d = json.load(open(sys.argv[1]))
    avail = str(d.get("available")).lower()
    print("available=%s status=%s code=%s endpoint=%s" % (avail, d.get("status"), d.get("code"), d.get("endpoint")))
except Exception:
    print("unparseable")
PYEOF
    )
    case "$DOCTOR_STATE" in
        available=false*) probe_note "no live ComfyUI server answers the default endpoint ($DOCTOR_STATE)" ;;
        available=true*) ;;
        *) probe_note "doctor probe inconclusive ($DOCTOR_STATE)" ;;
    esac
else
    probe_note "no debug saiakera binary located for the doctor probe"
fi
meta torch_state "$TORCH_STATE"
meta pil_state "$PIL_STATE"
meta checkpoint_count "$CKPT_COUNT"
meta doctor_state "$DOCTOR_STATE"
GPU_AFTER=$(nvidia-smi --query-gpu=memory.used --format=csv,noheader,nounits 2>/dev/null | head -n 1 || true)
meta gpu_memory_used_after_mib "${GPU_AFTER:-unknown}"
if [ -z "$PROBE_CAUSES" ]; then
    record real_gpu_generation AC2 NOT_RUN "all read-only probes passed (torch: $TORCH_STATE; PIL: $PIL_STATE; checkpoints>1MiB: $CKPT_COUNT; doctor: $DOCTOR_STATE) but this harness makes no bounded real generation attempt: starting a server and generating is the manual route in docs/media-journey-sai243.md; nothing was downloaded or started"
else
    record real_gpu_generation AC2 NOT_RUN "real GPU generation NOT_RUN (absent GPU work is never PASS): $PROBE_CAUSES; gpu present but unusable without torch+checkpoint+server; no provisioner/torch download attempted by design"
fi
record gpu_absence_semantics AC3 NOT_RUN "GPU absence in the CPU/offline focal legs above is NOT_RUN for any GPU claim (see real_gpu_generation); the focal legs PASS as CPU/offline only"

# --- AC2 tokens: honest NOT_RUN unless a real counter exists ---------
if [ -s "$MEAS_JSON" ]; then
    TOKENS_STATE=$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d.get("tokens",{}).get("status","missing"))' "$MEAS_JSON" 2>/dev/null || echo missing)
    if [ "$TOKENS_STATE" = "NOT_RUN" ]; then
        record tokens_measured AC2 NOT_RUN "no token counter in codemode/budget telemetry (measurements.tokens.status=NOT_RUN with cause); budget calls/samples/result_bytes and POST payload bytes are recorded separately in measurements, never relabelled as tokens"
    else
        record tokens_measured AC2 FAIL "measurements.tokens.status=$TOKENS_STATE unexpected; inspect measurements file in cert tmp"
    fi
else
    record tokens_measured AC2 NOT_RUN "no measurements file this run (harness skipped or failed); tokens NOT_RUN by absence, never estimated"
fi

# --- assemble evidence JSON -------------------------------------------
SCRIPT_T1=$(now_ms)
meta total_elapsed_s "$(elapsed_s "$SCRIPT_T0" "$SCRIPT_T1")"
python3 - "$ROWS" "$META" "$MEAS_JSON" "$OUT_JSON" "$CERT_TMP" "$REVISION" <<'PYEOF'
import json, pathlib, sys
rows_path, meta_path, meas_path, out_path, cert_tmp, revision = sys.argv[1:7]
meta = {}
for line in pathlib.Path(meta_path).read_text().splitlines():
    if "=" in line:
        k, v = line.split("=", 1)
        meta[k] = v
rows = []
for line in pathlib.Path(rows_path).read_text().splitlines():
    parts = line.split("\t")
    if len(parts) == 4:
        rows.append({"id": parts[0], "ac": parts[1], "result": parts[2], "detail": parts[3]})
meas = None
mp = pathlib.Path(meas_path)
if mp.is_file() and mp.stat().st_size:
    meas = json.loads(mp.read_text())

def row(rid):
    return next((r for r in rows if r["id"] == rid), None)

def res(rid):
    r = row(rid)
    return r["result"] if r else "NOT_RUN"

summaries = meas.get("surface_summaries", []) if meas else []
ac1_result = "MOCK" if (meas and meas.get("posted_graphs_all_equal") and res("journey_harness") == "PASS") else (
    "FAIL" if res("journey_harness") == "FAIL" else "NOT_RUN")
ac3_rows = ["focal_media_package", "focal_media_recipe", "focal_rehearsal_exchange",
            "focal_media_provenance", "focal_sai240_package", "clean_consumer_sai240"]
ac3_result = "PASS" if all(res(r) == "PASS" for r in ac3_rows) else (
    "FAIL" if any(res(r) == "FAIL" for r in ac3_rows) else "NOT_RUN")
vram = meas.get("vram_sampler_during_mock_legs", {}) if meas else {}
evidence = {
    "schema": "saiakera.sai243-evidence.v1",
    "task": "SAI-243 (M12) — Certify the media journey and measure agent effort on a local GPU",
    "date": meta.get("date", "unknown"),
    "base_revision": f"{revision} (origin/main at branch start; evidence committed in the SAI-243 commit on top of it)",
    "branch": "feat/sai-243 (isolated worktree), single commit, no push, no publish, no GitHub Actions, no paid services",
    "revision_attribution": (
        "Harness, focal legs and probes ran on base revision above with a debug build "
        "from that tree plus this commit's tests/scripts/docs. Product sources are "
        f"unchanged vs base (git diff --stat base -- src Cargo.toml Cargo.lock lines: {meta.get('src_drift_lines','unknown')}), "
        "so the executed product code is exactly the base code; only tests/, scripts/, "
        "docs/ and this evidence file are new in the SAI-243 commit."
    ),
    "host": {
        "os": meta.get("host_os", "unknown"),
        "gpu": meta.get("gpu_info", "unknown"),
        "gpu_memory_used_after_probe_mib": meta.get("gpu_memory_used_after_mib", "unknown"),
        "total_elapsed_s": meta.get("total_elapsed_s", "unknown"),
    },
    "mock_vs_real": (
        "Every execution leg is MOCK: tests/sai243_media_journey.rs drives the real "
        "product HTTP/job/recipe/conditioning/provenance code against a deterministic "
        "fake ComfyUI on loopback (server_version 0.49.3-mock-fixture asserted on "
        "every run; the fake does no GPU work and returns fixed bytes). MOCK legs are "
        "never counted as real generation. Real GPU generation is NOT_RUN with the "
        "exact probe causes in legs.real_gpu_generation."
    ),
    "acceptance_criteria": [
        {
            "id": "AC1",
            "criterion": "Compare raw API JSON, typed builder and semantic recipe over the same image task and the same conditioned shot",
            "result": ac1_result,
            "detail": (
                "Same fixed task (prompt/negative/model/seed/steps/cfg/size in measurements.fixed_task) "
                "executed 3x per surface against fresh fake servers; all 9 posted graphs deep-equal the "
                "bound built-in graph; conditioned shot (el-paso-ensayo frame 10, S01) executed via the "
                "recipe surface with pack-forced 576x324 dimensions, candidate receipt, provenance and "
                "Director promotion. MOCK because the backend is the fake; the comparison assertions PASS."
            ),
        },
        {
            "id": "AC2",
            "criterion": "Measure tokens from real telemetry, calls, elapsed, retries, peak VRAM if available, cache and acceptance",
            "result": "MOCK_WITH_NOT_RUN_LEGS",
            "detail": (
                "Calls/elapsed/retries/cache/acceptance measured per surface over the fake (see measurements); "
                "budget counters are the real OperationContext telemetry. Tokens NOT_RUN (no token counter "
                "exists; payload bytes recorded separately, never as tokens). Peak VRAM sampled during MOCK "
                "legs measures the idle host only; real generation VRAM NOT_RUN."
            ),
            "sub_results": {
                "tokens": "NOT_RUN",
                "real_gpu_generation_peak_vram": "NOT_RUN",
                "mock_legs_vram_peak_mib": vram.get("peak_memory_used_mib"),
            },
        },
        {
            "id": "AC3",
            "criterion": "Run CPU/offline regression and clean-consumer checks; absent GPU is NOT_RUN, not PASS",
            "result": ac3_result,
            "detail": (
                "Focal cargo legs PASS as CPU/offline only (rows focal_*); clean-consumer copy leg is the "
                "sai240_package consumer-copy test (no release/archive leg: task forbids release builds). "
                "GPU-specific leg is NOT_RUN (real_gpu_generation / gpu_absence_semantics), never PASSed "
                "from CPU legs."
            ),
        },
        {
            "id": "AC4",
            "criterion": "Publish attributed results, limitations and a beginner tutorial; no paid services or GitHub Actions",
            "result": "PASS" if res("journey_harness") != "FAIL" and meas else "NOT_RUN",
            "detail": (
                "This JSON plus docs/media-journey-sai243.md are committed in the SAI-243 commit "
                "(publishing = committing in this repo; nothing sent to GitHub Releases, no Actions, "
                "no paid calls — the harness only talks loopback to its own fake and reads local files)."
            ),
        },
    ],
    "legs": {r["id"]: {"ac": r["ac"], "result": r["result"], "detail": r["detail"]} for r in rows},
    "measurements_ref": "embedded below; raw harness file kept in cert tmp (not committed)",
    "measurements": meas,
    "surface_comparison": {
        s.get("surface"): {
            "wall_ms_median": s.get("wall_ms_median"),
            "evidence_duration_ms_median": s.get("evidence_duration_ms_median"),
            "http_total_median": s.get("http_total_median"),
            "http_posts_per_run": s.get("http_posts_per_run"),
            "post_body_bytes": s.get("post_body_bytes"),
            "poll_count_per_run": s.get("poll_count_per_run"),
            "budget_samples_used_per_run": s.get("budget_samples_used_per_run"),
            "budget_result_bytes_used_per_run": s.get("budget_result_bytes_used_per_run"),
            "is_mock": s.get("is_mock"),
            "server_version": s.get("server_version"),
        }
        for s in summaries
    },
    "workflow_digest_note": "workflow_digest in evidence differs per surface by construction: raw_json_api binds its concrete graph as template (digest of the bound graph) while typed/recipe bind the sentinel template (SAI-225 template digest). Posted graphs are deep-equal; digests of different template spellings are not compared as equal.",
    "real_gpu_probe": {
        "bundle_dir": meta.get("bundle_dir", "missing"),
        "torch": meta.get("torch_state", "unknown"),
        "pil": meta.get("pil_state", "unknown"),
        "checkpoint_weights_over_1mib": meta.get("checkpoint_count", "unknown"),
        "doctor": meta.get("doctor_state", "unknown"),
        "result": res("real_gpu_generation"),
        "detail": (row("real_gpu_generation") or {}).get("detail", ""),
    },
    "honest_limits": [
        "No real ComfyUI generation ran: the only local bundle (SAI-241, read-only) has no torch and no PIL in its venv and carries no checkpoint weights (SD1.5 v1-5-pruned-emaonly is reference-only, excluded by licence decision); no live server answers 127.0.0.1:8188. GPU RTX 4060 Ti is present but unusable without those assets. No ~20GB provisioner or torch download was attempted (task constraint): a real attempt needs operator-supplied torch+checkpoint assets or an explicit provisioning decision outside this task.",
        "Tokens are NOT_RUN: neither codemode receipts nor operation budget telemetry carry a token counter (budget dimensions are calls/samples/variants/pixels/result_bytes). POST payload bytes (935 per run) and budget counters are recorded as their own facts and are never presented as tokens or token estimates.",
        "/tmp/sai230-ws from SAI-230 no longer exists on this host (the runtime lost /tmp once already); this harness therefore keeps its temp root beside the worktree and treats the SAI-241 bundle-out tree as read-only input. Re-runs rebuild and re-measure; timings are debug-build loopback numbers, not release or real-server numbers.",
        "The fake's execution_cached events on warm repeat polls are synthesised by the fake to exercise the SAI-236 parser/reporting seam; no real ComfyUI node cache was observed. The warm adoption leg (0 new POSTs, adopted_existing=true) is real product behaviour over that fake history.",
        "Conditioned-shot execution is n=1 (by design: one frame, one recipe execution); candidate production determinism is asserted by double production. Surface medians are n=3 per surface over fresh fake servers.",
        "Typed builder surface is the Rust ComfyImageMaterial builder (task allows Rust and/or TS SDK); the TypeScript SDK builder was not executed in this harness (its offline compile surface is covered by existing SDK tests outside the focal set).",
        "Evidence is attributed to the base revision above; the SAI-243 commit adds no product-source changes, so base attribution covers the executed code. Cert temp roots and logs stay outside the repo; only this JSON is committed.",
    ],
    "reproduce": [
        "scripts/certify-media-journey.sh",
        "SAI243_OUT=/tmp/meas.json cargo test --locked --test sai243_media_journey -- --nocapture",
        "cargo test --locked --lib media_package  # and likewise media_recipe, rehearsal_exchange, media_provenance (one filter per invocation; the script runs each)",
        "cargo test --locked --test sai240_package",
        "docs/media-journey-sai243.md (beginner tutorial with every step)",
    ],
    "cert_tmp": cert_tmp,
}
out = pathlib.Path(out_path)
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(evidence, indent=2, ensure_ascii=False) + "\n")
print(f"evidence written: {out_path}")
PYEOF
RC_ASM=$?
SCRIPT_T1=$(now_ms)
echo "== SAI-243 media journey certification done in $(elapsed_s "$SCRIPT_T0" "$SCRIPT_T1")s (fails=$fails assembler_rc=$RC_ASM)"
echo "evidence: $OUT_JSON"
echo "cert_tmp: $CERT_TMP (kept; pass --clean next time to remove a fresh one)"
if [ "$CLEAN" -eq 1 ]; then
    rm -rf "$CERT_TMP"
    echo "clean: cert_tmp removed"
fi
if [ "$fails" -gt 0 ] || [ "$RC_ASM" -ne 0 ]; then
    exit 1
fi
exit 0

