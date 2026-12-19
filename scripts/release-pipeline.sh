#!/usr/bin/env bash
# Run the Saiakera release pipeline through PipelineK (SAI-055).
#
# Usage:
#   ./scripts/release-pipeline.sh validate
#   ./scripts/release-pipeline.sh run
#   ./scripts/release-pipeline.sh resume
#   ./scripts/release-pipeline.sh rerun
#   ./scripts/release-pipeline.sh certification validate|run|resume|rerun
#       Cinematic certification entrypoint (SAI-066): same identity and
#       state-root rules, but pipelines/certification.pipeline.kts. The
#       academy evidence bundle root is exported as
#       SAIAKERA_CERT_EVIDENCE (default $STATE/certification) so the
#       PipelineK journal and the retained evidence stay together.
#
#   SAIAKERA_PUBLISH=dry-run ./scripts/release-pipeline.sh run   # gate + dry
#   SAIAKERA_PUBLISH=1       ./scripts/release-pipeline.sh run   # gate + real
#
#   SAIAKERA_TARGET=x86_64-unknown-linux-musl ./scripts/release-pipeline.sh run
#       # SAI-084: package the static musl candidate (plan-time bridge
#       # in pipelines/release.pipeline.kts; unset = host target)
#   SAIAKERA_ROLLBACK_ARCHIVE=/path/older.tar.gz ./scripts/release-pipeline.sh run
#       # SAI-084: supply an older candidate so the certified run
#       # exercises rollback_restores_bytes instead of NOT_RUN
#   SAIAKERA_PROFILE=baseline|physics|both ./scripts/release-pipeline.sh run
#       # SAI-095: package/verify the locked CPU baseline, the
#       # optional physics profile (--features mcp,rapier-backend),
#       # or both archives into dist/release (default: baseline,
#       # preserving the pre-SAI-095 single-archive behaviour)
#   SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE=/path/older-physics.tar.gz \
#       ./scripts/release-pipeline.sh run
#       # SAI-095: older physics-profile candidate paired with the
#       # physics archive in the verify loop (unset = that
#       # archive's rollback_restores_bytes is declared NOT_RUN)
#
# This wrapper only resolves the real PipelineK binary, prints its
# identity, and pins the durable journal + control root to a state
# directory OUTSIDE the repository (XDG state, keyed by the canonical
# worktree path; override with SAIAKERA_PIPELINE_STATE). It refuses a
# state root inside the worktree. Credential masking is forced to
# `required` for every run. The pipeline definitions live in
# pipelines/release.pipeline.kts and pipelines/certification.pipeline.kts;
# contract and evidence rules are in docs/RELEASE-PIPELINE.md.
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
MODE=release
if [ "${1:-}" = certification ]; then
    MODE=certification
    PIPELINE="$ROOT/pipelines/certification.pipeline.kts"
    shift
fi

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
echo "pipeline_mode: $MODE"
echo "pipeline_target: ${SAIAKERA_TARGET:-host-default}"
echo "pipeline_profile: ${SAIAKERA_PROFILE:-baseline}"
if [ -n "${SAIAKERA_ROLLBACK_ARCHIVE:-}" ]; then
    echo "pipeline_rollback_archive: $SAIAKERA_ROLLBACK_ARCHIVE"
else
    echo "pipeline_rollback_archive: unset (baseline rollback_restores_bytes will be NOT_RUN)"
fi
if [ -n "${SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE:-}" ]; then
    echo "pipeline_physics_rollback_archive: $SAIAKERA_PHYSICS_ROLLBACK_ARCHIVE"
else
    echo "pipeline_physics_rollback_archive: unset (physics rollback_restores_bytes will be NOT_RUN)"
fi
if [ "$MODE" = certification ]; then
    SAIAKERA_CERT_EVIDENCE=${SAIAKERA_CERT_EVIDENCE:-$STATE/certification}
    export SAIAKERA_CERT_EVIDENCE
    echo "certification_evidence_root: $SAIAKERA_CERT_EVIDENCE"
fi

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
        echo "usage: $0 [certification] validate|run|resume|rerun" >&2
        exit 2
        ;;
esac
