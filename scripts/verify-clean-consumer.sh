#!/usr/bin/env bash
# Verify a Saiakera release candidate from its extracted bytes in
# a clean consumer (SAI-054; cinematic requalification SAI-068;
# portable-distribution recertification SAI-084): no Rust, no
# source checkout. The cinematic surface added since SAI-054 is
# exercised from the packaged bytes only: the embedded academy
# export, cinematic compile/context/impact/continuity/proposals,
# the folder catalog (including packaged standard and procedural
# recipe documents and the harbor scene), the lab Director View
# report, and the MCP cinematic tools. SAI-084 additionally
# re-measures binary linkage (a musl candidate must be static),
# pins the academy export count, verifies the procedural recipe
# surface honestly (recipes validate through --catalog-folder;
# standard kind/clip documents are library SDK documents shipped
# digest-locked, see below), checks the declared-not-bundled GPU
# companion requirements, and proves the older rollback binary
# still runs before byte restoration is claimed.
#
# Usage:
#   ./scripts/verify-clean-consumer.sh ARCHIVE.tar.gz \
#       [--rollback OLDER.tar.gz] [--work DIR] [--clean]
#
# The archive is extracted under --work (default:
# dist/consumer-sim, inside this worktree; paths outside the
# worktree are refused so nothing lands in a full /tmp). All
# candidate invocations run under `env -i PATH=/usr/bin:/bin`
# with HOME pointed at the simulation, so cargo/rustc are absent
# by construction; ffmpeg/ffprobe are used only when present in
# that PATH, and their absence downgrades the video guarantees
# to NOT_RUN instead of faking them.
#
# Guarantees (each printed as PASS/FAIL/NOT_RUN):
#   no_cargo_in_consumer_env, internal_sha256sums, layout_allowlist,
#   help, version, static_linkage, doctor, schema_equality,
#   init_inspect_plan, puerto_regression (diagnose F72), lab, demo,
#   guide_ffmpeg, capabilities_cinematic, capability_discovery_honesty,
#   cinematic_academy_export,
#   cinematic_smoke, cinematic_catalog_folder,
#   procedural_standard_catalog, gpu_companion_declaration,
#   physics_profile_declaration, lesson_profile_declaration,
#   lesson_cpu_encode, lesson_legibility, director_view_lab,
#   articulated_fixture_smoke, determinism_rerun, mcp_handshake,
#   update_reinstall_preserves_projects, uninstall_preserves_projects,
#   rollback_restores_bytes
# SAI-095 adds the last four physics/articulated guarantees:
# physics_profile_declaration pins VERSION.json's profile block
# (baseline features [mcp] vs optional physics [mcp,
# rapier-backend], parry-backend off, determinism scope);
# capability_discovery_honesty proves the extracted binary's
# version/capabilities/doctor JSON advertise NO compiled-in
# optional backend in either profile (the VERSION.json block is
# the declaration; the binary must not overclaim); the
# articulated smoke runs the SAI-094 bullet freeze/orbit frame
# mapping and Director sheet from packaged bytes (the fall bake
# itself is library-only and stays builder-test evidence);
# determinism_rerun replays the Director sheet twice and
# requires byte-identical HTML + JSON stdout, the rerun scope
# the product guarantees (bake SamePlatformBitIdentical replay
# is builder-test evidence; cross-platform bit-identity is
# never claimed).
# SAI-213 adds the lesson CPU profile: lesson_profile_declaration
# pins VERSION.json's lesson_profile block (lesson features
# [mcp, vector-render], font never bundled/downloaded, guide path);
# on a lesson archive, lesson_cpu_encode runs the packaged binary
# in the clean env with only an operator-supplied local font and
# the PATH media tools — encode, decode exactly 1,440 frames,
# broken-font and missing-encoder negative controls — and
# lesson_legibility reports the planning code-font size at the
# declared canvas separately from the frame checks. On
# baseline/physics archives both lesson runtime guarantees are
# NOT_RUN (portable plan/cues and the device_unavailable refusal
# are covered by the library tests and the doctor leg below).
# The exact allowlist is the 12 SAI-054 base files (13 in the
# lesson archive, which also ships docs/LESSON-CPU.md) plus every
# path VERSION.json declares under cinematic_academy_files and
# standard_files; any other extracted file fails the layout check.
# Procedural recipe *resolution to geometry* and motion
# rig/clip/IK/contact evaluation are library SDK surfaces with no
# CLI command at this revision (SAI-083 declares the same): the
# binary-side guarantees here are that every packaged standard
# document parses and is digest-locked, packaged recipe documents
# (standard boat; academy procedural boat/humanoid/sea-creature/
# station) load and validate through `cinematic --catalog-folder`
# — an invalid recipe is refused, never dropped — the packaged
# procedural folder catalog compiles the humanoid variant and
# reproduces the packaged harbor compile exactly, and compiled
# cinematic documents (trajectories included) measure through
# inspect/plan/lab. Standard kind/clip documents under
# share/saiakera/standard/{characters,vehicles,environments,
# actions}/ are library documents, not catalog-folder kind
# documents; claiming folder-catalog loadability for them would
# be false, so they are covered by parse + digest-lock here and
# by the library tests on the build machine (g2). The GPU
# companion is not in the archive: gpu_companion_declaration
# checks VERSION.json carries its measured requirements without
# overstating any unmeasured minimum.
# Exit code: 0 when no guarantee FAILs (NOT_RUN is declared, not
# hidden), 1 when any guarantee FAILs, 2 on usage errors.
# Rollback without --rollback is NOT_RUN (single archive supplied).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD

ARCHIVE_ARG=""
ROLLBACK_ARG=""
WORK_ARG=""
CLEAN=0
while [ $# -gt 0 ]; do
    case "$1" in
        --rollback) ROLLBACK_ARG=${2:?--rollback needs a value}; shift 2 ;;
        --rollback=*) ROLLBACK_ARG=${1#--rollback=}; shift ;;
        --work) WORK_ARG=${2:?--work needs a value}; shift 2 ;;
        --work=*) WORK_ARG=${1#--work=}; shift ;;
        --clean) CLEAN=1; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *)
            [ -z "$ARCHIVE_ARG" ] || { echo "multiple archives given" >&2; exit 2; }
            ARCHIVE_ARG=$1; shift ;;
    esac
done
[ -n "$ARCHIVE_ARG" ] || { echo "usage: ARCHIVE.tar.gz [--rollback OLDER.tar.gz] [--work DIR] [--clean]" >&2; exit 2; }

to_abs() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s/%s' "$REPO" "$1" ;;
    esac
}
ARCHIVE=$(to_abs "$ARCHIVE_ARG")
[ -f "$ARCHIVE" ] || { echo "archive not found: $ARCHIVE" >&2; exit 2; }
ROLLBACK=""
if [ -n "$ROLLBACK_ARG" ]; then
    ROLLBACK=$(to_abs "$ROLLBACK_ARG")
    [ -f "$ROLLBACK" ] || { echo "rollback archive not found: $ROLLBACK" >&2; exit 2; }
fi
WORK=$(to_abs "${WORK_ARG:-dist/consumer-sim}")
case "$WORK" in
    "$REPO"/*) ;;
    *) echo "refusing --work outside the worktree: $WORK" >&2; exit 2 ;;
esac

mkdir -p "$WORK/projects" "$WORK/home"
INSTALL="$WORK/install"
PROJECTS="$WORK/projects"
SIM_HOME="$WORK/home"
BIN="$INSTALL/bin/saiakera"
mkdir -p "$WORK/.tmp"
export TMPDIR="$WORK/.tmp"

RESULTS=()
record() { # name status detail
    RESULTS+=("$1=$2 $3")
    printf 'RESULT %s %s %s\n' "$1" "$2" "$3"
}
fails=0
record_fail() { fails=$((fails + 1)); record "$1" FAIL "$2"; }

# sim <cwd> <args...>: run the candidate under the clean env.
sim() {
    local cwd=$1
    shift
    (cd "$cwd" && env -i PATH=/usr/bin:/bin HOME="$SIM_HOME" \
        LANG=C.UTF-8 TMPDIR="$TMPDIR" "$BIN" "$@")
}
extract_to_install() { # archive
    rm -rf "$INSTALL"
    mkdir -p "$INSTALL"
    tar -xzf "$1" -C "$INSTALL" --strip-components=1
}
bin_sha() { sha256sum "$BIN" | awk '{print $1}'; }

echo "== clean consumer: $ARCHIVE"
echo "archive_sha256: $(sha256sum "$ARCHIVE" | awk '{print $1}')"
echo "archive_size_bytes: $(stat -c %s "$ARCHIVE")"
echo "work: $WORK"

# --- environment -------------------------------------------------
if env -i PATH=/usr/bin:/bin HOME="$SIM_HOME" sh -c 'command -v cargo' >/dev/null 2>&1; then
    record_fail no_cargo_in_consumer_env "cargo is present in the sim PATH; clean claim invalid"
else
    record no_cargo_in_consumer_env PASS "cargo absent under PATH=/usr/bin:/bin"
fi
HAS_FFMPEG=0
env -i PATH=/usr/bin:/bin sh -c 'command -v ffmpeg && command -v ffprobe' >/dev/null 2>&1 && HAS_FFMPEG=1
echo "ffmpeg_in_sim_path: $HAS_FFMPEG"

# --- extract + integrity + exact allowlist -----------------------
extract_to_install "$ARCHIVE"
if [ ! -x "$BIN" ]; then
    record_fail internal_sha256sums "bin/saiakera missing or not executable after extract"
    record_fail layout_allowlist "cannot check layout without the binary"
    echo "cannot continue without a binary" >&2
    printf '%s\n' "${RESULTS[@]}"
    exit 1
fi
if (cd "$INSTALL" && sha256sum -c SHA256SUMS) >"$WORK/sha256sum-check.txt" 2>&1; then
    record internal_sha256sums PASS "sha256sum -c SHA256SUMS ok ($(wc -l <"$WORK/sha256sum-check.txt") files digest-locked, incl. LICENSE-MIT $(stat -c %s "$INSTALL/LICENSE-MIT")B + LICENSE-APACHE $(stat -c %s "$INSTALL/LICENSE-APACHE")B + all recipe/catalog documents)"
else
    record_fail internal_sha256sums "sha256sum -c failed; see $WORK/sha256sum-check.txt"
fi

# Exact allowlist (SAI-068): the 12 SAI-054 base files plus the
# two declared trees. VERSION.json (written by the packager from
# the staged bytes) carries the sorted relative file lists; this
# check rebuilds the expected layout from that declaration and
# diffs it against the extracted tree, so any undeclared file,
# missing declared file, or unsafe list entry fails here.
LAYOUT_DETAIL=$(python3 - "$INSTALL" <<'PYEOF' 2>"$WORK/layout.err" || echo PARSE_ERROR
import json, pathlib, sys

install = pathlib.Path(sys.argv[1])
release = json.load(open(install / "VERSION.json"))


def checked_files(key, prefix):
    files = release.get(key)
    assert isinstance(files, list) and files, f"{key} missing or empty"
    assert files == sorted(files), f"{key} is not sorted"
    assert len(files) == len(set(files)), f"{key} has duplicates"
    for rel in files:
        parts = pathlib.PurePosixPath(rel).parts
        assert rel and not rel.startswith("/") and ".." not in parts, rel
    actual = sorted(
        str(p.relative_to(install / prefix))
        for p in (install / prefix).rglob("*")
        if p.is_file()
    ) if (install / prefix).is_dir() else []
    assert actual == files, f"{prefix} differs from declared {key}: extra={sorted(set(actual) - set(files))} missing={sorted(set(files) - set(actual))}"
    return [f"{prefix}/{rel}" for rel in files]


base = [
    "LICENSE-APACHE", "LICENSE-MIT", "SHA256SUMS", "VERSION.json",
    "bin/saiakera", "docs/MANUAL.es.md", "docs/QUICKSTART.md",
    "share/saiakera/examples/near.json",
    "share/saiakera/examples/puerto.json",
    "share/saiakera/examples/two-views.json",
    "share/saiakera/sbom.json", "share/saiakera/schema.json",
]
# SAI-213: the lesson archive alone ships its CPU guide.
if release.get("profile") == "lesson":
    base.append("docs/LESSON-CPU.md")
expected = sorted(
    base
    + checked_files("cinematic_academy_files", "share/saiakera/academy")
    + checked_files("standard_files", "share/saiakera/standard")
)
actual = sorted(
    str(p.relative_to(install)) for p in install.rglob("*") if p.is_file()
)
if actual != expected:
    print("extra:", sorted(set(actual) - set(expected)))
    print("missing:", sorted(set(expected) - set(actual)))
    sys.exit(1)
print(
    f"exact allowlist: {len(base)} base + "
    f"{len(release['cinematic_academy_files'])} academy + "
    f"{len(release['standard_files'])} standard = {len(expected)} files"
)
PYEOF
)
if [ "$LAYOUT_DETAIL" != "PARSE_ERROR" ]; then
    record layout_allowlist PASS "$LAYOUT_DETAIL"
else
    record_fail layout_allowlist "extracted layout differs from the exact declared allowlist: $(tail -n 1 "$WORK/layout.err" 2>/dev/null)"
fi

# --- help / version / doctor -------------------------------------
sim "$WORK" --help >"$WORK/help.txt" 2>"$WORK/help.err"
rc=$?
if [ "$rc" -eq 0 ] && grep -q 'init --template puerto' "$WORK/help.txt" \
    && grep -q 'saiakera version' "$WORK/help.txt"; then
    record help PASS "exit 0, $(wc -c <"$WORK/help.txt") bytes of help text"
else
    record_fail help "exit=$rc; help text missing expected commands"
fi

sim "$WORK" --version >"$WORK/version.txt" 2>&1
rc_plain=$?
sim "$WORK" version --json >"$WORK/version.json" 2>"$WORK/version.err"
rc_json=$?
VERSION_DETAIL=$(python3 - "$WORK/version.json" "$INSTALL/VERSION.json" "$rc_plain" "$rc_json" "$BIN" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, os, sys
rc_plain, rc_json = sys.argv[3], sys.argv[4]
if rc_plain != "0" or rc_json != "0":
    sys.exit(f"exit codes plain={rc_plain} json={rc_json}")
value = json.load(open(sys.argv[1]))
assert value["schema"] == "saiakera.version.v1", value
rev = value["build_revision"]
assert rev == "unknown" or (7 <= len(rev) <= 40 and all(c in "0123456789abcdef" for c in rev)), rev
release = json.load(open(sys.argv[2]))
for key in ("name", "version", "build_revision"):
    assert release[key] == value[key], (key, release[key], value[key])
# SAI-095: the shipped feature set is profile-exact — baseline
# is [mcp] only; the optional physics archive is
# [mcp, rapier-backend]. Anything else (including a baseline
# silently carrying rapier) fails here.
profile = release.get("profile")
expected_features = {"baseline": ["mcp"], "physics": ["mcp", "rapier-backend"], "lesson": ["mcp", "vector-render"]}.get(profile)
assert expected_features is not None, f"unknown profile {profile!r}"
assert release["features"] == expected_features, (profile, release["features"])
assert release.get("optional_profile") is (profile in ("physics", "lesson")), release.get("optional_profile")
assert release["binary_size_bytes"] == os.path.getsize(sys.argv[5]), (
    release["binary_size_bytes"], os.path.getsize(sys.argv[5]))
assert release["schema"] == "saiakera.release.v1", release["schema"]
assert release["cinematic_academy"] == "share/saiakera/academy", release.get("cinematic_academy")
assert release["standard_catalog"] == "share/saiakera/standard", release.get("standard_catalog")
print(f"version={value['version']} build_revision={rev} target={release['target']} profile={profile} features={release['features']} binary_bytes={release['binary_size_bytes']} academy_files={len(release['cinematic_academy_files'])} standard_files={len(release['standard_files'])}")
PYEOF
)
if [ "$VERSION_DETAIL" != "PARSE_ERROR" ]; then
    record version PASS "$VERSION_DETAIL"
else
    record_fail version "version --json / VERSION.json mismatch (plain_rc=$rc_plain json_rc=$rc_json)"
fi

# --- static linkage re-measured from the extracted bytes (SAI-084)
# A musl candidate is portable only if it needs no consumer libc:
# re-measure with file/ldd on this machine and require VERSION.json's
# declared linkage to match. Unmeasurable (no file/ldd) is NOT_RUN,
# never a silent PASS; a dynamic musl binary is a hard FAIL.
LINKAGE_DETAIL=$(python3 - "$BIN" "$INSTALL/VERSION.json" <<'PYEOF' 2>"$WORK/linkage.err" || echo PARSE_ERROR
import json, shutil, subprocess, sys

binary, version_path = sys.argv[1], sys.argv[2]
release = json.load(open(version_path))
target = release["target"]
declared = release.get("binary_linkage", "missing")
if not shutil.which("file"):
    print("NOT_RUN file unavailable on the verifier host; linkage unmeasured")
    sys.exit(0)
file_out = subprocess.run(["file", "-b", binary], capture_output=True, text=True).stdout.strip()
if "static-pie linked" in file_out or "statically linked" in file_out:
    measured = "static"
elif "dynamically linked" in file_out:
    measured = "dynamic"
else:
    measured = "unmeasured"
ldd_out = ""
if shutil.which("ldd"):
    proc = subprocess.run(["ldd", binary], capture_output=True, text=True)
    ldd_out = (proc.stdout + proc.stderr).strip().splitlines()[0] if (proc.stdout + proc.stderr).strip() else ""
if measured == "unmeasured":
    print(f"NOT_RUN file output unclassified: {file_out[:120]}")
    sys.exit(0)
assert declared == measured, f"declared linkage {declared} != measured {measured} ({file_out[:120]})"
if "musl" in target:
    assert measured == "static", f"musl target {target} must be static, measured {measured}: {file_out[:160]}"
print(f"target={target} linkage={measured} declared={declared} file={file_out[:110]} ldd={ldd_out[:80]}")
PYEOF
)
case "$LINKAGE_DETAIL" in
    PARSE_ERROR)
        record_fail static_linkage "linkage re-measurement failed or declared/measured mismatch: $(tail -n 1 "$WORK/linkage.err" 2>/dev/null)"
        ;;
    NOT_RUN\ *)
        record static_linkage NOT_RUN "${LINKAGE_DETAIL#NOT_RUN }"
        ;;
    *)
        record static_linkage PASS "$LINKAGE_DETAIL"
        ;;
esac

sim "$WORK" doctor --json >"$WORK/doctor.json" 2>"$WORK/doctor.err"
rc=$?
DOCTOR_DETAIL=$(python3 - "$WORK/doctor.json" "$HAS_FFMPEG" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys
report = json.load(open(sys.argv[1]))
by_code = {c["code"]: c for c in report["checks"]}
assert report["schema"] == "saiakera.doctor.v1", report.get("schema")
assert by_code["binary_version"]["status"] == "pass", by_code["binary_version"]
ffmpeg = by_code["ffmpeg"]["status"]
ffprobe = by_code["ffprobe"]["status"]
print(f"ffmpeg={ffmpeg} ffprobe={ffprobe}")
if sys.argv[2] == "1":
    assert ffmpeg == "pass" and ffprobe == "pass", (ffmpeg, ffprobe)
PYEOF
)
if [ "$rc" -eq 0 ] && [ "$DOCTOR_DETAIL" != "PARSE_ERROR" ]; then
    record doctor PASS "report emitted exit 0; $DOCTOR_DETAIL"
else
    record_fail doctor "exit=$rc detail=$DOCTOR_DETAIL"
fi

# --- schema generated by the candidate == packaged schema --------
sim "$WORK" schema >"$WORK/schema-out.json" 2>"$WORK/schema.err"
rc=$?
if [ "$rc" -eq 0 ] && cmp -s "$WORK/schema-out.json" "$INSTALL/share/saiakera/schema.json"; then
    record schema_equality PASS "candidate schema byte-identical to packaged schema.json ($(stat -c %s "$INSTALL/share/saiakera/schema.json") bytes)"
else
    record_fail schema_equality "exit=$rc; candidate schema differs from packaged schema.json"
fi
# SBOM sanity: parseable, declares its inventory nature.
if python3 -c '
import json, sys
sbom = json.load(open(sys.argv[1]))
assert sbom["schema"] == "saiakera.sbom.v1"
assert "NOT a signed attestation" in sbom["notice"]
assert sbom["package_count"] == len(sbom["packages"]) > 0
assert all(p["name"] and p["version"] and p["license"] for p in sbom["packages"])
print("sbom packages=" + str(sbom["package_count"]))
' "$INSTALL/share/saiakera/sbom.json" >"$WORK/sbom-detail.txt" 2>&1; then
    echo "DETAIL sbom $(cat "$WORK/sbom-detail.txt")"
else
    record_fail layout_allowlist "sbom.json unparseable or missing declared fields"
fi

# --- init a project with the packaged binary, then Puerto checks -
PROJ="$PROJECTS/mi-puerto"
rm -rf "$PROJ"
sim "$PROJECTS" init --template puerto "$PROJ" >"$WORK/init.json" 2>"$WORK/init.err"
rc_init=$?
sim "$PROJ" inspect puerto.json >"$WORK/inspect.json" 2>/dev/null
rc_inspect=$?
sim "$PROJ" plan puerto.json >"$WORK/plan.json" 2>/dev/null
rc_plan=$?
if [ "$rc_init" -eq 0 ] && [ -f "$PROJ/puerto.json" ] && [ -f "$PROJ/near.json" ] \
    && [ -f "$PROJ/.saiakera-complete" ] && [ "$rc_inspect" -eq 2 ] && [ "$rc_plan" -eq 0 ]; then
    record init_inspect_plan PASS "init exit 0; inspect exit 2 (base shot fails by design); plan exit 0"
else
    record_fail init_inspect_plan "init=$rc_init inspect=$rc_inspect plan=$rc_plan (want 0/2/0)"
fi

sim "$PROJ" diagnose puerto.json near.json >"$WORK/diagnose.json" 2>/dev/null
rc_diag=$?
DIAG_DETAIL=$(python3 - "$WORK/diagnose.json" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys
data = json.load(open(sys.argv[1]))
first = data["first_failure"]
assert first is not None and first["frame"] == 72, first
print(f"first_failure frame={first['frame']} reason={first.get('reason')}")
PYEOF
)
if [ "$rc_diag" -eq 2 ] && [ "$DIAG_DETAIL" != "PARSE_ERROR" ]; then
    record puerto_regression PASS "diagnose exit 2; $DIAG_DETAIL"
else
    record_fail puerto_regression "diagnose exit=$rc_diag detail=$DIAG_DETAIL (want exit 2 at F72)"
fi

# --- lab ----------------------------------------------------------
sim "$PROJ" lab puerto.json rehearsal.html >"$WORK/lab.json" 2>"$WORK/lab.err"
rc_lab=$?
if [ "$rc_lab" -eq 0 ] && [ -s "$PROJ/rehearsal.html" ] \
    && grep -qi '<html' "$PROJ/rehearsal.html"; then
    record lab PASS "exit 0; rehearsal.html $(stat -c %s "$PROJ/rehearsal.html") bytes"
else
    record_fail lab "exit=$rc_lab; rehearsal.html missing, empty or not HTML"
fi

# --- demo (embedded examples; guide video only with ffmpeg) -------
DEMO_DIR="$PROJECTS/demo-out"
rm -rf "$DEMO_DIR"
sim "$PROJECTS" demo "$DEMO_DIR" >"$WORK/demo.json" 2>"$WORK/demo.err"
rc_demo=$?
DEMO_DETAIL=$(python3 - "$WORK/demo.json" "$HAS_FFMPEG" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys
data = json.load(open(sys.argv[1]))
assert data["schema"] == "saiakera.demo.v1", data.get("schema")
steps = {s["name"]: s for s in data.get("steps") or []}
guide = steps.get("guide_video") or {}
status = guide.get("status") or ""
print(f"guide_video={status}")
if sys.argv[2] == "1":
    assert status == "encoded", guide
else:
    assert status == "not_run", guide
PYEOF
)
if [ "$rc_demo" -eq 0 ] && [ "$DEMO_DETAIL" != "PARSE_ERROR" ] \
    && [ -f "$DEMO_DIR/demo-report.json" ] && [ -f "$DEMO_DIR/.saiakera-complete" ]; then
    record demo PASS "exit 0; $DEMO_DETAIL; report+marker written"
else
    record_fail demo "exit=$rc_demo detail=$DEMO_DETAIL"
fi

# --- guide encode with FFmpeg (optional export) -------------------
if [ "$HAS_FFMPEG" -eq 1 ]; then
    sim "$WORK" guide "$INSTALL/share/saiakera/examples/two-views.json" \
        "$WORK/guide.mp4" >"$WORK/guide.json" 2>"$WORK/guide.err"
    rc_guide=$?
    FRAMES=$(ffprobe -v error -count_frames -select_streams v:0 \
        -show_entries stream=nb_read_frames -of csv=p=0 "$WORK/guide.mp4" 2>/dev/null || echo "")
    if [ "$rc_guide" -eq 0 ] && [ -s "$WORK/guide.mp4" ] \
        && [ -n "$FRAMES" ] && [ "$FRAMES" -gt 0 ] 2>/dev/null; then
        record guide_ffmpeg PASS "exit 0; guide.mp4 $(stat -c %s "$WORK/guide.mp4") bytes, $FRAMES frames"
    else
        record_fail guide_ffmpeg "exit=$rc_guide frames='$FRAMES'"
    fi
else
    record guide_ffmpeg NOT_RUN "ffmpeg/ffprobe absent in sim PATH; video guarantee not exercised"
fi

# --- capabilities: cinematic operations + MCP tool registry -------
sim "$WORK" capabilities --json >"$WORK/capabilities.json" 2>"$WORK/capabilities.err"
rc_caps=$?
CAPS_DETAIL=$(python3 - "$WORK/capabilities.json" "$INSTALL/VERSION.json" "$rc_caps" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys

if sys.argv[3] != "0":
    sys.exit(f"capabilities exit={sys.argv[3]}")
report = json.load(open(sys.argv[1]))
release = json.load(open(sys.argv[2]))
for key in ("name", "version", "build_revision"):
    assert report[key] == release[key], (key, report[key], release[key])
ops = {o["name"] for o in report["cinematic"]["operations"]}
expected_ops = {
    "compose", "context", "impact", "continuity", "propose",
    "preview-proposal", "reverse-proposal", "catalog-folder", "academy",
}
assert ops == expected_ops, sorted(ops)
tools = [t["name"] for t in report["mcp"]["tools"]]
expected_tools = [
    "saiakera_discover", "saiakera_diagnose", "saiakera_film_report",
    "saiakera_repair", "saiakera_check_film", "saiakera_list_takes",
    "saiakera_open_take", "saiakera_read_frame", "saiakera_read_clock_range",
    "saiakera_cinematic_context", "saiakera_cinematic_impact",
    "saiakera_cinematic_continuity", "saiakera_cinematic_compose_preview",
    "saiakera_cinematic_preview_proposal", "saiakera_run_recipe",
]
assert tools == expected_tools, tools
print(f"cinematic ops={len(ops)} mcp tools={len(tools)} revision={report['build_revision'][:12]}")
PYEOF
)
if [ "$CAPS_DETAIL" != "PARSE_ERROR" ]; then
    record capabilities_cinematic PASS "$CAPS_DETAIL"
else
    record_fail capabilities_cinematic "capabilities --json missing cinematic ops / MCP registry or revision mismatch"
fi

# --- capability-discovery honesty (SAI-095; pins recertified SAI-155)
# Real discovery from the extracted binary, recorded exactly:
# `version --json` carries {name,version,build_revision} only (no
# features), `capabilities --json` declares mcp availability +
# the 15 tools (the clock-range MCP mirror and the SAI-156
# reviewed-recipe runner joined the registry since SAI-095),
# `doctor --json` declares mcp_feature_enabled — and NONE of the
# three advertises a compiled-in physics/parry backend in EITHER
# profile at this revision. That absence is the honest state
# (physics presence is declared by the packager in VERSION.json's
# physics_profile block, checked by physics_profile_declaration
# below); this guarantee PASSes precisely when the binary
# overclaims nothing — a future engine change that advertises
# backends must update this check deliberately, never drift into
# it. SAI-155 recertification (pins only, no product change):
# capabilities also gained articulation/discovery/limits/
# scope_by_artifact blocks, and the word rapier now appears
# solely inside articulation NOT_RUN reasons that state the
# feature is OFF — naming an absent backend honestly is not
# advertising one, so the check below scopes the ban to every
# other field and requires each such reason to say "off".
HONESTY_DETAIL=$(python3 - "$WORK/version.json" "$WORK/capabilities.json" "$WORK/doctor.json" "$INSTALL/VERSION.json" <<'PYEOF' 2>"$WORK/discovery-honesty.err" || echo PARSE_ERROR
import json, sys

version = json.load(open(sys.argv[1]))
caps = json.load(open(sys.argv[2]))
doctor = json.load(open(sys.argv[3]))
release = json.load(open(sys.argv[4]))
assert set(version) == {"schema", "name", "version", "build_revision"}, sorted(version)
assert set(caps) == {"schema", "name", "version", "build_revision",
                     "commands", "cinematic", "limits", "mcp",
                     "articulation", "discovery", "scope_by_artifact"}, sorted(caps)
assert caps["mcp"]["available"] is True and len(caps["mcp"]["tools"]) == 15, caps["mcp"]
assert doctor["mcp_feature_enabled"] is True, doctor.get("mcp_feature_enabled")
for label, doc in (("version", version), ("doctor", doctor)):
    text = json.dumps(doc).lower()
    assert "rapier" not in text and "parry" not in text, f"{label} advertises a physics backend: overclaim"
# Capabilities: the backend words may appear ONLY inside
# articulation NOT_RUN reasons that state the feature is off.
caps_scoped = dict(caps)
artic = dict(caps.get("articulation") or {})
artic["not_run"] = []
caps_scoped["articulation"] = artic
caps_rest = json.dumps(caps_scoped).lower()
assert "rapier" not in caps_rest and "parry" not in caps_rest, "capabilities advertises a physics backend: overclaim"
off_reasons = 0
for entry in caps.get("articulation", {}).get("not_run", []):
    reason = str(entry.get("reason", "")).lower()
    if "rapier" in reason or "parry" in reason:
        assert "off" in reason, f"articulation NOT_RUN names a backend without stating it off: {entry}"
        off_reasons += 1
profile = release.get("profile")
print(f"profile={profile} version_keys=4(no features) capabilities.mcp.available=true tools=15 "
      f"doctor.mcp_feature_enabled=true; no rapier/parry advertisement outside articulation NOT_RUN "
      f"off-reasons={off_reasons} (VERSION.json physics_profile.included={release.get('physics_profile', {}).get('included')})")
PYEOF
)
if [ "$HONESTY_DETAIL" != "PARSE_ERROR" ]; then
    record capability_discovery_honesty PASS "$HONESTY_DETAIL"
else
    record_fail capability_discovery_honesty "binary discovery overclaims or changed shape (version/capabilities/doctor): $(tail -n 1 "$WORK/discovery-honesty.err" 2>/dev/null)"
fi

# --- cinematic academy: binary export == packaged academy ---------
rm -rf "$WORK/academy-export"
sim "$WORK" cinematic --academy "$WORK/academy-export" >"$WORK/academy-export.json" 2>"$WORK/academy-export.err"
rc_acad=$?
ACAD_DETAIL=$(python3 - "$WORK/academy-export" "$INSTALL/share/saiakera/academy" "$rc_acad" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import pathlib, sys

if sys.argv[3] != "0":
    sys.exit(f"academy export exit={sys.argv[3]}")
export = pathlib.Path(sys.argv[1])
packaged = pathlib.Path(sys.argv[2])
assert (export / ".saiakera-complete").is_file(), "completion marker missing"
exported = {
    str(p.relative_to(export)): p.read_bytes()
    for p in export.rglob("*") if p.is_file() and p.name != ".saiakera-complete"
}
shipped = {
    str(p.relative_to(packaged)): p.read_bytes()
    for p in packaged.rglob("*") if p.is_file()
}
assert exported == shipped, (
    f"export set differs: extra={sorted(set(exported) - set(shipped))} "
    f"missing={sorted(set(shipped) - set(exported))} "
    f"byte-differing={[k for k in exported.keys() & shipped.keys() if exported[k] != shipped[k]]}"
)
# SAI-095 count pin: the embedded export at this requalification
# carries 143 files (SAI-083 procedural + harbor trees plus the
# 32-file SAI-094 articulated-motion module; 111 at SAI-084).
# A different count is a distribution change that needs its own
# requalification, not a silent pass (same discipline as the
# 15-tool MCP pin below).
assert len(shipped) == 143, f"academy export count {len(shipped)} != 143 pinned at SAI-095"
print(f"academy export byte-identical to packaged copy ({len(shipped)} files)")
PYEOF
)
if [ "$ACAD_DETAIL" != "PARSE_ERROR" ]; then
    record cinematic_academy_export PASS "$ACAD_DETAIL"
else
    record_fail cinematic_academy_export "cinematic --academy export failed or differs from packaged share/saiakera/academy"
fi

# --- cinematic smoke from the packaged academy (SAI-065 subset) ---
# One python driver under the same clean env as the MCP probe:
# every binary call is a subprocess with PATH=/usr/bin:/bin, so
# cargo/rustc absence is by construction, and every source
# document comes from the packaged academy tree.
mkdir -p "$WORK/cinematic"
SMOKE_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy/docs/examples/action-cinema" "$WORK" <<'PYEOF' 2>"$WORK/cinematic-smoke.err" || echo PARSE_ERROR
import json, pathlib, subprocess, sys

binary = sys.argv[1]
ac = pathlib.Path(sys.argv[2])
work = pathlib.Path(sys.argv[3])
out = work / "cinematic"
env = {"PATH": "/usr/bin:/bin", "HOME": str(work / "home"),
       "LANG": "C.UTF-8", "TMPDIR": str(work / ".tmp")}
checks = []


def run(args, expect=0):
    proc = subprocess.run([binary, *args], capture_output=True, text=True,
                          cwd=work, env=env, timeout=120)
    assert proc.returncode == expect, (args, proc.returncode, proc.stderr[:300])
    return proc


def run_json(args, expect=0):
    proc = run(args, expect)
    return json.loads(proc.stdout) if proc.stdout.strip() else {}


def check(name, fn):
    fn()
    checks.append(name)


def lesson01():
    starter = run_json(["inspect", str(ac / "01-pillar-reveal/starter.json")], 2)
    ev = starter["evaluation"]
    assert ev["first_failure"] and ev["first_failure"][0] == 72 and ev["passed"] is False, ev
    solution = run_json(["inspect", str(ac / "01-pillar-reveal/solution.json")])
    ev = solution["evaluation"]
    assert ev["passed"] is True and ev["failed_frames"] == 0, ev
    plan = run_json(["plan", str(ac / "01-pillar-reveal/starter.json")])
    assert plan["patch"] and plan["patch"]["end_cm"] == 550, plan.get("patch")


check("lesson01 inspect/plan", lesson01)


def compile04():
    for variant in ("starter", "solution"):
        dest = out / f"compiled-04-{variant}.json"
        dest.unlink(missing_ok=True)
        run(["cinematic", str(ac / "project.json"),
             str(ac / f"04-station-duel/{variant}.composition.json"), str(dest)])
        assert dest.is_file() and json.loads(dest.read_bytes()), variant


check("compile04 starter+solution", compile04)


def continuity():
    starter = run_json(["cinematic", "--continuity",
                        str(ac / "06-narrative-continuity/starter.json")], 2)
    codes = {x["code"] for x in starter["diagnostics"]}
    assert starter["conflict"] is True and {"unexplained_change", "lost_object"} <= codes, codes
    solution = run_json(["cinematic", "--continuity",
                         str(ac / "06-narrative-continuity/starter.json").replace("starter", "solution")])
    assert solution["conflict"] is False
    timeline = run_json(["cinematic", "--continuity", str(ac / "production/timeline.json")])
    tcodes = {x["code"] for x in timeline["diagnostics"]}
    assert timeline["conflict"] is False and "declared_transition" in tcodes, tcodes


check("continuity06+09", continuity)


def context():
    data = run_json(["cinematic", "--context", str(ac / "project.json"),
                     str(ac / "04-station-duel/starter.composition.json")])
    assert data["schema"] == "saiakera.cinematic-context.v1", data.get("schema")


check("context04", context)


def proposals():
    proc = run(["cinematic", "--propose",
                str(ac / "03-dojo-continuity/starter.json"),
                str(ac / "03-dojo-continuity/solution.json"), "Preserve direction"])
    proposal = json.loads(proc.stdout)
    candidate = run_json(["cinematic", "--preview-proposal",
                          str(ac / "03-dojo-continuity/starter.json"),
                          _write(out / "proposal.json", proc.stdout)])
    solution = json.load(open(ac / "03-dojo-continuity/solution.json"))
    assert candidate == solution, "candidate != solution"
    reverse = run_json(["cinematic", "--reverse-proposal", str(out / "proposal.json")])
    restored = run_json(["cinematic", "--preview-proposal",
                         _write(out / "candidate.json", json.dumps(candidate)),
                         _write(out / "reverse.json", json.dumps(reverse))])
    starter = json.load(open(ac / "03-dojo-continuity/starter.json"))
    assert restored == starter, "restored != starter"
    stale = run(["cinematic", "--preview-proposal",
                 str(ac / "03-dojo-continuity/solution.json"),
                 str(out / "proposal.json")], 1)
    assert "stale_proposal" in stale.stderr, stale.stderr[:300]


def _write(path, text):
    path.write_text(text)
    return str(path)


check("proposals round-trip + stale rejection", proposals)
print(f"cinematic smoke subchecks={len(checks)} ({'; '.join(checks)})")
PYEOF
)
if [ "$SMOKE_DETAIL" != "PARSE_ERROR" ]; then
    record cinematic_smoke PASS "$SMOKE_DETAIL"
else
    record_fail cinematic_smoke "packaged-academy cinematic smoke failed (lesson01/compile04/continuity/context/proposals): $(tail -n 1 "$WORK/cinematic-smoke.err" 2>/dev/null)"
fi

# --- folder catalog: packaged project kinds + packaged recipe -----
FOLDER_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy/docs/examples/action-cinema" "$INSTALL/share/saiakera/standard" "$WORK" <<'PYEOF' 2>"$WORK/cinematic-folder.err" || echo PARSE_ERROR
import json, pathlib, shutil, subprocess, sys

binary = sys.argv[1]
ac = pathlib.Path(sys.argv[2])
standard = pathlib.Path(sys.argv[3])
work = pathlib.Path(sys.argv[4])
out = work / "cinematic"
env = {"PATH": "/usr/bin:/bin", "HOME": str(work / "home"),
       "LANG": "C.UTF-8", "TMPDIR": str(work / ".tmp")}


def run(args, expect=0):
    proc = subprocess.run([binary, *args], capture_output=True, text=True,
                          cwd=work, env=env, timeout=120)
    assert proc.returncode == expect, (args, proc.returncode, proc.stderr[:300])
    return proc


project = json.load(open(ac / "project.json"))
catalog = out / "folder-catalog"
if catalog.exists():
    shutil.rmtree(catalog)
kind_dirs = {
    "characters": "characters", "props": "props", "vehicles": "vehicles",
    "environments": "environments", "cameras": "cameras", "actions": "actions",
}
entries = 0
for key, subdir in kind_dirs.items():
    defs = project.get(key) or {}
    if not defs:
        continue
    directory = catalog / subdir
    directory.mkdir(parents=True, exist_ok=True)
    for ident, definition in defs.items():
        (directory / f"{ident}.json").write_text(json.dumps(definition))
        entries += 1
recipes = catalog / "recipes"
recipes.mkdir(parents=True, exist_ok=True)
shutil.copy(standard / "vehicles/boat.json", recipes / "boat.json")
entries += 1
composition = str(ac / "04-station-duel/starter.composition.json")
for stale in ("folder-compiled.json", "single-compiled.json", "folder-bad.json"):
    (out / stale).unlink(missing_ok=True)
run(["cinematic", "--catalog-folder", str(catalog), composition,
     str(out / "folder-compiled.json")])
run(["cinematic", str(ac / "project.json"), composition,
     str(out / "single-compiled.json")])
folder_doc = json.load(open(out / "folder-compiled.json"))
single_doc = json.load(open(out / "single-compiled.json"))
assert folder_doc == single_doc, "folder-catalog compile differs from single-file catalog"
# Negative probe: an unparseable recipe document must be refused,
# never silently dropped from the catalog.
(recipes / "bad.json").write_text("not json")
run(["cinematic", "--catalog-folder", str(catalog), composition,
     str(out / "folder-bad.json")], expect=1)
print(f"folder catalog entries={entries} incl. packaged recipes/boat.json; compile==single-file; bad recipe refused")
PYEOF
)
if [ "$FOLDER_DETAIL" != "PARSE_ERROR" ]; then
    record cinematic_catalog_folder PASS "$FOLDER_DETAIL"
else
    record_fail cinematic_catalog_folder "cinematic --catalog-folder from packaged kinds did not reproduce the single-file compile (or bad recipe not refused): $(tail -n 1 "$WORK/cinematic-folder.err" 2>/dev/null)"
fi

# --- procedural surface: recipe packs + packaged procedural folder -
# Honest boundary (SAI-083/README): recipe *resolution to geometry*
# is library-only, so no CLI geometry verdict is claimed. What the
# packaged bytes prove here: (1) every packaged standard document
# parses (digest-lock is internal_sha256sums above); (2) packaged
# recipe documents — academy procedural boat/humanoid/sea-creature/
# station plus the standard boat recipe — load and validate in a
# folder catalog without changing the referenced compile, and a
# semantically invalid recipe is refused; (3) the packaged
# procedural folder catalog (its own characters/environments/
# recipes trees) compiles the SAI-083 humanoid variant with the
# certified instance sizes and reproduces the packaged harbor
# compile exactly. Standard kind/clip documents are library SDK
# documents, not catalog-folder kind documents (probed during
# SAI-084: the folder parser refuses their `version` field), so
# they are covered by (1) + digest-lock, never by a false
# loadability claim.
PROC_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy/docs/examples/action-cinema" "$INSTALL/share/saiakera/standard" "$WORK" <<'PYEOF' 2>"$WORK/cinematic-procedural.err" || echo PARSE_ERROR
import json, pathlib, shutil, subprocess, sys

binary = sys.argv[1]
ac = pathlib.Path(sys.argv[2])
standard = pathlib.Path(sys.argv[3])
work = pathlib.Path(sys.argv[4])
out = work / "cinematic"
env = {"PATH": "/usr/bin:/bin", "HOME": str(work / "home"),
       "LANG": "C.UTF-8", "TMPDIR": str(work / ".tmp")}


def run(args, expect=0):
    proc = subprocess.run([binary, *args], capture_output=True, text=True,
                          cwd=work, env=env, timeout=120)
    assert proc.returncode == expect, (args, proc.returncode, proc.stderr[:300])
    return proc


# (1) every packaged standard document parses
standard_json = sorted(standard.rglob("*.json"))
for path in standard_json:
    json.loads(path.read_bytes())

# (2) folder catalog: project kinds + packaged recipes
project = json.load(open(ac / "project.json"))
catalog = out / "proc-catalog"
if catalog.exists():
    shutil.rmtree(catalog)
kind_dirs = {
    "characters": "characters", "props": "props", "vehicles": "vehicles",
    "environments": "environments", "cameras": "cameras", "actions": "actions",
}
for key, subdir in kind_dirs.items():
    directory = catalog / subdir
    for ident, definition in (project.get(key) or {}).items():
        directory.mkdir(parents=True, exist_ok=True)
        (directory / f"{ident}.json").write_text(json.dumps(definition))
recipes = catalog / "recipes"
recipes.mkdir(parents=True, exist_ok=True)
proc_recipes = ac / "procedural/catalog-folder/recipes"
for name in ("boat.json", "humanoid.json", "sea-creature.json", "station.json"):
    shutil.copy(proc_recipes / name, recipes / name)
shutil.copy(standard / "vehicles/boat.json", recipes / "boat-standard.json")
composition = str(ac / "04-station-duel/starter.composition.json")
for stale in ("proc-folder-compiled.json", "proc-single-compiled.json"):
    (out / stale).unlink(missing_ok=True)
run(["cinematic", "--catalog-folder", str(catalog), composition,
     str(out / "proc-folder-compiled.json")])
run(["cinematic", str(ac / "project.json"), composition,
     str(out / "proc-single-compiled.json")])
assert json.load(open(out / "proc-folder-compiled.json")) == json.load(open(out / "proc-single-compiled.json")), \
    "procedural-recipe folder compile differs from single-file compile"
# semantically invalid recipe (valid JSON, wrong shape) is refused
(recipes / "humanoid.json").write_text('{"bogus": true}')
run(["cinematic", "--catalog-folder", str(catalog), composition,
     str(out / "proc-folder-compiled.json") + ".bad"], expect=1)

# (3) packaged procedural folder catalog as-is: humanoid + harbor
folder = out / "packaged-proc-folder"
if folder.exists():
    shutil.rmtree(folder)
shutil.copytree(ac / "procedural/catalog-folder", folder)


def contains_triple(doc, wanted):
    if isinstance(doc, list):
        if len(doc) == 3 and all(
            isinstance(a, (int, float)) and not isinstance(a, bool)
            and abs(float(a) - float(b)) < 1e-9
            for a, b in zip(doc, wanted)
        ):
            return True
        return any(contains_triple(v, wanted) for v in doc)
    if isinstance(doc, dict):
        return any(contains_triple(v, wanted) for v in doc.values())
    return False


vh = out / "variant-humanoid-compiled.json"
vh.unlink(missing_ok=True)
run(["cinematic", "--catalog-folder", str(folder),
     str(ac / "04-station-duel/variant-humanoid.composition.json"), str(vh)])
vh_doc = json.load(open(vh))
assert contains_triple(vh_doc, [0.46, 1.75, 0.30]), "humanoid variant missing certified sizes 0.46,1.75,0.30"
harbor = out / "harbor-compiled.json"
harbor.unlink(missing_ok=True)
run(["cinematic", "--catalog-folder", str(folder),
     str(ac / "harbor/harbor.composition.json"), str(harbor)])
assert json.load(open(harbor)) == json.load(open(ac / "harbor/harbor-compiled.json")), \
    "harbor compile via packaged procedural folder differs from packaged harbor-compiled.json"
print(f"standard docs parsed={len(standard_json)}; packaged recipes validated=5 (compile==single-file, bogus refused); "
      "procedural folder: variant-humanoid sizes 0.46,1.75,0.30 + harbor compile==packaged harbor-compiled.json")
PYEOF
)
if [ "$PROC_DETAIL" != "PARSE_ERROR" ]; then
    record procedural_standard_catalog PASS "$PROC_DETAIL"
else
    record_fail procedural_standard_catalog "procedural surface from packaged bytes failed (parse/recipe validation/humanoid/harbor): $(tail -n 1 "$WORK/cinematic-procedural.err" 2>/dev/null)"
fi

# --- GPU companion declaration (SAI-084): declared, not bundled ----
# The archive must carry explicit requirements without overstating
# them: measured device/driver/API from the SAI-091 reference host,
# minimum driver explicitly NOT_MEASURED, other platforms NOT_RUN,
# spike versioning independent of this core archive, and exactly
# one binary (bin/saiakera) — no bundled GPU binary exists to drift.
GPU_DETAIL=$(python3 - "$INSTALL" <<'PYEOF' 2>"$WORK/gpu-companion.err" || echo PARSE_ERROR
import json, pathlib, sys

install = pathlib.Path(sys.argv[1])
release = json.load(open(install / "VERSION.json"))
gpu = release.get("gpu_companion") or {}
assert gpu.get("bundled") is False, gpu
for key in ("measured_device", "measured_driver", "measured_api", "failure_mode"):
    assert isinstance(gpu.get(key), str) and gpu[key].strip(), key
assert gpu.get("minimum_driver") == "NOT_MEASURED", gpu.get("minimum_driver")
assert gpu.get("other_platforms") == "NOT_RUN", gpu.get("other_platforms")
assert "independent" in (gpu.get("versioning") or ""), gpu.get("versioning")
packs = release.get("recipe_packs") or {}
assert "offline" in (packs.get("mode") or ""), packs
binaries = sorted(p.name for p in (install / "bin").iterdir() if p.is_file())
assert binaries == ["saiakera"], binaries
print(f"gpu bundled=False measured={gpu['measured_device']} driver={gpu['measured_driver']} api={gpu['measured_api']} "
      f"minimum=NOT_MEASURED other_platforms=NOT_RUN bin={binaries}")
PYEOF
)
if [ "$GPU_DETAIL" != "PARSE_ERROR" ]; then
    record gpu_companion_declaration PASS "$GPU_DETAIL"
else
    record_fail gpu_companion_declaration "VERSION.json GPU declaration missing/overstated or extra binary bundled: $(tail -n 1 "$WORK/gpu-companion.err" 2>/dev/null)"
fi

# --- physics profile declaration (SAI-095) ------------------------
# VERSION.json must distinguish the two profiles exactly:
# baseline ships [mcp] with physics included=false; the
# optional physics archive ships [mcp, rapier-backend] with
# included=true. parry-backend stays off in both (cross-check
# wrapper; rapier3d stacks on parry3d internally), the baseline
# never requires the physics archive, and the determinism
# scope is the recorded one — same-platform bit-identical bake
# replay, 1e-3 m physics / 1e-4 m directed cross-platform
# tolerances, cross-platform bit-identity never claimed.
PHYSICS_DETAIL=$(python3 - "$INSTALL/VERSION.json" <<'PYEOF' 2>"$WORK/physics-profile.err" || echo PARSE_ERROR
import json, pathlib, sys

release = json.load(open(sys.argv[1]))
profile = release.get("profile")
phys = release.get("physics_profile") or {}
expected = {"baseline": ["mcp"], "physics": ["mcp", "rapier-backend"], "lesson": ["mcp", "vector-render"]}.get(profile)
assert expected is not None, f"unknown profile {profile!r}"
assert release.get("features") == expected, (profile, release.get("features"))
assert phys.get("shipped_features") == expected, phys
assert phys.get("included") is (profile == "physics"), phys
assert phys.get("optional") is (profile == "physics"), phys
assert phys.get("required_by_baseline") is False, phys
assert phys.get("parry_backend_feature_enabled") is False, phys
assert "rapier3d 0.36.1" in (phys.get("backend") or ""), phys.get("backend")
assert "backend_disabled" in (phys.get("without_feature_behavior") or ""), phys
assert "NOT_RUN" in (phys.get("cli_reachability") or ""), phys
scope = phys.get("determinism_scope") or {}
assert "same_platform_bit_identical" in (scope.get("class") or ""), scope
assert scope.get("physics_cross_platform_tolerance_m") == 0.001, scope
assert scope.get("directed_cross_platform_tolerance_m") == 0.0001, scope
assert "never claimed" in (scope.get("cross_platform_bit_identity") or ""), scope
assert release["rapier_size_delta_vs_mcp_bytes"] == (
    (release["binary_size_bytes"] - release["size_mcp_only_bytes"])
    if profile == "physics" else 0)
assert release["vector_size_delta_vs_mcp_bytes"] == (
    (release["binary_size_bytes"] - release["size_mcp_only_bytes"])
    if profile == "lesson" else 0)
if profile == "baseline":
    assert release["rapier_size_delta_vs_mcp_bytes"] == 0, release["rapier_size_delta_vs_mcp_bytes"]
print(f"profile={profile} features={expected} physics.included={phys['included']} "
      f"parry_backend_feature=false required_by_baseline=false "
      f"rapier_delta_vs_mcp={release['rapier_size_delta_vs_mcp_bytes']}B "
      f"determinism=same_platform_bit_identical tol=1e-3/1e-4 never-cross-platform")
PYEOF
)
if [ "$PHYSICS_DETAIL" != "PARSE_ERROR" ]; then
    record physics_profile_declaration PASS "$PHYSICS_DETAIL"
else
    record_fail physics_profile_declaration "VERSION.json physics profile declaration missing/overstated: $(tail -n 1 "$WORK/physics-profile.err" 2>/dev/null)"
fi

# --- lesson profile declaration (SAI-213) -------------------------
# VERSION.json must distinguish the lesson CPU profile exactly:
# lesson ships [mcp, vector-render] with lesson_profile
# included=true and its guide shipped; baseline/physics ship
# included=false, guide null, no guide file. The font is never
# bundled and never auto-downloaded in any profile.
RELEASE_PROFILE=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("profile", ""))' "$INSTALL/VERSION.json" 2>/dev/null || echo "")
LESSON_PROFILE_DETAIL=$(python3 - "$INSTALL/VERSION.json" "$INSTALL" <<'PYEOF' 2>"$WORK/lesson-profile.err" || echo PARSE_ERROR
import json, pathlib, sys

release = json.load(open(sys.argv[1]))
install = pathlib.Path(sys.argv[2])
profile = release.get("profile")
lesson = release.get("lesson_profile") or {}
expected = {"baseline": ["mcp"], "physics": ["mcp", "rapier-backend"], "lesson": ["mcp", "vector-render"]}.get(profile)
assert expected is not None, f"unknown profile {profile!r}"
assert lesson.get("included") is (profile == "lesson"), lesson
assert lesson.get("optional") is (profile == "lesson"), lesson
assert lesson.get("required_by_baseline") is False, lesson
assert lesson.get("shipped_features") == expected, lesson
assert "vello_cpu" in (lesson.get("backend") or ""), lesson.get("backend")
font = lesson.get("font") or {}
assert font.get("bundled") is False and font.get("automatic_download") is False, font
assert "never downloads" in (font.get("provisioning") or ""), font
assert "OFL" in (font.get("license") or ""), font
guide = install / "docs/LESSON-CPU.md"
if profile == "lesson":
    assert lesson.get("guide") == "docs/LESSON-CPU.md", lesson
    assert guide.is_file(), "lesson archive must ship docs/LESSON-CPU.md"
else:
    assert lesson.get("guide") is None, lesson
    assert not guide.exists(), "baseline/physics must not ship the lesson guide"
print(f"profile={profile} lesson.included={lesson.get('included')} font.bundled=false automatic_download=false guide={'docs/LESSON-CPU.md' if profile == 'lesson' else 'none'} vector_delta={release.get('vector_size_delta_vs_mcp_bytes')}B")
PYEOF
)
if [ "$LESSON_PROFILE_DETAIL" != "PARSE_ERROR" ]; then
    record lesson_profile_declaration PASS "$LESSON_PROFILE_DETAIL"
else
    record_fail lesson_profile_declaration "VERSION.json lesson profile declaration missing/overstated: $(tail -n 1 "$WORK/lesson-profile.err" 2>/dev/null)"
fi

# --- lesson CPU encode + legibility (SAI-213) ---------------------
# Only the lesson archive carries a rasterizer, so the runtime
# legs run there; other profiles record NOT_RUN here (their
# portable plan/cues and device_unavailable refusal are library
# evidence). The clean env holds only the extracted bundle, an
# operator-supplied local OFL font staged into the sim workdir,
# the brief inputs below and the PATH media tools. Legibility
# (code_font_px at the declared 1280x720 canvas, planning only)
# is recorded apart from the 640x360 encode/decode counters.
if [ "$RELEASE_PROFILE" != "lesson" ]; then
    record lesson_cpu_encode NOT_RUN "profile=$RELEASE_PROFILE has no vector-render build; lesson encode remains device_unavailable by design"
    record lesson_legibility NOT_RUN "profile=$RELEASE_PROFILE has no vector-render build; no font-file planning leg measured"
elif [ "$HAS_FFMPEG" != "1" ]; then
    record lesson_cpu_encode NOT_RUN "ffmpeg/ffprobe absent from the sim PATH; selected media tools unavailable, nothing faked"
    record lesson_legibility NOT_RUN "ffmpeg/ffprobe absent from the sim PATH"
else
    LESSON_DIR="$WORK/lesson"
    mkdir -p "$LESSON_DIR/nobin"
    cp "$REPO/fixtures/fonts/LiberationSans-Regular.ttf" "$LESSON_DIR/font.ttf"
    printf 'broken font bytes, not an sfnt face\n' >"$LESSON_DIR/broken.ttf"
    cat >"$LESSON_DIR/brief640.json" <<'JEOF'
{"client_label":"client","service_label":"Service · web-svc","pods":[{"label":"pod-1","eligible":true},{"label":"pod-2","eligible":true},{"label":"pod-3","eligible":true}],"chosen_pod":1,"code_lines":["apiVersion: v1","kind: Service","metadata:","  name: web-svc","spec:","  selector:","    app: web","  ports:"],"highlight_line":6,"width_px":640,"height_px":360}
JEOF
    cat >"$LESSON_DIR/brief1280.json" <<'JEOF'
{"client_label":"client","service_label":"Service · web-svc","pods":[{"label":"pod-1","eligible":true},{"label":"pod-2","eligible":true},{"label":"pod-3","eligible":true}],"chosen_pod":1,"code_lines":["apiVersion: v1","kind: Service","metadata:","  name: web-svc","spec:","  selector:","    app: web","  ports:"],"highlight_line":6,"width_px":1280,"height_px":720}
JEOF
    sim "$LESSON_DIR" lesson plan brief1280.json --font=font.ttf >"$LESSON_DIR/plan1280.json" 2>"$LESSON_DIR/plan.err"
    rc_plan=$?
    LEGIBILITY_DETAIL=$(python3 - "$LESSON_DIR/plan1280.json" "$rc_plan" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys
plan = json.load(open(sys.argv[1]))
assert sys.argv[2] == "0", sys.argv[2]
assert plan["canvas"] == [1280, 720], plan["canvas"]
px = plan["code_font_px"]
assert px >= 11.0, px
print(f"canvas=1280x720 code_font_px={px} floor=11.0 frames={plan['frames']} encodes={plan['counters']}")
PYEOF
)
    if [ "$LEGIBILITY_DETAIL" != "PARSE_ERROR" ]; then
        record lesson_legibility PASS "planning legibility at declared size (separate from frame decode): $LEGIBILITY_DETAIL"
    else
        record_fail lesson_legibility "lesson plan at 1280x720 did not report a code font at/above the 11px floor (exit=$rc_plan): $(tail -n 1 "$LESSON_DIR/plan.err" 2>/dev/null)"
    fi
    LESSON_T0=$(date +%s)
    sim "$LESSON_DIR" lesson encode brief640.json lesson.mp4 --font=font.ttf --store=store --expires=2027-06-22 --date=2026-12-22 >"$LESSON_DIR/encode.json" 2>"$LESSON_DIR/encode.err"
    rc_enc=$?
    LESSON_DUR=$(( $(date +%s) - LESSON_T0 ))
    sim "$LESSON_DIR" lesson verify brief640.json lesson.mp4 >"$LESSON_DIR/verify.json" 2>"$LESSON_DIR/verify.err"
    rc_ver=$?
    PROBE_COUNT=$(ffprobe -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames -of csv=p=0 "$LESSON_DIR/lesson.mp4" 2>/dev/null || echo unavailable)
    sim "$LESSON_DIR" lesson encode brief640.json broken-dest.mp4 --font=broken.ttf --store=store-broken --expires=2027-06-22 --date=2026-12-22 >"$LESSON_DIR/broken.out" 2>"$LESSON_DIR/broken.err"
    rc_broken=$?
    (cd "$LESSON_DIR" && env -i PATH="$LESSON_DIR/nobin" HOME="$SIM_HOME" LANG=C.UTF-8 TMPDIR="$TMPDIR" "$BIN" lesson encode brief640.json noenc-dest.mp4 --font=font.ttf --store=store-noenc --expires=2027-06-22 --date=2026-12-22 >"$LESSON_DIR/noenc.out" 2>"$LESSON_DIR/noenc.err")
    rc_noenc=$?
    LESSON_CPU_DETAIL=$(python3 - "$LESSON_DIR/encode.json" "$LESSON_DIR/verify.json" "$rc_enc" "$rc_ver" "$LESSON_DUR" "$PROBE_COUNT" "$rc_broken" "$rc_noenc" <<'PYEOF' 2>"$WORK/lesson-cpu.err" || echo PARSE_ERROR
import json, pathlib, sys
enc = json.load(open(sys.argv[1]))
ver = json.load(open(sys.argv[2]))
assert sys.argv[3] == "0", (sys.argv[3], enc)
assert sys.argv[4] == "0", (sys.argv[4], ver)
assert enc["frames_rasterized"] == 1440 and enc["frames_encoded"] == 1440, enc
assert ver["passed"] is True, ver
assert ver["frames_decoded"] == 1440, ver["frames_decoded"]
probe = sys.argv[6].strip()
assert probe in ("1440", "unavailable"), probe
print(f"encoded+verified frames=1440 ffprobe_count={probe} duration_s={sys.argv[5]}")
PYEOF
)
    BROKEN_OK=0
    { [ "$rc_broken" != "0" ] && [ ! -f "$LESSON_DIR/broken-dest.mp4" ] && grep -q "missing_font" "$LESSON_DIR/broken.err" "$LESSON_DIR/broken.out" 2>/dev/null; } && BROKEN_OK=1
    NOENC_OK=0
    { [ "$rc_noenc" != "0" ] && [ ! -f "$LESSON_DIR/noenc-dest.mp4" ] && grep -q "encoder_unavailable" "$LESSON_DIR/noenc.err" "$LESSON_DIR/noenc.out" 2>/dev/null; } && NOENC_OK=1
    if [ "$LESSON_CPU_DETAIL" != "PARSE_ERROR" ] && [ "$BROKEN_OK" = "1" ] && [ "$NOENC_OK" = "1" ]; then
        record lesson_cpu_encode PASS "$LESSON_CPU_DETAIL broken_font=missing_font/no_artifact missing_encoder=encoder_unavailable/no_artifact font=local OFL staged, media=PATH ffmpeg/ffprobe"
    else
        record_fail lesson_cpu_encode "clean-env lesson leg failed: detail=$LESSON_CPU_DETAIL rc_enc=$rc_enc rc_ver=$rc_ver rc_broken=$rc_broken broken_ok=$BROKEN_OK rc_noenc=$rc_noenc noenc_ok=$NOENC_OK err=$(tail -n 1 "$WORK/lesson-cpu.err" "$LESSON_DIR/encode.err" "$LESSON_DIR/broken.err" "$LESSON_DIR/noenc.err" 2>/dev/null | head -n 4)"
    fi
fi

# --- Director View (lab) over a packaged academy scene ------------
# lab takes a single-scene document (the compiled cinematic
# rehearsal ensemble is a modules/rehearsal input, not a lab
# input: feeding it to lab is refused with invalid_input, which
# the first SAI-068 run recorded before this correction). The
# academy lesson-01 starter scene is the packaged cinematic
# single-scene document, so the Director View HTML report is
# generated from shipped bytes in the clean env.
DLAB_INPUT="$INSTALL/share/saiakera/academy/docs/examples/action-cinema/01-pillar-reveal/starter.json"
if [ -f "$DLAB_INPUT" ]; then
    rm -f "$WORK/cinematic/director-lab.html"
    sim "$WORK" lab "$DLAB_INPUT" \
        "$WORK/cinematic/director-lab.html" >"$WORK/cinematic/lab.json" 2>"$WORK/cinematic/lab.err"
    rc_dlab=$?
    if [ "$rc_dlab" -eq 0 ] && [ -s "$WORK/cinematic/director-lab.html" ] \
        && grep -qi '<html' "$WORK/cinematic/director-lab.html" \
        && grep -qi 'director view' "$WORK/cinematic/director-lab.html"; then
        record director_view_lab PASS \
            "lab over packaged academy lesson-01 scene exit 0; Director View (SAI-079) marker present in director-lab.html $(stat -c %s "$WORK/cinematic/director-lab.html") bytes"
    else
        record_fail director_view_lab "lab over packaged academy scene exit=$rc_dlab or Director View marker missing (SAI-079 surface): $(tail -n 1 "$WORK/cinematic/lab.err" 2>/dev/null)"
    fi
else
    record_fail director_view_lab "packaged academy lesson-01 scene missing at $DLAB_INPUT"
fi

# --- articulated-motion fixture from packaged bytes (SAI-095) -----
# The CLI-real half of SAI-094 step 05 (freeze/orbit) runs from
# the packaged academy: frame probes must map montage
# 59->59, 60->60, 95->60 (frozen), 119->83, and the Director
# sheet must report the mapped world clock (max-exclusive 84)
# while honestly staying not_run on motion diagnostics (the
# CLI director has no motion producer; SAI-092). The fall
# fixture (step 04) is library-only: here it is parse-checked
# as packaged data; its bake equality is builder-test evidence
# (tests/sai094_academy.rs via g2), never claimed from the CLI.
ARTIC_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy/docs/examples/action-cinema" "$WORK" <<'PYEOF' 2>"$WORK/articulated.err" || echo PARSE_ERROR
import json, pathlib, subprocess, sys

binary = sys.argv[1]
ac = pathlib.Path(sys.argv[2])
work = pathlib.Path(sys.argv[3])
out = work / "cinematic"
env = {"PATH": "/usr/bin:/bin", "HOME": str(work / "home"),
       "LANG": "C.UTF-8", "TMPDIR": str(work / ".tmp")}
artic = ac / "articulated-motion"
fall = artic / "04-fall/fall-clip.json"
bullet = artic / "05-freeze-orbit/bullet.json"
film = artic / "05-freeze-orbit/bullet-film.json"
for path in (fall, bullet, film):
    assert path.is_file(), f"packaged articulated fixture missing: {path}"
json.loads(fall.read_bytes())  # library fixture ships as parseable data

def run(args, expect=0):
    proc = subprocess.run([binary, *args], capture_output=True, text=True,
                          cwd=work, env=env, timeout=300)
    assert proc.returncode == expect, (args, proc.returncode, proc.stderr[:300])
    return proc

mapped = []
for montage in (59, 60, 95, 119):
    data = json.loads(run(["frame", str(film), str(montage)]).stdout)
    mapped.append(data["world_frame"])
assert mapped == [59, 60, 60, 83], mapped
dest = out / "articulated-director.html"
dest.unlink(missing_ok=True)
report = json.loads(run(["lab", "--director", str(film), str(dest)]).stdout)
assert dest.is_file() and dest.stat().st_size > 0, "director sheet not written"
diag = report["motion_diagnostics"]
assert diag["status"] == "not_run", diag
assert "no_motion_producer_supplied" in diag["notes"], diag
assert diag["clocks"]["montage_frames"] == 120, diag["clocks"]
assert diag["clocks"]["world_frame_max_exclusive"] == 84, diag["clocks"]
print("bullet frame mapping 59->59 60->60 95->60(frozen) 119->83; "
      "director clocks montage=120 world_max_exclusive=84; "
      "motion_diagnostics=not_run(no_motion_producer_supplied); fall-clip.json parses as packaged data")
PYEOF
)
if [ "$ARTIC_DETAIL" != "PARSE_ERROR" ]; then
    record articulated_fixture_smoke PASS "$ARTIC_DETAIL"
else
    record_fail articulated_fixture_smoke "articulated bullet/fall fixture from packaged bytes failed: $(tail -n 1 "$WORK/articulated.err" 2>/dev/null)"
fi

# --- determinism rerun: Director sheet byte-identity (SAI-095) ----
# The rerun scope the product guarantees, exercised across two
# processes in the clean env: same inputs -> byte-identical
# HTML sheet and JSON stdout (the SAI-092 in-process guarantee
# sai092_motion_sheet_determinism_byte_identical, replayed here
# from packaged bytes). Bake replay bit-identity is the
# library SamePlatformBitIdentical class (builder tests);
# cross-platform bit-identity is never claimed.
RERUN_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy/docs/examples/action-cinema" "$WORK" <<'PYEOF' 2>"$WORK/determinism-rerun.err" || echo PARSE_ERROR
import pathlib, subprocess, sys

binary = sys.argv[1]
ac = pathlib.Path(sys.argv[2])
work = pathlib.Path(sys.argv[3])
out = work / "cinematic"
env = {"PATH": "/usr/bin:/bin", "HOME": str(work / "home"),
       "LANG": "C.UTF-8", "TMPDIR": str(work / ".tmp")}
film = ac / "articulated-motion/05-freeze-orbit/bullet-film.json"

def director(name):
    dest = out / name
    dest.unlink(missing_ok=True)
    proc = subprocess.run([binary, "lab", "--director", str(film), str(dest)],
                          capture_output=True, cwd=work, env=env, timeout=300)
    assert proc.returncode == 0, (proc.returncode, proc.stderr[:300])
    return dest.read_bytes(), proc.stdout

html_a, json_a = director("rerun-director-a.html")
html_b, json_b = director("rerun-director-b.html")
assert html_a == html_b, "director HTML differs between reruns"
assert json_a == json_b, "director JSON stdout differs between reruns"
print(f"director rerun byte-identical: html={len(html_a)}B json_stdout={len(json_a)}B (2 processes, clean env)")
PYEOF
)
if [ "$RERUN_DETAIL" != "PARSE_ERROR" ]; then
    record determinism_rerun PASS "$RERUN_DETAIL"
else
    record_fail determinism_rerun "Director sheet rerun not byte-identical: $(tail -n 1 "$WORK/determinism-rerun.err" 2>/dev/null)"
fi

# --- MCP handshake over stdio with the packaged binary ------------
# Rooted at the packaged academy tree so the host-fixed scene,
# catalog, composition and timeline all come from shipped bytes.
# The five cinematic tools (SAI-064) are called, not just listed:
# context, scoped impact, continuity, compose preview and
# proposal preview each must return structuredContent.
MCP_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/academy" "$WORK" <<'PYEOF' 2>"$WORK/mcp-handshake.err" || echo PARSE_ERROR
import json, pathlib, subprocess, sys, os

binary, root, work = sys.argv[1], sys.argv[2], sys.argv[3]
env = {"PATH": "/usr/bin:/bin", "HOME": os.path.join(work, "home"),
       "LANG": "C.UTF-8", "TMPDIR": os.path.join(work, ".tmp")}
store = os.path.join(work, "mcp-store")
ac_rel = "docs/examples/action-cinema"

def call(msg_id, name, arguments):
    return {"jsonrpc": "2.0", "id": msg_id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}}


# Proposal document as data, generated by the packaged binary's CLI.
ac = pathlib.Path(root) / ac_rel
proc0 = subprocess.run(
    [binary, "cinematic", "--propose",
     str(ac / "03-dojo-continuity/starter.json"),
     str(ac / "03-dojo-continuity/solution.json"), "Preserve direction"],
    capture_output=True, text=True, cwd=work, env=env, timeout=120)
assert proc0.returncode == 0, (proc0.returncode, proc0.stderr)
proposal = json.loads(proc0.stdout)
starter = json.load(open(ac / "03-dojo-continuity/starter.json"))
messages = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2024-11-05", "capabilities": {},
        "clientInfo": {"name": "verify-clean-consumer", "version": "0"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
    call(3, "saiakera_discover", {}),
    call(4, "saiakera_cinematic_context", {}),
    call(5, "saiakera_cinematic_impact", {"target": "instance:traveller"}),
    call(6, "saiakera_cinematic_continuity", {}),
    call(7, "saiakera_cinematic_compose_preview", {}),
    call(8, "saiakera_cinematic_preview_proposal",
         {"current": starter, "proposal": proposal}),
]
payload = "\n".join(json.dumps(m) for m in messages) + "\n"
proc = subprocess.run(
    [binary, "mcp", "--root", root,
     "--scene", f"{ac_rel}/01-pillar-reveal/starter.json",
     "--catalog", f"{ac_rel}/project.json",
     "--composition", f"{ac_rel}/04-station-duel/starter.composition.json",
     "--timeline", f"{ac_rel}/production/timeline.json",
     "--store", store],
    input=payload, capture_output=True, text=True, cwd=work, env=env, timeout=120)
assert proc.returncode == 0, (proc.returncode, proc.stderr)
responses = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
by_id = {r.get("id"): r for r in responses}
assert by_id[1]["result"]["protocolVersion"] == "2024-11-05", by_id.get(1)
tools = [t["name"] for t in by_id[2]["result"]["tools"]]
expected = ["saiakera_discover", "saiakera_diagnose", "saiakera_film_report",
            "saiakera_repair", "saiakera_check_film", "saiakera_list_takes",
            "saiakera_open_take", "saiakera_read_frame", "saiakera_read_clock_range",
            "saiakera_cinematic_context", "saiakera_cinematic_impact",
            "saiakera_cinematic_continuity", "saiakera_cinematic_compose_preview",
            "saiakera_cinematic_preview_proposal", "saiakera_run_recipe"]
assert tools == expected, tools
for msg_id in (3, 4, 5, 6, 7, 8):
    assert "structuredContent" in by_id[msg_id].get("result", {}), (msg_id, by_id.get(msg_id))
print("protocol=2024-11-05 tools=15 discover+cinematic(5)=ok")
PYEOF
)
if [ "$MCP_DETAIL" != "PARSE_ERROR" ]; then
    record mcp_handshake PASS "$MCP_DETAIL"
else
    record_fail mcp_handshake "initialize/tools/list/discover+cinematic handshake failed: $(tail -n 1 "$WORK/mcp-handshake.err" 2>/dev/null)"
fi

# --- update simulation: reinstall over itself, projects survive ---
HASH_BEFORE=$(bin_sha)
printf 'user sentinel - do not delete\n' >"$PROJECTS/SENTINEL.txt"
mkdir -p "$PROJECTS/my-cinematic"
printf '{"sentinel":"cinematic user project - do not delete"}\n' \
    >"$PROJECTS/my-cinematic/project.json"
extract_to_install "$ARCHIVE"
HASH_AFTER=$(bin_sha)
if [ -f "$PROJECTS/SENTINEL.txt" ] && [ -f "$PROJECTS/my-cinematic/project.json" ] \
    && grep -q 'cinematic user project' "$PROJECTS/my-cinematic/project.json" \
    && [ -f "$PROJ/puerto.json" ] && [ "$HASH_BEFORE" = "$HASH_AFTER" ]; then
    record update_reinstall_preserves_projects PASS \
        "reinstall over install prefix kept sentinel+cinematic project+puerto project; binary sha256=$HASH_BEFORE"
else
    record_fail update_reinstall_preserves_projects "sentinel/project lost or binary changed on identical reinstall"
fi

# --- uninstall: remove only the install prefix --------------------
rm -rf "$INSTALL"
if [ ! -e "$BIN" ] && [ -f "$PROJECTS/SENTINEL.txt" ] \
    && [ -f "$PROJECTS/my-cinematic/project.json" ] && [ -f "$PROJ/puerto.json" ]; then
    record uninstall_preserves_projects PASS "install prefix removed; sentinel+cinematic+puerto projects intact in $PROJECTS"
else
    record_fail uninstall_preserves_projects "binary remains or user projects were deleted"
fi

# --- rollback: A -> B -> A restores exact bytes -------------------
# The older binary must also RUN (SAI-084): byte equality alone
# would pass a rollback target that cannot execute. `version
# --json` under the same clean env is the minimal execution proof.
if [ -n "$ROLLBACK" ]; then
    extract_to_install "$ROLLBACK"
    SHA_A=$(bin_sha)
    sim "$WORK" version --json >"$WORK/rollback-version.json" 2>"$WORK/rollback-version.err"
    rc_rb=$?
    if [ "$rc_rb" -ne 0 ]; then
        record_fail rollback_restores_bytes \
            "older binary does not run in the clean env (version exit=$rc_rb): $(tail -n 1 "$WORK/rollback-version.err" 2>/dev/null)"
    else
        extract_to_install "$ARCHIVE"
        SHA_B=$(bin_sha)
        extract_to_install "$ROLLBACK"
        SHA_A2=$(bin_sha)
        if [ "$SHA_A" != "$SHA_B" ] && [ "$SHA_A" = "$SHA_A2" ]; then
            RB_REV=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["build_revision"])' "$WORK/rollback-version.json" 2>/dev/null || echo unknown)
            record rollback_restores_bytes PASS \
                "older binary runs (revision $RB_REV); A=$SHA_A B=$SHA_B reinstall-A=$SHA_A2 (A restored exactly)"
            # Leave the rollback archive installed (the older build).
        elif [ "$SHA_A" = "$SHA_B" ]; then
            record_fail rollback_restores_bytes \
                "both archives carry identical binary bytes ($SHA_A); rollback indistinguishable - supply a different build"
        else
            record_fail rollback_restores_bytes "A=$SHA_A B=$SHA_B A2=$SHA_A2"
        fi
    fi
else
    record rollback_restores_bytes NOT_RUN "single archive supplied; pass --rollback OLDER.tar.gz"
    extract_to_install "$ARCHIVE"
fi

echo "== summary ($WORK)"
printf '%s\n' "${RESULTS[@]}"
echo "workdir: $WORK"
if [ "$CLEAN" -eq 1 ]; then
    rm -rf "$WORK"
    echo "workdir cleaned (--clean)"
fi
if [ "$fails" -ne 0 ]; then
    echo "verify: FAIL ($fails guarantee(s) failed)"
    exit 1
fi
echo "verify: PASS (no FAIL; NOT_RUN entries are declared above)"
exit 0
