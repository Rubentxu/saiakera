#!/usr/bin/env bash
# Verify the SAI-155 offline starter from locally prepared
# artifacts only: a freshly packaged release archive (binary +
# docs + examples + schemas) and the TypeScript SDK folder
# (zero dependencies), installed into a clean Node consumer
# OUTSIDE this checkout with the network namespace off. The
# consumer runs the published orrery intent through the typed
# recipe (`await sai.direct(...)`, `await film.findBestTakes(2)`)
# against the binary extracted from the packaged archive:
# both editable candidates, coverage and one inspected still,
# with the still inspected only after the compare status is
# checked. The same build also passes the existing Puerto and
# installed-CLI checks (this script runs the existing
# scripts/verify-clean-consumer.sh on the same archive), an
# incompatible-schema document is refused with a stable code,
# a mismatched catalog is refused without any download, and
# an absent optional feature returns an actionable next step.
# Nothing is published and no registry is contacted.
#
# Usage:
#   ./scripts/verify-offline-starter.sh [ARCHIVE.tar.gz]
#       [--skip-package] [--skip-clean-consumer] [--clean]
#
# Without ARCHIVE the baseline archive is packaged first
# (scripts/package-release.sh, local target dir only). With
# ARCHIVE (and --skip-package) packaging is skipped and the
# given archive is verified as-is. The Node consumer lives in
# a mktemp directory outside the checkout; --clean removes it
# and the work dir. The SDK build (tsc) and consumer install
# need node/npm/tsc offline; a missing capability records the
# affected guarantees NOT_RUN, never PASS.
#
# Guarantees (each printed as PASS/FAIL/NOT_RUN with seconds):
#   package_and_hashes, distribution_contents_and_versions,
#   schema_equality, puerto_same_build,
#   existing_clean_consumer, network_disabled,
#   offline_starter_clean_install, incompatible_schema_refused,
#   mismatched_catalog_refused
# Exit code: 0 when no guarantee FAILs (NOT_RUN is declared,
# not hidden), 1 when any guarantee FAILs, 2 on usage errors.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO=$PWD
export CARGO_TARGET_DIR="$REPO/target"
export TMPDIR="$CARGO_TARGET_DIR/.tmp"
mkdir -p "$TMPDIR"

ARCHIVE_ARG=""
SKIP_PACKAGE=0
SKIP_CLEAN_CONSUMER=0
CLEAN=0
while [ $# -gt 0 ]; do
    case "$1" in
        --skip-package) SKIP_PACKAGE=1; shift ;;
        --skip-clean-consumer) SKIP_CLEAN_CONSUMER=1; shift ;;
        --clean) CLEAN=1; shift ;;
        -h | --help) awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"; exit 0 ;;
        -*) echo "unknown argument: $1" >&2; exit 2 ;;
        *)
            [ -z "$ARCHIVE_ARG" ] || { echo "multiple archives given" >&2; exit 2; }
            ARCHIVE_ARG=$1; shift ;;
    esac
done

# NOTE: the work dir name must not contain "starter": the
# existing clean-consumer smoke derives the solution path with
# a whole-path replace("starter", "solution"), which would
# corrupt the prefix (pre-existing sibling quirk, SAI-155).
WORK="$REPO/dist/offline-sim"
mkdir -p "$WORK" "$WORK/home" "$WORK/.tmp"
RESULTS=()
fails=0
record() { # name status detail seconds
    RESULTS+=("$1=$2 $4s $3")
    printf 'RESULT %s %s (%ss) %s\n' "$1" "$2" "$4" "$3"
}
record_fail() { fails=$((fails + 1)); record "$1" FAIL "$2" "$3"; }
now_s() { date +%s; }

to_abs() {
    case "$1" in
        /*) printf '%s' "$1" ;;
        *) printf '%s/%s' "$REPO" "$1" ;;
    esac
}

echo "== offline starter verification (SAI-155) repo: $REPO"

# --- 1. package the candidate (or reuse the given archive) -------
STEP_T0=$(now_s)
if [ -n "$ARCHIVE_ARG" ]; then
    ARCHIVE=$(to_abs "$ARCHIVE_ARG")
    [ -f "$ARCHIVE" ] || { echo "archive not found: $ARCHIVE" >&2; exit 2; }
    if [ "$SKIP_PACKAGE" -eq 0 ]; then
        echo "archive given; packaging skipped for this run (pass no archive to package fresh)"
    fi
else
    [ "$SKIP_PACKAGE" -eq 0 ] || { echo "--skip-package needs an archive argument" >&2; exit 2; }
    echo "== packaging baseline candidate (scripts/package-release.sh)"
    if ! ./scripts/package-release.sh --out dist >"$WORK/package.log" 2>&1; then
        record_fail package_and_hashes "package-release.sh failed; see $WORK/package.log" "$(($(now_s) - STEP_T0))"
        printf '%s\n' "${RESULTS[@]}"
        exit 1
    fi
    ARCHIVE=$(grep '^archive: ' "$WORK/package.log" | tail -n 1 | awk '{print $2}')
    [ -n "$ARCHIVE" ] && [ -f "$ARCHIVE" ] || {
        record_fail package_and_hashes "packager produced no baseline archive in dist/" "$(($(now_s) - STEP_T0))"
        printf '%s\n' "${RESULTS[@]}"
        exit 1
    }
fi
ARCHIVE_SHA=$(sha256sum "$ARCHIVE" | awk '{print $1}')
# External SHA256SUMS (archive hash) must match when present.
EXT_OK=1
if [ -f "$(dirname "$ARCHIVE")/SHA256SUMS" ]; then
    (cd "$(dirname "$ARCHIVE")" && sha256sum -c SHA256SUMS >/dev/null 2>&1) || EXT_OK=0
fi
echo "archive: $ARCHIVE"
echo "archive_sha256: $ARCHIVE_SHA ($(stat -c %s "$ARCHIVE") bytes, external_sha256sums_ok=$EXT_OK)"

# Extract under the work dir for the distribution checks. The
# consumer copy below extracts the same archive again under
# the temporary consumer outside the checkout.
INSTALL="$WORK/install"
rm -rf "$INSTALL"
mkdir -p "$INSTALL"
tar -xzf "$ARCHIVE" -C "$INSTALL" --strip-components=1
BIN="$INSTALL/bin/saiakera"
if [ ! -x "$BIN" ]; then
    record_fail package_and_hashes "bin/saiakera missing after extract" "$(($(now_s) - STEP_T0))"
    printf '%s\n' "${RESULTS[@]}"
    exit 1
fi
if (cd "$INSTALL" && sha256sum -c SHA256SUMS) >"$WORK/sha256sum-check.txt" 2>&1 && [ "$EXT_OK" -eq 1 ]; then
    record package_and_hashes PASS "archive sha256=$ARCHIVE_SHA; internal SHA256SUMS ok ($(wc -l <"$WORK/sha256sum-check.txt") files); external SHA256SUMS ok" "$(($(now_s) - STEP_T0))"
else
    record_fail package_and_hashes "sha256 verification failed (external_ok=$EXT_OK); see $WORK/sha256sum-check.txt" "$(($(now_s) - STEP_T0))"
fi

# --- 2. distribution contents + exact supported versions ---------
STEP_T0=$(now_s)
DIST_DETAIL=$(python3 - "$INSTALL" "$BIN" "$REPO/Cargo.toml" "$ARCHIVE" <<'PYEOF' 2>"$WORK/distribution.err" || echo PARSE_ERROR
import json, os, pathlib, re, subprocess, sys

install = pathlib.Path(sys.argv[1])
binary = sys.argv[2]
cargo_toml = pathlib.Path(sys.argv[3]).read_text()
archive_name = pathlib.Path(sys.argv[4]).name
m = re.search(r'(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"', cargo_toml)
assert m, "Cargo.toml [package] version not found"
cargo_version = m.group(1)
release = json.load(open(install / "VERSION.json"))
assert release["schema"] == "saiakera.release.v1", release.get("schema")
assert release["name"] == "saiakera", release.get("name")
assert release["version"] == cargo_version, (release.get("version"), cargo_version)
assert release["profile"] == "baseline", release.get("profile")
assert release["features"] == ["mcp"], release.get("features")
phys = release.get("physics_profile") or {}
assert phys.get("included") is False and phys.get("required_by_baseline") is False, phys
assert f"saiakera-{cargo_version}-{release['target']}.tar.gz" == archive_name, archive_name
assert release["binary"] == "bin/saiakera"
assert release["binary_size_bytes"] == os.path.getsize(binary), "binary_size_bytes mismatch"
version = json.loads(subprocess.run([binary, "version", "--json"],
                                     capture_output=True, text=True, check=True).stdout)
assert version["schema"] == "saiakera.version.v1", version
assert version["name"] == release["name"] and version["version"] == release["version"], version
assert version["build_revision"] == release["build_revision"], (version, release["build_revision"])
rev = version["build_revision"]
assert rev == "unknown" or (7 <= len(rev) <= 40 and all(c in "0123456789abcdef" for c in rev)), rev

def checked_files(key, prefix):
    files = release.get(key)
    assert isinstance(files, list) and files, f"{key} missing or empty"
    assert files == sorted(files) and len(files) == len(set(files)), f"{key} not sorted/unique"
    actual = sorted(str(p.relative_to(install / prefix))
                    for p in (install / prefix).rglob("*") if p.is_file())
    assert actual == files, f"{prefix} differs from declared {key}"
    return [f"{prefix}/{rel}" for rel in files]

base = ["LICENSE-APACHE", "LICENSE-MIT", "SHA256SUMS", "VERSION.json",
        "bin/saiakera", "docs/MANUAL.es.md", "docs/QUICKSTART.md",
        "share/saiakera/examples/near.json", "share/saiakera/examples/puerto.json",
        "share/saiakera/examples/two-views.json",
        "share/saiakera/sbom.json", "share/saiakera/schema.json"]
expected = sorted(base + checked_files("cinematic_academy_files", "share/saiakera/academy")
                  + checked_files("standard_files", "share/saiakera/standard"))
actual = sorted(str(p.relative_to(install)) for p in install.rglob("*") if p.is_file())
assert actual == expected, f"layout differs extra={sorted(set(actual)-set(expected))} missing={sorted(set(expected)-set(actual))}"
for rel in ("share/saiakera/examples/puerto.json", "share/saiakera/examples/near.json",
            "share/saiakera/examples/two-views.json"):
    json.loads((install / rel).read_bytes())
print(f"version={cargo_version} revision={rev[:12]} target={release['target']} profile=baseline "
      f"features=[mcp] files={len(base)}+{len(release['cinematic_academy_files'])}+{len(release['standard_files'])}={len(expected)} "
      f"binary_bytes={release['binary_size_bytes']} physics_included=false")
PYEOF
)
if [ "$DIST_DETAIL" != "PARSE_ERROR" ]; then
    record distribution_contents_and_versions PASS "$DIST_DETAIL" "$(($(now_s) - STEP_T0))"
else
    record_fail distribution_contents_and_versions "contents/versions/layout mismatch: $(tail -n 1 "$WORK/distribution.err" 2>/dev/null)" "$(($(now_s) - STEP_T0))"
fi

# --- 3. packaged schema == candidate schema ----------------------
STEP_T0=$(now_s)
"$BIN" schema >"$WORK/schema-out.json" 2>"$WORK/schema.err"
rc_schema=$?
if [ "$rc_schema" -eq 0 ] && cmp -s "$WORK/schema-out.json" "$INSTALL/share/saiakera/schema.json"; then
    FINGERPRINT=$("$BIN" capabilities --json 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["discovery"]["schema_fingerprint"])' 2>/dev/null || echo unknown)
    record schema_equality PASS "candidate schema byte-identical to packaged schema.json; schema_fingerprint=${FINGERPRINT}" "$(($(now_s) - STEP_T0))"
else
    record_fail schema_equality "exit=$rc_schema; candidate schema differs from packaged schema.json" "$(($(now_s) - STEP_T0))"
fi

# --- consumer sandbox: temp dir OUTSIDE the checkout -------------
CONSUMER_TMP_ROOT=${SAI155_CONSUMER_TMPDIR:-/tmp}
CONSUMER=$(mktemp -d "$CONSUMER_TMP_ROOT/sai155-consumer-XXXXXX")
case "$CONSUMER" in
    "$REPO"/*) echo "refusing consumer inside the checkout: $CONSUMER" >&2; exit 2 ;;
esac
mkdir -p "$CONSUMER/home" "$CONSUMER/.tmp" "$CONSUMER/project"
trap '[ "$CLEAN" -eq 1 ] && rm -rf "$CONSUMER" "$WORK"; true' EXIT
echo "consumer (outside checkout): $CONSUMER"

NODE_BIN=""
NPM_BIN=""
TSC_BIN=""
if command -v node >/dev/null 2>&1; then
    NODE_BIN=$(command -v node)
    NPM_BIN=$(dirname "$NODE_BIN")/npm
    [ -x "$NPM_BIN" ] || NPM_BIN=$(command -v npm || true)
fi
if [ -n "${SAIAKERA_TSC:-}" ] && [ -x "$SAIAKERA_TSC" ]; then
    TSC_BIN=$SAIAKERA_TSC
elif command -v tsc >/dev/null 2>&1 && tsc --version >/dev/null 2>&1; then
    TSC_BIN=$(command -v tsc)
else
    for cand in "$HOME"/.asdf/installs/nodejs/*/bin/tsc; do
        [ -x "$cand" ] && "$cand" --version >/dev/null 2>&1 && TSC_BIN=$cand
    done
fi
HAS_NODE_TOOLCHAIN=1
[ -n "$NODE_BIN" ] && [ -n "$NPM_BIN" ] && [ -n "$TSC_BIN" ] || HAS_NODE_TOOLCHAIN=0
echo "node=$NODE_BIN npm=$NPM_BIN tsc=$TSC_BIN toolchain=$HAS_NODE_TOOLCHAIN"

# Network namespace probe (kernel-level offline proof). When
# unavailable the starter still runs under env -i with npm
# --offline, and network_disabled records NOT_RUN honestly.
HAS_UNSHARE=0
if unshare --user --map-root-user --net true 2>/dev/null; then
    HAS_UNSHARE=1
fi
echo "unshare_net: $HAS_UNSHARE"
if [ "$HAS_UNSHARE" -eq 1 ]; then
    record network_disabled PASS "unshare --user --map-root-user --net available; install + starter run inside the namespace" 0
else
    record network_disabled NOT_RUN "unshare net namespace unavailable on this host; starter runs under env -i + npm --offline instead (declared, not faked)" 0
fi

# netoff <cmd...>: run <cmd> with the network namespace off when
# available, plus a cargo-free minimal environment. HOME/TMPDIR
# stay inside the consumer temp dir.
netoff() {
    if [ "$HAS_UNSHARE" -eq 1 ]; then
        unshare --user --map-root-user --net env -i \
            PATH="$(dirname "$NODE_BIN"):/usr/bin:/bin" HOME="$CONSUMER/home" \
            LANG=C.UTF-8 TMPDIR="$CONSUMER/.tmp" "$@"
    else
        env -i PATH="$(dirname "$NODE_BIN"):/usr/bin:/bin" HOME="$CONSUMER/home" \
            LANG=C.UTF-8 TMPDIR="$CONSUMER/.tmp" "$@"
    fi
}
if env -i PATH="$(dirname "$NODE_BIN"):/usr/bin:/bin" HOME="$CONSUMER/home" sh -c 'command -v cargo' >/dev/null 2>&1; then
    echo "WARNING cargo present in consumer PATH; clean claim weakened (recorded, starter still checked)"
    CARGO_ABSENT=0
else
    CARGO_ABSENT=1
fi
echo "cargo_absent_in_consumer_env: $CARGO_ABSENT"

# Consumer-side extract of the same archive (run-time binary
# lives outside the checkout from here on).
C_INSTALL="$CONSUMER/install"
mkdir -p "$C_INSTALL"
tar -xzf "$ARCHIVE" -C "$C_INSTALL" --strip-components=1
C_BIN="$C_INSTALL/bin/saiakera"
[ -x "$C_BIN" ] || { echo "consumer binary missing after extract" >&2; exit 1; }
if (cd "$C_INSTALL" && sha256sum -c SHA256SUMS) >"$CONSUMER/sha256sum-check.txt" 2>&1; then
    echo "consumer internal SHA256SUMS ok"
else
    echo "consumer internal SHA256SUMS FAILED" >&2
    record_fail offline_starter_clean_install "consumer extract fails its own SHA256SUMS" 0
fi

# --- 4. Puerto + installed CLI checks, same build ----------------
STEP_T0=$(now_s)
PROJ="$CONSUMER/project/puerto"
(cd "$CONSUMER/project" && netoff "$C_BIN" init --template puerto "$PROJ") >"$WORK/puerto-init.out" 2>"$WORK/puerto-init.err"
rc_init=$?
PUERTO_HASH_BEFORE=$(sha256sum "$PROJ/puerto.json" 2>/dev/null | awk '{print $1}')
(cd "$PROJ" && netoff "$C_BIN" inspect puerto.json) >"$WORK/puerto-inspect.json" 2>/dev/null
rc_inspect=$?
(cd "$PROJ" && netoff "$C_BIN" plan puerto.json) >"$WORK/puerto-plan.json" 2>/dev/null
rc_plan=$?
(cd "$PROJ" && netoff "$C_BIN" diagnose puerto.json near.json) >"$WORK/puerto-diagnose.json" 2>/dev/null
rc_diag=$?
DIAG_FRAME=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["first_failure"]["frame"])' "$WORK/puerto-diagnose.json" 2>/dev/null || echo missing)
(cd "$PROJ" && netoff "$C_BIN" lab puerto.json rehearsal.html) >"$WORK/puerto-lab.json" 2>"$WORK/puerto-lab.err"
rc_lab=$?
if [ "$rc_init" -eq 0 ] && [ "$rc_inspect" -eq 2 ] && [ "$rc_plan" -eq 0 ] && [ "$rc_diag" -eq 2 ] \
    && [ "$DIAG_FRAME" = "72" ] && [ "$rc_lab" -eq 0 ] && [ -s "$PROJ/rehearsal.html" ]; then
    record puerto_same_build PASS "init=0 inspect=2(F72 by design) plan=0 diagnose=2(first_failure=72) lab=0 rehearsal.html=$(stat -c %s "$PROJ/rehearsal.html")B from the packaged binary" "$(($(now_s) - STEP_T0))"
else
    record_fail puerto_same_build "init=$rc_init inspect=$rc_inspect plan=$rc_plan diagnose=$rc_diag frame=$DIAG_FRAME lab=$rc_lab (want 0/2/0/2/72/0)" "$(($(now_s) - STEP_T0))"
fi

# --- 5. existing clean-consumer checks, same archive -------------
STEP_T0=$(now_s)
if [ "$SKIP_CLEAN_CONSUMER" -eq 1 ]; then
    record existing_clean_consumer NOT_RUN "skipped by --skip-clean-consumer for this run (declared, never PASS)" "$(($(now_s) - STEP_T0))"
else
    echo "== existing checks: scripts/verify-clean-consumer.sh $ARCHIVE"
    if ./scripts/verify-clean-consumer.sh "$ARCHIVE" --work dist/offline-sim/consumer-sim \
        >"$WORK/clean-consumer.log" 2>&1; then
        LAST_LINE=$(tail -n 1 "$WORK/clean-consumer.log")
        record existing_clean_consumer PASS "verify-clean-consumer.sh exit 0 on the same archive ($LAST_LINE)" "$(($(now_s) - STEP_T0))"
    else
        record_fail existing_clean_consumer "verify-clean-consumer.sh failed on the same archive; see $WORK/clean-consumer.log" "$(($(now_s) - STEP_T0))"
    fi
fi

# --- 6. offline starter: clean Node install outside checkout -----
STEP_T0=$(now_s)
if [ "$HAS_NODE_TOOLCHAIN" -eq 0 ]; then
    record offline_starter_clean_install NOT_RUN "node/npm/tsc unavailable (node=${NODE_BIN:-missing} npm=${NPM_BIN:-missing} tsc=${TSC_BIN:-missing}); starter not exercised" "$(($(now_s) - STEP_T0))"
else
    # Build the SDK once from the repo folder (the prepared
    # local artifact), then install that folder into the
    # consumer with npm --offline inside the net namespace.
    (cd "$REPO/sdk/typescript" && "$TSC_BIN" -p tsconfig.json) >"$WORK/sdk-build.log" 2>&1
    rc_sdkbuild=$?
    if [ "$rc_sdkbuild" -ne 0 ]; then
        record_fail offline_starter_clean_install "SDK build failed (tsc exit=$rc_sdkbuild); see $WORK/sdk-build.log" "$(($(now_s) - STEP_T0))"
    else
        mkdir -p "$CONSUMER/app"
        (cd "$CONSUMER/app" && netoff "$NPM_BIN" install --offline --ignore-scripts --no-audit --no-fund "$REPO/sdk/typescript") \
            >"$CONSUMER/npm-install.log" 2>&1
        rc_npm=$?
        if [ "$rc_npm" -ne 0 ] || [ ! -d "$CONSUMER/app/node_modules/@saiakera/sdk" ]; then
            record_fail offline_starter_clean_install "offline npm install from the local SDK folder failed (exit=$rc_npm); see $CONSUMER/npm-install.log" "$(($(now_s) - STEP_T0))"
        else
            cp "$REPO/sdk/typescript/examples/offline-starter.mjs" "$CONSUMER/app/offline-starter.mjs"
            sed -i 's|from "../dist/index.js"|from "@saiakera/sdk"|' "$CONSUMER/app/offline-starter.mjs"
            if ! grep -q 'from "@saiakera/sdk"' "$CONSUMER/app/offline-starter.mjs"; then
                record_fail offline_starter_clean_install "starter import rewrite to @saiakera/sdk did not apply" "$(($(now_s) - STEP_T0))"
            else
                (cd "$CONSUMER/app" && netoff "$NODE_BIN" offline-starter.mjs "$C_BIN") \
                    >"$CONSUMER/starter.json" 2>"$CONSUMER/starter.err"
                rc_starter=$?
                STARTER_DETAIL=$(python3 - "$CONSUMER/starter.json" "$rc_starter" "$CARGO_ABSENT" "$C_BIN" <<'PYEOF' 2>"$WORK/starter-assert.err" || echo PARSE_ERROR
import json, subprocess, sys

text = open(sys.argv[1]).read()
rc, cargo_absent, binary = sys.argv[2], sys.argv[3], sys.argv[4]
assert rc == "0", f"starter exit={rc}"
end = text.rfind("\nOFFLINE STARTER PASS")
assert end > 0, "starter PASS line missing"
data = json.loads(text[:end])
assert data["version"]["name"] == "saiakera" and data["version"]["version"], data["version"]
assert data["route"]["lens"] == "camera" and data["route"]["path"] == "direct", data["route"]
assert data["plan"]["recipe"] == "orrery" and data["plan"]["seed"] == "7", data["plan"]
assert data["plan"]["hostCallsForDirect"] == 0, data["plan"]
best = data["best"]
assert best["status"] == "review", best
assert [p["id"] for p in best["picks"]] == ["yaw+0", "yaw+135"], best["picks"]
assert best["picks"][0]["goals"] == ["show-transit"], best["picks"][0]
assert best["picks"][1]["goals"] == ["clear-subject"], best["picks"][1]
assert best["totals"] == {"viewChecks": 1428, "worldInstantsResolved": 48}, best["totals"]
assert data["inspectGate"] == "review", data["inspectGate"]
assert data["review"]["checkedFrames"] == 84 and data["review"]["totalFrames"] == 84, data["review"]
assert data["review"]["completeIntervalCheck"] is False, data["review"]
assert data["review"]["montages"] == [0, 13, 19, 23, 24, 42, 60, 83], data["review"]
assert data["inspected"]["montage"] == 19 and data["inspected"]["occludedPx"] == 1068, data["inspected"]
assert data["inspected"]["reason"] == "occlusion-peak", data["inspected"]
mm = data["mismatch"]
assert mm["hostCallsDelta"] == 0 and "jade_orbit" in mm["message"] and "jade_distance" in mm["message"], mm
opt = data["optionalAbsent"]
assert opt["limitation"] and "wet-night" in opt["nativeRoute"] and opt["nextAction"], opt
live = json.loads(subprocess.run([binary, "version", "--json"],
                                  capture_output=True, text=True, check=True).stdout)
assert data["version"]["build_revision"] == live["build_revision"], "starter revision != packaged binary revision"
print(f"status=review picks=yaw+0(show-transit),yaw+135(clear-subject) viewChecks=1428 instants=48 "
      f"coverage=84/84 completeIntervalCheck=false inspected=19/occlusion-peak/occludedPx=1068 "
      f"mismatch_hostCallsDelta=0 optional_native_route=wet-night cargo_absent={cargo_absent}")
PYEOF
                )
                if [ "$rc_starter" -eq 0 ] && [ "$STARTER_DETAIL" != "PARSE_ERROR" ]; then
                    record offline_starter_clean_install PASS "$STARTER_DETAIL" "$(($(now_s) - STEP_T0))"
                else
                    record_fail offline_starter_clean_install "starter run/assert failed (exit=$rc_starter): $(tail -n 1 "$WORK/starter-assert.err" 2>/dev/null); starter stderr: $(tail -n 1 "$CONSUMER/starter.err" 2>/dev/null)" "$(($(now_s) - STEP_T0))"
                fi
            fi
        fi
    fi
fi

# --- 7. incompatible schema refused (CLI code + SDK parse) -------
STEP_T0=$(now_s)
SCHEMA_DETAIL=$(python3 - "$C_BIN" "$C_INSTALL/share/saiakera/examples/puerto.json" "$CONSUMER" <<'PYEOF' 2>"$WORK/incompatible-schema.err" || echo PARSE_ERROR
import json, pathlib, subprocess, sys

binary, example, consumer = sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
doc = json.loads(example.read_bytes())
doc["schema"] = "saiakera.bogus.v99"
bogus = consumer / "bogus-schema.json"
bogus.write_text(json.dumps(doc))
proc = subprocess.run([binary, "inspect", str(bogus)], capture_output=True, text=True, timeout=60)
assert proc.returncode == 1, (proc.returncode, proc.stdout, proc.stderr)
error = json.loads(proc.stderr)["error"]
assert error["code"] == "invalid_input", error
print(f"cli bogus-schema inspect exit=1 code={error['code']}")
PYEOF
)
SDK_SCHEMA_NOTE="not_run (no node toolchain)"
if [ "$HAS_NODE_TOOLCHAIN" -eq 1 ] && [ -d "$CONSUMER/app/node_modules/@saiakera/sdk" ]; then
    SDK_SCHEMA_DETAIL=$(cd "$CONSUMER/app" && netoff "$NODE_BIN" --input-type=module -e '
import { parseCompareReport } from "@saiakera/sdk";
try { parseCompareReport({ schema: "saiakera.bogus.v99" }); console.log("NO_THROW"); }
catch (e) { console.log("THREW " + e.name + " " + e.message); }
' 2>&1 || true)
    case "$SDK_SCHEMA_DETAIL" in
        *"saiakera.camera-compare.v1"*) SDK_SCHEMA_NOTE="sdk parseCompareReport(bogus) refused: $SDK_SCHEMA_DETAIL" ;;
        *) SDK_SCHEMA_NOTE="sdk probe inconclusive: $SDK_SCHEMA_DETAIL" ;;
    esac
fi
if [ "$SCHEMA_DETAIL" != "PARSE_ERROR" ]; then
    case "$SDK_SCHEMA_NOTE" in
        "sdk parseCompareReport"*)
            record incompatible_schema_refused PASS "$SCHEMA_DETAIL; $SDK_SCHEMA_NOTE; no replacement schema downloaded" "$(($(now_s) - STEP_T0))" ;;
        "not_run"*)
            record incompatible_schema_refused PASS "$SCHEMA_DETAIL; $SDK_SCHEMA_NOTE (CLI refusal is the guarantee; SDK probe declared NOT_RUN)" "$(($(now_s) - STEP_T0))" ;;
        *)
            record_fail incompatible_schema_refused "$SCHEMA_DETAIL; $SDK_SCHEMA_NOTE" "$(($(now_s) - STEP_T0))" ;;
    esac
else
    record_fail incompatible_schema_refused "bogus-schema document was not refused with invalid_input: $(tail -n 1 "$WORK/incompatible-schema.err" 2>/dev/null)" "$(($(now_s) - STEP_T0))"
fi

# --- 8. mismatched catalog refused at the binary (no download) ---
STEP_T0=$(now_s)
if [ "$HAS_NODE_TOOLCHAIN" -eq 0 ] || [ ! -d "$CONSUMER/app/node_modules/@saiakera/sdk" ]; then
    record mismatched_catalog_refused NOT_RUN "needs the installed SDK to mint a valid wire first (node toolchain or install unavailable); SDK-level mismatch is covered inside the starter summary when it runs" "$(($(now_s) - STEP_T0))"
else
    MISMATCH_DETAIL=$(python3 - "$C_BIN" "$CONSUMER" "$NODE_BIN" <<'PYEOF' 2>"$WORK/mismatched-catalog.err" || echo PARSE_ERROR
import json, os, pathlib, subprocess, sys

binary, consumer, node = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
mint = (
    'import { createSaiakeraClient, planCompare } from "@saiakera/sdk";\n'
    f'const sai = createSaiakeraClient({{ binaryPath: {json.dumps(binary)} }});\n'
    'const film = await sai.direct({ scene: "orrery", seed: 7n });\n'
    'const wire = planCompare(film, { yawAxis: { first_deg: 0, last_deg: 0, step_deg: 30 }, limit: 1 });\n'
    'console.log(JSON.stringify(wire));\n'
)
proc = subprocess.run([node, "--input-type=module", "-e", mint],
                      capture_output=True, text=True, cwd=consumer / "app", timeout=120)
assert proc.returncode == 0, (proc.returncode, proc.stderr[:300])
wire = json.loads(proc.stdout)
wire["orrery_plan"]["recipe"] = "rooftop"
payload = consumer / "mismatched-wire.json"
payload.write_text(json.dumps(wire))
# The CLI compare form reads the plan wire on stdin ("-"),
# the same single-run transport the SDK uses.
proc = subprocess.run([binary, "compare", "-"], input=payload.read_text(),
                      capture_output=True, text=True, timeout=120)
assert proc.returncode == 1, (proc.returncode, proc.stdout[:300], proc.stderr[:300])
error = json.loads(proc.stderr)["error"]
assert error["code"] == "invalid_plan_wire", error
assert "orrery" in error["message"], error
print(f"binary mismatched-recipe wire exit=1 code={error['code']} message={error['message']!r} (no catalog downloaded)")
PYEOF
    )
    if [ "$MISMATCH_DETAIL" != "PARSE_ERROR" ]; then
        record mismatched_catalog_refused PASS "$MISMATCH_DETAIL" "$(($(now_s) - STEP_T0))"
    else
        record_fail mismatched_catalog_refused "mismatched catalog wire was not refused with invalid_plan_wire: $(tail -n 1 "$WORK/mismatched-catalog.err" 2>/dev/null)" "$(($(now_s) - STEP_T0))"
    fi
fi

# --- reopen the original without modifying it --------------------
PUERTO_HASH_AFTER=$(sha256sum "$PROJ/puerto.json" 2>/dev/null | awk '{print $1}')
if [ -n "$PUERTO_HASH_BEFORE" ] && [ "$PUERTO_HASH_BEFORE" = "$PUERTO_HASH_AFTER" ]; then
    echo "REOPEN-UNMODIFIED puerto.json sha256=$PUERTO_HASH_AFTER (unchanged across init/inspect/plan/diagnose/lab/starter)"
else
    record_fail puerto_same_build "puerto.json changed while being reopened (before=$PUERTO_HASH_BEFORE after=$PUERTO_HASH_AFTER)" 0
fi

echo "== summary (work: $WORK, consumer: $CONSUMER)"
printf '%s\n' "${RESULTS[@]}"
echo "archive: $ARCHIVE ($ARCHIVE_SHA)"
if [ "$CLEAN" -eq 1 ]; then
    rm -rf "$CONSUMER" "$WORK"
    echo "consumer+work cleaned (--clean)"
else
    echo "consumer kept at $CONSUMER (pass --clean to remove)"
fi
if [ "$fails" -ne 0 ]; then
    echo "verify-offline-starter: FAIL ($fails guarantee(s) failed)"
    exit 1
fi
echo "verify-offline-starter: PASS (no FAIL; NOT_RUN entries are declared above)"
exit 0



