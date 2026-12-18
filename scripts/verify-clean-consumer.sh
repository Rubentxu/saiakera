#!/usr/bin/env bash
# Verify a Saiakera release candidate from its extracted bytes in
# a clean consumer (SAI-054): no Rust, no source checkout.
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
#   help, version, doctor, schema_equality, init_inspect_plan,
#   puerto_regression (diagnose F72), lab, demo, guide_ffmpeg,
#   mcp_handshake, update_reinstall_preserves_projects,
#   uninstall_preserves_projects, rollback_restores_bytes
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
        -h | --help) sed -n '2,33p' "$0"; exit 0 ;;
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
    record internal_sha256sums PASS "sha256sum -c SHA256SUMS ok ($(wc -l <"$WORK/sha256sum-check.txt") files)"
else
    record_fail internal_sha256sums "sha256sum -c failed; see $WORK/sha256sum-check.txt"
fi

EXPECTED_LAYOUT='LICENSE-APACHE
LICENSE-MIT
SHA256SUMS
VERSION.json
bin/saiakera
docs/MANUAL.es.md
docs/QUICKSTART.md
share/saiakera/examples/near.json
share/saiakera/examples/puerto.json
share/saiakera/examples/two-views.json
share/saiakera/sbom.json
share/saiakera/schema.json'
ACTUAL_LAYOUT=$(cd "$INSTALL" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
if [ "$ACTUAL_LAYOUT" = "$EXPECTED_LAYOUT" ]; then
    record layout_allowlist PASS "exact 12-file allowlist"
else
    record_fail layout_allowlist "layout differs from allowlist; diff (expected vs actual):"
    diff <(printf '%s\n' "$EXPECTED_LAYOUT") <(printf '%s\n' "$ACTUAL_LAYOUT") || true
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
VERSION_DETAIL=$(python3 - "$WORK/version.json" "$INSTALL/VERSION.json" "$rc_plain" "$rc_json" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, sys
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
assert release["features"] == ["mcp"], release["features"]
assert release["schema"] == "saiakera.release.v1", release["schema"]
print(f"version={value['version']} build_revision={rev} target={release['target']}")
PYEOF
)
if [ "$VERSION_DETAIL" != "PARSE_ERROR" ]; then
    record version PASS "$VERSION_DETAIL"
else
    record_fail version "version --json / VERSION.json mismatch (plain_rc=$rc_plain json_rc=$rc_json)"
fi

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

# --- MCP handshake over stdio with the packaged binary ------------
MCP_DETAIL=$(python3 - "$BIN" "$INSTALL/share/saiakera/examples" "$WORK" <<'PYEOF' 2>/dev/null || echo PARSE_ERROR
import json, subprocess, sys, os

binary, root, work = sys.argv[1], sys.argv[2], sys.argv[3]
env = {"PATH": "/usr/bin:/bin", "HOME": os.path.join(work, "home"),
       "LANG": "C.UTF-8", "TMPDIR": os.path.join(work, ".tmp")}
store = os.path.join(work, "mcp-store")
messages = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2024-11-05", "capabilities": {},
        "clientInfo": {"name": "verify-clean-consumer", "version": "0"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "saiakera_discover", "arguments": {}}},
]
payload = "\n".join(json.dumps(m) for m in messages) + "\n"
proc = subprocess.run(
    [binary, "mcp", "--root", root, "--scene", "puerto.json", "--store", store],
    input=payload, capture_output=True, text=True, cwd=work, env=env, timeout=120)
assert proc.returncode == 0, (proc.returncode, proc.stderr)
responses = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
by_id = {r.get("id"): r for r in responses}
assert by_id[1]["result"]["protocolVersion"] == "2024-11-05", by_id.get(1)
tools = [t["name"] for t in by_id[2]["result"]["tools"]]
expected = ["saiakera_discover", "saiakera_diagnose", "saiakera_film_report",
            "saiakera_repair", "saiakera_check_film", "saiakera_list_takes",
            "saiakera_open_take", "saiakera_read_frame"]
assert tools == expected, tools
assert "structuredContent" in by_id[3]["result"], by_id.get(3)
print("protocol=2024-11-05 tools=8 discover=ok")
PYEOF
)
if [ "$MCP_DETAIL" != "PARSE_ERROR" ]; then
    record mcp_handshake PASS "$MCP_DETAIL"
else
    record_fail mcp_handshake "initialize/tools/list/discover handshake failed"
fi

# --- update simulation: reinstall over itself, projects survive ---
HASH_BEFORE=$(bin_sha)
printf 'user sentinel - do not delete\n' >"$PROJECTS/SENTINEL.txt"
extract_to_install "$ARCHIVE"
HASH_AFTER=$(bin_sha)
if [ -f "$PROJECTS/SENTINEL.txt" ] && [ -f "$PROJ/puerto.json" ] \
    && [ "$HASH_BEFORE" = "$HASH_AFTER" ]; then
    record update_reinstall_preserves_projects PASS \
        "reinstall over install prefix kept sentinel+project; binary sha256=$HASH_BEFORE"
else
    record_fail update_reinstall_preserves_projects "sentinel/project lost or binary changed on identical reinstall"
fi

# --- uninstall: remove only the install prefix --------------------
rm -rf "$INSTALL"
if [ ! -e "$BIN" ] && [ -f "$PROJECTS/SENTINEL.txt" ] && [ -f "$PROJ/puerto.json" ]; then
    record uninstall_preserves_projects PASS "install prefix removed; sentinel+project intact in $PROJECTS"
else
    record_fail uninstall_preserves_projects "binary remains or user projects were deleted"
fi

# --- rollback: A -> B -> A restores exact bytes -------------------
if [ -n "$ROLLBACK" ]; then
    extract_to_install "$ROLLBACK"
    SHA_A=$(bin_sha)
    extract_to_install "$ARCHIVE"
    SHA_B=$(bin_sha)
    extract_to_install "$ROLLBACK"
    SHA_A2=$(bin_sha)
    if [ "$SHA_A" != "$SHA_B" ] && [ "$SHA_A" = "$SHA_A2" ]; then
        record rollback_restores_bytes PASS \
            "A=$SHA_A B=$SHA_B reinstall-A=$SHA_A2 (A restored exactly)"
        # Leave the rollback archive installed (the older build).
    elif [ "$SHA_A" = "$SHA_B" ]; then
        record_fail rollback_restores_bytes \
            "both archives carry identical binary bytes ($SHA_A); rollback indistinguishable - supply a different build"
    else
        record_fail rollback_restores_bytes "A=$SHA_A B=$SHA_B A2=$SHA_A2"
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
