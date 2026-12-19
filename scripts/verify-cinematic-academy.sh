#!/usr/bin/env bash
# Cinematic academy certification gate (SAI-065 base, SAI-066 evidence).
#
# Required certification (this script, exit 0 only if all pass):
#   targeted --lib unit filters, native CLI (capabilities, inspect/plan,
#   cinematic compile, --context, --continuity, propose/preview/reverse),
#   clean academy export byte-identical to the in-repo course, every
#   lesson guarantee (01 inspect/plan, 02-05 compositions, 06 continuity,
#   07 proposal round-trip + stale rejection, 08 context, 09 timeline),
#   and no-overwrite collisions (academy export and compile output).
# Optional video (ffmpeg/ffprobe): when both are on PATH, the rehearsal
#   render, ffprobe checks and the modules destination collision run as
#   the separate VIDEO guarantee; when either is missing the result is
#   NOT_RUN -- never PASS, and never a required-certification failure.
# NOT_RUN here: the lesson-08 fresh-agent pilot (no session launched).
# Full regression is NOT run by this gate and is recorded separately
#   (`./scripts/gates.sh g2`; the certification PipelineK pipeline has a
#   dedicated full-regression stage). It is never counted PASS here.
#
# Evidence bundle (retained outside temporary cleanup): every run writes
#   manifest.json + summary.md + logs/ + artifacts/ (with digests) to
#   $SAIAKERA_CERT_EVIDENCE, else $STATE/certification where STATE is
#   $SAIAKERA_PIPELINE_STATE, else the SAI-055 default
#   ${XDG_STATE_HOME:-~/.local/state}/pipelinek/<sha256(worktree)[:16]>.
#   A bundle is also linked as latest/ in that certification root. The
#   evidence root must be outside this worktree (refused otherwise).
#   Scratch work lives under target/.tmp (gates.sh style) and is removed
#   on exit; CARGO_TARGET_DIR is forced to $PWD/target like gates.sh.
#
# Exit codes: 0 required PASS (video PASS or NOT_RUN), 1 required FAIL
# or present-ffmpeg video FAIL, 2 evidence root inside the worktree.
set -u
cd "$(dirname "$0")/.." || exit 1
ROOT=$PWD
export CARGO_TARGET_DIR="$ROOT/target"
mkdir -p "$CARGO_TARGET_DIR/.tmp"
export TMPDIR="$CARGO_TARGET_DIR/.tmp"
BIN="$CARGO_TARGET_DIR/release/saiakera"

REPO_ID=$(python3 -c 'import hashlib,sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest()[:16])' "$ROOT")
STATE_ROOT=${SAIAKERA_PIPELINE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/pipelinek/$REPO_ID}
EVIDENCE_ROOT=${SAIAKERA_CERT_EVIDENCE:-$STATE_ROOT/certification}
case "$EVIDENCE_ROOT" in
    /*) ;;
    *) EVIDENCE_ROOT="$ROOT/$EVIDENCE_ROOT" ;;
esac
case "$EVIDENCE_ROOT" in
    "$ROOT" | "$ROOT"/*)
        echo "refusing evidence root inside the worktree: $EVIDENCE_ROOT (use SAIAKERA_CERT_EVIDENCE or SAIAKERA_PIPELINE_STATE outside the repo)" >&2
        exit 2
        ;;
esac

REVISION=$(git rev-parse HEAD 2>/dev/null || echo unknown)
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then DIRTY=true; else DIRTY=false; fi
STARTED_AT=$(date -u +%Y-%m-%dT%H:%M:%SZ)
T0=$(date +%s%N)
BUNDLE_NAME="$(date -u +%Y%m%dT%H%M%SZ)-$(printf '%s' "$REVISION" | cut -c1-12)-$$"
BUNDLE="$EVIDENCE_ROOT/$BUNDLE_NAME"
mkdir -p "$BUNDLE/logs" "$BUNDLE/artifacts" "$EVIDENCE_ROOT" || exit 1
WORK=$(mktemp -d "$CARGO_TARGET_DIR/.tmp/cert-XXXXXX")
COURSE="$WORK/course"
STEPS="$BUNDLE/steps.tsv"
GUARANTEES="$BUNDLE/guarantees.tsv"
: >"$STEPS"; : >"$GUARANTEES"
REQUIRED_FAILS=0
VIDEO_FAILS=0
VIDEO_RESULT=NOT_RUN
FINALISED=0

ahora_ns() { date +%s%N; }
segundos() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f", (b - a) / 1000000000 }'; }
san() { printf '%s' "$1" | tr '\t\n\r' '   '; }

record_step() { # name category expected exit duration result command-display
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$(san "$1")" "$(san "$2")" "$(san "$3")" "$(san "$4")" "$(san "$5")" "$(san "$6")" "$(san "${7:-}")" >>"$STEPS"
}
guarantee() { # name result detail
    printf '%s\t%s\t%s\n' "$(san "$1")" "$(san "$2")" "$(san "$3")" >>"$GUARANTEES"
    echo "GUARANTEE name=$1 result=$2 detail=$(san "$3")"
}
count_fail() { # category -> increments the matching counter on FAIL record
    if [ "$2" = FAIL ]; then
        if [ "$1" = video ]; then VIDEO_FAILS=$((VIDEO_FAILS + 1)); else REQUIRED_FAILS=$((REQUIRED_FAILS + 1)); fi
    fi
}
run_step() { # name category expected cmd...
    local name=$1 cat=$2 esperado=$3; shift 3
    local log="$BUNDLE/logs/$name.log" t0 t1 rc resultado=PASS
    t0=$(ahora_ns)
    echo "== [$name] $*"
    "$@" 2>&1 | tee "$log"
    rc=${PIPESTATUS[0]}
    t1=$(ahora_ns)
    if [ "$rc" -ne "$esperado" ]; then resultado=FAIL; fi
    record_step "$name" "$cat" "$esperado" "$rc" "$(segundos "$t0" "$t1")" "$resultado" "$(printf '%q ' "$@")"
    count_fail "$cat" "$resultado"
    echo "STEP name=$name exit=$rc expected=$esperado duration_s=$(segundos "$t0" "$t1") result=$resultado"
    return 0
}
run_bin() { # name category expected outfile cmd...
    local name=$1 cat=$2 esperado=$3 outfile=$4; shift 4
    local errlog="$BUNDLE/logs/$name.stderr" t0 t1 rc resultado=PASS
    mkdir -p "$(dirname "$outfile")"
    t0=$(ahora_ns)
    echo "== [$name] $*"
    "$@" >"$outfile" 2>"$errlog"
    rc=$?
    t1=$(ahora_ns)
    if [ -s "$errlog" ]; then cat "$errlog" >&2; fi
    if [ "$rc" -ne "$esperado" ]; then resultado=FAIL; fi
    record_step "$name" "$cat" "$esperado" "$rc" "$(segundos "$t0" "$t1")" "$resultado" "$(printf '%q ' "$@")"
    count_fail "$cat" "$resultado"
    echo "STEP name=$name exit=$rc expected=$esperado duration_s=$(segundos "$t0" "$t1") result=$resultado"
    return 0
}
assert_json() { # name category outfile python-fragment
    local name=$1 cat=$2 outfile=$3 frag=$4
    local t0 t1 rc resultado=PASS
    t0=$(ahora_ns)
    python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
$frag
" "$outfile" >"$BUNDLE/logs/$name.assert.log" 2>&1
    rc=$?
    t1=$(ahora_ns)
    if [ "$rc" -ne 0 ]; then resultado=FAIL; cat "$BUNDLE/logs/$name.assert.log" >&2; fi
    record_step "$name" "$cat" 0 "$rc" "$(segundos "$t0" "$t1")" "$resultado" "python3 assert_json $outfile"
    count_fail "$cat" "$resultado"
    echo "STEP name=$name exit=$rc expected=0 duration_s=$(segundos "$t0" "$t1") result=$resultado"
    return 0
}
assert_contains() { # name category needle file...
    local name=$1 cat=$2 needle=$3; shift 3
    local t0 t1 rc resultado=PASS
    t0=$(ahora_ns)
    python3 -c "
import sys
text = ''
for p in sys.argv[2:]:
    try: text += open(p, errors='replace').read() + chr(10)
    except FileNotFoundError: pass
assert sys.argv[1] in text, f'needle not found: {sys.argv[1]!r}'
" "$needle" "$@" >"$BUNDLE/logs/$name.assert.log" 2>&1
    rc=$?
    t1=$(ahora_ns)
    if [ "$rc" -ne 0 ]; then resultado=FAIL; cat "$BUNDLE/logs/$name.assert.log" >&2; fi
    record_step "$name" "$cat" 0 "$rc" "$(segundos "$t0" "$t1")" "$resultado" "python3 assert_contains $needle $*"
    count_fail "$cat" "$resultado"
    echo "STEP name=$name exit=$rc expected=0 duration_s=$(segundos "$t0" "$t1") result=$resultado"
    return 0
}

finalise() {
    [ "$FINALISED" -eq 1 ] && return 0
    FINALISED=1
    local finished_at elapsed
    finished_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    elapsed=$(segundos "$T0" "$(ahora_ns)")
    mkdir -p "$BUNDLE/artifacts"
    [ -d "$WORK/compiled" ] && cp -a "$WORK/compiled" "$BUNDLE/artifacts/compiled"
    [ -d "$WORK/proposals" ] && cp -a "$WORK/proposals" "$BUNDLE/artifacts/proposals"
    [ -d "$WORK/out" ] && cp -a "$WORK/out" "$BUNDLE/artifacts/out"
    [ -f "$WORK/station.mp4" ] && cp -a "$WORK/station.mp4" "$BUNDLE/artifacts/station.mp4"
    if [ -d "$COURSE" ]; then
        (cd "$COURSE" && find . -type f -print0 | LC_ALL=C sort -z | while IFS= read -r -d '' f; do
            printf '%s\t%s\t%s\n' "${f#./}" "$(stat -c %s "$f")" "$(sha256sum "$f" | cut -d' ' -f1)"
        done) >"$BUNDLE/export-manifest.tsv" 2>/dev/null || true
    fi
    local bin_sha=missing bin_size=0
    if [ -f "$BIN" ]; then
        bin_sha=$(sha256sum "$BIN" | cut -d' ' -f1)
        bin_size=$(stat -c %s "$BIN")
    fi
    if [ "$VIDEO_RESULT" = NOT_RUN ] && [ "$VIDEO_FAILS" -gt 0 ]; then VIDEO_RESULT=FAIL; fi
    local required_result=PASS
    [ "$REQUIRED_FAILS" -gt 0 ] && required_result=FAIL
    python3 - "$BUNDLE" "$STEPS" "$GUARANTEES" <<PYEOF
import hashlib, json, os, sys
bundle, steps_path, guarantees_path = sys.argv[1], sys.argv[2], sys.argv[3]
env = {
    "revision": "$REVISION", "dirty": "$DIRTY" == "true",
    "binary_path": "$BIN", "binary_sha256": "$bin_sha", "binary_bytes": int("$bin_size"),
    "started_at": "$STARTED_AT", "finished_at": "$finished_at", "elapsed_s": float("$elapsed"),
    "rustc": os.popen("rustc --version 2>/dev/null").read().strip(),
    "cargo": os.popen("cargo --version 2>/dev/null").read().strip(),
    "ffmpeg": (os.popen("ffmpeg -version 2>/dev/null").read().strip().splitlines() or [None])[0],
    "ffprobe_present": os.popen("command -v ffprobe >/dev/null 2>&1 && echo yes || echo no").read().strip() == "yes",
    "state_root": "$STATE_ROOT", "evidence_root": "$EVIDENCE_ROOT",
    "bundle": os.path.basename(bundle),
    "required_result": "$required_result", "video_result": "$VIDEO_RESULT",
    "required_fails": int("$REQUIRED_FAILS"), "video_fails": int("$VIDEO_FAILS"),
}
if not env["ffmpeg"]:
    env["ffmpeg"] = None
steps = []
for line in open(steps_path, errors="replace"):
    parts = line.rstrip("\n").split("\t")
    if len(parts) < 6:
        continue
    name, cat, exp, code, dur, result = parts[:6]
    steps.append({"name": name, "category": cat, "expected_exit": None if exp == "-" else int(exp),
                  "exit_code": None if code == "-" else int(code),
                  "duration_s": float(dur) if dur else 0.0, "result": result,
                  "command": "\t".join(parts[6:]) if len(parts) > 6 else ""})
guarantees = []
for line in open(guarantees_path, errors="replace"):
    parts = line.rstrip("\n").split("\t")
    if len(parts) >= 3:
        guarantees.append({"name": parts[0], "result": parts[1], "detail": "\t".join(parts[2:])})
artifacts = []
for dirpath, _dirs, files in os.walk(os.path.join(bundle, "artifacts")):
    for fn in sorted(files):
        p = os.path.join(dirpath, fn)
        data = open(p, "rb").read()
        artifacts.append({"path": os.path.relpath(p, bundle), "bytes": len(data),
                          "sha256": hashlib.sha256(data).hexdigest()})
manifest = {
    "schema": "saiakera.certification-evidence.v1",
    "revision": env["revision"], "dirty_tracked_tree": env["dirty"],
    "binary": {"path": env["binary_path"], "sha256": env["binary_sha256"], "bytes": env["binary_bytes"]},
    "toolchain": {"rustc": env["rustc"], "cargo": env["cargo"], "ffmpeg": env["ffmpeg"], "ffprobe_present": env["ffprobe_present"]},
    "started_at": env["started_at"], "finished_at": env["finished_at"], "elapsed_s": env["elapsed_s"],
    "state_root": env["state_root"], "evidence_root": env["evidence_root"], "bundle": env["bundle"],
    "required_result": env["required_result"], "video_result": env["video_result"],
    "full_regression_result": "NOT_RUN",
    "full_regression_note": "Recorded separately via scripts/gates.sh g2; not run by this gate, never counted PASS here.",
    "counts": {"required_fails": env["required_fails"], "video_fails": env["video_fails"]},
    "steps": steps, "guarantees": guarantees, "artifacts": artifacts,
}
open(os.path.join(bundle, "manifest.json"), "w").write(json.dumps(manifest, indent=2) + "\n")
lines = ["# Cinematic academy certification evidence", "",
         f"- revision: {env['revision']} (dirty_tracked_tree: {str(env['dirty']).lower()})",
         f"- binary: {env['binary_path']} sha256={env['binary_sha256']} bytes={env['binary_bytes']}",
         f"- started_at: {env['started_at']} finished_at: {env['finished_at']} elapsed_s: {env['elapsed_s']}",
         f"- evidence bundle: {env['evidence_root']}/{env['bundle']}",
         f"- required_result: {env['required_result']} video_result: {env['video_result']} full_regression_result: NOT_RUN",
         "", "## Guarantees", "", "| Guarantee | Result | Detail |", "|---|---|---|"]
for g in guarantees:
    lines.append(f"| {g['name']} | {g['result']} | {g['detail']} |")
lines += ["", "## Steps", "", "| Step | Exit | Expected | Duration s | Result |", "|---|---:|---:|---:|---|"]
for s in steps:
    lines.append(f"| {s['name']} | {s['exit_code']} | {s['expected_exit']} | {s['duration_s']:.2f} | {s['result']} |")
lines += ["", "## Artifacts", "", "| Path | Bytes | SHA256 |", "|---|---:|---|"]
for a in artifacts:
    lines.append(f"| {a['path']} | {a['bytes']} | {a['sha256']} |")
open(os.path.join(bundle, "summary.md"), "w").write("\n".join(lines) + "\n")
PYEOF
    ln -sfn "$BUNDLE_NAME" "$EVIDENCE_ROOT/latest" 2>/dev/null || true
    echo "CERT-RESULT required=$required_result video=$VIDEO_RESULT full_regression=NOT_RUN elapsed_s=$elapsed evidence=$BUNDLE"
    echo "Evidence bundle: $BUNDLE"
    echo "Evidence summary: $BUNDLE/summary.md"
    echo "Evidence manifest: $BUNDLE/manifest.json"
}

on_exit() {
    local rc=$?
    if [ "$FINALISED" -eq 0 ]; then
        guarantee gate-aborted FAIL "script exited before normal finalisation (exit $rc)"
        REQUIRED_FAILS=$((REQUIRED_FAILS + 1))
        finalise
    fi
    rm -rf "$WORK"
    exit "$rc"
}
trap on_exit EXIT

# --- Targeted unit filters (existing gate layer; full suite is g2, separate) ---
run_step unit-cinematic_project required 0 cargo test --locked --lib cinematic_project
run_step unit-narrative_continuity required 0 cargo test --locked --lib narrative_continuity
run_step unit-creative_proposal required 0 cargo test --locked --lib creative_proposal
run_step unit-academy required 0 cargo test --locked --lib academy

# --- Native binary ---
# build.rs embeds git HEAD when the build script runs; a cached binary
# from an earlier commit would attest that older revision while the
# bundle names HEAD. If the existing binary's embedded revision is not
# HEAD, touch build.rs (mtime only; the tracked tree stays clean) so
# the build below re-embeds HEAD. Fast path: matching or missing
# binary builds as usual.
if [ -x "$BIN" ] && [ "$REVISION" != unknown ]; then
    bin_rev=$("$BIN" version 2>/dev/null | sed -n 's/.*(\([0-9a-f]*\))$/\1/p')
    if [ -n "$bin_rev" ] && [ "$bin_rev" != "$REVISION" ]; then
        echo "stale binary build_revision $bin_rev != HEAD $REVISION; forcing build-script rerun"
        touch build.rs
    fi
fi
before=$REQUIRED_FAILS
run_step build-release-mcp required 0 cargo build --release --locked --features mcp
if [ ! -x "$BIN" ]; then
    guarantee native-binary FAIL "release binary missing after build step"
    guarantee lesson01 FAIL "not run: binary missing"
    guarantee lesson02 FAIL "not run: binary missing"
    guarantee lesson03 FAIL "not run: binary missing"
    guarantee lesson04 FAIL "not run: binary missing"
    guarantee lesson05 FAIL "not run: binary missing"
    guarantee lesson06 FAIL "not run: binary missing"
    guarantee lesson07 FAIL "not run: binary missing"
    guarantee lesson08-pilot NOT_RUN "no fresh-agent session was launched"
    guarantee full-regression NOT_RUN "recorded separately via scripts/gates.sh g2; not run by this gate"
    finalise
    exit 1
fi
guarantee native-binary "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "cargo build --release --locked --features mcp"

before=$REQUIRED_FAILS
run_bin capabilities required 0 "$WORK/out/capabilities.json" "$BIN" capabilities --json
assert_json assert-capabilities required "$WORK/out/capabilities.json" "
assert d.get('cinematic', {}).get('operations'), 'cinematic operations missing'
assert any(o.get('name') == 'compose' for o in d['cinematic']['operations']), 'compose operation missing'
"
if [ "$REVISION" != unknown ]; then
    assert_contains assert-build-revision required "$REVISION" "$WORK/out/capabilities.json"
fi
guarantee native-cli-capabilities "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "capabilities --json advertises cinematic compose; build_revision matches HEAD"

# --- Clean export (native CLI, no checkout needed by the exported course) ---
before=$REQUIRED_FAILS
run_bin academy-export required 0 "$WORK/out/academy-export.json" "$BIN" cinematic --academy "$COURSE"
assert_json assert-export-marker required "$WORK/out/academy-export.json" "
assert d.get('files', 0) > 0, 'export reported no files'
"
run_step assert-export-identical required 0 python3 - "$ROOT" "$COURSE" <<'PYEOF'
import pathlib, sys
repo, course = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
assert (course / ".saiakera-complete").is_file(), "completion marker missing"
exported = {p.relative_to(course) for p in course.rglob("*") if p.is_file() and p.name != ".saiakera-complete"}
expected = {p.relative_to(repo) for p in (repo / "docs/examples/action-cinema").rglob("*") if p.is_file()}
expected.add(pathlib.Path("docs/MANUAL.es.md"))
assert exported == expected, f"export set differs: extra={sorted(map(str, exported-expected))} missing={sorted(map(str, expected-exported))}"
for rel in sorted(expected):
    assert (course / rel).read_bytes() == (repo / rel).read_bytes(), f"byte mismatch: {rel}"
print(f"export identical: {len(expected)} files")
PYEOF
guarantee clean-export "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "cinematic --academy export byte-identical to in-repo course plus MANUAL; marker present"

AC="$COURSE/docs/examples/action-cinema"

# --- Lesson 01: inspect starter (expected 2, F72) / solution (0), plan patch ---
before=$REQUIRED_FAILS
run_bin inspect01-starter required 2 "$WORK/out/inspect01-starter.json" "$BIN" inspect "$AC/01-pillar-reveal/starter.json"
assert_json assert-inspect01-starter required "$WORK/out/inspect01-starter.json" "
ev = d['evaluation']
assert ev['first_failure'] and ev['first_failure'][0] == 72, ev.get('first_failure')
assert ev['passed'] is False
"
run_bin inspect01-solution required 0 "$WORK/out/inspect01-solution.json" "$BIN" inspect "$AC/01-pillar-reveal/solution.json"
assert_json assert-inspect01-solution required "$WORK/out/inspect01-solution.json" "
ev = d['evaluation']
assert ev['passed'] is True and ev['failed_frames'] == 0, ev
"
run_bin plan01-starter required 0 "$WORK/out/plan01-starter.json" "$BIN" plan "$AC/01-pillar-reveal/starter.json"
assert_json assert-plan01 required "$WORK/out/plan01-starter.json" "
assert d.get('patch') is not None and d['patch'].get('end_cm') == 550, d.get('patch')
"
guarantee lesson01 "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "inspect starter exit2 F72 occluded, solution exit0 passed, plan patch end_cm 550 (lab/guide covered by g2/g3)"

# --- Lessons 02-05: compile starter/solution compositions in the export ---
mkdir -p "$WORK/compiled" "$WORK/out"
for lesson in 02-time-study 03-dojo-continuity 04-station-duel 05-road-chase; do
    before=$REQUIRED_FAILS
    for variant in starter solution; do
        # NOTE: the stdout capture must differ from the command's OUTPUT.json
        # argument; reusing it would pre-create the destination and the
        # no-overwrite publish would (correctly) refuse the compile.
        run_bin "compile-$lesson-$variant" required 0 "$WORK/out/compile-$lesson-$variant.stdout" \
            "$BIN" cinematic "$AC/project.json" "$AC/$lesson/$variant.composition.json" "$WORK/compiled/$lesson-$variant.json"
        assert_json "assert-compile-$lesson-$variant" required "$WORK/compiled/$lesson-$variant.json" "
assert isinstance(d, dict) and d, 'compiled document empty'
"
    done
    guarantee "lesson-$lesson" "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "starter and solution compositions compile via native CLI in clean export"
done

# --- Lesson 06: narrative continuity starter (expected 2) / solution (0) ---
before=$REQUIRED_FAILS
run_bin continuity06-starter required 2 "$WORK/out/continuity06-starter.json" "$BIN" cinematic --continuity "$AC/06-narrative-continuity/starter.json"
assert_json assert-continuity06-starter required "$WORK/out/continuity06-starter.json" "
assert d.get('conflict') is True
codes = {x.get('code') for x in d.get('diagnostics', [])}
assert {'unexplained_change', 'lost_object'} <= codes, codes
"
run_bin continuity06-solution required 0 "$WORK/out/continuity06-solution.json" "$BIN" cinematic --continuity "$AC/06-narrative-continuity/solution.json"
assert_json assert-continuity06-solution required "$WORK/out/continuity06-solution.json" "
assert d.get('conflict') is False
"
guarantee lesson06 "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "starter exit2 conflict unexplained_change+lost_object, solution exit0 no conflict"

# --- Lesson 08 (context part): revision-bound station context ---
before=$REQUIRED_FAILS
run_bin context04 required 0 "$WORK/out/context04.json" "$BIN" cinematic --context "$AC/project.json" "$AC/04-station-duel/starter.composition.json"
assert_json assert-context04 required "$WORK/out/context04.json" "
assert d.get('schema') == 'saiakera.cinematic-context.v1', d.get('schema')
"
guarantee lesson08-context "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "cinematic --context station starter exit0 schema saiakera.cinematic-context.v1"

# --- Lesson 07: propose -> preview == solution, reverse -> restored == starter ---
before=$REQUIRED_FAILS
mkdir -p "$WORK/proposals"
run_bin propose07 required 0 "$WORK/proposals/proposal.json" "$BIN" cinematic --propose "$AC/03-dojo-continuity/starter.json" "$AC/03-dojo-continuity/solution.json" "Preserve direction"
run_bin preview07 required 0 "$WORK/proposals/candidate.json" "$BIN" cinematic --preview-proposal "$AC/03-dojo-continuity/starter.json" "$WORK/proposals/proposal.json"
run_step assert-candidate-eq-solution required 0 python3 - "$WORK/proposals/candidate.json" "$AC/03-dojo-continuity/solution.json" <<'PYEOF'
import json, sys
assert json.load(open(sys.argv[1])) == json.load(open(sys.argv[2])), "candidate != solution"
print("candidate == solution (JSON values)")
PYEOF
run_bin reverse07 required 0 "$WORK/proposals/reverse.json" "$BIN" cinematic --reverse-proposal "$WORK/proposals/proposal.json"
run_bin restored07 required 0 "$WORK/proposals/restored.json" "$BIN" cinematic --preview-proposal "$WORK/proposals/candidate.json" "$WORK/proposals/reverse.json"
run_step assert-restored-eq-starter required 0 python3 - "$WORK/proposals/restored.json" "$AC/03-dojo-continuity/starter.json" <<'PYEOF'
import json, sys
assert json.load(open(sys.argv[1])) == json.load(open(sys.argv[2])), "restored != starter"
print("restored == starter (JSON values)")
PYEOF
guarantee lesson07-proposals "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "propose/preview/reverse round-trip: candidate==solution and restored==starter as JSON values"

# --- Negative probe: stale proposal rejected (expected exit 1, stale_proposal) ---
before=$REQUIRED_FAILS
run_bin stale07 required 1 "$WORK/out/stale07.json" "$BIN" cinematic --preview-proposal "$AC/03-dojo-continuity/solution.json" "$WORK/proposals/proposal.json"
assert_contains assert-stale07 required stale_proposal "$WORK/out/stale07.json" "$BUNDLE/logs/stale07.stderr"
guarantee lesson07-stale-rejection "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "preview of proposal against moved base (solution) exit1 stale_proposal"

# --- Negative probes: no-overwrite collisions leave destinations untouched ---
before=$REQUIRED_FAILS
marker_before=$(sha256sum "$COURSE/.saiakera-complete" 2>/dev/null | cut -d' ' -f1)
count_before=$(find "$COURSE" -type f | wc -l)
run_bin academy-collision required 1 "$WORK/out/academy-collision.json" "$BIN" cinematic --academy "$COURSE"
marker_after=$(sha256sum "$COURSE/.saiakera-complete" 2>/dev/null | cut -d' ' -f1)
count_after=$(find "$COURSE" -type f | wc -l)
if [ "$marker_before" = "$marker_after" ] && [ "$count_before" = "$count_after" ]; then
    record_step assert-academy-collision-untouched required 0 0 0.00 PASS "sha256+count unchanged after refused export"
    echo "STEP name=assert-academy-collision-untouched exit=0 expected=0 duration_s=0.00 result=PASS"
else
    record_step assert-academy-collision-untouched required 0 1 0.00 FAIL "export changed after refused collision"
    count_fail required FAIL
    echo "STEP name=assert-academy-collision-untouched exit=1 expected=0 duration_s=0.00 result=FAIL" >&2
fi
guarantee no-overwrite-academy-export "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "second --academy into same destination exit1; marker digest and file count unchanged"

before=$REQUIRED_FAILS
compile_target="$WORK/compiled/03-dojo-continuity-starter.json"
digest_before=$(sha256sum "$compile_target" | cut -d' ' -f1)
run_bin compile-collision required 1 "$WORK/out/compile-collision.json" "$BIN" cinematic "$AC/project.json" "$AC/03-dojo-continuity/starter.composition.json" "$compile_target"
digest_after=$(sha256sum "$compile_target" | cut -d' ' -f1)
if [ "$digest_before" = "$digest_after" ]; then
    record_step assert-compile-collision-untouched required 0 0 0.00 PASS "sha256 unchanged after refused compile"
    echo "STEP name=assert-compile-collision-untouched exit=0 expected=0 duration_s=0.00 result=PASS"
else
    record_step assert-compile-collision-untouched required 0 1 0.00 FAIL "compiled output changed after refused collision"
    count_fail required FAIL
    echo "STEP name=assert-compile-collision-untouched exit=1 expected=0 duration_s=0.00 result=FAIL" >&2
fi
guarantee no-overwrite-compile-output "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "recompile into existing output exit1; file digest unchanged"

# --- Lesson 09: production timeline continuity (declared transition) ---
before=$REQUIRED_FAILS
run_bin continuity09-timeline required 0 "$WORK/out/continuity09-timeline.json" "$BIN" cinematic --continuity "$AC/production/timeline.json"
assert_json assert-continuity09 required "$WORK/out/continuity09-timeline.json" "
assert d.get('conflict') is False
assert any(x.get('code') == 'declared_transition' for x in d.get('diagnostics', [])), d.get('diagnostics')
"
guarantee lesson09-timeline "$([ "$REQUIRED_FAILS" -eq "$before" ] && echo PASS || echo FAIL)" "production timeline exit0, conflict false, declared_transition present (montage limits in SAI-065 certification)"

# --- Optional video: present tool must work; missing tool is NOT_RUN, never PASS ---
if command -v ffmpeg >/dev/null 2>&1 && command -v ffprobe >/dev/null 2>&1; then
    VIDEO_FAILS_BEFORE=$VIDEO_FAILS
    run_bin video-rehearsal video 0 "$WORK/out/video-rehearsal.json" "$BIN" modules "$WORK/compiled/04-station-duel-solution.json" --rehearsal "$WORK/station.mp4"
    run_step video-ffprobe-station video 0 ffprobe -v error -show_streams "$WORK/station.mp4"
    assert_contains assert-video-codec video h264 "$BUNDLE/logs/video-ffprobe-station.log"
    run_step video-ffprobe-montage video 0 ffprobe -v error -show_entries stream=codec_name -of csv=p=0 "$AC/production/final-montage.mp4"
    assert_contains assert-montage-codec video h264 "$BUNDLE/logs/video-ffprobe-montage.log"
    vdigest_before=$(sha256sum "$WORK/station.mp4" 2>/dev/null | cut -d' ' -f1)
    run_bin video-collision video 1 "$WORK/out/video-collision.json" "$BIN" modules "$WORK/compiled/04-station-duel-solution.json" --rehearsal "$WORK/station.mp4"
    vdigest_after=$(sha256sum "$WORK/station.mp4" 2>/dev/null | cut -d' ' -f1)
    if [ -n "$vdigest_before" ] && [ "$vdigest_before" = "$vdigest_after" ]; then
        record_step assert-video-collision-untouched video 0 0 0.00 PASS "sha256 unchanged after refused rehearsal render"
        echo "STEP name=assert-video-collision-untouched exit=0 expected=0 duration_s=0.00 result=PASS"
    else
        record_step assert-video-collision-untouched video 0 1 0.00 FAIL "station.mp4 changed after refused collision"
        count_fail video FAIL
        echo "STEP name=assert-video-collision-untouched exit=1 expected=0 duration_s=0.00 result=FAIL" >&2
    fi
    if [ "$VIDEO_FAILS" -eq "$VIDEO_FAILS_BEFORE" ]; then VIDEO_RESULT=PASS; else VIDEO_RESULT=FAIL; fi
    guarantee video-optional "$VIDEO_RESULT" "ffmpeg/ffprobe present: rehearsal render + ffprobe (station and shipped montage) + destination collision"
else
    record_step video-ffmpeg video - - 0.00 NOT_RUN "ffmpeg/ffprobe missing from PATH"
    VIDEO_RESULT=NOT_RUN
    guarantee video-optional NOT_RUN "ffmpeg or ffprobe missing from PATH; video checks NOT_RUN, never PASS"
fi

guarantee lesson08-pilot NOT_RUN "no fresh-agent session was launched; underlying CLI commands are certified above (SAI-065 pilot residue)"
guarantee full-regression NOT_RUN "recorded separately via scripts/gates.sh g2; not run by this gate and never counted PASS here"

finalise
if [ "$REQUIRED_FAILS" -gt 0 ] || [ "$VIDEO_RESULT" = FAIL ]; then
    exit 1
fi
exit 0

