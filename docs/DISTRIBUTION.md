# Distribution: release candidate machinery (SAI-054; cinematic requalification SAI-068; portable recertification SAI-084; final recertification SAI-095)

Use distribution-first-release and PipelineK local CI. Do not introduce a parallel GitHub Actions workflow.

Status: packaging machinery is implemented and a release
candidate was built and verified locally. **Nothing is published.**
Publishing a GitHub Release requires explicit user authorization
and has NOT_RUN in this increment (exact steps at the end). Since
SAI-055 the local PipelineK pipeline in
`pipelines/release.pipeline.kts` (contract in
[RELEASE-PIPELINE.md](RELEASE-PIPELINE.md)) is the only release
automation — gates, packaging, bytes manifest, candidate
verification and the gated publish — with no GitHub Actions
workflow anywhere in this repository. SAI-068 requalifies that
machinery for the cinematic surface added since SAI-054 (academy,
typed catalogs and folder catalogs, standard procedural/motion
catalog documents, proposals, Director View lab reports and the
cinematic MCP tools) from a clean consumer without Rust: the same
pipeline and scripts, extended guarantees, no second pipeline.
SAI-054 stays Done; its candidate record below is historical.
SAI-084 recertifies the portable distribution on current main
(static musl CPU core verified in a clean consumer, procedural
recipe packs offline and digest-locked, optional GPU companion
with explicit measured requirements and independent versioning,
local PipelineK gates with a real rollback archive). Nothing is
published by SAI-084 either; candidate artifacts stay local.
SAI-095 is the final recertification on the articulated-motion
evolutive: the locked CPU musl baseline is recertified and an
OPTIONAL physics profile archive (`--features mcp,rapier-backend`,
declared in `VERSION.json`, never required by the baseline) is
packaged and verified distinctly beside it, with honest
capability discovery, measured size/runtime/memory and recorded
determinism scope. `publish = false` stays intact, no GitHub
Release and no crates.io publication happens, and
`scripts/publish-release.sh` is never executed against remotes
in SAI-095 (the PipelineK publish stage is skipped).

## License

MIT OR Apache-2.0 (owner decision, SAI-051). Canonical texts are in `LICENSE-MIT` and `LICENSE-APACHE` at the repository root, and `Cargo.toml` declares `license = "MIT OR Apache-2.0"`. No `NOTICE` file: Apache-2.0 §4(d) requires reproducing a NOTICE only when redistributing a work that includes one from its licensor; this is original work with none to reproduce. Add a `NOTICE` if NOTICE-bearing third-party components are ever bundled. Dependencies keep their own licenses; the SBOM records them per release.

## Portfolio

- CLI: GitHub Releases archives for Linux x86_64 first; Linux arm64, macOS and Windows only after native smoke tests. Build locked with MCP feature. Include binary, license/NOTICE, quickstart, schema and small self-contained examples. No private backlog, secrets or internal evidence.
- Rust SDK: pinned Git dependency initially; crates.io after API and package metadata are ready and publish=false deliberately changed (license settled by SAI-051; the publish flip is SAI-057). Test external consumer.
- Skill: independently installable saiakera-authoring in agent-skills; no bundled binary.
- OCI, Homebrew, WinGet and Nix later when demand justifies maintenance.

## Rust SDK channel decision (SAI-057)

Status: recorded 2026-12-18. `publish = false` stays in
`Cargo.toml`; a real crates.io publish is NOT_RUN and needs
explicit owner confirmation (criteria below). Nothing in this
section authorizes publishing.

- Initial channel: pinned Git dependency. There are no release
  tags yet, so pin the full commit SHA, never a floating branch:

  ```toml
  saiakera = { git = "https://github.com/Rubentxu/saiakera", rev = "<full-commit-sha>" }
  ```

- Criteria to open `publish = true` on crates.io (all must hold):
  1. License: MIT OR Apache-2.0 settled by SAI-051 (texts at the
     repository root; `license` field matches). Done.
  2. API stability: the `src/lib.rs` surface (including the
     SAI-023 bridge: film/plan/check pure-core calls) stays stable
     for the declared 0.1.0; the breaking renames of SAI-045 stay
     bounded to 0.1.0 and any further breaking rename requires a
     version bump. An independent external consumer compiles
     against the packaged artifact and exercises the bridge
     without the checkout (evidence below).
  3. Metadata and package: description, license, repository,
     documentation (`https://docs.rs/saiakera`), keywords and
     categories valid; `cargo publish --dry-run` clean (run on a
     scratch copy with the flag flipped, since the real flag
     stays `false`); packaged file list lean — see below.
  4. Documentation: `cargo doc` builds the API docs that docs.rs
     will render.
  5. Explicit owner confirmation to flip `publish` and publish.
     Without it, the flip stays NOT_RUN.

Package file list (`exclude` in `Cargo.toml`): internal Puerto
evidence (`evidence/*`, ~1.3 MiB with the guide video) and the
SAI-020 working notes (`conversacion-sai020.md`,
`receta-agente.md`, `repetir-sai020.sh`) are excluded: no source
file includes them at compile time. Files embedded with
`include_str!` must ship or the packaged library and binary do
not build, so they stay: `docs/examples/action-cinema/**` and
`docs/MANUAL.es.md` (`src/academy.rs`), `examples/puerto.json`,
`examples/near.json`, `examples/two-views.json`
(`src/project.rs`), and `tests/fixtures/*.json` (`src/budget.rs`,
`src/request.rs`). `spike/` is a nested package; cargo omits it
from the package automatically (verified in the file list).

Evidence: `evidence/sai057-crates-readiness.md` (exact revision,
commands, exit codes, PASS/FAIL/NOT_RUN per gate).

## Packaging machinery (implemented)

`scripts/package-release.sh [--target TRIPLE] [--out DIR]
[--profile baseline|physics]`
builds the locked release binary twice (default features and
`--features mcp`), measures both, and packages the MCP build.
Since SAI-095, `--profile physics` additionally builds
`--features mcp,rapier-backend` and packages that binary as
the optional `-physics` archive (exact feature set and
reachability honesty in the SAI-095 section below).
It never uploads anything. `scripts/verify-clean-consumer.sh`
proves a candidate from its extracted bytes (below).

Declared design choices, measured for SAI-068 on
x86_64-unknown-linux-gnu (rustc 1.99.0) at base revision
`8149958c6dee22b36c89a4efd10c3c730c53c9f6` (the SAI-054-era
measurements were default 6,771,272 / mcp 7,152,792):

| Build | Bytes |
|---|---|
| default (no `mcp`) | 8,805,448 |
| `--features mcp` (shipped) | 9,026,824 (+221,376, +2.5%) |

- Feature choice: ship `--features mcp` per the portfolio above.
  The feature is empty (no new crate over `serde_json`), so the
  SBOM is identical with and without it.
- Strip: a stripped copy measured 9,026,560 bytes — only 264
  bytes saved, because this toolchain already emits a stripped
  release binary (`file`: "stripped", no `.symtab`). The binary
  is therefore packaged exactly as `cargo` produced it
  (`stripped_by_packaging: false` in `VERSION.json`).
- No `Cargo.toml` profile tuning is applied (none measured).
- The tar is deterministic (sorted names, owner/group 0, mtime =
  HEAD commit time, `gzip -n`); `build.rs` is touched (mtime
  only) so the embedded build revision always matches the
  packaged HEAD instead of a stale cargo cache entry.
- Linkage is measured from the candidate bytes at packaging
  time (`file`, recorded as `binary_linkage`/`binary_file` in
  `VERSION.json`) and re-measured by the verifier from the
  extracted archive. The SAI-068 gnu candidate was dynamically
  linked (system glibc/libc). The SAI-084 portable candidate is
  the static musl build (`x86_64-unknown-linux-musl`,
  static-pie, stripped): it needs no consumer libc at all.
  A musl target measured dynamic fails verification.

Archive allowlist (exact; `saiakera-<version>-<target>.tar.gz`):

```text
LICENSE-APACHE, LICENSE-MIT
SHA256SUMS                     hashes of the other 186 packaged files
VERSION.json                   schema saiakera.release.v1:
                               name/version/build_revision/target/profile/
                               features (+ measured sizes, binary path,
                               measured binary_linkage/binary_file,
                               gpu_companion, recipe_packs and
                               physics_profile declarations, and the
                               exact sorted cinematic_academy_files /
                               standard_files lists below)
bin/saiakera                   built --locked (baseline: --features mcp;
                               physics profile: --features
                               mcp,rapier-backend; only binary)
docs/MANUAL.es.md, docs/QUICKSTART.md
share/saiakera/examples/       puerto.json, near.json, two-views.json
share/saiakera/sbom.json       generated dependency inventory for the
                               shipped feature set (37 packages baseline,
                               85 physics)
share/saiakera/schema.json     output of the candidate's `saiakera schema`
share/saiakera/academy/**      143 files: the candidate binary's own
                               `cinematic --academy` export (the export
                               completion marker is not packaged)
share/saiakera/standard/**     32 files: standard catalog documents
                               (procedural recipes, motion clips,
                               characters, materials, lighting)
```

The same allowlist serves both SAI-095 profiles; the physics
archive is `saiakera-<version>-<target>-physics.tar.gz` with a
`-physics` root directory and the same 187 files inside. The
external `SHA256SUMS` next to the archives lists whichever of
the two profile archives for this version/target are present.

Allowlist delta vs SAI-054: the 12 base files are unchanged; the
archive adds the academy tree (41 files at SAI-068; 111 files
since SAI-083 added the procedural requalification and harbor
trees; 143 since SAI-094 added the 32-file articulated-motion
module) and the 32-file standard tree (187 files total at
SAI-095).
`VERSION.json` declares both lists exactly (sorted, relative,
duplicate-free); the verifier rebuilds the expected layout from
that declaration and fails on any extra or missing extracted
file. The academy copy is generated by the candidate binary at
packaging time, never hand-copied, and the verifier re-exports
it from the extracted binary and compares byte for byte (count
pinned at 111 for SAI-084, 143 for SAI-095). Standard documents must all parse
as JSON at packaging time and are re-parsed by the verifier.
Recipe *resolution to geometry* and motion rig/clip/IK/contact
evaluation are library SDK surfaces (`saiakera::procedural`,
`saiakera::motion`) with no CLI command at this revision
(SAI-083 declares the same boundary); the binary-side evidence
is that packaged recipe documents load and validate through
`cinematic --catalog-folder` (an invalid recipe is refused),
the packaged procedural folder catalog compiles the humanoid
variant and reproduces the packaged harbor compile exactly, and
compiled cinematic documents measure through
inspect/plan/lab/modules. Standard kind/clip documents are
library documents, not catalog-folder kind documents — probed
at SAI-084, the folder parser refuses their `version` field —
so they are covered by parse + digest-lock in the clean
consumer and by library tests on the build machine (`g2` in the
release pipeline; academy gate in the certification pipeline),
never by a false loadability claim.

An external `SHA256SUMS` next to the archive (in `--out`, for
upload alongside it) holds the archive's own hash. `schema.json`
and `VERSION.json`'s revision are generated from/checked against
the candidate binary itself, never hand-written.

Integrity honesty: `SHA256SUMS` proves integrity against the
shipped manifest; it is **not** a signature, and no signing
infrastructure exists yet. `sbom.json` is a generated inventory
(name/version/license/source/checksum per resolved package from
`cargo metadata --locked`) labelled NOT a signed attestation or
SLSA provenance claim. Do not upgrade either claim in words.

## GPU companion: optional, declared, never bundled (SAI-084)

GPU rendering is an optional capability of a separate adapter,
not part of this archive. No GPU binary is bundled (the exact
allowlist above has exactly one binary, `bin/saiakera`), and no
new GPU artifact is invented by the packaging machinery.

- What it is: the Bevy adapter `sai024-bevy-spike` under
  `spike/` (standalone package with its own lockfile; Bevy
  `=0.19.0` pinned in `spike/Cargo.toml`). It consumes the
  product core as a path dependency and steps nothing itself:
  both renderers consume identical resolved transforms
  (SAI-091).
- Versioning: independent of the core archive. The spike
  version (0.1.0), its Bevy pin and its lockfile move on their
  own schedule; releasing `saiakera-<version>-<target>.tar.gz`
  neither releases nor is blocked by the spike. Compatibility
  is by the resolved-transform contract (SAI-069/070/085/089
  descriptors as data), not by a shared release number.
- Measured requirements (SAI-091, this host): NVIDIA GeForce
  RTX 4060 Ti, driver 620.85.02, Vulkan via wgpu, DiscreteGpu,
  Linux x86_64. Declared minimum driver: `NOT_MEASURED` — no
  driver boundary has been probed, so no minimum may be quoted.
  Other GPUs, drivers and platforms: `NOT_RUN`.
- Render evidence (SAI-105): `lane gpu-render-parity` executes
  both spike modes on the probing host and records exact CPU/GPU
  agreement (ID parity, skin, actor masks) with device, driver
  and revision. Execution changes nothing declared here: the
  companion is still not bundled, and the `gpu-media` alias
  never claims its render evidence.
- Failure mode: a missing or unsupported device exits 2 with
  an explicit limitation row (`device_absent`); no CPU image
  is ever substituted for a GPU verdict, and a CPU-proxy mode
  (`resolved-cpu`) is a separately named evidence path.
- Carried in every archive: `VERSION.json`'s `gpu_companion`
  block repeats the fields above; the clean-consumer guarantee
  `gpu_companion_declaration` fails if `bundled` flips true,
  if any measured field goes empty, or if `minimum_driver` /
  `other_platforms` are silently upgraded from their declared
  `NOT_MEASURED` / `NOT_RUN` values.

## Recipe packs: offline and digest-locked (SAI-084)

Recipe packs ship as plain local files inside the candidate:
the standard trees under `share/saiakera/standard/**` and the
academy procedural tree (`procedural/catalog-folder/**` with
its recipes, characters, environments, props, vehicles and
cameras) inside `share/saiakera/academy/**`.

- Offline only: nothing is fetched at runtime; unpacking the
  tarball is the whole install. There is no registry client,
  no cache to poison and no network failure mode.
- Digest-locked: the internal `SHA256SUMS` covers every
  packaged file, recipes and catalog documents included, and
  the clean consumer verifies all of them
  (`internal_sha256sums`) plus parseability of every standard
  JSON document. Library-side, recipe fingerprints (SAI-071
  semantics: a recipe's fingerprint covers its resolved form
  and its direct dependencies; unrelated recipes keep theirs)
  are the identity mechanism when recipes are resolved through
  the SDK; the archive-level lock here is the SHA-256 manifest.
- Licenses travel with the bytes: `LICENSE-MIT` (MIT) and
  `LICENSE-APACHE` (Apache-2.0) are in the exact allowlist and
  digest-locked like everything else; dependency licenses are
  in `sbom.json` per package.
- Validation surface: packaged recipes load through
  `cinematic --catalog-folder` (see Packaging machinery above);
  an unparseable or semantically invalid recipe is refused.
- No OCI/container machinery (deliberate): the portable unit
  is already one static binary plus data files in a
  deterministic tar.gz with a digest manifest. A container
  image would add a registry, a base-image supply chain and
  update semantics this single-binary CLI does not need.
  Revisit only if a multi-component deployment ever does.

## Feature gate lanes (SAI-099; GPU guarantees SAI-105)

The proportional gates are feature-aware since SAI-099:
`scripts/gates.sh lane default|parry|rapier|media|gpu-capability|gpu-render-parity|gpu-media`
credit the optional feature variants explicitly instead of relying
on the default-feature `g2` suite alone, and `g0` now includes the
pure motion/procedural/geometry subset (237 passed warm at
`6a57900`) with a zero-selection guard — a filter matching 0 tests
fails the gate. Each lane declares its capability needs (locked
`parry-backend`/`rapier-backend` deps offline; `ffmpeg`/`ffprobe`
for `media`; a hardware Vulkan device for `gpu-capability`; that
device plus `cargo` and the spike's locked deps offline for
`gpu-render-parity`) and reports `NOT_RUN` (exit 3), never `PASS`,
when the capability is missing. The physics evidence quoted below
is reproducible on a builder with `./scripts/gates.sh lane rapier`
(42 passed at `6a57900`).

Since SAI-105 GPU certification is three separate guarantees,
each with its own `GUARANTEE-RESULT` verdict and `guarantee=`
field: `media` (encode + AV artifacts, the `g3` body),
`gpu-capability` (device/driver probe, executes nothing) and
`gpu-render-parity` (really executes the Bevy companion's
`resolved` + `resolved-cpu` runs and requires exact CPU/GPU
agreement, with the forced-no-device exit-2 seam re-checked).
`lane gpu-media` is kept as a compatibility alias for the union
of the first two guarantees only — its `PASS` means media checks
green plus a probed hardware GPU device, each also printed
separately — and never claimed render evidence, before or after.
The Bevy companion above stays declared, not bundled; the parity
lane executes it from the source tree (run-only) without adding
any binary to an archive. `g0`–`g3` entrypoints and the `g2` full
release gate keep their names and exit-code contract. Full
command/capability tables, guarantee scopes and cold-vs-warm
measurements: [gates.md](gates.md). The PipelineK pipelines carry
the lanes as opt-in stages
(`SAIAKERA_LANE_PARRY|_RAPIER|_GPU_MEDIA|_MEDIA|_GPU_CAPABILITY|_GPU_RENDER_PARITY=1`;
rapier also runs for the physics profile) — see
[RELEASE-PIPELINE.md](RELEASE-PIPELINE.md).

Since SAI-106, task-level lanes (`g0`, `default`, `parry`, `rapier`,
`media`) may reuse an exact-key prior `PASS` keyed by the existing
revision/lockfile/semantic-version/file digests (gate-side records
under the gitignored target dir; `FAIL`/`NOT_RUN` never reuse, any
missing key component executes), and `scripts/gates.sh impact|routed`
routes task runs by change class (`camera-only` / `physics-engine` /
`motion-contract` / `render-resolution` / `certification` /
`docs-only` / `packaging` / `unknown` = full coverage; SAI-111
corrected the SAI-106 map so pose/track contracts also route the
render-parity lane and certification definitions are distinct from
publication). Distribution
verification is unaffected: the release pipeline's `g2` stage and
the package/manifest/clean-consumer stages always execute for a
candidate, in every impact class — reuse and routing select task
evidence, never the release authority. Key tables, measured
savings and the coverage accounting: [gates.md](gates.md) (SAI-106
section, with the SAI-111 correction that follows it).

## Verified candidate, SAI-054 (local, unpublished; historical)

Built at revision `f91cbba312d405c2bfb0b12a628713bcee05a6fd`
(product sources unchanged since `f126d92`; the intervening
commits add only packaging machinery, this distribution
document and one manual install paragraph — all packaged
inputs are those of `f91cbba`, and the only later change is
this corrections paragraph in a file that is not packaged):

- Archive: `saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz`,
  2,596,996 bytes,
  sha256 `0efded020a006e8b66807e956e323131af86aba2f7665ce1393f2bb71c0b51f0`.
- Binary inside: 7,152,792 bytes, sha256
  `d63dfbd558739f421713181e674aef62cb5550af9e5b1355b824dbc644e0f2d8`.
- Reproducible: a second packaging run at the same HEAD produced
  the identical archive sha256.
- Rollback fixture (older build at `f126d92…`): archive sha256
  `f0e40e02bdfabcbf3d5b863bc0af3504eed699587baec74c38ad3e16b3f53405`,
  binary sha256 `4b5edcfa409c21482e1029ca29466fa72fdef184b516d167d49225f25dae5bc7`.

Clean-consumer verification (`scripts/verify-clean-consumer.sh`
with `--rollback`, extracted bytes only, `env -i PATH=/usr/bin:/bin`,
HOME inside the simulation, cargo absent by construction;
ffmpeg 9.0.2 present on this machine). All 16 guarantees PASS:

help, version (VERSION.json matches `version --json`: revision,
target, features `[mcp]`), doctor (binary_version/ffmpeg/ffprobe
pass), schema byte-equality, init + inspect exit 2 / plan exit 0,
Puerto regression (diagnose exit 2, first failure frame 72
`occluded`), lab (13,438,902-byte HTML), demo (`guide_video=encoded`),
guide encode (903,375 bytes, 120 frames by ffprobe), MCP handshake
(`initialize` → protocol `2024-11-05`, `tools/list` = the 8 registry
tools, `saiakera_discover` call ok), internal SHA256SUMS, exact
12-file allowlist, update (reinstall over the install prefix keeps
a sentinel user file and the init project, binary hash unchanged),
uninstall (prefix removed, projects intact), rollback (install
A → B → A restores A's binary sha256 exactly).

Consumer instructions (install in a user directory — works on
immutable systems like Bazzite — current version, rollback,
uninstall without deleting projects) live in `docs/QUICKSTART.md`,
which ships inside the archive.

Gates: `./scripts/gates.sh g0` reports FAIL on `cargo fmt --check`
only, from pre-existing formatting drift in
`examples/cinematic_project.rs` (present at `f126d92`, untouched
by SAI-054; proven against the base blob). The remaining g0 steps
pass when run directly: clippy `-D warnings` exit 0 and the lib
subset 82 passed / 14 ignored. Fixing that formatting is separate
work, not part of this increment.

## Verified candidate, SAI-068 cinematic requalification (local, unpublished)

Built at revision `f0a1d90e743fb5dab28f92bb0d005a7e8001947c`
(three distribution-only commits over base `8149958…`: packaging,
smoke-driver fixes, Director View lab input; no product sources
change, so binary sizes match the base measurement above and only
the embedded build revision differs. This distribution document
and [RELEASE-PIPELINE.md](RELEASE-PIPELINE.md) are edited after
the candidate revision; neither is packaged, so the candidate
bytes already contain every packaged input of the final tree):

- Archive: `saiakera-0.1.0-x86_64-unknown-linux-gnu.tar.gz`,
  3,437,928 bytes,
  sha256 `d0b0c318e22b111b414a8b1e72e5c0f044b24e74f42380f66bc4277f41913d43`.
- Binary inside: 9,026,824 bytes, sha256
  `b37592d623e725d91f1e65d14fc853510ca14d9184c23ed39146a3a8155da5ec`.
- Rollback fixture (SAI-054-layout build at base `8149958…`):
  archive 3,290,959 bytes, sha256
  `fe0d403bd3578b175db610f8ed380ecfc87e1c63cc867435ab2d4ac5e598e136`;
  binary sha256
  `6b6c6fe2d168b4ef90d44187c6a65dd82e2d7780a596b723f0ba3b2956623043`.

Clean-consumer verification (`scripts/verify-clean-consumer.sh`
with `--rollback` on the fixture above, extracted bytes only,
`env -i PATH=/usr/bin:/bin`, HOME and TMPDIR inside the sim,
cargo absent by construction; ffmpeg/ffprobe present on this
machine), exit 0 in 56 s. All 21 guarantees PASS: the 16 SAI-054
guarantees (with the MCP handshake now expecting the 13-tool
registry rooted at the packaged academy) plus:

- `capabilities_cinematic`: 9 cinematic operations and 13 MCP
  tools advertised; `build_revision` matches `VERSION.json`.
- `cinematic_academy_export`: fresh `--academy` export from the
  extracted binary is byte-identical to the packaged academy copy
  (41 files; completion marker excluded from the archive copy).
- `cinematic_smoke`: 5 subchecks from packaged bytes — lesson 01
  inspect starter exit 2 at F72 / solution exit 0 / plan patch
  550 cm; lesson 04 starter+solution compile; lesson 06 continuity
  starter exit 2 (`unexplained_change`+`lost_object`) / solution
  exit 0 and lesson 09 timeline `declared_transition`; lesson 08
  `--context` schema; propose→preview==solution and
  reverse→restored==starter as JSON values, stale preview refused
  exit 1 `stale_proposal`.
- `cinematic_catalog_folder`: folder catalog rebuilt from the
  packaged project kinds (14 entries) plus the packaged standard
  `recipes/boat.json` compiles byte-equal (as JSON values) to the
  single-file catalog; an unparseable recipe document is refused.
- `director_view_lab`: lab HTML (13,439,990 bytes) over the
  packaged lesson-01 scene. This is the lab at this revision;
  the SAI-079 Director View extension is parallel work and is
  NOT_RUN here (it will need its own requalification when it
  lands). A compiled cinematic rehearsal ensemble is not a lab
  input (`invalid_input`); it is a `modules --rehearsal` input.
- `mcp_handshake`: `initialize` → protocol `2024-11-05`,
  `tools/list` = the 13 registry tools in order, and `discover`
  plus all five cinematic tools (`context`, `impact` on
  `instance:traveller`, `continuity`, `compose_preview`,
  `preview_proposal` with proposal data generated by the packaged
  CLI) return `structuredContent`.
- Update/uninstall now also preserve a sentinel cinematic user
  project next to the Puerto project; rollback installs
  fixture→candidate→fixture and restores the fixture binary hash
  exactly (`6b6c6fe2…`).

Negative discrimination, recorded before the fix: the new
verifier run against the old 12-file SAI-054-layout archive exits
1 with 7 FAILs (layout, version, academy export, cinematic smoke,
catalog folder, director lab, MCP) while binary-only guarantees
pass — the cinematic guarantees cannot pass vacuously. The old
verifier against a current binary also fails its 8-tool MCP
expectation (13 tools now), which is the drift this task closes.

NOT_RUN in this increment: publication to GitHub Releases (no
explicit authorization; the bytes above are a local candidate
only, `publish = false` unchanged, no credential was used);
the SAI-079 Director View extension and any SAI-081/088/096
parallel surfaces not present at this revision; lesson-08
fresh-agent pilot (unchanged from SAI-066); other platforms
(below). The PipelineK release-pipeline run for this revision
is recorded in [RELEASE-PIPELINE.md](RELEASE-PIPELINE.md).

## Verified candidate, SAI-084 portable recertification (local, unpublished)

Built at revision `9ad778f4df02f605bb076972b91af7e1051015a0`
(two distribution-only commits over `e32abaa`: implementation
plus a verifier fix; no product sources change. The first
certified run at `bd17fbe…` failed exactly one guarantee —
`procedural_standard_catalog` on a verifier-side `TypeError` in
the size-triple search, with the other 23 guarantees PASS —
fixed in `9ad778f…` and proven against the already-compiled
variant document before the rerun below. This distribution
document is edited after the candidate revision; it is not
packaged, so the candidate bytes already contain every packaged
input of the final tree. `QUICKSTART.md` inside the archive is
the SAI-084 consumer revision):

- Archive: `saiakera-0.1.0-x86_64-unknown-linux-musl.tar.gz`,
  8,060,835 bytes,
  sha256 `385b1bfa8027bea938e92a5799db2b58a32317048a527f127744c204e0c3a6b3`.
- Binary inside: 12,592,112 bytes (`--features mcp`; default
  build 12,354,480, delta +237,632, +1.9%), sha256
  `8e7e092c1ab80aff6441572918ff05d3993cc631fa452c5dd6c0589b2d2b07ad`.
- Linkage (measured from the candidate bytes at packaging and
  re-measured from the extracted archive): `ELF 64-bit LSB pie
  executable, x86-64, version 1 (SYSV), static-pie linked,
  BuildID[sha1]=045c8ac342c6b178d532529f4d4e761a59bbd63b,
  stripped`; `ldd` prints `statically linked`. Static musl —
  no consumer libc required.
- Rollback fixture (older musl build at `0764ae6…`, the SAI-068
  evidence revision, built in a scratch worktree with that
  revision's own packager): archive 3,588,869 bytes, sha256
  `c4275be65a02c58154ff4b20ffbe7384bf8bc63ebe43e04c8c16c33234d7e2f4`;
  binary 9,372,656 bytes, sha256
  `f14594bb3538fca76ebb9e0e12a44bbd9cc78ff64928ff17d50f524861757dcd`
  (academy 41 files at that revision), independently run-checked
  (`version --json` exit 0) before use.

Clean-consumer verification (inside the certified PipelineK run
below, extracted bytes only, `env -i PATH=/usr/bin:/bin`, HOME and
TMPDIR inside the sim, cargo absent by construction;
ffmpeg/ffprobe present on this machine), verify exit 0. All 24
guarantees PASS — the 21 SAI-068 guarantees (MCP still 13 tools at
protocol `2024-11-05`; academy export now byte-identical at the
pinned 111 files; Director View marker asserted in the lab HTML,
closing the SAI-079 NOT_RUN from SAI-068) plus:

- `static_linkage`: musl target re-measured static from the
  extracted bytes; declared `binary_linkage` matches.
- `procedural_standard_catalog`: all 27 packaged standard JSON
  documents parse; 5 packaged recipes (academy procedural
  boat/humanoid/sea-creature/station + standard boat) validate
  through `--catalog-folder` with compile == single-file and a
  semantically bogus recipe refused; the packaged procedural
  folder compiles the humanoid variant with certified sizes
  0.46/1.75/0.30 and reproduces the packaged
  `harbor-compiled.json` exactly. No recipe-to-geometry CLI
  verdict is claimed (library-only, SAI-083 boundary).
- `gpu_companion_declaration`: `bundled=false`, measured
  RTX 4060 Ti / driver 620.85.02 / Vulkan present,
  `minimum_driver=NOT_MEASURED`, `other_platforms=NOT_RUN`,
  exactly one binary in `bin/`.
- `internal_sha256sums` now reports licenses explicitly
  (LICENSE-MIT 1,047 B + LICENSE-APACHE 11,358 B) among the 154
  digest-locked files; layout is the exact 155-file allowlist
  (12 + 111 + 32), SBOM 37 packages.
- `rollback_restores_bytes` with the fixture above: the older
  binary runs in the clean env (revision `0764ae6…`), then
  fixture→candidate→fixture restores the fixture binary sha256
  `f14594bb…` exactly, candidate sha `8e7e092c…` in between.
  Update/uninstall preserve the sentinel, cinematic and Puerto
  projects throughout (clean install → reinstall over prefix →
  rollback → uninstall, projects intact at every step).

PipelineK evidence (0.103.0, synthetic empty credential store
and throwaway `/tmp` state per the documented evidence pattern
in [RELEASE-PIPELINE.md](RELEASE-PIPELINE.md); no real credential
used, `SAIAKERA_PUBLISH` unset so the publish stage was skipped):

- Release run `73169374-a3ec-4479-bec6-fda96ce2dfd5`
  (`SAIAKERA_TARGET=x86_64-unknown-linux-musl`,
  `SAIAKERA_ROLLBACK_ARCHIVE` = fixture above): stages
  preflight, gates, package, manifest, verify-candidate and
  certified all success; `inspect --state` = `terminal
  outcome=succeeded`. Gates `g2` PASS (267.25 s warm; 697 passed,
  0 failed, 1 ignored across all targets). Both pipelines also
  pass `validate` (compile-only).
- Certification run at the same revision
  (`release-pipeline.sh certification run`): academy
  `CERT-RESULT required=PASS video=PASS` (159.90 s; bundle
  retained outside the repo), full-regression `g2` PASS
  (188.46 s), then `g0-dev` FAIL on pre-existing
  `cargo fmt --check` drift in `src/cinematic_project.rs:94`
  (untouched by SAI-084; clippy/lib steps inside `g0` are then
  NOT_RUN by `gates.sh` design) — overall cert exit 1 with the
  academy PASS kept distinct, exactly as the certification
  pipeline header declares. Fixing that formatting is separate
  owner work.
- Direct spot proof on this tree before the pipeline:
  `cargo test --release --locked` exit 0 (4m15s cold). Costs:
  cold musl probe package 2m50s; rollback fixture build 2m24s.

NOT_RUN in this increment: publication to GitHub Releases (no
explicit authorization; publish stage skipped, `publish=false`
unchanged, nothing uploaded); GPU anything beyond the SAI-091
reference host and any minimum-driver claim (`NOT_MEASURED`);
Linux arm64/macOS/Windows (table below); recipe resolution to
geometry as a CLI verdict (library SDK surface, `g2`-covered);
crates.io publication (SAI-057 criteria unchanged).

## Verified candidates, SAI-095 final recertification (local, unpublished)

Built at revision `9f848e9d55b343cd5d827285a3eb944d2d080f29`
(two distribution-only commits over `c57e9f8…` SAI-094:
`3df7179` machinery — `--profile physics` packaging, four new
verifier guarantees, PipelineK profile bridges, QUICKSTART
physics section — plus `9f848e9`, the one-directory-per-profile
pipeline fix the first both-profile PipelineK attempt forced,
below; no product sources change, so engine behaviour is
`c57e9f8`'s. This distribution document is edited after the
candidate revision; it is not packaged. Host: Intel Xeon
E5-2682 v4, Linux 7.3.6 x86_64, rustc/cargo 1.99.0; every cargo
run with `CARGO_TARGET_DIR=$PWD/target TMPDIR=$PWD/target/tmp`):

| Profile | Archive bytes | Archive sha256 | Binary bytes | Binary sha256 |
|---|---|---|---|---|
| baseline (`--features mcp`) | 10,258,264 | `0fa02210330d25bf5e4a78a16d90568198bbe0e4fdd466f0ac06960deb2578d1` | 14,160,880 | `661d2043b30ab379e73f7c73eaf75b70c13b3ef303d4c6e109a6e23bba0fa70f` |
| physics, optional (`--features mcp,rapier-backend`) | 10,268,772 | `8da1cebecc6183921d927d582319a41e450202abc8a68cb62877bd01b3fbbf8e` | 14,164,976 | `14eeb2f1328e66ee7c3fb7e7295dde6f2797aa408bb516e1693e39ee0e783bba` |

Measured alongside, identical in both packaging runs: default
(no-feature) musl binary 13,947,824 bytes, so the mcp delta is
+213,056 bytes and the rapier delta vs mcp-only is +4,096 bytes
(`rapier_size_delta_vs_mcp_bytes` in `VERSION.json`; baseline
records 0). Linkage from the extracted bytes, both profiles:
`ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV),
static-pie linked, … stripped`; `ldd` prints `statically
linked`. SBOM (generated with the shipped features):
37 packages baseline, 85 physics (rapier3d/parry3d stack
included only where compiled). Internal `SHA256SUMS` locks 186
files in each archive (187 total: 12 base + 143 academy + 32
standard); the external `SHA256SUMS` in each
`dist/` output directory verifies against its archive.

**Feature-set decision (declared exactly).** Shipping features
are `["mcp"]` (baseline) and `["mcp", "rapier-backend"]`
(physics) — `parry-backend` is NOT enabled in either profile.
Why: analytic contact is the always-on default/oracle and the
physics seams consume its `Collider` proxies without the Parry
wrapper; `rapier3d 0.36.1` already stacks on `parry3d 0.31.1`
internally (one Parry in the lockfile, so the wrapper feature
adds no crate); and `parry-backend` is a cross-check the
packaged CLI never calls. Builder cross-check evidence
(separate from the shipped profile, both features on):
`parry_backend_agrees_with_analytic` and
`parry_backend_agrees_on_resting_contact` PASS.

**Reachability honesty (why the delta is only 4,096 bytes).**
No CLI command steps Rapier at this revision: `src/main.rs`
and the lab reference no `PhysicsWorld` (checked by search;
the only `rapier` strings in the stripped physics binary are
academy-documentation text). The reachable solver code in the
packaged CLI is therefore nil and the linker garbage-collects
the compiled Rapier stack; the physics profile's real content
is the library SDK surface (`saiakera::motion::physics`, bake,
dynamic transitions) for SDK consumers who build with the
feature. Solver evidence is builder library tests, recorded
below — never a packaged-CLI physics verdict. Without the
feature those seams fail explicitly with `backend_disabled`;
directed bake, analytic contact and FK/IK work in every build,
so the baseline needs no physics archive for any CLI command.

Capability discovery, actually run from the extracted physics
binary (`env -i PATH=/usr/bin:/bin`):

```json
{
  "build_revision": "9f848e9d55b343cd5d827285a3eb944d2d080f29",
  "name": "saiakera",
  "schema": "saiakera.version.v1",
  "version": "0.1.0"
}
```

`capabilities --json` top-level keys are exactly
`build_revision, cinematic, commands, limits, mcp, name,
schema, version` with `mcp.available=true` and 13 tools;
`doctor --json` keys are exactly `build_revision, checks,
mcp_feature_enabled, name, overall, schema, version` with
`mcp_feature_enabled=true`. In BOTH profiles none of
`version`/`capabilities`/`doctor` advertises a compiled-in
rapier/parry backend — discovery declares MCP availability
only. That absence is the honest state at this revision (an
engine-side declaration gap, out of SAI-095's write scope to
change): `VERSION.json`'s `physics_profile` block is the
packager record of the shipped feature set, and the
`capability_discovery_honesty` guarantee PASSes precisely
while the binary overclaims nothing in either profile.

Clean-consumer verification (extracted bytes only, cargo
absent by construction, ffmpeg present): direct verifier runs
at `3df7179…` exit 0 for both archives, and the certified
PipelineK run below re-verified both final archives — 28
guarantees × 2 archives PASS, no FAIL/NOT_RUN lines. Beyond
the 24 SAI-084 guarantees:

- `physics_profile_declaration`: profile/features exact per
  archive, `parry_backend_feature_enabled=false`,
  `required_by_baseline=false`, determinism scope pinned
  (below); a baseline silently carrying rapier would FAIL.
- `capability_discovery_honesty`: the discovery excerpts above.
- `articulated_fixture_smoke`: from packaged academy bytes —
  bullet frame mapping 59→59, 60→60, 95→60 (frozen), 119→83;
  Director clocks montage 120 / world max-exclusive 84;
  `motion_diagnostics=not_run` (`no_motion_producer_supplied`,
  no CLI verdict claimed); `04-fall/fall-clip.json` ships as
  parseable library data (its bake is builder-test evidence).
- `determinism_rerun`: two clean-env processes produce a
  byte-identical Director sheet (HTML 192,792 B and JSON
  stdout 155,453 B identical between reruns).

Size/runtime/memory, measured with `/usr/bin/time -v` on the
SAME packaged workloads (3 runs each, median elapsed and
median maxrss; `env -i PATH=/usr/bin:/bin`, this host; no
targets are asserted — these are measurements, and CLI
workloads do not step Rapier, see reachability above):

| Workload | Baseline median | Physics median |
|---|---|---|
| `plan` on packaged `puerto.json` | 2.94 s, 3,584 KiB | 2.96 s, 3,076 KiB |
| `frame bullet-film.json 95` (articulated) | <0.01 s*, 3,072 KiB | <0.01 s*, 3,076 KiB |
| `lab --director bullet-film.json` (articulated) | 0.40 s, 5,916 KiB | 0.40 s, 5,484 KiB |

\* below `/usr/bin/time -v` reporting resolution (0.00 s),
never a measured zero. Plan run ranges overlap (baseline
2.92–2.95 s, physics 2.93–2.98 s): no measurable CLI
delta between profiles on this host. Library solver-workload
evidence on the builder: `--features rapier-backend` motion
subsets PASS (42 tests, 0.12 s execution after compile),
including `reproducibility_bit_identical` (same-platform
bit-identical snapshots, 120 steps) and
`stylized_fall_settles_with_contact_and_bounded_joints`;
SAI-094 step04 re-measured `samples=73 bake_vs_direct=0.000e0
max_seg_err=1.192e-7 fore_drop=0.9100
settled_clearance=0.000000`, step05 freeze reads stored
sample 30 verbatim.

Determinism scope (recorded, machine-checked where the
product guarantees it): bake replay =
`SamePlatformBitIdentical` on the same platform/build/config
(SAI-088 measured scope, carried in every bake track header);
cross-platform comparison within the physics tolerance
1e-3 m / directed tolerance 1e-4 m (transition track headers);
cross-platform bit-identity NEVER claimed (reading stored
samples is exact anywhere). Rerun proof in the clean consumer
is `determinism_rerun` above; bake-replay equality is the
builder tests just cited. No other determinism claim is made.

Rollback, per profile, inside the verifier (older binary must
execute, then A→B→A restores A's sha256 exactly, projects
preserved throughout):

- Baseline fixture rebuilt in scratch at `0764ae6…` with that
  revision's own packager reproduces the SAI-084 bytes exactly:
  archive 3,588,869 bytes, sha256 `c4275be6…34d7e2f4`; binary
  9,372,656 bytes, sha256 `f14594bb…757dcd`. Final chain:
  A=`f14594bb…` → B=`661d2043…` → A restored.
- Physics fixture built in scratch at `4b42dda…` (SAI-090,
  the newest pre-094 revision carrying the full rapier stack)
  by running the SAI-095 packager `--profile physics` in that
  tree (binary built at that revision; archive
  `…-physics.tar.gz` 3,591,214 bytes, sha256 `4213faac…99ad8`;
  binary 9,384,944 bytes, sha256 `185a370d…fb23`, revision
  `4b42dda9…`, runs in the clean env; its measured rapier
  delta at that revision is −36,864 bytes — linker layout
  variance with nil reachable solver, recorded as measured).
  Final chain: A=`185a370d…` → B=`14eeb2f1…` → A restored.

Update/reinstall and uninstall preserve the sentinel,
cinematic, articulated-adjacent and Puerto projects in both
profiles (verifier guarantees, PASS).

PipelineK evidence (0.103.0; synthetic empty credential store
and throwaway state roots — see failures first, they are part
of the evidence):

- First both-profile attempt (revision `3df7179…`, run failed
  at `manifest`): the bytes-manifest script asserts exactly
  one archive per directory and found 2. Fixed at the
  orchestration level in `9f848e9…` (one output directory per
  profile; the manifest script itself is unchanged and was
  out of SAI-095's write scope). An earlier launch in the
  same attempt died before any stage on credential-store
  POSIX ancestor checking under `/tmp` in this sandbox
  (`Operación no permitida`); evidence runs therefore used a
  synthetic empty 700 store under
  `$HOME/.local/state/sai095-credstore` with throwaway state
  roots. No real credential exists in any evidence run.
- Release run `4f13b760-b3d4-412d-b347-6cac237ca9a6` at
  `9f848e9…` (`SAIAKERA_TARGET=x86_64-unknown-linux-musl`,
  `SAIAKERA_PROFILE=both`, both rollback bridges set,
  `SAIAKERA_PUBLISH` unset): preflight, gates (`g2` PASS
  warm), package, manifest (one per profile directory),
  verify-candidate (28×2 PASS) and certified all success;
  publish skipped (`variable 'SAIAKERA_PUBLISH' is empty`);
  `inspect --state` = `terminal outcome=succeeded`.
- Certification run `dc95e60a-ba41-4ea5-8cfe-74129baada5a`
  at the same revision: academy `CERT-RESULT required=PASS
  video=PASS` (150.31 s, bundle retained outside the repo),
  full-regression `g2` PASS (187.77 s warm), then `g0-dev`
  FAIL on the pre-existing `cargo fmt --check` drift in
  `src/cinematic_project.rs` (untouched by SAI-095; overall
  cert exit 1 with the academy PASS kept distinct, exactly
  as the certification pipeline header declares). Both
  pipelines pass `validate` (compile-only) at this revision.
- Direct gate on this branch: `cargo test --release --locked`
  exit 0 at `3df7179…` (709 passed / 1 ignored summed over
  all targets, 4m11s; engine sources identical at the final
  revision, whose suite the pipeline `g2` stage re-ran PASS).
  Costs: musl probe builds ~1–2 min each (warm deps);
  fixture builds 2–4 min each in scratch.

NOT_RUN in this increment: publication in any form — no
GitHub Release exists or was created, `publish-release.sh`
was never executed against remotes, `publish = false` is
intact, and the physics archive has no publication wiring
(the gated publish stage consumes the baseline
`dist/release` only); crates.io; GPU anything beyond the
SAI-091 reference host and any minimum-driver claim
(`NOT_MEASURED`); Linux arm64/macOS/Windows; any physics
solver verdict from the packaged CLI (library-only, above);
cross-platform bit-identity (never claimed).

## Cross-surface recertification, SAI-102 (local, unpublished)

Final-task runtime certification on `0aaae66` (SAI-101):
full record in [certification-sai102.md](certification-sai102.md).
Freshly built musl candidates from that tree were
clean-consumer verified exit 0 in both profiles (26
guarantees PASS each; `rollback_restores_bytes` NOT_RUN —
no fixture supplied): baseline archive 10,265,841 B, sha256
`308e62b266db18775401bcdb78a9d13102cf035a1d1d7d57f62d3a82b03febc0`
(binary 14,164,976 B, `[mcp]`); physics archive
10,269,414 B, sha256
`094f54aa6b85a5abd1c6e94b3193505d694c28ac83114d6be2ffe79f1d927d4f`
(binary 14,169,072 B, `[mcp, rapier-backend]`, delta vs mcp
4096 B). The same run re-proved Puerto F72, repair→check-film
exactness, bake/replay + ingress, SAI-094 fall/bullet
(package A validates; shot-B `keyframe_out_of_range` gap
unchanged), order independence, spike CPU/GPU resolved
parity 186 624/186 624, MCP 13-tool coherence with no
rapier/parry advertisement (declared), all four SAI-099
lanes PASS, and `g0` FAIL on the fmt prong only (declared
owner drift). Nothing is published by SAI-102; candidates
stay local under `dist/`.

## Native composition certification, SAI-176 (local, unpublished)

SAI-176 composes the already-delivered pieces in the
installed product and certifies the selected native output
from local artifacts only — no release, upload, registry,
automatic install or paid operation, and no dependency on
private home files. The composition suite is
`tests/sai176_native_composition.rs` (plus the runnable SDK
consumer `sdk/typescript/examples/sai176-composition.mjs`);
run it in the release profile so the two encoded-movie
stages stay bounded:

```bash
cargo test --release --locked --test sai176_native_composition
```

What it certifies, per criterion: (AC1/AC6) the editable
84-frame Orbe rehearsal and the settled 144-frame
evade-and-fall action encode through the binary and decode
independently (ffprobe counts/rates plus per-frame RGB
review at [0, 24, 36, 60, 84, 96, 132, 143] for the action),
with the explicit `libx264` codec named in each manifest,
the `wet-night` look identity in the action descriptor,
the hold/settle interval attribution measured pre-codec,
and the rehearsal scope ("technical evidence only … not
director approval") asserted on the artifacts themselves —
no implicit approval or upload exists on this route.
(AC2) The hollow dial keeps its opening and stable
part/anchor identities across edits, repeated sweep
supports keep their station identities under resampling,
and the finish subject is re-measured after decoration
(front rail: fewer visible pixels, named occluders,
finish-only failure) instead of reusing the undecorated
verdict. (AC3) Camera-variant and palette changes reuse
the one resolved track (identical pose digest and world
transforms), the original take ruling recovers through
`select --original`, a pending encode job cancels with no
artifact and retries as the next generation, and unknown
encoder/finish requests refuse precisely with the
requested profile unchanged. (AC4) Packaged
artifacts/hashes, the Puerto regression and the actor
journey are re-proven by `scripts/package-release.sh` +
`scripts/verify-clean-consumer.sh` on the same revision
(the in-suite slice pins deliberate-failure codes and
feature-exact capability claims only). (AC5) From a clean
offline consumer, the exact Lur `sai.direct` intent, the
orrery `film.findBestTakes(2)` compare and the shared-guide
starter run with identical normalized plan/action digest,
candidates, constraints, coverage and cost counters across
two equivalent cold processes (`verify-offline-starter.sh`
for the starter; `sai176-composition.mjs` twice in fresh
consumer installs for the Lur intent, reversible edit and
deliberate miss) — no agent and no sandbox are involved.
(AC7) The selected encode profile, backend name and
discovered encoder print as explicit facts; when the Bevy
route is exercised from the source tree, the spike
`encode` mode submits through the same job API and
verifies decoded frame order plus the device receipt
(RTX 4060 Ti / Vulkan on the measuring host), while a
removed adapter (forced absence) exits 2 with a precise
`device_absent` row and the offline CPU route still runs.
The Bevy companion remains declared, never bundled: the
clean archive's single binary is unchanged by this task.

## Delivered finish proof, SAI-218 (local, unpublished)

SAI-176 certified the selected `wet-night` identity in
the Lur descriptor while the rehearsal encode it ran
passed no appearance pass, so its pixels stayed neutral:
the descriptor promised a finish the delivered frames
did not contain. SAI-218 closes that gap with a
delivered-pixel measurement, without rebuilding palette
authoring or focus and without invalidating the neutral
rehearsal (the SAI-176 suite is unchanged and green).
The regression is
`sai218_delivered_wet_night_reaches_decoded_frames` in
`tests/sai176_native_composition.rs`, over the typed
`compare_delivered_grades` measurement in `src/finish.rs`;
run the release profile so the encode stages stay
bounded:

```bash
cargo test --release --locked --test sai176_native_composition sai218_delivered_wet_night_reaches_decoded_frames
```

Method (declared before the candidate was produced): the
same evade film root, BulletTimeOrbit camera, 144-frame
clock, 576x324 surface and libx264 profile encode twice —
neutral (no appearance pass, the preserved rehearsal)
and finished (`--look wet-night`, the portable form:
fog 0.55, simplified water, report `vista=wet-night`).
Both movies decode independently (144 frames at 24/1 by
ffprobe); the interval `[36, 84)` — 48 frames under the
moving hold camera — decodes through ffmpeg and is
measured on pixels only. Geometry, camera, timing and
codec are held constant (both manifests carry identical
`frame_attribution` and `shots`; both reports pass
continuity), so only the appearance pass differs. Every
observation binds to both files' blake3 digests
(baseline `351c27a9…ddace5`, finish `d8ff1951…dce1b89`;
159,394 vs 119,215 bytes), the resolved track digest
(revision, prefix `7d26037531a81f00`), the effective
pass `appearance/wet-night (portable)` and the decoded
-rgb24 aggregate method.

Measured cue on the delivered interval (release run at
base `b938fd1`, worktree `feat/sai-218`): mean luma
82.51 neutral → 19.82 wet-night (ratio 0.2402, threshold
≤ 0.60), mean abs diff mean 59.30 / min 56.15 (≥ 12),
blue-share gain mean +0.1791 / min +0.1743 (≥ 0.02);
every interval frame meets every threshold and the
first divergent frame is 36, the interval head. Spot
frames 0 and 143 meet the same cue (ratios 0.2311 and
0.2510). Negative controls fail as required: the
neutral file compared against itself reads MAD 0.00
with no divergent frame, and an unrelated R/B channel
swap reads ratio 1.0218 and fails the darkening cue.
Protected subject: consecutive wet-frame MAD stays in
[0.066, 1.178] (no freeze, no glitch jump) and the
49x49 crop at the projected Lur anchor keeps structure
above fog flatness (wet mean/sd 20.0/9.6 at 36, 15.2/4.6
at 60, 13.9/4.5 at 83; thresholds mean > 8, sd ≥ 3) —
the grade reaches the subject without flattening it.
The evade document declares no key samples, so manifest
sample equality is vacuous; subject-position evidence
is the attribution equality plus this projection crop.
Retained choice: the portable wet-night grade as the
delivered finish. Tradeoff: the night grade darkens
the subject region (crop sd falls from 27.5/22.6/22.4
neutral to 9.6/4.6/4.5 wet) while staying legible by
the crop check. Smallest repair, not taken here: record
the effective appearance in the rehearsal manifest
(today only the stdout report carries it). A measured
cue is not a perceived-quality judgement; look approval
remains human review.

GPU stretch: **NOT_RUN**, precisely. An RTX 4060 Ti is
present on the measuring host, but absence of device is
not the blocker: no Bevy companion mode at this
revision consumes the evade rehearsal document or its
clock — spike `look` renders its own generic scene
under a catalog A/B, `resolved` its own fixture, and
`encode` its own 256-instance gallery session — so no
GPU grade of this delivered interval exists to measure
without new authoring (out of scope here). The portable
pass above is the genuine positive control that closes
the demonstration; the GPU pass stays NOT_RUN and is
never upgraded. `gpu-render-parity` (SAI-105) is
unchanged: it certifies resolved-transform parity, not
grade delivery. With ffmpeg/ffprobe absent the test
prints NOT_RUN and skips encode/decode (the
pre-encoding checks in the sibling tests still run).

## Platform state (never claim without proof)

| Target | State | Evidence |
|---|---|---|
| Linux x86_64 musl static (`x86_64-unknown-linux-musl`) | Tested locally; NOT published | SAI-084 candidate + clean-consumer run below (static linkage re-measured from extracted bytes) |
| Linux x86_64 musl static, physics profile (`x86_64-unknown-linux-musl`, `--features mcp,rapier-backend`) | Tested locally; NOT published | SAI-095 optional candidate above: packaged distinctly, clean-consumer 28/28, static linkage re-measured; solver verdicts library-only (see reachability honesty) |
| Linux x86_64 (`x86_64-unknown-linux-gnu`) | Tested locally; NOT published | SAI-068 candidate above + clean-consumer run |
| Linux arm64 | NOT TESTED | No build/run proof on this machine |
| macOS | NOT TESTED | No build/run proof on this machine |
| Windows | NOT SUPPORTED | Unix tar layout + ELF binary only |

Published assets: **none**. No GitHub Release exists for this
candidate; the GitHub auto-generated source ZIP/tarball is not
the product artifact and must never be presented as one.

## Managed FFmpeg provider (SAI-215)

A clean install has no system `ffmpeg`/`ffprobe`. The
managed provider closes that gap privately — no
administrator rights, no shell, no `sudo`, no global `PATH`
change and no write to external provider locations:

```text
saiakera tools install --for guide.mp4 --catalog CATALOG.json \
  [--from SOURCE] [--cache DIR] [--project DIR] \
  [--maintenance-grant] [--plan] [--json]
saiakera tools sync --locked --offline [--for guide.mp4] \
  [--project DIR] [--cache DIR]
```

`tools install` is the only maintenance surface and
requires the explicit `--maintenance-grant` flag (the
library requires a `jobs::MaintenanceGrant::owner`; a
read-only grant is refused with `permiso_denegado`).
`doctor`, recipes, MCP and guest surfaces hold no such
grant and can never trigger an install silently. Before
activation the plan shows origin, version, license,
platform, expanded size, bundle/metadata digests, expiry,
affected operations (`guide.mp4` encode) and recovery;
`--plan` shows it and writes nothing.

**Trust root.** The operator names a catalog JSON
(`saiakera.managed-catalog.v1`) with `--catalog`; this
build pins no bundle itself, so no catalog means no
install. A catalog entry pins, per target: `id`, approved
`origin`, `version`, `license`, `platform`, `expires_on`,
optional `revoked`, `metadata_digest` (Blake3 of the
bundle's `metadata.json` bytes) and `bundle_digest`
(Blake3 of `metadata_digest`, version, platform, license
and one `program:size:blake3` line per component). The
bundle (`saiakera.managed-bundle.v1`) carries exactly the
`ffmpeg`/`ffprobe` pair with sizes and Blake3 digests.
Only the catalog origin is an approved source; only the
trusted license list (`GPL-3.0-or-later`,
`LGPL-2.1-or-later`, `LGPL-3.0-or-later`, `BSD-3-Clause`),
the host platform (`x86_64-unknown-linux-*`) and
unexpired, unrevoked metadata may install. A catalog or
bundle inside the project directory, and data-only
project requirements carrying directives (SAI-214), are
rejected: projects never supply trust or code.

**Sources in this increment.** Local import (bundle
directory or uncompressed `.tar`), `file://`, and a
loopback `http://127.0.0.1|localhost` fixture (the
controlled network source; exactly one bounded,
`Content-Length`-delimited request, no redirects).
Real `https:` downloading and compressed archives
(`.tar.xz`/`.gz`) are **NOT_RUN** here — no TLS/compression
backend is introduced — and non-loopback hosts are
refused before connecting. Archives are extracted under
strict bounds (entry allowlist `ffmpeg`, `ffprobe`,
`metadata.json`, `LICENSE*`; no absolute/escaping names,
links or special files; per-file, total-expansion and
entry-count caps checked from headers before content is
trusted), and every component digest is verified before
any staged binary is launched.

**Cache and recovery.** The per-user cache
(`$SAIAKERA_TOOLS_CACHE`, else `$XDG_CACHE_HOME/saiakera/tools`,
else `~/.cache/saiakera/tools`, or `--cache DIR`) holds
`versions/<bundle_digest>/`, `active.json` and
`install.lock`. Staging is a private (`0700`) temporary
directory under a cache lock (concurrent installs are
refused); the staged pair must pass the real profile
probe (exact `libx264` listing, sibling `ffprobe`, and a
synthetic encode/decode round trip) before commit.
Commit order is version directory (atomic rename), active
selection (atomic rename), then the portable SAI-214
project lock (`origin: managed`, bundle digest as trusted
artifact). A crash or failure before each rename keeps
the previous working selection; re-running the same
install completes the commit idempotently; no partial
executable is ever reachable. A `managed` lock resolves
its guide pair from the cache verbatim and
`tools sync --locked --offline` validates it there with
zero requests and zero changes; a missing cache fails
explicitly (`managed_cache_missing`) instead of
substituting another provider.

**Bundle portability limit.** A bundle must be
self-contained on the target host. The verification
fixture copies this host's dynamically linked system
binaries, which therefore still need their host shared
libraries; a redistributable bundle must ship static or
relocatable binaries (and its license texts) and be
re-verified on a host without the system media tools.

## Managed provider updates and rollback (SAI-216)

A higher managed version can remove a codec a current
project needs, so updates are planned against the
capability registry before anything switches:

```text
saiakera tools outdated --catalog CATALOG.json \
  [--from SOURCE] [--cache DIR] [--project DIR]... [--json]
saiakera tools update ffmpeg --plan --catalog CATALOG.json \
  [--from SOURCE] [--cache DIR] [--project DIR]... [--json]
saiakera tools update ffmpeg --apply --plan-digest=HEX \
  --maintenance-grant --catalog CATALOG.json \
  [--from SOURCE] [--cache DIR] [--project DIR]... [--json]
saiakera tools update ffmpeg --rollback [--to=HEX] \
  --maintenance-grant [--cache DIR] [--project DIR]... [--json]
```

`outdated` and `--plan` are read-only checks (no
maintenance grant needed, nothing written): they verify
the catalog candidate exactly like an install, inventory
the current cached pair and the candidate through the
shared capability cache (`libx264`, `libx264rgb`, `aac`,
`ffprobe`), and show current/candidate version, source,
download size and requests, trust changes (version,
license, platform, expiry, origin), and gained/lost
operations per affected registered project — a project
whose managed lock names another bundle — plus the
`plan_digest` over candidate, catalog, active selection,
project locks and date. The inventory probe runs only
`-version`/`-encoders` on digest-verified bytes (in place
for a local directory source; a private temporary copy,
removed afterwards, for archive sources).

`--apply` requires `--maintenance-grant` and that exact
reviewed `--plan-digest`. It refuses, with the previous
selection untouched: a stale plan
(`managed_plan_stale`), loss of a required capability
(`managed_capability_lost` — for example a newer build
without `libx264rgb` while the `rgb-master` profile
requires it), a non-newer candidate
(`managed_downgrade_unsupported`), and revoked content
(`managed_metadata_revoked`, at verification). It then
reuses the private staging and probes every promised
profile on the staged pair — the guide default synthetic,
the `rgb-master` synthetic (exact `libx264rgb`, lossless),
and a narration AAC synthetic when the candidate lists
them — before committing the version directory, the
active selection and each named project's lock, and
recording a history receipt
(`saiakera.managed-update-receipt.v1`) in the cache
`history.json`. Subsequent jobs bind the new pair through
their provider-bound backend name; jobs already bound to
the previous pair keep resolving it while the old version
directory is retained — retirement (next section) is the
only path that ever deletes it, and only once nothing
references it. No update or rollback path
renders a project frame — reports count
`new_world_samples: 0`, and a repeated check is served
from the capability cache with zero new probes.

`--rollback` restores the prior authorized lock and
artifact fully offline (zero requests, no catalog): the
target resolves from `--to=<bundle-digest>` or from the
history receipts, its cached metadata is the trust basis
(a revoked or expired target is refused with an
actionable explanation), and the restored pair must pass
the real guide probe before the active selection and the
named projects' locks switch back. Interruption (crash
seams in tests), a concurrent activation (cache lock) and
a failing media check all keep the previous usable
selection; re-running the same reviewed apply or rollback
completes the switch. Real `https:` sources remain
**NOT_RUN** (SAI-215 limit): update/rollback inherit the
install source kinds and bounds unchanged.

## Managed version retirement (SAI-217)

Cached versions accumulate as updates land, so an unused
version can be retired — but an active render, a stale
lease or a recovery target must never be mistaken for
garbage:

```text
saiakera tools remove ffmpeg --plan \
  [--bundle=HEX|--version=VER] [--cache DIR] \
  [--project DIR]... [--job-store DIR]... [--json]
saiakera tools remove ffmpeg --apply --bundle=HEX|--version=VER \
  --plan-digest=HEX --maintenance-grant [--cache DIR] \
  [--project DIR]... [--job-store DIR]... [--json]
saiakera tools gc [--dry-run] [--cache DIR] \
  [--project DIR]... [--job-store DIR]... [--json]
saiakera tools gc --apply --plan-digest=HEX --maintenance-grant \
  [--cache DIR] [--project DIR]... [--job-store DIR]... [--json]
```

Both plans are the default and read-only (no grant needed,
nothing written): they list every cached version as
`retained` or `removable` with its reasons — active
selection, rollback target, project pin, active or stale
job lease (`unknown`/expired leases protect exactly like
running ones), unknown ownership, unreachable reference,
unverified contents, path outside the managed root — plus
affected operations, pinning projects, live job leases,
exact byte size, expected recoverable bytes and the
`plan_digest` over versions, pins, leases, selection,
unreachable references, history and date. A named project
or job store that cannot be reached (missing directory,
invalid lock/ledger) protects every version until it is
reconciled; content that no longer hashes to its bundle
metadata, and any symlinked path, is likewise retained.

`--apply` requires `--maintenance-grant` and that exact
reviewed digest. It rechecks every reference under the
managed cache lock, so a concurrent maintenance holder
(`managed_install_in_progress`), a job acquired after
review, a moved pin or any other changed input
(`managed_plan_stale`), and a still-referenced selection
(`managed_version_retained`) all refuse with nothing
removed. Deletion re-verifies the version directory is a
real directory directly under the managed root holding
only regular allowlisted files, then removes exactly those
files, records one `remove` history receipt
(`saiakera.managed-update-receipt.v1`) per version and
reports actual bytes reclaimed against the reviewed
expectation with the active selection preserved. Repeating
a completed `remove` reports `already_removed` with zero
bytes; a removed version is restored by reinstalling its
approved bundle with `tools install`. Retirement touches
only the private managed cache — never system or PATH
providers. Registered job stores are named with
`--job-store DIR` (repeatable); at the CLI, existing
`<project>/jobs.json` and `<project>/jobs/jobs.json`
ledgers are registered read-only when none is named.

## Offline media bundle (SAI-241, optional complement)

The base archive above is unchanged by media bundles. When
a consumer cannot provision ComfyUI online, an operator
with an already-provisioned local runtime (SAI-232 managed
cache or any local workspace) can assemble a licensed
offline bundle with the existing pipeline conventions:

```text
scripts/build-media-bundle.sh build \
    --source-workspace DIR        # or --source-cache DIR (SAI-232 layout)
    --out PARENT_DIR              # outside the repository; refused inside
    [--saiakera-binary PATH]      # optional copy of the base binary
    [--wheelhouse DIR]            # operator-supplied wheels, copied verbatim
scripts/build-media-bundle.sh verify --bundle DIR
scripts/build-media-bundle.sh clean-test --bundle DIR
```

The build never downloads (no network tool is invoked;
missing local sources fail loudly) and writes a
per-platform directory holding the runtime tree, the
SAI-240 creative package, `bundle-manifest.json` (per-file
sha256), `SHA256SUMS`, `SBOM.json` (component, version,
declared license, include/exclude decision with reason),
`NOTICES.md`, `EXCLUDED.md` and `UPSTREAM-EVAL.md` (the
comfy-cli/uv offline support evaluation: `comfy install`
reused as-is, `comfy build` is serverless/cloud,
`comfy standalone` downloads and was not run, pinned uv
0.13.5 has no `pip download`). Model weights are excluded
by default and reported in `EXCLUDED.md` — including the
SAI-240 pinned checkpoint (CreativeML OpenRAIL-M,
reference-only via the SAI-233 store) and any gated weights
found in the source tree; weights enter only through an
explicit operator redistribution decision
(`--include-checkpoint` + recorded approval). `verify`
recomputes every digest offline and rejects manipulated,
missing or extra files. `clean-test` copies the bundle to
a fresh destination and runs the interpreter and offline
recipe legs under `env -i`; a real server/generation leg
runs only when the bundled venv imports torch and a
checkpoint is bundled, otherwise it reports NOT_RUN with
its cause — never a simulated PASS. Building a bundle
locally is not publishing: no release is created and
nothing is uploaded by this script. Evidence:
`evidence/sai241-media-bundle.json`.

## Clean-user certification (SAI-242)

`scripts/certify-clean-user.sh` certifies installation,
adoption, update and removal from a clean-user perspective
on top of the surfaces above: base-only binary and packaged
archive in a cargo-free environment, managed-local
plan/status, unavailable remote endpoint, offline-bundle
verify + clean-destination test, budget/read-only/grant
refusals, a SIGKILL-interrupted staged install reconciled
afterwards, asset-preserving model removal (SAI-233 `gc`),
real lesson/guide video encodes, and SDK previews from
clean copies. Every leg records PASS/FAIL/NOT_RUN with its
cause, cold/warm timings and storage; mocked legs are
labelled MOCK and never upgrade a real NOT_RUN (real image
generation stays NOT_RUN until a torch-bearing runtime and
checkpoint exist locally). Only the host platform is
measured; musl/arm64/Windows/macOS are declared NOT_RUN in
the evidence matrix. The harness publishes nothing.
Evidence: `evidence/sai242-certification.json`.

## Publish steps left (NOT_RUN — need explicit authorization)

Publishing is the gated `publish` stage of
[RELEASE-PIPELINE.md](RELEASE-PIPELINE.md): check out the release
revision/tag, run `./scripts/release-pipeline.sh run` (gates,
packaging, bytes manifest and clean-consumer verification of the
fresh candidate; optional bridges since SAI-084:
`SAIAKERA_TARGET=x86_64-unknown-linux-musl` packages the static
musl candidate and `SAIAKERA_ROLLBACK_ARCHIVE=<older.tar.gz>`
exercises rollback inside the certified run), then — only with
explicit user authorization —
`SAIAKERA_PUBLISH=1 ./scripts/release-pipeline.sh run` and answer
the interactive prompt. `SAIAKERA_PUBLISH=dry-run` reaches the same
gate and only prints the exact `gh release create` command for the
verified candidate (binary archive + external SHA256SUMS, with
`--repo` derived from `Cargo.toml` and generated notes; GitHub's
automatic source archives stay separate). After any real publish,
download the remote assets, `sha256sum -c SHA256SUMS`, and repeat
the minimal consumer checks from the downloaded bytes before
calling the release done. Keep FFmpeg external and document
supported versions/licenses (doctor reports them).
