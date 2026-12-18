#!/usr/bin/env bash
# Publish the CERTIFIED Saiakera candidate to GitHub Releases (SAI-055).
#
# Usage:
#   SAIAKERA_PUBLISH=dry-run ./scripts/publish-release.sh [--dry-run]
#   SAIAKERA_PUBLISH=1       ./scripts/publish-release.sh
#
# Normally this script is invoked only by pipelines/release.pipeline.kts,
# inside an interactive `input` gate and a withCredentials binding that
# supplies GH_TOKEN through the environment. It reads the token from
# the environment only: never from argv, never printed, never logged.
#
# Modes (from SAIAKERA_PUBLISH; a --dry-run flag forces dry-run and can
# only ever downgrade):
#   dry-run  verify the candidate bytes and external sums, regenerate
#            the bytes manifest, print the exact gh command, exit 0.
#            Makes no gh invocation at all: nothing remote is created,
#            updated or even queried.
#   1        publish for real. Requires GH_TOKEN in the environment
#            and the gh CLI. Idempotent adoption: if the release for
#            the candidate tag already exists, its assets are
#            reconciled against the manifest digests — matching assets
#            are adopted untouched, missing assets are uploaded, and
#            a digest mismatch refuses (published bytes under a
#            version tag are immutable here; never --clobber).
#            Success is claimed only after a post-create read-back
#            matches both asset digests (PUBLISHED, distinct from the
#            pipeline's CERTIFIED). A receipt is written to
#            dist/release/publish-receipt.txt; real-mode invocations
#            are appended to dist/release/publish-attempts.log before
#            any gh call so that "was publish attempted?" is auditable.
#   unset or any other value: refuse, exit 2. Publishing must be an
#            explicit opt-in, never a default.
#
# The candidate is re-verified from its bytes on every invocation
# (exactly one archive, external SHA256SUMS match, regenerated
# bytes manifest, VERSION.json identity). If anything disagrees the
# script exits nonzero before any gh call.
set -euo pipefail
cd "$(dirname "$0")/.." || exit 1

MODE=${SAIAKERA_PUBLISH:-}
for arg in "$@"; do
    case "$arg" in
        --dry-run) MODE=dry-run ;;
        *) echo "unknown argument: $arg (only --dry-run is accepted)" >&2; exit 2 ;;
    esac
done

case "$MODE" in
    dry-run | 1) ;;
    "")
        echo "refusing to publish: SAIAKERA_PUBLISH is not set (explicit opt-in required)" >&2
        exit 2
        ;;
    *)
        echo "refusing to publish: SAIAKERA_PUBLISH has unsupported value '$MODE' (use dry-run or 1)" >&2
        exit 2
        ;;
esac

DIST_DIR=${SAIAKERA_RELEASE_DIR:-dist/release}
[ -d "$DIST_DIR" ] || { echo "release directory not found: $DIST_DIR (run the pipeline package stage first)" >&2; exit 1; }

# --- verify the candidate bytes (shared by both modes) ----------------------
ARCHIVE_COUNT=$(find "$DIST_DIR" -maxdepth 1 -name 'saiakera-*.tar.gz' | wc -l)
[ "$ARCHIVE_COUNT" -eq 1 ] || { echo "expected exactly one saiakera-*.tar.gz in $DIST_DIR, found $ARCHIVE_COUNT" >&2; exit 1; }
ARCHIVE=$(find "$DIST_DIR" -maxdepth 1 -name 'saiakera-*.tar.gz')
SUMS="$DIST_DIR/SHA256SUMS"
[ -f "$SUMS" ] || { echo "missing external SHA256SUMS in $DIST_DIR" >&2; exit 1; }
(cd "$DIST_DIR" && sha256sum -c SHA256SUMS >/dev/null) || {
    echo "external SHA256SUMS does not match the candidate bytes; refusing" >&2; exit 1;
}
python3 scripts/release-bytes-manifest.py --dir "$DIST_DIR" >/dev/null || {
    echo "bytes manifest regeneration failed; refusing" >&2; exit 1;
}
MANIFEST="$DIST_DIR/bytes-manifest.json"
manifest_field() { # dotted key path -> value
    python3 - "$MANIFEST" "$1" <<'PYEOF'
import json, sys
data = json.load(open(sys.argv[1]))
value = data
for part in sys.argv[2].split("."):
    value = value[part]
print(value)
PYEOF
}
VERSION=$(manifest_field version.version)
TARGET=$(manifest_field version.target)
BUILD_REVISION=$(manifest_field version.build_revision)
ARCHIVE_NAME=$(manifest_field archive.name)
ARCHIVE_SHA=$(manifest_field archive.sha256)
SUMS_SHA=$(manifest_field external_sha256sums.sha256)
EXPECTED_NAME="saiakera-$VERSION-$TARGET.tar.gz"
[ "$ARCHIVE_NAME" = "$EXPECTED_NAME" ] || {
    echo "archive name $ARCHIVE_NAME disagrees with VERSION.json ($EXPECTED_NAME); refusing" >&2; exit 1;
}
TAG="v$VERSION"
REPO=$(python3 - <<'PYEOF'
import sys, tomllib
try:
    url = tomllib.load(open("Cargo.toml", "rb"))["package"]["repository"]
except Exception as exc:
    print(f"cannot read repository from Cargo.toml: {exc}", file=sys.stderr)
    sys.exit(1)
url = url.removeprefix("https://github.com/").removesuffix("/").removesuffix(".git")
if "/" not in url:
    print(f"unexpected repository value: {url}", file=sys.stderr)
    sys.exit(1)
print(url)
PYEOF
) || exit 1

echo "candidate: $ARCHIVE_NAME version=$VERSION target=$TARGET build_revision=$BUILD_REVISION"
echo "candidate_sha256: $ARCHIVE_SHA"
echo "external_sums_sha256: $SUMS_SHA"
echo "release: $REPO tag=$TAG"

if [ "$MODE" = dry-run ]; then
    printf 'DRY-RUN: no GitHub Release will be created or updated; no gh command was run.\n'
    printf 'DRY-RUN command: gh release create %q %q %q --repo %q --title %q --notes-file %s\n' \
        "$TAG" "$ARCHIVE" "$SUMS" "$REPO" "Saiakera $VERSION" "$DIST_DIR/release-notes.md"
    exit 0
fi

# --- real mode ---------------------------------------------------------------
[ -n "${GH_TOKEN:-}" ] || { echo "GH_TOKEN is not set in the environment (credential binding missing); refusing" >&2; exit 1; }
command -v gh >/dev/null 2>&1 || { echo "gh CLI not on PATH; refusing" >&2; exit 1; }
printf '%s mode=real tag=%s archive=%s sha256=%s\n' "$(date -u +%FT%TZ)" "$TAG" "$ARCHIVE_NAME" "$ARCHIVE_SHA" >>"$DIST_DIR/publish-attempts.log"

NOTES="$DIST_DIR/release-notes.md"
python3 - "$MANIFEST" "$NOTES" <<'PYEOF'
import json, sys
m = json.load(open(sys.argv[1]))
v = m["version"]
a = m["archive"]
lines = [
    f"Saiakera {v['version']} ({v['target']})",
    "",
    f"Candidate built from revision `{v['build_revision']}` with features {', '.join(v['features'])}.",
    "",
    f"- `{a['name']}` — {a['bytes']} bytes, sha256 `{a['sha256']}`",
    "- `SHA256SUMS` — external sums for the archive above (the archive's own sha256).",
    "",
    "Integrity is proven against the shipped SHA256SUMS manifest; it is not a signature.",
    "FFmpeg/ffprobe are external runtime dependencies (see `saiakera doctor`).",
]
open(sys.argv[2], "w").write("\n".join(lines) + "\n")
PYEOF

remote_digests() { # fills associative array REMOTE[name]=sha256hex
    declare -gA REMOTE=()
    local name digest
    while IFS=$'\t' read -r name digest; do
        [ -n "$name" ] || continue
        REMOTE["$name"]=$(printf '%s' "$digest" | sed 's/^sha256://' | tr '[:upper:]' '[:lower:]')
    done < <(gh release view "$TAG" --repo "$REPO" --json assets --jq '.assets[] | [.name, .digest] | @tsv')
}

# Existence probe: the branch is explicit; a later create/upload/read-back
# failure still exits nonzero under set -e. The probe's stderr is muted
# only because "release not found" is the expected negative on first publish.
if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
    echo "release $TAG already exists in $REPO; reconciling assets against the manifest"
    remote_digests
    for pair in "$ARCHIVE_NAME:$ARCHIVE_SHA" "SHA256SUMS:$SUMS_SHA"; do
        asset=${pair%%:*}
        expected=${pair#*:}
        if [ "${REMOTE[$asset]:-}" = "$expected" ]; then
            echo "adopted (already published, untouched): $asset sha256=$expected"
        elif [ -n "${REMOTE[$asset]:-}" ]; then
            echo "refusing: remote asset $asset digest ${REMOTE[$asset]} != candidate $expected (immutable tag; never clobber)" >&2
            exit 1
        else
            echo "uploading missing asset: $asset"
            gh release upload "$TAG" "$DIST_DIR/$asset" --repo "$REPO"
        fi
    done
else
    echo "creating release $TAG in $REPO"
    gh release create "$TAG" "$ARCHIVE" "$SUMS" --repo "$REPO" \
        --title "Saiakera $VERSION" --notes-file "$NOTES"
fi

# Read-back reconciliation: PUBLISHED is claimed only here.
remote_digests
for pair in "$ARCHIVE_NAME:$ARCHIVE_SHA" "SHA256SUMS:$SUMS_SHA"; do
    asset=${pair%%:*}
    expected=${pair#*:}
    [ "${REMOTE[$asset]:-}" = "$expected" ] || {
        echo "read-back mismatch for $asset: remote '${REMOTE[$asset]:-missing}' != candidate $expected" >&2; exit 1;
    }
done
{
    printf 'result=PUBLISHED\n'
    printf 'repo=%s\ntag=%s\n' "$REPO" "$TAG"
    printf 'build_revision=%s\n' "$BUILD_REVISION"
    printf '%s sha256=%s\n' "$ARCHIVE_NAME" "$ARCHIVE_SHA"
    printf 'SHA256SUMS sha256=%s\n' "$SUMS_SHA"
    printf 'verified_at=%s\n' "$(date -u +%FT%TZ)"
} >"$DIST_DIR/publish-receipt.txt"
echo "PUBLISHED: $REPO $TAG ($ARCHIVE_NAME sha256=$ARCHIVE_SHA; SHA256SUMS sha256=$SUMS_SHA)"
echo "receipt: $DIST_DIR/publish-receipt.txt"
