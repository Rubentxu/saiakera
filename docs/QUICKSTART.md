# Saiakera quickstart (prebuilt archive)

This file travels inside the release archive (`docs/QUICKSTART.md`).
It covers installing the prebuilt binary without Rust and without a
source checkout. The full manual is `docs/MANUAL.es.md` in the same
archive; `saiakera help` always wins over both.

Archive layout (exact allowlist):

```text
saiakera-<version>-<target>/            baseline archive
saiakera-<version>-<target>-physics/    optional physics archive (section 5)
  bin/saiakera                     the binary (baseline: --features mcp;
                                   physics: --features mcp,rapier-backend)
  LICENSE-MIT, LICENSE-APACHE
  SHA256SUMS                       hashes of every file above/below
  VERSION.json                     name/version/build_revision/target/profile/
                                   features, measured binary linkage,
                                   GPU-companion, recipe-pack and
                                   physics-profile declarations (section 5)
  docs/MANUAL.es.md, docs/QUICKSTART.md
  share/saiakera/examples/         puerto.json, near.json, two-views.json
  share/saiakera/schema.json       output of `saiakera schema`
  share/saiakera/sbom.json         dependency inventory (see Limits)
  share/saiakera/academy/**        embedded cinematic course (143 files;
                                   re-exportable with `cinematic --academy`)
  share/saiakera/standard/**       standard recipe/catalog documents
                                   (32 files; section 5)
```

Both archives carry the same layout and the same CLI/MCP surface.
Pick ONE profile per install directory (section 5 explains the
difference); the baseline never needs the physics archive.

The musl archive (`...-x86_64-unknown-linux-musl.tar.gz`) carries a
statically linked binary: it needs no matching consumer libc.
`VERSION.json` records the measured linkage (`binary_linkage`) and
the `file` line it was measured from.

## 1. Verify the download

Next to the archive, the publisher ships an external `SHA256SUMS`
holding the archive's own hash (integrity against that manifest,
not a signature):

```sh
sha256sum -c SHA256SUMS        # checks saiakera-<version>-<target>.tar.gz
tar -xzf saiakera-<version>-<target>.tar.gz
cd saiakera-<version>-<target>
sha256sum -c SHA256SUMS        # checks every packaged file
./bin/saiakera version --json  # name, version, build_revision
```

## 2. Install in a user directory (no Rust needed)

Install into a directory you own — never into `/usr` on immutable
systems such as Bazzite, where the OS tree is read-only by design:

```sh
mkdir -p "$HOME/.local/saiakera"
tar -xzf saiakera-<version>-<target>.tar.gz \
    -C "$HOME/.local/saiakera" --strip-components=1
export PATH="$HOME/.local/saiakera/bin:$PATH"
saiakera help
saiakera doctor --json   # binary_version must pass; ffmpeg/ffprobe are optional
```

Keep your projects **outside** the install directory (e.g. in
`~/projects/`). Update, rollback and uninstall below only ever
touch the install directory, so projects survive all three.

## 3. First project and first checks

```sh
saiakera init --template puerto ~/projects/puerto
cd ~/projects/puerto
saiakera inspect puerto.json   # exit 2: the base shot fails F72, by design
saiakera plan puerto.json      # exit 0: a repair patch is proposed
saiakera check puerto.json near.json  # exit 2: 500 cm still fails F72
saiakera diagnose puerto.json near.json  # first failure, frame 72
saiakera lab puerto.json rehearsal.html  # open rehearsal.html in a browser
saiakera demo ~/projects/saiakera-demo   # embedded examples + measured reports
```

`demo` also encodes `guide.mp4` — only when `ffmpeg` is on `PATH`;
otherwise the step is declared `not_run` in its report and no video
is faked. For the video commands install FFmpeg/FFprobe from a
trusted source of your OS; `saiakera doctor --json` reports what it
finds. Everything else (inspect/plan/lab/init/schema/MCP) works
without FFmpeg.

The MCP surface is included in this binary (`--features mcp`):

```sh
saiakera mcp --root share/saiakera/examples --scene puerto.json
# then speak JSON-RPC 2.0 over stdio: initialize, tools/list, tools/call
```

## 4. Update, rollback, uninstall

Update — extract the newer archive over the install directory:

```sh
tar -xzf saiakera-<newer-version>-<target>.tar.gz \
    -C "$HOME/.local/saiakera" --strip-components=1
saiakera version --json
```

Rollback — re-extract the previous archive the same way, then
prove the installed bytes are the old ones:

```sh
cd "$HOME/.local/saiakera" && sha256sum -c SHA256SUMS
```

Rollback is per profile: re-extracting the older archive of the
SAME profile restores that profile's exact bytes. Switching
profiles (for example physics → baseline) is the same operation
with the other profile's archive — there is no mixed install;
every file in the prefix always comes from the last archive you
extracted, and `sha256sum -c SHA256SUMS` proves which one it was.

Uninstall — remove the install directory and your `PATH` line:

```sh
rm -rf "$HOME/.local/saiakera"
```

Your projects (outside the install directory) are untouched by
all three operations.

## 5. Procedural recipe packs and the optional GPU companion

Recipe packs are offline: every recipe and catalog document in
`share/saiakera/standard/` and in the academy's procedural folder
catalog is a local file, digest-locked by the internal
`SHA256SUMS` (`sha256sum -c SHA256SUMS` after extracting). Nothing
is fetched at runtime. The CLI validates packaged recipe documents
when a folder catalog loads them:

```sh
saiakera cinematic --catalog-folder path/to/folder-catalog \
    composition.json compiled.json
```

An invalid recipe document is refused, never silently dropped.
Resolving a recipe to geometry is a library (Rust SDK) surface,
not a CLI command; `VERSION.json`'s `recipe_packs` block states
the same boundary. Standard documents under
`standard/{characters,vehicles,environments,actions}/` are SDK
documents too: they ship as data files (parse- and digest-checked
at packaging time), not as catalog-folder kind documents.

### Optional physics profile archive

Alongside the baseline archive (`...-<target>.tar.gz`, built
`--features mcp`, `profile: "baseline"` in `VERSION.json`) there
is an optional physics archive (`...-<target>-physics.tar.gz`,
built `--features mcp,rapier-backend`,
`profile: "physics"`). It has the same layout, licenses,
academy and standard trees, CLI commands and MCP tools; only
the binary's compiled-in feature set differs, and
`VERSION.json`'s `physics_profile` block says exactly which
profile you downloaded (`included: true/false`,
`required_by_baseline: false`).

Choose the baseline unless you build Rust SDK consumers against
the physics seams: no CLI command steps the Rapier solver at
this revision, so the packaged physics binary behaves — command
for command — like the baseline (its measured size delta over
the baseline binary is recorded as
`rapier_size_delta_vs_mcp_bytes` in `VERSION.json`). Physics
stepping itself is a library surface
(`saiakera::motion::physics`, bake and dynamic transitions):
without the `rapier-backend` feature those seams fail
explicitly with `backend_disabled`, while directed bake,
analytic contact and FK/IK work in every build. The crate's
`parry-backend` cross-check feature is not enabled in either
profile (Rapier already stacks on Parry internally).

Discovery honesty: `saiakera version --json`,
`saiakera capabilities --json` and `saiakera doctor --json`
advertise MCP availability but NO compiled-in physics backend
in either profile — check `VERSION.json` (`profile`,
`features`, `physics_profile`), not capability output, to tell
which archive you installed. Determinism scope (also recorded
in `VERSION.json`): bake replay is bit-identical on the same
platform/build (`same_platform_bit_identical`); across
platforms compare physics trajectories within 1e-3 m and
directed motion within 1e-4 m — cross-platform bit-identity is
never claimed. Install one profile per directory (section 2);
update/rollback/uninstall work exactly as in section 4, per
profile archive.

Rendering on a GPU is optional and separate. This archive never
includes a GPU binary. The Bevy adapter lives in its own package
(`sai024-bevy-spike` under `spike/` in the source repository),
versioned independently of this core archive. Its measured
reference host (SAI-091) is an NVIDIA GeForce RTX 4060 Ti with
driver 620.85.02 over Vulkan on Linux x86_64; no minimum driver
has been measured (`NOT_MEASURED` in `VERSION.json`), and other
platforms are `NOT_RUN`. A missing or unsupported device fails
explicitly (exit 2 with a limitation row); no CPU image is ever
substituted for a GPU result. `VERSION.json`'s `gpu_companion`
block carries these fields in every archive.

## Limits

- `share/saiakera/sbom.json` is a generated inventory of the
  resolved Cargo dependencies (name/version/license) at packaging
  time. It is **not** a signed attestation or SLSA provenance.
- `SHA256SUMS` proves integrity against the shipped manifest; it
  is not a detached signature. No signing key exists yet.
- Platforms: only the target named in `VERSION.json` is included
  in this archive. Do not assume other platforms work; see
  `docs/DISTRIBUTION.md` in the source repository for the
  per-platform state (tested / not tested / not supported).
