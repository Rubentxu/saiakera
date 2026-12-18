#!/usr/bin/env bash
# Run the Saiakera release pipeline through PipelineK (SAI-055).
#
# Usage:
#   ./scripts/release-pipeline.sh validate
#   ./scripts/release-pipeline.sh run
#   ./scripts/release-pipeline.sh resume
#   ./scripts/release-pipeline.sh rerun
#
#   SAIAKERA_PUBLISH=dry-run ./scripts/release-pipeline.sh run   # gate + dry
#   SAIAKERA_PUBLISH=1       ./scripts/release-pipeline.sh run   # gate + real
#
# This wrapper only resolves the real PipelineK binary, prints its
# identity, and pins the durable journal + control root to a state
# directory OUTSIDE the repository (XDG state, keyed by the canonical
# worktree path; override with SAIAKERA_PIPELINE_STATE). It refuses a
# state root inside the worktree. Credential masking is forced to
# `required` for every run. The pipeline definition itself lives in
# pipelines/release.pipeline.kts; contract and evidence rules are in
# docs/RELEASE-PIPELINE.md.
#
# run/resume/rerun semantics (PipelineK): `run` and `resume` adopt the
# existing durable run for the same inputs instead of duplicating
# completed steps; `rerun` is the deliberate new execution after an
# input change. A step that was in flight when its process died
# cannot be reconciled and fails visibly — adoption never fakes it.
set -euo pipefail
cd "$(dirname "$0")/.." || exit 1
ROOT=$PWD
PIPELINE="$ROOT/pipelines/release.pipeline.kts"

command -v pipelinek >/dev/null 2>&1 || { echo "pipelinek not on PATH" >&2; exit 1; }
echo "pipelinek_command: $(command -v pipelinek)"
if command -v asdf >/dev/null 2>&1; then
    echo "pipelinek_real: $(asdf which pipelinek 2>/dev/null || readlink -f "$(command -v pipelinek)")"
else
    echo "pipelinek_real: $(readlink -f "$(command -v pipelinek)")"
fi
pipelinek version --json

REPO_ID=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest()[:16])' "$ROOT")
STATE=${SAIAKERA_PIPELINE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/pipelinek/$REPO_ID}
case "$STATE" in
    "$ROOT" | "$ROOT"/*)
        echo "refusing state root inside the worktree: $STATE (journal/control must stay outside the repo)" >&2
        exit 2
        ;;
esac
mkdir -p "$STATE/control"
export PIPELINE_CREDENTIALS_MASKING=required
echo "pipeline_state: $STATE"
echo "pipeline_db: $STATE/run.sqlite"
echo "pipeline_control_root: $STATE/control"

ACTION=${1:-}
case "$ACTION" in
    validate)
        exec pipelinek validate --compile-only "$PIPELINE"
        ;;
    run)
        exec pipelinek run --workspace "$ROOT" --db "$STATE/run.sqlite" \
            --control-root "$STATE/control" "$PIPELINE"
        ;;
    resume)
        exec pipelinek run --resume --workspace "$ROOT" --db "$STATE/run.sqlite" \
            --control-root "$STATE/control" "$PIPELINE"
        ;;
    rerun)
        exec pipelinek run --rerun --workspace "$ROOT" --db "$STATE/run.sqlite" \
            --control-root "$STATE/control" "$PIPELINE"
        ;;
    *)
        echo "usage: $0 validate|run|resume|rerun" >&2
        exit 2
        ;;
esac
