#!/usr/bin/env bash
# SAI-119 regression for the gpu-render-parity parser in scripts/gates.sh,
# extended by SAI-133 with producer-feasibility checks.
#
# Isolated: builds a synthetic fixture and drives the real
# parity_verdict (scripts/gates.sh with its main entry stripped,
# exactly like the reuse/routing regressions and the audit probe).
# Synthetic JSONL only: this proves the parser verdict, never a
# render. A PASS here claims no hardware parity; the real lane
# (lane gpu-render-parity) is the only hardware evidence.
#
# Asserts: a valid producer-shaped log and the audit probe's
# minimal valid log PASS; a CPU/other adapter, a non-Vulkan
# backend, a missing/empty adapter name or driver, a missing or
# null/string/float/bool/negative count, a missing count, an
# invalid or zero total, a non-finite or contradictory ratio
# (ID, mask and skin), a mismatched run mode, a duplicate required
# row, empty skin counts and an inconsistent skin delta all FAIL.
# The one-pixel disagreement (arithmetically consistent) FAILs on
# the nonzero disagreement alone.
#
# SAI-133 adds: a full producer-shaped log (mask hero/pier, skin
# whole-buffer counts, skin_gate and rgb rows) PASSes, while an
# impossible skin union (below max(cpu,gpu), above cpu+gpu, or
# above the frame), a union mismatch breaking the produced
# intersection/disagreement identity, a mask total breaking the
# frame total, divergent hero deltas, skin GPU unknowns, skin
# whole-buffer disagreement, a false skin gate, and mismatched
# skin_gate/rgb modes all FAIL with field-specific reasons.
#
# Usage: bash scripts/gates-parity-regression.sh [path-to-gates.sh]
# Exit: 0 when every assertion holds, 1 otherwise.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script=${1:-"$root/scripts/gates.sh"}
[ -f "$script" ] || { echo "FAIL setup: gates.sh not found at $script" >&2; exit 1; }

workdir=$(mktemp -d "${TMPDIR:-/tmp}/sai119-parity.XXXXXX")
trap 'chmod -R u+rwX "$workdir" 2>/dev/null; rm -rf "$workdir"' EXIT
mkdir -p "$workdir/scripts" "$workdir/target/cases"
cp "$script" "$workdir/scripts/gates.sh"
sed '/^main "$@"$/,$d' "$script" >"$workdir/scripts/testlib.sh"

failures=0
ok() { echo "OK    $1"; }
bad() { echo "FAIL  $1" >&2; failures=$((failures + 1)); }
expect_contains() { # label haystack needle
    case "$2" in *"$3"*) ok "$1" ;; *) bad "$1 (missing: $3)" ;; esac
}
expect_rc() { # label actual expected
    if [ "$2" -eq "$3" ]; then ok "$1"; else bad "$1 (exit $2, expected $3)"; fi
}

# ---- synthetic JSONL cases ---------------------------------------------
python3 - "$workdir/target/cases" <<'PYEOF'
import copy, json, sys
out = sys.argv[1]

def gpu_base():
    return [
        {"row": "startup", "mode": "resolved",
         "adapter": {"name": "NVIDIA GeForce RTX 4060 Ti",
                     "driver": "620.85.02", "driver_info": "620.85.02",
                     "backend": "Vulkan", "device_type": "DiscreteGpu",
                     "vendor": 4318, "device": 10496}},
        {"row": "cpu_gpu_id_parity", "mode": "resolved",
         "agree_px": 186624, "disagree_px": 0, "total_px": 186624,
         "agreement_ratio": 1.0, "cpu_unknown_px": 0, "gpu_unknown_px": 0},
        {"row": "actor_mask_agreement", "mode": "resolved",
         "cpu_agree_px": 186624, "disagree_px": 0, "agreement_ratio": 1.0},
        {"row": "skin_cpu_gpu_parity", "mode": "resolved",
         "cpu_skin_px": 2032, "gpu_skin_px": 2032, "delta_px": 0,
         "union_px": 2032, "union_mismatch_px": 0,
         "union_mismatch_ratio": 0.0, "gpu_unknown_px": 0},
        {"row": "summary", "mode": "resolved", "status": "pass"},
    ]

def cpu_base():
    return [{"row": "summary", "mode": "resolved-cpu", "status": "pass"}]

def row(rows, name):
    return next(r for r in rows if r["row"] == name)

cases = {}
def add(name, mutate):
    gpu, cpu = gpu_base(), cpu_base()
    mutate(gpu, cpu)
    cases[name] = (gpu, cpu)

add("valid", lambda g, c: None)

def probe_minimal(g, c):
    # The audit probe's exact valid control (no mask agree/ratio,
    # no skin union_px): must keep passing.
    a = row(g, "startup")["adapter"]
    a.update({"name": "Mock", "driver": "mock",
              "device_type": "DiscreteGpu"})
    del a["driver_info"], a["vendor"], a["device"]
    m = row(g, "actor_mask_agreement")
    del m["cpu_agree_px"], m["agreement_ratio"]
    s = row(g, "skin_cpu_gpu_parity")
    del s["union_px"], s["gpu_unknown_px"]
add("valid-probe-minimal", probe_minimal)

add("cpu-adapter", lambda g, c: row(g, "startup")["adapter"].update(
    {"device_type": "Cpu"}))
add("adapter-other", lambda g, c: row(g, "startup")["adapter"].update(
    {"device_type": "Other"}))
add("adapter-backend", lambda g, c: row(g, "startup")["adapter"].update(
    {"backend": "Gl"}))
add("adapter-name-empty", lambda g, c: row(g, "startup")["adapter"].update(
    {"name": ""}))
add("adapter-driver-missing", lambda g, c: [
    row(g, "startup")["adapter"].pop(k)
    for k in ("driver_info", "driver")])
add("adapter-missing", lambda g, c: row(g, "startup").pop("adapter"))
add("ratio-contradiction", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"agreement_ratio": 0.2}))
add("null-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"disagree_px": None}))
add("missing-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").pop("agree_px"))
add("string-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"disagree_px": "0"}))
add("float-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"disagree_px": 0.0}))
add("bool-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"agree_px": True}))
add("negative-count", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"cpu_unknown_px": -1}))
add("invalid-total", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"total_px": 186625}))
add("zero-total", lambda g, c: row(
    g, "cpu_gpu_id_parity").update(
        {"agree_px": 0, "disagree_px": 0, "total_px": 0}))
add("one-pixel", lambda g, c: row(g, "cpu_gpu_id_parity").update(
    {"agree_px": 186623, "disagree_px": 1, "agreement_ratio": 0.999995}))
add("nonfinite-ratio", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"agreement_ratio": float("nan")}))
add("string-ratio", lambda g, c: row(
    g, "cpu_gpu_id_parity").update({"agreement_ratio": "1.0"}))
add("skin-delta-inconsistent", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"gpu_skin_px": 2033}))
add("skin-empty", lambda g, c: row(g, "skin_cpu_gpu_parity").update(
    {"cpu_skin_px": 0, "gpu_skin_px": 0, "union_px": 0,
     "union_mismatch_ratio": 1.0}))
add("skin-ratio-contradiction", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"union_mismatch_ratio": 0.5}))
add("mask-ratio-contradiction", lambda g, c: row(
    g, "actor_mask_agreement").update({"agreement_ratio": 0.2}))

def full_producer(g, c):
    # Every producer-emitted parity counter present and exact:
    # must keep passing (SAI-133).
    m = row(g, "actor_mask_agreement")
    m["hero"] = {"cpu_isolated_px": 3175, "gpu_isolated_px": 3175,
                 "delta_isolated_px": 0, "cpu_visible_px": 1034,
                 "gpu_visible_px": 1034, "delta_visible_px": 0}
    m["pier"] = {"cpu_isolated_px": 4284, "gpu_isolated_px": 4284,
                 "delta_isolated_px": 0, "cpu_visible_px": 4284,
                 "gpu_visible_px": 4284, "delta_visible_px": 0}
    row(g, "skin_cpu_gpu_parity").update(
        {"whole_agree_px": 186624, "whole_disagree_px": 0})
    g.append({"row": "skin_gate", "mode": "resolved", "gate_ok": True})
    g.append({"row": "rgb", "mode": "resolved",
              "width": 576, "height": 324, "content_px": 5318})
add("valid-full-producer", full_producer)
add("skin-union-one-pixel", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"union_px": 1}))
add("skin-union-above-sum", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"union_px": 4065}))
add("skin-union-above-frame", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update(
        {"cpu_skin_px": 100000, "gpu_skin_px": 100000, "union_px": 186625}))
add("skin-union-mismatch-inconsistent", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"union_px": 3000}))
add("skin-gpu-unknown", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update({"gpu_unknown_px": 1}))
add("skin-whole-disagree", lambda g, c: row(
    g, "skin_cpu_gpu_parity").update(
        {"whole_agree_px": 186623, "whole_disagree_px": 1}))
add("mask-agree-frame", lambda g, c: row(
    g, "actor_mask_agreement").update({"cpu_agree_px": 1}))
def hero_divergent(g, c):
    row(g, "actor_mask_agreement")["hero"] = {
        "cpu_isolated_px": 3175, "gpu_isolated_px": 3176,
        "delta_isolated_px": 1, "cpu_visible_px": 1034,
        "gpu_visible_px": 1034, "delta_visible_px": 0}
add("hero-isolated-divergence", hero_divergent)
add("skin-gate-false", lambda g, c: g.append(
    {"row": "skin_gate", "mode": "resolved", "gate_ok": False}))
add("skin-gate-mode-mismatch", lambda g, c: g.append(
    {"row": "skin_gate", "mode": "procedural", "gate_ok": True}))
add("rgb-mode-mismatch", lambda g, c: g.append(
    {"row": "rgb", "mode": "procedural",
     "width": 576, "height": 324, "content_px": 5318}))
add("startup-mode-mismatch", lambda g, c: row(
    g, "startup").update({"mode": "procedural"}))
add("cpu-run-mode-mismatch", lambda g, c: c[0].update({"mode": "resolved"}))
add("duplicate-summary", lambda g, c: g.append(
    {"row": "summary", "mode": "resolved", "status": "pass"}))

for name, (gpu, cpu) in cases.items():
    with open(f"{out}/{name}.gpu.jsonl", "w") as fh:
        for r in gpu:
            fh.write(json.dumps(r) + "\n")
    with open(f"{out}/{name}.cpu.jsonl", "w") as fh:
        for r in cpu:
            fh.write(json.dumps(r) + "\n")
PYEOF
[ -f "$workdir/target/cases/valid.gpu.jsonl" ] || {
    echo "FAIL setup: synthetic cases not generated" >&2; exit 1; }

run_case() { # name -> output (PARITY-RESULT + EXIT_STATUS)
    (cd "$workdir" && bash -c '
source scripts/testlib.sh
parity_verdict "target/cases/$1.gpu.jsonl" "target/cases/$1.cpu.jsonl" synthetic true
echo "EXIT_STATUS=$?"
' scripts/gates.sh "$1" 2>&1)
}
case_rc() { printf '%s\n' "$1" | grep '^EXIT_STATUS=' | tail -n 1 | cut -d= -f2; }

# name|expected_rc|expected_problem_token
specs=(
    'valid|0|problems=none'
    'valid-probe-minimal|0|problems=none'
    'cpu-adapter|1|adapter_device_type_not_hardware'
    'adapter-other|1|adapter_device_type_not_hardware'
    'adapter-backend|1|adapter_backend_not_vulkan'
    'adapter-name-empty|1|missing_adapter_name'
    'adapter-driver-missing|1|missing_adapter_driver'
    'adapter-missing|1|missing_adapter'
    'ratio-contradiction|1|agreement_ratio_inconsistent:id.agreement_ratio'
    'null-count|1|invalid_count:id.disagree_px'
    'missing-count|1|missing_field:id.agree_px'
    'string-count|1|invalid_count:id.disagree_px'
    'float-count|1|invalid_count:id.disagree_px'
    'bool-count|1|invalid_count:id.agree_px'
    'negative-count|1|invalid_count:id.cpu_unknown_px'
    'invalid-total|1|invalid_total:id.total_px'
    'zero-total|1|invalid_total:id.total_px'
    'one-pixel|1|id_disagree_nonzero'
    'nonfinite-ratio|1|nonfinite_ratio:id.agreement_ratio'
    'string-ratio|1|invalid_ratio:id.agreement_ratio'
    'skin-delta-inconsistent|1|skin_delta_inconsistent:skin.delta_px'
    'skin-empty|1|skin_counts_empty'
    'skin-ratio-contradiction|1|agreement_ratio_inconsistent:skin.union_mismatch_ratio'
    'mask-ratio-contradiction|1|agreement_ratio_inconsistent:mask.agreement_ratio'
    'valid-full-producer|0|problems=none'
    'skin-union-one-pixel|1|impossible_union:skin.union_px'
    'skin-union-above-sum|1|impossible_union:skin.union_px'
    'skin-union-above-frame|1|impossible_union:skin.union_px'
    'skin-union-mismatch-inconsistent|1|union_mismatch_inconsistent:skin.union_mismatch_px'
    'skin-gpu-unknown|1|skin_gpu_unknown_nonzero:skin.gpu_unknown_px'
    'skin-whole-disagree|1|skin_whole_disagree_nonzero:skin.whole_disagree_px'
    'mask-agree-frame|1|invalid_total:mask.total_px'
    'hero-isolated-divergence|1|hero_isolated_delta_nonzero'
    'skin-gate-false|1|skin_gate_not_ok:skin_gate.gate_ok'
    'skin-gate-mode-mismatch|1|run_mode_mismatch:gpu.skin_gate'
    'rgb-mode-mismatch|1|run_mode_mismatch:gpu.rgb'
    'startup-mode-mismatch|1|run_mode_mismatch:gpu.startup'
    'cpu-run-mode-mismatch|1|run_mode_mismatch:cpu.summary'
    'duplicate-summary|1|duplicate_row:summary'
)

echo "== SAI-119 parity parser verdicts on synthetic JSONL"
for spec in "${specs[@]}"; do
    name=${spec%%|*}
    rest=${spec#*|}
    want_rc=${rest%%|*}
    want_token=${rest#*|}
    out=$(run_case "$name")
    expect_rc "$name exit" "$(case_rc "$out")" "$want_rc"
    expect_contains "$name problem" "$out" "$want_token"
done

out=$(run_case valid)
expect_contains "valid records renderer identity" "$out" \
    'device="NVIDIA GeForce RTX 4060 Ti"'
expect_contains "valid records Vulkan backend" "$out" "backend=Vulkan"
expect_contains "valid records hardware device type" "$out" \
    "device_type=DiscreteGpu"

if [ "$failures" -ne 0 ]; then
    echo "GATES-PARITY-REGRESSION result=FAIL failures=$failures" >&2
    exit 1
fi
echo "GATES-PARITY-REGRESSION result=PASS"
exit 0
