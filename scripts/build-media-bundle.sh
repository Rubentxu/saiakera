#!/usr/bin/env bash
# Build, verify and clean-test a licensed OFFLINE media bundle
# (SAI-241, P06): an optional per-platform ComfyUI runtime tree
# plus the SAI-240 creative package, assembled from LOCAL sources
# only. The base Saiakera artifact is unchanged by this script:
# no Cargo manifest, feature or Rust source is touched, and the
# optional saiakera binary is copied in only when the operator
# passes --saiakera-binary explicitly (it is otherwise a
# reference to the separately packaged release archive).
#
# Usage:
#   scripts/build-media-bundle.sh build \
#       --source-workspace DIR [--source-cache DIR] \
#       --out PARENT_DIR [--creative-package DIR] \
#       [--saiakera-binary PATH] [--wheelhouse DIR] \
#       [--runtime-lock FILE] [--force]
#   scripts/build-media-bundle.sh verify --bundle DIR
#   scripts/build-media-bundle.sh clean-test --bundle DIR \
#       [--dest DIR] [--saiakera-binary PATH] [--port N]
#
# build: copies a local ComfyUI workspace (an SAI-232 managed
#   cache resolved via --source-cache, or any local workspace
#   via --source-workspace), its .venv and the resolved
#   uv-managed Python interpreter tree into
#   PARENT_DIR/saiakera-media-bundle-<platform>-comfyui<ver>/.
#   --out is a PARENT directory and must be outside this
#   repository (refused inside). The script NEVER downloads:
#   no network tool is invoked, missing sources fail loudly,
#   and UV_OFFLINE=1 is forced for every child process. There
#   is no implicit network fallback.
#
#   Redistribution policy (SAI-241 AC1/AC2): model-weight files
#   found in the source tree are EXCLUDED and inventoried
#   (path, size, sha256) in EXCLUDED.md and the SBOM; the
#   SAI-240 pinned checkpoint is reference-only (CreativeML
#   OpenRAIL-M, consumer obtains it via the SAI-233 model
#   store under its own acceptance). The only way weights enter
#   a bundle is --include-checkpoint=FILE together with
#   --checkpoint-license=TEXT and the environment
#   SAI241_CHECKPOINT_REDISTRIBUTION_APPROVED=1 recording the
#   operator's explicit redistribution decision. When in
#   doubt, weights stay out.
#
#   Bundle contents: bundle-manifest.json (per-file sha256 +
#   size for every file except itself), SHA256SUMS (same set,
#   independent route), SBOM.json (component, version,
#   declared license, include/exclude decision with reason),
#   NOTICES.md, EXCLUDED.md, UPSTREAM-EVAL.md, README.md,
#   creative-package/ (verbatim SAI-240 package) and runtime/
#   (workspace/, venv/, python/, optional wheelhouse/ and
#   uv.lock). Venv relocation fixups are limited to making the
#   interpreter resolvable from any bundle location:
#   pyvenv.cfg `home` becomes relative (../python/<name>/bin)
#   and venv/bin/python becomes a relative symlink into the
#   bundled interpreter. Console-script shebangs and activate
#   scripts that embed the source venv path are NOT rewritten;
#   they are inventoried as a known limit (the server route
#   launches venv/bin/python directly, SAI-232 style).
#
# verify: recomputes every digest in bundle-manifest.json and
#   SHA256SUMS without any network access, cross-checks both
#   independent listings, rejects extra/missing/manipulated
#   files, and enforces the no-model-weights policy (a weight
#   file is allowed only where the manifest records an
#   explicit --include-checkpoint decision).
#
# clean-test: copies the bundle to a fresh destination,
#   verifies digests there, then runs offline legs under
#   `env -i` with HOME and PATH pointed at the copy (system
#   Python is hidden from PATH resolution as far as PATH
#   control allows; if /usr/bin/python3 still resolves, the
#   leg says so). It runs the SAI-240 recipe validate/preview
#   legs with the bundled (or --saiakera-binary) saiakera
#   binary, probes the bundled interpreter, and attempts a
#   real server + generation leg ONLY when the bundled venv
#   imports torch and a checkpoint is bundled. Every leg
#   prints PASS / NOT_RUN / FAIL with its cause; a mocked or
#   simulated leg is never reported as PASS.
#
# Upstream evaluation (SAI-241 AC2, observed 2026-12-23 with
# the pinned tools; full text ships as UPSTREAM-EVAL.md in
# every bundle): comfy-cli 1.33.0 `comfy install` is an online
# git+uv provisioner (the SAI-232 route, reused as-is);
# `comfy build` packages a serverless/cloud build through a
# remote builder (not a local offline bundle; not reused);
# `comfy standalone` downloads a standalone interpreter plus
# optionally packed wheels (upstream portable-runtime support,
# but online; NOT_RUN here and never invoked by this script);
# no local `comfy bundle/export/wheelhouse` command exists.
# uv 0.13.5 has no `pip download` subcommand (observed
# verbatim), so it cannot create a wheelhouse; it can consume
# one offline and can export locks (SAI-230 already captures
# the native uv.lock). This script therefore copies an
# already-provisioned managed tree (reuse as-is) and copies an
# operator-supplied wheelhouse verbatim when given, instead
# of inventing a resolver path.
set -euo pipefail
cd "$(dirname "$0")/.." || exit 1
REPO_ROOT=$PWD
export UV_OFFLINE=1
export UV_NO_NETWORK=1

usage() {
    awk 'NR == 1 { next } /^set -/ { exit } { print }' "$0"
}

fail() {
    echo "build-media-bundle: $*" >&2
    exit 1
}

# Absolute path of $1 without requiring it to exist (parent
# canonicalized when possible, basename appended).
abs_path() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$REPO_ROOT" "$1" ;;
    esac
}

require_outside_repo() {
    _out=$1
    case "$_out/" in
        "$REPO_ROOT"/*)
            fail "--out/dest must be outside the repository (refused: $_out)"
            ;;
    esac
}

require_tools() {
    for _tool in python3 sha256sum tar find; do
        command -v "$_tool" >/dev/null 2>&1 || fail "missing required tool: $_tool"
    done
}

# ----------------------------------------------------------------
# build
# ----------------------------------------------------------------
cmd_build() {
    local source_workspace="" source_cache="" out_parent=""
    local creative_package="examples/creative-package"
    local saiakera_binary="" wheelhouse="" runtime_lock=""
    local include_checkpoint="" checkpoint_license="" force=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --source-workspace) source_workspace=${2:?--source-workspace needs a value}; shift 2 ;;
            --source-workspace=*) source_workspace=${1#--source-workspace=}; shift ;;
            --source-cache) source_cache=${2:?--source-cache needs a value}; shift 2 ;;
            --source-cache=*) source_cache=${1#--source-cache=}; shift ;;
            --out) out_parent=${2:?--out needs a value}; shift 2 ;;
            --out=*) out_parent=${1#--out=}; shift ;;
            --creative-package) creative_package=${2:?--creative-package needs a value}; shift 2 ;;
            --creative-package=*) creative_package=${1#--creative-package=}; shift ;;
            --saiakera-binary) saiakera_binary=${2:?--saiakera-binary needs a value}; shift 2 ;;
            --saiakera-binary=*) saiakera_binary=${1#--saiakera-binary=}; shift ;;
            --wheelhouse) wheelhouse=${2:?--wheelhouse needs a value}; shift 2 ;;
            --wheelhouse=*) wheelhouse=${1#--wheelhouse=}; shift ;;
            --runtime-lock) runtime_lock=${2:?--runtime-lock needs a value}; shift 2 ;;
            --runtime-lock=*) runtime_lock=${1#--runtime-lock=}; shift ;;
            --include-checkpoint) include_checkpoint=${2:?--include-checkpoint needs a value}; shift 2 ;;
            --include-checkpoint=*) include_checkpoint=${1#--include-checkpoint=}; shift ;;
            --checkpoint-license) checkpoint_license=${2:?--checkpoint-license needs a value}; shift 2 ;;
            --checkpoint-license=*) checkpoint_license=${1#--checkpoint-license=}; shift ;;
            --force) force=1; shift ;;
            -h | --help) usage; exit 0 ;;
            *) fail "unknown build argument: $1 (try --help)" ;;
        esac
    done

    # Source resolution: an explicit workspace wins; a managed
    # SAI-232 cache is resolved through its active selection.
    # Neither is assumed: with neither, the build fails here
    # (no default path is probed, nothing is downloaded).
    if [ -n "$source_cache" ] && [ -z "$source_workspace" ]; then
        local cache_abs
        cache_abs=$(abs_path "$source_cache")
        [ -f "$cache_abs/active.json" ] || fail "source cache $cache_abs has no active.json; refusing to guess an instance (SAI-232 layout: active.json + versions/<instance>/workspace)"
        local instance_id
        instance_id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["instance_id"])' "$cache_abs/active.json") \
            || fail "cannot read instance_id from $cache_abs/active.json"
        case "$instance_id" in
            *[!0-9a-f]* | "")
                fail "active.json instance_id is not a hex digest: $instance_id" ;;
        esac
        source_workspace="$cache_abs/versions/$instance_id/workspace"
        [ -d "$source_workspace" ] || fail "managed workspace not found: $source_workspace"
        echo "source-cache: resolved active instance $instance_id -> $source_workspace"
    fi
    [ -n "$source_workspace" ] || fail "no source: pass --source-workspace DIR or --source-cache DIR (this script never downloads a runtime)"
    local ws_abs
    ws_abs=$(abs_path "$source_workspace")
    [ -f "$ws_abs/main.py" ] || fail "source workspace $ws_abs is not a ComfyUI workspace (no main.py); refusing to bundle it"
    [ -f "$ws_abs/LICENSE" ] || fail "source workspace $ws_abs has no LICENSE file; license cannot be recorded, refusing to bundle (unknown license is not redistributable approval)"

    [ -n "$out_parent" ] || out_parent="${SAI241_BUNDLE_OUT:-$HOME/.cache/saiakera/media-bundles}"
    local out_abs
    out_abs=$(abs_path "$out_parent")
    require_outside_repo "$out_abs"

    local pkg_abs
    pkg_abs=$(abs_path "$creative_package")
    [ -f "$pkg_abs/manifest.json" ] || fail "creative package not found: $pkg_abs/manifest.json"
    [ -f "$pkg_abs/model-lock.json" ] || fail "creative package not found: $pkg_abs/model-lock.json"

    if [ -n "$include_checkpoint" ]; then
        [ "${SAI241_CHECKPOINT_REDISTRIBUTION_APPROVED:-}" = "1" ] || fail "--include-checkpoint requires SAI241_CHECKPOINT_REDISTRIBUTION_APPROVED=1 (explicit operator redistribution decision)"
        [ -n "$checkpoint_license" ] || fail "--include-checkpoint requires --checkpoint-license=TEXT"
        [ -f "$(abs_path "$include_checkpoint")" ] || fail "checkpoint file not found: $include_checkpoint"
    fi
    if [ -n "$saiakera_binary" ]; then
        [ -x "$(abs_path "$saiakera_binary")" ] || fail "saiakera binary not executable: $saiakera_binary"
    fi
    if [ -n "$wheelhouse" ]; then
        [ -d "$(abs_path "$wheelhouse")" ] || fail "wheelhouse directory not found: $wheelhouse"
    fi
    if [ -n "$runtime_lock" ]; then
        [ -f "$(abs_path "$runtime_lock")" ] || fail "runtime lock file not found: $runtime_lock"
    fi
    echo "offline: UV_OFFLINE=$UV_OFFLINE (no downloads; missing local sources are fatal)"

    # Observed source identity (never the SAI-232 pin assumed):
    # version from comfyui_version.py, commit from local git
    # only when .git is present, license headline from LICENSE.
    local comfyui_version comfyui_commit license_head platform_tag
    comfyui_version=$(python3 -c 'import re,sys; t=open(sys.argv[1]).read(); m=re.search(r"__version__\s*=\s*\"([^\"]+)\"", t); print(m.group(1) if m else "unknown")' "$ws_abs/comfyui_version.py" 2>/dev/null || echo unknown)
    comfyui_commit="unknown"
    if [ -d "$ws_abs/.git" ]; then
        comfyui_commit=$(git -C "$ws_abs" rev-parse HEAD 2>/dev/null || echo unknown)
    fi
    license_head=$(head -n 2 "$ws_abs/LICENSE" | tr '\n' ' ' | sed 's/  */ /g; s/^ //; s/ $//')
    platform_tag="$(uname -m)-$(uname -s | tr 'ABCDEFGHIJKLMNOPQRSTUVWXYZ' 'abcdefghijklmnopqrstuvwxyz')"
    local bundle_name="saiakera-media-bundle-$platform_tag-comfyui$comfyui_version"
    local bundle_dir="$out_abs/$bundle_name"
    echo "observed source: ComfyUI $comfyui_version commit=$comfyui_commit license_head=$license_head"
    echo "bundle: $bundle_dir"

    mkdir -p "$out_abs"
    if [ -e "$bundle_dir" ]; then
        [ "$force" = 1 ] || fail "bundle directory already exists (pass --force to rebuild in place): $bundle_dir"
        rm -rf "$bundle_dir"
    fi
    local work_dir
    work_dir=$(mktemp -d "$out_abs/.sai241-work-XXXXXX")
    # shellcheck disable=SC2064
    trap "rm -rf '$work_dir'" EXIT

    # Excluded-content inventory of the SOURCE tree, computed
    # before copying: model weights anywhere in the workspace
    # (excluding .venv internals), plus user files under
    # output/ and input/. Weights get size+sha256 so the
    # exclusion is auditable without shipping the bytes.
    python3 - "$ws_abs" "$work_dir/excluded.json" <<'PYEOF'
import hashlib, json, pathlib, sys

root = pathlib.Path(sys.argv[1])
weight_suffixes = {".safetensors", ".ckpt", ".gguf", ".pt", ".pth", ".onnx"}

def sha256_of(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

weights, output_files, input_files = [], [], []
for path in sorted(root.rglob("*")):
    if not path.is_file() or path.is_symlink():
        continue
    rel = path.relative_to(root)
    if rel.parts and rel.parts[0] in (".venv", ".git"):
        continue
    if "__pycache__" in rel.parts:
        continue
    if path.suffix.lower() in weight_suffixes:
        weights.append({"path": str(rel), "size_bytes": path.stat().st_size,
                        "sha256": sha256_of(path)})
    elif rel.parts and rel.parts[0] == "output":
        output_files.append({"path": str(rel), "size_bytes": path.stat().st_size})
    elif rel.parts and rel.parts[0] == "input":
        input_files.append({"path": str(rel), "size_bytes": path.stat().st_size})
payload = {"weights": weights, "output_files": output_files, "input_files": input_files}
pathlib.Path(sys.argv[2]).write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
print(f"excluded inventory: weights={len(weights)} output_files={len(output_files)} input_files={len(input_files)}")
PYEOF

    # Copy workspace (cp -a preserves symlinks), then prune:
    # .git, .venv (copied separately), __pycache__, every
    # weight file (inventoried above), and user files under
    # output/ and input/ (directories and placeholders stay).
    mkdir -p "$bundle_dir/runtime/workspace"
    cp -a "$ws_abs/." "$bundle_dir/runtime/workspace/"
    rm -rf "$bundle_dir/runtime/workspace/.git"
    # .venv is moved (not copied twice) below in strategy A.
    find "$bundle_dir/runtime/workspace" -type d -name __pycache__ -prune -exec rm -rf {} +
    find "$bundle_dir/runtime/workspace/output" "$bundle_dir/runtime/workspace/input" -type f -delete 2>/dev/null || true
    python3 - "$bundle_dir/runtime/workspace" <<'PYEOF'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
suffixes = {".safetensors", ".ckpt", ".gguf", ".pt", ".pth", ".onnx"}
for p in sorted(root.rglob("*")):
    if p.is_file() and not p.is_symlink() and p.suffix.lower() in suffixes:
        p.unlink()
PYEOF
    mkdir -p "$bundle_dir/runtime/workspace/output" "$bundle_dir/runtime/workspace/input"

    # Optional explicitly-approved checkpoint (see header):
    # the sole path by which weights may enter a bundle.
    local checkpoint_record="none"
    if [ -n "$include_checkpoint" ]; then
        local ckpt_abs ckpt_name
        ckpt_abs=$(abs_path "$include_checkpoint")
        ckpt_name=$(basename "$include_checkpoint")
        mkdir -p "$bundle_dir/runtime/workspace/models/checkpoints"
        cp "$ckpt_abs" "$bundle_dir/runtime/workspace/models/checkpoints/$ckpt_name"
        checkpoint_record="$ckpt_name|$checkpoint_license"
        echo "checkpoint included under explicit operator approval: $ckpt_name ($checkpoint_license)"
    fi

    # Runtime payload. Strategy A (managed tree): copy the
    # source .venv and the resolved interpreter tree, then
    # apply the two relocation fixups recorded in the header.
    # Strategy B (wheelhouse): no venv in the source; copy the
    # operator-supplied wheels verbatim for an offline
    # destination install (README documents the exact
    # --no-index --find-links route; pinned uv 0.13.5 can
    # consume a wheelhouse but cannot create one). With
    # neither, the build fails: refusing to download.
    local venv_strategy="none" interpreter_name="none" interpreter_from="none"
    local venv_python_abs=""
    if [ -d "$ws_abs/.venv" ]; then
        venv_strategy="A-managed-tree"
        mkdir -p "$bundle_dir/runtime"
        if [ -d "$bundle_dir/runtime/workspace/.venv" ]; then
            mv "$bundle_dir/runtime/workspace/.venv" "$bundle_dir/runtime/venv"
        else
            mkdir -p "$bundle_dir/runtime/venv"
            cp -a "$ws_abs/.venv/." "$bundle_dir/runtime/venv/"
        fi
        find "$bundle_dir/runtime/venv" -type d -name __pycache__ -prune -exec rm -rf {} +
        venv_python_abs=$(readlink -f "$bundle_dir/runtime/venv/bin/python" 2>/dev/null || true)
        [ -n "$venv_python_abs" ] && [ -f "$venv_python_abs" ] || fail "venv python does not resolve inside the source: $ws_abs/.venv/bin/python"
        local interp_root interp_bin
        interp_bin=$(dirname "$venv_python_abs")
        interp_root=$(dirname "$interp_bin")
        [ -d "$interp_root/lib" ] || fail "resolved interpreter $venv_python_abs has no lib/ tree at $interp_root; refusing to guess its root"
        interpreter_name=$(basename "$interp_root")
        interpreter_from=$interp_root
        mkdir -p "$bundle_dir/runtime/python/$interpreter_name"
        cp -a "$interp_root/." "$bundle_dir/runtime/python/$interpreter_name/"
        # Count source-absolute shebangs/activations we do not
        # rewrite (known limit, inventoried for honesty).
        python3 - "$bundle_dir/runtime/venv" "$work_dir/venv_absolute_refs.txt" <<'PYEOF'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
hits = []
for p in (sorted((root / "bin").iterdir()) if (root / "bin").is_dir() else []):
    if p.is_symlink() or not p.is_file():
        continue
    try:
        first = p.open("rb").readline().decode("utf-8", "replace")
    except OSError:
        continue
    if first.startswith("#!") and "python" in first:
        hits.append(str(p.relative_to(root)))
for name in ("activate", "activate.csh", "activate.fish"):
    if (root / "bin" / name).exists():
        hits.append(f"bin/{name}")
pathlib.Path(sys.argv[2]).write_text("\n".join(hits) + ("\n" if hits else ""))
print(f"venv absolute-path scripts not rewritten (known limit): {len(hits)}")
PYEOF
        # Relocation fixups (bundle-relative, move-safe):
        # 1. pyvenv.cfg home -> ../python/<name>/bin (relative
        #    home verified against CPython venv semantics:
        #    sys.prefix stays the venv, base prefix resolves
        #    relative to the venv directory).
        # 2. venv/bin/python -> ../../python/<name>/bin/<bin>
        # 3. drop pyvenv.cfg command/executable source paths.
        local target_bin_name
        target_bin_name=$(basename "$venv_python_abs")
        rm -f "$bundle_dir/runtime/venv/bin/python"
        ln -s "../../python/$interpreter_name/bin/$target_bin_name" "$bundle_dir/runtime/venv/bin/python"
        python3 - "$bundle_dir/runtime/venv/pyvenv.cfg" "$interpreter_name" <<'PYEOF'
import pathlib, sys
cfg = pathlib.Path(sys.argv[1])
lines = []
for line in cfg.read_text().splitlines():
    if line.startswith(("command =", "executable =")):
        continue
    if line.startswith("home ="):
        line = f"home = ../python/{sys.argv[2]}/bin"
    lines.append(line)
cfg.write_text("\n".join(lines) + "\n")
print("pyvenv.cfg: home rewritten relative; source command/executable lines dropped")
PYEOF
        echo "strategy A: venv + interpreter $interpreter_name (from $interpreter_from) copied under runtime/"
    elif [ -n "$wheelhouse" ]; then
        venv_strategy="B-wheelhouse"
        mkdir -p "$bundle_dir/runtime/wheelhouse"
        cp -a "$(abs_path "$wheelhouse")/." "$bundle_dir/runtime/wheelhouse/"
        echo "strategy B: operator wheelhouse copied verbatim under runtime/wheelhouse/"
    else
        fail "source workspace has no .venv and no --wheelhouse was given; refusing to download a runtime (offline build)"
    fi

    local lock_record="none"
    if [ -n "$runtime_lock" ]; then
        cp "$(abs_path "$runtime_lock")" "$bundle_dir/runtime/uv.lock"
        lock_record="operator-supplied:$runtime_lock"
        echo "runtime lock copied (operator-supplied provenance): $runtime_lock"
    fi

    # Creative package (SAI-240): verbatim copy, digest-bound
    # by the bundle manifest like every other bundled file.
    mkdir -p "$bundle_dir/creative-package"
    cp -a "$pkg_abs/." "$bundle_dir/creative-package/"

    # Optional base binary copy. The base artifact itself is
    # never modified by this script; this is a copy of an
    # operator-supplied, already-packaged binary.
    local binary_record="not_bundled_reference_to_release_archive"
    if [ -n "$saiakera_binary" ]; then
        mkdir -p "$bundle_dir/bin"
        install -m 0755 "$(abs_path "$saiakera_binary")" "$bundle_dir/bin/saiakera"
        binary_record="bundled_copy_of:$saiakera_binary"
        echo "saiakera binary copied (base artifact unchanged): $saiakera_binary"
    fi

    # SBOM + NOTICES + EXCLUDED, generated from observed local
    # metadata only (dist-info METADATA, package manifest,
    # model lock, LICENSE headlines). Licenses are recorded as
    # declared; nothing is upgraded to a stronger claim.
    local repo_revision
    repo_revision=$(git rev-parse HEAD 2>/dev/null || echo unknown)
    python3 - "$bundle_dir" "$work_dir/excluded.json" "$pkg_abs" \
        "$comfyui_version" "$comfyui_commit" "$license_head" "$platform_tag" \
        "$interpreter_name" "$venv_strategy" "$checkpoint_record" \
        "$binary_record" "$REPO_ROOT" "$saiakera_binary" <<'PYEOF'
import json, pathlib, re, sys

bundle = pathlib.Path(sys.argv[1])
excluded = json.loads(pathlib.Path(sys.argv[2]).read_text())
pkg = pathlib.Path(sys.argv[3])
comfyui_version, comfyui_commit = sys.argv[4], sys.argv[5]
license_head, platform_tag = sys.argv[6], sys.argv[7]
interpreter_name, strategy = sys.argv[8], sys.argv[9]
checkpoint_record, binary_record = sys.argv[10], sys.argv[11]
repo_root = pathlib.Path(sys.argv[12])
binary_arg = sys.argv[13]

components = []

def add(name, version, license_, decision, reason):
    components.append({"component": name, "version": version,
                       "license": license_, "decision": decision,
                       "reason": reason})

# Base binary: copied only when the operator supplied it.
if binary_arg:
    add("saiakera-base-binary", "see bundle-manifest source revision",
        "MIT OR Apache-2.0", "include_optional_copy",
        "operator-supplied copy of the separately packaged base artifact; base dependencies unchanged by the bundle")
else:
    add("saiakera-base-binary", "see bundle-manifest source revision",
        "MIT OR Apache-2.0", "reference_only_not_bundled",
        "base artifact ships via scripts/package-release.sh unchanged; bundle does not modify or replace it")

# Creative package (SAI-240): manifest license inventory verbatim.
pkg_manifest = json.loads((pkg / "manifest.json").read_text())
for entry in pkg_manifest.get("licenses", []):
    decision = ("include_with_notices" if entry.get("redistribution") == "redistributable"
                else "exclude_reference_only")
    add(f"creative-package:{entry.get('component')}",
        str(pkg_manifest.get("package_version", "unknown")),
        entry.get("license", "unknown"), decision,
        "SAI-240 manifest redistribution decision")

# Pinned checkpoint(s) from the model lock: reference-only
# unless the operator used the explicit approval path.
model_lock = json.loads((pkg / "model-lock.json").read_text())
ckpt_parts = checkpoint_record.split("|", 1) if checkpoint_record != "none" else []
included_ckpt_name = ckpt_parts[0] if ckpt_parts else None
included_ckpt_license = ckpt_parts[1] if len(ckpt_parts) > 1 else None
pinned_models = []
for model in model_lock.get("models", []):
    fname = model.get("filename", "unknown")
    pinned_models.append({
        "filename": fname,
        "expected_blake3": model.get("expected_blake3", ""),
        "expected_size_bytes": model.get("expected_size_bytes"),
        "license": model.get("license", "unknown"),
    })
    if included_ckpt_name and fname == included_ckpt_name:
        add(f"model:{fname}", "pinned-by-model-lock", included_ckpt_license,
            "include_explicit_operator_approval",
            "operator redistribution decision recorded via SAI241_CHECKPOINT_REDISTRIBUTION_APPROVED=1")
    else:
        add(f"model:{fname}", "pinned-by-model-lock", model.get("license", "unknown"),
            "exclude_reference_only",
            "SAI-240 decision: consumer obtains bytes via the SAI-233 model store under its own license acceptance")

# Every weight found in the source tree and excluded.
for w in excluded["weights"]:
    add(f"model-source-tree:{w['path']}", "observed-in-source",
        "unknown", "exclude_no_redistribution_decision",
        f"excluded at bundle build; size={w['size_bytes']} sha256={w['sha256']}")

# ComfyUI workspace source.
comfy_license = ("GPL-3.0-only (LICENSE headline observed)"
                 if "GENERAL PUBLIC LICENSE" in license_head else "unknown")
add("ComfyUI workspace source", comfyui_version, comfy_license,
    "include_with_notices" if comfy_license != "unknown" else "include_flagged_unknown_license",
    f"git commit observed: {comfyui_commit}; license headline: {license_head}")

# Bundled Python interpreter (strategy A).
if strategy == "A-managed-tree":
    m = re.search(r"cpython-(\d+\.\d+\.\d+)", interpreter_name)
    interp_version = m.group(1) if m else interpreter_name
    license_files = sorted(bundle.glob("runtime/python/*/lib/python*/LICENSE.txt")) + \
        sorted(bundle.glob("runtime/python/*/LICENSE.txt"))
    interp_license = ("PSF License (LICENSE.txt observed in interpreter tree)"
                      if license_files else "unknown")
    add(f"python interpreter {interpreter_name}", interp_version, interp_license,
        "include_with_notices" if license_files else "include_flagged_unknown_license",
        "uv-managed interpreter tree copied verbatim; licenses stay with the interpreter tree")

# Installed venv packages from dist-info METADATA.
venv_packages = []
site_pkgs = []
venv_root = bundle / "runtime" / "venv"
if venv_root.is_dir():
    for pat in ("lib/python*/site-packages", "lib64/python*/site-packages"):
        site_pkgs.extend(sorted(venv_root.glob(pat)))
seen_sp = set()
unique_site_pkgs = []
for sp in site_pkgs:
    resolved = str(sp.resolve())
    if resolved not in seen_sp:
        seen_sp.add(resolved)
        unique_site_pkgs.append(sp)
for sp in unique_site_pkgs:
    for dist_info in sorted(sp.glob("*.dist-info")):
        meta_file = dist_info / "METADATA"
        if not meta_file.is_file():
            continue
        meta = {}
        classifiers = []
        for line in meta_file.read_text(errors="replace").splitlines():
            if ": " in line:
                key, value = line.split(": ", 1)
                meta.setdefault(key.strip(), value.strip())
            elif line.startswith("Classifier: License ::"):
                classifiers.append(line.split("::")[-1].strip())
        license_ = (meta.get("License-Expression") or meta.get("License")
                    or (classifiers[0] if classifiers else "unknown"))
        if license_.upper() in ("UNKNOWN", ""):
            license_ = "unknown"
        venv_packages.append({"name": meta.get("Name", dist_info.name),
                              "version": meta.get("Version", "unknown"),
                              "license": license_})
venv_packages.sort(key=lambda p: (p["name"].lower(), p["version"]))
for p in venv_packages:
    decision = ("include_flagged_unknown_license" if p["license"] == "unknown"
                else "include_with_notices")
    add(f"venv-package:{p['name']}", p["version"], p["license"], decision,
        "declared in installed dist-info METADATA" if decision == "include_with_notices"
        else "no license declared in METADATA; flagged for operator review, runtime integrity kept")

# Wheelhouse (strategy B): copied verbatim, wheels counted.
wheel_count = 0
wh_root = bundle / "runtime" / "wheelhouse"
if wh_root.is_dir():
    wheel_count = len(list(wh_root.rglob("*.whl")))
    add("wheelhouse (operator-supplied)", f"{wheel_count} wheels", "unknown",
        "include_flagged_unknown_license",
        "wheels copied verbatim; per-wheel licenses not inventoried (pinned uv cannot create/inspect a wheelhouse beyond installing from it)")

# Provisioning tools: pinned references only, never bundled.
reqs = pkg_manifest.get("runtime_requirements", {})
add("comfy-cli", str(reqs.get("comfy_cli_pinned", "unknown")), "unknown",
    "not_bundled_pin_only",
    "provisioning tool of the SAI-232 route; the bundle consumes its installed tree, it does not redistribute the tool")
uv_version = "unknown"
cfg = venv_root / "pyvenv.cfg"
if cfg.is_file():
    m = re.search(r"^uv = (.+)$", cfg.read_text(), re.M)
    if m:
        uv_version = m.group(1).strip()
add("uv", uv_version, "unknown", "not_bundled_pin_only",
    "resolver of the SAI-230/SAI-232 routes; native lock capture stays with `media deps lock`, never invented here")

summary = {
    "components_total": len(components),
    "venv_packages": len(venv_packages),
    "venv_packages_unknown_license": sum(1 for p in venv_packages if p["license"] == "unknown"),
    "torch_present_in_venv": any(p["name"] == "torch" for p in venv_packages),
    "source_tree_weights_excluded": len(excluded["weights"]),
    "pinned_models": pinned_models,
}
sbom = {
    "schema": "saiakera.media-bundle-sbom.v1",
    "generated_from": "observed local metadata at bundle build (dist-info METADATA in the bundled venv, SAI-240 package manifest/model-lock, workspace LICENSE headline, source-tree exclusion inventory)",
    "notice": "Generated inventory with per-component include/exclude redistribution decisions. NOT a signed attestation or SLSA claim; licenses exactly as declared by each component. Unknown licenses are flagged, never upgraded.",
    "platform": platform_tag,
    "comfyui_version_observed": comfyui_version,
    "comfyui_commit_observed": comfyui_commit,
    "strategy": strategy,
    "summary": summary,
    "components": components,
}
(bundle / "SBOM.json").write_text(json.dumps(sbom, indent=2, sort_keys=True) + "\n")

# NOTICES.md from included components.
lines = [
    "# Notices — saiakera media bundle (SAI-241)",
    "",
    "Generated at bundle build from SBOM.json. Licenses are as",
    "declared by each component; this file is an inventory with",
    "redistribution decisions, not legal advice and not a signed",
    "attestation. Source obligations (notably GPLv3 for ComfyUI",
    "and for any GPL-licensed venv package listed below) stay",
    "with their full license texts in the bundled trees.",
    "",
]
for c in components:
    if c["decision"].startswith("include"):
        lines.append(f"- {c['component']} {c['version']} — {c['license']} [{c['decision']}]")
lines += [
    "",
    "Excluded reference-only components (model checkpoints) are",
    "listed in EXCLUDED.md; obtaining their bytes is the",
    "consumer's step under the declared license (SAI-233 store).",
    "Saiakera base code: MIT OR Apache-2.0 (LICENSE-MIT /",
    "LICENSE-APACHE in the repository and release archive).",
    "Provisioning tools (comfy-cli, uv) are pinned references",
    "only and are not redistributed by this bundle.",
    "",
]
(bundle / "NOTICES.md").write_text("\n".join(lines))

# EXCLUDED.md: gated/reference models and pruned content.
ex = [
    "# Excluded from this bundle (SAI-241)",
    "",
    "## Model weights: excluded (no redistribution decision)",
    "",
]
if pinned_models:
    ex.append("Pinned by the bundled creative package (SAI-240 model-lock), reference-only:")
    ex.append("")
    for pm in pinned_models:
        ex.append(f"- `{pm['filename']}` — license `{pm['license']}`, "
                  f"expected size {pm['expected_size_bytes']} bytes, "
                  f"expected blake3 `{pm['expected_blake3']}`. Obtain via the "
                  "SAI-233 model store under your own acceptance; never bundled here.")
    ex.append("")
ex.append("Weight files found in the source tree and excluded at build:")
ex.append("")
if excluded["weights"]:
    for w in excluded["weights"]:
        ex.append(f"- `{w['path']}` — {w['size_bytes']} bytes, sha256 `{w['sha256']}`")
else:
    ex.append("- none found in the source tree (only placeholder files were present)")
ex += [
    "",
    "Gated upstream models: none are bundled. This inventory is",
    "bounded to the source tree plus the package lock; upstream",
    "gated catalogs were not fetched (offline build). Any gated",
    "weights a consumer later obtains stay outside this bundle",
    "until a clear redistribution decision is recorded.",
    "",
    "## Other pruned content",
    "",
    f"- source output/ user files pruned: {len(excluded['output_files'])}",
    f"- source input/ user files pruned: {len(excluded['input_files'])}",
    "- .git directory pruned (commit recorded in bundle-manifest.json instead)",
    "- __pycache__ directories pruned in workspace and venv copies",
    "- comfy-cli and uv: not bundled (pinned tools, see SBOM.json)",
    "- saiakera base binary: bundled only when built with --saiakera-binary",
    "",
]
(bundle / "EXCLUDED.md").write_text("\n".join(ex))
print(f"SBOM: {len(components)} components, venv_packages={len(venv_packages)} "
      f"unknown_license={summary['venv_packages_unknown_license']} "
      f"torch_present={summary['torch_present_in_venv']}")
PYEOF

    # Upstream evaluation (SAI-241 AC2) and bundle README:
    # static text; observed versions live in the manifest/SBOM.
    cat >"$bundle_dir/UPSTREAM-EVAL.md" <<'MDEOF'
# Upstream evaluation — offline bundle support (SAI-241 AC2)

Evaluated 2026-12-23 against the pinned local tools before
any packaging glue was written. Help surfaces only; no
network operation was run for this evaluation.

## comfy-cli 1.33.0 (pinned by SAI-232/SAI-240)

- `comfy install` — online provisioner: clones ComfyUI git
  at `--version`/`--commit`, provisions the workspace venv
  (uv via `--fast-deps`). This is the existing SAI-232
  route. Reused as-is: the bundle copies its installed tree.
- `comfy build` — "Package a local ComfyUI environment into
  a serverless build" (init/update/push/pull/release...).
  It targets a remote builder/service and cloud releases,
  not a local offline directory bundle. Not reused.
- `comfy standalone` — downloads a standalone Python
  interpreter and dependencies for an existing workspace,
  optionally packing requirement wheels (`--pack-wheels`),
  with `--platform`/`--proc` targets. This is genuine
  upstream portable-runtime/wheelhouse-adjacent support,
  but it downloads. NOT_RUN in this session (online);
  this script never invokes it. An operator-produced
  standalone archive or wheelhouse can be copied verbatim
  via `--wheelhouse` instead.
- No local `comfy bundle` / `export` / `wheelhouse`
  command exists in 1.33.0 beyond the above.

## uv 0.13.5 (pinned by SAI-230/SAI-232)

- `uv pip download` — does not exist in the pinned uv
  ("unrecognized subcommand", observed verbatim). Pinned
  uv therefore cannot create a wheelhouse; Saiakera glue
  does not invent one. It can consume an operator-supplied
  wheelhouse offline (`--offline`, `--no-index`,
  `--find-links`), which the bundle README documents.
- `uv export --format requirements.txt|pylock.toml|
  cyclonedx1.5` — lock export exists; SAI-230 already
  captures the native uv.lock through the typed
  `media deps lock` route. This bundle copies a lock only
  when the operator supplies it (`--runtime-lock`) and
  otherwise records the lock as unpinned, exactly like
  the SAI-240 package. uv.lock rows carry no licenses
  (SAI-230 evidence), so the SBOM licenses come from
  installed dist-info METADATA instead.
- uv-managed Python trees are single-version directories
  that copy verbatim; venv relocatability needs only the
  `home` + `bin/python` fixups this script applies and
  then proves by running the bundled interpreter.

## Decision

Reuse as-is: SAI-232 managed workspace layout, SAI-230
native-lock discipline, SAI-240 creative package verbatim,
release-pipeline digest conventions (SHA256SUMS).
New glue (this script only): local-source copying with an
exclusion policy for weights/user files, interpreter/venv
relocation, manifest/SBOM/NOTICES generation from observed
metadata, digest verification, and the clean-destination
test harness. No downloads anywhere in the glue.
MDEOF

    cat >"$bundle_dir/README.md" <<'MDEOF'
# Saiakera offline media bundle (SAI-241)

Optional per-platform media runtime complement to the base
Saiakera release archive. The base artifact and its
dependencies are unchanged; this bundle adds no Rust
dependency and replaces nothing. See SBOM.json for
per-component licenses and include/exclude decisions,
NOTICES.md for the license inventory, EXCLUDED.md for
excluded gated/reference-only model weights, and
UPSTREAM-EVAL.md for the comfy-cli/uv evaluation behind
this layout. bundle-manifest.json carries a sha256 digest
and size for every bundled file except itself;
SHA256SUMS carries the same set by an independent route.

## Verify (offline, no network)

    scripts/build-media-bundle.sh verify --bundle <this-dir>

Recomputes all digests, rejects manipulated, missing or
extra files, and enforces the no-model-weights policy.

## Run offline in a clean destination

Copy this directory anywhere (no network, no prior
Python/ComfyUI needed when bundled with strategy A):

    # strategy A (managed tree): interpreter + venv included
    runtime/venv/bin/python -c "import sys; print(sys.version)"
    cd runtime/workspace
    ../venv/bin/python main.py --listen 127.0.0.1 --port 8188 --disable-auto-launch

    # creative package, offline legs
    bin/saiakera media package validate creative-package
    bin/saiakera media package preview creative-package --catalog=none

Strategy B (wheelhouse) bundles no venv; create one at the
destination from the bundled wheels only, e.g. with uv:

    uv venv --offline runtime/venv
    uv pip install --offline --no-index --find-links runtime/wheelhouse -r runtime/workspace/requirements.txt

then use runtime/venv/bin/python as above. (Pinned uv
0.13.5 consumes wheelhouses but cannot create them.)

## Limits (read before relying on a render)

- Model checkpoints are NOT bundled (see EXCLUDED.md).
  A render needs the pinned checkpoint obtained by digest
  through the SAI-233 model store under its own license.
- Server/generation also needs the bundled venv to contain
  torch for the target platform/GPU; check SBOM.json
  (`torch_present_in_venv`) and bundle-manifest.json.
- Venv console-script shebangs still name the build-time
  venv path (inventoried in the manifest). Launch through
  runtime/venv/bin/python directly, SAI-232 style.
- This directory is a copy, not a signed attestation.
  Digests prove integrity against bundle-manifest.json,
  not provenance beyond the recorded build inputs.
MDEOF

    # Bundle manifest: per-file sha256+size from the bundled
    # bytes themselves (after all fixups). SHA256SUMS is then
    # produced by an independent find|sha256sum route; verify
    # cross-checks the two listings against each other.
    python3 - "$bundle_dir" "$work_dir/excluded.json" "$work_dir/venv_absolute_refs.txt" \
        "$bundle_name" "$platform_tag" "$comfyui_version" "$comfyui_commit" \
        "$venv_strategy" "$interpreter_name" "$interpreter_from" "$checkpoint_record" \
        "$binary_record" "$lock_record" "$repo_revision" "$ws_abs" <<'PYEOF'
import hashlib, json, os, pathlib, sys

bundle = pathlib.Path(sys.argv[1])
excluded = json.loads(pathlib.Path(sys.argv[2]).read_text())
abs_refs_file = pathlib.Path(sys.argv[3])
abs_refs = [l for l in abs_refs_file.read_text().splitlines() if l] \
    if abs_refs_file.is_file() else []
(bundle_name, platform_tag, comfyui_version, comfyui_commit, strategy,
 interpreter_name, interpreter_from, checkpoint_record, binary_record,
 lock_record, repo_revision, ws_abs) = sys.argv[4:16]

def sha256_of(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

skip = {"bundle-manifest.json", "SHA256SUMS"}
files, external_symlinks = [], []
for path in sorted(bundle.rglob("*")):
    rel = str(path.relative_to(bundle))
    if path.is_symlink():
        target = os.readlink(path)
        if os.path.isabs(target):
            external_symlinks.append({"path": rel, "target": target})
        continue
    if path.is_file() and rel not in skip and path.name not in skip:
        files.append({"path": rel, "sha256": sha256_of(path),
                      "size_bytes": path.stat().st_size})
files.sort(key=lambda f: f["path"])
external_symlinks.sort(key=lambda s: s["path"])

sbom = json.loads((bundle / "SBOM.json").read_text())
ckpt_parts = checkpoint_record.split("|", 1) if checkpoint_record != "none" else []
manifest = {
    "schema": "saiakera.media-bundle.v1",
    "task": "SAI-241",
    "bundle_name": bundle_name,
    "platform": platform_tag,
    "created_by": "scripts/build-media-bundle.sh build (offline; no downloads) ",
    "saiakera_build_revision": repo_revision,
    "source": {
        "workspace_path_as_given": ws_abs,
        "comfyui_version_observed": comfyui_version,
        "comfyui_commit_observed": comfyui_commit,
        "venv_strategy": strategy,
        "interpreter_name": interpreter_name,
        "interpreter_resolved_from": interpreter_from,
        "runtime_lock": lock_record,
        "saiakera_binary": binary_record,
        "checkpoint_included": ({"filename": ckpt_parts[0],
                                 "license_declared": ckpt_parts[1] if len(ckpt_parts) > 1 else ""}
                                if ckpt_parts else None),
    },
    "sbom": {"file": "SBOM.json", "summary": sbom["summary"],
             "components_total": sbom["summary"]["components_total"]},
    "excluded": {
        "source_tree_weights": excluded["weights"],
        "source_output_files_pruned": len(excluded["output_files"]),
        "source_input_files_pruned": len(excluded["input_files"]),
        "pinned_models_reference_only": sbom["summary"]["pinned_models"],
    },
    "relocation_fixups": [
        "pyvenv.cfg home rewritten to ../python/<interpreter>/bin (relative, move-safe)",
        "pyvenv.cfg command/executable source-path lines dropped",
        "venv/bin/python symlink rewritten relative to ../../python/<interpreter>/bin/",
        "__pycache__ pruned in workspace and venv copies (interpreter tree verbatim)",
    ] if strategy == "A-managed-tree" else ["none (strategy B: wheelhouse copied verbatim)"],
    "venv_absolute_path_scripts_not_rewritten": abs_refs,
    "external_absolute_symlinks_remaining": external_symlinks[:100],
    "external_absolute_symlinks_total": len(external_symlinks),
    "limits": [
        "model checkpoints excluded by default (see EXCLUDED.md); generation needs a consumer-obtained checkpoint",
        "server/generation needs torch present in the bundled venv for the target platform (see SBOM summary)",
        "venv console-script shebangs/activate scripts still name the build-time venv path; launch via venv/bin/python",
        "digests prove integrity against this manifest, not signed provenance",
        "runtime lock unpinned unless --runtime-lock was supplied at build (never invented)",
    ],
    "files": files,
    "file_count": len(files),
    "total_bytes": sum(f["size_bytes"] for f in files),
}
(bundle / "bundle-manifest.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
print(f"manifest: {len(files)} files, {manifest['total_bytes']} bytes, "
      f"external_symlinks={len(external_symlinks)}")
PYEOF
    (cd "$bundle_dir" && find . -type f ! -name bundle-manifest.json ! -name SHA256SUMS -print0 \
        | LC_ALL=C sort -z | sed -z 's|^\./||' | xargs -0 sha256sum) >"$bundle_dir/SHA256SUMS"
    echo "bundle built (NOT published anywhere): $bundle_dir"
    echo "files: $(wc -l <"$bundle_dir/SHA256SUMS") (SHA256SUMS via independent find|sha256sum route)"
    echo "verify with: scripts/build-media-bundle.sh verify --bundle $bundle_dir"
}

# ----------------------------------------------------------------
# verify (shared by `verify` and `clean-test`): recompute every
# digest offline, cross-check manifest vs SHA256SUMS, reject
# extra/missing/manipulated files, enforce weight policy.
# ----------------------------------------------------------------
run_verify_python() {
    python3 - "$1" <<'PYEOF'
import hashlib, json, os, pathlib, sys

bundle = pathlib.Path(sys.argv[1])
errors = []

def err(msg):
    errors.append(msg)

manifest_path = bundle / "bundle-manifest.json"
if not manifest_path.is_file():
    print(f"VERIFY FAIL bundle-manifest.json missing in {bundle}")
    sys.exit(1)
manifest = json.loads(manifest_path.read_text())
if manifest.get("schema") != "saiakera.media-bundle.v1":
    err(f"unexpected manifest schema: {manifest.get('schema')}")

listed = {f["path"]: (f["sha256"], f["size_bytes"]) for f in manifest.get("files", [])}

sums_path = bundle / "SHA256SUMS"
if not sums_path.is_file():
    err("SHA256SUMS missing")
    sums = {}
else:
    sums = {}
    for line in sums_path.read_text().splitlines():
        if not line.strip():
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            err(f"unparsable SHA256SUMS line: {line[:80]}")
            continue
        raw_path = parts[1].strip().lstrip("*")
        token = parts[0].strip()
        if token.startswith("\\"):
            token = token[1:]
            bs = chr(92)
            out_chars = []
            j = 0
            while j < len(raw_path):
                ch = raw_path[j]
                if ch == bs and j + 1 < len(raw_path) and raw_path[j + 1] in ("n", bs):
                    out_chars.append(chr(10) if raw_path[j + 1] == "n" else bs)
                    j += 2
                else:
                    out_chars.append(ch)
                    j += 1
            raw_path = "".join(out_chars)
        sums[raw_path] = token
if set(sums) != set(listed):
    err(f"manifest/SHA256SUMS path sets differ: only-manifest={sorted(set(listed) - set(sums))[:5]} only-sums={sorted(set(sums) - set(listed))[:5]}")
for path in sorted(set(listed) & set(sums)):
    if listed[path][0] != sums[path]:
        err(f"manifest/SHA256SUMS digest disagreement: {path}")

for required in ("SBOM.json", "NOTICES.md", "EXCLUDED.md", "UPSTREAM-EVAL.md",
                 "README.md", "creative-package/manifest.json",
                 "runtime/workspace/main.py"):
    if not (bundle / required).is_file():
        err(f"required bundle file missing: {required}")

skip_names = {"bundle-manifest.json", "SHA256SUMS"}
weight_suffixes = {".safetensors", ".ckpt", ".gguf", ".pt", ".pth", ".onnx"}
ckpt = (manifest.get("source") or {}).get("checkpoint_included")
allowed_weights = set()
if ckpt:
    allowed_weights.add(f"runtime/workspace/models/checkpoints/{ckpt.get('filename', '')}")

def sha256_of(p):
    h = hashlib.sha256()
    with open(p, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

actual = set()
absolute_symlinks = []
for path in sorted(bundle.rglob("*")):
    rel = str(path.relative_to(bundle))
    if path.is_symlink():
        if os.path.isabs(os.readlink(path)):
            absolute_symlinks.append({"path": rel, "target": os.readlink(path)})
        continue
    if not path.is_file():
        continue
    if path.name in skip_names:
        continue
    actual.add(rel)
    if rel not in listed:
        err(f"extra file not in manifest: {rel}")
        continue
    digest = sha256_of(path)
    if digest != listed[rel][0]:
        err(f"digest mismatch (manipulated?): {rel}")
    if path.stat().st_size != listed[rel][1]:
        err(f"size mismatch: {rel}")
    if path.suffix.lower() in weight_suffixes and rel not in allowed_weights:
        err(f"model-weight file present without redistribution decision: {rel}")

missing = sorted(set(listed) - actual)
for rel in missing[:10]:
    err(f"listed file missing: {rel}")

recorded_total = manifest.get("external_absolute_symlinks_total")
if recorded_total is not None and recorded_total != len(absolute_symlinks):
    err(f"absolute symlink count changed: recorded={recorded_total} actual={len(absolute_symlinks)}")

if errors:
    print(f"VERIFY FAIL {bundle} ({len(errors)} problems)")
    for e in errors[:20]:
        print(f"  - {e}")
    sys.exit(1)
total = sum(v[1] for v in listed.values())
print(f"VERIFY PASS files={len(listed)} bytes={total} "
      f"absolute_symlinks={len(absolute_symlinks)} offline-recompute=sha256")
PYEOF
}

cmd_verify() {
    local bundle_dir=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --bundle) bundle_dir=${2:?--bundle needs a value}; shift 2 ;;
            --bundle=*) bundle_dir=${1#--bundle=}; shift ;;
            -h | --help) usage; exit 0 ;;
            *) fail "unknown verify argument: $1 (try --help)" ;;
        esac
    done
    [ -n "$bundle_dir" ] || fail "verify requires --bundle DIR"
    local bundle_abs
    bundle_abs=$(abs_path "$bundle_dir")
    [ -d "$bundle_abs" ] || fail "bundle directory not found: $bundle_abs"
    run_verify_python "$bundle_abs"
}

# ----------------------------------------------------------------
# clean-test: fresh-destination copy + env -i offline legs.
# Legs report PASS / NOT_RUN / FAIL with cause; a simulated or
# mocked leg is never labelled PASS. Exit 1 iff any leg FAILs.
# ----------------------------------------------------------------
cmd_clean_test() {
    local bundle_dir="" dest="" saiakera_binary="" port=8189
    while [ $# -gt 0 ]; do
        case "$1" in
            --bundle) bundle_dir=${2:?--bundle needs a value}; shift 2 ;;
            --bundle=*) bundle_dir=${1#--bundle=}; shift ;;
            --dest) dest=${2:?--dest needs a value}; shift 2 ;;
            --dest=*) dest=${1#--dest=}; shift ;;
            --saiakera-binary) saiakera_binary=${2:?--saiakera-binary needs a value}; shift 2 ;;
            --saiakera-binary=*) saiakera_binary=${1#--saiakera-binary=}; shift ;;
            --port) port=${2:?--port needs a value}; shift 2 ;;
            --port=*) port=${1#--port=}; shift ;;
            -h | --help) usage; exit 0 ;;
            *) fail "unknown clean-test argument: $1 (try --help)" ;;
        esac
    done
    [ -n "$bundle_dir" ] || fail "clean-test requires --bundle DIR"
    local bundle_abs
    bundle_abs=$(abs_path "$bundle_dir")
    [ -d "$bundle_abs" ] || fail "bundle directory not found: $bundle_abs"

    if [ -z "$dest" ]; then
        dest=$(mktemp -d "$(dirname "$bundle_abs")/.sai241-clean-XXXXXX")
    fi
    local dest_abs copy_dir
    dest_abs=$(abs_path "$dest")
    require_outside_repo "$dest_abs"
    copy_dir="$dest_abs/bundle"
    mkdir -p "$dest_abs/home" "$copy_dir"
    local failures=0
    echo "CLEANTEST dest $dest_abs (bundle copied fresh; log retained under dest)"

    echo "== copy bundle to clean destination"
    cp -a "$bundle_abs/." "$copy_dir/"
    echo "CLEANTEST copy PASS destination=$copy_dir"

    echo "== verify digests in the copy (offline recompute)"
    if run_verify_python "$copy_dir"; then
        echo "CLEANTEST verify PASS digests recomputed in clean copy"
    else
        echo "CLEANTEST verify FAIL digest verification failed in clean copy"
        failures=$((failures + 1))
    fi

    # env -i legs: HOME and PATH point at the copy; no host
    # runtime variables (SAIAKERA_COMFY_CACHE, PYTHONPATH,
    # UV_*, proxies) survive. System python3 remains reachable
    # via /usr/bin as a trailing PATH entry — reported, not
    # hidden: the legs assert the BUNDLED python resolves first
    # and that it executes from inside the copy.
    local clean_path="$copy_dir/runtime/venv/bin:$copy_dir/bin:/usr/bin:/bin"
    local venv_python="$copy_dir/runtime/venv/bin/python"
    local torch_ok=0

    echo "== bundled interpreter legs (env -i, PATH controlled)"
    if [ -x "$venv_python" ]; then
        local resolved_py py_info
        resolved_py=$(env -i HOME="$dest_abs/home" PATH="$clean_path" /bin/bash -c 'command -v python3' 2>/dev/null || true)
        case "$resolved_py" in
            "$copy_dir"/runtime/venv/bin/*)
                echo "CLEANTEST python-resolution PASS python3=$resolved_py (bundled venv first on PATH)" ;;
            *)
                echo "CLEANTEST python-resolution NOT_RUN python3 resolves to '$resolved_py' (system python not hidden by PATH control; bundled-interpreter leg still asserts execution path)" ;;
        esac
        py_info=$(env -i HOME="$dest_abs/home" PATH="$clean_path" "$venv_python" -c 'import sys; print(sys.executable); print(sys.prefix); print(sys.version.split()[0])' 2>&1) || py_info=""
        if [ -n "$py_info" ]; then
            local exe_line prefix_line
            exe_line=$(printf '%s\n' "$py_info" | sed -n '1p')
            prefix_line=$(printf '%s\n' "$py_info" | sed -n '2p')
            case "$exe_line" in
                "$copy_dir"/*)
                    echo "CLEANTEST interpreter PASS executable=$exe_line prefix=$prefix_line (runs from clean copy, no host interpreter)" ;;
                *)
                    echo "CLEANTEST interpreter FAIL executable='$exe_line' is not inside the clean copy (host interpreter leaked)"
                    failures=$((failures + 1)) ;;
            esac
        else
            echo "CLEANTEST interpreter FAIL bundled python did not run in clean copy"
            failures=$((failures + 1))
        fi
        if env -i HOME="$dest_abs/home" PATH="$clean_path" "$venv_python" -c 'import torch' >/dev/null 2>&1; then
            torch_ok=1
            echo "CLEANTEST torch-import PASS bundled venv imports torch"
        else
            echo "CLEANTEST torch-import NOT_RUN bundled venv does not import torch (observed); server/generation legs will be NOT_RUN, never simulated"
        fi
    else
        echo "CLEANTEST interpreter NOT_RUN no bundled venv python (strategy B wheelhouse bundle or incomplete copy); env -i interpreter leg skipped"
    fi

    echo "== creative-package offline recipe legs (validate/preview)"
    local saiakera_bin=""
    if [ -x "$copy_dir/bin/saiakera" ]; then
        saiakera_bin="$copy_dir/bin/saiakera"
    elif [ -n "$saiakera_binary" ] && [ -x "$(abs_path "$saiakera_binary")" ]; then
        saiakera_bin=$(abs_path "$saiakera_binary")
    fi
    if [ -n "$saiakera_bin" ]; then
        if env -i HOME="$dest_abs/home" PATH="$clean_path" "$saiakera_bin" \
            media package validate "$copy_dir/creative-package" \
            >"$dest_abs/validate.log" 2>&1; then
            echo "CLEANTEST recipe-validate PASS saiakera media package validate (offline, in clean copy; log: $dest_abs/validate.log)"
        else
            echo "CLEANTEST recipe-validate FAIL saiakera media package validate failed (log: $dest_abs/validate.log)"
            failures=$((failures + 1))
        fi
        if env -i HOME="$dest_abs/home" PATH="$clean_path" "$saiakera_bin" \
            media package preview "$copy_dir/creative-package" --catalog=none \
            >"$dest_abs/preview.log" 2>&1; then
            echo "CLEANTEST recipe-preview PASS saiakera media package preview --catalog=none executed=false by design (log: $dest_abs/preview.log)"
        else
            echo "CLEANTEST recipe-preview FAIL saiakera media package preview failed (log: $dest_abs/preview.log)"
            failures=$((failures + 1))
        fi
    else
        echo "CLEANTEST recipe-validate NOT_RUN no saiakera binary bundled and none passed via --saiakera-binary"
        echo "CLEANTEST recipe-preview NOT_RUN no saiakera binary bundled and none passed via --saiakera-binary"
    fi

    echo "== real server + generation leg (only when honestly runnable)"
    local ckpt_file=""
    if [ -d "$copy_dir/runtime/workspace/models/checkpoints" ]; then
        ckpt_file=$(find "$copy_dir/runtime/workspace/models/checkpoints" -maxdepth 1 -name '*.safetensors' -type f | head -n 1)
    fi
    if [ "$torch_ok" != 1 ]; then
        echo "CLEANTEST server NOT_RUN torch not importable from bundled venv (see torch-import leg)"
        echo "CLEANTEST generation NOT_RUN torch not importable from bundled venv (see torch-import leg)"
    elif [ -z "$ckpt_file" ]; then
        echo "CLEANTEST server NOT_RUN no checkpoint bundled (excluded by redistribution decision; consumer supplies via SAI-233)"
        echo "CLEANTEST generation NOT_RUN no checkpoint bundled (excluded by redistribution decision; consumer supplies via SAI-233)"
    elif [ -z "$saiakera_bin" ]; then
        echo "CLEANTEST server NOT_RUN torch+checkpoint present but no saiakera binary available for doctor/generation legs"
        echo "CLEANTEST generation NOT_RUN torch+checkpoint present but no saiakera binary available for doctor/generation legs"
    else
        local server_pid_file="$dest_abs/server.pid"
        (cd "$copy_dir/runtime/workspace" && exec env -i HOME="$dest_abs/home" PATH="$clean_path" \
            "$venv_python" main.py --listen 127.0.0.1 --port "$port" --disable-auto-launch) \
            >"$dest_abs/server.log" 2>&1 &
        echo $! >"$server_pid_file"
        local server_pid
        server_pid=$(cat "$server_pid_file")
        local up=0 tries=0
        while [ "$tries" -lt 60 ]; do
            if env -i HOME="$dest_abs/home" PATH="$clean_path" "$venv_python" -c "
import urllib.request
urllib.request.urlopen('http://127.0.0.1:$port/system_stats', timeout=5)
" >/dev/null 2>&1; then
                up=1
                break
            fi
            tries=$((tries + 1))
            sleep 2
        done
        if [ "$up" = 1 ]; then
            echo "CLEANTEST server PASS bundled ComfyUI answered /system_stats on 127.0.0.1:$port"
            if env -i HOME="$dest_abs/home" PATH="$clean_path" "$saiakera_bin" media doctor \
                --endpoint="http://127.0.0.1:$port" --timeout-ms=5000 \
                >"$dest_abs/doctor.log" 2>&1 && grep -q '"available": true' "$dest_abs/doctor.log"; then
                echo "CLEANTEST doctor PASS saiakera media doctor available=true against bundled server (log: $dest_abs/doctor.log)"
            else
                echo "CLEANTEST doctor FAIL saiakera media doctor did not report available=true (log: $dest_abs/doctor.log)"
                failures=$((failures + 1))
            fi
            local ckpt_name
            ckpt_name=$(basename "$ckpt_file")
            if timeout 900 env -i HOME="$dest_abs/home" PATH="$clean_path" "$saiakera_bin" media image \
                "$dest_abs/store" --prompt='a red cube on a table, soft studio light' \
                --negative='blurry, deformed' --model="$ckpt_name" --seed=42 --steps=4 \
                --cfg=7 --width=256 --height=256 --idempotency-key=sai241-clean-test \
                --expires=2027-12-31 --endpoint="http://127.0.0.1:$port" \
                >"$dest_abs/generation.log" 2>&1; then
                echo "CLEANTEST generation PASS real recipe execution against bundled server (log: $dest_abs/generation.log)"
            else
                echo "CLEANTEST generation FAIL real generation failed against bundled server (log: $dest_abs/generation.log)"
                failures=$((failures + 1))
            fi
        else
            echo "CLEANTEST server FAIL bundled ComfyUI did not answer /system_stats within 120s (log: $dest_abs/server.log)"
            echo "CLEANTEST generation NOT_RUN server did not start"
            failures=$((failures + 1))
        fi
        kill "$server_pid" 2>/dev/null || true
        sleep 1
        kill -9 "$server_pid" 2>/dev/null || true
    fi

    if [ "$failures" -gt 0 ]; then
        echo "CLEANTEST RESULT FAIL failures=$failures dest=$dest_abs"
        exit 1
    fi
    echo "CLEANTEST RESULT PASS-WITH-NOT_RUN-LEGS-ABOVE dest=$dest_abs (any NOT_RUN leg is declared, never simulated PASS)"
}

require_tools
subcommand=${1:-}
if [ $# -gt 0 ]; then
    shift
fi
case "$subcommand" in
    build) cmd_build "$@" ;;
    verify) cmd_verify "$@" ;;
    clean-test) cmd_clean_test "$@" ;;
    -h | --help | "") usage; exit 0 ;;
    *) echo "unknown subcommand: $subcommand (want build|verify|clean-test)" >&2; exit 2 ;;
esac







