# Distribution: release candidate machinery (SAI-054)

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
workflow anywhere in this repository.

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

`scripts/package-release.sh [--target TRIPLE] [--out DIR]`
builds the locked release binary twice (default features and
`--features mcp`), measures both, and packages the MCP build.
It never uploads anything. `scripts/verify-clean-consumer.sh`
proves a candidate from its extracted bytes (below).

Declared design choices, measured 2026-12-18 on
x86_64-unknown-linux-gnu (rustc 1.99.0):

| Build | Bytes | gzip bytes |
|---|---|---|
| default (no `mcp`) | 6,771,272 | 2,446,186 |
| `--features mcp` (shipped) | 7,152,792 (+381,520, +5.6%) | 2,550,514 |

- Feature choice: ship `--features mcp` per the portfolio above.
  The feature is empty (no new crate over `serde_json`), so the
  SBOM is identical with and without it.
- Strip: a stripped copy measured 7,152,528 bytes — only 264
  bytes saved, because this toolchain already emits a stripped
  release binary (`file`: "stripped", no `.symtab`). The binary
  is therefore packaged exactly as `cargo` produced it
  (`stripped_by_packaging: false` in `VERSION.json`).
- No `Cargo.toml` profile tuning is applied (none measured).
- The tar is deterministic (sorted names, owner/group 0, mtime =
  HEAD commit time, `gzip -n`); `build.rs` is touched (mtime
  only) so the embedded build revision always matches the
  packaged HEAD instead of a stale cargo cache entry.
- The binary is a dynamically linked ELF (system glibc/libc).
  It needs a compatible Linux userland, not Rust.

Archive allowlist (exact; `saiakera-<version>-<target>.tar.gz`):

```text
LICENSE-APACHE, LICENSE-MIT
SHA256SUMS                     hashes of the other 11 packaged files
VERSION.json                   schema saiakera.release.v1:
                               name/version/build_revision/target/features
                               (+ measured sizes, binary path)
bin/saiakera                   built --locked --features mcp
docs/MANUAL.es.md, docs/QUICKSTART.md
share/saiakera/examples/       puerto.json, near.json, two-views.json
share/saiakera/sbom.json       generated dependency inventory (37 packages)
share/saiakera/schema.json     output of the candidate's `saiakera schema`
```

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

## Verified candidate (local, unpublished)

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

## Platform state (never claim without proof)

| Target | State | Evidence |
|---|---|---|
| Linux x86_64 (`x86_64-unknown-linux-gnu`) | Tested locally; NOT published | Candidate above + clean-consumer run |
| Linux arm64 | NOT TESTED | No build/run proof on this machine |
| macOS | NOT TESTED | No build/run proof on this machine |
| Windows | NOT SUPPORTED | Unix tar layout + ELF binary only |

Published assets: **none**. No GitHub Release exists for this
candidate; the GitHub auto-generated source ZIP/tarball is not
the product artifact and must never be presented as one.

## Publish steps left (NOT_RUN — need explicit authorization)

Publishing is the gated `publish` stage of
[RELEASE-PIPELINE.md](RELEASE-PIPELINE.md): check out the release
revision/tag, run `./scripts/release-pipeline.sh run` (gates,
packaging, bytes manifest and clean-consumer verification of the
fresh candidate), then — only with explicit user authorization —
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
