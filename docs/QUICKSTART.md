# Saiakera quickstart (prebuilt archive)

This file travels inside the release archive (`docs/QUICKSTART.md`).
It covers installing the prebuilt binary without Rust and without a
source checkout. The full manual is `docs/MANUAL.es.md` in the same
archive; `saiakera help` always wins over both.

Archive layout (exact allowlist):

```text
saiakera-<version>-<target>/
  bin/saiakera                     the binary (built --features mcp)
  LICENSE-MIT, LICENSE-APACHE
  SHA256SUMS                       hashes of every file above/below
  VERSION.json                     name/version/build_revision/target/features
  docs/MANUAL.es.md, docs/QUICKSTART.md
  share/saiakera/examples/         puerto.json, near.json, two-views.json
  share/saiakera/schema.json       output of `saiakera schema`
  share/saiakera/sbom.json         dependency inventory (see Limits)
```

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

Uninstall — remove the install directory and your `PATH` line:

```sh
rm -rf "$HOME/.local/saiakera"
```

Your projects (outside the install directory) are untouched by
all three operations.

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
